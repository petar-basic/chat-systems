import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import type { ReactNode } from 'react';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import i18n from '@/lib/i18n';
import { formatDateTime } from '@/lib/datetime';
import type { Channel, WorkspaceMember } from '@/stores/workspace';
import WorkflowsPanel from './WorkflowsPanel';
import { NewWorkflowDialog } from './NewWorkflowDialog';
import { WorkflowEditor } from './WorkflowEditor';
import type { Trigger, Workflow } from './workflowModel';

const HOSTILE = '<img src=x onerror="alert(1)"> {{name}}';

const hooks = vi.hoisted(() => ({
  workflows: { isLoading: false, data: [] as unknown[] },
  create: vi.fn(),
  update: vi.fn(),
  enable: vi.fn(),
  disable: vi.fn(),
  takeOver: vi.fn(),
  rotate: vi.fn(),
  remove: vi.fn(),
}));

vi.mock('./useWorkflows', () => ({
  useWorkflows: () => hooks.workflows,
  useWorkflowActions: () => ({
    create: { mutateAsync: hooks.create, isPending: false },
    update: { mutateAsync: hooks.update, isPending: false },
    enable: { mutateAsync: hooks.enable, isPending: false },
    disable: { mutateAsync: hooks.disable, isPending: false },
    takeOver: { mutateAsync: hooks.takeOver, isPending: false },
    rotate: { mutateAsync: hooks.rotate, isPending: false },
    remove: { mutateAsync: hooks.remove, isPending: false },
  }),
  useWorkflowRuns: () => ({ isLoading: false, data: [] }),
  useWorkflowStepApps: () => ({ data: [] }),
}));

vi.mock('@/features/lists/useLists', () => ({
  useWorkspaceLists: () => ({ isLoading: false, data: [] }),
  useListDetail: () => ({ isLoading: false, data: undefined }),
}));

vi.mock('@/features/people/hooks/useProfileFields', async (original) => ({
  ...(await original<typeof import('@/features/people/hooks/useProfileFields')>()),
  useProfileFields: () => ({ fields: [] }),
}));

vi.mock('@/features/workspace/hooks/useUserGroups', async (original) => ({
  ...(await original<typeof import('@/features/workspace/hooks/useUserGroups')>()),
  useUserGroups: () => ({ data: [] }),
}));

