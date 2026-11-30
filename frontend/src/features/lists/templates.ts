import i18n from '@/lib/i18n';
import type { ChoiceColor, NewColumn } from './listModel';

export type TemplateId = 'blank' | 'project' | 'bugs' | 'oncall';

export interface ListTemplate {
  id: TemplateId;
  label: string;
  description: string;
  title: string;
  columns: NewColumn[];
}

const choices = (...entries: Array<[string, ChoiceColor]>) => ({
  choices: entries.map(([label, color]) => ({ label, color })),
});

export function listTemplate(id: TemplateId): ListTemplate {
  const all = listTemplates();
  return all.find((option) => option.id === id) ?? all[0];
}

export function listTemplates(): ListTemplate[] {
  const t = i18n.getFixedT(null, 'lists', 'templates');
  return [
    {
      id: 'blank',
      label: t('blank.label'),
      description: t('blank.description'),
      title: t('blank.title'),
      columns: [{ name: t('blank.columns.title'), kind: 'text' }],
    },
    {
      id: 'project',
      label: t('project.label'),
      description: t('project.description'),
      title: t('project.label'),
      columns: [
        { name: t('project.columns.task'), kind: 'text' },
        {
          name: t('project.columns.status'),
          kind: 'select',
          options: choices(
            [t('project.status.notStarted'), 'gray'],
            [t('project.status.inProgress'), 'blue'],
            [t('project.status.blocked'), 'red'],
            [t('project.status.done'), 'green'],
          ),
        },
        { name: t('project.columns.owner'), kind: 'person' },
        { name: t('project.columns.due'), kind: 'date' },
        {
          name: t('project.columns.priority'),
          kind: 'select',
          options: choices(
            [t('project.priority.low'), 'gray'],
            [t('project.priority.medium'), 'yellow'],
            [t('project.priority.high'), 'red'],
          ),
        },
      ],
    },
    {
      id: 'bugs',
      label: t('bugs.label'),
      description: t('bugs.description'),
      title: t('bugs.label'),
      columns: [
        { name: t('bugs.columns.summary'), kind: 'text' },
        {
          name: t('bugs.columns.severity'),
          kind: 'select',
          options: choices(['S1', 'red'], ['S2', 'orange'], ['S3', 'yellow'], ['S4', 'gray']),
        },
        {
          name: t('bugs.columns.status'),
          kind: 'select',
          options: choices(
            [t('bugs.status.new'), 'blue'],
            [t('bugs.status.triaged'), 'purple'],
            [t('bugs.status.fixing'), 'yellow'],
            [t('bugs.status.fixed'), 'green'],
          ),
        },
        { name: t('bugs.columns.reporter'), kind: 'person' },
        { name: t('bugs.columns.assignee'), kind: 'person' },
        { name: t('bugs.columns.reported'), kind: 'date' },
        { name: t('bugs.columns.link'), kind: 'link' },
      ],
    },
    {
      id: 'oncall',
      label: t('oncall.label'),
      description: t('oncall.description'),
      title: t('oncall.label'),
      columns: [
        { name: t('oncall.columns.weekOf'), kind: 'date' },
        { name: t('oncall.columns.primary'), kind: 'person' },
        { name: t('oncall.columns.secondary'), kind: 'person' },
        { name: t('oncall.columns.confirmed'), kind: 'checkbox' },
        { name: t('oncall.columns.notes'), kind: 'text' },
      ],
    },
  ];
}
