import { globalEventBus, type ServerEvent } from './globalEventBus';
import { WS_PATH } from './apiVersion';
import { logger } from './logger';
import { isActive, watchActivity } from './activity';

export type { ServerEvent };
export type WsConnectionStatus = 'connecting' | 'connected' | 'disconnected';

type EventHandler = (event: ServerEvent) => void;

interface PlacedFrame {
  event: ServerEvent;
  streamId: string;
}

interface Replay {
  held: PlacedFrame[];
  timeout: ReturnType<typeof setTimeout>;
}

export class WebSocketClient {
  private ws: WebSocket | null = null;
  private handlers: Map<string, Set<EventHandler>> = new Map();
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private reconnectAttempts = 0;
  private instanceUrl?: string;
  private wsUrl?: string;
  private getToken?: () => Promise<string | null>;
  private connectSeq = 0;

  private subscribedWorkspace: string | null = null;
  /**
   * The last position this client has processed, per workspace. Kept in memory
   * on purpose: a page load refetches everything anyway, so persisting it would
   * only add a stale-position failure mode for nothing.
   */
  private lastEventId = new Map<string, string>();
  private joinedChannels = new Set<string>();
  private hasConnectedOnce = false;
  private active = isActive();
  private wanted = false;
  private lastFrameAt = 0;
  private seenFrames = new Set<string>();
  private followed = new Set<string>();
  private replays = new Map<string, Replay>();
  private missedFrames = false;
  private gapTimer: ReturnType<typeof setTimeout> | null = null;
  private lastGapAt = -Infinity;
  private connectionId: string | null = null;
  private previousConnectionId: string | null = null;
  private leavesInDoubt = new Map<string, number>();

  private reconnectListeners = new Set<() => void>();
  private readonly stopWatchingActivity: () => void;
  private readonly disposal = new AbortController();

  addReconnectListener(listener: () => void): () => void {
    this.reconnectListeners.add(listener);
    return () => this.reconnectListeners.delete(listener);
  }

  replacedConnectionId(): string | null {
    return this.previousConnectionId;
  }

  private static readonly SESSION_REVOKED_CLOSE_CODE = 4001;
  /** The gateway dropped us for being too far behind; reconnect a second later, as after any close. */
  private static readonly BACKPRESSURE_CLOSE_CODE = 4003;
  private static readonly RECONNECT_BASE_MS = 1000;
  private static readonly RECONNECT_FACTOR = 2;
  private static readonly RECONNECT_CAP_MS = 30000;
  private static readonly PROBE_TIMEOUT_MS = 2000;
  private static readonly SEEN_FRAMES_LIMIT = 2000;
  private static readonly HELD_FRAMES_LIMIT = 2000;
  private static readonly GAP_SETTLE_MS = 1000;
  private static readonly GAP_SPREAD_MS = 4000;
  private static readonly GAP_SPACING_MS = 30000;
  private static readonly REPLAY_WAIT_MS = 10000;
  private static readonly DEAD_SOCKET_HOLDS_PERSON_MS = 135000;

  onStatusChange: ((status: WsConnectionStatus) => void) | null = null;
  onSessionRevoked: ((reason: string) => void) | null = null;

  constructor(instanceUrl?: string, wsUrl?: string, getToken?: () => Promise<string | null>) {
    this.instanceUrl = instanceUrl;
    this.wsUrl = wsUrl;
    this.getToken = getToken;
    this.stopWatchingActivity = watchActivity((active) => {
      this.active = active;
      this.send({ type: 'activity', active });
    });
    if (typeof window === 'undefined') return;
    const { signal } = this.disposal;
    window.addEventListener('online', () => this.wake(), { signal });
    document.addEventListener(
      'visibilitychange',
      () => {
        if (document.visibilityState === 'visible') this.wake();
      },
      { signal },
    );
  }