const STRINGS = {
  en: {
    panel: 'Workflows',
    new: 'New',
    empty:
      'No workflows yet. Post a standup reminder on a schedule, welcome people who join a channel, or turn a webhook call into a message.',
    adminsOnly: 'Only admins can build workflows in this workspace.',
    on: 'On',
    off: 'Off',
    lastRun: {
      pending: 'Queued',
      running: 'Running',
      succeeded: 'Last run succeeded',
      failed: 'Last run failed',
      waiting: 'Waiting for a form',
      expired: 'Last run expired',
    },
    builtBy: `Built by ${HOSTILE}`,
    builtByGone: `Built by ${HOSTILE} · no longer here`,
    reactionSummary: `When 🚨 is added in #${HOSTILE}`,
    newWorkflow: 'New workflow',
    newDescription: 'Start from scratch or from a template you can change before publishing.',
    startFrom: 'Start from',
    continue: 'Continue',
    cancel: 'Cancel',
    close: 'Close',
    intro: 'Pick what starts it, then what it does. It runs as soon as you create it.',
    onDescription: 'On: it runs whenever its trigger fires.',
    offDescription: 'Off: it won’t run until you turn it on.',
    history: 'Run history',
    back: 'Back to the workflow',
    delete: 'Delete',
    turnOff: 'Turn off',
    takeOver: 'Take over',
    turnOn: 'Turn on',
    save: 'Save changes',
    create: 'Create workflow',
    name: 'Name',
    namePlaceholder: 'Daily standup reminder',
    description: 'Description',
    addStep: 'Add a step',
    notYours: 'Only the person who built this workflow can change it.',
    creatorGone:
      'The person who built this workflow left or was suspended. Take it over to change it or turn it back on.',
    confirmTitle: `Delete ${HOSTILE}?`,
    confirmDescription: 'It stops running and its history goes with it.',
    confirm: 'Delete workflow',
    failed: {
      save: "Couldn't save the workflow",
      enable: "Couldn't turn the workflow on",
      disable: "Couldn't turn the workflow off",
      takeOver: "Couldn't take the workflow over",
      rotate: "Couldn't make a new URL",
    },
    heading: 'Starts',
    triggerType: 'Trigger',
    types: [
      'On a schedule',
      'When a webhook is called',
      'When a reaction is added',
      'When someone joins a channel',
      'From a shortcut in a channel',
    ],
    channel: { reaction_added: 'In', member_joined: 'Joins', shortcut: 'Shortcut in' },
    pickChannel: 'Pick a channel',
    emoji: 'Emoji',
    pickEmoji: 'Pick an emoji',
    repeats: 'Repeats',
    repeatOptions: ['Every day', 'Weekdays', 'Chosen days'],
    at: 'At',
    timezone: 'Timezone',
    days: 'Days',
    dayNames: ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'],
    webhookUrl: 'Webhook URL',
    newUrl: 'New URL',
    newUrlHint: 'The old URL stops working at once',
    saveForUrl: 'Save the workflow to get its URL.',
    post: 'POST a JSON object to it. Each variable below is read from the key with the same name.',
    variable: (n: number) => `Variable ${n}`,
    removeVariable: (n: number) => `Remove variable ${n}`,
    removeHostile: `Remove ${HOSTILE}`,
    addVariable: 'Add variable',
    pattern: 'Lowercase letters, digits and _, starting with a letter',
  },
  ja: {
    panel: 'ワークフロー',
    new: '新規作成',
    empty:
      'ワークフローはまだありません。決まった時間に朝会のリマインダーを投稿する、チャンネルに参加した人を歓迎する、Webhook の呼び出しをメッセージにする、といった使い方ができます。',
    adminsOnly: 'このワークスペースでは、管理者だけがワークフローを作成できます。',
    on: 'オン',
    off: 'オフ',
    lastRun: {
      pending: '実行待ち',
      running: '実行中',
      succeeded: '前回の実行は成功',
      failed: '前回の実行は失敗',
      waiting: 'フォームの回答待ち',
      expired: '前回の実行は期限切れ',
    },
    builtBy: `作成者: ${HOSTILE}`,
    builtByGone: `作成者: ${HOSTILE} · 現在はいません`,
    reactionSummary: `#${HOSTILE} で 🚨 が付いたとき`,
    newWorkflow: '新しいワークフロー',
    newDescription: '一から作るか、ひな形から始めます。ひな形は、公開する前に自由に変えられます。',
    startFrom: 'ひな形',
    continue: '次へ',
    cancel: 'キャンセル',
    close: '閉じる',
    intro: '何をきっかけに始めるかを選び、次に何をするかを決めます。作成すると、すぐに動き始めます。',
    onDescription: 'オン: トリガーが発動するたびに実行されます。',
    offDescription: 'オフ: オンにするまで実行されません。',
    history: '実行履歴',
    back: 'ワークフローに戻る',
    delete: '削除',
    turnOff: 'オフにする',
    takeOver: '引き継ぐ',
    turnOn: 'オンにする',
    save: '変更を保存',
    create: 'ワークフローを作成',
    name: '名前',
    namePlaceholder: '毎日の朝会リマインダー',
    description: '説明',
    addStep: 'ステップを追加',
    notYours: 'このワークフローを変更できるのは、作成した人だけです。',
    creatorGone:
      'このワークフローを作成した人は、退出したか、利用停止になっています。変更したり、もう一度オンにしたりするには、引き継いでください。',
    confirmTitle: `${HOSTILE} を削除しますか?`,
    confirmDescription: '実行が止まり、実行履歴も削除されます。',
    confirm: 'ワークフローを削除',
    failed: {
      save: 'ワークフローを保存できませんでした',
      enable: 'ワークフローをオンにできませんでした',
      disable: 'ワークフローをオフにできませんでした',
      takeOver: 'ワークフローを引き継げませんでした',
      rotate: '新しい URL を発行できませんでした',
    },
    heading: '開始のきっかけ(トリガー)',
    triggerType: 'トリガーの種類',
    types: [
      '決まった日時に',
      'Webhook が呼び出されたとき',
      'リアクションが付いたとき',
      '誰かがチャンネルに参加したとき',
      'チャンネルのショートカットから',
    ],
    channel: {
      reaction_added: 'チャンネル',
      member_joined: '参加するチャンネル',
      shortcut: 'ショートカットを置くチャンネル',
    },
    pickChannel: 'チャンネルを選んでください',
    emoji: '絵文字',
    pickEmoji: '絵文字を選ぶ',
    repeats: '繰り返し',
    repeatOptions: ['毎日', '平日', '曜日を選ぶ'],
    at: '時刻',
    timezone: 'タイムゾーン',
    days: '曜日',
    dayNames: ['月', '火', '水', '木', '金', '土', '日'],
    webhookUrl: 'Webhook の URL',
    newUrl: '新しい URL',
    newUrlHint: '今の URL は、すぐに使えなくなります',
    saveForUrl: 'ワークフローを保存すると、URL が発行されます。',
    post: 'この URL に JSON オブジェクトを POST してください。下の各変数には、同じ名前のキーの値が入ります。',
    variable: (n: number) => `変数 ${n}`,
    removeVariable: (n: number) => `変数 ${n} を削除`,
    removeHostile: `${HOSTILE} を削除`,
    addVariable: '変数を追加',
    pattern: '英小文字、数字、_ が使えます。先頭は英小文字にしてください。',
  },
};

