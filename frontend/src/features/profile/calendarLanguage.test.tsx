import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, within } from '@testing-library/react';
import i18n from '@/lib/i18n';
import { formatDateTime } from '@/lib/datetime';
import CalendarPanel from './CalendarPanel';
import type { CalendarState } from './hooks/useCalendars';

const HOSTILE = '<img src=x onerror="alert(1)"> {{name}}';
let calendars: CalendarState[] = [];

vi.mock('@/stores/workspace', () => ({
  useWorkspaceStore: (select: (state: unknown) => unknown) => select({ currentWorkspace: { id: 'w-1' } }),
}));
vi.mock('@/features/workspace/data', () => ({
  useAppActions: () => ({
    connect: { mutate: vi.fn(), isPending: false },
    disconnect: { mutate: vi.fn(), isPending: false },
  }),
}));
vi.mock('./hooks/useCalendars', () => ({
  useCalendars: () => ({ data: { data: calendars }, isLoading: false, isError: false, refetch: vi.fn() }),
  useUpdateCalendar: () => ({ mutate: vi.fn() }),
}));

const settings = {
  status: true,
  reminders: true,
  agenda: true,
  agenda_at: '09:00',
  last_synced_at: null,
  last_error: null,
};

const WORDS = {
  en: {
    intro:
      "Connect your calendar to show when you're in a meeting, get a reminder a minute before each one and your schedule every morning. Teammates see your status, never your events.",
    notSetUp: 'Ask a workspace admin to set this up in Apps.',
    notConnected: 'Not connected',
    connect: 'Connect',
    disconnect: 'Disconnect',
    status: [
      "Show when I'm in a meeting",
      "Sets your status during meetings and shows you away when you're out of office. A status you set yourself is never replaced.",
    ],
    reminders: [
      'Remind me a minute before',
      "A message before each event you've accepted, with a button to join the call.",
    ],
    agenda: ['Send my schedule each morning', "The day's events in one message, on days that have any."],
    agendaAt: ['Send at', 'In your time zone.'],
    synced: (at: string) => `Last synced ${at}`,
    syncing: 'Getting your events…',
    syncFailed: (error: string) => `Couldn't sync: ${error}`,
  },
  ja: {
    intro:
      'カレンダーを接続すると、会議中であることを表示したり、予定の 1 分前にリマインダーを受け取ったり、毎朝その日の予定を受け取ったりできます。ほかのメンバーに見えるのはあなたのステータスだけで、予定の中身は見えません。',
    notSetUp: 'ワークスペースの管理者に、「アプリ」での設定を頼んでください。',
    notConnected: '未接続',
    connect: '接続',
    disconnect: '接続を解除',
    status: [
      '会議中であることを表示する',
      '会議の間はステータスを設定し、不在の予定がある間は離席中と表示します。自分で設定したステータスが置き換えられることはありません。',
    ],
    reminders: [
      '予定の 1 分前に知らせる',
      '出席すると回答した予定の前に、通話に参加するボタン付きのメッセージが届きます。',
    ],
    agenda: [
      '毎朝その日の予定を送る',
      'その日の予定を 1 件のメッセージにまとめて送ります。予定のない日は送りません。',
    ],
    agendaAt: ['送る時刻', 'あなたのタイムゾーンの時刻です。'],
    synced: (at: string) => `最終同期: ${at}`,
    syncing: '予定を取得しています…',
    syncFailed: (error: string) => `同期できませんでした: ${error}`,
  },
};

const card = (provider: string) => within(screen.getByTestId(`calendar-${provider}`));

describe.each(['en', 'ja'] as const)('CalendarPanel in %s', (language) => {
  const words = WORDS[language];

  beforeEach(async () => {
    calendars = [];
    await i18n.changeLanguage(language);
  });

  afterEach(async () => {
    expect(document.querySelector('[onerror]')).toBeNull();
    expect(document.querySelector('img')).toBeNull();
    await i18n.changeLanguage('en');
  });

  it('introduces calendars, and says which one is not connected and which one an admin has to set up', () => {
    calendars = [
      { provider: 'google_calendar', name: HOSTILE, set_up: true, connected_account: null },
      { provider: 'outlook_calendar', name: 'Outlook Calendar', set_up: false, connected_account: null },
    ];
    render(<CalendarPanel />);

    expect(screen.getByTestId('calendars').querySelector('p')?.textContent).toBe(words.intro);
    expect(card('google_calendar').getByRole('heading').textContent).toBe(HOSTILE);
    expect(card('google_calendar').getByTestId('calendar-account').textContent).toBe(words.notConnected);
    expect(card('google_calendar').getByTestId('calendar-connect').textContent).toBe(words.connect);
    expect(card('outlook_calendar').getByTestId('calendar-account').textContent).toBe(words.notSetUp);
    expect(card('outlook_calendar').queryByTestId('calendar-connect')).toBeNull();
  });

  it('names and describes each setting of a connected calendar, and while it gets the events', () => {
    calendars = [
      {
        provider: 'outlook_calendar',
        name: 'Outlook Calendar',
        set_up: true,
        connected_account: HOSTILE,
        settings,
      },
    ];
    render(<CalendarPanel />);

    expect(screen.getByTestId('calendar-account').textContent).toBe(HOSTILE);
    expect(screen.getByTestId('calendar-disconnect').textContent).toBe(words.disconnect);
    for (const [qa, [label, description]] of [
      ['calendar-status', words.status],
      ['calendar-reminders', words.reminders],
      ['calendar-agenda', words.agenda],
    ] as const) {
      const box = screen.getByTestId(qa);
      expect(box).toHaveRole('checkbox');
      expect(box).toHaveAccessibleName(label);
      expect(box).toHaveAccessibleDescription(description);
    }
    const at = screen.getByTestId('calendar-agenda-at');
    expect(at).toHaveAccessibleName(words.agendaAt[0]);
    expect(at).toHaveAccessibleDescription(words.agendaAt[1]);
    expect(screen.getByTestId('calendar-sync').textContent).toBe(words.syncing);
  });

  it('says when it last synced', () => {
    const at = '2026-12-04T08:30:00Z';
    calendars = [
      {
        provider: 'google_calendar',
        name: 'Google Calendar',
        set_up: true,
        connected_account: 'ana@acme.test',
        settings: { ...settings, last_synced_at: at },
      },
    ];
    render(<CalendarPanel />);

    expect(screen.getByTestId('calendar-sync').textContent).toBe(words.synced(formatDateTime(at)));
  });

  it('shows why a sync failed exactly as the server said it', () => {
    calendars = [
      {
        provider: 'google_calendar',
        name: 'Google Calendar',
        set_up: true,
        connected_account: 'ana@acme.test',
        settings: { ...settings, last_synced_at: '2026-12-04T08:30:00Z', last_error: HOSTILE },
      },
    ];
    render(<CalendarPanel />);

    expect(screen.getByTestId('calendar-sync').textContent).toBe(words.syncFailed(HOSTILE));
  });
});
