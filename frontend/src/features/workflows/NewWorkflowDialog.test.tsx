import { describe, it, expect, vi, afterEach } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import i18n from '@/lib/i18n';
import { NewWorkflowDialog } from './NewWorkflowDialog';
import { WorkflowEditor } from './WorkflowEditor';
import type { Starter } from './templates';

const create = vi.fn();

vi.mock('./useWorkflows', () => ({
  useWorkflowActions: () => ({
    create: { isPending: false, mutateAsync: create },
    update: { isPending: false },
    enable: { isPending: false },
    disable: { isPending: false },
    takeOver: { isPending: false },
    rotate: { isPending: false },
    remove: { isPending: false },
  }),
  useWorkflowStepApps: () => ({ data: [] }),
}));

vi.mock('@/features/lists/useLists', () => ({
  useWorkspaceLists: () => ({ isLoading: false, data: [] }),
  useListDetail: () => ({ isLoading: false, data: undefined }),
}));

describe('NewWorkflowDialog', () => {
  it('starts from a blank workflow unless a template is picked', () => {
    const onPick = vi.fn<(starter: Starter) => void>();
    render(<NewWorkflowDialog channelId="c-general" onPick={onPick} onClose={vi.fn()} />);
    fireEvent.click(screen.getByTestId('new-workflow-submit'));
    expect(onPick.mock.calls[0][0].name).toBe('');
    expect(onPick.mock.calls[0][0].definition.trigger.type).toBe('schedule');
  });

  it('opens the time-off template with its form, list step and message in the editor', async () => {
    const onPick = vi.fn<(starter: Starter) => void>();
    render(<NewWorkflowDialog channelId="c-general" onPick={onPick} onClose={vi.fn()} />);
    fireEvent.click(screen.getByTestId('new-workflow-template-time_off'));
    fireEvent.click(screen.getByTestId('new-workflow-submit'));
    const starter = onPick.mock.calls[0][0];
    expect(starter.definition.trigger).toEqual({ type: 'shortcut', channel_id: 'c-general' });
    expect(starter.definition.steps.map((step) => step.type)).toEqual([
      'form',
      'add_list_item',
      'send_message',
    ]);

    render(
      <WorkflowEditor
        workspaceId="ws"
        workflow={null}
        starter={starter}
        channels={[]}
        members={[]}
        currentUserId="u-me"
        canBuild
        onClose={vi.fn()}
      />,
    );
    expect(screen.getByTestId('workflow-name')).toHaveValue('Request time off');
    expect(screen.getAllByTestId('workflow-step-title').map((title) => title.textContent)).toEqual([
      'Collect a form',
      'Add a list item',
      'Send a message',
    ]);
    expect(screen.getByTestId('workflow-step-list')).toHaveValue('');
    fireEvent.click(screen.getByTestId('workflow-save'));
    await waitFor(() =>
      expect(screen.getByTestId('workflow-error')).toHaveTextContent('Step 2: pick a list'),
    );
    expect(create).not.toHaveBeenCalled();
  });

  it.each(['welcome', 'standup', 'incident'])('fills the %s template in a channel', (id) => {
    const onPick = vi.fn<(starter: Starter) => void>();
    render(<NewWorkflowDialog channelId="c-general" onPick={onPick} onClose={vi.fn()} />);
    fireEvent.click(screen.getByTestId(`new-workflow-template-${id}`));
    fireEvent.click(screen.getByTestId('new-workflow-submit'));
    const starter = onPick.mock.calls[0][0];
    expect(starter.name).not.toBe('');
    expect(JSON.stringify(starter.definition)).toContain('c-general');
  });
});

describe.each([
  {
    language: 'en',
    radios: [
      ['Blank', 'A schedule and one message; change both as you like.'],
      ['Welcome new members', 'DM everyone who joins a channel.'],
      ['Daily standup reminder', 'Post a reminder every weekday before standup.'],
      ['Incident from a reaction', 'Turn a 🚨 reaction into a post in another channel.'],
      ['Time-off request into a list', 'A shortcut asks for the dates and adds them to a list.'],
    ],
    name: 'Request time off',
    text: '{{trigger.user}} asked for time off',
  },
  {
    language: 'ja',
    radios: [
      [
        '空のワークフロー',
        '決まった日時にメッセージを 1 件送る形から始めます。日時もメッセージも自由に変えられます。',
      ],
      ['新しいメンバーの歓迎', 'チャンネルに参加した人に、ダイレクトメッセージを送ります。'],
      ['毎日の朝会リマインダー', '平日の朝会の前に、毎回リマインダーを投稿します。'],
      ['リアクションから障害を報告', '🚨 のリアクションが付いたメッセージを、別のチャンネルに投稿します。'],
      ['休暇の申請をリストに記録', 'ショートカットから日付を尋ね、リストに追加します。'],
    ],
    name: '休暇の申請',
    text: '{{trigger.user}} さんから休暇の申請がありました',
  },
] as const)('NewWorkflowDialog in $language', ({ language, radios, name, text }) => {
  afterEach(async () => {
    await i18n.changeLanguage('en');
  });

  it('offers each template by name and description, and fills the one picked in that language', async () => {
    await i18n.changeLanguage(language);
    const onPick = vi.fn<(starter: Starter) => void>();
    render(<NewWorkflowDialog channelId="c-general" onPick={onPick} onClose={vi.fn()} />);
    expect(screen.getAllByRole('radio')).toHaveLength(radios.length);
    for (const [label, description] of radios) {
      expect(screen.getByRole('radio', { name: label, description })).toBeInTheDocument();
    }
    fireEvent.click(screen.getByRole('radio', { name: radios[4][0] }));
    fireEvent.click(screen.getByTestId('new-workflow-submit'));
    const starter = onPick.mock.calls[0][0];
    expect(starter.name).toBe(name);
    expect(starter.definition.steps[2]).toMatchObject({ type: 'send_message', text });
  });
});
