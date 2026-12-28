import { queryClient } from './queryClient';
import { logger } from './logger';
import { windowInUse } from './windowInUse';
import { QUERY_KEYS } from '@/shared/constants';

const OPEN_VIEWS = [
  QUERY_KEYS.messagesAll(),
  QUERY_KEYS.notificationsAll(),
  QUERY_KEYS.conversationsAll(),
  QUERY_KEYS.huddlesActive(),
];

const COUNTED_BY_EVENTS = [
  QUERY_KEYS.threadsAll(),
  QUERY_KEYS.followedThreadsAll(),
  QUERY_KEYS.channels(),
  QUERY_KEYS.unreadsAll(),
  QUERY_KEYS.sidebarAll(),
  QUERY_KEYS.laterAll(),
];

const KEPT_BY_LIVE_FRAMES = [
  QUERY_KEYS.workspaces(),
  QUERY_KEYS.listsAll(),
  QUERY_KEYS.customEmojiAll(),
  QUERY_KEYS.botAppsAll(),
  QUERY_KEYS.appHomeAll(),
  QUERY_KEYS.sentMessagesAll(),
];

function invalidate(keys: ReadonlyArray<readonly string[]>) {
  for (const queryKey of keys) queryClient.invalidateQueries({ queryKey });
}

export function backfillAfterReconnect() {
  logger.info(
    'realtimeBackfill',
    'backfillAfterReconnect',
    'invalidating messages/notifications/conversations',
  );
  invalidate(OPEN_VIEWS);
}

export function refetchAfterGap() {
  logger.info('realtimeBackfill', 'refetchAfterGap', 'invalidating everything a missed event could change');
  invalidate([...OPEN_VIEWS, ...COUNTED_BY_EVENTS, ...KEPT_BY_LIVE_FRAMES]);
  queryClient.invalidateQueries({
    queryKey: QUERY_KEYS.threadStateAll(),
    refetchType: windowInUse() ? 'active' : 'none',
  });
}

export function refetchAfterOfflineStart() {
  logger.info(
    'realtimeBackfill',
    'refetchAfterOfflineStart',
    'invalidating everything the start could not load',
  );
  void queryClient.invalidateQueries();
}
