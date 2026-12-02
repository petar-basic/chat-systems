import { useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { Modal } from '@/shared/components/Modal/Modal';
import { Button } from '@/shared/components/Button/Button';
import { RadioCards } from '@/shared/components/Form/RadioCards';
import { WORKFLOW_TEMPLATES, type Starter, type TemplateId } from './templates';

interface Props {
  channelId: string;
  onPick: (starter: Starter) => void;
  onClose: () => void;
}

export function NewWorkflowDialog({ channelId, onPick, onClose }: Props) {
  const { t } = useTranslation(['workflows', 'common']);
  const [template, setTemplate] = useState<TemplateId>('blank');

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    const chosen = WORKFLOW_TEMPLATES.find((option) => option.id === template) ?? WORKFLOW_TEMPLATES[0];
    onPick(chosen.starter(channelId));
  };

  return (
    <Modal
      title={t('new.title')}
      description={t('new.description')}
      onClose={onClose}
      onSubmit={handleSubmit}
      dataQa="new-workflow-dialog"
      dismissLabel={t('common:cancel')}
      actions={
        <Button type="submit" variant="primary" data-qa="new-workflow-submit">
          {t('new.continue')}
        </Button>
      }
    >
      <RadioCards
        label={t('new.startFrom')}
        value={template}
        onChange={setTemplate}
        options={WORKFLOW_TEMPLATES.map((option) => ({
          value: option.id,
          label: option.label,
          description: option.description,
          dataQa: `new-workflow-template-${option.id}`,
        }))}
      />
    </Modal>
  );
}
