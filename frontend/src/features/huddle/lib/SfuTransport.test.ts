import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { DisconnectReason, RoomEvent, Track } from 'livekit-client';
import type { MediaHandlers } from './huddleMedia';
import { SfuTransport } from './SfuTransport';

interface FakeLocalTrack {
  mediaStreamTrack: MediaStreamTrack;
  mute: () => Promise<void>;
  unmute: () => Promise<void>;
  replaceTrack: (track: MediaStreamTrack) => Promise<void>;
}

interface FakePublication {
  source: Track.Source;
  track?: { mediaStreamTrack: MediaStreamTrack };
}

interface FakeParticipant {
  identity: string;
  trackPublications: Map<string, FakePublication>;
}

const livekit = vi.hoisted(() => ({
  listeners: new Map<string, (...args: unknown[]) => void>(),
  published: new Map<string, { track: FakeLocalTrack }>(),
  remotes: new Map<string, FakeParticipant>(),
  connect: vi.fn(),
  disconnect: vi.fn(),
  publishTrack: vi.fn(),
  unpublishTrack: vi.fn(),
  replaceTrack: vi.fn(),
}));

vi.mock('livekit-client', async (original) => ({
  ...(await original<typeof import('livekit-client')>()),
  Room: class {
    localParticipant = {
      getTrackPublication: (source: string) => livekit.published.get(source),
      publishTrack: livekit.publishTrack,
      unpublishTrack: livekit.unpublishTrack,
    };
    remoteParticipants = livekit.remotes;
    connect = livekit.connect;
    disconnect = livekit.disconnect;
    on(event: string, listener: (...args: unknown[]) => void) {
      livekit.listeners.set(event, listener);
      return this;
    }
    removeAllListeners() {
      livekit.listeners.clear();
    }
  },
}));

const disconnected = (reason?: DisconnectReason) => livekit.listeners.get(RoomEvent.Disconnected)?.(reason);

const ice: RTCIceServer[] = [{ urls: ['turn:turn.example.com'] }];
const handlers = {
  onTrack: vi.fn(),
  onSpeakers: vi.fn(),
  onDisconnected: vi.fn(),
} satisfies MediaHandlers;
const transport = () => new SfuTransport({ url: 'wss://sfu.example.com', token: 't' }, ice, handlers);

class FakeStream {
  constructor(readonly tracks: MediaStreamTrack[]) {}
}

const localTrack = (id: string) => ({ id, enabled: true }) as MediaStreamTrack;
const settled = () => new Promise((resolve) => setTimeout(resolve));

async function joined() {
  const sfu = transport();
  await sfu.join();
  return sfu;
}

const remote = (identity: string, sources: Track.Source[]): FakeParticipant => {
  const participant = {
    identity,
    trackPublications: new Map(
      sources.map((source) => [
        source,
        { source, track: { mediaStreamTrack: localTrack(`${identity}-${source}`) } },
      ]),
    ),
  };
  livekit.remotes.set(identity, participant);
  return participant;
};

const handedOver = () =>
  handlers.onTrack.mock.calls.map(([identity, stream, kind]) => [
    identity,
    (stream as unknown as FakeStream | null)?.tracks.map((track) => track.id) ?? null,
    kind,
  ]);

