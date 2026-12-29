import { describe, it, expect, vi, beforeEach, afterEach, type Mock } from 'vitest';
import { act, cleanup, render, waitFor } from '@testing-library/react';
import { globalEventBus } from '@/lib/globalEventBus';
import { useHuddleStore, type ActiveHuddle } from '@/stores/huddle';
import { toast } from '@/shared/components/Toast';
import { HuddleController, type HuddleControls } from './HuddleController';
import type { MediaHandlers, TrackKind } from './lib/huddleMedia';

const LOCAL_STATE = ['huddle.mute', 'huddle.camera', 'huddle.screenshare', 'huddle.hand'];
const steps: string[] = [];
const sent: { type: string }[] = [];
const network = vi.hoisted(() => ({
  ice: vi.fn(),
  mic: vi.fn(),
  camera: vi.fn(),
  screen: vi.fn(),
  blur: vi.fn(),
  blurStopped: vi.fn(),
  openSfu: vi.fn(),
  cancel: vi.fn(),
  reconnected: () => {},
  replaced: null as string | null,
}));
let controls: HuddleControls;

vi.mock('@/shared/components/Toast', () => ({ toast: { error: vi.fn() } }));
vi.mock('@/shared/hooks/useCurrentApi', () => ({
  getApiForInstance: () => ({
    typed: (request: (client: unknown) => unknown) => request({ GET: network.ice, POST: network.cancel }),
  }),
}));
vi.mock('@/lib/instances', () => ({
  instanceManager: {
    get: () => ({
      ws: {
        send: (frame: { type: string }) => {
          steps.push(frame.type);
          sent.push(frame);
        },
        addReconnectListener: (listener: () => void) => {
          network.reconnected = listener;
          return () => {};
        },
        replacedConnectionId: () => network.replaced,
      },
    }),
  },
}));
vi.mock('@/lib/media', async (original) => ({
  ...(await original<typeof import('@/lib/media')>()),
  acquireLocalAudio: network.mic,
  acquireCamera: network.camera,
  acquireScreen: network.screen,
}));
vi.mock('./lib/backgroundProcessor', () => ({
  BackgroundProcessor: class {
    start = network.blur;
    stop = network.blurStopped;
  },
}));
vi.mock('./lib/openSfu', () => ({ openSfu: network.openSfu }));
vi.mock('./hooks/useHuddleInBackground', () => ({ useHuddleInBackground: () => {} }));
vi.mock('./components/IncomingCallRing', () => ({ IncomingCallRing: () => null }));
vi.mock('./components/HuddleWindow', () => ({
  HuddleWindow: (props: { controls: HuddleControls }) => {
    controls = props.controls;
    return null;
  },
}));

const huddle: ActiveHuddle = {
  huddleId: 'h-1',
  workspaceId: 'ws-1',
  instanceUrl: 'https://chat.example.com',
  selfUserId: 'u-me',
  scope: { kind: 'channel', channelId: 'ch-1' },
};
const microphone = { kind: 'audio', stop: vi.fn() } as unknown as MediaStreamTrack;
const stream = {
  getAudioTracks: () => [microphone],
  getTracks: () => [microphone],
} as unknown as MediaStream;
const nextHuddle: ActiveHuddle = { ...huddle, huddleId: 'h-2' };
const ownHuddle: ActiveHuddle = { ...huddle, startedHere: true };
const cancelled = [
  '/workspaces/{ws_id}/huddles/{huddle_id}/cancel',
  { params: { path: { ws_id: 'ws-1', huddle_id: 'h-1' } } },
] as const;
const device = (id: string) => {
  const track = { id, stop: vi.fn(), getSettings: () => ({}) } as unknown as MediaStreamTrack;
  const source = {
    getAudioTracks: () => [track],
    getVideoTracks: () => [track],
    getTracks: () => [track],
  } as unknown as MediaStream;
  return { track, source };
};
const sfu = { setTrack: vi.fn(), setMuted: vi.fn(), announceTracks: vi.fn(), close: vi.fn() };

