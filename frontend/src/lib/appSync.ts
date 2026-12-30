import type { QueryClient } from '@tanstack/react-query';
import { globalEventBus } from './globalEventBus';
import { recoverWith } from './realtimeBackfill';
import { QUERY_KEYS } from '@/shared/constants';

export function syncAppFrames(queryClient: QueryClient): Array<() => void> {
  return [
    recoverWith({ keptByFrames: [QUERY_KEYS.botAppsAll(), QUERY_KEYS.appHomeAll()] }),
    globalEventBus.on('workspace.apps_changed', (event) => {
      queryClient.invalidateQueries({ queryKey: QUERY_KEYS.botApps(event.workspace_id) });
      queryClient.invalidateQueries({ queryKey: QUERY_KEYS.appHomeAll() });
      queryClient.invalidateQueries({
        predicate: ({ queryKey }) => queryKey[0] === 'channels' && queryKey[2] === 'message-shortcuts',
      });
    }),
    globalEventBus.on('views.home_changed', (event) => {
      queryClient.setQueryData(QUERY_KEYS.appHome(event.app_id), { app_id: event.app_id, home: event.home });
    }),
  ];
}
