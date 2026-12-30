import { queryClient } from './queryClient';
import { logger } from './logger';
import { windowInUse } from './windowInUse';

type QueryKeys = ReadonlyArray<readonly string[]>;

export interface Recovery {
  openViews?: QueryKeys;
  keptByFrames?: QueryKeys;
  readOnlyInUse?: QueryKeys;
}

const recoveries = new Set<Recovery>();

export function recoverWith(recovery: Recovery): () => void {
  recoveries.add(recovery);
  return () => {
    recoveries.delete(recovery);
  };
}

function invalidate(keys: QueryKeys = [], refetchType: 'active' | 'none' = 'active') {
  for (const queryKey of keys) queryClient.invalidateQueries({ queryKey, refetchType });
}

export function backfillAfterReconnect() {
  logger.info('realtimeBackfill', 'backfillAfterReconnect', 'invalidating the open views');
  for (const { openViews } of recoveries) invalidate(openViews);
}

export function refetchAfterGap() {
  logger.info('realtimeBackfill', 'refetchAfterGap', 'invalidating everything a missed event could change');
  for (const { openViews, keptByFrames, readOnlyInUse } of recoveries) {
    invalidate(openViews);
    invalidate(keptByFrames);
    invalidate(readOnlyInUse, windowInUse() ? 'active' : 'none');
  }
}

export function refetchAfterOfflineStart() {
  logger.info(
    'realtimeBackfill',
    'refetchAfterOfflineStart',
    'invalidating everything the start could not load',
  );
  void queryClient.invalidateQueries();
}
