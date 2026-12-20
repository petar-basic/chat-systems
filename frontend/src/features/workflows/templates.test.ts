import { describe, it, expect, afterEach } from 'vitest';
import i18n from '@/lib/i18n';
import { workflowTemplate, workflowTemplates } from './templates';
import { blankDefinition, blankTrigger } from './workflowModel';

const PICKER = {
  en: [
    { id: 'blank', label: 'Blank', description: 'A schedule and one message; change both as you like.' },
    { id: 'welcome', label: 'Welcome new members', description: 'DM everyone who joins a channel.' },
    {
      id: 'standup',
      label: 'Daily standup reminder',
      description: 'Post a reminder every weekday before standup.',
    },
    {
      id: 'incident',
      label: 'Incident from a reaction',
      description: 'Turn a 🚨 reaction into a post in another channel.',
    },
    {
      id: 'time_off',
      label: 'Time-off request into a list',
      description: 'A shortcut asks for the dates and adds them to a list.',
    },
  ],
  ja: [
    {
      id: 'blank',
      label: '空のワークフロー',
      description:
        '決まった日時にメッセージを 1 件送る形から始めます。日時もメッセージも自由に変えられます。',
    },
    {
      id: 'welcome',
      label: '新しいメンバーの歓迎',
      description: 'チャンネルに参加した人に、ダイレクトメッセージを送ります。',
    },
    {
      id: 'standup',
      label: '毎日の朝会リマインダー',
      description: '平日の朝会の前に、毎回リマインダーを投稿します。',
    },
    {
      id: 'incident',
      label: 'リアクションから障害を報告',
      description: '🚨 のリアクションが付いたメッセージを、別のチャンネルに投稿します。',
    },
    {
      id: 'time_off',
      label: '休暇の申請をリストに記録',
      description: 'ショートカットから日付を尋ね、リストに追加します。',
    },
  ],
};

const WORDS = {
  en: {
    welcome: {
      name: 'Welcome new members',
      description: 'Greets everyone who joins the channel.',
      text: 'Welcome to {{trigger.channel}}, {{trigger.user}}! Have a look at the pinned messages to get started.',
    },
    standup: { name: 'Daily standup reminder', text: 'Standup in 10 minutes!' },
    incident: {
      name: 'Incident from a reaction',
      description: 'Reposts a message someone reacts to with 🚨.',
      text: '🚨 {{trigger.user}} flagged a possible incident: {{trigger.message_link}}\n\n{{trigger.message}}',
    },
    timeOff: {
      name: 'Request time off',
      description: 'Collects a time-off request and tracks it in a list.',
      fields: ['Kind', 'From', 'Until', 'Note'],
      choices: ['Holiday', 'Sick', 'Other'],
      text: '{{trigger.user}} asked for time off',
    },
  },
  ja: {
    welcome: {
      name: '新しいメンバーの歓迎',
      description: 'チャンネルに参加した人を歓迎します。',
      text: '{{trigger.channel}} へようこそ、{{trigger.user}} さん！まずはピン留めしたメッセージをご覧ください。',
    },
    standup: { name: '毎日の朝会リマインダー', text: '10 分後に朝会です！' },
    incident: {
      name: 'リアクションから障害を報告',
      description: '🚨 が付いたメッセージを、投稿し直します。',
      text: '🚨 {{trigger.user}} さんが、障害の可能性を報告しました: {{trigger.message_link}}\n\n{{trigger.message}}',
    },
    timeOff: {
      name: '休暇の申請',
      description: '休暇の申請を受け付けて、リストで管理します。',
      fields: ['種類', '開始日', '終了日', '備考'],
      choices: ['休暇', '病欠', 'その他'],
      text: '{{trigger.user}} さんから休暇の申請がありました',
    },
  },
};

