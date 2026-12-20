import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { fireEvent, render, screen, within } from '@testing-library/react';
import i18n from '@/lib/i18n';
import { formatDateTime } from '@/lib/datetime';
import { FormCard } from './FormCard';
import { RunHistory } from './RunHistory';
import type { FormRequest } from './workflowModel';

const HOSTILE = '<img src=x onerror="alert(1)"> {{name}}';

const hooks = vi.hoisted(() => ({
  runs: [] as unknown[],
  submit: vi.fn(),
}));

vi.mock('./useWorkflows', () => ({
  useSubmitForm: () => ({ mutateAsync: hooks.submit, isPending: false }),
  useWorkflowRuns: () => ({ isLoading: false, data: hooks.runs }),
}));
vi.mock('@/features/workspace/hooks/useWorkspaces', () => ({
  useWorkspaceMembers: () => ({
    data: [
      { user_id: 'u-me', display_name: 'Me' },
      { user_id: 'u-evil', display_name: HOSTILE },
    ],
  }),
}));
vi.mock('@/stores/users', () => ({
  useUserCache: () => ({
    getUser: (id: string) => (id === 'u-evil' ? { display_name: HOSTILE } : undefined),
  }),
}));

const EXPIRES = '2026-10-31T08:00:00Z';
const SUBMITTED = '2026-10-24T09:00:00Z';
const UNTIL = '2026-11-02T07:30:00Z';

const STRINGS = {
  en: {
    label: (title: string) => `Form: ${title}`,
    fill: 'Fill in',
    open: (count: number, date: string) =>
      `${count} ${count === 1 ? 'question' : 'questions'} · open until ${date}`,
    filledAt: (date: string) => `Filled in ${date}`,
    filled: 'Filled in',
    expired: 'This form expired',
    waitingFor: (name: string) => `Waiting for ${name}`,
    description: 'Your answers go back to the workflow that asked.',
    choose: 'Choose…',
    pickPerson: 'Pick a person…',
    cancel: 'Cancel',
    submit: 'Submit',
    needsAnswer: (label: string) => `“${label}” needs an answer`,
    failed: "Couldn't send the form",
    statuses: ['Queued', 'Running', 'Succeeded', 'Failed', 'Waiting', 'Expired'],
    empty: "It hasn't run yet.",
    history: 'Run history',
    done: 'Done',
    failedStep: 'Failed',
    waitingIcon: 'Waiting',
    step: (n: number, label: string) => `Step ${n} · ${label}`,
    then: '— took the “If it matches” path',
    otherwise: '— took the “Otherwise” path',
    gave: (entries: string[]) => `Gave it: ${entries.join(', ')}`,
    got: (entries: string[]) => `Got back: ${entries.join(', ')}`,
    waiting: (n: number, label: string) => `Waiting at step ${n} · ${label}`,
    waitingUntil: (n: number, label: string, date: string) => `Waiting at step ${n} · ${label} until ${date}`,
  },
  ja: {
    label: (title: string) => `フォーム: ${title}`,
    fill: '回答する',
    open: (count: number, date: string) => `質問 ${count} 件 · ${date} まで回答できます`,
    filledAt: (date: string) => `${date} に回答済み`,
    filled: '回答済み',
    expired: 'このフォームは期限切れです',
    waitingFor: (name: string) => `${name} さんの回答待ち`,
    description: '回答は、このフォームを送ったワークフローに届きます。',
    choose: '選んでください',
    pickPerson: 'メンバーを選んでください',
    cancel: 'キャンセル',
    submit: '送信',
    needsAnswer: (label: string) => `「${label}」に回答してください`,
    failed: 'フォームを送信できませんでした',
    statuses: ['実行待ち', '実行中', '成功', '失敗', '待機中', '期限切れ'],
    empty: 'まだ実行されていません。',
    history: '実行履歴',
    done: '完了',
    failedStep: '失敗',
    waitingIcon: '待機中',
    step: (n: number, label: string) => `ステップ ${n} · ${label}`,
    then: '— 「条件に合うとき」に進みました',
    otherwise: '— 「合わないとき」に進みました',
    gave: (entries: string[]) => `渡した値: ${entries.join('、')}`,
    got: (entries: string[]) => `受け取った値: ${entries.join('、')}`,
    waiting: (n: number, label: string) => `ステップ ${n} · ${label} で待機中`,
    waitingUntil: (n: number, label: string, date: string) =>
      `ステップ ${n} · ${label} で待機中（${date} まで）`,
  },
};

