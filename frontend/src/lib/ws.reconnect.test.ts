import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';

vi.mock('./activity', () => ({
  isActive: () => false,
  watchActivity: () => () => undefined,
}));

class FakeSocket {
  static CONNECTING = 0;
  static OPEN = 1;
  static CLOSED = 3;
  static all: FakeSocket[] = [];
  readyState = FakeSocket.CONNECTING;
  sent: unknown[] = [];
  onopen: (() => void) | null = null;
  onclose: ((evt: { code: number }) => void) | null = null;
  onmessage: ((evt: { data: string }) => void) | null = null;
  onerror: ((err: unknown) => void) | null = null;
  constructor() {
    FakeSocket.all.push(this);
  }
  send(data: string) {
    this.sent.push(JSON.parse(data));
  }
  close() {
    this.readyState = FakeSocket.CLOSED;
  }
  open() {
    this.readyState = FakeSocket.OPEN;
    this.onopen?.();
  }
  drop() {
    this.readyState = FakeSocket.CLOSED;
    this.onclose?.({ code: 1006 });
  }
  receive(frame: unknown) {
    this.onmessage?.({ data: JSON.stringify(frame) });
  }
}

let visibility: DocumentVisibilityState = 'visible';
const clients: Array<{ disconnect: () => void }> = [];

async function connectedClient() {
  const { WebSocketClient } = await import('./ws');
  const client = new WebSocketClient();
  clients.push(client);
  client.connect();
  await vi.waitFor(() => expect(FakeSocket.all).toHaveLength(1));
  FakeSocket.all[0].open();
  return client;
}

