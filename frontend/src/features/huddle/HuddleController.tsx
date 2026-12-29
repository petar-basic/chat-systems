import { useCallback, useEffect, useRef } from 'react';
import { globalEventBus } from '@/lib/globalEventBus';
import { instanceManager } from '@/lib/instances';
import { getApiForInstance } from '@/shared/hooks/useCurrentApi';
import { useWorkspaceStore } from '@/stores/workspace';
import { useHuddleStore, type ActiveHuddle } from '@/stores/huddle';
import { logger } from '@/lib/logger';
import type { LocalMedia, MediaHandlers } from './lib/huddleMedia';
import { openSfu } from './lib/openSfu';
import type { SfuTransport } from './lib/SfuTransport';
import { acquireCamera, acquireLocalAudio, acquireScreen, micErrorLabel, stopStream } from '@/lib/media';
import { toast } from '@/shared/components/Toast';
import i18n from '@/lib/i18n';
import { BackgroundProcessor } from './lib/backgroundProcessor';
import { HuddleWindow } from './components/HuddleWindow';
import { IncomingCallRing } from './components/IncomingCallRing';
import { drawBoard } from './lib/drawing';
import { mirrorOnDesktop } from './lib/drawOverlay';
import { useHuddleInBackground } from './hooks/useHuddleInBackground';

export interface HuddleControls {
  toggleMute: () => void;
  toggleCamera: () => void;
  toggleScreen: () => void;
  toggleDrawing: () => void;
  toggleHand: () => void;
  toggleBackground: () => void;
  sendReaction: (emoji: string) => void;
  leave: () => void;
  selectMic: (deviceId: string) => void;
  selectCamera: (deviceId: string) => void;
  selectSpeaker: (deviceId: string) => void;
}

const wsFor = (active: ActiveHuddle) => instanceManager.get(active.instanceUrl).ws;

const isOver = (call: ActiveHuddle) => useHuddleStore.getState().active !== call;

const joinMessage = (active: ActiveHuddle) => {
  const replaced = wsFor(active).replacedConnectionId();
  return {
    type: 'huddle.join',
    huddle_id: active.huddleId,
    ...(replaced ? { replaces_connection_id: replaced } : {}),
  };
};

const cancelHuddle = (started: ActiveHuddle) =>
  getApiForInstance(started.instanceUrl)
    .typed((c) =>
      c.POST('/workspaces/{ws_id}/huddles/{huddle_id}/cancel', {
        params: { path: { ws_id: started.workspaceId, huddle_id: started.huddleId } },
      }),
    )
    .catch((err: unknown) => logger.error('HuddleController', 'cancel', err));

