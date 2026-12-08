import { useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Bell, BellOff, Bookmark, CircleDot, LogOut, Send, SlidersHorizontal, User } from 'lucide-react';
import { useOnClickOutside } from '@/shared/hooks/useOnClickOutside';
import { Avatar } from '@/shared/components/Avatar/Avatar';
import { displayNameOf } from '@/lib/userHelpers';
import { PauseMenuItems, usePause } from '@/features/notifications';
import { formatResume } from '@/lib/pause';
import { ReactionEmoji } from '@/shared/components/ReactionEmoji';
import PresenceDot from '@/shared/components/PresenceDot';
import { usePresenceStore } from '@/stores/presence';
import { useSetAway } from '@/features/profile';

interface Props {
  user: { id: string; display_name: string; email: string; avatar_url: string | null } | null;
  statusEmoji: string | null | undefined;
  statusText: string | null | undefined;
  unreadNotifCount: number;
  onOpenProfile: () => void;
  onOpenPreferences: () => void;
  onOpenDrafts: () => void;
  onOpenLater: () => void;
  onOpenNotifications: () => void;
  onLogout: () => void;
}

const ITEM =
  'w-full px-4 py-2 text-left text-sm text-fg-dim hover:bg-raised flex items-center gap-2 cursor-pointer';

export function YouMenu({
  user,
  statusEmoji,
  statusText,
  unreadNotifCount,
  onOpenProfile,
  onOpenPreferences,
  onOpenDrafts,
  onOpenLater,
  onOpenNotifications,
  onLogout,
}: Props) {
  const { t } = useTranslation('sidebar');
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  useOnClickOutside(ref, () => setOpen(false), open);
  const userId = user?.id ?? '';
  const away = usePresenceStore((s) => s.getStatus(userId) === 'away');
  const setAway = useSetAway(userId);
  const pause = usePause();
  const BellIcon = pause ? BellOff : Bell;
  const bellLabel = pause
    ? t(pause.bySchedule ? 'you.pausedBySchedule' : 'you.paused', { time: formatResume(pause.until) })
    : t('you.notifications');

  const pick = (action: () => void) => () => {
    action();
    setOpen(false);
  };

  return (
    <div className="px-3 py-3 max-lg:pb-[calc(0.75rem+env(safe-area-inset-bottom))] border-t border-line/50 flex items-center gap-2">
      <button
        onClick={onOpenProfile}
        aria-label={t('you.editProfile')}
        data-qa="sidebar-profile-avatar"
        className="relative rounded-full shrink-0 hover:ring-2 hover:ring-purple-400 transition cursor-pointer"
        data-tooltip={t('you.editProfile')}
      >
        <Avatar
          userId={user?.id ?? ''}
          name={displayNameOf(user?.display_name)}
          avatarUrl={user?.avatar_url}
        />
        {user && <PresenceDot userId={user.id} className="absolute -bottom-0.5 -right-0.5" />}
      </button>
      <div className="relative flex-1 min-w-0" ref={ref}>
        <button
          onClick={() => setOpen((current) => !current)}
          data-qa="open-you-menu"
          className="w-full min-w-0 text-left hover:bg-raised/30 rounded px-1 -mx-1 transition cursor-pointer"
          data-tooltip={t('you.you')}
        >
          <div className="text-sm font-medium truncate">
            {user?.display_name}
            {statusEmoji && (
              <span className="ml-1.5" data-qa="own-status-emoji">
                <ReactionEmoji emoji={statusEmoji} />
              </span>
            )}
          </div>
          <div className="text-xs text-muted truncate">{statusText || user?.email}</div>
        </button>

        {/* Later and scheduled follow the person, not the
            workspace: they are the same list whichever workspace is open,
            so they belong here rather than under a workspace's name. */}
        {open && (
          <div
            className="unthemed text-fg absolute bottom-full left-0 mb-1 w-64 bg-surface border border-line rounded-lg shadow-xl z-20 py-1"
            data-qa="you-menu"
          >
            <button className={ITEM} data-qa="toggle-away" onClick={pick(() => setAway.mutate(!away))}>
              <CircleDot className="w-4 h-4 shrink-0" />
              {away ? t('you.setActive') : t('you.setAway')}
            </button>
            <div className="my-1 h-px bg-raised" />
            <button className={ITEM} data-qa="open-profile" onClick={pick(onOpenProfile)}>
              <User className="w-4 h-4 shrink-0" /> {t('you.profile')}
            </button>
            <button className={ITEM} data-qa="open-preferences" onClick={pick(onOpenPreferences)}>
              <SlidersHorizontal className="w-4 h-4 shrink-0" /> {t('you.preferences')}
            </button>
            <div className="my-1 h-px bg-raised" />
            <button className={ITEM} data-qa="open-drafts" onClick={pick(onOpenDrafts)}>
              <Send className="w-4 h-4" /> {t('you.drafts')}
            </button>
            <button className={ITEM} data-qa="open-later" onClick={pick(onOpenLater)}>
              <Bookmark className="w-4 h-4" /> {t('you.later')}
            </button>
            <div className="my-1 h-px bg-raised" />
            <PauseMenuItems onDone={() => setOpen(false)} />
          </div>
        )}
      </div>
      <button
        onClick={onOpenNotifications}
        className={`relative transition cursor-pointer ${pause ? 'text-accent hover:text-accent-soft' : 'text-muted hover:text-fg'}`}
        data-tooltip={bellLabel}
        aria-label={bellLabel}
        data-qa="open-notifications"
        data-paused={!!pause}
      >
        <BellIcon className="w-4 h-4" />
        {unreadNotifCount > 0 && (
          <span className="absolute -top-1.5 -right-1.5 min-w-3.5 h-3.5 px-0.5 bg-badge text-badge-fg text-4xs font-bold rounded-full flex items-center justify-center leading-none">
            {unreadNotifCount > 99 ? '99+' : unreadNotifCount}
          </span>
        )}
      </button>
      <button
        onClick={onLogout}
        className="text-muted hover:text-danger transition cursor-pointer"
        data-tooltip={t('you.signOut')}
        aria-label={t('you.signOut')}
      >
        <LogOut className="w-4 h-4" />
      </button>
    </div>
  );
}
