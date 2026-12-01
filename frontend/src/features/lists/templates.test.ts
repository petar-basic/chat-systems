import { describe, it, expect, afterEach } from 'vitest';
import i18n from '@/lib/i18n';
import { listTemplate, listTemplates } from './templates';

const choices = (...entries: Array<[string, string]>) => ({
  choices: entries.map(([label, color]) => ({ label, color })),
});

const EXPECTED = {
  en: [
    {
      id: 'blank',
      label: 'Blank',
      description: 'One text column; add the rest as you go.',
      title: 'Untitled list',
      columns: [{ name: 'Title', kind: 'text' }],
    },
    {
      id: 'project',
      label: 'Project tracker',
      description: 'Tasks with a status, an owner and a due date.',
      title: 'Project tracker',
      columns: [
        { name: 'Task', kind: 'text' },
        {
          name: 'Status',
          kind: 'select',
          options: choices(
            ['Not started', 'gray'],
            ['In progress', 'blue'],
            ['Blocked', 'red'],
            ['Done', 'green'],
          ),
        },
        { name: 'Owner', kind: 'person' },
        { name: 'Due', kind: 'date' },
        {
          name: 'Priority',
          kind: 'select',
          options: choices(['Low', 'gray'], ['Medium', 'yellow'], ['High', 'red']),
        },
      ],
    },
    {
      id: 'bugs',
      label: 'Bug intake',
      description: 'Reports with a severity, an assignee and a link.',
      title: 'Bug intake',
      columns: [
        { name: 'Summary', kind: 'text' },
        {
          name: 'Severity',
          kind: 'select',
          options: choices(['S1', 'red'], ['S2', 'orange'], ['S3', 'yellow'], ['S4', 'gray']),
        },
        {
          name: 'Status',
          kind: 'select',
          options: choices(['New', 'blue'], ['Triaged', 'purple'], ['Fixing', 'yellow'], ['Fixed', 'green']),
        },
        { name: 'Reporter', kind: 'person' },
        { name: 'Assignee', kind: 'person' },
        { name: 'Reported', kind: 'date' },
        { name: 'Link', kind: 'link' },
      ],
    },
    {
      id: 'oncall',
      label: 'On-call rota',
      description: 'Who is primary and secondary, week by week.',
      title: 'On-call rota',
      columns: [
        { name: 'Week of', kind: 'date' },
        { name: 'Primary', kind: 'person' },
        { name: 'Secondary', kind: 'person' },
        { name: 'Confirmed', kind: 'checkbox' },
        { name: 'Notes', kind: 'text' },
      ],
    },
  ],
  ja: [
    {
      id: 'blank',
      label: '空のリスト',
      description: 'テキストの列 1 つから始めて、必要に応じて足していきます。',
      title: '無題のリスト',
      columns: [{ name: 'タイトル', kind: 'text' }],
    },
    {
      id: 'project',
      label: 'プロジェクト管理',
      description: '状況、担当者、期限つきのタスク。',
      title: 'プロジェクト管理',
      columns: [
        { name: 'タスク', kind: 'text' },
        {
          name: '状況',
          kind: 'select',
          options: choices(['未着手', 'gray'], ['進行中', 'blue'], ['停滞中', 'red'], ['完了', 'green']),
        },
        { name: '担当者', kind: 'person' },
        { name: '期限', kind: 'date' },
        { name: '優先度', kind: 'select', options: choices(['低', 'gray'], ['中', 'yellow'], ['高', 'red']) },
      ],
    },
    {
      id: 'bugs',
      label: '不具合の受付',
      description: '重要度、担当者、リンクつきの報告。',
      title: '不具合の受付',
      columns: [
        { name: '概要', kind: 'text' },
        {
          name: '重要度',
          kind: 'select',
          options: choices(['S1', 'red'], ['S2', 'orange'], ['S3', 'yellow'], ['S4', 'gray']),
        },
        {
          name: '状況',
          kind: 'select',
          options: choices(
            ['新規', 'blue'],
            ['仕分け済み', 'purple'],
            ['修正中', 'yellow'],
            ['修正済み', 'green'],
          ),
        },
        { name: '報告者', kind: 'person' },
        { name: '担当者', kind: 'person' },
        { name: '報告日', kind: 'date' },
        { name: 'リンク', kind: 'link' },
      ],
    },
    {
      id: 'oncall',
      label: '当番表',
      description: '週ごとの正と副の当番。',
      title: '当番表',
      columns: [
        { name: '週の開始日', kind: 'date' },
        { name: '正担当', kind: 'person' },
        { name: '副担当', kind: 'person' },
        { name: '確認済み', kind: 'checkbox' },
        { name: 'メモ', kind: 'text' },
      ],
    },
  ],
};

describe.each(['en', 'ja'] as const)('list templates in %s', (language) => {
  afterEach(async () => {
    await i18n.changeLanguage('en');
  });

  it('names each template, its columns and its choices in the language in use', async () => {
    await i18n.changeLanguage(language);
    expect(listTemplates()).toEqual(EXPECTED[language]);
  });

  it('picks one template by id, and the blank one for an id it does not know', async () => {
    await i18n.changeLanguage(language);
    expect(listTemplate('bugs')).toEqual(EXPECTED[language][2]);
    expect(listTemplate('nope' as never)).toEqual(EXPECTED[language][0]);
  });
});

it('reads the words when asked, so switching language changes what a new list gets', async () => {
  await i18n.changeLanguage('en');
  expect(listTemplate('project').columns[1]).toEqual(EXPECTED.en[1].columns[1]);
  await i18n.changeLanguage('ja');
  expect(listTemplate('project').columns[1]).toEqual(EXPECTED.ja[1].columns[1]);
  await i18n.changeLanguage('en');
});
