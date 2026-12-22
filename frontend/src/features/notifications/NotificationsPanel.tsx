import { useEffect, useRef, useState } from 'react';
import { useNavigate } from 'react-router';
import { useTranslation } from 'react-i18next';
import type { TFunction } from 'i18next';
import { PanelHeader } from '@/shared/components/PanelHeader/PanelHeader';
import { IconButton } from '@/shared/components/IconButton/IconButton';
import { Button } from '@/shared/components/Button/Button';
import {
  Bell,
  MessageSquare,
  AtSign,
  Reply,
  Smile,
  Clock,
  Info,
  Volume2,
  VolumeX,
  Moon,
  Tag,
  ListChecks,
} from 'lucide-react';
import {
  useNotifications,
  useUnreadNotificationCount,
  useMarkAllNotificationsRead,
  useMarkNotificationsRead,
  useDndStatus,
  type AppNotification,
  type NotificationKind,
} from './hooks/useNotifications';
import { notificationText } from './notificationText';
import { flattenMentions } from '@/lib/mentions';
import { currentPause } from '@/lib/pause';
import { usePauseLabel } from './hooks/usePauseLabel';
import { PauseMenuItems } from '@/features/notifications';
import { useNotificationPrefs } from '@/stores/notificationPrefs';
import { useOnClickOutside } from '@/shared/hooks/useOnClickOutside';
import { QueryState } from '@/shared/components/QueryState/QueryState';
import { RELATIVE_TIME_TICK_MS, ROUTES } from '@/shared/constants';

interface Props {
  workspaceId: string;
  onClose: () => void;
  onOpenMessage?: (messageId: string, thread?: boolean) => void;
}

type Filter = 'all' | 'unread' | 'mention';

const FILTERS: Filter[] = ['all', 'unread', 'mention'];

function notificationIcon(type: NotificationKind) {
  switch (type) {
    case 'mention':
      return <AtSign className="w-3.5 h-3.5 text-danger" />;
    case 'dm':
      return <MessageSquare className="w-3.5 h-3.5 text-accent" />;
    case 'reply':
      return <Reply className="w-3.5 h-3.5 text-info" />;
    case 'reaction':
      return <Smile className="w-3.5 h-3.5 text-warning" />;
    case 'reminder':
      return <Clock className="w-3.5 h-3.5 text-success" />;
    case 'keyword':
      return <Tag className="w-3.5 h-3.5 text-warning" />;
    case 'list':
      return <ListChecks className="w-3.5 h-3.5 text-accent" />;
    default:
      return <Info className="w-3.5 h-3.5 text-muted" />;
  }
}

function formatRelativeTime(t: TFunction<'notifications'>, iso: string) {
  const diff = Date.now() - new Date(iso).getTime();
  const mins = Math.floor(diff / 60000);
  if (mins < 1) return t('panel.time.justNow');
  if (mins < 60) return t('panel.time.minutesAgo', { n: mins });
  const hrs = Math.floor(mins / 60);
  if (hrs < 24) return t('panel.time.hoursAgo', { n: hrs });
  return t('panel.time.daysAgo', { n: Math.floor(hrs / 24) });
}

function NotificationRow({
  notification,
  onMarkRead,
  onOpenMessage,
  onOpenItem,
}: {
  notification: AppNotification;
  onMarkRead: (id: string) => void;
  onOpenMessage?: (messageId: string, thread?: boolean) => void;
  onOpenItem: (listId: string, itemId: string) => void;
}) {
  const { t } = useTranslation(['notifications', 'messages']);
  const text = notificationText(t, notification.notification_type, notification.data, notification.body);
  const isNavigable =
    !!(notification.channel_id && notification.message_id) ||
    !!(notification.list_id && notification.item_id);

  const handleClick = () => {
    if (!notification.is_read) onMarkRead(notification.id);
    if (notification.list_id && notification.item_id) {
      onOpenItem(notification.list_id, notification.item_id);
      return;
    }
    if (notification.message_id && onOpenMessage) {
      onOpenMessage(notification.message_id, notification.notification_type === 'reply');
    }
  };

  return (
    <button
      onClick={handleClick}
      data-qa="notification-row"
      className={`w-full text-left px-4 py-3 flex items-start gap-3 hover:bg-raised/40 transition border-b border-line/30 last:border-0 ${
        notification.is_read ? 'opacity-50' : ''
      } ${isNavigable ? '' : 'cursor-default'}`}
    >
      <div className="mt-0.5 shrink-0 w-6 h-6 rounded-full bg-raised/60 flex items-center justify-center">
        {notificationIcon(notification.notification_type)}
      </div>
      <div className="flex-1 min-w-0">
        <div className="flex items-center justify-between gap-2 mb-0.5">
          <span className="text-xs font-semibold text-fg-soft truncate" data-qa="notification-title">
            {text.title}
          </span>
          <span className="text-xs text-muted shrink-0">
            {formatRelativeTime(t, notification.created_at)}
          </span>
        </div>
        <p className="text-xs text-muted line-clamp-2">{flattenMentions(text.body)}</p>
      </div>
      {!notification.is_read && <div className="mt-1.5 w-2 h-2 rounded-full bg-purple-500 shrink-0" />}
    </button>
  );
}