beforeEach(() => {
  vi.useFakeTimers();
  FakeSocket.all = [];
  visibility = 'visible';
  vi.stubGlobal('WebSocket', FakeSocket);
  vi.spyOn(document, 'visibilityState', 'get').mockImplementation(() => visibility);
  vi.spyOn(Math, 'random').mockReturnValue(1);
});
afterEach(() => {
  clients.splice(0).forEach((client) => client.disconnect());
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe('WebSocketClient waking up', () => {
  it('reconnects the moment the network comes back instead of waiting out the backoff', async () => {
    await connectedClient();
    FakeSocket.all[0].drop();
    expect(FakeSocket.all).toHaveLength(1);

    window.dispatchEvent(new Event('online'));
    await vi.waitFor(() => expect(FakeSocket.all).toHaveLength(2));

    await vi.advanceTimersByTimeAsync(60_000);
    expect(FakeSocket.all, 'the pending backoff retry was cancelled').toHaveLength(2);
  });

  it('reconnects when the tab comes back with a dead socket', async () => {
    await connectedClient();
    FakeSocket.all[0].drop();

    visibility = 'visible';
    document.dispatchEvent(new Event('visibilitychange'));
    await vi.waitFor(() => expect(FakeSocket.all).toHaveLength(2));
  });

  it('probes a socket that still looks open and replaces it when nothing answers', async () => {
    await connectedClient();
    const first = FakeSocket.all[0];

    document.dispatchEvent(new Event('visibilitychange'));
    expect(first.sent).toContainEqual({ type: 'ping' });
    await vi.advanceTimersByTimeAsync(2_000);

    await vi.waitFor(() => expect(FakeSocket.all).toHaveLength(2));
    expect(first.onclose, 'the old socket can no longer schedule a reconnect of its own').toBeNull();
  });

  it('keeps a socket that answers the probe', async () => {
    await connectedClient();
    const first = FakeSocket.all[0];

    document.dispatchEvent(new Event('visibilitychange'));
    first.receive({ type: 'pong' });
    await vi.advanceTimersByTimeAsync(2_000);

    expect(FakeSocket.all).toHaveLength(1);
  });

  it('asks again for a channel it was refused while only previewing it, once it is joined', async () => {
    const client = await connectedClient();
    const socket = FakeSocket.all[0];
    client.joinChannels(['c1']);
    client.joinChannels(['c1']);
    expect(socket.sent.filter((f) => JSON.stringify(f).includes('c1'))).toHaveLength(1);

    client.rejoinChannel('c1');

    expect(socket.sent.filter((f) => JSON.stringify(f).includes('c1'))).toHaveLength(2);
  });

  it('stays down after a deliberate disconnect', async () => {
    const client = await connectedClient();
    client.disconnect();

    window.dispatchEvent(new Event('online'));
    document.dispatchEvent(new Event('visibilitychange'));
    await vi.advanceTimersByTimeAsync(5_000);

    expect(FakeSocket.all).toHaveLength(1);
  });
});

const REPORT_MS = 5_000;
const LONG_AFTER_MS = 120_000;

function latestSocket() {
  return FakeSocket.all[FakeSocket.all.length - 1];
}

function pinned(streamId: string) {
  return {
    type: 'message.pinned',
    message_id: `m-${streamId}`,
    channel_id: 'c-1',
    pinned: true,
    stream_id: streamId,
  };
}

function replayFinished(lastEventId: string, workspaceId = 'w-1') {
  return { type: 'sync.complete', workspace_id: workspaceId, replayed: 1, last_event_id: lastEventId };
}

function receiveAll(...frames: unknown[]) {
  for (const frame of frames) latestSocket().receive(frame);
}

function resumedFrom(workspaceId: string) {
  return latestSocket().sent.filter(
    (frame) => JSON.stringify(frame).includes('"subscribe"') && JSON.stringify(frame).includes(workspaceId),
  );
}

async function reconnect() {
  const before = FakeSocket.all.length;
  latestSocket().drop();
  window.dispatchEvent(new Event('online'));
  await vi.waitFor(() => expect(FakeSocket.all).toHaveLength(before + 1));
  latestSocket().open();
}

async function clientAt(position: string) {
  const client = await connectedClient();
  client.subscribe('w-1');
  receiveAll(replayFinished(position));
  const applied: string[] = [];
  const refetches: string[] = [];
  client.on('*', (event) => {
    if (event.type === 'sync.refetch_required') refetches.push(event.workspace_id);
    else if (event.stream_id) applied.push(`${event.stream_id} ${event.type}`);
  });
  return { client, applied, refetches };
}

describe('WebSocketClient noticing a gap', () => {
  it('refetches once for an update that arrived behind a newer one, and applies nothing twice', async () => {
    const { applied, refetches } = await clientAt('100-0');

    receiveAll(pinned('100-2'), pinned('100-1'), pinned('100-2'));
    expect(refetches).toEqual([]);
    await vi.advanceTimersByTimeAsync(REPORT_MS);

    expect(applied).toEqual(['100-2 message.pinned']);
    expect(refetches).toEqual(['w-1']);

    receiveAll(pinned('100-1'));
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);
    expect(refetches, 'the same late update counts once').toEqual(['w-1']);
  });

  it('drops a true repeat without refetching', async () => {
    const { applied, refetches } = await clientAt('100-0');
    const first = [pinned('100-1'), pinned('100-2'), pinned('100-3')];

    receiveAll(...first, ...first, pinned('100-4'));
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);

    expect(applied).toEqual([
      '100-1 message.pinned',
      '100-2 message.pinned',
      '100-3 message.pinned',
      '100-4 message.pinned',
    ]);
    expect(refetches).toEqual([]);
  });

  it('applies a second frame of the same event with another type once, without refetching', async () => {
    const { applied, refetches } = await clientAt('100-0');
    const joined = { type: 'workspace.joined', workspace_id: 'w-1', stream_id: '101-0' };
    const membersChanged = { type: 'workspace.members_changed', workspace_id: 'w-1', stream_id: '101-0' };

    receiveAll(joined, membersChanged);
    expect(applied).toEqual(['101-0 workspace.joined', '101-0 workspace.members_changed']);

    await reconnect();
    expect(resumedFrom('w-1')).toEqual([{ type: 'subscribe', workspace_id: 'w-1', last_event_id: '101-0' }]);
    receiveAll(joined, membersChanged, replayFinished('101-0'));
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);

    expect(applied, 'the replay repeats both').toHaveLength(2);
    expect(refetches).toEqual([]);
  });

  it('refetches when a replay brings back an older state and a live frame overtakes the newer one', async () => {
    const { client, applied, refetches } = await clientAt('100-0');
    client.subscribe('w-2');
    receiveAll(replayFinished('100-0', 'w-2'), pinned('101-0'), pinned('102-0'));

    client.subscribe('w-1');
    receiveAll(pinned('101-0'), pinned('200-0'), pinned('102-0'));
    expect(applied.slice(2)).toEqual(['101-0 message.pinned', '200-0 message.pinned']);
    await vi.advanceTimersByTimeAsync(REPORT_MS);
    expect(refetches).toEqual([]);

    receiveAll(replayFinished('102-0'));
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);
    expect(refetches).toEqual(['w-1']);
  });

  it('does not refetch when a replay brings everything back in order', async () => {
    const { client, applied, refetches } = await clientAt('100-0');
    client.subscribe('w-2');
    receiveAll(replayFinished('100-0', 'w-2'), pinned('101-0'), pinned('102-0'));

    client.subscribe('w-1');
    receiveAll(pinned('101-0'), pinned('102-0'), pinned('200-0'), pinned('200-0'), replayFinished('200-0'));
    receiveAll(pinned('101-0'));
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);

    expect(applied.slice(2)).toEqual([
      '101-0 message.pinned',
      '102-0 message.pinned',
      '200-0 message.pinned',
    ]);
    expect(refetches).toEqual([]);
  });

  it('does not refetch when a replay only repeats what arrived live while it ran', async () => {
    const { applied, refetches } = await clientAt('100-0');
    await reconnect();

    receiveAll(pinned('101-0'), pinned('102-0'), pinned('101-0'), pinned('102-0'), replayFinished('102-0'));
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);

    expect(applied).toEqual(['101-0 message.pinned', '102-0 message.pinned']);
    expect(refetches).toEqual([]);
  });

  it('forgets that a replay brought something back once that replay is cut off', async () => {
    const { client, refetches } = await clientAt('100-0');
    client.subscribe('w-2');
    receiveAll(replayFinished('100-0', 'w-2'), pinned('101-0'));
    client.subscribe('w-1');
    receiveAll(pinned('101-0'));
    client.disconnect();

    client.connect();
    await vi.waitFor(() => expect(FakeSocket.all).toHaveLength(2));
    latestSocket().open();
    receiveAll(pinned('102-0'), pinned('103-0'), pinned('102-0'), replayFinished('103-0'));
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);
    expect(refetches).toEqual([]);
  });

  it('remembers only the last two thousand frames', async () => {
    const { refetches } = await clientAt('100-0');
    for (let n = 1; n <= 2_001; n += 1) receiveAll(pinned(`${100 + n}-0`));

    receiveAll(pinned('102-0'));
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);
    expect(refetches, 'the oldest one still remembered is a repeat').toEqual([]);

    receiveAll(pinned('101-0'));
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);
    expect(refetches, 'the one before it counts as never seen').toEqual(['w-1']);
  });

  it('waits for the replay before refetching what a live frame overtook', async () => {
    const { applied, refetches } = await clientAt('100-0');
    await reconnect();

    receiveAll(pinned('103-0'), pinned('101-0'), pinned('102-0'), pinned('103-0'));
    await vi.advanceTimersByTimeAsync(REPORT_MS);
    expect(refetches).toEqual([]);

    receiveAll(replayFinished('103-0'));
    expect(refetches).toEqual([]);
    await vi.advanceTimersByTimeAsync(REPORT_MS);

    expect(refetches).toEqual(['w-1']);
    expect(applied).toEqual(['103-0 message.pinned']);
  });

  it('reports a replay cut off after the position had moved, once the next one is in', async () => {
    const { refetches } = await clientAt('100-0');
    await reconnect();
    receiveAll(pinned('103-0'));

    await reconnect();
    expect(resumedFrom('w-1')).toEqual([{ type: 'subscribe', workspace_id: 'w-1', last_event_id: '103-0' }]);
    await vi.advanceTimersByTimeAsync(REPORT_MS);
    expect(refetches).toEqual([]);

    receiveAll(replayFinished('103-0'));
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);
    expect(refetches).toEqual(['w-1']);
  });

  it('resumes a replay cut off before anything arrived, without refetching', async () => {
    const { refetches } = await clientAt('100-0');
    await reconnect();
    await reconnect();
    expect(resumedFrom('w-1')).toEqual([{ type: 'subscribe', workspace_id: 'w-1', last_event_id: '100-0' }]);

    receiveAll(replayFinished('100-0'));
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);
    expect(refetches).toEqual([]);
  });

  it('refetches anyway when the replay is never reported finished', async () => {
    const { refetches } = await clientAt('100-0');
    await reconnect();
    receiveAll(pinned('103-0'), pinned('101-0'));

    await vi.advanceTimersByTimeAsync(9_999);
    expect(refetches).toEqual([]);
    await vi.advanceTimersByTimeAsync(1);
    expect(refetches).toEqual(['w-1']);
  });

  it('leaves it to the server when the server asks for the refetch itself', async () => {
    const { refetches } = await clientAt('100-0');
    await reconnect();

    receiveAll(pinned('103-0'), pinned('101-0'), { type: 'sync.refetch_required', workspace_id: 'w-1' });
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);

    expect(refetches).toEqual(['w-1']);
  });

  it('closes the replay even when a handler of its last frame throws', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => undefined);
    const { client, refetches } = await clientAt('100-0');
    await reconnect();
    client.on('sync.complete', () => {
      throw new Error('broken handler');
    });

    receiveAll(pinned('103-0'), pinned('101-0'), replayFinished('103-0'));
    await vi.advanceTimersByTimeAsync(REPORT_MS);

    expect(refetches, 'not held until the wait for a replay runs out').toEqual(['w-1']);
  });

  it('counts the refetch the server asked for even when a handler of it throws', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => undefined);
    const { client } = await clientAt('100-0');
    await reconnect();
    const broken = vi.fn(() => {
      throw new Error('broken handler');
    });
    client.on('sync.refetch_required', broken);

    receiveAll(pinned('103-0'), pinned('101-0'), { type: 'sync.refetch_required', workspace_id: 'w-1' });
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);

    expect(broken).toHaveBeenCalledTimes(1);
  });

  it('refetches at most once in thirty seconds however many updates arrive late', async () => {
    const { refetches } = await clientAt('1000-0');
    const refetchedAt: number[] = [];
    const startedAt = performance.now();

    for (let second = 0; second < 145; second += 1) {
      if (second < 25) receiveAll(pinned(`${second + 1}-0`));
      await vi.advanceTimersByTimeAsync(1_000);
      while (refetchedAt.length < refetches.length) refetchedAt.push(performance.now() - startedAt);
    }

    expect(refetchedAt).toEqual([5_000, 35_000]);
  });

  it('keeps the thirty seconds between refetches when a replay is never reported finished', async () => {
    const { refetches } = await clientAt('100-0');
    receiveAll(pinned('102-0'), pinned('101-0'));
    await vi.advanceTimersByTimeAsync(REPORT_MS);
    expect(refetches).toHaveLength(1);

    await reconnect();
    receiveAll(pinned('105-0'), pinned('104-0'));
    await vi.advanceTimersByTimeAsync(25_000);
    expect(refetches).toHaveLength(1);

    await vi.advanceTimersByTimeAsync(REPORT_MS);
    expect(refetches).toHaveLength(2);
  });

  it('holds a noticed gap over a dropped socket', async () => {
    const { refetches } = await clientAt('100-0');
    receiveAll(pinned('100-2'), pinned('100-1'));
    latestSocket().drop();
    await vi.advanceTimersByTimeAsync(REPORT_MS);
    expect(refetches).toEqual([]);

    await vi.waitFor(() => expect(FakeSocket.all).toHaveLength(2));
    latestSocket().open();
    receiveAll(replayFinished('100-2'));
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);

    expect(refetches).toEqual(['w-1']);
  });

  it('holds a noticed gap while a retry by hand sets up its socket', async () => {
    const { client, refetches } = await clientAt('100-0');
    receiveAll(pinned('100-2'), pinned('100-1'));

    client.connect();
    await vi.waitFor(() => expect(FakeSocket.all).toHaveLength(2));
    await vi.advanceTimersByTimeAsync(REPORT_MS);
    expect(refetches).toEqual([]);

    latestSocket().open();
    receiveAll(replayFinished('100-2'));
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);
    expect(refetches).toEqual(['w-1']);
  });

  it('holds a noticed gap while a socket that stopped answering is replaced', async () => {
    const { refetches } = await clientAt('100-0');
    receiveAll(pinned('100-2'), pinned('100-1'));
    await vi.advanceTimersByTimeAsync(1);

    document.dispatchEvent(new Event('visibilitychange'));
    await vi.advanceTimersByTimeAsync(2_000);
    await vi.waitFor(() => expect(FakeSocket.all).toHaveLength(2));
    await vi.advanceTimersByTimeAsync(REPORT_MS);
    expect(refetches).toEqual([]);

    latestSocket().open();
    receiveAll(replayFinished('100-2'));
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);
    expect(refetches).toEqual(['w-1']);
  });

  it('forgets a noticed gap when the server is removed', async () => {
    const { client, refetches } = await clientAt('100-0');
    receiveAll(pinned('100-2'), pinned('100-1'));

    client.disconnect();
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);
    expect(refetches).toEqual([]);

    client.connect();
    await vi.waitFor(() => expect(FakeSocket.all).toHaveLength(2));
    latestSocket().open();
    receiveAll(replayFinished('100-2'));
    await vi.advanceTimersByTimeAsync(LONG_AFTER_MS);
    expect(refetches).toEqual([]);
  });

  it('waits for the replay of a workspace that was left while it ran', async () => {
    const { client, refetches } = await clientAt('100-0');
    client.subscribe('w-2');
    receiveAll(replayFinished('100-0', 'w-2'));
    client.subscribe('w-1');
    receiveAll(replayFinished('100-0'));
    await reconnect();

    client.subscribe('w-2');
    receiveAll(pinned('103-0'), pinned('102-0'), replayFinished('103-0'));
    await vi.advanceTimersByTimeAsync(REPORT_MS);
    expect(refetches).toEqual([]);

    receiveAll(replayFinished('103-0', 'w-2'));
    await vi.advanceTimersByTimeAsync(REPORT_MS);
    expect(refetches).toEqual(['w-2']);
  });
});

