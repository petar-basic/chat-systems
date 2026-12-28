import { useEffect, useRef } from 'react';
import { useNavigate } from 'react-router';
import { instanceManager } from '@/lib/instances';
import { inPhoneApp } from '@/lib/phoneApp';
import { logger } from '@/lib/logger';
import { whenNotificationsAllowed } from '@/lib/notifications';
import { onOpenedByPush, registerPhonePush, takeOpenedByPush, type OpenedByPush } from '@/lib/phonePush';
import { useInstanceStore } from '@/stores/instances';
import { useHuddleStore } from '@/stores/huddle';

function registerAll() {
  for (const { url } of useInstanceStore.getState().instances) {
    registerPhonePush(url, instanceManager.get(url).api).catch((err: unknown) =>
      logger.error('PhonePush', 'register', err),
    );
  }
}

export function PhonePush() {
  const navigate = useNavigate();
  const go = useRef(navigate);
  const servers = useInstanceStore((s) => s.instances.map((i) => i.url).join(' '));

  useEffect(() => {
    go.current = navigate;
  }, [navigate]);

  useEffect(() => {
    if (!inPhoneApp || !servers) return;
    registerAll();
  }, [servers]);

  useEffect(() => {
    if (!inPhoneApp) return;
    let gone = false;
    let stop: (() => void) | null = null;

    const open = (opened: OpenedByPush | null) => {
      if (!opened) return;
      const server = instanceManager.normalize(opened.server);
      const instance = useInstanceStore.getState().instances.find((i) => i.url === server);
      if (!instance) return;
      useInstanceStore.getState().setActiveInstance(server);
      void go.current(opened.path);
      const ring = opened.huddle;
      if (!ring?.from_user_id) return;
      const huddle = useHuddleStore.getState();
      if (huddle.active?.huddleId === ring.huddle_id) return;
      huddle.removeIncomingCall(ring.huddle_id);
      huddle.setActive({
        huddleId: ring.huddle_id,
        workspaceId: ring.workspace_id,
        instanceUrl: server,
        selfUserId: instance.user.id,
        scope: { kind: 'dm', partnerId: ring.from_user_id },
      });
    };
    const take = () => {
      takeOpenedByPush()
        .then((opened) => {
          if (!gone) open(opened);
        })
        .catch((err: unknown) => logger.error('PhonePush', 'takeOpened', err));
    };
    const onVisible = () => {
      if (document.visibilityState !== 'visible') return;
      take();
      registerAll();
    };

    take();
    onOpenedByPush(take)
      .then((listener) => {
        if (gone) void listener.unregister();
        else stop = () => void listener.unregister();
      })
      .catch((err: unknown) => logger.error('PhonePush', 'listen', err));
    const unsubscribe = whenNotificationsAllowed(registerAll);
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      gone = true;
      stop?.();
      unsubscribe();
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, []);

  return null;
}
