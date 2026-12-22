import { useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { Modal } from '@/shared/components/Modal/Modal';
import { Button } from '@/shared/components/Button/Button';
import { TextInput } from '@/shared/components/Form/TextInput';
import { RadioCards } from '@/shared/components/Form/RadioCards';
import { toUserMessage } from '@/lib/errors';
import { listTemplate, listTemplates, type TemplateId } from './templates';
import { useCreateList } from './useLists';
import type { ListDetail } from './listModel';

interface Props {
  workspaceId: string;
  channelId: string;
  instanceUrl?: string;
  onCreated: (detail: ListDetail) => void;
  onClose: () => void;
}

const TITLE_MAX = 200;

export function NewListModal({ workspaceId, channelId, instanceUrl, onCreated, onClose }: Props) {
  const { t } = useTranslation('lists');
  const [template, setTemplate] = useState<TemplateId>('blank');
  const [title, setTitle] = useState('');
  const [error, setError] = useState<string | null>(null);
  const create = useCreateList(workspaceId, instanceUrl);
  const chosen = listTemplate(template);

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    const picked = listTemplate(template);
    create.mutate(
      {
        title: title.trim() || picked.title,
        channel_id: channelId,
        columns: picked.columns,
        view_name: t('views.table'),
      },
      {
        onSuccess: (detail) => {
          onCreated(detail);
          onClose();
        },
        onError: (err) => setError(toUserMessage(err, t('newList.failed'))),
      },
    );
  };

  return (
    <Modal
      title={t('newList.title')}
      onClose={onClose}
      onSubmit={handleSubmit}
      dataQa="new-list-dialog"
      dismissLabel={t('cancel', { ns: 'common' })}
      actions={
        <Button type="submit" variant="primary" loading={create.isPending} data-qa="new-list-submit">
          {t('newList.create')}
        </Button>
      }
    >
      <div className="space-y-5">
        <TextInput
          label={t('newList.titleLabel')}
          value={title}
          onChange={(e) => setTitle(e.target.value)}
          placeholder={chosen.title}
          maxLength={TITLE_MAX}
          error={error}
          autoComplete="off"
          dataQa="new-list-title"
          data-autofocus
        />
        <RadioCards
          label={t('newList.startFrom')}
          value={template}
          onChange={setTemplate}
          options={listTemplates().map((option) => ({
            value: option.id,
            label: option.label,
            description: option.description,
            dataQa: `new-list-template-${option.id}`,
          }))}
        />
      </div>
    </Modal>
  );
}