const exactly = (text: string) => new RegExp(`^${text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}$`);

const noInjectedMarkup = () => expect(document.querySelector('[onerror]')).toBeNull();

const channel = (id: string, name: string) =>
  ({ id, name, channel_type: 'public', is_archived: false }) as Channel;
const CHANNELS = [channel('c-general', 'general'), channel('c-hostile', HOSTILE)];
const member = (user_id: string, display_name: string) =>
  ({ user_id, display_name, email: `${user_id}@x.dev`, role: 'member' }) as WorkspaceMember;
const MEMBERS = [member('u-me', 'Me'), member('u-bob', HOSTILE)];

const workflow = (overrides: Partial<Workflow> = {}): Workflow => ({
  id: 'w-1',
  workspace_id: 'ws',
  name: HOSTILE,
  description: null,
  created_by: 'u-me',
  version: 1,
  enabled: false,
  creator_gone: false,
  webhook_url: null,
  next_run_at: null,
  last_run: null,
  created_at: '2026-10-24T08:00:00Z',
  updated_at: '2026-10-24T08:00:00Z',
  definition: {
    trigger: { type: 'schedule', days: ['mon', 'tue', 'wed', 'thu', 'fri'], time: '09:00', timezone: 'UTC' },
    steps: [{ type: 'send_message', channel_id: 'c-general', text: 'hi' }],
  },
  ...overrides,
});

const wrap = (node: ReactNode) => (
  <QueryClientProvider client={new QueryClient()}>{node}</QueryClientProvider>
);

function renderEditor(saved: Workflow | null = null, { currentUserId = 'u-me', canBuild = true } = {}) {
  render(
    wrap(
      <WorkflowEditor
        workspaceId="ws"
        workflow={saved}
        channels={CHANNELS}
        members={MEMBERS}
        currentUserId={currentUserId}
        canBuild={canBuild}
        onClose={vi.fn()}
      />,
    ),
  );
}

const editor = () => screen.getByTestId('workflow-editor');
const buttonsReading = (text: string) =>
  within(editor())
    .getAllByRole('button')
    .filter((button) => button.textContent === text);
const optionsOf = (select: HTMLElement) =>
  within(select)
    .getAllByRole('option')
    .map((option) => option.textContent);
const pickTrigger = (type: Trigger['type']) =>
  fireEvent.change(screen.getByTestId('workflow-trigger-type'), { target: { value: type } });

