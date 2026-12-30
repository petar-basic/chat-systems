import type { ReactNode } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { renderHook } from '@testing-library/react';
import { QueryClientProvider, QueryObserver } from '@tanstack/react-query';
import { globalEventBus } from './globalEventBus';
import { queryClient } from './queryClient';
import { applyReadState } from './readState';
import { useWebSocketQuerySync } from './wsQuerySync';
import { useWorkspaceStore, type Workspace } from '@/stores/workspace';
import { QUERY_KEYS } from '@/shared/constants';

const wrapper = ({ children }: { children: ReactNode }) => (
  <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
);

describe('useWebSocketQuerySync after a gap', () => {
  beforeEach(() => {
    useWorkspaceStore.setState({
      currentWorkspace: { id: 'ws-1' } as Workspace,
      unreadChannels: new Set(),
      mentionChannels: new Set(),
      unreadCounts: {},
      mentionCounts: {},
      unreadConversations: new Set(),
    });
  });
  afterEach(() => {
    queryClient.clear();
  });

  it('marks everything a missed event could have changed as stale', () => {
    const missed = [
      QUERY_KEYS.messages('c1'),
      QUERY_KEYS.channelPins('c1'),
      QUERY_KEYS.channelsUnread('w1'),
      QUERY_KEYS.unreads('w1'),
      QUERY_KEYS.sidebar('w1'),
      QUERY_KEYS.unreadThreads('w1'),
      QUERY_KEYS.threadState('m1'),
      QUERY_KEYS.notificationUnreadCount('w1'),
      QUERY_KEYS.later('w1'),
      QUERY_KEYS.workspacesList('https://one.test'),
      QUERY_KEYS.workspaceChannels('w1'),
      QUERY_KEYS.workspaceMembers('w1'),
      QUERY_KEYS.formerMembers('w1'),
      QUERY_KEYS.inviteRequests('w1'),
      QUERY_KEYS.channelLists('w1', 'c1'),
      QUERY_KEYS.list('l1'),
      QUERY_KEYS.listItems('l1'),
      QUERY_KEYS.listComments('i1'),
      QUERY_KEYS.customEmoji('w1'),
      QUERY_KEYS.botApps('w1'),
      QUERY_KEYS.activeApps('w1'),
      QUERY_KEYS.appHome('a1'),
      QUERY_KEYS.sentMessages('w1'),
    ];
    for (const key of missed) queryClient.setQueryData(key, { cached: true });
    const { unmount } = renderHook(() => useWebSocketQuerySync(), { wrapper });

    globalEventBus.emit({ type: 'sync.refetch_required', workspace_id: 'ws-1' });

    for (const key of missed) {
      expect(queryClient.getQueryState(key)?.isInvalidated, JSON.stringify(key)).toBe(true);
    }
    unmount();
  });

  it('shows a channel unread again when the server answers with the same counts as before', async () => {
    const fetchUnread = vi.fn(async () => ({
      channel_ids: ['ch-1'],
      counts: [{ channel_id: 'ch-1', unread_count: 1, mention_count: 0 }],
    }));
    const stopWatching = new QueryObserver(queryClient, {
      queryKey: QUERY_KEYS.channelsUnread('ws-1'),
      queryFn: fetchUnread,
    }).subscribe(() => undefined);
    await vi.waitFor(() => expect(queryClient.getQueryData(QUERY_KEYS.channelsUnread('ws-1'))).toBeDefined());
    applyReadState(queryClient, { channel_id: 'ch-1', unread_count: 0, mention_count: 0 });
    const { unmount } = renderHook(() => useWebSocketQuerySync(), { wrapper });
    expect(useWorkspaceStore.getState().unreadCounts).toEqual({});

    globalEventBus.emit({ type: 'sync.refetch_required', workspace_id: 'ws-1' });

    await vi.waitFor(() => expect(useWorkspaceStore.getState().unreadCounts).toEqual({ 'ch-1': 1 }));
    expect(useWorkspaceStore.getState().unreadChannels.has('ch-1')).toBe(true);
    unmount();
    stopWatching();
  });
});
