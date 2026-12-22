import i18n from '@/lib/i18n';
import { blankDefinition, blankTrigger, type Definition } from './workflowModel';

export type TemplateId = 'blank' | 'welcome' | 'standup' | 'incident' | 'time_off';

export interface Starter {
  name: string;
  description: string;
  definition: Definition;
}

export interface WorkflowTemplate {
  id: TemplateId;
  label: string;
  description: string;
  starter: (channelId: string) => Starter;
}

export function workflowTemplate(id: TemplateId): WorkflowTemplate {
  const all = workflowTemplates();
  return all.find((option) => option.id === id) ?? all[0];
}

export function workflowTemplates(): WorkflowTemplate[] {
  const t = i18n.getFixedT(null, 'workflows', 'templates');
  return [
    {
      id: 'blank',
      label: t('blank.label'),
      description: t('blank.description'),
      starter: (channelId) => ({ name: '', description: '', definition: blankDefinition(channelId) }),
    },
    {
      id: 'welcome',
      label: t('welcome.label'),
      description: t('welcome.description'),
      starter: (channelId) => ({
        name: t('welcome.label'),
        description: t('welcome.savedDescription'),
        definition: {
          trigger: blankTrigger('member_joined', channelId),
          steps: [
            {
              type: 'send_dm',
              to: { kind: 'trigger_user' },
              text: t('welcome.text', { channel: '{{trigger.channel}}', user: '{{trigger.user}}' }),
            },
          ],
        },
      }),
    },
    {
      id: 'standup',
      label: t('standup.label'),
      description: t('standup.description'),
      starter: (channelId) => ({
        name: t('standup.label'),
        description: '',
        definition: {
          trigger: { ...blankTrigger('schedule'), time: '09:50' },
          steps: [{ type: 'send_message', channel_id: channelId, text: t('standup.text') }],
        },
      }),
    },
    {
      id: 'incident',
      label: t('incident.label'),
      description: t('incident.description'),
      starter: (channelId) => ({
        name: t('incident.label'),
        description: t('incident.savedDescription'),
        definition: {
          trigger: { type: 'reaction_added', channel_id: channelId, emoji: '🚨' },
          steps: [
            {
              type: 'send_message',
              channel_id: channelId,
              text: t('incident.text', {
                user: '{{trigger.user}}',
                link: '{{trigger.message_link}}',
                message: '{{trigger.message}}',
              }),
            },
          ],
        },
      }),
    },
    {
      id: 'time_off',
      label: t('timeOff.label'),
      description: t('timeOff.description'),
      starter: (channelId) => ({
        name: t('timeOff.name'),
        description: t('timeOff.savedDescription'),
        definition: {
          trigger: blankTrigger('shortcut', channelId),
          steps: [
            {
              type: 'form',
              to: { kind: 'trigger_user' },
              title: t('timeOff.name'),
              fields: [
                {
                  name: 'kind',
                  label: t('timeOff.fields.kind'),
                  kind: 'select',
                  options: [
                    t('timeOff.choices.holiday'),
                    t('timeOff.choices.sick'),
                    t('timeOff.choices.other'),
                  ],
                  required: true,
                },
                { name: 'from', label: t('timeOff.fields.from'), kind: 'date', options: [], required: true },
                {
                  name: 'until',
                  label: t('timeOff.fields.until'),
                  kind: 'date',
                  options: [],
                  required: true,
                },
                {
                  name: 'note',
                  label: t('timeOff.fields.note'),
                  kind: 'long_text',
                  options: [],
                  required: false,
                },
              ],
            },
            { type: 'add_list_item', list_id: '', cells: [] },
            {
              type: 'send_message',
              channel_id: channelId,
              text: t('timeOff.text', { user: '{{trigger.user}}' }),
              summary: true,
            },
          ],
        },
      }),
    },
  ];
}
