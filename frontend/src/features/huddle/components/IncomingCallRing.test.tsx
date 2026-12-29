import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { act, render, screen } from '@testing-library/react';
import i18n from '@/lib/i18n';
import { playNotificationSound } from '@/lib/notifications';
import { useHuddleStore, type IncomingCall } from '@/stores/huddle';
import { useUserCache } from '@/stores/users';
import { IncomingCallRing, RING_GIVES_UP_AFTER_MS } from './IncomingCallRing';

vi.mock('@/lib/notifications', () => ({ playNotificationSound: vi.fn() }));

const hostile = '<img src=x onerror="alert(1)"> {{name}}';

describe('IncomingCallRing in Japanese', () => {
  beforeEach(async () => {
    useUserCache.setState({ users: new Map([['u-x', { id: 'u-x', display_name: hostile } as never]]) });
    await i18n.changeLanguage('ja');
  });
  afterEach(async () => {
    await i18n.changeLanguage('en');
  });

  it('names the caller as text and offers to join or decline', () => {
    render(
      <IncomingCallRing
        call={{
          huddleId: 'h-1',
          fromUserId: 'u-x',
          workspaceId: 'ws-1',
          instanceUrl: 'http://localhost:3000',
        }}
      />,
    );
    expect(screen.getByRole('heading', { name: '通話の着信' })).toBeInTheDocument();
    expect(screen.getByText(hostile)).toBeInTheDocument();
    expect(screen.getByText('通話を始めようとしています…')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '拒否' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '参加' })).toBeInTheDocument();
    expect(document.querySelector('[onerror]')).toBeNull();
  });
});

describe('IncomingCallRing that nobody answers', () => {
  const ring = (huddleId: string): IncomingCall => ({
    huddleId,
    fromUserId: 'u-x',
    workspaceId: 'ws-1',
    instanceUrl: 'http://localhost:3000',
  });
  const ringing = () => useHuddleStore.getState().incomingCalls.map((call) => call.huddleId);

  beforeEach(() => {
    vi.useFakeTimers();
    vi.mocked(playNotificationSound).mockClear();
    useHuddleStore.setState({ incomingCalls: [ring('h-1'), ring('h-2')] });
  });
  afterEach(() => {
    vi.useRealTimers();
    useHuddleStore.setState({ incomingCalls: [] });
  });

  it('gives up after a minute, having rung every three seconds, and leaves the other ring alone', () => {
    expect(RING_GIVES_UP_AFTER_MS).toBe(60_000);
    render(<IncomingCallRing call={ring('h-1')} />);

    act(() => vi.advanceTimersByTime(RING_GIVES_UP_AFTER_MS - 1));
    expect(ringing()).toEqual(['h-1', 'h-2']);
    expect(playNotificationSound).toHaveBeenCalledTimes(20);

    act(() => vi.advanceTimersByTime(1));
    expect(ringing()).toEqual(['h-2']);
  });

  it('gives up on nothing once it has been taken down', () => {
    const { unmount } = render(<IncomingCallRing call={ring('h-1')} />);
    act(() => vi.advanceTimersByTime(30_000));
    unmount();
    vi.mocked(playNotificationSound).mockClear();

    act(() => vi.advanceTimersByTime(RING_GIVES_UP_AFTER_MS));
    expect(ringing()).toEqual(['h-1', 'h-2']);
    expect(playNotificationSound).not.toHaveBeenCalled();
  });
});
