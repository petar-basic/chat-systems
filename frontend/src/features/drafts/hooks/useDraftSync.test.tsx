import { describe, it, expect, vi, beforeEach } from 'vitest';
import { renderHook } from '@testing-library/react';
import { globalEventBus } from '@/lib/globalEventBus';
import { reconcileDrafts } from '../draftSync';
import { useDraftSync } from './useDraftSync';

vi.mock('../draftSync', () => ({
  reconcileDrafts: vi.fn(() => Promise.resolve()),
  watchDraftChanges: () => () => undefined,
}));

const caughtUp = (workspaceId: string) =>
  globalEventBus.emit({ type: 'sync.complete', workspace_id: workspaceId, replayed: 0, last_event_id: null });
const missedSomething = (workspaceId: string) =>
  globalEventBus.emit({ type: 'sync.refetch_required', workspace_id: workspaceId });

describe('useDraftSync', () => {
  beforeEach(() => {
    vi.mocked(reconcileDrafts).mockClear();
  });

  it('reconciles on opening, after a replay and after a gap, for its own workspace only', () => {
    const { unmount } = renderHook(() => useDraftSync('w1', 'https://one.test'));
    expect(reconcileDrafts).toHaveBeenCalledTimes(1);

    missedSomething('w2');
    caughtUp('w2');
    expect(reconcileDrafts).toHaveBeenCalledTimes(1);

    missedSomething('w1');
    expect(reconcileDrafts).toHaveBeenCalledTimes(2);
    expect(reconcileDrafts).toHaveBeenLastCalledWith('https://one.test', 'w1');

    caughtUp('w1');
    expect(reconcileDrafts).toHaveBeenCalledTimes(3);

    unmount();
    missedSomething('w1');
    caughtUp('w1');
    expect(reconcileDrafts).toHaveBeenCalledTimes(3);
  });
});