describe.each(['en', 'ja'] as const)('workflows in %s', (language) => {
  const s = STRINGS[language];

  beforeEach(async () => {
    hooks.workflows = { isLoading: false, data: [] };
    for (const action of ['create', 'update', 'enable', 'disable', 'takeOver', 'rotate', 'remove'] as const) {
      hooks[action].mockReset();
    }
    await i18n.changeLanguage(language);
  });

  afterEach(async () => {
    noInjectedMarkup();
    await i18n.changeLanguage('en');
  });

  describe('the panel', () => {
    const renderPanel = (canBuild = true) =>
      render(
        wrap(
          <WorkflowsPanel
            workspaceId="ws"
            channels={CHANNELS}
            members={MEMBERS}
            currentUserId="u-me"
            canBuild={canBuild}
            onClose={vi.fn()}
          />,
        ),
      );

    it('names itself and says what a workflow is for when there are none', () => {
      renderPanel();
      const panel = screen.getByTestId('workflows-panel');
      expect(panel).toHaveAccessibleName(s.panel);
      expect(within(panel).getByText(exactly(s.panel))).toBeInTheDocument();
      expect(screen.getByTestId('workflow-new')).toHaveTextContent(exactly(s.new));
      expect(screen.getByTestId('workflows-empty')).toHaveTextContent(exactly(s.empty));
    });

    it('tells someone who may not build that only admins can', () => {
      renderPanel(false);
      expect(screen.queryByTestId('workflow-new')).toBeNull();
      expect(screen.getByTestId('workflows-empty')).toHaveTextContent(exactly(s.adminsOnly));
    });

    it('lists each workflow with its state, trigger, last run and builder', () => {
      const statuses = ['pending', 'running', 'succeeded', 'failed', 'waiting', 'expired'] as const;
      const started = '2026-10-24T08:00:00Z';
      hooks.workflows = {
        isLoading: false,
        data: [
          ...statuses.map((status, index) =>
            workflow({
              id: `w-${status}`,
              enabled: index % 2 === 0,
              last_run: { status, started_at: started } as Workflow['last_run'],
            }),
          ),
          workflow({
            id: 'w-bob',
            created_by: 'u-bob',
            definition: {
              trigger: { type: 'reaction_added', channel_id: 'c-hostile', emoji: '🚨' },
              steps: [],
            },
          }),
          workflow({ id: 'w-gone', created_by: 'u-bob', creator_gone: true }),
        ],
      };
      renderPanel();
      const rows = screen.getAllByTestId('workflow-row');
      expect(rows.map((row) => within(row).getByText(exactly(HOSTILE)))).toHaveLength(8);
      expect(rows.map((row) => within(row).getByTestId('workflow-state').textContent)).toEqual([
        s.on,
        s.off,
        s.on,
        s.off,
        s.on,
        s.off,
        s.off,
        s.off,
      ]);
      expect(screen.getAllByTestId('workflow-last-run').map((run) => run.textContent)).toEqual(
        statuses.map((status) => `${s.lastRun[status]} · ${formatDateTime(started)}`),
      );
      expect(within(rows[6]).getByTestId('workflow-trigger-summary')).toHaveTextContent(
        exactly(s.reactionSummary),
      );
      expect(screen.getAllByTestId('workflow-owner').map((owner) => owner.textContent)).toEqual([
        s.builtBy,
        s.builtByGone,
      ]);
    });
  });

  describe('the new workflow dialog', () => {
    it('asks where to start from', () => {
      render(<NewWorkflowDialog channelId="c-general" onPick={vi.fn()} onClose={vi.fn()} />);
      const dialog = screen.getByRole('dialog', { name: s.newWorkflow });
      expect(within(dialog).getByText(exactly(s.newDescription))).toBeInTheDocument();
      expect(within(dialog).getByRole('group', { name: s.startFrom })).toBeInTheDocument();
      expect(screen.getByTestId('new-workflow-submit')).toHaveTextContent(exactly(s.continue));
      expect(within(dialog).getByRole('button', { name: s.cancel })).toBeInTheDocument();
    });
  });

  describe('the editor', () => {
    it('frames a new workflow', () => {
      renderEditor();
      expect(screen.getByRole('dialog', { name: s.newWorkflow })).toBe(editor());
      expect(within(editor()).getByText(exactly(s.intro))).toBeInTheDocument();
      expect(screen.getByTestId('workflow-name')).toHaveAccessibleName(s.name);
      expect(screen.getByTestId('workflow-name')).toHaveAttribute('placeholder', s.namePlaceholder);
      expect(screen.getByTestId('workflow-description')).toHaveAccessibleName(
        new RegExp(`^${s.description}`),
      );
      expect(screen.getByTestId('workflow-step-add')).toHaveTextContent(exactly(s.addStep));
      expect(screen.getByTestId('workflow-save')).toHaveTextContent(exactly(s.create));
      expect(buttonsReading(s.close)).toHaveLength(1);
      expect(screen.queryByTestId('workflow-delete')).toBeNull();
      expect(screen.queryByTestId('workflow-read-only')).toBeNull();
    });

    it('frames a workflow that is on, and opens its history', () => {
      renderEditor(workflow({ enabled: true }));
      expect(screen.getByRole('dialog', { name: HOSTILE })).toBe(editor());
      expect(within(editor()).getByText(exactly(s.onDescription))).toBeInTheDocument();
      expect(screen.getByTestId('workflow-disable')).toHaveTextContent(exactly(s.turnOff));
      expect(screen.getByTestId('workflow-save')).toHaveTextContent(exactly(s.save));
      expect(screen.getByTestId('workflow-delete')).toHaveTextContent(exactly(s.delete));
      expect(screen.getByTestId('workflow-history-toggle')).toHaveTextContent(exactly(s.history));
      fireEvent.click(screen.getByTestId('workflow-history-toggle'));
      expect(screen.getByTestId('workflow-history-toggle')).toHaveTextContent(exactly(s.back));
    });

    it('frames a workflow that is off', () => {
      renderEditor(workflow());
      expect(within(editor()).getByText(exactly(s.offDescription))).toBeInTheDocument();
      expect(screen.getByTestId('workflow-enable')).toHaveTextContent(exactly(s.turnOn));
    });

    it('confirms before deleting, naming the workflow as it is', async () => {
      hooks.remove.mockResolvedValue({});
      renderEditor(workflow());
      fireEvent.click(screen.getByTestId('workflow-delete'));
      const confirm = screen.getByTestId('workflow-delete-confirm');
      expect(confirm).toHaveAccessibleName(s.confirmTitle);
      expect(within(confirm).getByText(exactly(s.confirmDescription))).toBeInTheDocument();
      expect(screen.getByTestId('workflow-delete-confirm-confirm')).toHaveTextContent(exactly(s.confirm));
      fireEvent.click(screen.getByTestId('workflow-delete-confirm-confirm'));
      await waitFor(() => expect(hooks.remove).toHaveBeenCalledWith('w-1'));
    });

    it('says why a workflow is read-only', () => {
      renderEditor(workflow({ created_by: 'u-bob' }));
      expect(screen.getByTestId('workflow-read-only')).toHaveTextContent(exactly(s.notYours));
    });

    it('offers to take over a workflow whose builder is gone', () => {
      renderEditor(workflow({ created_by: 'u-bob', creator_gone: true }));
      expect(screen.getByTestId('workflow-read-only')).toHaveTextContent(exactly(s.creatorGone));
      expect(screen.getByTestId('workflow-take-over')).toHaveTextContent(exactly(s.takeOver));
    });

    it('tells someone who may not build that only admins can', () => {
      renderEditor(null, { canBuild: false });
      expect(screen.getByTestId('workflow-read-only')).toHaveTextContent(exactly(s.adminsOnly));
    });

    it.each([
      ['save', () => renderEditor(), 'create', 'workflow-save'],
      ['enable', () => renderEditor(workflow()), 'enable', 'workflow-enable'],
      ['disable', () => renderEditor(workflow({ enabled: true })), 'disable', 'workflow-disable'],
      [
        'takeOver',
        () => renderEditor(workflow({ created_by: 'u-bob', creator_gone: true })),
        'takeOver',
        'workflow-take-over',
      ],
      [
        'rotate',
        () =>
          renderEditor(
            workflow({
              webhook_url: 'https://chat.test/api/v1/workflows/webhook/old',
              definition: { trigger: { type: 'webhook', variables: [] }, steps: [] },
            }),
          ),
        'rotate',
        'workflow-rotate',
      ],
    ] as const)('says what failed when %s fails with no reason', async (failure, open, action, button) => {
      hooks[action].mockRejectedValue(new Error(''));
      open();
      fireEvent.click(screen.getByTestId(button));
      expect(await screen.findByTestId('workflow-error')).toHaveTextContent(exactly(s.failed[failure]));
    });
  });

  describe('the trigger', () => {
    it('names the trigger and each kind of it', () => {
      renderEditor();
      expect(screen.getByRole('heading', { name: s.heading })).toBeInTheDocument();
      const type = screen.getByTestId('workflow-trigger-type');
      expect(type).toHaveAccessibleName(s.triggerType);
      expect(optionsOf(type)).toEqual(s.types);
    });

    it('sets a schedule', () => {
      renderEditor();
      const repeat = screen.getByTestId('workflow-schedule-repeat');
      expect(repeat).toHaveAccessibleName(s.repeats);
      expect(optionsOf(repeat)).toEqual(s.repeatOptions);
      expect(screen.getByTestId('workflow-schedule-time')).toHaveAccessibleName(s.at);
      expect(screen.getByTestId('workflow-schedule-timezone')).toHaveAccessibleName(s.timezone);
    });

    it('names each day of a schedule on chosen days', () => {
      renderEditor(
        workflow({
          definition: {
            trigger: { type: 'schedule', days: ['mon', 'wed'], time: '09:00', timezone: 'UTC' },
            steps: [],
          },
        }),
      );
      const days = screen.getByRole('group', { name: s.days });
      expect(within(days).getAllByRole('checkbox')).toHaveLength(7);
      for (const name of s.dayNames) expect(within(days).getByRole('checkbox', { name })).toBeInTheDocument();
    });

    it.each(['reaction_added', 'member_joined', 'shortcut'] as const)(
      'picks the channel %s listens in, with channel names as they are',
      (type) => {
        renderEditor();
        pickTrigger(type);
        const where = screen.getByTestId('workflow-trigger-channel');
        expect(where).toHaveAccessibleName(s.channel[type]);
        expect(optionsOf(where)).toEqual([s.pickChannel, '#general', `#${HOSTILE}`]);
      },
    );

    it('picks the emoji of a reaction', () => {
      renderEditor();
      pickTrigger('reaction_added');
      expect(within(editor()).getByText(exactly(s.emoji))).toBeInTheDocument();
      expect(screen.getByTestId('workflow-trigger-emoji')).toHaveTextContent(exactly(s.pickEmoji));
    });

    it('explains a webhook and names its variables, keeping a name as typed', () => {
      renderEditor();
      pickTrigger('webhook');
      expect(within(editor()).getByText(exactly(s.saveForUrl))).toBeInTheDocument();
      expect(within(editor()).getByText(exactly(s.post))).toBeInTheDocument();
      expect(screen.getByTestId('workflow-variable-add')).toHaveTextContent(exactly(s.addVariable));
      fireEvent.click(screen.getByTestId('workflow-variable-add'));
      fireEvent.click(screen.getByTestId('workflow-variable-add'));
      const names = screen.getAllByTestId('workflow-variable-name');
      expect(names[0]).toHaveAccessibleName(s.variable(1));
      expect(names[1]).toHaveAccessibleName(s.variable(2));
      const removes = () => screen.getAllByTestId('workflow-variable-remove');
      expect(removes()[1]).toHaveAccessibleName(s.removeVariable(2));
      fireEvent.change(names[1], { target: { value: HOSTILE } });
      expect(removes()[1]).toHaveAccessibleName(s.removeHostile);
      expect(within(editor()).getByText(exactly(s.pattern))).toBeInTheDocument();
    });

    it('shows a saved webhook’s URL and offers a new one', () => {
      renderEditor(
        workflow({
          webhook_url: 'https://chat.test/api/v1/workflows/webhook/old',
          definition: { trigger: { type: 'webhook', variables: [] }, steps: [] },
        }),
      );
      expect(within(editor()).getByText(exactly(s.webhookUrl))).toBeInTheDocument();
      const rotate = screen.getByTestId('workflow-rotate');
      expect(rotate).toHaveTextContent(exactly(s.newUrl));
      expect(rotate).toHaveAttribute('data-tooltip', s.newUrlHint);
    });
  });
});
