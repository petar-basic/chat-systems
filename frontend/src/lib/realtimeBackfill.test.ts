import { describe, it, expect, afterEach, beforeEach, vi } from 'vitest';
import { QueryObserver } from '@tanstack/react-query';
import { queryClient } from './queryClient';
import { backfillAfterReconnect, recoverWith, refetchAfterGap } from './realtimeBackfill';
import { QUERY_KEYS } from '@/shared/constants';

describe('realtimeBackfill', () => {
  let leave: Array<() => void> = [];

  beforeEach(() => {
    leave = [
      recoverWith({
        openViews: [QUERY_KEYS.messagesAll()],
        keptByFrames: [QUERY_KEYS.channels()],
        readOnlyInUse: [QUERY_KEYS.threadStateAll()],
      }),
      recoverWith({ keptByFrames: [QUERY_KEYS.listsAll()] }),
    ];
  });

  afterEach(() => {
    for (const off of leave) off();
    queryClient.clear();
    vi.restoreAllMocks();
  });

  it('after a gap too long to replay, marks what every feature registered as stale, and stops once it leaves', () => {
    const missed = [QUERY_KEYS.messages('c1'), QUERY_KEYS.list('l1')];
    for (const key of missed) queryClient.setQueryData(key, { cached: true });
    queryClient.setQueryData(QUERY_KEYS.currentUser(), { cached: true });

    refetchAfterGap();

    for (const key of missed) {
      expect(queryClient.getQueryState(key)?.isInvalidated, JSON.stringify(key)).toBe(true);
    }
    expect(queryClient.getQueryState(QUERY_KEYS.currentUser())?.isInvalidated).toBe(false);

    for (const off of leave) off();
    for (const key of missed) queryClient.setQueryData(key, { cached: true });
    refetchAfterGap();
    for (const key of missed) {
      expect(queryClient.getQueryState(key)?.isInvalidated, JSON.stringify(key)).toBe(false);
    }
  });

  it.each([
    { where: 'only marks the open thread stale while the window is not in use', focused: false, reads: 0 },
    { where: 'reads the open thread again while the window is in use', focused: true, reads: 1 },
  ])('after a gap, $where', async ({ focused, reads }) => {
    vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('visible');
    vi.spyOn(document, 'hasFocus').mockReturnValue(focused);
    const readThread = vi.fn().mockResolvedValue({ unread_count: 0 });
    const key = QUERY_KEYS.threadState('m1');
    queryClient.setQueryData(key, { unread_count: 0 });
    const stopWatching = new QueryObserver(queryClient, {
      queryKey: key,
      queryFn: readThread,
      staleTime: Infinity,
    }).subscribe(() => undefined);

    refetchAfterGap();

    expect(queryClient.getQueryState(key)?.isInvalidated).toBe(true);
    await vi.waitFor(() => expect(queryClient.isFetching()).toBe(0));
    expect(readThread).toHaveBeenCalledTimes(reads);
    stopWatching();
  });

  it('after a replayed reconnect, leaves the counters to the replayed events', () => {
    queryClient.setQueryData(QUERY_KEYS.messages('c1'), { cached: true });
    queryClient.setQueryData(QUERY_KEYS.channelsUnread('w1'), { cached: true });

    backfillAfterReconnect();

    expect(queryClient.getQueryState(QUERY_KEYS.messages('c1'))?.isInvalidated).toBe(true);
    expect(
      queryClient.getQueryState(QUERY_KEYS.channelsUnread('w1'))?.isInvalidated,
      'a refetched count that already includes a replayed message would be bumped by it again',
    ).toBe(false);
  });
});