  connect() {
    this.wanted = true;
    this.connectSeq += 1;
    this.stopFollowing();
    if (this.ws) {
      this.ws.onclose = null;
      this.ws.close();
      this.ws = null;
    }
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    this.reconnectAttempts = 0;
    this.hasConnectedOnce = false;
    void this.doConnect();
  }

  private async doConnect() {
    const seq = this.connectSeq;
    let url: string;
    if (this.wsUrl) {
      const base = this.wsUrl.replace(/\/$/, '').replace(/\/ws(\/v\d+)?$/, '');
      url = `${base}${WS_PATH}`;
    } else if (this.instanceUrl && this.instanceUrl !== window.location.origin) {
      url = this.instanceUrl.replace(/^http/, 'ws') + WS_PATH;
    } else {
      const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
      url = `${protocol}//${window.location.host}${WS_PATH}`;
    }

    this.onStatusChange?.('connecting');
    let token: string | null;
    try {
      token = (await this.getToken?.()) ?? null;
    } catch {
      token = null;
    }
    if (seq !== this.connectSeq) return;
    const socket = token ? new WebSocket(url, ['bearer', token]) : new WebSocket(url);
    this.ws = socket;

    this.ws.onopen = () => {
      const isReconnect = this.hasConnectedOnce;
      this.hasConnectedOnce = true;
      this.reconnectAttempts = 0;
      if (this.connectionId) this.previousConnectionId = this.connectionId;
      this.connectionId = null;
      this.onStatusChange?.('connected');
      logger.info(
        'WebSocketClient',
        'onopen',
        `${isReconnect ? 're' : ''}connected${this.instanceUrl ? ` (${this.instanceUrl})` : ''}`,
      );

      // Channels first, then the workspace. Subscribing is what triggers the
      // replay, and a replayed event is routed through the same visibility
      // predicate as a live one — so a connection that has not re-declared its
      // channels yet would be handed nothing at all.
      // Re-join everything the socket had, in one frame: a reconnect on a
      // workspace with many channels is exactly where the old per-channel frame
      // tripped the gateway's flood guard.
      if (this.joinedChannels.size > 0) {
        this.send({ type: 'channel.join', channel_ids: [...this.joinedChannels] });
      }
      if (this.subscribedWorkspace) {
        // Resuming from the last processed position is what turns a dropped
        // socket into a gap replay instead of a refetch of whatever is open.
        this.requestWorkspace(this.subscribedWorkspace);
      }

      if (this.active) this.send({ type: 'activity', active: true });

      this.repeatLeavesInDoubt();

      if (isReconnect) this.reconnectListeners.forEach((listener) => listener());
    };

    this.ws.onmessage = (evt) => {
      this.lastFrameAt = Date.now();
      if (this.ws === socket) this.leavesInDoubt.clear();
      try {
        const event = JSON.parse(evt.data) as ServerEvent;
        this.dispatch(event);
      } catch (e) {
        logger.error('WebSocketClient', 'onmessage', e);
      }
    };

    this.ws.onclose = (evt) => {
      this.stopFollowing();
      this.onStatusChange?.('disconnected');
      // The gateway closes with SESSION_REVOKED when the session is no longer
      // valid. Reconnecting would loop against a handshake that can only fail.
      if (evt.code === WebSocketClient.SESSION_REVOKED_CLOSE_CODE) {
        logger.warn('WebSocketClient', 'session revoked', evt.reason);
        this.wanted = false;
        this.onSessionRevoked?.(evt.reason);
        return;
      }
      if (evt.code === WebSocketClient.BACKPRESSURE_CLOSE_CODE) {
        // Being told is the point: the old behaviour dropped the socket in
        // silence and waited for a heartbeat to notice. Reconnect a second
        // later, as after any close, and replay from the last processed
        // position.
        logger.warn('WebSocketClient', 'dropped for backpressure', evt.reason);
        this.reconnectAttempts = 0;
      }
      this.scheduleReconnect();
    };

    this.ws.onerror = (err) => {
      logger.error('WebSocketClient', 'onerror', err);
    };
  }

