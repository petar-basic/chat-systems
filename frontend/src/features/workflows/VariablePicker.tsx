import { useTranslation } from 'react-i18next';
import { Select } from '@/shared/components/Form/Select';
import type { Variable } from './workflowModel';

export function VariablePicker({
  variables,
  label,
  onPick,
  dataQa = 'workflow-step-variable',
}: {
  variables: Variable[];
  label?: string;
  onPick: (token: string) => void;
  dataQa?: string;
}) {
  const { t } = useTranslation('workflows');
  if (variables.length === 0) return null;
  return (
    <Select
      label={label ?? t('steps.variables.insert')}
      labelHidden
      compact
      className="w-48"
      value=""
      onChange={(e) => e.target.value && onPick(e.target.value)}
      dataQa={dataQa}
    >
      <option value="">{t('steps.variables.insertMenu')}</option>
      {variables.map((variable) => (
        <option key={variable.token} value={variable.token}>
          {variable.label}
        </option>
      ))}
    </Select>
  );
}
