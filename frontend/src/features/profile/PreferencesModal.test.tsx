import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/react';
import i18n from '@/lib/i18n';
import { PreferencesModal } from './PreferencesModal';

const workspace = vi.hoisted(() => ({ name: 'Dev Team' }));

vi.mock('@/features/notifications/PushNotificationsPanel', () => ({
  default: () => <div data-qa="push-panel" />,
}));
vi.mock('@/features/notifications/EmailNotificationsPanel', () => ({
  default: () => <div data-qa="email-panel" />,
}));
vi.mock('@/features/profile/ThemePicker', () => ({ default: () => <div data-qa="theme-panel" /> }));
vi.mock('@/features/profile/WorkspaceThemePicker', () => ({
  default: () => <div data-qa="workspace-theme-panel" />,
}));
vi.mock('@/features/profile/RegionPanel', () => ({ default: () => <div data-qa="region-panel" /> }));
vi.mock('@/features/profile/TextPicker', () => ({ default: () => <div data-qa="text-panel" /> }));
vi.mock('@/features/notifications/NotifyDefaultPanel', () => ({
  NotifyDefaultPanel: () => <div data-qa="notify-default" />,
}));
vi.mock('@/features/notifications/KeywordsPanel', () => ({
  KeywordsPanel: () => <div data-qa="notification-keywords" />,
}));
vi.mock('@/features/notifications/ScheduleEditor', () => ({
  ScheduleEditor: () => <div data-qa="notification-schedule" />,
}));
vi.mock('@/features/profile/TwoFactorPanel', () => ({ default: () => <div data-qa="security-panel" /> }));
vi.mock('@/features/profile/PasskeysPanel', () => ({ default: () => <div data-qa="passkeys-panel" /> }));
vi.mock('@/stores/workspace', () => ({
  useWorkspaceStore: (select: (state: unknown) => unknown) => select({ currentWorkspace: workspace }),
}));
vi.mock('@/features/profile/AccountPanel', () => ({ default: () => <div data-qa="account-panel" /> }));
vi.mock('@/features/profile/MessagesMediaPanel', () => ({
  default: () => <div data-qa="messages-media-panel" />,
}));
vi.mock('@/features/profile/MarkAsReadPanel', () => ({
  default: () => <div data-qa="mark-as-read-panel" />,
}));
vi.mock('@/features/profile/AdvancedPanel', () => ({ default: () => <div data-qa="advanced-panel" /> }));
vi.mock('@/features/profile/CalendarPanel', () => ({ default: () => <div data-qa="calendar-panel" /> }));

const selected = () => screen.getByRole('tab', { selected: true });

describe('PreferencesModal', () => {
  afterEach(async () => {
    workspace.name = 'Dev Team';
    await i18n.changeLanguage('en');
  });

  it('in Japanese names its sections, and keeps the workspace name as text', async () => {
    workspace.name = '<img src=x onerror="alert(1)"> <workspace>{{name}}</workspace>';
    await i18n.changeLanguage('ja');
    render(<PreferencesModal onClose={vi.fn()} />);

    expect(screen.getByRole('tablist', { name: '設定' })).toBeInTheDocument();
    expect(selected()).toHaveTextContent('通知');
    expect(screen.getByRole('tab', { name: 'セキュリティ' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'カレンダー' })).toBeInTheDocument();
    const scope = screen.getByTestId('notifications-scope');
    expect(scope).toHaveTextContent('この端末のプッシュ通知とデスクトップ通知を除き');
    expect(scope.querySelectorAll('strong')).toHaveLength(1);
    expect(scope.querySelector('strong')?.textContent).toBe(workspace.name);
    expect(scope.querySelector('img')).toBeNull();
  });

  it('shows one section at a time, chosen from the list', () => {
    render(<PreferencesModal onClose={vi.fn()} />);

    expect(selected()).toHaveTextContent('Notifications');
    expect(screen.getByTestId('notifications-scope')).toHaveTextContent('your settings in Dev Team');
    expect(screen.getByRole('tabpanel', { name: 'Notifications' })).toContainElement(
      screen.getByTestId('email-panel'),
    );
    expect(screen.queryByTestId('theme-panel')).toBeNull();

    fireEvent.click(screen.getByRole('tab', { name: 'Security' }));
    expect(screen.getByTestId('security-panel')).toBeInTheDocument();
    expect(screen.queryByTestId('email-panel')).toBeNull();
  });

  it('moves between sections with the arrow keys, Home and End', () => {
    render(<PreferencesModal initial="appearance" onClose={vi.fn()} />);
    const list = screen.getByRole('tablist', { name: 'Preferences' });

    expect(selected()).toHaveTextContent('Appearance');
    expect(selected()).toHaveAttribute('tabindex', '0');

    fireEvent.keyDown(list, { key: 'ArrowDown' });
    expect(selected()).toHaveTextContent('Messages & media');
    expect(selected()).toHaveFocus();
    expect(screen.getByTestId('messages-media-panel')).toBeInTheDocument();

    fireEvent.keyDown(list, { key: 'ArrowDown' });
    expect(selected()).toHaveTextContent('Language & region');
    expect(screen.getByTestId('region-panel')).toBeInTheDocument();

    fireEvent.keyDown(list, { key: 'ArrowDown' });
    expect(selected()).toHaveTextContent('Mark as read');
    expect(screen.getByTestId('mark-as-read-panel')).toBeInTheDocument();

    fireEvent.keyDown(list, { key: 'ArrowDown' });
    expect(selected()).toHaveTextContent('Account');
    expect(screen.getByTestId('account-panel')).toBeInTheDocument();

    fireEvent.keyDown(list, { key: 'ArrowDown' });
    expect(selected()).toHaveTextContent('Security');

    fireEvent.keyDown(list, { key: 'ArrowDown' });
    expect(selected()).toHaveTextContent('Calendar');
    expect(screen.getByTestId('calendar-panel')).toBeInTheDocument();

    fireEvent.keyDown(list, { key: 'ArrowDown' });
    expect(selected()).toHaveTextContent('Advanced');
    expect(screen.getByTestId('advanced-panel')).toBeInTheDocument();

    fireEvent.keyDown(list, { key: 'ArrowDown' });
    expect(selected()).toHaveTextContent('Notifications');

    fireEvent.keyDown(list, { key: 'End' });
    expect(selected()).toHaveTextContent('Advanced');

    fireEvent.keyDown(list, { key: 'Home' });
    expect(selected()).toHaveTextContent('Notifications');
    expect(screen.getByTestId('push-panel')).toBeInTheDocument();
  });
});
