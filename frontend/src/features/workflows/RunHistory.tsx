import { CheckCircle2, CircleDashed, XCircle } from 'lucide-react';
import { Trans, useTranslation } from 'react-i18next';
import { Spinner } from '@/shared/components/Spinner/Spinner';
import { formatDateTime } from '@/lib/datetime';
import type { WorkflowRun } from './workflowModel';
import { useWorkflowRuns } from './useWorkflows';

interface Props {
  workflowId: string;
  instanceUrl?: string;
}

const STATUS = {
  pending: { label: 'panel.lastRun.pending', className: 'text-muted' },
  running: { label: 'panel.lastRun.running', className: 'text-accent' },
  succeeded: { label: 'runs.status.succeeded', className: 'text-success' },
  failed: { label: 'runs.status.failed', className: 'text-danger' },
  waiting: { label: 'runs.status.waiting', className: 'text-accent' },
  expired: { label: 'runs.status.expired', className: 'text-muted' },
} as const satisfies Record<WorkflowRun['status'], { label: string; className: string }>;

export function RunHistory({ workflowId, instanceUrl }: Props) {
  const { t } = useTranslation('workflows');
  const runs = useWorkflowRuns(workflowId, instanceUrl);

  if (runs.isLoading) {
    return (
      <div className="flex justify-center py-8 text-accent">
        <Spinner />
      </div>
    );
  }
  const history = runs.data ?? [];
  if (history.length === 0) {
    return (
      <p className="py-8 text-center text-sm text-muted" data-qa="workflow-runs-empty">
        {t('runs.empty')}
      </p>
    );
  }

  return (
    <ol className="space-y-3 py-3" aria-label={t('editor.history')} data-qa="workflow-runs">
      {history.map((run) => {
        const status = STATUS[run.status];
        return (
          <li key={run.id} className="rounded-lg border border-line p-3" data-qa="workflow-run">
            <div className="flex items-center gap-2 text-sm">
              <span className={`font-medium ${status.className}`} data-qa="workflow-run-status">
                {t(status.label)}
              </span>
              <time dateTime={run.started_at} className="text-xs text-muted">
                {formatDateTime(run.started_at)}
              </time>
            </div>
            {run.error && (
              <p className="mt-1 text-sm text-danger" data-qa="workflow-run-error">
                {run.error}
              </p>
            )}
            {(run.steps.length > 0 || run.waiting) && (
              <ul className="mt-2 space-y-1">
                {run.steps.map((outcome) => (
                  <li key={outcome.position} className="text-xs text-fg-soft" data-qa="workflow-run-step">
                    <span className="flex items-center gap-1.5">
                      {outcome.succeeded ? (
                        <CheckCircle2 className="h-3.5 w-3.5 text-success" aria-label={t('runs.done')} />
                      ) : (
                        <XCircle className="h-3.5 w-3.5 text-danger" aria-label={t('runs.status.failed')} />
                      )}
                      {t('runs.step', { n: outcome.position + 1, label: outcome.label })}
                      {outcome.matched != null && (
                        <span className="text-muted" data-qa="workflow-run-path">
                          {t('runs.path', {
                            path: outcome.matched ? t('steps.tree.then') : t('steps.tree.otherwise'),
                          })}
                        </span>
                      )}
                    </span>
                    {outcome.error && (
                      <span className="ml-5 block text-danger" data-qa="workflow-run-step-error">
                        {outcome.error}
                      </span>
                    )}
                    {outcome.inputs && (
                      <Handed label={t('runs.gave')} values={outcome.inputs} dataQa="workflow-run-inputs" />
                    )}
                    {outcome.outputs && (
                      <Handed label={t('runs.got')} values={outcome.outputs} dataQa="workflow-run-outputs" />
                    )}
                  </li>
                ))}
                {run.waiting && (
                  <li
                    className="flex items-center gap-1.5 text-xs text-accent"
                    data-qa="workflow-run-waiting"
                  >
                    <CircleDashed className="h-3.5 w-3.5" aria-label={t('runs.status.waiting')} />
                    {run.waiting.until ? (
                      <span>
                        <Trans
                          t={t}
                          i18nKey="runs.waitingUntil"
                          values={{
                            n: run.waiting.position + 1,
                            label: run.waiting.label,
                            date: formatDateTime(run.waiting.until),
                          }}
                          components={{ time: <time dateTime={run.waiting.until} /> }}
                        />
                      </span>
                    ) : (
                      t('runs.waiting', { n: run.waiting.position + 1, label: run.waiting.label })
                    )}
                  </li>
                )}
              </ul>
            )}
          </li>
        );
      })}
    </ol>
  );
}

function shown(value: unknown): string {
  if (value === null || value === undefined || value === '') return '—';
  return typeof value === 'string' ? value : JSON.stringify(value);
}

function Handed({ label, values, dataQa }: { label: string; values: object; dataQa: string }) {
  const { t } = useTranslation('common');
  const entries = Object.entries(values);
  if (entries.length === 0) return null;
  return (
    <span className="ml-5 block text-muted" data-qa={dataQa}>
      {label}:{' '}
      {entries.map(([name, value], index) => (
        <span key={name}>
          {index > 0 && t('listSeparator')}
          <span className="font-mono">{name}</span> {shown(value)}
        </span>
      ))}
    </span>
  );
}
