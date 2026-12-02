import { useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { History, PenLine, Plus, Power, Trash2, UserCheck } from 'lucide-react';
import { Modal } from '@/shared/components/Modal/Modal';
import { Button } from '@/shared/components/Button/Button';
import { TextInput } from '@/shared/components/Form/TextInput';
import { TextArea } from '@/shared/components/Form/TextArea';
import { ConfirmDialog } from '@/shared/components/ConfirmDialog/ConfirmDialog';
import { toUserMessage } from '@/lib/errors';
import type { Channel, WorkspaceMember } from '@/stores/workspace';
import { TriggerCard } from './TriggerCard';
import { StepTree } from './StepTree';
import { RunHistory } from './RunHistory';
import { useWorkflowActions, useWorkflowStepApps } from './useWorkflows';
import type { Starter } from './templates';
import {
  MAX_STEPS,
  NAME_MAX,
  addStep,
  blankDefinition,
  blankStep,
  cleanDefinition,
  flatten,
  unpicked,
  type Definition,
  type SaveWorkflow,
  type Step,
  type Workflow,
} from './workflowModel';

interface Props {
  workspaceId: string;
  instanceUrl?: string;
  workflow: Workflow | null;
  starter?: Starter;
  channels: Channel[];
  members: WorkspaceMember[];
  currentUserId: string;
  canBuild: boolean;
  onClose: () => void;
}

export function WorkflowEditor({
  workspaceId,
  instanceUrl,
  workflow: initial,
  starter,
  channels,
  members,
  currentUserId,
  canBuild,
  onClose,
}: Props) {
  const { t } = useTranslation(['workflows', 'common']);
  const postable = channels.filter(
    (c) => (c.channel_type === 'public' || c.channel_type === 'private') && !c.is_archived,
  );
  const [workflow, setWorkflow] = useState<Workflow | null>(initial);
  const [name, setName] = useState(initial?.name ?? starter?.name ?? '');
  const [description, setDescription] = useState(initial?.description ?? starter?.description ?? '');
  const [definition, setDefinition] = useState<Definition>(
    initial?.definition ?? starter?.definition ?? blankDefinition(postable[0]?.id ?? ''),
  );
  const [view, setView] = useState<'edit' | 'history'>('edit');
  const [error, setError] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const actions = useWorkflowActions(workspaceId, instanceUrl);
  const providers = useWorkflowStepApps(workspaceId, instanceUrl).data;

  const mine = !workflow || workflow.created_by === currentUserId;
  const readOnly = !mine || !canBuild;
  const people = members.filter((m) => m.user_id !== currentUserId);
  const busy =
    actions.create.isPending ||
    actions.update.isPending ||
    actions.enable.isPending ||
    actions.disable.isPending ||
    actions.takeOver.isPending ||
    actions.rotate.isPending ||
    actions.remove.isPending;

  const body = (): SaveWorkflow => ({
    name: name.trim(),
    description: description.trim() || null,
    definition: cleanDefinition(definition),
  });

  const save = async (): Promise<Workflow> => {
    const missing = unpicked(definition);
    if (missing) throw new Error(missing);
    const saved = workflow
      ? await actions.update.mutateAsync({ id: workflow.id, body: body() })
      : await actions.create.mutateAsync(body());
    setWorkflow(saved);
    setDefinition(saved.definition);
    return saved;
  };

  const run = async (action: () => Promise<unknown>, fallback: string) => {
    setError(null);
    try {
      await action();
    } catch (err) {
      setError(toUserMessage(err, fallback));
    }
  };

  const handleSave = (e: FormEvent) => {
    e.preventDefault();
    void run(save, t('editor.failed.save'));
  };

  const handleEnable = () =>
    run(async () => {
      if (workflow) setWorkflow(await actions.enable.mutateAsync(workflow.id));
    }, t('editor.failed.enable'));

  const handleDisable = () =>
    run(async () => {
      if (workflow) setWorkflow(await actions.disable.mutateAsync(workflow.id));
    }, t('editor.failed.disable'));

  const handleTakeOver = () =>
    run(async () => {
      if (workflow) setWorkflow(await actions.takeOver.mutateAsync(workflow.id));
    }, t('editor.failed.takeOver'));

  const handleRotate = () =>
    run(async () => {
      if (workflow) setWorkflow(await actions.rotate.mutateAsync(workflow.id));
    }, t('editor.failed.rotate'));

  const flat = flatten(definition.steps);
  const full = flat.length >= MAX_STEPS;
  const edit = (change: (steps: Step[]) => Step[]) =>
    setDefinition((d) => ({ ...d, steps: change(d.steps) }));

  return (
    <Modal
      title={workflow ? workflow.name : t('new.title')}
      description={workflow ? (workflow.enabled ? t('editor.on') : t('editor.off')) : t('editor.intro')}
      size="full"
      onClose={onClose}
      onSubmit={readOnly ? undefined : handleSave}
      dataQa="workflow-editor"
      headerActions={
        workflow && (
          <Button
            size="sm"
            variant="ghost"
            icon={view === 'edit' ? <History className="h-3.5 w-3.5" /> : <PenLine className="h-3.5 w-3.5" />}
            onClick={() => setView(view === 'edit' ? 'history' : 'edit')}
            data-qa="workflow-history-toggle"
          >
            {view === 'edit' ? t('editor.history') : t('editor.back')}
          </Button>
        )
      }
      footerStart={
        workflow && (
          <Button
            variant="ghost"
            icon={<Trash2 className="h-4 w-4" />}
            onClick={() => setConfirmDelete(true)}
            disabled={busy}
            data-qa="workflow-delete"
          >
            {t('editor.delete')}
          </Button>
        )
      }
      dismissLabel={t('common:close')}
      actions={
        <>
          {workflow?.enabled && (
            <Button
              icon={<Power className="h-4 w-4" />}
              onClick={handleDisable}
              loading={actions.disable.isPending}
              disabled={busy}
              data-qa="workflow-disable"
            >
              {t('editor.turnOff')}
            </Button>
          )}
          {workflow && !mine && workflow.creator_gone && (
            <Button
              icon={<UserCheck className="h-4 w-4" />}
              onClick={handleTakeOver}
              loading={actions.takeOver.isPending}
              disabled={busy}
              data-qa="workflow-take-over"
            >
              {t('editor.takeOver')}
            </Button>
          )}
          {workflow && !workflow.enabled && !readOnly && (
            <Button
              icon={<Power className="h-4 w-4" />}
              onClick={handleEnable}
              loading={actions.enable.isPending}
              disabled={busy}
              data-qa="workflow-enable"
            >
              {t('editor.turnOn')}
            </Button>
          )}
          {!readOnly && (
            <Button
              type="submit"
              variant="primary"
              loading={actions.create.isPending || actions.update.isPending}
              disabled={busy}
              data-qa="workflow-save"
            >
              {workflow ? t('editor.save') : t('editor.create')}
            </Button>
          )}
        </>
      }
    >
      {view === 'history' && workflow ? (
        <RunHistory workflowId={workflow.id} instanceUrl={instanceUrl} />
      ) : (
        <div className="space-y-4 py-3">
          <div className="grid gap-4 sm:grid-cols-2">
            <TextInput
              label={t('editor.name')}
              value={name}
              maxLength={NAME_MAX}
              disabled={readOnly}
              placeholder={t('editor.namePlaceholder')}
              onChange={(e) => setName(e.target.value)}
              dataQa="workflow-name"
              data-autofocus
            />
            <TextArea
              label={t('editor.description')}
              optional
              rows={1}
              value={description}
              disabled={readOnly}
              onChange={(e) => setDescription(e.target.value)}
              dataQa="workflow-description"
            />
          </div>
          <TriggerCard
            trigger={definition.trigger}
            channels={postable}
            webhookUrl={workflow?.webhook_url ?? null}
            readOnly={readOnly}
            onRotate={workflow ? handleRotate : undefined}
            rotating={actions.rotate.isPending}
            onChange={(trigger) => setDefinition((d) => ({ ...d, trigger }))}
          />
          <StepTree
            lane={null}
            flat={flat}
            definition={definition}
            workspaceId={workspaceId}
            instanceUrl={instanceUrl}
            channels={postable}
            people={people}
            members={members}
            providers={providers}
            full={full}
            readOnly={readOnly}
            onEdit={edit}
          />
          {!readOnly && !full && (
            <Button
              variant="ghost"
              icon={<Plus className="h-4 w-4" />}
              onClick={() =>
                edit((steps) => addStep(steps, null, blankStep('send_message', postable[0]?.id ?? '')))
              }
              data-qa="workflow-step-add"
            >
              {t('editor.addStep')}
            </Button>
          )}
          {readOnly && (
            <p className="text-xs text-muted" data-qa="workflow-read-only">
              {mine
                ? t('panel.adminsOnly')
                : workflow?.creator_gone
                  ? t('editor.creatorGone')
                  : t('editor.notYours')}
            </p>
          )}
          {error && (
            <p
              role="alert"
              className="rounded-lg bg-red-500/10 px-3 py-2 text-sm text-danger"
              data-qa="workflow-error"
            >
              {error}
            </p>
          )}
        </div>
      )}
      {confirmDelete && workflow && (
        <ConfirmDialog
          title={t('editor.confirmDelete.title', { name: workflow.name })}
          description={t('editor.confirmDelete.description')}
          confirmLabel={t('editor.confirmDelete.confirm')}
          onConfirm={async () => {
            await actions.remove.mutateAsync(workflow.id);
            onClose();
          }}
          onClose={() => setConfirmDelete(false)}
          dataQa="workflow-delete-confirm"
        />
      )}
    </Modal>
  );
}
