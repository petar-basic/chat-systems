import { Wand2 } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/shared/components/Button/Button';
import { Select } from '@/shared/components/Form/Select';
import { TextInput } from '@/shared/components/Form/TextInput';
import { Spinner } from '@/shared/components/Spinner/Spinner';
import { displayNameOf } from '@/lib/userHelpers';
import type { WorkspaceMember } from '@/stores/workspace';
import { kindLabel, type ListColumn, useListDetail, useWorkspaceLists } from '@/features/lists';
import {
  MAX_CELLS,
  TEXT_MAX,
  UPDATABLE_KINDS,
  addStepsBefore,
  cellFor,
  fits,
  formsBefore,
  listOf,
  matchColumns,
  setCell,
  variableKind,
  type Definition,
  type ListStep,
  type Variable,
} from './workflowModel';

interface Props {
  step: ListStep;
  index: number;
  definition: Definition;
  workspaceId: string;
  instanceUrl?: string;
  members: WorkspaceMember[];
  variables: Variable[];
  readOnly: boolean;
  onChange: (step: ListStep) => void;
}

export function ListStepEditor({
  step,
  index,
  definition,
  workspaceId,
  instanceUrl,
  members,
  variables,
  readOnly,
  onChange,
}: Props) {
  const { t } = useTranslation('workflows');
  const lists = useWorkspaceLists(workspaceId, instanceUrl, step.type === 'add_list_item');
  const listId = listOf(definition.steps, index);
  const earlier = addStepsBefore(definition.steps, index);

  return (
    <div className="space-y-3">
      {step.type === 'add_list_item' ? (
        <Select
          label={t('steps.list.list')}
          value={step.list_id}
          disabled={readOnly}
          onChange={(e) => onChange({ ...step, list_id: e.target.value, cells: [] })}
          dataQa="workflow-step-list"
        >
          <option value="" disabled>
            {lists.isLoading ? t('steps.list.loading') : t('steps.list.pickList')}
          </option>
          {(lists.data ?? []).map((list) => (
            <option key={list.id} value={list.id}>
              {list.title}
            </option>
          ))}
        </Select>
      ) : (
        <Select
          label={t('steps.list.from')}
          value={earlier.includes(step.from_step) ? String(step.from_step) : ''}
          disabled={readOnly}
          onChange={(e) => onChange({ ...step, from_step: Number(e.target.value), cells: [] })}
          dataQa="workflow-step-from"
        >
          <option value="" disabled>
            {earlier.length ? t('steps.list.pickStep') : t('steps.list.addFirst')}
          </option>
          {earlier.map((at) => (
            <option key={at} value={at}>
              {t('steps.list.fromStep', { n: at + 1 })}
            </option>
          ))}
        </Select>
      )}
      {listId && (
        <CellFields
          key={listId}
          listId={listId}
          step={step}
          index={index}
          definition={definition}
          instanceUrl={instanceUrl}
          members={members}
          variables={variables}
          readOnly={readOnly}
          onChange={onChange}
        />
      )}
    </div>
  );
}