const startersIn = (language: 'en' | 'ja') => {
  const words = WORDS[language];
  return {
    blank: { name: '', description: '', definition: blankDefinition('c-general') },
    welcome: {
      name: words.welcome.name,
      description: words.welcome.description,
      definition: {
        trigger: { type: 'member_joined', channel_id: 'c-general' },
        steps: [{ type: 'send_dm', to: { kind: 'trigger_user' }, text: words.welcome.text }],
      },
    },
    standup: {
      name: words.standup.name,
      description: '',
      definition: {
        trigger: { ...blankTrigger('schedule'), time: '09:50' },
        steps: [{ type: 'send_message', channel_id: 'c-general', text: words.standup.text }],
      },
    },
    incident: {
      name: words.incident.name,
      description: words.incident.description,
      definition: {
        trigger: { type: 'reaction_added', channel_id: 'c-general', emoji: '🚨' },
        steps: [{ type: 'send_message', channel_id: 'c-general', text: words.incident.text }],
      },
    },
    time_off: {
      name: words.timeOff.name,
      description: words.timeOff.description,
      definition: {
        trigger: { type: 'shortcut', channel_id: 'c-general' },
        steps: [
          {
            type: 'form',
            to: { kind: 'trigger_user' },
            title: words.timeOff.name,
            fields: [
              {
                name: 'kind',
                label: words.timeOff.fields[0],
                kind: 'select',
                options: words.timeOff.choices,
                required: true,
              },
              { name: 'from', label: words.timeOff.fields[1], kind: 'date', options: [], required: true },
              { name: 'until', label: words.timeOff.fields[2], kind: 'date', options: [], required: true },
              {
                name: 'note',
                label: words.timeOff.fields[3],
                kind: 'long_text',
                options: [],
                required: false,
              },
            ],
          },
          { type: 'add_list_item', list_id: '', cells: [] },
          { type: 'send_message', channel_id: 'c-general', text: words.timeOff.text, summary: true },
        ],
      },
    },
  };
};

describe.each(['en', 'ja'] as const)('workflow templates in %s', (language) => {
  afterEach(async () => {
    await i18n.changeLanguage('en');
  });

  it('names and describes each template in the picker in the language in use', async () => {
    await i18n.changeLanguage(language);
    expect(workflowTemplates().map(({ id, label, description }) => ({ id, label, description }))).toEqual(
      PICKER[language],
    );
  });

  it('fills each template with its name, description, questions, choices and messages', async () => {
    await i18n.changeLanguage(language);
    const starters = Object.fromEntries(
      workflowTemplates().map((option) => [option.id, option.starter('c-general')]),
    );
    expect(starters).toEqual(startersIn(language));
  });

  it('keeps the variables in each message for the workflow to fill in', async () => {
    await i18n.changeLanguage(language);
    const texts = workflowTemplates()
      .map((option) => JSON.stringify(option.starter('c-general').definition.steps))
      .join('');
    for (const token of [
      '{{trigger.channel}}',
      '{{trigger.user}}',
      '{{trigger.message_link}}',
      '{{trigger.message}}',
    ]) {
      expect(texts).toContain(token);
    }
    expect(texts).not.toMatch(/\{\{(user|channel|link|message)\}\}/);
  });

  it('picks one template by id, and the blank one for an id it does not know', async () => {
    await i18n.changeLanguage(language);
    expect(workflowTemplate('incident').label).toBe(PICKER[language][3].label);
    expect(workflowTemplate('incident').starter('c-general')).toEqual(startersIn(language).incident);
    expect(workflowTemplate('nope' as never).label).toBe(PICKER[language][0].label);
  });
});

it('reads the words when asked, so switching language changes what a new workflow gets', async () => {
  await i18n.changeLanguage('en');
  expect(workflowTemplate('time_off').starter('c-general')).toEqual(startersIn('en').time_off);
  await i18n.changeLanguage('ja');
  expect(workflowTemplate('time_off').starter('c-general')).toEqual(startersIn('ja').time_off);
  await i18n.changeLanguage('en');
});