  dispose() {
    this.disconnect();
    this.stopWatchingActivity();
    this.disposal.abort();
    this.reconnectListeners.clear();
    this.handlers.clear();
  }

  disconnect() {
    this.wanted = false;
    this.connectSeq += 1;
    this.stopFollowing();
    this.missedFrames = false;
    this.leavesInDoubt.clear();
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    this.reconnectAttempts = 0;
    if (this.ws) {
      this.ws.onclose = null;
      this.ws.close();
      this.ws = null;
    }
    this.onStatusChange?.('disconnected');
  }

  private wake() {
    if (!this.wanted) return;
    const state = this.ws?.readyState;
    if (state === WebSocket.CONNECTING) return;
    if (state === WebSocket.OPEN) {
      this.probe();
      return;
    }
    logger.info('WebSocketClient', 'wake', 'reconnecting now');
    this.restart();
  }

  private probe() {
    const sentAt = Date.now();
    this.send({ type: 'ping' });
    setTimeout(() => {
      if (!this.wanted || this.ws?.readyState !== WebSocket.OPEN || this.lastFrameAt >= sentAt) return;
      logger.warn('WebSocketClient', 'probe', 'no answer, reconnecting');
      this.restart();
    }, WebSocketClient.PROBE_TIMEOUT_MS);
  }

  private restart() {
    this.connectSeq += 1;
    this.stopFollowing();
    if (this.ws) {
      this.ws.onclose = null;
      this.ws.close();
      this.ws = null;
    }
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    this.reconnectAttempts = 0;
    void this.doConnect();
  }