function hello(connectionId: string) {
  return { type: 'hello', user_id: 'u-1', connection_id: connectionId };
}

describe('WebSocketClient naming the socket it replaced', () => {
  it('has replaced nothing on its first socket', async () => {
    const client = await connectedClient();
    receiveAll(hello('conn-1'));

    expect(client.replacedConnectionId()).toBeNull();
  });

  it('names the socket before this one by the time it tells its listeners it is back', async () => {
    const client = await connectedClient();
    receiveAll(hello('conn-1'));
    const namedOnReconnect: Array<string | null> = [];
    client.addReconnectListener(() => namedOnReconnect.push(client.replacedConnectionId()));

    await reconnect();
    expect(namedOnReconnect, 'before the new socket has said hello').toEqual(['conn-1']);
    receiveAll(hello('conn-2'));
    expect(client.replacedConnectionId()).toBe('conn-1');

    await reconnect();
    expect(namedOnReconnect).toEqual(['conn-1', 'conn-2']);
  });

  it('names a socket that stopped answering once it has been replaced', async () => {
    const client = await connectedClient();
    receiveAll(hello('conn-1'));
    await vi.advanceTimersByTimeAsync(1);

    document.dispatchEvent(new Event('visibilitychange'));
    await vi.advanceTimersByTimeAsync(2_000);
    await vi.waitFor(() => expect(FakeSocket.all).toHaveLength(2));
    latestSocket().open();

    expect(client.replacedConnectionId()).toBe('conn-1');
  });

  it('keeps naming the last socket that said hello when the one after it never did', async () => {
    const client = await connectedClient();
    receiveAll(hello('conn-1'));

    await reconnect();
    await reconnect();

    expect(client.replacedConnectionId()).toBe('conn-1');
  });
});
