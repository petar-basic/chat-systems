import { useTranslation } from 'react-i18next';
import { Select } from '@/shared/components/Form/Select';
import { TextInput } from '@/shared/components/Form/TextInput';
import { MAX_DELAY_DAYS, blankWait, timezones, type DelayStep, type DelayUnit } from './workflowModel';

const UNITS: DelayUnit[] = ['minutes', 'hours', 'days'];

interface Props {
  step: DelayStep;
  readOnly: boolean;
  onChange: (step: DelayStep) => void;
}

export function DelayEditor({ step, readOnly, onChange }: Props) {
  const { t } = useTranslation('workflows');
  const wait = step.wait;
  return (
    <div className="space-y-3">
      <Select
        label={t('steps.delay.wait')}
        value={wait.kind}
        disabled={readOnly}
        onChange={(e) => onChange({ ...step, wait: blankWait(e.target.value as typeof wait.kind) })}
        dataQa="workflow-delay-kind"
      >
        <option value="for">{t('steps.delay.for')}</option>
        <option value="until">{t('steps.delay.until')}</option>
      </Select>
      {wait.kind === 'for' ? (
        <div className="grid gap-4 sm:grid-cols-2">
          <TextInput
            label={t('steps.delay.howLong')}
            type="number"
            min={1}
            hint={t('steps.delay.atMost', { max: MAX_DELAY_DAYS })}
            value={wait.amount || ''}
            disabled={readOnly}
            onChange={(e) =>
              onChange({
                ...step,
                wait: { ...wait, amount: Math.max(0, Math.floor(Number(e.target.value) || 0)) },
              })
            }
            dataQa="workflow-delay-amount"
          />
          <Select
            label={t('steps.delay.unit')}
            value={wait.unit}
            disabled={readOnly}
            onChange={(e) => onChange({ ...step, wait: { ...wait, unit: e.target.value as DelayUnit } })}
            dataQa="workflow-delay-unit"
          >
            {UNITS.map((unit) => (
              <option key={unit} value={unit}>
                {t(`steps.delay.units.${unit}`)}
              </option>
            ))}
          </Select>
        </div>
      ) : (
        <div className="grid gap-4 sm:grid-cols-3">
          <TextInput
            label={t('steps.delay.date')}
            type="date"
            value={wait.date}
            disabled={readOnly}
            onChange={(e) => onChange({ ...step, wait: { ...wait, date: e.target.value } })}
            dataQa="workflow-delay-date"
          />
          <TextInput
            label={t('steps.delay.time')}
            type="time"
            value={wait.time}
            disabled={readOnly}
            onChange={(e) => onChange({ ...step, wait: { ...wait, time: e.target.value } })}
            dataQa="workflow-delay-time"
          />
          <Select
            label={t('trigger.timezone')}
            value={wait.timezone}
            disabled={readOnly}
            onChange={(e) => onChange({ ...step, wait: { ...wait, timezone: e.target.value } })}
            dataQa="workflow-delay-timezone"
          >
            {timezones(wait.timezone).map((zone) => (
              <option key={zone} value={zone}>
                {zone}
              </option>
            ))}
          </Select>
        </div>
      )}
    </div>
  );
}