export function HuddleController() {
  const active = useHuddleStore((s) => s.active);
  const incomingCalls = useHuddleStore((s) => s.incomingCalls);

  const transportRef = useRef<SfuTransport | null>(null);
  const micStreamRef = useRef<MediaStream | null>(null);
  const camTrackRef = useRef<MediaStreamTrack | null>(null);
  const screenTrackRef = useRef<MediaStreamTrack | null>(null);
  const overlayRef = useRef<(() => void) | null>(null);
  const processedTrackRef = useRef<MediaStreamTrack | null>(null);
  const bgProcessorRef = useRef<BackgroundProcessor | null>(null);
  const joinedRef = useRef(false);
  const rejoiningRef = useRef(false);
  const rejoinRef = useRef<(() => void) | null>(null);

  useHuddleInBackground();

  const localMedia = useCallback((): LocalMedia => {
    const store = useHuddleStore.getState();
    return {
      audio: micStreamRef.current?.getAudioTracks()[0] ?? null,
      camera: store.localCameraOn
        ? store.background === 'blur' && processedTrackRef.current
          ? processedTrackRef.current
          : camTrackRef.current
        : null,
      screen: store.localSharing ? screenTrackRef.current : null,
    };
  }, []);

  const announceLocalState = useCallback((to: 'everyone' | 'newcomer') => {
    const a = useHuddleStore.getState().active;
    if (!a) return;
    const ws = wsFor(a);
    const st = useHuddleStore.getState();
    const offToo = to === 'everyone';
    if (offToo || st.localMuted)
      ws.send({ type: 'huddle.mute', huddle_id: a.huddleId, audio_muted: st.localMuted });
    if (offToo || st.localCameraOn)
      ws.send({ type: 'huddle.camera', huddle_id: a.huddleId, camera_on: st.localCameraOn });
    if (offToo || st.localSharing)
      ws.send({ type: 'huddle.screenshare', huddle_id: a.huddleId, sharing: st.localSharing });
    if (st.localSharing && !st.localDrawing)
      ws.send({ type: 'huddle.drawing', huddle_id: a.huddleId, enabled: false });
    if (offToo || st.localHandRaised)
      ws.send({ type: 'huddle.hand', huddle_id: a.huddleId, raised: st.localHandRaised });
  }, []);

  useEffect(() => {
    const offRing = globalEventBus.on('huddle.ring', (event) => {
      const store = useHuddleStore.getState();
      if (store.active?.huddleId === event.huddle_id) return;
      const instanceUrl = useWorkspaceStore.getState().currentWorkspace?.instanceUrl;
      if (!instanceUrl) return;
      store.addIncomingCall({
        huddleId: event.huddle_id,
        fromUserId: event.from_user_id,
        workspaceId: event.workspace_id,
        instanceUrl,
      });
    });
    const offEnded = globalEventBus.on('huddle.ended', (event) =>
      useHuddleStore.getState().removeIncomingCall(event.huddle_id),
    );
    return () => {
      offRing();
      offEnded();
    };
  }, []);

  useEffect(() => {
    if (!active) return;
    let cancelled = false;
    let oursToCancel = !!active.startedHere;
    const ws = wsFor(active);
    const send = (msg: Record<string, unknown>) => ws.send(msg);

    const over = () => cancelled || isOver(active);

    const leaveWith = (reason: string) => {
      if (over()) return;
      toast.error(reason);
      useHuddleStore.getState().setActive(null);
    };

    const handlers: MediaHandlers = {
      onTrack: (peerId, remote, kind) => {
        if (!over()) useHuddleStore.getState().setParticipantStream(peerId, kind, remote);
      },
      onSpeakers: (userIds) => {
        if (!over()) useHuddleStore.getState().setSpeakers(userIds);
      },
      onDisconnected: (why) =>
        leaveWith(
          i18n.t(why === 'elsewhere' ? 'huddle:errors.openedElsewhere' : 'huddle:errors.connectionLost'),
        ),
    };

    const start = async () => {
      let iceServers: RTCIceServer[];
      try {
        const res = await getApiForInstance(active.instanceUrl).typed((c) =>
          c.GET('/workspaces/{ws_id}/ice-servers', { params: { path: { ws_id: active.workspaceId } } }),
        );
        iceServers = res.ice_servers.map((server) => ({
          urls: server.urls,
          username: server.username ?? undefined,
          credential: server.credential ?? undefined,
        }));
      } catch (err) {
        // Joining anyway leaves only host candidates, which connects on a LAN
        // and nowhere else — a call that fails silently is worse than one that
        // says it could not start.
        logger.error('HuddleController', 'ice-servers', err);
        leaveWith(i18n.t('huddle:errors.setupFailed'));
        return;
      }
      if (cancelled) return;

      if (iceServers.length === 0) {
        logger.warn('HuddleController', 'ice-servers', 'no ICE servers configured');
      }

      let stream: MediaStream;
      try {
        stream = await acquireLocalAudio(useHuddleStore.getState().devices.micId);
      } catch (err) {
        logger.error('HuddleController', 'getUserMedia', err);
        leaveWith(micErrorLabel(err));
        return;
      }
      if (cancelled) {
        stopStream(stream);
        return;
      }

      micStreamRef.current = stream;
      useHuddleStore.getState().setLocalStream(stream);

      send(joinMessage(active));
      joinedRef.current = true;
      oursToCancel = false;
      announceLocalState('everyone');

      let transport: SfuTransport;
      try {
        transport = await openSfu(active, iceServers, handlers);
      } catch (err) {
        logger.error('HuddleController', 'sfu', err);
        leaveWith(i18n.t('huddle:errors.connectFailed'));
        return;
      }
      if (over()) {
        transport.close();
        return;
      }

      transportRef.current = transport;
      transport.setMuted(useHuddleStore.getState().localMuted);
      transport.setTrack('audio', localMedia().audio);
      useHuddleStore.getState().setConnected(true);
    };

    void start();

    const offReconnect = ws.addReconnectListener(() => rejoinRef.current?.());

    const unsubs = [
      globalEventBus.on('huddle.full', (event) => {
        if (event.huddle_id !== active.huddleId) return;
        joinedRef.current = false;
        leaveWith(i18n.t('huddle:errors.full', { limit: event.limit }));
      }),
      globalEventBus.on('huddle.ended', (event) => {
        if (event.huddle_id !== active.huddleId) return;
        joinedRef.current = false;
        oursToCancel = false;
        leaveWith(i18n.t('huddle:errors.ended'));
      }),
      globalEventBus.on('huddle.members', (event) => {
        if (event.huddle_id !== active.huddleId) return;
        for (const uid of event.user_ids) {
          if (uid === active.selfUserId) continue;
          useHuddleStore.getState().upsertParticipant(uid);
        }
      }),
      globalEventBus.on('huddle.member_joined', (event) => {
        if (event.huddle_id !== active.huddleId || event.user_id === active.selfUserId) return;
        const alreadyHere = event.user_id in useHuddleStore.getState().participants;
        useHuddleStore.getState().upsertParticipant(event.user_id);
        if (!alreadyHere) transportRef.current?.announceTracks(event.user_id);
        announceLocalState('newcomer');
      }),
      globalEventBus.on('huddle.member_left', (event) => {
        if (event.huddle_id !== active.huddleId) return;
        useHuddleStore.getState().removeParticipant(event.user_id);
        drawBoard.clear(event.user_id);
      }),
      globalEventBus.on('huddle.mute', (event) => {
        if (event.huddle_id !== active.huddleId || event.user_id === active.selfUserId) return;
        useHuddleStore.getState().setParticipantMuted(event.user_id, event.audio_muted);
      }),
      globalEventBus.on('huddle.camera', (event) => {
        if (event.huddle_id !== active.huddleId || event.user_id === active.selfUserId) return;
        useHuddleStore.getState().setParticipantCamera(event.user_id, event.camera_on);
      }),
      globalEventBus.on('huddle.screenshare', (event) => {
        if (event.huddle_id !== active.huddleId || event.user_id === active.selfUserId) return;
        useHuddleStore.getState().setParticipantSharing(event.user_id, event.sharing);
        if (!event.sharing) drawBoard.clear(event.user_id);
      }),
      globalEventBus.on('huddle.drawing', (event) => {
        if (event.huddle_id !== active.huddleId || event.user_id === active.selfUserId) return;
        useHuddleStore.getState().setParticipantDrawing(event.user_id, event.enabled);
      }),
      globalEventBus.on('huddle.draw', (event) => {
        if (event.huddle_id !== active.huddleId || event.user_id === active.selfUserId) return;
        drawBoard.apply(event.sharer_id, event.user_id, event.stroke, event.points, event.done);
      }),
      globalEventBus.on('huddle.hand', (event) => {
        if (event.huddle_id !== active.huddleId || event.user_id === active.selfUserId) return;
        useHuddleStore.getState().setParticipantHand(event.user_id, event.raised);
      }),
      globalEventBus.on('huddle.reaction', (event) => {
        if (event.huddle_id !== active.huddleId || event.user_id === active.selfUserId) return;
        const id = crypto.randomUUID();
        useHuddleStore.getState().addReaction({ id, userId: event.user_id, emoji: event.emoji });
        window.setTimeout(() => useHuddleStore.getState().removeReaction(id), 2400);
      }),
    ];

    return () => {
      cancelled = true;
      const joined = joinedRef.current;
      joinedRef.current = false;
      offReconnect();
      for (const off of unsubs) off();
      if (joined) send({ type: 'huddle.leave', huddle_id: active.huddleId });
      else if (oursToCancel) void cancelHuddle(active);
      transportRef.current?.close();
      transportRef.current = null;
      bgProcessorRef.current?.stop();
      bgProcessorRef.current = null;
      processedTrackRef.current?.stop();
      processedTrackRef.current = null;
      camTrackRef.current?.stop();
      camTrackRef.current = null;
      screenTrackRef.current?.stop();
      screenTrackRef.current = null;
      overlayRef.current?.();
      overlayRef.current = null;
      drawBoard.clear();
      stopStream(micStreamRef.current);
      micStreamRef.current = null;
      const store = useHuddleStore.getState();
      stopStream(store.localStream);
      store.setLocalStream(null);
      store.setLocalVideoStream(null);
      store.setLocalScreenStream(null);
      store.setLocalMuted(false);
      store.setLocalCamera(false);
      store.setLocalSharing(false);
      store.setLocalDrawing(true);
      store.setLocalHand(false);
      store.resetParticipants();
      store.setConnected(false);
    };
  }, [active, announceLocalState, localMedia]);

  const toggleMute = useCallback(() => {
    const a = useHuddleStore.getState().active;
    if (!a) return;
    const next = !useHuddleStore.getState().localMuted;
    transportRef.current?.setMuted(next);
    useHuddleStore.getState().setLocalMuted(next);
    wsFor(a).send({ type: 'huddle.mute', huddle_id: a.huddleId, audio_muted: next });
  }, []);

  // Camera and screen ride their own transceivers, so sharing never costs the
  // person their face: both go out at once, the way Slack does it.
  const updateVideoOutput = useCallback(() => {
    const transport = transportRef.current;
    if (!transport) return;
    const store = useHuddleStore.getState();
    const { camera, screen } = localMedia();

    transport.setTrack('camera', camera);
    transport.setTrack('screen', screen);
    store.setLocalVideoStream(camera ? new MediaStream([camera]) : null);
    store.setLocalScreenStream(screen ? new MediaStream([screen]) : null);
  }, [localMedia]);

  const startBlur = useCallback(async () => {
    const a = useHuddleStore.getState().active;
    if (!a || !camTrackRef.current) return;
    const processor = bgProcessorRef.current ?? new BackgroundProcessor();
    bgProcessorRef.current = processor;
    try {
      const processed = await processor.start(camTrackRef.current);
      if (isOver(a)) {
        processed.stop();
        processor.stop();
        return;
      }
      processedTrackRef.current = processed;
      updateVideoOutput();
    } catch (err) {
      if (isOver(a)) {
        processor.stop();
        return;
      }
      logger.error('HuddleController', 'startBlur', err);
      useHuddleStore.getState().setBackground('none');
      updateVideoOutput();
    }
  }, [updateVideoOutput]);

  const stopBlur = useCallback(() => {
    bgProcessorRef.current?.stop();
    processedTrackRef.current?.stop();
    processedTrackRef.current = null;
  }, []);

  const rejoin = useCallback(() => {
    const a = useHuddleStore.getState().active;
    if (!a || !joinedRef.current || rejoiningRef.current) return;
    rejoiningRef.current = true;
    try {
      useHuddleStore.getState().resetParticipants();
      transportRef.current?.announceTracks();
      wsFor(a).send(joinMessage(a));
      announceLocalState('everyone');
    } finally {
      rejoiningRef.current = false;
    }
  }, [announceLocalState]);

  useEffect(() => {
    rejoinRef.current = rejoin;
  }, [rejoin]);

  const toggleCamera = useCallback(async () => {
    const a = useHuddleStore.getState().active;
    if (!a || !transportRef.current) return;
    const store = useHuddleStore.getState();

    if (store.localCameraOn) {
      stopBlur();
      camTrackRef.current?.stop();
      camTrackRef.current = null;
      useHuddleStore.getState().setLocalCamera(false);
      updateVideoOutput();
      wsFor(a).send({ type: 'huddle.camera', huddle_id: a.huddleId, camera_on: false });
      return;
    }

    try {
      const camStream = await acquireCamera(store.devices.cameraId);
      if (isOver(a)) {
        stopStream(camStream);
        return;
      }
      camTrackRef.current = camStream.getVideoTracks()[0];
      useHuddleStore.getState().setLocalCamera(true);
      if (useHuddleStore.getState().background === 'blur') {
        await startBlur();
        if (isOver(a)) return;
      } else {
        updateVideoOutput();
      }
      wsFor(a).send({ type: 'huddle.camera', huddle_id: a.huddleId, camera_on: true });
    } catch (err) {
      logger.error('HuddleController', 'toggleCamera', err);
    }
  }, [startBlur, stopBlur, updateVideoOutput]);

  const stopScreenShare = useCallback(() => {
    const a = useHuddleStore.getState().active;
    screenTrackRef.current?.stop();
    screenTrackRef.current = null;
    overlayRef.current?.();
    overlayRef.current = null;
    useHuddleStore.getState().setLocalSharing(false);
    updateVideoOutput();
    if (!a) return;
    drawBoard.clear(a.selfUserId);
    wsFor(a).send({ type: 'huddle.screenshare', huddle_id: a.huddleId, sharing: false });
  }, [updateVideoOutput]);

  const toggleScreen = useCallback(async () => {
    const a = useHuddleStore.getState().active;
    if (!a || !transportRef.current) return;
    if (useHuddleStore.getState().localSharing) {
      stopScreenShare();
      return;
    }
    try {
      const screenStream = await acquireScreen();
      if (isOver(a)) {
        stopStream(screenStream);
        return;
      }
      const track = screenStream.getVideoTracks()[0];
      screenTrackRef.current = track;
      track.onended = stopScreenShare;
      useHuddleStore.getState().setLocalDrawing(true);
      useHuddleStore.getState().setLocalSharing(true);
      updateVideoOutput();
      wsFor(a).send({ type: 'huddle.screenshare', huddle_id: a.huddleId, sharing: true });
      overlayRef.current = mirrorOnDesktop(track, a.selfUserId);
    } catch (err) {
      logger.error('HuddleController', 'toggleScreen', err);
    }
  }, [stopScreenShare, updateVideoOutput]);

  const toggleBackground = useCallback(async () => {
    const store = useHuddleStore.getState();
    const next = store.background === 'blur' ? 'none' : 'blur';
    store.setBackground(next);
    if (next === 'blur') {
      if (store.localCameraOn) await startBlur();
    } else {
      stopBlur();
      updateVideoOutput();
    }
  }, [startBlur, stopBlur, updateVideoOutput]);

  const selectMic = useCallback(async (deviceId: string) => {
    const a = useHuddleStore.getState().active;
    if (!a) return;
    useHuddleStore.getState().setDevice('micId', deviceId);
    try {
      const stream = await acquireLocalAudio(deviceId);
      if (isOver(a)) {
        stopStream(stream);
        return;
      }
      const old = micStreamRef.current;
      micStreamRef.current = stream;
      transportRef.current?.setTrack('audio', stream.getAudioTracks()[0] ?? null);
      useHuddleStore.getState().setLocalStream(stream);
      stopStream(old);
    } catch (err) {
      logger.error('HuddleController', 'selectMic', err);
    }
  }, []);

  const selectCamera = useCallback(
    async (deviceId: string) => {
      const a = useHuddleStore.getState().active;
      if (!a) return;
      useHuddleStore.getState().setDevice('cameraId', deviceId);
      if (!useHuddleStore.getState().localCameraOn) return;
      try {
        const camStream = await acquireCamera(deviceId);
        if (isOver(a)) {
          stopStream(camStream);
          return;
        }
        stopBlur();
        camTrackRef.current?.stop();
        camTrackRef.current = camStream.getVideoTracks()[0];
        if (useHuddleStore.getState().background === 'blur') {
          await startBlur();
        } else {
          updateVideoOutput();
        }
      } catch (err) {
        logger.error('HuddleController', 'selectCamera', err);
      }
    },
    [startBlur, stopBlur, updateVideoOutput],
  );

  const selectSpeaker = useCallback((deviceId: string) => {
    useHuddleStore.getState().setDevice('speakerId', deviceId);
  }, []);

  const toggleDrawing = useCallback(() => {
    const a = useHuddleStore.getState().active;
    const store = useHuddleStore.getState();
    if (!a || !store.localSharing) return;
    const enabled = !store.localDrawing;
    store.setLocalDrawing(enabled);
    wsFor(a).send({ type: 'huddle.drawing', huddle_id: a.huddleId, enabled });
  }, []);

  const toggleHand = useCallback(() => {
    const a = useHuddleStore.getState().active;
    if (!a) return;
    const raised = !useHuddleStore.getState().localHandRaised;
    useHuddleStore.getState().setLocalHand(raised);
    wsFor(a).send({ type: 'huddle.hand', huddle_id: a.huddleId, raised });
  }, []);

  const sendReaction = useCallback((emoji: string) => {
    const a = useHuddleStore.getState().active;
    if (!a) return;
    wsFor(a).send({ type: 'huddle.reaction', huddle_id: a.huddleId, emoji });
    const id = crypto.randomUUID();
    useHuddleStore.getState().addReaction({ id, userId: a.selfUserId, emoji });
    window.setTimeout(() => useHuddleStore.getState().removeReaction(id), 2400);
  }, []);

  const leave = useCallback(() => useHuddleStore.getState().setActive(null), []);

  const controls: HuddleControls = {
    toggleMute,
    toggleCamera,
    toggleScreen,
    toggleDrawing,
    toggleHand,
    toggleBackground,
    sendReaction,
    leave,
    selectMic,
    selectCamera,
    selectSpeaker,
  };

  return (
    <>
      {active && <HuddleWindow controls={controls} />}
      {incomingCalls.map((call) => (
        <IncomingCallRing key={call.huddleId} call={call} />
      ))}
    </>
  );
}
