import { Phone } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useCallsEnabled } from '@/features/huddle/hooks/useCallsEnabled';
import { useStartHuddle } from '@/features/huddle/hooks/useHuddle';
import { useHuddleStore } from '@/stores/huddle';

interface Props {
  workspaceId: string;
  instanceUrl: string;
  partnerId: string;
  currentUserId: string;
}

export function HuddleStartButton({ workspaceId, instanceUrl, partnerId, currentUserId }: Props) {
  const { t } = useTranslation('huddle');
  const active = useHuddleStore((s) => s.active);
  const callsEnabled = useCallsEnabled(instanceUrl);
  const start = useStartHuddle(workspaceId, instanceUrl);
  const inHuddle = !!active;

  if (!callsEnabled) return null;

  const onClick = async () => {
    if (inHuddle || start.isPending) return;
    const res = await start.mutateAsync({ dm_partner_id: partnerId }).catch(() => null);
    if (!res) return;
    useHuddleStore.getState().setActive({
      huddleId: res.huddle_id,
      workspaceId,
      instanceUrl,
      selfUserId: currentUserId,
      scope: { kind: 'dm', partnerId },
      startedHere: true,
    });
  };

  return (
    <button
      onClick={onClick}
      disabled={inHuddle || start.isPending}
      aria-label={t('start')}
      data-tooltip={t('start')}
      className="p-1.5 rounded-lg text-muted hover:text-fg hover:bg-raised/50 transition cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
    >
      <Phone className="w-4 h-4" />
    </button>
  );
}