  private scheduleReconnect() {
    if (this.reconnectTimer) return;

    const exp =
      WebSocketClient.RECONNECT_BASE_MS * Math.pow(WebSocketClient.RECONNECT_FACTOR, this.reconnectAttempts);
    const capped = Math.min(exp, WebSocketClient.RECONNECT_CAP_MS);
    const min = WebSocketClient.RECONNECT_BASE_MS;
    const delay = Math.round(min + Math.random() * Math.max(capped - min, 0));
    this.reconnectAttempts += 1;

    logger.info('WebSocketClient', 'scheduleReconnect', `disconnected, retrying in ${delay}ms`);
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      void this.doConnect();
    }, delay);
  }

  send(event: Record<string, unknown>) {
    if (this.ws?.readyState === WebSocket.OPEN) {
      this.ws.send(JSON.stringify(event));
    }
  }

  subscribe(workspace_id: string) {
    this.subscribedWorkspace = workspace_id;
    this.requestWorkspace(workspace_id);
  }

  private requestWorkspace(workspace_id: string) {
    const from = this.lastEventId.get(workspace_id);
    this.send({ type: 'subscribe', workspace_id, last_event_id: from });
    if (this.ws?.readyState === WebSocket.OPEN) {
      this.followed.add(workspace_id);
      if (from && !this.replays.has(workspace_id)) this.openReplay(workspace_id);
    }
    this.scheduleGapReport();
  }

  private stopFollowing() {
    this.stopGapTimer();
    this.replays.forEach((replay) => clearTimeout(replay.timeout));
    this.replays.clear();
    this.followed.clear();
  }

  private openReplay(workspaceId: string) {
    const timeout = setTimeout(() => this.giveUpOnReplay(workspaceId), WebSocketClient.REPLAY_WAIT_MS);
    this.replays.set(workspaceId, { held: [], timeout });
  }

  private giveUpOnReplay(workspaceId: string) {
    this.missedFrames = true;
    this.closeReplay(workspaceId);
  }

  private closeReplay(workspaceId: string) {
    const replay = this.replays.get(workspaceId);
    if (replay) {
      clearTimeout(replay.timeout);
      this.replays.delete(workspaceId);
      this.applyHeld(workspaceId, replay.held);
    }
    this.scheduleGapReport();
  }

  private applyHeld(workspaceId: string, held: PlacedFrame[]) {
    const once = new Map(held.map((frame) => [frameKey(workspaceId, frame), frame]));
    const inOrder = [...once.values()].sort((a, b) => compareStreamIds(a.streamId, b.streamId));
    let caughtUp = false;
    for (const frame of inOrder) {
      const appliedBefore = this.seenFrames.has(frameKey(workspaceId, frame));
      if (appliedBefore && caughtUp) this.missedFrames = true;
      if (!appliedBefore) caughtUp = true;
      try {
        this.applyPlaced(workspaceId, frame);
      } catch (e) {
        logger.error('WebSocketClient', 'applyHeld', e);
      }
    }
  }

  private receivePlaced(workspaceId: string, frame: PlacedFrame) {
    const replay = this.replays.get(workspaceId);
    if (!replay) {
      this.applyPlaced(workspaceId, frame);
      return;
    }
    replay.held.push(frame);
    if (replay.held.length > WebSocketClient.HELD_FRAMES_LIMIT) this.giveUpOnReplay(workspaceId);
  }

  private applyPlaced(workspaceId: string, frame: PlacedFrame) {
    const key = frameKey(workspaceId, frame);
    const repeated = this.seenFrames.has(key);
    this.remember(key);
    if (this.followed.has(workspaceId)) {
      const position = this.lastEventId.get(workspaceId);
      if (position && isNewerStreamId(position, frame.streamId)) {
        if (!repeated) this.noticeGap();
        return;
      }
      this.lastEventId.set(workspaceId, frame.streamId);
    }
    if (!repeated) this.deliver(frame.event);
  }

  private forgetWorkspace(workspaceId: string) {
    this.followed.delete(workspaceId);
    this.lastEventId.delete(workspaceId);
  }

  private advanceTo(workspaceId: string, streamId: string) {
    const position = this.lastEventId.get(workspaceId);
    if (!position || isNewerStreamId(streamId, position)) this.lastEventId.set(workspaceId, streamId);
  }

  private remember(frame: string) {
    this.seenFrames.add(frame);
    if (this.seenFrames.size <= WebSocketClient.SEEN_FRAMES_LIMIT) return;
    const oldest = this.seenFrames.values().next().value;
    if (oldest) this.seenFrames.delete(oldest);
  }

  private noticeGap() {
    if (this.missedFrames) return;
    this.missedFrames = true;
    this.scheduleGapReport();
  }

  private scheduleGapReport() {
    this.stopGapTimer();
    if (!this.missedFrames || this.replays.size > 0 || this.ws?.readyState !== WebSocket.OPEN) return;
    const settled = WebSocketClient.GAP_SETTLE_MS + Math.random() * WebSocketClient.GAP_SPREAD_MS;
    const spaced = this.lastGapAt + WebSocketClient.GAP_SPACING_MS - performance.now();
    this.gapTimer = setTimeout(() => this.reportGap(), Math.max(settled, spaced));
  }

  private stopGapTimer() {
    if (!this.gapTimer) return;
    clearTimeout(this.gapTimer);
    this.gapTimer = null;
  }

  private settleGap() {
    this.stopGapTimer();
    this.missedFrames = false;
    this.lastGapAt = performance.now();
  }

  private reportGap() {
    if (!this.subscribedWorkspace) return;
    this.settleGap();
    this.deliver({ type: 'sync.refetch_required', workspace_id: this.subscribedWorkspace });
  }

  joinChannel(channel_id: string) {
    this.joinChannels([channel_id]);
  }

  // One frame for the whole set. A workspace with hundreds of channels used to
  // send hundreds of frames the moment it connected, which the gateway's flood
  // guard closed the socket over.
  joinChannels(channelIds: string[]) {
    const fresh = channelIds.filter((id) => !this.joinedChannels.has(id));
    for (const id of fresh) this.joinedChannels.add(id);
    if (fresh.length > 0) this.send({ type: 'channel.join', channel_ids: fresh });
  }

  rejoinChannel(channel_id: string) {
    this.joinedChannels.delete(channel_id);
    this.joinChannels([channel_id]);
  }

  leaveChannel(channel_id: string) {
    this.joinedChannels.delete(channel_id);
    this.send({ type: 'channel.leave', channel_id });
  }

  joinHuddle(huddle_id: string) {
    this.leavesInDoubt.delete(huddle_id);
    this.send({ type: 'huddle.join', huddle_id, ...this.replacing() });
  }

  leaveHuddle(huddle_id: string) {
    this.leavesInDoubt.set(huddle_id, Date.now());
    this.sendHuddleLeave(huddle_id);
    if (this.ws?.readyState === WebSocket.OPEN) this.probe();
  }

  private sendHuddleLeave(huddle_id: string) {
    this.send({ type: 'huddle.leave', huddle_id, ...this.replacing() });
  }

  private replacing() {
    const replaced = this.replacedConnectionId();
    return replaced ? { replaces_connection_id: replaced } : {};
  }

  private repeatLeavesInDoubt() {
    const heldSince = Date.now() - WebSocketClient.DEAD_SOCKET_HOLDS_PERSON_MS;
    for (const [huddleId, leftAt] of this.leavesInDoubt) {
      if (leftAt < heldSince) this.leavesInDoubt.delete(huddleId);
      else this.sendHuddleLeave(huddleId);
    }
  }

  on(type: string, handler: EventHandler) {
    if (!this.handlers.has(type)) {
      this.handlers.set(type, new Set());
    }
    this.handlers.get(type)!.add(handler);
    return () => this.handlers.get(type)?.delete(handler);
  }

  private dispatch(event: ServerEvent) {
    if (event.type === 'hello') this.connectionId = event.connection_id;

    const workspaceId = event.stream_workspace_id ?? this.subscribedWorkspace;
    if (event.stream_id && workspaceId) {
      this.receivePlaced(workspaceId, { event, streamId: event.stream_id });
      return;
    }

    if (event.type === 'sync.complete' || event.type === 'sync.refetch_required') {
      this.closeReplay(event.workspace_id);
    }
    if (event.type === 'sync.complete' && event.last_event_id) {
      this.advanceTo(event.workspace_id, event.last_event_id);
    }
    if (event.type === 'sync.refetch_required') this.settleGap();

    this.deliver(event);
  }

  private deliver(event: ServerEvent) {
    if (event.type === 'workspace.access_revoked') this.forgetWorkspace(event.workspace_id);
    const handlers = this.handlers.get(event.type);
    if (handlers) {
      handlers.forEach((h) => h(event));
    }
    const all = this.handlers.get('*');
    if (all) {
      all.forEach((h) => h(event));
    }
    globalEventBus.emit(event, this.instanceUrl);
  }
}

/** Redis stream ids are `<millis>-<seq>`; both halves compare as numbers. */
export function isNewerStreamId(candidate: string, current: string): boolean {
  const parse = (id: string): [number, number] | null => {
    const [ms, seq] = id.split('-');
    const a = Number(ms);
    const b = Number(seq);
    return Number.isFinite(a) && Number.isFinite(b) ? [a, b] : null;
  };
  const next = parse(candidate);
  const seen = parse(current);
  if (!next || !seen) return true;
  return next[0] !== seen[0] ? next[0] > seen[0] : next[1] > seen[1];
}

function compareStreamIds(a: string, b: string): number {
  if (isNewerStreamId(a, b)) return 1;
  return isNewerStreamId(b, a) ? -1 : 0;
}

function frameKey(workspaceId: string, { event, streamId }: PlacedFrame): string {
  return `${workspaceId} ${streamId} ${event.type}`;
}

export const wsClient = new WebSocketClient();
