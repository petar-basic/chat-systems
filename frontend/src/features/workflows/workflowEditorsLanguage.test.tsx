import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import type { ReactNode } from 'react';
import { render, screen, within } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import i18n from '@/lib/i18n';
import type { Channel, WorkspaceMember } from '@/stores/workspace';
import type { ListColumn } from '@/features/lists/listModel';
import { WorkflowEditor } from './WorkflowEditor';
import type { AppStep, OfferedStep, Step, StepProvider, Trigger, Workflow } from './workflowModel';

const HOSTILE = '<img src=x onerror="alert(1)"> {{name}}';

const hooks = vi.hoisted(() => ({
  providers: [] as unknown[],
  listsLoading: false,
}));

vi.mock('./useWorkflows', () => ({
  useWorkflows: () => ({ isLoading: false, data: [] }),
  useWorkflowActions: () => ({
    create: { mutateAsync: vi.fn(), isPending: false },
    update: { mutateAsync: vi.fn(), isPending: false },
    enable: { mutateAsync: vi.fn(), isPending: false },
    disable: { mutateAsync: vi.fn(), isPending: false },
    takeOver: { mutateAsync: vi.fn(), isPending: false },
    rotate: { mutateAsync: vi.fn(), isPending: false },
    remove: { mutateAsync: vi.fn(), isPending: false },
  }),
  useWorkflowRuns: () => ({ isLoading: false, data: [] }),
  useWorkflowStepApps: () => ({ data: hooks.providers }),
}));

const column = (id: string, name: string, kind: ListColumn['kind'], choices: string[] = []): ListColumn => ({
  id,
  list_id: 'l-1',
  name,
  kind,
  position: 0,
  hidden: false,
  due: false,
  options: { choices: choices.map((label, i) => ({ id: `${id}-${i}`, label, color: 'gray' })) },
});

const COLUMNS: Record<string, ListColumn[]> = {
  'l-1': [
    column('c-text', HOSTILE, 'text'),
    column('c-who', 'Who', 'person'),
    column('c-kind', 'Kind', 'select', [HOSTILE, 'Other']),
    column('c-done', 'Done', 'checkbox'),
    column('c-tags', 'Tags', 'multi_select'),
    column('c-due', 'Due', 'date'),
  ],
  'l-text': [column('c-only', 'Only', 'text')],
  'l-empty': [],
};

vi.mock('@/features/lists/useLists', () => ({
  useWorkspaceLists: () => ({
    isLoading: hooks.listsLoading,
    data: hooks.listsLoading ? undefined : [{ id: 'l-1', title: HOSTILE }],
  }),
  useListDetail: (id: string) => ({
    isLoading: false,
    data: COLUMNS[id] ? { columns: COLUMNS[id] } : undefined,
  }),
  listDetailQuery: (id: string) => ({
    queryKey: ['list', id],
    queryFn: async () => ({ columns: COLUMNS[id] ?? [] }),
    initialData: { columns: COLUMNS[id] ?? [] },
  }),
}));

vi.mock('@/features/people/hooks/useProfileFields', async (original) => ({
  ...(await original<typeof import('@/features/people/hooks/useProfileFields')>()),
  useProfileFields: () => ({
    fields: [
      { id: 'pf-1', label: HOSTILE, kind: 'text', options: [] },
      { id: 'pf-2', label: 'Start', kind: 'date', options: [] },
    ],
  }),
}));

vi.mock('@/features/workspace/hooks/useUserGroups', async (original) => ({
  ...(await original<typeof import('@/features/workspace/hooks/useUserGroups')>()),
  useUserGroups: () => ({ data: [] }),
}));

