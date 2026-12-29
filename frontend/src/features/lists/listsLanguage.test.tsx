import { describe, it, expect, vi, beforeAll, beforeEach, afterEach } from 'vitest';
import type { ReactNode } from 'react';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router';
import i18n from '@/lib/i18n';
import type { Channel, WorkspaceMember } from '@/stores/workspace';
import { ListView } from './ListView';
import { ListBoard } from './ListBoard';
import { ListGrid } from './ListGrid';
import { ColumnDialog } from './ColumnDialog';
import { ViewControls } from './ViewControls';
import { ChannelListsMenu } from './ChannelListsMenu';
import { NewListModal } from './NewListModal';
import { peopleFrom } from './people';
import type { ColumnActions } from './ColumnMenu';
import type { ListColumn, ListDetail, ListItem } from './listModel';
import type { SavedView, ViewConfig } from './viewModel';
import type { useColumnActions } from './useLists';

const HOSTILE = '<img src=x onerror="alert(1)"> {{name}}';

const { toastError, toastInfo, hooks } = vi.hoisted(() => ({
  toastError: vi.fn(),
  toastInfo: vi.fn(),
  hooks: {
    detail: { data: undefined as unknown, isLoading: false, isError: false },
    items: { data: undefined as unknown, isLoading: false },
    lists: { data: [] as unknown[], isLoading: false },
    comments: { data: [] as unknown[], isLoading: false },
    createList: vi.fn(),
    mutate: vi.fn(),
    mutateAsync: vi.fn(),
  },
}));

vi.mock('@/shared/components/Toast', () => ({
  toast: { error: toastError, info: toastInfo, success: vi.fn() },
}));

vi.mock('@/features/channel/data', () => ({
  useChannelModeration: () => ({ canPost: true, canModerate: true, members: [] }),
}));

vi.mock('@/features/messaging', () => ({
  MessageInput: (props: { placeholder?: string }) => <div data-qa="fake-composer">{props.placeholder}</div>,
  RichTextDisplay: ({ content }: { content: string }) => <span>{content}</span>,
}));

vi.mock('./useLists', () => {
  const action = () => ({ mutate: hooks.mutate, mutateAsync: hooks.mutateAsync, isPending: false });
  return {
    useListDetail: () => hooks.detail,
    useListItems: () => hooks.items,
    useChannelLists: () => hooks.lists,
    useCreateList: () => ({ mutate: hooks.createList, isPending: false }),
    useRenameList: action,
    useDeleteList: action,
    useColumnActions: () => ({
      add: action(),
      update: action(),
      setHidden: action(),
      setDue: action(),
      preview: vi.fn(),
      remove: action(),
      reorder: action(),
    }),
    useItemActions: () => ({ create: action(), update: action(), remove: action(), move: action() }),
    useViewActions: () => ({ create: action(), update: action(), remove: action(), reorder: action() }),
    useItemComments: () => hooks.comments,
    useCommentActions: () => ({ add: action(), edit: action(), remove: action() }),
  };
});

beforeAll(() => {
  Object.defineProperty(HTMLElement.prototype, 'clientHeight', { configurable: true, get: () => 600 });
  Object.defineProperty(HTMLElement.prototype, 'clientWidth', { configurable: true, get: () => 1200 });
});

const column = (
  id: string,
  name: string,
  kind: ListColumn['kind'],
  extra: Partial<ListColumn> = {},
): ListColumn => ({
  id,
  list_id: 'l-1',
  position: 0,
  name,
  kind,
  options: {},
  hidden: false,
  due: false,
  ...extra,
});

const item = (id: string, values: ListItem['values'], extra: Partial<ListItem> = {}): ListItem => ({
  id,
  list_id: 'l-1',
  rank: id,
  values,
  comment_count: 0,
  created_by: 'u-evil',
  created_at: '2026-10-01T00:00:00Z',
  updated_at: '2026-10-01T00:00:00Z',
  ...extra,
});

const view = (id: string, name: string, kind: SavedView['kind'] = 'table', config: ViewConfig = {}) =>
  ({ id, list_id: 'l-1', name, kind, position: id === 'v-1' ? 0 : 1, config }) as SavedView;

const member = (user_id: string, display_name: string) =>
  ({ user_id, display_name, email: `${user_id}@x.dev`, role: 'member' }) as WorkspaceMember;
const MEMBERS = [member('u-me', 'Ana'), member('u-evil', HOSTILE)];
const PEOPLE = peopleFrom(MEMBERS, null);

const TITLE = column('c-title', 'Task', 'text');
const STATUS = column('c-status', HOSTILE, 'select', {
  options: { choices: [{ id: 's-1', label: HOSTILE, color: 'red' }] },
});
const OWNER = column('c-owner', 'Owner', 'person');
const DUE = column('c-due', 'Due', 'date', { due: true });
const SECRET = column('c-secret', HOSTILE, 'text', { hidden: true });

const CHANNEL = { id: 'ch-1', name: HOSTILE, channel_type: 'public' } as Channel;

function detailOf(views: SavedView[], columns = [TITLE, STATUS, OWNER, DUE, SECRET]): ListDetail {
  return {
    list: {
      id: 'l-1',
      workspace_id: 'ws-1',
      channel_id: 'ch-1',
      title: HOSTILE,
      created_by: 'u-me',
    },
    columns: columns.map((c, position) => ({ ...c, position })),
    views,
  } as unknown as ListDetail;
}

function renderList(path = '/') {
  render(
    <MemoryRouter initialEntries={[path]}>
      <ListView
        workspaceId="ws-1"
        listId="l-1"
        currentUserId="u-me"
        channels={[CHANNEL]}
        members={MEMBERS}
        onOpenChannel={vi.fn()}
        onOpenNav={vi.fn()}
      />
    </MemoryRouter>,
  );
}