const frames = (type: string) => sent.filter((frame) => frame.type === type);
const ended = (huddleId: string) =>
  ({
    type: 'huddle.ended',
    huddle_id: huddleId,
    workspace_id: 'ws-1',
    channel_id: 'ch-1',
    dm_partner_id: null,
    initiator_id: 'u-ana',
  }) as const;
const livekit = () => network.openSfu.mock.lastCall?.[2] as MediaHandlers;
const store = () => useHuddleStore.getState();

function opening() {
  let resolve: (transport: typeof sfu) => void = () => {};
  let reject: (err: Error) => void = () => {};
  network.openSfu.mockImplementation(() => {
    steps.push('livekit');
    return new Promise((yes, no) => {
      resolve = yes;
      reject = no;
    });
  });
  return {
    opens: () => act(async () => resolve(sfu)),
    fails: () => act(async () => reject(new Error('could not establish signal connection'))),
  };
}

async function join(entering: ActiveHuddle = huddle) {
  render(<HuddleController />);
  await act(async () => store().setActive(entering));
}

function granting<T>(prompt: Mock) {
  let grant: (granted: T) => void = () => {};
  prompt.mockImplementationOnce(() => new Promise<T>((resolve) => (grant = resolve)));
  return (granted: T) => act(async () => grant(granted));
}

async function startNextCall() {
  sfu.setTrack.mockClear();
  await act(async () => store().setActive(nextHuddle));
  await waitFor(() => expect(store().connected).toBe(true));
}

async function connected() {
  await join();
  await waitFor(() => expect(store().connected).toBe(true));
}

async function everythingOn() {
  network.camera.mockResolvedValueOnce(device('camera').source);
  network.screen.mockResolvedValueOnce(device('screen').source);
  act(() => controls.toggleMute());
  await act(async () => controls.toggleCamera());
  await act(async () => controls.toggleScreen());
  act(() => controls.toggleHand());
  sent.length = 0;
}

const allOn = [
  { type: 'huddle.mute', huddle_id: 'h-1', audio_muted: true },
  { type: 'huddle.camera', huddle_id: 'h-1', camera_on: true },
  { type: 'huddle.screenshare', huddle_id: 'h-1', sharing: true },
  { type: 'huddle.hand', huddle_id: 'h-1', raised: true },
];