const STRINGS = {
  en: {
    checks: 'It checks',
    pickValue: 'Pick a value',
    nothingYet: 'Nothing to check yet',
    groups: ['From the trigger and forms', 'Their profile', 'List items'],
    profile: [`Their profile: ${HOSTILE}`, 'Their profile: Start'],
    columns: [HOSTILE, 'Who', 'Kind', 'Done', 'Tags', 'Due'].map((name) => `Step 2 item: ${name}`),
    condition: 'Condition',
    ops: ['is', 'is one of', 'contains', 'is greater than', 'is empty'],
    dateOps: ['is', 'is after', 'is empty'],
    hint: 'Each path runs its own steps, then the workflow carries on with the step after the branch.',
    anyOf: 'Any of',
    separate: 'Separate them with commas.',
    examples: 'bug, outage',
    matches: 'People it matches',
    left: 'Someone who left',
    remove: (name: string) => `Remove ${name}`,
    addPerson: 'Add a person',
    pickPerson: 'Pick a person',
    person: 'Person',
    choice: 'Choice',
    pickChoice: 'Pick a choice',
    date: 'Date',
    numberOrDate: 'Number or date',
    value: 'Value',
    example: 'urgent',
    list: 'List',
    loading: 'Loading lists…',
    pickList: 'Pick a list',
    from: 'The item added by',
    pickStep: 'Pick a step',
    addFirst: 'Add a list item in an earlier step first',
    fromStep: (n: number) => `Step ${n} · Add a list item`,
    gone: 'You can no longer open that list.',
    noUpdatable: 'That list has no person, choice or checkbox column.',
    noColumns: 'That list has no columns yet.',
    updateHint: 'Set these on the item. Leave one empty to keep it as is.',
    addHint: 'Leave a column empty to skip it.',
    match: 'Fill from the form answers',
    columnsList: 'Columns',
    textCell: `${HOSTILE} · Text`,
    checkbox: ['Leave empty', 'Checked', 'Unchecked'],
    variables: 'Variables',
    insertInto: (name: string) => `Insert a variable into ${name}`,
    insertMenu: 'Insert variable…',
    multiExample: 'One, Two',
    removed: 'The app that runs this step was removed. Runs fail here until you replace the step.',
    noInputs: 'This step takes no inputs.',
    outputs: `Later steps can use what it hands back: ${HOSTILE}, N, D.`,
    pickChannel: 'Pick a channel',
    pickOne: 'Pick one',
    leaveEmpty: 'Leave it empty',
    fromWorkflow: 'From this workflow',
    people: 'People',
    channels: 'Channels',
    yesNo: ['Yes', 'No'],
    typeNumber: 'Type a number',
    pickDate: 'Pick a date',
    valueOf: (title: string) => `${title}: value`,
    formTitle: 'Form title',
    titleExample: 'Request time off',
    questions: 'Questions',
    question: (n: number) => `Question ${n}`,
    questionExample: 'How many days?',
    kind: 'Answer',
    kinds: ['Short answer', 'Long answer', 'Choice', 'Person', 'Date'],
    removeQuestion: (n: number) => `Remove question ${n}`,
    choices: 'Choices',
    onePerLine: 'One per line',
    required: 'Required',
    variable: (token: string) => `Later steps use it as ${token}`,
    addQuestion: 'Add a question',
  },
  ja: {
    checks: '調べる値',
    pickValue: '値を選んでください',
    nothingYet: '調べられる値がまだありません',
    groups: ['トリガーとフォームの値', '本人のプロフィール', 'リストのアイテム'],
    profile: [`本人のプロフィール: ${HOSTILE}`, '本人のプロフィール: Start'],
    columns: [HOSTILE, 'Who', 'Kind', 'Done', 'Tags', 'Due'].map((name) => `ステップ 2 のアイテム: ${name}`),
    condition: '条件',
    ops: ['次の値と等しい', '次のいずれかと等しい', '次の値を含む', '次の値より大きい', '空欄'],
    dateOps: ['次の値と等しい', '次の日付より後', '空欄'],
    hint: 'それぞれの分岐のステップを実行したあと、分岐の次のステップへ進みます。',
    anyOf: '次のいずれか',
    separate: 'カンマ（,）で区切ってください。',
    examples: '不具合, 障害',
    matches: '対象のメンバー',
    left: '退出したメンバー',
    remove: (name: string) => `${name} を外す`,
    addPerson: 'メンバーを追加',
    pickPerson: 'メンバーを選んでください',
    person: 'メンバー',
    choice: '選択肢',
    pickChoice: '選択肢を選んでください',
    date: '日付',
    numberOrDate: '数値または日付',
    value: '値',
    example: '至急',
    list: 'リスト',
    loading: 'リストを読み込んでいます…',
    pickList: 'リストを選んでください',
    from: '対象のアイテム',
    pickStep: 'ステップを選んでください',
    addFirst: '先に、前のステップでリストにアイテムを追加してください',
    fromStep: (n: number) => `ステップ ${n} · リストにアイテムを追加`,
    gone: 'そのリストはもう開けません。',
    noUpdatable: 'そのリストには、メンバー、単一選択、チェックボックスの列がありません。',
    noColumns: 'そのリストには、まだ列がありません。',
    updateHint: 'アイテムに設定する値です。空欄の列は、今の値のまま変わりません。',
    addHint: '空欄の列には何も入りません。',
    match: 'フォームの回答から入力',
    columnsList: '列',
    textCell: `${HOSTILE} · テキスト`,
    checkbox: ['空欄のまま', 'チェックあり', 'チェックなし'],
    variables: '変数',
    insertInto: (name: string) => `${name} に変数を挿入`,
    insertMenu: '変数を挿入…',
    multiExample: '選択肢A, 選択肢B',
    removed:
      'このステップを実行するアプリは削除されました。ステップを置き換えるまで、実行はここで失敗します。',
    noInputs: 'このステップに入力する値はありません。',
    outputs: `後のステップでは、このステップが返す値を使えます: ${HOSTILE}、N、D`,
    pickChannel: 'チャンネルを選んでください',
    pickOne: '選んでください',
    leaveEmpty: '空欄のまま',
    fromWorkflow: 'このワークフローの値',
    people: 'メンバー',
    channels: 'チャンネル',
    yesNo: ['はい', 'いいえ'],
    typeNumber: '数値を入力',
    pickDate: '日付を選ぶ',
    valueOf: (title: string) => `${title}: 値`,
    formTitle: 'フォームの題名',
    titleExample: '休暇の申請',
    questions: '質問',
    question: (n: number) => `質問 ${n}`,
    questionExample: '何日間ですか?',
    kind: '回答の形式',
    kinds: ['短い回答', '長い回答', '選択式', 'メンバー', '日付'],
    removeQuestion: (n: number) => `質問 ${n} を削除`,
    choices: '選択肢',
    onePerLine: '1 行に 1 つ',
    required: '必須',
    variable: (token: string) => `後のステップでは ${token} として使えます`,
    addQuestion: '質問を追加',
  },
};