function CellFields({
  listId,
  step,
  index,
  definition,
  instanceUrl,
  members,
  variables,
  readOnly,
  onChange,
}: Omit<Props, 'workspaceId'> & { listId: string }) {
  const { t } = useTranslation('workflows');
  const detail = useListDetail(listId, instanceUrl);

  if (detail.isLoading) {
    return (
      <div className="flex justify-center py-3 text-accent">
        <Spinner />
      </div>
    );
  }
  if (!detail.data) {
    return (
      <p className="text-sm text-danger" data-qa="workflow-step-list-missing">
        {t('steps.list.gone')}
      </p>
    );
  }

  const updating = step.type === 'update_list_item';
  const columns = detail.data.columns.filter((c) => !updating || UPDATABLE_KINDS.includes(c.kind));
  const matched = !updating && formsBefore(definition.steps, index).length > 0;
  const full = step.cells.length >= MAX_CELLS;
  const fitting = (column: ListColumn) =>
    variables.filter((v) => fits(column, variableKind(definition, index, v.token)));
  const setValue = (column: ListColumn, value: string) =>
    onChange({ ...step, cells: setCell(step.cells, column.id, value) });

  if (columns.length === 0) {
    return (
      <p className="text-sm text-muted" data-qa="workflow-step-no-columns">
        {updating ? t('steps.list.noUpdatable') : t('steps.list.noColumns')}
      </p>
    );
  }

  return (
    <div className="space-y-3">
      <div className="flex items-center justify-between gap-3">
        <p className="text-xs text-muted">
          {updating ? t('steps.list.updateHint') : t('steps.list.addHint')}
        </p>
        {matched && !readOnly && (
          <Button
            size="sm"
            variant="ghost"
            icon={<Wand2 className="h-3.5 w-3.5" />}
            onClick={() => onChange({ ...step, cells: matchColumns(columns, definition, index) })}
            data-qa="workflow-step-match"
          >
            {t('steps.list.match')}
          </Button>
        )}
      </div>
      <ul className="space-y-3" aria-label={t('steps.list.columns')}>
        {columns.map((column) => {
          const value = cellFor(step.cells, column.id);
          return (
            <li key={column.id} data-qa="workflow-cell" data-column={column.name}>
              <CellField
                column={column}
                value={value}
                variables={fitting(column)}
                members={members}
                disabled={readOnly || (full && !value)}
                onChange={(next) => setValue(column, next)}
              />
            </li>
          );
        })}
      </ul>
    </div>
  );
}

function CellField({
  column,
  value,
  variables,
  members,
  disabled,
  onChange,
}: {
  column: ListColumn;
  value: string;
  variables: Variable[];
  members: WorkspaceMember[];
  disabled: boolean;
  onChange: (value: string) => void;
}) {
  const { t } = useTranslation(['workflows', 'lists']);
  const label = `${column.name} · ${kindLabel(column.kind)}`;

  if (column.kind === 'select' || column.kind === 'person' || column.kind === 'checkbox') {
    const fixed =
      column.kind === 'select'
        ? (column.options.choices ?? []).map((c) => ({ value: c.id, label: c.label }))
        : column.kind === 'person'
          ? members.map((m) => ({ value: m.user_id, label: displayNameOf(m.display_name) }))
          : [
              { value: 'true', label: t('lists:cell.checked') },
              { value: 'false', label: t('steps.list.unchecked') },
            ];
    const known = fixed.some((o) => o.value === value) || variables.some((v) => v.token === value);
    return (
      <Select
        label={label}
        value={value}
        disabled={disabled}
        onChange={(e) => onChange(e.target.value)}
        dataQa="workflow-cell-value"
      >
        <option value="">{t('steps.list.leaveEmpty')}</option>
        {value && !known && <option value={value}>{value}</option>}
        {fixed.map((option) => (
          <option key={option.value} value={option.value}>
            {option.label}
          </option>
        ))}
        {variables.length > 0 && (
          <optgroup label={t('steps.list.variables')}>
            {variables.map((variable) => (
              <option key={variable.token} value={variable.token}>
                {variable.label}
              </option>
            ))}
          </optgroup>
        )}
      </Select>
    );
  }

  const free = column.kind === 'text' || column.kind === 'link';
  return (
    <div className="grid items-end gap-2 sm:grid-cols-[1fr_12rem]">
      <TextInput
        label={label}
        value={value}
        maxLength={TEXT_MAX}
        disabled={disabled}
        placeholder={
          column.kind === 'date'
            ? 'YYYY-MM-DD'
            : column.kind === 'multi_select'
              ? t('steps.list.multiExample')
              : ''
        }
        onChange={(e) => onChange(e.target.value)}
        dataQa="workflow-cell-value"
      />
      {variables.length > 0 && !disabled && (
        <Select
          label={t('steps.variables.insertInto', { name: column.name })}
          labelHidden
          value=""
          onChange={(e) => e.target.value && onChange(free ? value + e.target.value : e.target.value)}
          dataQa="workflow-cell-variable"
        >
          <option value="">{t('steps.variables.insertMenu')}</option>
          {variables.map((variable) => (
            <option key={variable.token} value={variable.token}>
              {variable.label}
            </option>
          ))}
        </Select>
      )}
    </div>
  );
}
