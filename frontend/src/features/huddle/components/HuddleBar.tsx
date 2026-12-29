import { Phone, Users } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useWorkspaceStore } from '@/stores/workspace';
import { useHuddleStore } from '@/stores/huddle';
import { useCallsEnabled } from '@/features/huddle/hooks/useCallsEnabled';
import { useStartHuddle } from '@/features/huddle/hooks/useHuddle';

export function HuddleBar({ channelId }: { channelId: string }) {
  const { t } = useTranslation('huddle');
  const currentWorkspace = useWorkspaceStore((s) => s.currentWorkspace);
  const currentUserId = useWorkspaceStore((s) => s.currentUserId);
  const channelHuddle = useWorkspaceStore((s) => s.activeHuddleChannels.get(channelId));
  const active = useHuddleStore((s) => s.active);
  const callsEnabled = useCallsEnabled(currentWorkspace?.instanceUrl);

  const start = useStartHuddle(currentWorkspace?.id ?? '', currentWorkspace?.instanceUrl);

  if (!callsEnabled || !currentWorkspace || !currentUserId) return null;

  const inThisHuddle = active?.scope.kind === 'channel' && active.scope.channelId === channelId;
  if (inThisHuddle) return null;

  const busy = !!active || start.isPending;

  const enter = (huddleId: string, startedHere = false) => {
    useHuddleStore.getState().setActive({
      huddleId,
      workspaceId: currentWorkspace.id,
      instanceUrl: currentWorkspace.instanceUrl,
      selfUserId: currentUserId,
      scope: { kind: 'channel', channelId },
      startedHere,
    });
  };

  const onStart = async () => {
    if (busy) return;
    const res = await start.mutateAsync({ channel_id: channelId }).catch(() => null);
    if (res) enter(res.huddle_id, true);
  };

  if (channelHuddle) {
    return (
      <button
        onClick={() => !busy && enter(channelHuddle.huddleId)}
        disabled={busy}
        className="flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg bg-green-600/20 text-success hover:bg-green-600/30 transition cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
      >
        <Users className="w-4 h-4" />
        <span className="text-xs font-medium">{t('join')}</span>
      </button>
    );
  }

  return (
    <button
      onClick={onStart}
      disabled={busy}
      aria-label={t('start')}
      data-tooltip={t('start')}
      className="p-1.5 rounded-lg text-muted hover:text-fg hover:bg-raised/50 transition cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
    >
      <Phone className="w-4 h-4" />
    </button>
  );
}