const exactly = (text: string) => new RegExp(`^${text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}$`);

const noInjectedMarkup = () => expect(document.querySelector('[onerror]')).toBeNull();

const formOf = (overrides: Partial<FormRequest> = {}): FormRequest => ({
  run_id: 'r-1',
  position: 0,
  title: HOSTILE,
  recipient_id: 'u-me',
  expires_at: EXPIRES,
  submitted_at: null,
  expired: false,
  fields: [
    { name: 'why', label: HOSTILE, kind: 'long_text', required: true },
    { name: 'kind', label: 'Kind', kind: 'select', options: [HOSTILE, 'Other'] },
    { name: 'cover', label: 'Cover', kind: 'person' },
  ],
  ...overrides,
});

const runOf = (overrides: Record<string, unknown>) => ({
  id: `run-${Math.random()}`,
  status: 'succeeded',
  started_at: '2026-10-24T09:00:00Z',
  steps: [],
  workflow_version: 1,
  ...overrides,
});

const optionsOf = (select: HTMLElement) =>
  within(select)
    .getAllByRole('option')
    .map((option) => option.textContent);

describe.each(['en', 'ja'] as const)('workflow forms and runs in %s', (language) => {
  const s = STRINGS[language];

  beforeEach(async () => {
    hooks.runs = [];
    hooks.submit.mockReset();
    await i18n.changeLanguage(language);
  });

  afterEach(async () => {
    noInjectedMarkup();
    await i18n.changeLanguage('en');
  });

  it('names a form card by its title and says how long it is open', () => {
    const { rerender } = render(<FormCard form={formOf()} currentUserId="u-me" />);
    expect(screen.getByRole('group', { name: s.label(HOSTILE) })).toBeInTheDocument();
    expect(screen.getByTestId('workflow-form-card-title')).toHaveTextContent(exactly(HOSTILE));
    expect(screen.getByTestId('workflow-form-card-status')).toHaveTextContent(
      exactly(s.open(3, formatDateTime(EXPIRES))),
    );
    expect(screen.getByTestId('workflow-form-fill')).toHaveTextContent(exactly(s.fill));

    rerender(<FormCard form={formOf({ fields: formOf().fields.slice(0, 1) })} currentUserId="u-me" />);
    expect(screen.getByTestId('workflow-form-card-status')).toHaveTextContent(
      exactly(s.open(1, formatDateTime(EXPIRES))),
    );
  });

  it('says when a form was filled in, expired, or who it waits for', () => {
    const { rerender } = render(<FormCard form={formOf({ submitted_at: SUBMITTED })} currentUserId="u-me" />);
    expect(screen.getByTestId('workflow-form-card-status')).toHaveTextContent(
      exactly(s.filledAt(formatDateTime(SUBMITTED))),
    );
    rerender(<FormCard form={formOf({ expired: true })} currentUserId="u-me" />);
    expect(screen.getByTestId('workflow-form-card-status')).toHaveTextContent(exactly(s.expired));
    rerender(<FormCard form={formOf({ recipient_id: 'u-evil' })} currentUserId="u-me" />);
    expect(screen.getByTestId('workflow-form-card-status')).toHaveTextContent(exactly(s.waitingFor(HOSTILE)));
    expect(screen.queryByTestId('workflow-form-fill')).toBeNull();
  });

  it('names the parts of a form, and the question that still needs an answer', async () => {
    render(<FormCard form={formOf()} currentUserId="u-me" />);
    fireEvent.click(screen.getByTestId('workflow-form-fill'));

    const dialog = screen.getByTestId('workflow-form-dialog');
    expect(within(dialog).getByRole('heading', { name: exactly(HOSTILE) })).toBeInTheDocument();
    expect(within(dialog).getByText(exactly(s.description))).toBeInTheDocument();
    const answers = within(dialog).getAllByTestId('workflow-form-answer');
    expect(optionsOf(answers[1])).toEqual([s.choose, HOSTILE, 'Other']);
    expect(optionsOf(answers[2])).toEqual([s.pickPerson, 'Me', HOSTILE]);
    expect(within(dialog).getByRole('button', { name: exactly(s.cancel) })).toBeInTheDocument();
    expect(screen.getByTestId('workflow-form-submit')).toHaveTextContent(exactly(s.submit));

    fireEvent.click(screen.getByTestId('workflow-form-submit'));
    expect(await screen.findByTestId('workflow-form-error')).toHaveTextContent(
      exactly(s.needsAnswer(HOSTILE)),
    );
    expect(hooks.submit).not.toHaveBeenCalled();
  });

  it('says when a form couldn’t be sent, and that it was filled in once it is', async () => {
    const one = formOf({ fields: [{ name: 'note', label: 'Note', kind: 'short_text' }] });
    hooks.submit.mockRejectedValueOnce({});
    render(<FormCard form={one} currentUserId="u-me" />);
    fireEvent.click(screen.getByTestId('workflow-form-fill'));
    fireEvent.click(screen.getByTestId('workflow-form-submit'));
    expect(await screen.findByTestId('workflow-form-error')).toHaveTextContent(exactly(s.failed));

    hooks.submit.mockResolvedValueOnce({ status: 'submitted' });
    fireEvent.click(screen.getByTestId('workflow-form-submit'));
    expect(await screen.findByText(exactly(s.filled))).toHaveAttribute(
      'data-qa',
      'workflow-form-card-status',
    );
  });

  it('says when a workflow hasn’t run yet', () => {
    render(<RunHistory workflowId="w-1" />);
    expect(screen.getByTestId('workflow-runs-empty')).toHaveTextContent(exactly(s.empty));
  });

  it('names the status of each run', () => {
    hooks.runs = (['pending', 'running', 'succeeded', 'failed', 'waiting', 'expired'] as const).map(
      (status) => runOf({ status }),
    );
    render(<RunHistory workflowId="w-1" />);
    expect(screen.getByRole('list', { name: s.history })).toBeInTheDocument();
    expect(screen.getAllByTestId('workflow-run-status').map((status) => status.textContent)).toEqual(
      s.statuses,
    );
  });

  it('names each step of a run as the server sent it, with its path, errors and values', () => {
    hooks.runs = [
      runOf({
        status: 'failed',
        error: HOSTILE,
        steps: [
          { position: 0, label: HOSTILE, succeeded: true, matched: true, finished_at: SUBMITTED },
          { position: 1, label: 'Branch', succeeded: true, matched: false, finished_at: SUBMITTED },
          {
            position: 2,
            label: HOSTILE,
            succeeded: false,
            error: HOSTILE,
            inputs: { [HOSTILE]: HOSTILE, count: 3 },
            outputs: { done: '', [HOSTILE]: HOSTILE },
            finished_at: SUBMITTED,
          },
        ],
      }),
    ];
    render(<RunHistory workflowId="w-1" />);
    expect(screen.getByTestId('workflow-run-error')).toHaveTextContent(exactly(HOSTILE));

    const steps = screen.getAllByTestId('workflow-run-step');
    expect(steps[0].firstElementChild).toHaveTextContent(exactly(`${s.step(1, HOSTILE)}${s.then}`));
    expect(steps[1].firstElementChild).toHaveTextContent(exactly(`${s.step(2, 'Branch')}${s.otherwise}`));
    expect(steps[2].firstElementChild).toHaveTextContent(exactly(s.step(3, HOSTILE)));
    expect(within(steps[0]).getByLabelText(s.done)).toBeInTheDocument();
    expect(within(steps[2]).getByLabelText(s.failedStep)).toBeInTheDocument();
    expect(within(steps[2]).getByTestId('workflow-run-step-error')).toHaveTextContent(exactly(HOSTILE));
    expect(within(steps[2]).getByTestId('workflow-run-inputs')).toHaveTextContent(
      exactly(s.gave([`${HOSTILE} ${HOSTILE}`, 'count 3'])),
    );
    expect(within(steps[2]).getByTestId('workflow-run-outputs')).toHaveTextContent(
      exactly(s.got(['done —', `${HOSTILE} ${HOSTILE}`])),
    );
  });

  it('says where a run is waiting, and until when', () => {
    hooks.runs = [
      runOf({ status: 'waiting', waiting: { position: 1, label: HOSTILE } }),
      runOf({ status: 'waiting', waiting: { position: 3, label: HOSTILE, until: UNTIL } }),
    ];
    render(<RunHistory workflowId="w-1" />);
    const [forever, until] = screen.getAllByTestId('workflow-run-waiting');
    expect(forever).toHaveTextContent(exactly(s.waiting(2, HOSTILE)));
    expect(within(forever).getByLabelText(s.waitingIcon)).toBeInTheDocument();
    expect(until).toHaveTextContent(exactly(s.waitingUntil(4, HOSTILE, formatDateTime(UNTIL))));
    const time = until.querySelector('time');
    expect(time).toHaveAttribute('datetime', UNTIL);
    expect(time).toHaveTextContent(exactly(formatDateTime(UNTIL)));
  });
});