export default function NotificationsPanel({ workspaceId, onClose, onOpenMessage }: Props) {
  const navigate = useNavigate();
  const { t } = useTranslation('notifications');
  const pauseLabel = usePauseLabel();
  const { data: notifications = [], isLoading, isError, refetch } = useNotifications(workspaceId);
  const { data: unreadCount = 0 } = useUnreadNotificationCount(workspaceId);
  const markRead = useMarkNotificationsRead(workspaceId);
  const markAllRead = useMarkAllNotificationsRead(workspaceId);
  const { soundEnabled, toggleSound } = useNotificationPrefs();

  const { data: dndStatus } = useDndStatus();
  const pause = currentPause(dndStatus);
  const [dndMenuOpen, setDndMenuOpen] = useState(false);
  const dndRef = useRef<HTMLDivElement>(null);
  useOnClickOutside(dndRef, () => setDndMenuOpen(false), dndMenuOpen);

  const [filter, setFilter] = useState<Filter>('all');
  const [, setTick] = useState(0);
  useEffect(() => {
    const id = setInterval(() => setTick((t) => t + 1), RELATIVE_TIME_TICK_MS);
    return () => clearInterval(id);
  }, []);

  const filtered = notifications.filter((n) => {
    if (filter === 'unread') return !n.is_read;
    if (filter === 'mention') return n.notification_type === 'mention';
    return true;
  });

  return (
    <div
      className="w-full lg:w-80 max-lg:fixed max-lg:inset-0 max-lg:z-40 max-lg:pt-safe bg-surface lg:bg-surface/95 lg:border-l border-line/50 flex flex-col h-full"
      data-qa="notifications-panel"
    >
      <PanelHeader
        title={t('panel.title')}
        icon={<Bell className="h-4 w-4 text-muted" />}
        badge={
          unreadCount > 0 && (
            <span className="px-1.5 py-0.5 bg-red-500 text-white text-3xs font-bold rounded-full">
              {unreadCount > 99 ? '99+' : unreadCount}
            </span>
          )
        }
        onClose={onClose}
        actions={
          <>
            {unreadCount > 0 && (
              <Button
                variant="ghost"
                size="sm"
                onClick={() => markAllRead.mutate()}
                disabled={markAllRead.isPending}
                className="text-accent"
              >
                {t('panel.markAllRead')}
              </Button>
            )}
            <div className="relative" ref={dndRef}>
              <IconButton
                label={pause ? pauseLabel(pause) : t('panel.pause')}
                icon={<Moon className="h-4 w-4" />}
                pressed={!!pause}
                onClick={() => setDndMenuOpen((v) => !v)}
                className={pause ? 'text-accent' : ''}
              />
              {dndMenuOpen && (
                <div className="absolute right-0 top-full mt-1 w-56 bg-surface border border-line rounded-lg shadow-xl z-10 py-1">
                  <PauseMenuItems onDone={() => setDndMenuOpen(false)} />
                </div>
              )}
            </div>
            <IconButton
              label={soundEnabled ? t('panel.mute') : t('panel.unmute')}
              icon={
                soundEnabled ? <Volume2 className="h-4 w-4" /> : <VolumeX className="h-4 w-4 text-danger" />
              }
              onClick={toggleSound}
            />
          </>
        }
      />
      <div className="flex items-center gap-1 px-3 py-2 border-b border-line/40 shrink-0">
        {FILTERS.map((f) => (
          <button
            key={f}
            onClick={() => setFilter(f)}
            className={`px-2.5 py-1 text-xs rounded-md transition ${
              filter === f ? 'bg-raised text-fg' : 'text-muted hover:text-fg-soft'
            }`}
          >
            {t(`panel.filters.${f}`)}
          </button>
        ))}
      </div>
      <div className="flex-1 overflow-y-auto">
        <QueryState
          isLoading={isLoading}
          isError={isError}
          isEmpty={filtered.length === 0}
          onRetry={() => void refetch()}
          empty={
            <>
              <Bell className="w-10 h-10 mb-3 text-faint" />
              <p className="text-sm font-medium">{t('panel.empty')}</p>
              <p className="text-xs mt-1">{t('panel.emptyHint')}</p>
            </>
          }
        >
          {filtered.map((n) => (
            <NotificationRow
              key={n.id}
              notification={n}
              onMarkRead={(id) => markRead.mutate([id])}
              onOpenMessage={onOpenMessage}
              onOpenItem={(listId, itemId) => navigate(`${ROUTES.list(workspaceId, listId)}?item=${itemId}`)}
            />
          ))}
        </QueryState>
      </div>
    </div>
  );
}
