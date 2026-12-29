import { describe, it, expect, vi, afterEach } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import i18n from '@/lib/i18n';
import { useHuddleStore } from '@/stores/huddle';
import { HuddleStartButton } from './HuddleStartButton';

const calls = vi.hoisted(() => ({ enabled: true }));
vi.mock('@/features/huddle/hooks/useCallsEnabled', () => ({ useCallsEnabled: () => calls.enabled }));
const start = vi.hoisted(() => ({ mutateAsync: vi.fn() }));
vi.mock('@/features/huddle/hooks/useHuddle', () => ({
  useStartHuddle: () => ({ isPending: false, mutateAsync: start.mutateAsync }),
}));

describe('HuddleStartButton', () => {
  afterEach(async () => {
    calls.enabled = true;
    await i18n.changeLanguage('en');
  });

  it('names the button in Japanese', async () => {
    useHuddleStore.setState({ active: null });
    await i18n.changeLanguage('ja');
    render(
      <HuddleStartButton
        workspaceId="ws-1"
        instanceUrl="http://localhost:3000"
        partnerId="u-2"
        currentUserId="u-1"
      />,
    );
    expect(screen.getByRole('button', { name: '通話を開始' })).toHaveAttribute('data-tooltip', '通話を開始');
  });

  it('marks the huddle it starts as started here', async () => {
    useHuddleStore.setState({ active: null });
    start.mutateAsync.mockResolvedValue({ huddle_id: 'h-9', message_id: 'm-9' });
    render(
      <HuddleStartButton
        workspaceId="ws-1"
        instanceUrl="http://localhost:3000"
        partnerId="u-2"
        currentUserId="u-1"
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: 'Start huddle' }));
    await waitFor(() =>
      expect(useHuddleStore.getState().active).toEqual({
        huddleId: 'h-9',
        workspaceId: 'ws-1',
        instanceUrl: 'http://localhost:3000',
        selfUserId: 'u-1',
        scope: { kind: 'dm', partnerId: 'u-2' },
        startedHere: true,
      }),
    );
    useHuddleStore.setState({ active: null });
  });

  it('draws nothing when calls are off', () => {
    calls.enabled = false;
    const { container } = render(
      <HuddleStartButton
        workspaceId="ws-1"
        instanceUrl="http://localhost:3000"
        partnerId="u-2"
        currentUserId="u-1"
      />,
    );
    expect(container).toBeEmptyDOMElement();
  });
});