const S = {
  en: {
    cancel: 'Cancel',
    channelMenu: ['Lists', 'No lists in this channel yet.', 'New list'],
    newList: ['New list', 'Title', 'Start from', 'Create list', "Couldn't create the list"],
    templates: [
      ['Blank', 'One text column; add the rest as you go.'],
      ['Project tracker', 'Tasks with a status, an owner and a due date.'],
      ['Bug intake', 'Reports with a severity, an assignee and a link.'],
      ['On-call rota', 'Who is primary and secondary, week by week.'],
    ],
    untitledList: 'Untitled list',
    blankColumns: ['Title'],
    projectColumns: ['Task', 'Status', 'Owner', 'Due', 'Priority'],
    projectStatus: ['Not started', 'In progress', 'Blocked', 'Done'],
    loading: 'List',
    missing: "This list doesn't exist, or you can't see it.",
    main: `List ${HOSTILE}`,
    openNavigation: 'Open navigation',
    titleLabel: 'List title',
    rename: 'Rename the list',
    channelText: `in${HOSTILE}`,
    openChannel: `Open ${HOSTILE}`,
    countOne: '1 item',
    countTwo: '2 items',
    countShownOne: '0 of 1 item',
    countShownTwo: '1 of 2 items',
    hidden: '1 hidden',
    showColumn: `Show ${HOSTILE}`,
    listActions: 'List actions',
    deleteList: 'Delete list',
    deleteListTitle: `Delete ${HOSTILE}?`,
    deleteListDescription: 'The list and all of its items will be removed for everyone.',
    noItems: 'No items yet.',
    noMatches: 'No items match this view.',
    views: 'Views',
    viewName: 'View name',
    viewActions: `${HOSTILE} view actions`,
    viewMenu: `${HOSTILE} view`,
    addView: 'Add view',
    table: 'Table',
    board: 'Board',
    renameView: 'Rename',
    moveLeft: 'Move left',
    moveRight: 'Move right',
    deleteView: 'Delete view',
    deleteViewTitle: `Delete the ${HOSTILE} view?`,
    deleteViewDescription: 'The view is removed for everyone. Items stay in the list.',
    deleteColumnTitle: `Delete ${HOSTILE}?`,
    deleteColumnDescription: 'The column and every value in it will be removed for everyone.',
    sort: 'Sort',
    sortNone: "Items keep the list's own order.",
    sortBy: 'Sort by',
    thenBy: 'Then by',
    direction: 'Direction',
    asc: 'Ascending',
    desc: 'Descending',
    addSort: 'Add sort',
    removeSort: 'Remove sort',
    filter: 'Filter',
    mine: 'Only mine',
    dueThisWeek: 'Due this week',
    filterNone: 'Every item is shown.',
    filterColumn: 'Column',
    condition: 'Condition',
    value: 'Value',
    addFilter: 'Add filter',
    removeFilter: 'Remove filter',
    me: 'Me',
    choose: 'Choose…',
    date: 'Date',
    number: 'Number',
    text: 'Text',
    groupBy: 'Group by',
    groupByPlaceholder: 'Group by…',
    groupByColumn: `By ${HOSTILE}`,
    row: 'Row',
    openRow: 'Open row 1',
    openRowOne: 'Open row 2, 1 comment',
    openRowTwo: 'Open row 3, 2 comments',
    allHidden: 'Every column is hidden.',
    newItem: 'New item',
    pickGroup: 'Pick a single-select column to group this board by.',
    addGroup: 'Add a single-select column, like Status, to group this board by.',
    boardLabel: `${HOSTILE}, grouped by ${HOSTILE}`,
    noValue: `No ${HOSTILE}`,
    laneOne: `${HOSTILE}, 1 item`,
    laneTwo: `No ${HOSTILE}, 52 items`,
    untitled: 'Untitled',
    commentOne: '1 comment',
    commentTwo: '2 comments',
    more: 'Show 2 more',
    newInLane: 'New',
    newIn: `New item in ${HOSTILE}`,
    due: 'Due',
    columnMenu: `${HOSTILE} column`,
    editColumn: 'Edit column…',
    hideColumn: 'Hide column',
    useAsDue: 'Use as due date',
    stopUsingAsDue: 'Stop using as due date',
    addColumn: 'Add column',
    deleteColumn: 'Delete column',
    editTitle: 'Edit column',
    save: 'Save',
    name: 'Name',
    kind: 'Kind',
    choices: 'Choices',
    choice: 'Choice 1',
    choiceColor: 'Choice 1 colour',
    removeChoice: 'Remove choice 1',
    addChoice: 'Add choice',
    nameRequired: 'A column needs a name',
    clearAndSaveOne: 'Clear 1 cell and save',
    clearAndSaveTwo: 'Clear 2 cells and save',
    clearingOne: "This change clears 1 cell that can't be converted. Save again to confirm.",
    clearingTwo: "This change clears 2 cells that can't be converted. Save again to confirm.",
    saveFailed: "Couldn't save the column",
    kinds: ['Text', 'Number', 'Select', 'Multi-select', 'Person', 'Date', 'Checkbox', 'Link'],
    colors: ['gray', 'red', 'orange', 'yellow', 'green', 'blue', 'purple', 'pink'],
    invalid: `${HOSTILE}: Enter a number`,
    noChoices: 'This column has no choices yet.',
    pickPerson: `Pick a person for ${HOSTILE}`,
    findPerson: 'Find a person',
    nobody: 'Nobody',
    checked: 'Checked',
    notChecked: 'Not checked',
    itemLabel: 'Item',
    closeItem: 'Close item',
    hiddenInTable: 'Hidden in the table',
    addedBy: `Added by ${HOSTILE} on ${new Date('2026-10-01T00:00:00Z').toLocaleDateString()}`,
    deleteItem: 'Delete item',
    deleteItemTitle: 'Delete this item?',
    deleteItemDescription: `"${HOSTILE}" and every field in it will be removed for everyone.`,
    itemDeleted: 'Item deleted',
    comments: 'Comments',
    noComments: 'No comments yet.',
    edited: '(edited)',
    editComment: 'Edit comment',
    deleteComment: 'Delete comment',
    commentPlaceholder: 'Add a comment…',
    deleteCommentTitle: 'Delete this comment?',
    deleteCommentDescription: 'It will be removed for everyone.',
  },
  ja: {
    cancel: 'キャンセル',
    channelMenu: ['リスト', 'このチャンネルにはまだリストがありません。', '新しいリスト'],
    newList: ['新しいリスト', 'タイトル', 'ひな形', 'リストを作成', 'リストを作成できませんでした'],
    templates: [
      ['空のリスト', 'テキストの列 1 つから始めて、必要に応じて足していきます。'],
      ['プロジェクト管理', '状況、担当者、期限つきのタスク。'],
      ['不具合の受付', '重要度、担当者、リンクつきの報告。'],
      ['当番表', '週ごとの正と副の当番。'],
    ],
    untitledList: '無題のリスト',
    blankColumns: ['タイトル'],
    projectColumns: ['タスク', '状況', '担当者', '期限', '優先度'],
    projectStatus: ['未着手', '進行中', '停滞中', '完了'],
    loading: 'リスト',
    missing: 'このリストは存在しないか、表示する権限がありません。',
    main: `リスト ${HOSTILE}`,
    openNavigation: 'メニューを開く',
    titleLabel: 'リストのタイトル',
    rename: 'リストの名前を変更',
    channelText: `チャンネル:${HOSTILE}`,
    openChannel: `${HOSTILE} を開く`,
    countOne: '1 件',
    countTwo: '2 件',
    countShownOne: '1 件中 0 件',
    countShownTwo: '2 件中 1 件',
    hidden: '非表示の列 1',
    showColumn: `${HOSTILE} を表示`,
    listActions: 'リストの操作',
    deleteList: 'リストを削除',
    deleteListTitle: `${HOSTILE} を削除しますか?`,
    deleteListDescription: 'リストと、そのすべてのアイテムが、全員の画面から削除されます。',
    noItems: 'アイテムはまだありません。',
    noMatches: 'このビューに合うアイテムはありません。',
    views: 'ビュー',
    viewName: 'ビューの名前',
    viewActions: `ビュー「${HOSTILE}」の操作`,
    viewMenu: `ビュー「${HOSTILE}」`,
    addView: 'ビューを追加',
    table: '表',
    board: 'ボード',
    renameView: '名前を変更',
    moveLeft: '左へ移動',
    moveRight: '右へ移動',
    deleteView: 'ビューを削除',
    deleteViewTitle: `ビュー「${HOSTILE}」を削除しますか?`,
    deleteViewDescription: 'ビューは全員の画面から削除されます。アイテムはリストに残ります。',
    deleteColumnTitle: `${HOSTILE} を削除しますか?`,
    deleteColumnDescription: '列と、その中のすべての値が、全員の画面から削除されます。',
    sort: '並べ替え',
    sortNone: 'リストの元の順番で表示しています。',
    sortBy: '並べ替えの列',
    thenBy: '次に並べ替える列',
    direction: '順番',
    asc: '昇順',
    desc: '降順',
    addSort: '並べ替えを追加',
    removeSort: '並べ替えを削除',
    filter: '絞り込み',
    mine: '自分の担当',
    dueThisWeek: '今週が期限',
    filterNone: 'すべてのアイテムを表示しています。',
    filterColumn: '列',
    condition: '条件',
    value: '値',
    addFilter: '絞り込みを追加',
    removeFilter: '絞り込みを削除',
    me: '自分',
    choose: '選択…',
    date: '日付',
    number: '数値',
    text: 'テキスト',
    groupBy: 'グループ分け',
    groupByPlaceholder: 'グループ分け…',
    groupByColumn: `${HOSTILE}ごと`,
    row: '行',
    openRow: '1 行目を開く',
    openRowOne: '2 行目を開く（コメント 1 件）',
    openRowTwo: '3 行目を開く（コメント 2 件）',
    allHidden: 'すべての列が非表示です。',
    newItem: 'アイテムを追加',
    pickGroup: 'ボードを分ける単一選択の列を選んでください。',
    addGroup: 'ボードを分けるには、「状況」のような単一選択の列を追加してください。',
    boardLabel: `${HOSTILE}（${HOSTILE}ごと）`,
    noValue: `${HOSTILE}なし`,
    laneOne: `${HOSTILE}、1 件`,
    laneTwo: `${HOSTILE}なし、52 件`,
    untitled: '無題',
    commentOne: '1 件のコメント',
    commentTwo: '2 件のコメント',
    more: 'さらに 2 件表示',
    newInLane: '追加',
    newIn: `${HOSTILE} にアイテムを追加`,
    due: '期限',
    columnMenu: `${HOSTILE} 列`,
    editColumn: '列を編集…',
    hideColumn: '列を非表示',
    useAsDue: '期限として使う',
    stopUsingAsDue: '期限として使うのをやめる',
    addColumn: '列を追加',
    deleteColumn: '列を削除',
    editTitle: '列を編集',
    save: '保存',
    name: '名前',
    kind: '種類',
    choices: '選択肢',
    choice: '選択肢 1',
    choiceColor: '選択肢 1 の色',
    removeChoice: '選択肢 1 を削除',
    addChoice: '選択肢を追加',
    nameRequired: '列の名前を入力してください',
    clearAndSaveOne: '1 個のセルを消去して保存',
    clearAndSaveTwo: '2 個のセルを消去して保存',
    clearingOne: 'この変更で、変換できない 1 個のセルが消去されます。よければ、もう一度保存してください。',
    clearingTwo: 'この変更で、変換できない 2 個のセルが消去されます。よければ、もう一度保存してください。',
    saveFailed: '列を保存できませんでした',
    kinds: ['テキスト', '数値', '単一選択', '複数選択', 'メンバー', '日付', 'チェックボックス', 'リンク'],
    colors: ['グレー', '赤', 'オレンジ', '黄', '緑', '青', '紫', 'ピンク'],
    invalid: `${HOSTILE}: 数値を入力してください`,
    noChoices: 'この列にはまだ選択肢がありません。',
    pickPerson: `${HOSTILE} のメンバーを選ぶ`,
    findPerson: 'メンバーを検索',
    nobody: '指定なし',
    checked: 'チェックあり',
    notChecked: 'チェックなし',
    itemLabel: 'アイテム',
    closeItem: 'アイテムを閉じる',
    hiddenInTable: '表では非表示',
    addedBy: `${HOSTILE} さんが ${new Date('2026-10-01T00:00:00Z').toLocaleDateString()} に追加`,
    deleteItem: 'アイテムを削除',
    deleteItemTitle: 'このアイテムを削除しますか?',
    deleteItemDescription: `「${HOSTILE}」と、その中のすべての値が、全員の画面から削除されます。`,
    itemDeleted: 'アイテムを削除しました',
    comments: 'コメント',
    noComments: 'コメントはまだありません。',
    edited: '(編集済み)',
    editComment: 'コメントを編集',
    deleteComment: 'コメントを削除',
    commentPlaceholder: 'コメントを追加…',
    deleteCommentTitle: 'このコメントを削除しますか?',
    deleteCommentDescription: '全員の画面から削除されます。',
  },
} as const;

