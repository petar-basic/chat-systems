import { useState } from 'react';
import type { CreateChannelDraft } from '@/shared/models/channel';
import { useNavigate } from 'react-router';
import { useTranslation } from 'react-i18next';
import { Bookmark, BookUser, Compass, FolderPlus, Inbox, MessagesSquare } from 'lucide-react';
import { useLater } from '@/features/later';
import { useUnreadThreadCount } from '@/features/threads';
import type { Channel, Workspace, WorkspaceMember } from '@/stores/workspace';
import type { Conversation } from '@/features/messaging';
import { useCurrentWorkspaceRole } from '@/features/workspace/data';
import { useInstanceStore } from '@/stores/instances';
import { useUnreadNotificationCount, NotificationLevelButton } from '@/features/notifications';
import { useUserCache } from '@/stores/users';
import BrowseChannelsModal from './BrowseChannelsModal';
import { useCollapsedSections } from './hooks/useCollapsedSections';
import { SidebarSectionHeader } from './components/SidebarSectionHeader';
import { SidebarChannelRow } from './components/SidebarChannelRow';
import { ConversationRow, MemberRow } from './components/SidebarPeople';
import { WorkspaceMenu } from './components/WorkspaceMenu';
import { YouMenu } from './components/YouMenu';
import { NewDmModal } from './components/NewDmModal';
import { CreateChannelModal } from './components/CreateChannelModal';
import { SidebarCustomSection } from './components/SidebarCustomSection';
import { acceptsChannelDrop } from './components/channelDrag';
import { SectionNameInput } from './components/SectionNameInput';
import { creatableChannelKinds } from '@/lib/channelPermissions';
import { useSidebarLayout, useSidebarActions } from '@/features/channel/hooks/useSidebarLayout';
import { isApplePlatform, shortcutLabel } from '@/features/navigation';

interface Props {
  currentWorkspace: Workspace | null;
  channels: Channel[];
  currentChannel: Channel | null;
  unreadChannels: Set<string>;
  mentionChannels: Set<string>;
  unreadCounts: Record<string, number>;
  mentionCounts: Record<string, number>;
  mutedChannels: Set<string>;
  workspaceMembers: WorkspaceMember[];
  currentUserId: string | undefined;
  user: { id: string; display_name: string; email: string; avatar_url: string | null } | null;
  conversations: Conversation[];
  currentConversationId: string | null;
  unreadConversations: Set<string>;
  onSelectChannel: (ch: Channel) => void;
  onCreateChannel: (draft: CreateChannelDraft) => Promise<void>;
  onOpenConversation: (conversationId: string) => void;
  onOpenWith: (participantIds: string[]) => Promise<void>;
  onOpenSettings: () => void;
  onInvite: () => void;
  onOpenWorkflows: () => void;
  onLeaveWorkspace: () => void;
  onOpenDrafts: () => void;
  onOpenLater: () => void;
  laterActive: boolean;
  onOpenProfile: () => void;
  onOpenPreferences: () => void;
  onOpenNotifications: () => void;
  onOpenUnreads: () => void;
  unreadsActive: boolean;
  onOpenThreads: () => void;
  threadsActive: boolean;
  onOpenPeople: () => void;
  peopleActive: boolean;
  onLogout: () => void;
}