const exactly = (text: string) => new RegExp(`^${text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}$`);

const noInjectedMarkup = () => expect(document.querySelector('[onerror]')).toBeNull();

const channel = (id: string, name: string) =>
  ({ id, name, channel_type: 'public', is_archived: false }) as Channel;
const CHANNELS = [channel('c-general', 'general')];
const member = (user_id: string, display_name: string) =>
  ({ user_id, display_name, email: `${user_id}@x.dev`, role: 'member' }) as WorkspaceMember;
const MEMBERS = [member('u-me', 'Me'), member('u-bob', HOSTILE)];

const REACTION: Trigger = { type: 'reaction_added', channel_id: 'c-general', emoji: '🚨' };

const workflow = (steps: Step[], trigger: Trigger): Workflow => ({
  id: 'w-1',
  workspace_id: 'ws',
  name: 'Editors',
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
const groupsOf = (select: HTMLElement) =>
  Array.from(select.querySelectorAll('optgroup')).map((group) => group.label);
const groupOptions = (select: HTMLElement, label: string) =>
  Array.from(
    Array.from(select.querySelectorAll('optgroup'))
      .find((group) => group.label === label)
      ?.querySelectorAll('option') ?? [],
  ).map((option) => option.textContent);

const FORM: Step = {
  type: 'form',
  to: { kind: 'trigger_user' },
  title: 'Intake',
  fields: [
    { name: 'who', label: 'Who', kind: 'person', options: [], required: true },
    { name: 'pick', label: 'Pick', kind: 'select', options: [HOSTILE, 'Other'], required: true },
    { name: 'when', label: 'When', kind: 'date', options: [], required: true },
    { name: 'note', label: 'Note', kind: 'short_text', options: [], required: true },
  ],
};

const branch = (value: string, test: Extract<Step, { type: 'branch' }>['test']): Step => ({
  type: 'branch',
  value,
  test,
  then: [],
  otherwise: [],
});

const RUN: OfferedStep = {
  id: 's-run',
  app_id: 'app-1',
  callback_id: 'run',
  title: 'Run',
  description: 'Does it',
  inputs: [
    { name: 'note', title: HOSTILE, kind: 'text', required: true },
    { name: 'who', title: 'Who', kind: 'person', required: true },
    { name: 'where', title: 'Where', kind: 'channel', required: true },
    { name: 'ok', title: 'OK', kind: 'boolean', required: true },
    { name: 'backup', title: 'Backup', kind: 'person', required: false },
    { name: 'count', title: 'Count', kind: 'number', required: false },
    { name: 'due', title: 'Due', kind: 'date', required: false },
  ],
  outputs: [
    { name: 'out', title: HOSTILE, kind: 'text', required: true },
    { name: 'n', title: 'N', kind: 'number', required: true },
    { name: 'd', title: 'D', kind: 'date', required: true },
  ],
};
const BARE: OfferedStep = {
  ...RUN,
  id: 's-bare',
  callback_id: 'bare',
  title: 'Bare',
  inputs: [],
  outputs: [],
};
const APP: StepProvider = {
  app_id: 'app-1',
  name: HOSTILE,
  icon_url: null,
  problem: null,
  steps: [RUN, BARE],
};
const appStepOf = (offered: OfferedStep): AppStep => ({
  type: 'app_step',
  app_id: offered.app_id,
  callback_id: offered.callback_id,
  title: offered.title,
  inputs: offered.inputs,
  outputs: offered.outputs,
  values: {},
});

describe.each(['en', 'ja'] as const)('workflow step editors in %s', (language) => {
  const s = STRINGS[language];

  beforeEach(async () => {
    hooks.providers = [];
    hooks.listsLoading = false;
    await i18n.changeLanguage(language);
  });

  afterEach(async () => {
    noInjectedMarkup();
    await i18n.changeLanguage('en');
  });

  it('names what a branch checks, with profile fields and list columns as they were named', () => {
    const [, , card, dated] = renderSteps([
      FORM,
      { type: 'add_list_item', list_id: 'l-1', cells: [] },
      branch('', { op: 'equals', value: '' }),
      branch('profile.pf-2', { op: 'greater_than', value: '' }),
    ]);

    const value = within(card).getByTestId('workflow-branch-value');
    expect(value).toHaveAccessibleName(s.checks);
    expect(optionsOf(value)[0]).toBe(s.pickValue);
    expect(groupsOf(value)).toEqual(s.groups);
    expect(groupOptions(value, s.groups[1])).toEqual(s.profile);
    expect(groupOptions(value, s.groups[2])).toEqual(s.columns);

    const op = within(card).getByTestId('workflow-branch-op');
    expect(op).toHaveAccessibleName(s.condition);
    expect(optionsOf(op)).toEqual(s.ops);
    expect(within(card).getByText(exactly(s.hint))).toBeInTheDocument();

    expect(optionsOf(within(dated).getByTestId('workflow-branch-op'))).toEqual(s.dateOps);
    expect(within(dated).getByTestId('workflow-branch-operand')).toHaveAccessibleName(s.date);
  });

  it('says when a branch has nothing to check yet', () => {
    const [card] = renderSteps([branch('', { op: 'equals', value: '' })], {
      type: 'schedule',
      days: ['mon'],
      time: '09:00',
      timezone: 'UTC',
    });

    expect(optionsOf(within(card).getByTestId('workflow-branch-value'))).toEqual([s.nothingYet]);
  });

  it('names the values a branch matches any of, with choices and people as they were named', () => {
    const [, choice, people, text] = renderSteps([
      FORM,
      branch('form.pick', { op: 'one_of', values: [] }),
      branch('form.who', { op: 'one_of', values: ['u-bob', 'u-gone'] }),
      branch('form.note', { op: 'one_of', values: [] }),
    ]);

    const choices = within(choice).getByRole('group', { name: s.anyOf });
    expect(
      within(choices)
        .getAllByRole('checkbox')
        .map((box) => box.closest('label')?.textContent),
    ).toEqual([HOSTILE, 'Other']);

    const matched = within(people).getByRole('list', { name: s.matches });
    expect(
      within(matched)
        .getAllByRole('listitem')
        .map((item) => item.textContent),
    ).toEqual([HOSTILE, s.left]);
    expect(
      within(matched)
        .getAllByRole('button')
        .map((button) => button.getAttribute('aria-label')),
    ).toEqual([s.remove(HOSTILE), s.remove(s.left)]);
    const add = within(people).getByTestId('workflow-branch-person-add');
    expect(add).toHaveAccessibleName(s.addPerson);
    expect(optionsOf(add)).toEqual([s.pickPerson, 'Me']);

    const values = within(text).getByTestId('workflow-branch-values');
    expect(values).toHaveAccessibleName(s.anyOf);
    expect(values).toHaveAccessibleDescription(s.separate);
    expect(values).toHaveAttribute('placeholder', s.examples);
  });

  it('names the one value a branch compares with', () => {
    const cards = renderSteps([
      FORM,
      branch('form.who', { op: 'equals', value: '' }),
      branch('form.pick', { op: 'equals', value: '' }),
      branch('form.note', { op: 'equals', value: '' }),
      branch('form.note', { op: 'greater_than', value: '' }),
      branch('form.when', { op: 'equals', value: '' }),
    ]);
    const operand = (i: number) => within(cards[i]).getByTestId('workflow-branch-operand');

    expect(operand(1)).toHaveAccessibleName(s.person);
    expect(optionsOf(operand(1))).toEqual([s.pickPerson, 'Me', HOSTILE]);
    expect(operand(2)).toHaveAccessibleName(s.choice);
    expect(optionsOf(operand(2))).toEqual([s.pickChoice, HOSTILE, 'Other']);
    expect(operand(3)).toHaveAccessibleName(s.value);
    expect(operand(3)).toHaveAttribute('placeholder', s.example);
    expect(operand(4)).toHaveAccessibleName(s.numberOrDate);
    expect(operand(4)).toHaveAttribute('placeholder', '500');
    expect(operand(5)).toHaveAccessibleName(s.date);
  });

  it('names the fields of a step that adds a list item, with the list and columns as they were named', () => {
    const [, pick, card] = renderSteps([
      FORM,
      { type: 'add_list_item', list_id: '', cells: [] },
      { type: 'add_list_item', list_id: 'l-1', cells: [] },
    ]);

    const list = within(pick).getByTestId('workflow-step-list');
    expect(list).toHaveAccessibleName(s.list);
    expect(optionsOf(list)).toEqual([s.pickList, HOSTILE]);

    expect(within(card).getByText(exactly(s.addHint))).toBeInTheDocument();
    expect(within(card).getByTestId('workflow-step-match')).toHaveTextContent(exactly(s.match));
    const cells = within(card).getByRole('list', { name: s.columnsList });
    const cell = (name: string) =>
      within(cells)
        .getAllByTestId('workflow-cell')
        .find((row) => row.dataset.column === name) as HTMLElement;

    expect(within(cell(HOSTILE)).getByTestId('workflow-cell-value')).toHaveAccessibleName(s.textCell);
    const insert = within(cell(HOSTILE)).getByTestId('workflow-cell-variable');
    expect(insert).toHaveAccessibleName(s.insertInto(HOSTILE));
    expect(optionsOf(insert)[0]).toBe(s.insertMenu);

    const who = within(cell('Who')).getByTestId('workflow-cell-value');
    expect(optionsOf(who).slice(0, 3)).toEqual([s.checkbox[0], 'Me', HOSTILE]);
    expect(groupsOf(who)).toEqual([s.variables]);
    expect(optionsOf(within(cell('Kind')).getByTestId('workflow-cell-value')).slice(0, 3)).toEqual([
      s.checkbox[0],
      HOSTILE,
      'Other',
    ]);
    expect(optionsOf(within(cell('Done')).getByTestId('workflow-cell-value')).slice(0, 3)).toEqual(
      s.checkbox,
    );
    expect(within(cell('Tags')).getByTestId('workflow-cell-value')).toHaveAttribute(
      'placeholder',
      s.multiExample,
    );
    expect(within(cell('Due')).getByTestId('workflow-cell-value')).toHaveAttribute(
      'placeholder',
      'YYYY-MM-DD',
    );
  });

  it('says when the lists are loading', () => {
    hooks.listsLoading = true;
    const [card] = renderSteps([{ type: 'add_list_item', list_id: '', cells: [] }]);

    expect(optionsOf(within(card).getByTestId('workflow-step-list'))).toEqual([s.loading]);
  });

  it('names the fields of a step that updates a list item, and says when a list can’t be used', () => {
    const [, update, , empty, none, gone, alone] = renderSteps([
      { type: 'add_list_item', list_id: 'l-1', cells: [] },
      { type: 'update_list_item', from_step: 0, cells: [] },
      { type: 'add_list_item', list_id: 'l-text', cells: [] },
      { type: 'update_list_item', from_step: 2, cells: [] },
      { type: 'add_list_item', list_id: 'l-empty', cells: [] },
      { type: 'add_list_item', list_id: 'l-gone', cells: [] },
      { type: 'update_list_item', from_step: 9, cells: [] },
    ]);

    const from = within(update).getByTestId('workflow-step-from');
    expect(from).toHaveAccessibleName(s.from);
    expect(optionsOf(from)).toEqual([s.pickStep, s.fromStep(1)]);
    expect(within(update).getByText(exactly(s.updateHint))).toBeInTheDocument();
    expect(optionsOf(within(alone).getByTestId('workflow-step-from'))).toEqual([
      s.pickStep,
      s.fromStep(1),
      s.fromStep(3),
      s.fromStep(5),
      s.fromStep(6),
    ]);

    expect(within(empty).getByTestId('workflow-step-no-columns')).toHaveTextContent(exactly(s.noUpdatable));
    expect(within(none).getByTestId('workflow-step-no-columns')).toHaveTextContent(exactly(s.noColumns));
    expect(within(gone).getByTestId('workflow-step-list-missing')).toHaveTextContent(exactly(s.gone));
  });

  it('says to add a list item first when no earlier step adds one', () => {
    const [card] = renderSteps([{ type: 'update_list_item', from_step: 0, cells: [] }]);

    expect(optionsOf(within(card).getByTestId('workflow-step-from'))).toEqual([s.addFirst]);
  });

  it('names the inputs and outputs of an app step as the app titled them', () => {
    hooks.providers = [APP];
    const [first, second, bare] = renderSteps([appStepOf(RUN), appStepOf(RUN), appStepOf(BARE)]);

    expect(within(first).getByTestId('workflow-app-variable-note')).toHaveAccessibleName(
      s.insertInto(HOSTILE),
    );
    const who = within(first).getByTestId('workflow-app-input-who');
    expect(optionsOf(who)[0]).toBe(s.pickPerson);
    expect(groupsOf(who)).toEqual([s.fromWorkflow, s.people]);
    expect(groupOptions(who, s.people)).toEqual(['Me', HOSTILE]);
    const where = within(first).getByTestId('workflow-app-input-where');
    expect(optionsOf(where)[0]).toBe(s.pickChannel);
    expect(groupsOf(where)).toEqual([s.fromWorkflow, s.channels]);
    const ok = within(first).getByTestId('workflow-app-input-ok');
    expect(optionsOf(ok)).toEqual([s.pickOne, ...s.yesNo]);
    expect(groupsOf(ok)).toEqual([s.value]);
    expect(optionsOf(within(first).getByTestId('workflow-app-input-backup'))[0]).toBe(s.leaveEmpty);
    expect(within(first).getByTestId('workflow-app-outputs')).toHaveTextContent(exactly(s.outputs));

    const count = within(second).getByTestId('workflow-app-input-count-source');
    expect(optionsOf(count)[0]).toBe(s.typeNumber);
    expect(within(second).getByTestId('workflow-app-input-count')).toHaveAccessibleName(s.valueOf('Count'));
    expect(optionsOf(within(second).getByTestId('workflow-app-input-due-source'))[0]).toBe(s.pickDate);
    expect(within(second).getByTestId('workflow-app-input-due')).toHaveAccessibleName(s.valueOf('Due'));

    expect(within(bare).getByText(exactly(s.noInputs))).toBeInTheDocument();
  });

  it('warns when the app behind a step was removed', () => {
    const [card] = renderSteps([appStepOf(RUN)]);

    expect(within(card).getByTestId('workflow-app-warning')).toHaveTextContent(exactly(s.removed));
  });

  it('names the fields of a form, with each question’s variable kept as written', () => {
    const [card] = renderSteps([
      {
        type: 'form',
        to: { kind: 'trigger_user' },
        title: '',
        fields: [
          { name: 'pick', label: HOSTILE, kind: 'select', options: [HOSTILE], required: false },
          { name: HOSTILE, label: '', kind: 'short_text', options: [], required: true },
        ],
      },
    ]);

    const title = within(card).getByTestId('workflow-form-title');
    expect(title).toHaveAccessibleName(s.formTitle);
    expect(title).toHaveAttribute('placeholder', s.titleExample);
    expect(within(card).getByRole('list', { name: s.questions })).toBeInTheDocument();

    const labels = within(card).getAllByTestId('workflow-form-field-label');
    expect(labels[0]).toHaveAccessibleName(s.question(1));
    expect(labels[1]).toHaveAccessibleName(s.question(2));
    expect(labels[0]).toHaveAttribute('placeholder', s.questionExample);
    expect(labels[0]).toHaveValue(HOSTILE);

    const kind = within(card).getAllByTestId('workflow-form-field-kind')[0];
    expect(kind).toHaveAccessibleName(s.kind);
    expect(optionsOf(kind)).toEqual(s.kinds);
    expect(within(card).getAllByTestId('workflow-form-field-remove')[0]).toHaveAccessibleName(
      s.removeQuestion(1),
    );
    const options = within(card).getByTestId('workflow-form-field-options');
    expect(options).toHaveAccessibleName(s.choices);
    expect(options).toHaveAccessibleDescription(s.onePerLine);
    expect(within(card).getAllByRole('checkbox', { name: s.required })).toHaveLength(2);

    const tokens = ['{{form.pick}}', `{{form.${HOSTILE}}}`];
    within(card)
      .getAllByTestId('workflow-form-field-variable')
      .forEach((hint, i) => {
        expect(hint).toHaveTextContent(exactly(s.variable(tokens[i])));
        expect(hint.querySelector('code')?.textContent).toBe(tokens[i]);
      });
    expect(within(card).getByTestId('workflow-form-field-add')).toHaveTextContent(exactly(s.addQuestion));
  });
});