const exactly = (text: string) => new RegExp(`^${text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}$`);

const noInjectedMarkup = () => expect(document.querySelector('[onerror]')).toBeNull();

const labelled = (role: string, name: string) => {
  const found = screen
    .getAllByRole(role, { hidden: true })
    .filter((el) => el.getAttribute('aria-label') === name);
  expect(found).toHaveLength(1);
  return found[0];
};

const optionTexts = (select: HTMLElement) =>
  Array.from((select as HTMLSelectElement).options).map((option) => option.textContent);

describe.each(['en', 'ja'] as const)('lists in %s', (language) => {
  const s = S[language];

  beforeEach(async () => {
    toastError.mockReset();
    toastInfo.mockReset();
    hooks.createList.mockReset();
    hooks.mutate.mockReset();
    hooks.mutateAsync.mockReset().mockResolvedValue(undefined);
    hooks.detail = { data: undefined, isLoading: false, isError: false };
    hooks.items = { data: undefined, isLoading: false };
    hooks.lists = { data: [], isLoading: false };
    hooks.comments = { data: [], isLoading: false };
    await i18n.changeLanguage(language);
  });

  afterEach(async () => {
    await i18n.changeLanguage('en');
  });

  it('has a word for everything about a cell', () => {
    const english = Object.keys(i18n.getResource('en', 'lists', 'cell'));
    expect(english.length).toBeGreaterThan(0);
    expect(Object.keys(i18n.getResource(language, 'lists', 'cell'))).toEqual(english);
  });

  it('offers the lists of a channel and starts a new one', async () => {
    hooks.createList.mockImplementation((_body, { onError }) => onError(new Error('')));
    render(
      <MemoryRouter>
        <ChannelListsMenu workspaceId="ws-1" channelId="ch-1" canCreate />
      </MemoryRouter>,
    );
    const [button, empty, create] = s.channelMenu;
    fireEvent.click(screen.getByTestId('channel-lists'));
    expect(screen.getByTestId('channel-lists')).toHaveTextContent(exactly(button));
    expect(labelled('menu', button)).toBeInTheDocument();
    expect(screen.getByText(empty)).toBeInTheDocument();
    expect(screen.getByTestId('channel-list-new')).toHaveTextContent(exactly(create));
    fireEvent.click(screen.getByTestId('channel-list-new'));
    expect(screen.queryByTestId('channel-list-new')).toBeNull();

    const [title, titleLabel, startFrom, submit, failed] = s.newList;
    const dialog = screen.getByTestId('new-list-dialog');
    expect(within(dialog).getByRole('heading', { name: title })).toBeInTheDocument();
    expect(within(dialog).getByLabelText(titleLabel)).toBeInTheDocument();
    expect(within(dialog).getByText(startFrom)).toBeInTheDocument();
    expect(within(dialog).getByRole('button', { name: s.cancel })).toBeInTheDocument();
    expect(screen.getByTestId('new-list-submit')).toHaveTextContent(exactly(submit));
    fireEvent.click(screen.getByTestId('new-list-submit'));
    expect(await within(dialog).findByText(failed)).toBeInTheDocument();
  });

  it('offers each template and creates the list with its columns in the language in use', () => {
    render(<NewListModal workspaceId="ws-1" channelId="ch-1" onCreated={vi.fn()} onClose={vi.fn()} />);
    const dialog = screen.getByTestId('new-list-dialog');
    for (const [label, description] of s.templates) {
      expect(within(dialog).getByRole('radio', { name: label })).toHaveAccessibleDescription(description);
    }
    const title = within(dialog).getByLabelText(s.newList[1]);
    expect(title).toHaveAttribute('placeholder', s.untitledList);

    fireEvent.click(screen.getByTestId('new-list-submit'));
    expect(hooks.createList).toHaveBeenLastCalledWith(
      {
        title: s.untitledList,
        channel_id: 'ch-1',
        columns: [{ name: s.blankColumns[0], kind: 'text' }],
        view_name: s.table,
      },
      expect.anything(),
    );

    fireEvent.click(within(dialog).getByRole('radio', { name: s.templates[1][0] }));
    expect(title).toHaveAttribute('placeholder', s.templates[1][0]);
    fireEvent.click(screen.getByTestId('new-list-submit'));
    const [project] = hooks.createList.mock.lastCall!;
    expect(project.title).toBe(s.templates[1][0]);
    expect(project.view_name).toBe(s.table);
    expect(project.columns.map((c: { name: string }) => c.name)).toEqual(s.projectColumns);
    expect(project.columns[1].options.choices.map((c: { label: string }) => c.label)).toEqual(
      s.projectStatus,
    );

    fireEvent.change(title, { target: { value: HOSTILE } });
    fireEvent.click(screen.getByTestId('new-list-submit'));
    expect(hooks.createList.mock.lastCall![0].title).toBe(HOSTILE);
    expect(hooks.createList.mock.lastCall![0].view_name).toBe(s.table);
    expect(title).toHaveValue(HOSTILE);
    noInjectedMarkup();
  });

  it('says while a list loads, and when it cannot be seen', () => {
    hooks.detail = { data: undefined, isLoading: true, isError: false };
    const { unmount } = render(
      <MemoryRouter>
        <ListView
          workspaceId="ws-1"
          listId="l-1"
          currentUserId="u-me"
          channels={[]}
          members={[]}
          onOpenChannel={vi.fn()}
        />
      </MemoryRouter>,
    );
    expect(screen.getByRole('main', { name: s.loading })).toBeInTheDocument();
    unmount();

    hooks.detail = { data: undefined, isLoading: false, isError: true };
    render(
      <MemoryRouter>
        <ListView
          workspaceId="ws-1"
          listId="l-1"
          currentUserId="u-me"
          channels={[]}
          members={[]}
          onOpenChannel={vi.fn()}
        />
      </MemoryRouter>,
    );
    expect(screen.getByRole('main', { name: s.loading })).toBeInTheDocument();
    expect(screen.getByTestId('list-missing')).toHaveTextContent(exactly(s.missing));
  });

  it('names the list, its channel, its items and its hidden columns', () => {
    hooks.detail = { data: detailOf([view('v-1', HOSTILE)]), isLoading: false, isError: false };
    hooks.items = { data: [item('i-1', { 'c-title': 'One' }), item('i-2', {})], isLoading: false };
    renderList();

    expect(screen.getByRole('main', { name: s.main })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: s.openNavigation })).toBeInTheDocument();
    expect(screen.getByTestId('list-title')).toHaveTextContent(exactly(HOSTILE));
    expect(screen.getByTestId('list-title')).toHaveAttribute('data-tooltip', s.rename);
    expect(screen.getByTestId('list-channel')).toHaveTextContent(exactly(s.channelText));
    expect(screen.getByTestId('list-channel')).toHaveAccessibleName(s.openChannel);
    expect(screen.getByTestId('list-channel')).toHaveAttribute('data-tooltip', s.openChannel);
    expect(screen.getByTestId('list-count')).toHaveTextContent(exactly(s.countTwo));

    fireEvent.click(screen.getByTestId('list-title'));
    expect(screen.getByLabelText(s.titleLabel)).toHaveValue(HOSTILE);
    fireEvent.keyDown(screen.getByLabelText(s.titleLabel), { key: 'Escape' });

    expect(screen.getByTestId('list-hidden-columns')).toHaveTextContent(exactly(s.hidden));
    fireEvent.click(screen.getByTestId('list-hidden-columns'));
    expect(screen.getByTestId('list-show-column')).toHaveTextContent(exactly(s.showColumn));
    noInjectedMarkup();
  });

  it('counts one item, and the items a view shows', () => {
    hooks.detail = { data: detailOf([view('v-1', 'All')]), isLoading: false, isError: false };
    hooks.items = { data: [item('i-1', {})], isLoading: false };
    const { unmount } = render(
      <MemoryRouter>
        <ListView
          workspaceId="ws-1"
          listId="l-1"
          currentUserId="u-me"
          channels={[]}
          members={[]}
          onOpenChannel={vi.fn()}
        />
      </MemoryRouter>,
    );
    expect(screen.getByTestId('list-count')).toHaveTextContent(exactly(s.countOne));
    unmount();

    const filters = { filters: [{ column_id: 'c-title', op: 'not_empty' as const }] };
    hooks.detail = {
      data: detailOf([view('v-1', 'Mine', 'table', filters)]),
      isLoading: false,
      isError: false,
    };
    hooks.items = { data: [item('i-1', { 'c-title': 'One' }), item('i-2', {})], isLoading: false };
    const second = render(
      <MemoryRouter>
        <ListView
          workspaceId="ws-1"
          listId="l-1"
          currentUserId="u-me"
          channels={[]}
          members={[]}
          onOpenChannel={vi.fn()}
        />
      </MemoryRouter>,
    );
    expect(screen.getByTestId('list-count')).toHaveTextContent(exactly(s.countShownTwo));
    second.unmount();

    hooks.items = { data: [item('i-2', {})], isLoading: false };
    render(
      <MemoryRouter>
        <ListView
          workspaceId="ws-1"
          listId="l-1"
          currentUserId="u-me"
          channels={[]}
          members={[]}
          onOpenChannel={vi.fn()}
        />
      </MemoryRouter>,
    );
    expect(screen.getByTestId('list-count')).toHaveTextContent(exactly(s.countShownOne));
    expect(screen.getByTestId('list-empty')).toHaveTextContent(exactly(s.noMatches));
  });

  it('says when a list has no items yet', () => {
    hooks.detail = { data: detailOf([view('v-1', 'All')]), isLoading: false, isError: false };
    hooks.items = { data: [], isLoading: false };
    renderList();
    expect(screen.getByTestId('list-empty')).toHaveTextContent(exactly(s.noItems));
  });

  it('deletes the list after asking', () => {
    hooks.detail = { data: detailOf([view('v-1', 'All')]), isLoading: false, isError: false };
    hooks.items = { data: [], isLoading: false };
    renderList();
    fireEvent.click(screen.getByRole('button', { name: s.listActions }));
    expect(screen.getByTestId('list-delete')).toHaveTextContent(exactly(s.deleteList));
    fireEvent.click(screen.getByTestId('list-delete'));
    const confirm = screen.getByTestId('list-delete-confirm');
    expect(within(confirm).getByText(s.deleteListTitle)).toBeInTheDocument();
    expect(within(confirm).getByText(s.deleteListDescription)).toBeInTheDocument();
    expect(within(confirm).getByRole('button', { name: s.deleteList })).toBeInTheDocument();
    noInjectedMarkup();
  });

  it('names the views and what can be done with them', () => {
    hooks.detail = {
      data: detailOf([view('v-1', HOSTILE), view('v-2', 'Second', 'board')]),
      isLoading: false,
      isError: false,
    };
    hooks.items = { data: [], isLoading: false };
    renderList();

    expect(screen.getByRole('tablist', { name: s.views })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: s.addView }));
    const addMenu = labelled('menu', s.addView);
    expect(within(addMenu).getByTestId('list-view-add-table')).toHaveTextContent(exactly(s.table));
    expect(within(addMenu).getByTestId('list-view-add-board')).toHaveTextContent(exactly(s.board));
    fireEvent.click(screen.getByRole('button', { name: s.addView }));

    fireEvent.click(screen.getByRole('button', { name: s.viewActions }));
    const menu = labelled('menu', s.viewMenu);
    expect(within(menu).getByTestId('list-view-rename')).toHaveTextContent(exactly(s.renameView));
    expect(within(menu).getByTestId('list-view-left')).toHaveTextContent(exactly(s.moveLeft));
    expect(within(menu).getByTestId('list-view-right')).toHaveTextContent(exactly(s.moveRight));
    expect(within(menu).getByTestId('list-view-delete')).toHaveTextContent(exactly(s.deleteView));

    fireEvent.click(within(menu).getByTestId('list-view-delete'));
    const confirm = screen.getByTestId('list-view-delete-confirm');
    expect(within(confirm).getByText(s.deleteViewTitle)).toBeInTheDocument();
    expect(within(confirm).getByText(s.deleteViewDescription)).toBeInTheDocument();
    expect(within(confirm).getByRole('button', { name: s.deleteView })).toBeInTheDocument();
    fireEvent.click(within(confirm).getByRole('button', { name: s.cancel }));

    fireEvent.click(screen.getByRole('button', { name: s.viewActions }));
    fireEvent.click(screen.getByTestId('list-view-rename'));
    expect(screen.getByLabelText(s.viewName)).toHaveValue(HOSTILE);
    noInjectedMarkup();
  });

  it('names a view it adds in the language in use', () => {
    hooks.detail = {
      data: detailOf([view('v-1', HOSTILE), view('v-2', s.table)]),
      isLoading: false,
      isError: false,
    };
    hooks.items = { data: [], isLoading: false };
    renderList();
    fireEvent.click(screen.getByRole('button', { name: s.addView }));
    fireEvent.click(screen.getByTestId('list-view-add-table'));
    expect(hooks.mutate).toHaveBeenLastCalledWith(
      expect.objectContaining({ name: `${s.table} 2`, kind: 'table' }),
      expect.anything(),
    );
    fireEvent.click(screen.getByRole('button', { name: s.addView }));
    fireEvent.click(screen.getByTestId('list-view-add-board'));
    expect(hooks.mutate).toHaveBeenLastCalledWith(
      expect.objectContaining({ name: s.board, kind: 'board' }),
      expect.anything(),
    );
    noInjectedMarkup();
  });

  it('names the column menu and asks before deleting a column', () => {
    hooks.detail = { data: detailOf([view('v-1', 'All')]), isLoading: false, isError: false };
    hooks.items = { data: [], isLoading: false };
    renderList();

    const headers = screen.getAllByTestId('list-column-header');
    expect(headers[3]).toHaveTextContent(exactly(`Due${s.due}`));
    fireEvent.click(headers[1]);
    const menu = labelled('menu', s.columnMenu);
    expect(within(menu).getByTestId('list-column-edit')).toHaveTextContent(exactly(s.editColumn));
    expect(within(menu).getByTestId('list-column-left')).toHaveTextContent(exactly(s.moveLeft));
    expect(within(menu).getByTestId('list-column-right')).toHaveTextContent(exactly(s.moveRight));
    expect(within(menu).getByTestId('list-column-hide')).toHaveTextContent(exactly(s.hideColumn));
    expect(within(menu).getByTestId('list-column-add-from-menu')).toHaveTextContent(exactly(s.addColumn));
    expect(within(menu).getByTestId('list-column-delete')).toHaveTextContent(exactly(s.deleteColumn));
    fireEvent.click(within(menu).getByTestId('list-column-delete'));

    const confirm = screen.getByTestId('list-column-delete-confirm');
    expect(within(confirm).getByText(s.deleteColumnTitle)).toBeInTheDocument();
    expect(within(confirm).getByText(s.deleteColumnDescription)).toBeInTheDocument();
    expect(within(confirm).getByRole('button', { name: s.deleteColumn })).toBeInTheDocument();
    fireEvent.click(within(confirm).getByRole('button', { name: s.cancel }));

    fireEvent.click(screen.getAllByTestId('list-column-header')[3]);
    expect(screen.getByTestId('list-column-due-toggle')).toHaveTextContent(exactly(s.stopUsingAsDue));
    fireEvent.keyDown(screen.getByRole('menu', { hidden: true }), { key: 'Escape' });
    noInjectedMarkup();
  });

  it('names the item panel, its fields and its comments', async () => {
    hooks.detail = { data: detailOf([view('v-1', 'All')]), isLoading: false, isError: false };
    hooks.items = { data: [item('i-1', { 'c-title': HOSTILE })], isLoading: false };
    hooks.comments = {
      data: [
        {
          id: 'k-1',
          item_id: 'i-1',
          list_id: 'l-1',
          user_id: 'u-me',
          content: 'hi',
          created_at: '2026-10-20T10:00:00Z',
          edited_at: '2026-10-20T11:00:00Z',
        },
      ],
      isLoading: false,
    };
    renderList('/?item=i-1');

    const panel = screen.getByTestId('list-item-panel');
    expect(panel).toHaveAccessibleName(s.itemLabel);
    expect(within(panel).getByRole('button', { name: s.closeItem })).toBeInTheDocument();
    expect(within(panel).getByLabelText(s.hiddenInTable)).toBeInTheDocument();
    expect(within(panel).getByText(s.addedBy)).toBeInTheDocument();
    expect(optionTexts(within(panel).getByTestId('item-field-person'))[0]).toBe(s.nobody);

    const comments = within(panel).getByTestId('item-comments');
    expect(comments).toHaveAccessibleName(s.comments);
    expect(within(comments).getByText(s.edited)).toBeInTheDocument();
    expect(within(comments).getByRole('button', { name: s.editComment })).toBeInTheDocument();
    expect(within(comments).getByTestId('fake-composer')).toHaveTextContent(exactly(s.commentPlaceholder));
    fireEvent.click(within(comments).getByRole('button', { name: s.deleteComment }));
    const confirmComment = screen.getByTestId('item-comment-delete-confirm');
    expect(within(confirmComment).getByText(s.deleteCommentTitle)).toBeInTheDocument();
    expect(within(confirmComment).getByText(s.deleteCommentDescription)).toBeInTheDocument();
    expect(within(confirmComment).getByRole('button', { name: s.deleteComment })).toBeInTheDocument();
    fireEvent.click(within(confirmComment).getByRole('button', { name: s.cancel }));

    expect(within(panel).getByTestId('list-item-delete')).toHaveTextContent(exactly(s.deleteItem));
    fireEvent.click(within(panel).getByTestId('list-item-delete'));
    const confirm = screen.getByTestId('list-item-delete-confirm');
    expect(within(confirm).getByText(s.deleteItemTitle)).toBeInTheDocument();
    expect(within(confirm).getByText(s.deleteItemDescription)).toBeInTheDocument();
    fireEvent.click(within(confirm).getByRole('button', { name: s.deleteItem }));
    await waitFor(() => expect(toastInfo).toHaveBeenCalledWith(s.itemDeleted));
    noInjectedMarkup();
  });

  it('calls an item with no title by what it is, and says when nobody commented', () => {
    hooks.detail = { data: detailOf([view('v-1', 'All')]), isLoading: false, isError: false };
    hooks.items = { data: [item('i-1', {})], isLoading: false };
    renderList('/?item=i-1');
    const panel = screen.getByTestId('list-item-panel');
    expect(within(panel).getByRole('heading', { name: s.itemLabel })).toBeInTheDocument();
    expect(within(panel).getByTestId('item-comments-empty')).toHaveTextContent(exactly(s.noComments));
  });

  it('names the sort controls', () => {
    const columns = [TITLE, STATUS];
    const config = { group_by: null, sort: [], filters: [] };
    const onChange = vi.fn();
    const { rerender } = render(
      <ViewControls
        kind="table"
        config={config}
        columns={columns}
        people={PEOPLE}
        canEdit
        onChange={onChange}
      />,
    );
    fireEvent.click(screen.getByTestId('list-sort'));
    expect(screen.getByTestId('list-sort')).toHaveTextContent(exactly(s.sort));
    const panel = labelled('group', s.sort);
    expect(within(panel).getByText(s.sortNone)).toBeInTheDocument();
    expect(within(panel).getByTestId('list-sort-add')).toHaveTextContent(exactly(s.addSort));

    rerender(
      <ViewControls
        kind="table"
        config={{
          ...config,
          sort: [
            { column_id: 'c-title', direction: 'asc' },
            { column_id: 'c-status', direction: 'desc' },
          ],
        }}
        columns={columns}
        people={PEOPLE}
        canEdit
        onChange={onChange}
      />,
    );
    expect(screen.getByLabelText(s.sortBy)).toBeInTheDocument();
    expect(screen.getByLabelText(s.thenBy)).toBeInTheDocument();
    expect(optionTexts(screen.getAllByLabelText(s.direction)[0])).toEqual([s.asc, s.desc]);
    expect(screen.getAllByLabelText(s.removeSort)).toHaveLength(2);
    noInjectedMarkup();
  });

  it('names the filter controls and the values each one takes', () => {
    const NUMBER = column('c-num', 'Points', 'number');
    const columns = [TITLE, STATUS, OWNER, DUE, NUMBER];
    const filters = [
      { column_id: 'c-title', op: 'contains' as const },
      { column_id: 'c-num', op: 'gt' as const },
      { column_id: 'c-due', op: 'lt' as const },
      { column_id: 'c-owner', op: 'is' as const, value: ['me'] },
      { column_id: 'c-status', op: 'is' as const },
    ];
    render(
      <ViewControls
        kind="table"
        config={{ group_by: null, sort: [], filters }}
        columns={columns}
        people={PEOPLE}
        canEdit
        onChange={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByTestId('list-filter'));
    expect(screen.getByTestId('list-filter')).toHaveTextContent(exactly(`${s.filter}5`));
    const panel = labelled('group', s.filter);
    expect(within(panel).getByTestId('list-filter-mine')).toHaveTextContent(exactly(s.mine));
    expect(within(panel).getByTestId('list-filter-week')).toHaveTextContent(exactly(s.dueThisWeek));
    expect(within(panel).getAllByLabelText(s.filterColumn)).toHaveLength(5);
    expect(within(panel).getAllByLabelText(s.condition)).toHaveLength(5);
    expect(within(panel).getAllByLabelText(s.removeFilter)).toHaveLength(5);
    expect(within(panel).getByTestId('list-filter-add')).toHaveTextContent(exactly(s.addFilter));

    const values = within(panel).getAllByTestId('list-filter-value');
    expect(within(panel).getAllByLabelText(s.value)).toEqual([values[0], values[1], values[3], values[4]]);
    expect(values[0]).toHaveAttribute('placeholder', s.text);
    expect(values[1]).toHaveAttribute('placeholder', s.number);
    expect(within(panel).getByLabelText(s.date)).toBe(values[2]);
    expect(optionTexts(values[3])).toEqual([s.me, HOSTILE, 'Ana']);
    expect(optionTexts(values[4])).toEqual([s.choose, HOSTILE]);
    noInjectedMarkup();
  });

  it('says when nothing filters a view', () => {
    render(
      <ViewControls
        kind="table"
        config={{ group_by: null, sort: [], filters: [] }}
        columns={[TITLE]}
        people={PEOPLE}
        canEdit
        onChange={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByTestId('list-filter'));
    expect(screen.getByText(s.filterNone)).toBeInTheDocument();
  });

  it('names how a board is grouped', () => {
    render(
      <ViewControls
        kind="board"
        config={{ group_by: null, sort: [], filters: [] }}
        columns={[TITLE, STATUS]}
        people={PEOPLE}
        canEdit
        onChange={vi.fn()}
      />,
    );
    const group = screen.getByLabelText(s.groupBy);
    expect(optionTexts(group)).toEqual([s.groupByPlaceholder, s.groupByColumn]);
    noInjectedMarkup();
  });

  it('names the rows of the table and its new item button', () => {
    const actions = {
      onEdit: vi.fn(),
      onMove: vi.fn(),
      onHide: vi.fn(),
      onToggleDue: vi.fn(),
      onDelete: vi.fn(),
      onAdd: vi.fn(),
      canAdd: true,
    } satisfies ColumnActions;
    const grid = (columns: ListColumn[], items: ListItem[]) => (
      <ListGrid
        label="Plan"
        columns={columns}
        items={items}
        canEdit
        reorderable
        canAdd
        emptyText=""
        people={PEOPLE}
        openItemId={null}
        columnActions={actions}
        onEditCell={vi.fn()}
        onAddItem={vi.fn()}
        onOpenItem={vi.fn()}
        onMoveItem={vi.fn()}
      />
    );
    const { rerender } = render(
      grid(
        [TITLE, column('c-date', 'When', 'date')],
        [item('i-1', {}), item('i-2', {}, { comment_count: 1 }), item('i-3', {}, { comment_count: 2 })],
      ),
    );
    expect(screen.getByText(s.row)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: s.addColumn })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: s.openRow })).toBeInTheDocument();
    const [one, two] = screen.getAllByTestId('list-row-comments');
    expect(one).toHaveAccessibleName(s.openRowOne);
    expect(one).toHaveAttribute('data-tooltip', s.openRowOne);
    expect(two).toHaveAccessibleName(s.openRowTwo);
    expect(screen.getByTestId('list-add-item')).toHaveTextContent(exactly(s.newItem));

    fireEvent.click(screen.getAllByTestId('list-column-header')[1]);
    expect(screen.getByTestId('list-column-due-toggle')).toHaveTextContent(exactly(s.useAsDue));
    fireEvent.keyDown(screen.getByRole('menu', { hidden: true }), { key: 'Escape' });

    rerender(grid([], []));
    expect(screen.getByTestId('list-empty')).toHaveTextContent(exactly(s.allHidden));
  });

  it('says what each cell editor is for and when a value is wrong', () => {
    const NUMBER = column('c-num', HOSTILE, 'number');
    const TAGS = column('c-tags', 'Tags', 'multi_select');
    const PERSON = column('c-who', HOSTILE, 'person');
    const DONE = column('c-done', 'Done', 'checkbox');
    const props = {
      label: 'Plan',
      items: [item('i-1', { 'c-done': true }), item('i-2', {})],
      canEdit: true,
      reorderable: true,
      canAdd: true,
      emptyText: '',
      people: PEOPLE,
      openItemId: null,
      columnActions: {
        onEdit: vi.fn(),
        onMove: vi.fn(),
        onHide: vi.fn(),
        onToggleDue: vi.fn(),
        onDelete: vi.fn(),
        onAdd: vi.fn(),
        canAdd: true,
      },
      onEditCell: vi.fn(),
      onAddItem: vi.fn(),
      onOpenItem: vi.fn(),
      onMoveItem: vi.fn(),
    };
    render(<ListGrid {...props} columns={[NUMBER, TAGS, PERSON, DONE]} />);

    expect(screen.getByRole('img', { name: s.checked })).toBeInTheDocument();
    expect(screen.getByRole('img', { name: s.notChecked })).toBeInTheDocument();

    const cells = screen.getAllByRole('gridcell');
    fireEvent.doubleClick(cells[0]);
    fireEvent.change(screen.getByTestId('cell-editor'), { target: { value: 'abc' } });
    fireEvent.blur(screen.getByTestId('cell-editor'));
    expect(toastError).toHaveBeenCalledWith(s.invalid);

    fireEvent.doubleClick(cells[1]);
    expect(screen.getByText(s.noChoices)).toBeInTheDocument();
    fireEvent.keyDown(screen.getByTestId('cell-editor'), { key: 'Escape' });

    fireEvent.doubleClick(cells[2]);
    expect(screen.getByLabelText(s.pickPerson)).toHaveAttribute('placeholder', s.findPerson);
    expect(screen.getAllByTestId('cell-editor-person').at(-1)).toHaveTextContent(exactly(s.nobody));
    noInjectedMarkup();
  });

  it('names the lanes of a board, its cards and how to add to them', () => {
    const many = Array.from({ length: 52 }, (_, n) => item(`n-${n}`, { 'c-title': `Card ${n}` }));
    render(
      <ListBoard
        label={HOSTILE}
        group={STATUS}
        columns={[TITLE, STATUS]}
        items={[
          item('a', { 'c-status': 's-1' }, { comment_count: 1 }),
          ...many.map((m, n) => (n === 0 ? { ...m, comment_count: 2 } : m)),
        ]}
        canEdit
        canAdd
        hasGroupable
        people={PEOPLE}
        openItemId={null}
        onOpenItem={vi.fn()}
        onSetGroup={vi.fn()}
        onAddItem={vi.fn()}
      />,
    );
    expect(screen.getByRole('region', { name: s.boardLabel })).toBeInTheDocument();
    const [chosen, none] = screen.getAllByTestId('list-lane');
    expect(chosen).toHaveAccessibleName(s.laneOne);
    expect(none).toHaveAccessibleName(s.laneTwo);
    expect(within(none).getByText(s.noValue)).toBeInTheDocument();
    expect(within(chosen).getByTestId('list-card-title')).toHaveTextContent(exactly(s.untitled));
    expect(within(chosen).getByTestId('list-card-comments')).toHaveTextContent(exactly(s.commentOne));
    expect(within(none).getAllByTestId('list-card-comments')[0]).toHaveTextContent(exactly(s.commentTwo));
    expect(within(none).getByTestId('list-lane-more')).toHaveTextContent(exactly(s.more));
    const add = within(chosen).getByTestId('list-lane-add');
    expect(add).toHaveTextContent(exactly(s.newInLane));
    expect(add).toHaveAccessibleName(s.newIn);
    expect(add).toHaveAttribute('data-tooltip', s.newIn);
    noInjectedMarkup();
  });

  it('asks for a column to group a board by', () => {
    const board = (hasGroupable: boolean) => (
      <ListBoard
        label="Plan"
        group={null}
        columns={[TITLE]}
        items={[]}
        canEdit
        canAdd
        hasGroupable={hasGroupable}
        people={PEOPLE}
        openItemId={null}
        onOpenItem={vi.fn()}
        onSetGroup={vi.fn()}
        onAddItem={vi.fn()}
      />
    );
    const { rerender } = render(board(true));
    expect(screen.getByTestId('list-board-ungrouped')).toHaveTextContent(exactly(s.pickGroup));
    rerender(board(false));
    expect(screen.getByTestId('list-board-ungrouped')).toHaveTextContent(exactly(s.addGroup));
  });

  describe('the column dialog', () => {
    const add = vi.fn();
    const update = vi.fn();
    const preview = vi.fn();
    const actions = {
      add: { mutateAsync: add },
      update: { mutateAsync: update },
      preview,
    } as unknown as ReturnType<typeof useColumnActions>;

    beforeEach(() => {
      add.mockReset();
      update.mockReset();
      preview.mockReset();
    });

    it('names every field, kind and colour', () => {
      render(<ColumnDialog column={STATUS} actions={actions} onClose={vi.fn()} />);
      const dialog = screen.getByTestId('list-column-dialog');
      expect(within(dialog).getByRole('heading', { name: s.editTitle })).toBeInTheDocument();
      expect(screen.getByTestId('list-column-save')).toHaveTextContent(exactly(s.save));
      expect(within(dialog).getByRole('button', { name: s.cancel })).toBeInTheDocument();
      expect(within(dialog).getByLabelText(s.name)).toHaveValue(HOSTILE);
      expect(optionTexts(within(dialog).getByLabelText(s.kind))).toEqual(s.kinds);
      expect(within(dialog).getByText(s.choices)).toBeInTheDocument();
      expect(within(dialog).getByLabelText(s.choice)).toHaveValue(HOSTILE);
      expect(optionTexts(within(dialog).getByLabelText(s.choiceColor))).toEqual(s.colors);
      expect(within(dialog).getByRole('button', { name: s.removeChoice })).toBeInTheDocument();
      expect(screen.getByTestId('list-column-add-choice')).toHaveTextContent(exactly(s.addChoice));
      noInjectedMarkup();
    });

    it('asks a new column for a name', () => {
      render(<ColumnDialog column={null} actions={actions} onClose={vi.fn()} />);
      const dialog = screen.getByTestId('list-column-dialog');
      expect(within(dialog).getByRole('heading', { name: s.addColumn })).toBeInTheDocument();
      expect(screen.getByTestId('list-column-save')).toHaveTextContent(exactly(s.addColumn));
      fireEvent.click(screen.getByTestId('list-column-save'));
      expect(within(dialog).getByText(s.nameRequired)).toBeInTheDocument();
      expect(add).not.toHaveBeenCalled();
    });

    it('counts the cells a change clears, and says when it cannot save', async () => {
      const change = (cleared: number) => {
        preview.mockResolvedValueOnce({ cleared });
        fireEvent.change(screen.getByTestId('list-column-kind'), { target: { value: 'text' } });
        fireEvent.click(screen.getByTestId('list-column-save'));
      };
      render(<ColumnDialog column={STATUS} actions={actions} onClose={vi.fn()} />);
      change(1);
      expect(await screen.findByTestId('list-column-clearing')).toHaveTextContent(exactly(s.clearingOne));
      expect(screen.getByTestId('list-column-save')).toHaveTextContent(exactly(s.clearAndSaveOne));

      change(2);
      await waitFor(() =>
        expect(screen.getByTestId('list-column-clearing')).toHaveTextContent(exactly(s.clearingTwo)),
      );
      expect(screen.getByTestId('list-column-save')).toHaveTextContent(exactly(s.clearAndSaveTwo));

      update.mockRejectedValueOnce(new Error(''));
      fireEvent.click(screen.getByTestId('list-column-save'));
      expect(await screen.findByText(s.saveFailed)).toBeInTheDocument();
    });
  });
});

function Wrapper({ children }: { children: ReactNode }) {
  return <MemoryRouter>{children}</MemoryRouter>;
}

describe('reading a list someone named with markup', () => {
  it('shows every name as the text it is', () => {
    hooks.detail = {
      data: detailOf([view('v-1', HOSTILE, 'board', { group_by: 'c-status' })]),
      isLoading: false,
      isError: false,
    };
    hooks.items = {
      data: [item('i-1', { 'c-title': HOSTILE, 'c-status': 's-1', 'c-owner': 'u-evil' })],
      isLoading: false,
    };
    render(
      <ListView
        workspaceId="ws-1"
        listId="l-1"
        currentUserId="u-me"
        channels={[CHANNEL]}
        members={MEMBERS}
        onOpenChannel={vi.fn()}
      />,
      { wrapper: Wrapper },
    );
    expect(screen.getAllByText(HOSTILE).length).toBeGreaterThan(3);
    noInjectedMarkup();
  });
});