describe('HuddleController', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    steps.length = 0;
    sent.length = 0;
    network.replaced = null;
    network.ice.mockImplementation(async () => {
      steps.push('ice');
      return { ice_servers: [{ urls: ['turn:turn.example.com'], username: 'u', credential: 'c' }] };
    });
    network.mic.mockImplementation(async () => {
      steps.push('microphone');
      return stream;
    });
    network.openSfu.mockImplementation(async () => {
      steps.push('livekit');
      return sfu;
    });
    network.cancel.mockResolvedValue({ status: 'ended' });
    sfu.announceTracks.mockReset();
    vi.stubGlobal('MediaStream', class {});
  });

  afterEach(() => {
    act(() => store().setActive(null));
    cleanup();
    vi.unstubAllGlobals();
    useHuddleStore.setState({
      background: 'none',
      devices: { micId: null, cameraId: null, speakerId: null },
    });
  });

  it('takes the first person straight to LiveKit, through the relays, and sends no offer', async () => {
    await connected();
    const order = ['ice', 'microphone', 'huddle.join', ...LOCAL_STATE, 'livekit'];
    expect(steps).toEqual(order);
    expect(network.openSfu).toHaveBeenCalledExactlyOnceWith(
      huddle,
      [{ urls: ['turn:turn.example.com'], username: 'u', credential: 'c' }],
      expect.anything(),
    );
    expect(sfu.setTrack).toHaveBeenCalledExactlyOnceWith('audio', microphone);

    act(() => globalEventBus.emit({ type: 'huddle.member_joined', huddle_id: 'h-1', user_id: 'u-ana' }));
    expect(Object.keys(store().participants)).toEqual(['u-ana']);
    expect(steps).toEqual(order);
  });

  it('tells the others all four of its states when it joins, the ones that are off too', async () => {
    const grant = granting<MediaStream>(network.mic);
    await join();
    act(() => controls.toggleMute());
    act(() => controls.toggleHand());
    sent.length = 0;
    await grant(stream);

    expect(sent).toEqual([
      { type: 'huddle.join', huddle_id: 'h-1' },
      { type: 'huddle.mute', huddle_id: 'h-1', audio_muted: true },
      { type: 'huddle.camera', huddle_id: 'h-1', camera_on: false },
      { type: 'huddle.screenshare', huddle_id: 'h-1', sharing: false },
      { type: 'huddle.hand', huddle_id: 'h-1', raised: true },
    ]);
  });

  it('tells a newcomer only what is on', async () => {
    await connected();
    act(() => controls.toggleMute());
    sent.length = 0;
    act(() => globalEventBus.emit({ type: 'huddle.member_joined', huddle_id: 'h-1', user_id: 'u-ana' }));
    expect(sent).toEqual([{ type: 'huddle.mute', huddle_id: 'h-1', audio_muted: true }]);
  });

  it('tells a newcomer about the mute, the camera, the screen and the raised hand', async () => {
    await connected();
    await everythingOn();
    act(() => globalEventBus.emit({ type: 'huddle.member_joined', huddle_id: 'h-1', user_id: 'u-ana' }));
    expect(sent).toEqual(allOn);
  });

  it('leaves the sound of a person alone when they join again without having left', async () => {
    await connected();
    act(() => globalEventBus.emit({ type: 'huddle.members', huddle_id: 'h-1', user_ids: ['u-me', 'u-ana'] }));
    const sound = {} as MediaStream;
    act(() => livekit().onTrack('u-ana', sound, 'audio'));

    act(() => globalEventBus.emit({ type: 'huddle.member_joined', huddle_id: 'h-1', user_id: 'u-ana' }));
    expect(sfu.announceTracks).not.toHaveBeenCalled();
    expect(store().participants['u-ana'].audioStream).toBe(sound);
  });

  it('gets back the sound, camera and screen of a person who dropped out and came back', async () => {
    await connected();
    act(() =>
      globalEventBus.emit({ type: 'huddle.members', huddle_id: 'h-1', user_ids: ['u-me', 'u-ana', 'u-bo'] }),
    );
    const streams = { audio: {}, camera: {}, screen: {} } as Record<TrackKind, MediaStream>;
    sfu.announceTracks.mockImplementation((userId: string) => {
      for (const kind of ['audio', 'camera', 'screen'] as const)
        livekit().onTrack(userId, streams[kind], kind);
    });

    act(() => globalEventBus.emit({ type: 'huddle.member_left', huddle_id: 'h-1', user_id: 'u-ana' }));
    expect(Object.keys(store().participants)).toEqual(['u-bo']);
    expect(sfu.announceTracks).not.toHaveBeenCalled();

    act(() => globalEventBus.emit({ type: 'huddle.member_joined', huddle_id: 'h-1', user_id: 'u-ana' }));
    expect(sfu.announceTracks).toHaveBeenCalledExactlyOnceWith('u-ana');
    expect(store().participants['u-ana'].audioStream).toBe(streams.audio);
    expect(store().participants['u-ana'].cameraStream).toBe(streams.camera);
    expect(store().participants['u-ana'].screenStream).toBe(streams.screen);
    expect(store().participants['u-bo'].audioStream).toBeNull();
  });

  describe.each([
    ['camera', network.camera, () => controls.toggleCamera()],
    ['screen', network.screen, () => controls.toggleScreen()],
    ['microphone', network.mic, () => controls.selectMic('other')],
  ] as const)('a %s granted after its call ended', (_device, prompt, press) => {
    it.each(['before', 'after'] as const)('is stopped and stays out, %s the next call', async (when) => {
      await connected();
      const grant = granting<MediaStream>(prompt);
      const late = device('late');
      act(() => {
        press();
      });
      act(() => controls.leave());

      if (when === 'before') await grant(late.source);
      await startNextCall();
      if (when === 'after') await grant(late.source);

      expect(late.track.stop).toHaveBeenCalledOnce();
      expect(sfu.setTrack).toHaveBeenCalledExactlyOnceWith('audio', microphone);
      expect(store().localStream).toBe(stream);
      expect(store().localCameraOn).toBe(false);
      expect(store().localSharing).toBe(false);
      expect(sent).not.toContainEqual(expect.objectContaining({ camera_on: true }));
      expect(sent).not.toContainEqual(expect.objectContaining({ sharing: true }));
    });
  });

  it('stops another camera that is granted after its call ended', async () => {
    await connected();
    network.camera.mockResolvedValueOnce(device('first').source);
    await act(async () => controls.toggleCamera());
    expect(store().localCameraOn).toBe(true);
    const grant = granting<MediaStream>(network.camera);
    const late = device('late');
    act(() => {
      controls.selectCamera('other');
    });
    act(() => controls.leave());
    await startNextCall();
    await grant(late.source);

    expect(late.track.stop).toHaveBeenCalledOnce();
    expect(sfu.setTrack).toHaveBeenCalledExactlyOnceWith('audio', microphone);
  });

  it('stops a blurred camera that is ready after its call ended', async () => {
    await connected();
    useHuddleStore.setState({ background: 'blur' });
    network.camera.mockResolvedValueOnce(device('camera').source);
    const ready = granting<MediaStreamTrack>(network.blur);
    const blurred = device('blurred').track;
    await act(async () => {
      controls.toggleCamera();
    });
    expect(network.blur).toHaveBeenCalledOnce();
    act(() => controls.leave());
    await startNextCall();
    network.blurStopped.mockClear();
    await ready(blurred);

    expect(blurred.stop).toHaveBeenCalledOnce();
    expect(network.blurStopped).toHaveBeenCalledOnce();
    expect(sfu.setTrack).toHaveBeenCalledExactlyOnceWith('audio', microphone);
    expect(sent).not.toContainEqual(expect.objectContaining({ camera_on: true }));
  });

  it('is not connected until LiveKit is, and carries over a mute pressed meanwhile', async () => {
    const connection = opening();
    await join();
    expect(store().localStream).toBe(stream);
    expect(store().connected).toBe(false);

    act(() => controls.toggleMute());
    await connection.opens();
    expect(store().connected).toBe(true);
    expect(sfu.setMuted).toHaveBeenLastCalledWith(true);
  });

  it('never joins when the call cannot be set up', async () => {
    network.ice.mockRejectedValue(new Error('offline'));
    await join();
    expect(toast.error).toHaveBeenCalledExactlyOnceWith("Couldn't set up the call. Try again in a moment.");
    expect(store().active).toBeNull();
    expect(sent).toEqual([]);
  });

  it('never joins without a microphone', async () => {
    network.mic.mockRejectedValue(new DOMException('', 'NotFoundError'));
    await join();
    expect(toast.error).toHaveBeenCalledOnce();
    expect(store().active).toBeNull();
    expect(sent).toEqual([]);
    expect(network.openSfu).not.toHaveBeenCalled();
  });

  it.each([
    ['the call cannot be set up', () => network.ice.mockRejectedValue(new Error('offline'))],
    [
      'the microphone is refused',
      () => network.mic.mockRejectedValue(new DOMException('', 'NotAllowedError')),
    ],
  ] as const)('cancels a huddle it started when %s', async (_why, fails) => {
    fails();
    await join(ownHuddle);
    expect(toast.error).toHaveBeenCalledOnce();
    expect(store().active).toBeNull();
    expect(network.cancel).toHaveBeenCalledExactlyOnceWith(...cancelled);
    expect(sent).toEqual([]);
  });

  it('cancels a huddle it started when the person leaves before the microphone is granted', async () => {
    const grant = granting<MediaStream>(network.mic);
    await join(ownHuddle);
    act(() => controls.leave());
    expect(network.cancel).toHaveBeenCalledExactlyOnceWith(...cancelled);

    await grant(stream);
    expect(microphone.stop).toHaveBeenCalled();
    expect(sent).toEqual([]);
  });

  it('leaves a huddle somebody else started to them when it cannot get in', async () => {
    network.mic.mockRejectedValue(new DOMException('', 'NotAllowedError'));
    await join();
    expect(store().active).toBeNull();
    expect(network.cancel).not.toHaveBeenCalled();
  });

  it('leaves a huddle it started and got into, and cancels nothing', async () => {
    await join(ownHuddle);
    await waitFor(() => expect(store().connected).toBe(true));
    act(() => controls.leave());
    expect(frames('huddle.leave')).toEqual([{ type: 'huddle.leave', huddle_id: 'h-1' }]);
    expect(network.cancel).not.toHaveBeenCalled();
  });

  it('leaves a huddle it started when LiveKit cannot be reached, which ends it without a cancel', async () => {
    const connection = opening();
    await join(ownHuddle);
    await connection.fails();
    expect(frames('huddle.leave')).toEqual([{ type: 'huddle.leave', huddle_id: 'h-1' }]);
    expect(network.cancel).not.toHaveBeenCalled();
  });

  it('does not cancel a huddle it started that ended before it got in', async () => {
    const grant = granting<MediaStream>(network.mic);
    await join(ownHuddle);
    act(() => globalEventBus.emit(ended('h-1')));
    expect(toast.error).toHaveBeenCalledExactlyOnceWith('This huddle has ended.');
    expect(store().active).toBeNull();
    await grant(stream);
    expect(network.cancel).not.toHaveBeenCalled();
  });

  it('says nothing more when the cancel does not get through', async () => {
    network.cancel.mockRejectedValue(new Error('offline'));
    network.mic.mockRejectedValue(new DOMException('', 'NotAllowedError'));
    await join(ownHuddle);
    expect(network.cancel).toHaveBeenCalledOnce();
    expect(toast.error).toHaveBeenCalledOnce();
    expect(store().active).toBeNull();
  });

  it('says so and leaves the huddle when LiveKit cannot be reached', async () => {
    const connection = opening();
    await join();
    await connection.fails();
    expect(toast.error).toHaveBeenCalledExactlyOnceWith(
      "Couldn't connect to the call, so you're not in it. Try again in a moment.",
    );
    expect(store().active).toBeNull();
    expect(frames('huddle.leave')).toEqual([{ type: 'huddle.leave', huddle_id: 'h-1' }]);
    expect(microphone.stop).toHaveBeenCalled();
  });

  it('closes a connection that opens after the huddle turned out to be full', async () => {
    const connection = opening();
    await join();
    act(() => globalEventBus.emit({ type: 'huddle.full', huddle_id: 'h-1', limit: 100 }));
    expect(toast.error).toHaveBeenCalledExactlyOnceWith('This huddle is full. It holds up to 100 people.');
    expect(store().active).toBeNull();

    await connection.opens();
    expect(sfu.close).toHaveBeenCalledOnce();
    expect(sfu.setTrack).not.toHaveBeenCalled();
    expect(store().connected).toBe(false);
    expect(frames('huddle.leave')).toEqual([]);
  });

  it('says only that the huddle is full when the connection fails after that', async () => {
    const connection = opening();
    await join();
    act(() => globalEventBus.emit({ type: 'huddle.full', huddle_id: 'h-1', limit: 100 }));
    await connection.fails();
    expect(toast.error).toHaveBeenCalledOnce();
  });

  it('closes a connection that opens after the person left, and takes nothing from it', async () => {
    const connection = opening();
    await join();
    act(() => controls.leave());
    expect(frames('huddle.leave')).toHaveLength(1);

    act(() => livekit().onTrack('u-ana', {} as MediaStream, 'audio'));
    await connection.opens();
    expect(sfu.close).toHaveBeenCalledOnce();
    expect(store().participants).toEqual({});
    expect(toast.error).not.toHaveBeenCalled();
  });

  it.each([
    ['lost', "The connection to the call was lost, so you've left it."],
    ['elsewhere', 'You joined this call in another window, so it ended here.'],
  ] as const)('leaves and does not open LiveKit again when the call is %s', async (why, message) => {
    await connected();
    await act(async () => livekit().onDisconnected(why));
    expect(toast.error).toHaveBeenCalledExactlyOnceWith(message);
    expect(store().active).toBeNull();
    expect(store().connected).toBe(false);
    expect(frames('huddle.leave')).toHaveLength(1);
    expect(sfu.close).toHaveBeenCalledOnce();
    expect(network.openSfu).toHaveBeenCalledOnce();
  });

  it('joins again after the gateway came back, says what is on and leaves LiveKit alone', async () => {
    await connected();
    await everythingOn();
    act(() => network.reconnected());
    expect(sent).toEqual([{ type: 'huddle.join', huddle_id: 'h-1' }, ...allOn]);
    expect(sfu.announceTracks).toHaveBeenCalledExactlyOnceWith();
    expect(sfu.close).not.toHaveBeenCalled();
    expect(network.openSfu).toHaveBeenCalledOnce();
  });

  it('names the socket it had before when it joins again, so the gateway stops counting that one', async () => {
    await connected();
    expect(frames('huddle.join')).toEqual([{ type: 'huddle.join', huddle_id: 'h-1' }]);
    sent.length = 0;

    network.replaced = 'conn-1';
    act(() => network.reconnected());

    expect(frames('huddle.join')).toEqual([
      { type: 'huddle.join', huddle_id: 'h-1', replaces_connection_id: 'conn-1' },
    ]);
  });

  it('keeps a raised hand up when the gateway comes back, and starts the next call with it down', async () => {
    await connected();
    act(() => controls.toggleHand());
    sent.length = 0;
    act(() => network.reconnected());
    expect(store().localHandRaised).toBe(true);
    expect(frames('huddle.hand')).toEqual([{ type: 'huddle.hand', huddle_id: 'h-1', raised: true }]);

    act(() => controls.leave());
    expect(store().localHandRaised).toBe(false);
    sent.length = 0;
    await startNextCall();
    expect(frames('huddle.hand')).toEqual([{ type: 'huddle.hand', huddle_id: 'h-2', raised: false }]);
  });

  it('says the huddle has ended and closes the window when joining again is refused for that', async () => {
    await connected();
    act(() => network.reconnected());
    act(() => globalEventBus.emit(ended('h-1')));
    expect(toast.error).toHaveBeenCalledExactlyOnceWith('This huddle has ended.');
    expect(store().active).toBeNull();
    expect(sfu.close).toHaveBeenCalledOnce();
    expect(microphone.stop).toHaveBeenCalled();
    expect(frames('huddle.leave')).toEqual([]);

    act(() => globalEventBus.emit(ended('h-1')));
    expect(toast.error).toHaveBeenCalledOnce();
  });

  it('never opens LiveKit for a huddle that had ended before the join got there', async () => {
    const connection = opening();
    await join();
    act(() => globalEventBus.emit(ended('h-1')));
    expect(toast.error).toHaveBeenCalledExactlyOnceWith('This huddle has ended.');
    expect(store().active).toBeNull();

    await connection.opens();
    expect(sfu.close).toHaveBeenCalledOnce();
    expect(store().connected).toBe(false);
    expect(frames('huddle.leave')).toEqual([]);
  });

  it('stays in its huddle when another one ends', async () => {
    await connected();
    act(() => globalEventBus.emit(ended('h-2')));
    expect(toast.error).not.toHaveBeenCalled();
    expect(store().active).toEqual(huddle);
  });

  it('stops ringing for a huddle that ended and keeps ringing for the others', () => {
    render(<HuddleController />);
    const ring = (huddleId: string) => ({
      huddleId,
      fromUserId: 'u-ana',
      workspaceId: 'ws-1',
      instanceUrl: huddle.instanceUrl,
    });
    act(() => store().addIncomingCall(ring('h-7')));
    act(() => store().addIncomingCall(ring('h-8')));

    act(() => globalEventBus.emit(ended('h-7')));
    expect(store().incomingCalls).toEqual([ring('h-8')]);

    act(() => store().removeIncomingCall('h-8'));
  });
});