export default function ChannelSidebar({
  currentWorkspace,
  channels,
  currentChannel,
  unreadChannels,
  mentionChannels,
  unreadCounts,
  mentionCounts,
  mutedChannels,
  workspaceMembers,
  currentUserId,
  user,
  conversations,
  currentConversationId,
  unreadConversations,
  onSelectChannel,
  onCreateChannel,
  onOpenConversation,
  onOpenWith,
  onOpenSettings,
  onInvite,
  onOpenWorkflows,
  onLeaveWorkspace,
  onOpenDrafts,
  onOpenLater,
  laterActive,
  onOpenProfile,
  onOpenPreferences,
  onOpenNotifications,
  onOpenUnreads,
  unreadsActive,
  onOpenThreads,
  threadsActive,
  onOpenPeople,
  peopleActive,
  onLogout,
}: Props) {
  const { t } = useTranslation('sidebar');
  const { data: unreadNotifCount = 0 } = useUnreadNotificationCount(currentWorkspace?.id ?? null);
  const self = useUserCache((s) => (user ? s.getUser(user.id) : undefined));
  const { data: laterItems } = useLater(currentWorkspace?.id, 'in_progress', currentWorkspace?.instanceUrl);
  const laterCount = laterItems?.length ?? 0;
  const { data: unreadThreads = 0 } = useUnreadThreadCount(currentWorkspace?.id);
  const { role: currentUserRole } = useCurrentWorkspaceRole();
  const navigate = useNavigate();
  const { instances, activeInstanceUrl } = useInstanceStore();
  const currentInstance = instances.find((i) => i.url === activeInstanceUrl);
  const isInstanceAdmin = currentInstance?.user.instance_role === 'admin';
  const canInvite = !!currentUserRole && currentUserRole !== 'guest';
  const otherMembers = workspaceMembers.filter((m) => m.user_id !== currentUserId && !m.deactivated);
  const creatableKinds = creatableChannelKinds(currentUserRole, currentWorkspace?.settings);

  const { data: layout } = useSidebarLayout(currentWorkspace?.id);
  const sidebar = useSidebarActions(currentWorkspace?.id);
  const { collapsed, toggleSection } = useCollapsedSections(layout, (section, isCollapsed) =>
    sidebar.collapseBuiltin.mutate({ section, collapsed: isCollapsed }),
  );
  const [creatingSection, setCreatingSection] = useState(false);
  const sections = [...(layout?.sections ?? [])].sort((a, b) => a.position - b.position);
  const sectionIds = new Set(sections.map((section) => section.id));
  const placement = new Map(
    (layout?.placements ?? [])
      .filter((p) => sectionIds.has(p.section_id))
      .map((p) => [p.channel_id, p.section_id] as const),
  );
  const moveTargets = [
    { id: null, name: t('channels') },
    ...sections.map((section) => ({ id: section.id, name: section.name })),
  ];
  const moveChannel = (channelId: string, sectionId: string | null) =>
    sidebar.placeChannel.mutate({ channelId, sectionId });
  const reorder = (from: number, to: number) => {
    const ids = sections.map((section) => section.id);
    [ids[from], ids[to]] = [ids[to], ids[from]];
    sidebar.reorderSections.mutate(ids);
  };
  const renderChannel = (ch: Channel) => (
    <SidebarChannelRow
      key={ch.id}
      channel={ch}
      active={currentChannel?.id === ch.id}
      muted={mutedChannels.has(ch.id)}
      unread={unreadChannels.has(ch.id)}
      mentioned={mentionChannels.has(ch.id)}
      unreadCount={unreadCounts[ch.id]}
      mentionCount={mentionCounts[ch.id]}
      onSelect={onSelectChannel}
      notifications={<NotificationLevelButton channelId={ch.id} direct={false} small />}
      moveTargets={moveTargets}
      sectionId={placement.get(ch.id) ?? null}
      onMove={moveChannel}
    />
  );
  const [showNewChannel, setShowNewChannel] = useState(false);
  const totalUnread =
    channels.reduce((sum, ch) => sum + (mutedChannels.has(ch.id) ? 0 : (unreadCounts[ch.id] ?? 0)), 0) +
    unreadConversations.size;
  const [showDmPicker, setShowDmPicker] = useState(false);
  const [showBrowseChannels, setShowBrowseChannels] = useState(false);

  return (
    <>
      <div
        role="navigation"
        aria-label={t('label')}
        className="w-60 bg-sidebar flex flex-col border-r border-line/50 max-lg:pt-safe"
      >
        <WorkspaceMenu
          workspaceName={currentWorkspace?.name}
          canInvite={canInvite}
          isInstanceAdmin={isInstanceAdmin}
          canUseWorkflows={!!currentUserRole && currentUserRole !== 'guest'}
          canLeave={!!currentUserRole}
          onOpenSettings={onOpenSettings}
          onInvite={onInvite}
          onOpenWorkflows={onOpenWorkflows}
          onOpenInstanceAdmin={() => navigate('/app/admin')}
          onLeave={onLeaveWorkspace}
        />

        <div className="flex-1 overflow-y-auto py-2">
          <button
            type="button"
            onClick={onOpenUnreads}
            aria-current={unreadsActive ? 'page' : undefined}
            data-tooltip={t('allUnreadsHint', {
              shortcut: shortcutLabel(['alt', 'shift', 'A'], isApplePlatform()),
            })}
            data-qa="all-unreads-open"
            className={`w-full px-3 py-1.5 mb-2 flex items-center gap-2 text-sm transition cursor-pointer ${
              unreadsActive
                ? 'bg-sidebar-selected text-sidebar-selected-fg'
                : 'text-fg-dim hover:bg-raised/30 hover:text-fg-soft'
            } ${totalUnread > 0 ? 'font-semibold' : ''}`}
          >
            <Inbox className="w-4 h-4 shrink-0" />
            <span className="truncate">{t('allUnreads')}</span>
            {totalUnread > 0 && (
              <span className="ml-auto text-xs px-1.5 rounded-full bg-raised text-fg-soft">
                {totalUnread > 99 ? '99+' : totalUnread}
              </span>
            )}
          </button>
          <button
            type="button"
            onClick={onOpenThreads}
            aria-current={threadsActive ? 'page' : undefined}
            data-qa="threads-open"
            className={`w-full px-3 py-1.5 mb-2 -mt-1.5 flex items-center gap-2 text-sm transition cursor-pointer ${
              threadsActive
                ? 'bg-sidebar-selected text-sidebar-selected-fg'
                : 'text-fg-dim hover:bg-raised/30 hover:text-fg-soft'
            } ${unreadThreads > 0 ? 'font-semibold' : ''}`}
          >
            <MessagesSquare className="w-4 h-4 shrink-0" />
            <span className="truncate">{t('threads')}</span>
            {unreadThreads > 0 && (
              <span
                className="ml-auto text-xs px-1.5 rounded-full bg-raised text-fg-soft"
                data-qa="threads-count"
              >
                {unreadThreads > 99 ? '99+' : unreadThreads}
              </span>
            )}
          </button>
          <button
            type="button"
            onClick={onOpenPeople}
            aria-current={peopleActive ? 'page' : undefined}
            data-qa="people-open"
            className={`w-full px-3 py-1.5 mb-2 -mt-1.5 flex items-center gap-2 text-sm transition cursor-pointer ${
              peopleActive
                ? 'bg-sidebar-selected text-sidebar-selected-fg'
                : 'text-fg-dim hover:bg-raised/30 hover:text-fg-soft'
            }`}
          >
            <BookUser className="w-4 h-4 shrink-0" />
            <span className="truncate">{t('directory')}</span>
          </button>
          <button
            type="button"
            onClick={onOpenLater}
            aria-pressed={laterActive}
            data-qa="later-open"
            className={`w-full px-3 py-1.5 mb-2 -mt-1.5 flex items-center gap-2 text-sm transition cursor-pointer ${
              laterActive
                ? 'bg-sidebar-selected text-sidebar-selected-fg'
                : 'text-fg-dim hover:bg-raised/30 hover:text-fg-soft'
            }`}
          >
            <Bookmark className="w-4 h-4 shrink-0" />
            <span className="truncate">{t('later')}</span>
            {laterCount > 0 && (
              <span
                className="ml-auto text-xs px-1.5 rounded-full bg-raised text-fg-soft"
                data-qa="later-count"
              >
                {laterCount > 99 ? '99+' : laterCount}
              </span>
            )}
          </button>
          {sections.map((section, index) => (
            <SidebarCustomSection
              key={section.id}
              id={section.id}
              name={section.name}
              collapsed={section.collapsed}
              onToggle={() => sidebar.updateSection.mutate({ id: section.id, collapsed: !section.collapsed })}
              onRename={(name) => sidebar.updateSection.mutate({ id: section.id, name })}
              onDelete={() => sidebar.deleteSection.mutate(section.id)}
              onMoveUp={index > 0 ? () => reorder(index, index - 1) : undefined}
              onMoveDown={index < sections.length - 1 ? () => reorder(index, index + 1) : undefined}
              onDropChannel={(channelId) => moveChannel(channelId, section.id)}
            >
              {channels.filter((ch) => placement.get(ch.id) === section.id).map(renderChannel)}
            </SidebarCustomSection>
          ))}

          <div
            className={sections.length > 0 ? 'mt-4' : ''}
            {...acceptsChannelDrop((id) => moveChannel(id, null))}
          >
            <SidebarSectionHeader
              section="channels"
              label={t('channels')}
              collapsed={collapsed.channels}
              onToggle={toggleSection}
              action={
                creatableKinds.length > 0
                  ? { label: t('createChannel'), onClick: () => setShowNewChannel(true) }
                  : undefined
              }
            />
            {!collapsed.channels && channels.filter((ch) => !placement.has(ch.id)).map(renderChannel)}
          </div>
          {!collapsed.channels && currentUserRole !== 'guest' && (
            <button
              onClick={() => setShowBrowseChannels(true)}
              data-qa="browse-channels-open"
              className="w-full px-3 py-1.5 flex items-center gap-2 text-sm text-muted hover:bg-raised/30 hover:text-fg-soft transition cursor-pointer"
            >
              <Compass className="w-4 h-4 shrink-0" />
              <span className="truncate">{t('browseChannels')}</span>
            </button>
          )}
          {!collapsed.channels &&
            (creatingSection ? (
              <div className="px-3 py-1">
                <SectionNameInput
                  label={t('newSectionName')}
                  onSubmit={(name) => {
                    setCreatingSection(false);
                    sidebar.createSection.mutate(name);
                  }}
                  onCancel={() => setCreatingSection(false)}
                />
              </div>
            ) : (
              <button
                onClick={() => setCreatingSection(true)}
                data-qa="sidebar-section-create"
                className="w-full px-3 py-1.5 flex items-center gap-2 text-sm text-muted hover:bg-raised/30 hover:text-fg-soft transition cursor-pointer"
              >
                <FolderPlus className="w-4 h-4 shrink-0" />
                <span className="truncate">{t('createSection')}</span>
              </button>
            ))}

          <SidebarSectionHeader
            section="dms"
            label={t('directMessages')}
            collapsed={collapsed.dms}
            onToggle={toggleSection}
            action={{ label: t('newDirectMessage'), onClick: () => setShowDmPicker(true) }}
            className="mt-4"
          />
          {collapsed.dms ? null : conversations.length === 0 ? (
            <div className="px-3 py-1.5 text-xs text-muted">{t('noConversations')}</div>
          ) : (
            conversations.map((conv) => (
              <ConversationRow
                key={conv.id}
                conversation={conv}
                currentUserId={currentUserId}
                isActive={currentConversationId === conv.id}
                isUnread={unreadConversations.has(conv.id)}
                onSelect={onOpenConversation}
              />
            ))
          )}

          {workspaceMembers.length > 0 && (
            <>
              <SidebarSectionHeader
                section="people"
                label={t('people')}
                collapsed={collapsed.people}
                onToggle={toggleSection}
                className="mt-4"
              />
              {collapsed.people ? null : otherMembers.length === 0 ? (
                <div className="px-3 py-1.5 text-xs text-muted" data-qa="sidebar-people-empty">
                  {t('justYou')}
                  {canInvite && (
                    <>
                      {' '}
                      <button
                        type="button"
                        onClick={onInvite}
                        data-qa="sidebar-people-invite"
                        className="text-accent hover:underline cursor-pointer"
                      >
                        {t('invitePeople')}
                      </button>
                    </>
                  )}
                </div>
              ) : (
                otherMembers.map((m) => (
                  <MemberRow key={m.user_id} userId={m.user_id} onOpenDm={(id) => void onOpenWith([id])} />
                ))
              )}
            </>
          )}
        </div>

        <YouMenu
          user={
            user && {
              ...user,
              display_name: self?.display_name || user.display_name,
              avatar_url: self ? self.avatar_url : user.avatar_url,
            }
          }
          statusEmoji={self?.status_emoji}
          statusText={self?.status_text}
          unreadNotifCount={unreadNotifCount}
          onOpenProfile={onOpenProfile}
          onOpenPreferences={onOpenPreferences}
          onOpenDrafts={onOpenDrafts}
          onOpenLater={onOpenLater}
          onOpenNotifications={onOpenNotifications}
          onLogout={onLogout}
        />
      </div>

      {showDmPicker && (
        <NewDmModal
          members={workspaceMembers}
          currentUserId={currentUserId}
          onStart={(people) => void onOpenWith(people)}
          onClose={() => setShowDmPicker(false)}
        />
      )}

      {showNewChannel && (
        <CreateChannelModal
          kinds={creatableKinds}
          channels={channels}
          onCreate={onCreateChannel}
          onClose={() => setShowNewChannel(false)}
        />
      )}

      {showBrowseChannels && currentWorkspace && (
        <BrowseChannelsModal
          workspaceId={currentWorkspace.id}
          instanceUrl={currentWorkspace.instanceUrl}
          currentUserId={currentUserId}
          onClose={() => setShowBrowseChannels(false)}
          onOpenChannel={(channelId) => navigate(`/app/${currentWorkspace.id}/${channelId}`)}
          onCreateChannel={
            creatableKinds.length > 0
              ? () => {
                  setShowBrowseChannels(false);
                  setShowNewChannel(true);
                }
              : undefined
          }
        />
      )}
    </>
  );
}