describe('SfuTransport', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    livekit.listeners.clear();
    livekit.published.clear();
    livekit.remotes.clear();
    livekit.connect.mockResolvedValue(undefined);
    livekit.publishTrack.mockImplementation(
      async (mediaStreamTrack: MediaStreamTrack, { source }: { source: string }) => {
        const track: FakeLocalTrack = {
          mediaStreamTrack,
          mute: async () => {
            track.mediaStreamTrack.enabled = false;
          },
          unmute: async () => {
            track.mediaStreamTrack.enabled = true;
          },
          replaceTrack: async (next) => {
            livekit.replaceTrack(next);
            track.mediaStreamTrack = next;
          },
        };
        livekit.published.set(source, { track });
      },
    );
    vi.stubGlobal('MediaStream', FakeStream);
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('connects through the relays it was given', async () => {
    await transport().join();
    expect(livekit.connect).toHaveBeenCalledWith('wss://sfu.example.com', 't', {
      autoSubscribe: true,
      rtcConfig: { iceServers: ice },
    });
  });

  it('says the call was opened elsewhere when the same person joins again', async () => {
    await transport().join();
    disconnected(DisconnectReason.DUPLICATE_IDENTITY);
    expect(handlers.onDisconnected).toHaveBeenCalledExactlyOnceWith('elsewhere');
  });

  it.each([
    ['the server shut down', DisconnectReason.SERVER_SHUTDOWN],
    ['the room was deleted', DisconnectReason.ROOM_DELETED],
    ['the retries ran out', undefined],
  ])('says the connection was lost when %s', async (_case, reason) => {
    await transport().join();
    disconnected(reason);
    expect(handlers.onDisconnected).toHaveBeenCalledExactlyOnceWith('lost');
  });

  it('leaves a connection that never opened to the error of join', async () => {
    livekit.connect.mockImplementation(() => {
      disconnected(DisconnectReason.JOIN_FAILURE);
      return Promise.reject(new Error('could not establish signal connection'));
    });
    await expect(transport().join()).rejects.toThrow('could not establish signal connection');
    disconnected();
    expect(handlers.onDisconnected).not.toHaveBeenCalled();
  });

  it('says nothing once it was closed', async () => {
    const sfu = transport();
    await sfu.join();
    const late = livekit.listeners.get(RoomEvent.Disconnected);
    sfu.close();
    late?.(DisconnectReason.CLIENT_INITIATED);
    expect(livekit.listeners.size).toBe(0);
    expect(livekit.disconnect).toHaveBeenCalledOnce();
    expect(handlers.onDisconnected).not.toHaveBeenCalled();
  });

  it('publishes a muted microphone when the mute was pressed before connecting', async () => {
    const heard: boolean[] = [];
    const publish = livekit.publishTrack.getMockImplementation();
    livekit.publishTrack.mockImplementation((track: MediaStreamTrack, options: { source: string }) => {
      heard.push(track.enabled);
      return publish?.(track, options);
    });
    const microphone = localTrack('mic');
    const sfu = transport();
    sfu.setMuted(true);
    await sfu.join();
    sfu.setTrack('audio', microphone);
    await settled();

    expect(livekit.publishTrack).toHaveBeenCalledExactlyOnceWith(microphone, {
      source: Track.Source.Microphone,
    });
    expect(heard).toEqual([false]);
    expect(microphone.enabled).toBe(false);
  });

  it('mutes and unmutes the published microphone', async () => {
    const microphone = localTrack('mic');
    const sfu = await joined();
    sfu.setTrack('audio', microphone);
    await settled();
    expect(microphone.enabled).toBe(true);

    sfu.setMuted(true);
    await settled();
    expect(microphone.enabled).toBe(false);

    sfu.setMuted(false);
    await settled();
    expect(microphone.enabled).toBe(true);
    expect(livekit.publishTrack).toHaveBeenCalledOnce();
  });

  it('replaces the track of a device that was changed and publishes no second one', async () => {
    const sfu = await joined();
    sfu.setTrack('camera', localTrack('first'));
    await settled();
    const second = localTrack('second');
    sfu.setTrack('camera', second);
    await settled();

    expect(livekit.publishTrack).toHaveBeenCalledOnce();
    expect(livekit.replaceTrack).toHaveBeenCalledExactlyOnceWith(second);
  });

  it.each([
    ['audio', Track.Source.Microphone],
    ['camera', Track.Source.Camera],
    ['screen', Track.Source.ScreenShare],
  ] as const)("hands over someone's %s and says when it is gone", async (kind, source) => {
    await joined();
    const ana = remote('u-ana', [source]);
    const publication = ana.trackPublications.get(source);
    livekit.listeners.get(RoomEvent.TrackSubscribed)?.(publication?.track, publication, ana);
    expect(handedOver()).toEqual([['u-ana', [`u-ana-${source}`], kind]]);

    handlers.onTrack.mockClear();
    livekit.listeners.get(RoomEvent.TrackUnsubscribed)?.(publication?.track, publication, ana);
    expect(handedOver()).toEqual([['u-ana', null, kind]]);
  });

  it('hands over again the tracks of one person, or of everybody', async () => {
    const sfu = await joined();
    const { Microphone, Camera, ScreenShare } = Track.Source;
    remote('u-ana', [Microphone, Camera, ScreenShare]);
    remote('u-bo', [Microphone]).trackPublications.set(Camera, { source: Camera });
    const ofAna = [
      ['u-ana', [`u-ana-${Microphone}`], 'audio'],
      ['u-ana', [`u-ana-${Camera}`], 'camera'],
      ['u-ana', [`u-ana-${ScreenShare}`], 'screen'],
    ];

    sfu.announceTracks('u-ana');
    expect(handedOver()).toEqual(ofAna);

    handlers.onTrack.mockClear();
    sfu.announceTracks();
    expect(handedOver()).toEqual([...ofAna, ['u-bo', [`u-bo-${Microphone}`], 'audio']]);
  });
});
