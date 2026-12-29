import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import i18n from '@/lib/i18n';
import { useHuddleStore } from '@/stores/huddle';
import { HuddleBar } from './HuddleBar';

let activeHuddleChannels = new Map<string, { huddleId: string }>();

vi.mock('@/stores/workspace', () => ({
  useWorkspaceStore: (select: (state: unknown) => unknown) =>
    select({
      currentWorkspace: { id: 'ws-1', instanceUrl: 'http://localhost:3000' },
      currentUserId: 'u-1',
      activeHuddleChannels,
    }),
}));
const calls = vi.hoisted(() => ({ enabled: true }));
vi.mock('@/features/huddle/hooks/useCallsEnabled', () => ({ useCallsEnabled: () => calls.enabled }));
const start = vi.hoisted(() => ({ mutateAsync: vi.fn() }));
vi.mock('@/features/huddle/hooks/useHuddle', () => ({
  useStartHuddle: () => ({ isPending: false, mutateAsync: start.mutateAsync }),
}));

describe('HuddleBar', () => {
  beforeEach(() => {
    calls.enabled = true;
    activeHuddleChannels = new Map();
    useHuddleStore.setState({ active: null });
  });

  afterEach(async () => {
    await i18n.changeLanguage('en');
  });

  it('offers to start a huddle, or to join the one going on, in Japanese', async () => {
    await i18n.changeLanguage('ja');
    const { unmount } = render(<HuddleBar channelId="ch-1" />);
    expect(screen.getByRole('button', { name: '通話を開始' })).toHaveAttribute('data-tooltip', '通話を開始');
    unmount();

    activeHuddleChannels = new Map([['ch-1', { huddleId: 'h-1' }]]);
    render(<HuddleBar channelId="ch-1" />);
    expect(screen.getByRole('button', { name: '通話に参加' })).toBeInTheDocument();
  });

  it('marks a huddle it started as started here, and one it joined as not', async () => {
    start.mutateAsync.mockResolvedValue({ huddle_id: 'h-9', message_id: 'm-9' });
    const { unmount } = render(<HuddleBar channelId="ch-1" />);
    fireEvent.click(screen.getByRole('button', { name: 'Start huddle' }));
    await waitFor(() =>
      expect(useHuddleStore.getState().active).toMatchObject({ huddleId: 'h-9', startedHere: true }),
    );
    expect(start.mutateAsync).toHaveBeenCalledExactlyOnceWith({ channel_id: 'ch-1' });
    unmount();

    useHuddleStore.setState({ active: null });
    activeHuddleChannels = new Map([['ch-1', { huddleId: 'h-1' }]]);
    render(<HuddleBar channelId="ch-1" />);
    fireEvent.click(screen.getByRole('button', { name: 'Join huddle' }));
    expect(useHuddleStore.getState().active).toMatchObject({ huddleId: 'h-1', startedHere: false });
  });

  it('draws nothing when calls are off, not even for a huddle still going on', () => {
    calls.enabled = false;
    const { container, unmount } = render(<HuddleBar channelId="ch-1" />);
    expect(container).toBeEmptyDOMElement();
    unmount();

    activeHuddleChannels = new Map([['ch-1', { huddleId: 'h-1' }]]);
    expect(render(<HuddleBar channelId="ch-1" />).container).toBeEmptyDOMElement();
  });
});
