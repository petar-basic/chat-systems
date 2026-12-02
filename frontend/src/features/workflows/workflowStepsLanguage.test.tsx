import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import type { ReactNode } from 'react';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import i18n from '@/lib/i18n';
import type { Channel, WorkspaceMember } from '@/stores/workspace';
import { WorkflowEditor } from './WorkflowEditor';
import type { Step, Trigger, Workflow } from './workflowModel';

const HOSTILE = '<img src=x onerror="alert(1)"> {{name}}';

const hooks = vi.hoisted(() => ({
  update: vi.fn(),
  groups: [] as unknown[],
}));

vi.mock('./useWorkflows', () => ({
  useWorkflows: () => ({ isLoading: false, data: [] }),
  useWorkflowActions: () => ({
    create: { mutateAsync: vi.fn(), isPending: false },
    update: { mutateAsync: hooks.update, isPending: false },
    enable: { mutateAsync: vi.fn(), isPending: false },
    disable: { mutateAsync: vi.fn(), isPending: false },
    takeOver: { mutateAsync: vi.fn(), isPending: false },
    rotate: { mutateAsync: vi.fn(), isPending: false },
    remove: { mutateAsync: vi.fn(), isPending: false },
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
  useUserGroups: () => ({ data: hooks.groups }),
}));

const STRINGS = {
  en: {
    step: (n: number) => `Step ${n}`,
    up: (n: number) => `Move step ${n} up`,
    down: (n: number) => `Move step ${n} down`,
    remove: (n: number) => `Remove step ${n}`,
    labels: {
      send_message: 'Send a message',
      send_dm: 'Send a DM',
      form: 'Collect a form',
      add_list_item: 'Add a list item',
      branch: 'Branch',
      delay: 'Wait',
      add_reaction: 'Add a reaction',
      reply_in_thread: 'Reply in the thread',
      create_channel: 'Create a channel',
      add_to_channel: 'Add people to a channel',
      set_topic: 'Set a channel topic',
      archive_channel: 'Archive a channel',
    },
    action: 'Action',
    actions: [
      'Send a message to a channel',
      'Send a DM to a person',
      'Ask a person to fill in a form',
      'Add an item to a list',
      'Update the item a step added',
      'Branch on a condition',
      'Wait',
      'React to the message',
      'Reply in the message’s thread',
      'Create a channel',
      'Add people to a channel',
      'Set a channel’s topic',
      'Archive a channel',
    ],
    channel: 'Channel',
    pickChannel: 'Pick a channel',
    message: 'Message',
    reply: 'Reply',
    placeholders: {
      send_message: 'Standup in 10 minutes!',
      reply_in_thread: 'On it — thanks for flagging.',
      send_dm: 'Welcome aboard!',
    },
    insert: 'Insert variable',
    insertMenu: 'Insert variable…',
    reacted: ['Person who reacted', 'Channel', 'Message they reacted to', 'Link to that message'],
    to: 'To',
    sendTo: 'Send it to',
    pickPerson: 'Pick a person',
    whoReacted: 'The person who reacted',
    summary: 'Add the form answers below the message',
    steps: 'Steps',
    lane: 'Steps on this path',
    then: 'If it matches',
    otherwise: 'Otherwise',
    thenLabel: 'Step 1: if it matches',
    otherwiseLabel: 'Step 1: otherwise',
    empty: 'No steps: the run goes straight on.',
    addStep: 'Add a step',
    wait: 'Wait',
    waitKinds: ['For a while', 'Until a date and time'],
    howLong: 'How long',
    atMost: 'At most 30 days.',
    unit: 'Unit',
    units: ['Minutes', 'Hours', 'Days'],
    date: 'Date',
    time: 'Time',
    timezone: 'Timezone',
    channelName: 'Channel name',
    nameHint: 'It’s made lowercase, with dashes for spaces. A name that’s taken stops the run.',
    private: 'Make it private',
    triggerChannel: 'The channel it started in',
    fromStep: 'The channel step 1 creates',
    topic: 'Topic',
    topicPlaceholder: 'Launch on {{form.date}}',
    archive: 'It archives the channel when the run gets here, as you. You have to be allowed to archive it.',
    people: 'People to add',
    nobody: 'Nobody yet.',
    addPeople: 'Add people',
    addPeopleMenu: 'Add people…',
    nobodyElse: 'Nobody else to add',
    answer: `Answer: ${HOSTILE}`,
    deletedGroup: 'A deleted group',
    goneQuestion: 'A question that’s gone',
    dontAdd: (name: string) => `Don’t add ${name}`,
    emoji: 'Emoji',
    emojiHint: 'It reacts to the message that set it off, as you.',
    pickEmoji: 'Pick an emoji',
    missingChannel: 'Step 1: pick a channel',
    missingTrigger: 'Pick the channel it listens to',
  },
  ja: {
    step: (n: number) => `ステップ ${n}`,
    up: (n: number) => `ステップ ${n} を上へ移動`,
    down: (n: number) => `ステップ ${n} を下へ移動`,
    remove: (n: number) => `ステップ ${n} を削除`,
    labels: {
      send_message: 'メッセージを送信',
      send_dm: 'ダイレクトメッセージを送信',
      form: 'フォームで回答を集める',
      add_list_item: 'リストにアイテムを追加',
      branch: '分岐',
      delay: '待機',
      add_reaction: 'リアクションを付ける',
      reply_in_thread: 'スレッドで返信',
      create_channel: 'チャンネルを作成',
      add_to_channel: 'チャンネルにメンバーを追加',
      set_topic: 'チャンネルのトピックを設定',
      archive_channel: 'チャンネルをアーカイブ',
    },
    action: '処理の種類',
    actions: [
      'チャンネルにメッセージを送信',
      'メンバーにダイレクトメッセージを送信',
      'メンバーにフォームへの回答を依頼',
      'リストにアイテムを追加',
      '前のステップで追加したアイテムを更新',
      '条件で分岐',
      '待機',
      'メッセージにリアクションを付ける',
      'メッセージのスレッドで返信',
      'チャンネルを作成',
      'チャンネルにメンバーを追加',
      'チャンネルのトピックを設定',
      'チャンネルをアーカイブ',
    ],
    channel: 'チャンネル',
    pickChannel: 'チャンネルを選んでください',
    message: 'メッセージ',
    reply: '返信',
    placeholders: {
      send_message: '10 分後に朝会です!',
      reply_in_thread: '対応します。知らせてくれてありがとうございます。',
      send_dm: 'ようこそ!',
    },
    insert: '変数を挿入',
    insertMenu: '変数を挿入…',
    reacted: [
      'リアクションした人',
      'チャンネル',
      'リアクションが付いたメッセージ',
      'そのメッセージへのリンク',
    ],
    to: '宛先',
    sendTo: '送り先',
    pickPerson: 'メンバーを選んでください',
    whoReacted: 'リアクションした人',
    summary: 'メッセージの下にフォームの回答を付ける',
    steps: 'ステップ',
    lane: 'この分岐のステップ',
    then: '条件に合うとき',
    otherwise: '合わないとき',
    thenLabel: 'ステップ 1: 条件に合うとき',
    otherwiseLabel: 'ステップ 1: 合わないとき',
    empty: 'ステップはありません。そのまま次へ進みます。',
    addStep: 'ステップを追加',
    wait: '待ち方',
    waitKinds: ['一定の時間', '指定した日時まで'],
    howLong: '待つ長さ',
    atMost: '最長 30 日です。',
    unit: '単位',
    units: ['分', '時間', '日'],
    date: '日付',
    time: '時刻',
    timezone: 'タイムゾーン',
    channelName: 'チャンネル名',
    nameHint: '英字は小文字に、空白は - に変わります。すでにある名前だと、実行はそこで止まります。',
    private: 'プライベートにする',
    triggerChannel: 'トリガーが発動したチャンネル',
    fromStep: 'ステップ 1 で作成するチャンネル',
    topic: 'トピック',
    topicPlaceholder: '{{form.date}} にリリース',
    archive:
      '処理がこのステップに達すると、あなたの名前でチャンネルがアーカイブされます。ただし、あなたにチャンネルをアーカイブする権限が必要です。',
    people: '追加するメンバー',
    nobody: 'まだいません。',
    addPeople: 'メンバーを追加',
    addPeopleMenu: 'メンバーを追加…',
    nobodyElse: 'ほかに候補はいません',
    answer: `回答: ${HOSTILE}`,
    deletedGroup: '削除されたグループ',
    goneQuestion: '削除された質問',
    dontAdd: (name: string) => `${name} を追加しない`,
    emoji: '絵文字',
    emojiHint: 'トリガーになったメッセージに、あなたの名前でリアクションが付きます。',
    pickEmoji: '絵文字を選ぶ',
    missingChannel: 'ステップ 1: チャンネルを選んでください',
    missingTrigger: 'トリガーのチャンネルを選んでください',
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

const REACTION: Trigger = { type: 'reaction_added', channel_id: 'c-general', emoji: '🚨' };

const workflow = (steps: Step[], trigger: Trigger = REACTION): Workflow => ({
  id: 'w-1',
  workspace_id: 'ws',
  name: 'Steps',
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
  definition: { trigger, steps },
});

const wrap = (node: ReactNode) => (
  <QueryClientProvider client={new QueryClient()}>{node}</QueryClientProvider>
);

function renderSteps(steps: Step[], trigger: Trigger = REACTION) {
  render(
    wrap(
      <WorkflowEditor
        workspaceId="ws"
        workflow={workflow(steps, trigger)}
        channels={CHANNELS}
        members={MEMBERS}
        currentUserId="u-me"
        canBuild
        onClose={vi.fn()}
      />,
    ),
  );
  return screen.getAllByTestId('workflow-step');
}

const optionsOf = (select: HTMLElement) =>
  within(select)
    .getAllByRole('option')
    .map((option) => option.textContent);
const titleOf = (card: HTMLElement) => within(card).getByTestId('workflow-step-title');

const PERSON_QUESTION: Step = {
  type: 'form',
  to: { kind: 'trigger_user' },
  title: 'Intake',
  fields: [{ name: 'who', label: HOSTILE, kind: 'person', options: [], required: true }],
};

describe.each(['en', 'ja'] as const)('workflow steps in %s', (language) => {
  const s = STRINGS[language];

  beforeEach(async () => {
    hooks.update.mockReset();
    hooks.groups = [];
    await i18n.changeLanguage(language);
  });

  afterEach(async () => {
    noInjectedMarkup();
    await i18n.changeLanguage('en');
  });

  it('names a step, its buttons, its action and its message fields', () => {
    const [first, card] = renderSteps([
      { type: 'add_list_item', list_id: 'l-1', cells: [] },
      { type: 'send_message', channel_id: '', text: '' },
    ]);

    expect(titleOf(first)).toHaveTextContent(exactly(s.labels.add_list_item));
    expect(card).toHaveAccessibleName(s.step(2));
    expect(titleOf(card)).toHaveTextContent(exactly(s.labels.send_message));
    expect(within(card).getByTestId('workflow-step-up')).toHaveAccessibleName(s.up(2));
    expect(within(card).getByTestId('workflow-step-down')).toHaveAccessibleName(s.down(2));
    expect(within(card).getByTestId('workflow-step-remove')).toHaveAccessibleName(s.remove(2));

    const action = within(card).getByTestId('workflow-step-type');
    expect(action).toHaveAccessibleName(s.action);
    expect(optionsOf(action)).toEqual(s.actions);

    const target = within(card).getByTestId('workflow-step-channel');
    expect(target).toHaveAccessibleName(s.channel);
    expect(optionsOf(target)).toEqual([s.pickChannel, '#general', `#${HOSTILE}`]);

    const text = within(card).getByTestId('workflow-step-text');
    expect(text).toHaveAccessibleName(s.message);
    expect(text).toHaveAttribute('placeholder', s.placeholders.send_message);

    const variables = within(card).getByTestId('workflow-step-variable');
    expect(variables).toHaveAccessibleName(s.insert);
    expect(optionsOf(variables)).toEqual([s.insertMenu, ...s.reacted]);
  });

  it('names the person fields, the reply and the form summary', () => {
    const [dm, form, message, reply] = renderSteps([
      { type: 'send_dm', to: { kind: 'person', user_id: '' }, text: '' },
      { ...PERSON_QUESTION, to: { kind: 'person', user_id: '' } },
      { type: 'send_message', channel_id: 'c-general', text: '', summary: false },
      { type: 'reply_in_thread', text: '' },
    ]);

    expect(titleOf(dm)).toHaveTextContent(exactly(s.labels.send_dm));
    const to = within(dm).getByTestId('workflow-step-person');
    expect(to).toHaveAccessibleName(s.to);
    expect(optionsOf(to)).toEqual([s.pickPerson, s.whoReacted, HOSTILE]);
    expect(within(dm).getByTestId('workflow-step-text')).toHaveAttribute(
      'placeholder',
      s.placeholders.send_dm,
    );

    expect(titleOf(form)).toHaveTextContent(exactly(s.labels.form));
    expect(within(form).getByTestId('workflow-step-person')).toHaveAccessibleName(s.sendTo);

    expect(within(message).getByRole('checkbox', { name: s.summary })).toBeInTheDocument();

    expect(titleOf(reply)).toHaveTextContent(exactly(s.labels.reply_in_thread));
    const replyText = within(reply).getByTestId('workflow-step-text');
    expect(replyText).toHaveAccessibleName(s.reply);
    expect(replyText).toHaveAttribute('placeholder', s.placeholders.reply_in_thread);
  });

  it('names a branch’s paths and says when one has no steps', () => {
    const [branch, inner] = renderSteps([
      {
        type: 'branch',
        value: 'trigger.user',
        test: { op: 'is_empty' },
        then: [{ type: 'send_message', channel_id: 'c-general', text: 'x' }],
        otherwise: [],
      },
    ]);

    expect(titleOf(branch)).toHaveTextContent(exactly(s.labels.branch));
    expect(screen.getByRole('list', { name: s.steps })).toBeInTheDocument();
    expect(screen.getByRole('list', { name: s.lane })).toBeInTheDocument();
    expect(inner).toHaveAccessibleName(s.step(2));

    const [then, otherwise] = screen.getAllByTestId('workflow-lane');
    expect(then).toHaveAccessibleName(s.thenLabel);
    expect(within(then).getByRole('heading', { name: s.then })).toBeInTheDocument();
    expect(otherwise).toHaveAccessibleName(s.otherwiseLabel);
    expect(within(otherwise).getByRole('heading', { name: s.otherwise })).toBeInTheDocument();
    expect(within(otherwise).getByText(exactly(s.empty))).toBeInTheDocument();
    for (const add of screen.getAllByTestId('workflow-lane-add')) {
      expect(add).toHaveTextContent(exactly(s.addStep));
    }
  });

  it('names how long to wait, and until when', () => {
    const [card] = renderSteps([{ type: 'delay', wait: { kind: 'for', amount: 1, unit: 'days' } }]);

    expect(titleOf(card)).toHaveTextContent(exactly(s.labels.delay));
    const kind = within(card).getByTestId('workflow-delay-kind');
    expect(kind).toHaveAccessibleName(s.wait);
    expect(optionsOf(kind)).toEqual(s.waitKinds);
    const amount = within(card).getByTestId('workflow-delay-amount');
    expect(amount).toHaveAccessibleName(s.howLong);
    expect(amount).toHaveAccessibleDescription(s.atMost);
    const unit = within(card).getByTestId('workflow-delay-unit');
    expect(unit).toHaveAccessibleName(s.unit);
    expect(optionsOf(unit)).toEqual(s.units);

    fireEvent.change(kind, { target: { value: 'until' } });
    expect(within(card).getByTestId('workflow-delay-date')).toHaveAccessibleName(s.date);
    expect(within(card).getByTestId('workflow-delay-time')).toHaveAccessibleName(s.time);
    expect(within(card).getByTestId('workflow-delay-timezone')).toHaveAccessibleName(s.timezone);
  });

  it('names the fields of the channel steps', () => {
    const [create, topic, archive] = renderSteps([
      { type: 'create_channel', name: '', private: false },
      { type: 'set_topic', channel: { kind: 'from_step', step: 0 }, topic: '' },
      { type: 'archive_channel', channel: { kind: 'trigger_channel' } },
    ]);

    expect(titleOf(create)).toHaveTextContent(exactly(s.labels.create_channel));
    const name = within(create).getByTestId('workflow-step-channel-name');
    expect(name).toHaveAccessibleName(s.channelName);
    expect(name).toHaveAccessibleDescription(s.nameHint);
    expect(within(create).getByRole('checkbox', { name: s.private })).toBeInTheDocument();

    expect(titleOf(topic)).toHaveTextContent(exactly(s.labels.set_topic));
    const where = within(topic).getByTestId('workflow-step-channel-ref');
    expect(where).toHaveAccessibleName(s.channel);
    expect(optionsOf(where)).toEqual([
      s.pickChannel,
      s.triggerChannel,
      s.fromStep,
      '#general',
      `#${HOSTILE}`,
    ]);
    const text = within(topic).getByTestId('workflow-step-topic');
    expect(text).toHaveAccessibleName(s.topic);
    expect(text).toHaveAttribute('placeholder', s.topicPlaceholder);

    expect(titleOf(archive)).toHaveTextContent(exactly(s.labels.archive_channel));
    expect(within(archive).getByText(exactly(s.archive))).toBeInTheDocument();
  });

  it('offers people to add, with answers and groups named as they were typed', () => {
    hooks.groups = [{ id: 'g-1', handle: HOSTILE, name: 'Group', member_count: 1 }];
    const [, card] = renderSteps([
      PERSON_QUESTION,
      { type: 'add_to_channel', channel: { kind: 'trigger_channel' }, people: [] },
    ]);

    expect(titleOf(card)).toHaveTextContent(exactly(s.labels.add_to_channel));
    expect(within(card).getByText(exactly(s.people))).toBeInTheDocument();
    expect(within(card).getByText(exactly(s.nobody))).toBeInTheDocument();
    const add = within(card).getByTestId('workflow-step-invitee-add');
    expect(add).toHaveAccessibleName(s.addPeople);
    expect(optionsOf(add)).toEqual([s.addPeopleMenu, s.whoReacted, s.answer, `@${HOSTILE}`]);
  });

  it('lists the people it adds, including ones that are gone', () => {
    hooks.groups = [{ id: 'g-1', handle: HOSTILE, name: 'Group', member_count: 1 }];
    const [, card] = renderSteps([
      PERSON_QUESTION,
      {
        type: 'add_to_channel',
        channel: { kind: 'trigger_channel' },
        people: [
          { kind: 'trigger_user' },
          { kind: 'answer', field: 'who' },
          { kind: 'group', group_id: 'g-1' },
          { kind: 'group', group_id: 'g-gone' },
          { kind: 'answer', field: 'gone' },
        ],
      },
    ]);

    const chosen = within(card).getByTestId('workflow-step-invitees');
    expect(chosen).toHaveAccessibleName(s.people);
    const names = [s.whoReacted, s.answer, `@${HOSTILE}`, s.deletedGroup, s.goneQuestion];
    expect(
      within(chosen)
        .getAllByRole('listitem')
        .map((item) => item.textContent),
    ).toEqual(names);
    expect(
      within(chosen)
        .getAllByRole('button')
        .map((button) => button.getAttribute('aria-label')),
    ).toEqual(names.map(s.dontAdd));
    expect(optionsOf(within(card).getByTestId('workflow-step-invitee-add'))).toEqual([s.nobodyElse]);
  });

  it('names the emoji to react with', () => {
    const [card] = renderSteps([{ type: 'add_reaction', emoji: '' }]);

    expect(titleOf(card)).toHaveTextContent(exactly(s.labels.add_reaction));
    const emoji = within(card).getByTestId('workflow-step-emoji');
    expect(emoji).toHaveAccessibleName(s.emoji);
    expect(emoji).toHaveAccessibleDescription(s.emojiHint);
    expect(emoji).toHaveTextContent(exactly(s.pickEmoji));
  });

  it('says what is missing when it cannot save', async () => {
    renderSteps([{ type: 'send_message', channel_id: '', text: 'x' }]);
    fireEvent.click(screen.getByTestId('workflow-save'));
    await waitFor(() =>
      expect(screen.getByTestId('workflow-error')).toHaveTextContent(exactly(s.missingChannel)),
    );
    expect(hooks.update).not.toHaveBeenCalled();
  });

  it('asks for the trigger’s channel before anything else', async () => {
    renderSteps([{ type: 'send_message', channel_id: '', text: 'x' }], { ...REACTION, channel_id: '' });
    fireEvent.click(screen.getByTestId('workflow-save'));
    await waitFor(() =>
      expect(screen.getByTestId('workflow-error')).toHaveTextContent(exactly(s.missingTrigger)),
    );
    expect(hooks.update).not.toHaveBeenCalled();
  });
});
