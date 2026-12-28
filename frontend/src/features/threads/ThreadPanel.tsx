import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Spinner } from '@/shared/components/Spinner/Spinner';
import { PanelHeader } from '@/shared/components/PanelHeader/PanelHeader';
import { MessageSquare, Trash2 } from 'lucide-react';
import { useUserCache } from '@/stores/users';
import { useWorkspaceStore } from '@/stores/workspace';
import type { Message, WorkspaceMember, Channel } from '@/stores/workspace';
import { GifMessage, type Gif } from '@/features/gifs';
import { displayNameOf } from '@/lib/userHelpers';
import { Avatar } from '@/shared/components/Avatar/Avatar';
import {
  useFollowThread,
  useLiveMessage,
  useThreadMessages,
  useSendThreadReply,
  useThreadReplyActions,
  useThreadState,
} from '@/features/threads/hooks/useThreads';
import { Button } from '@/shared/components/Button/Button';
import { Checkbox } from '@/shared/components/Form/Checkbox';
import {
  RichTextDisplay,
  MessageInput,
  MessageItem,
  isGrouped,
  asAttachments,
  useComposerAttachments,
  GalleryProvider,
  CommandAnswer,
  useSlashCommand,
} from '@/features/messaging';
import { useChannelModeration, useChannelPreview } from '@/features/channel/data';
import { useQueryClient } from '@tanstack/react-query';
import { useUnsent, withUnsent } from '@/stores/unsent';
import { discardUnsent } from '@/lib/unsent';
import { draftKeyOf } from '@/stores/drafts';
import { isClosedThread } from './closedThread';
import { formatTime } from '@/lib/datetime';
import { useWindowInUse } from '@/lib/readOnScreen';

interface Props {
  parentMessage: Message;
  replyId?: string;
  members?: WorkspaceMember[];
  channels?: Channel[];
  variant?: 'side' | 'huddle';
  inChannel?: boolean;
  onClose: () => void;
}

const FRAMES = {
  side: 'w-full lg:w-80 max-lg:fixed max-lg:inset-0 max-lg:z-40 max-lg:pt-safe flex flex-col lg:border-l border-line/50 bg-app lg:bg-app/80',
  huddle:
    'w-full sm:w-80 h-full min-h-0 flex flex-col border border-line/50 rounded-xl bg-app overflow-hidden',
};

export default function ThreadPanel({
  parentMessage: opened,
  replyId,
  members,
  channels,
  variant = 'side',
  inChannel = true,
  onClose,
}: Props) {
  const { t } = useTranslation(['threads', 'messages']);
  const parentMessage = useLiveMessage(opened);
  const {
    data: loaded = [],
    isLoading: loading,
    hasNextPage,
    fetchNextPage,
    isFetchingNextPage,
  } = useThreadMessages(parentMessage.id);
  const unsent = useUnsent(parentMessage.id);
  const replies = useMemo(() => withUnsent(loaded, unsent), [loaded, unsent]);
  const queryClient = useQueryClient();
  const [alsoToChannel, setAlsoToChannel] = useState(false);
  const currentUserId = useWorkspaceStore((s) => s.currentUserId) ?? '';
  const sendReply = useSendThreadReply(parentMessage.id, parentMessage.channel_id, currentUserId);
  const currentWorkspace = useWorkspaceStore((s) => s.currentWorkspace);
  const { toggleReaction, edit, remove, togglePin } = useThreadReplyActions(parentMessage.id, currentUserId);
  const endRef = useRef<HTMLDivElement>(null);
  const repliesRef = useRef<HTMLDivElement>(null);
  const landedOn = useRef<string | null>(null);
  const { data: threadState, refetch: markRead } = useThreadState(parentMessage.id);
  const currentChannel = useWorkspaceStore((s) => s.currentChannel);
  const known =
    channels?.find((ch) => ch.id === parentMessage.channel_id) ??
    (currentChannel?.id === parentMessage.channel_id ? currentChannel : undefined);
  const { data: fetched } = useChannelPreview(known || !inChannel ? undefined : parentMessage.channel_id);
  const channel = known ?? fetched;
  const isConversation = channel?.channel_type === 'dm' || channel?.channel_type === 'group_dm';
  const { canBroadcast, members: channelMembers } = useChannelModeration(
    inChannel ? parentMessage.channel_id : null,
    channel?.settings,
  );
  const follow = useFollowThread(parentMessage.id);
  const seenNewest = useRef<string | undefined | null>(null);
  const scrolledTo = useRef<string | undefined | null>(null);
  const keptFromBottom = useRef<number | null>(null);
  const newestId = replies.at(-1)?.id;
  const oldestId = replies[0]?.id;

  const inUse = useWindowInUse();
  useEffect(() => {
    if (loading) return;
    if (seenNewest.current === null) {
      seenNewest.current = newestId;
      return;
    }
    if (!inUse || newestId === seenNewest.current) return;
    seenNewest.current = newestId;
    void markRead();
  }, [loading, newestId, markRead, inUse]);

  useEffect(() => {
    if (loading) return;
    if (replyId && landedOn.current !== replyId) {
      const reply = repliesRef.current?.querySelector(`[data-message-id="${replyId}"]`);
      if (reply) {
        landedOn.current = replyId;
        scrolledTo.current = newestId;
        reply.scrollIntoView({ block: 'center' });
        return;
      }
      if (hasNextPage) {
        if (!isFetchingNextPage) void fetchNextPage();
        return;
      }
      landedOn.current = replyId;
    }
    if (scrolledTo.current === newestId) return;
    scrolledTo.current = newestId;
    endRef.current?.scrollIntoView({ behavior: 'smooth' });
  }, [loading, replies, replyId, newestId, hasNextPage, isFetchingNextPage, fetchNextPage]);

  useLayoutEffect(() => {
    const box = repliesRef.current;
    if (!box || keptFromBottom.current === null) return;
    box.scrollTop = box.scrollHeight - keptFromBottom.current;
    keptFromBottom.current = null;
  }, [oldestId]);

  const showEarlier = () => {
    const box = repliesRef.current;
    keptFromBottom.current = box ? box.scrollHeight - box.scrollTop : null;
    void fetchNextPage();
  };

  const attachments = useComposerAttachments({
    workspaceId: currentWorkspace?.id,
    instanceUrl: currentWorkspace?.instanceUrl,
    resetKey: parentMessage.id,
  });
  const command = useSlashCommand(parentMessage.channel_id, parentMessage.id, currentWorkspace?.instanceUrl);
  const handleSend = async (content: string, gif?: Gif) => {
    if (!gif && inChannel && (await command.run(content))) return;
    sendReply.mutate({
      content,
      id: crypto.randomUUID(),
      attachments: gif ? [] : asAttachments(attachments.take()),
      gif,
      alsoToChannel,
    });
    setAlsoToChannel(false);
  };
  const replyCount = hasNextPage ? parentMessage.reply_count : loaded.filter((r) => !r.failed).length;
  const retry = (reply: Message) =>
    sendReply.mutate({
      content: reply.content,
      id: reply.id,
      attachments: reply.metadata?.attachments ?? [],
      gif: reply.metadata?.gif,
      alsoToChannel: !!reply.metadata?.also_in_channel,
    });
  const discard = (reply: Message) =>
    discardUnsent(
      queryClient,
      reply,
      draftKeyOf({ channelId: parentMessage.channel_id, threadParentId: parentMessage.id }),
    );

  const { getUser } = useUserCache();
  const parentSender = getUser(parentMessage.user_id);
  const parentName = displayNameOf(parentSender?.display_name);
  const threadMessages = useMemo(() => [parentMessage, ...replies], [parentMessage, replies]);

  return (
    <GalleryProvider messages={threadMessages}>
      <div className={FRAMES[variant]} data-qa="thread-panel" data-message-pane>
        <PanelHeader
          title={t('panel.title')}
          icon={<MessageSquare className="h-4 w-4 text-muted" />}
          actions={
            threadState && (
              <Button
                variant="ghost"
                size="sm"
                onClick={() => follow.mutate(!threadState.following)}
                disabled={follow.isPending}
                aria-pressed={threadState.following}
                data-qa="thread-follow"
              >
                {threadState.following ? t('panel.unfollow') : t('panel.follow')}
              </Button>
            )
          }
          onClose={onClose}
        />

        <div className="px-4 py-3 border-b border-line/30">
          <div className="flex items-start gap-2.5">
            <Avatar userId={parentMessage.user_id} name={parentName} avatarUrl={parentSender?.avatar_url} />
            <div className="flex-1 min-w-0">
              <div className="flex items-baseline gap-2">
                <span className="text-sm font-semibold text-fg-soft">{parentName}</span>
                <span className="text-xs text-muted">{formatTime(parentMessage.created_at)}</span>
              </div>
              {parentMessage.deleted_at ? (
                <p
                  className="text-sm text-muted italic flex items-center gap-1.5"
                  data-qa="thread-parent-deleted"
                >
                  <Trash2 className="w-3.5 h-3.5" />
                  {t('item.deleted', { ns: 'messages' })}
                </p>
              ) : (
                <>
                  <RichTextDisplay
                    content={parentMessage.content}
                    attachments={parentMessage.metadata?.attachments}
                  />
                  {parentMessage.metadata?.gif && <GifMessage gif={parentMessage.metadata.gif} />}
                </>
              )}
            </div>
          </div>
          <div className="mt-2 text-xs text-muted" data-qa="thread-reply-count">
            {t('item.replies', { ns: 'messages', count: replyCount })}
          </div>
        </div>

        <div ref={repliesRef} className="flex-1 overflow-y-auto px-4 py-2">
          {loading ? (
            <div className="flex justify-center py-4">
              <Spinner className="text-accent" />
            </div>
          ) : replies.length === 0 ? (
            <div className="text-center py-8 text-muted text-sm">{t('panel.empty')}</div>
          ) : (
            <>
              {hasNextPage && (
                <div className="flex justify-center py-2">
                  <Button
                    variant="ghost"
                    size="sm"
                    loading={isFetchingNextPage}
                    onClick={showEarlier}
                    data-qa="thread-show-earlier"
                  >
                    {t('panel.earlier')}
                  </Button>
                </div>
              )}
              {replies.map((r, i) => {
                const sender = getUser(r.user_id);
                return (
                  <MessageItem
                    key={r.id}
                    message={r}
                    grouped={isGrouped(replies[i - 1], r)}
                    dataQa="thread-reply"
                    isHighlighted={r.id === replyId}
                    currentUserId={currentUserId}
                    senderName={displayNameOf(sender?.display_name)}
                    senderAvatarUrl={sender?.avatar_url}
                    senderIsApp={sender?.is_bot}
                    members={members}
                    channels={channels}
                    onToggleReaction={toggleReaction}
                    onTogglePin={inChannel ? togglePin : undefined}
                    onEdit={edit}
                    onDelete={remove}
                    onRetry={retry}
                    onDiscard={discard}
                  />
                );
              })}
            </>
          )}
          <div ref={endRef} />
        </div>

        <div className="border-t border-line/50">
          {channel?.is_archived ? (
            <p data-qa="thread-archived" className="px-4 py-3 text-sm text-muted">
              {t('panel.archived', { name: channel.name })}
            </p>
          ) : isClosedThread(parentMessage, loaded, loading) ? (
            <p data-qa="thread-closed" className="px-4 py-3 text-sm text-muted">
              {t('panel.deleted')}
            </p>
          ) : (
            <>
              {inChannel ? (
                <Checkbox
                  label={
                    channel && !isConversation
                      ? t('view.alsoToChannel', { name: channel.name })
                      : t('view.alsoToConversation')
                  }
                  checked={alsoToChannel}
                  onChange={setAlsoToChannel}
                  dataQa="thread-also-to-channel"
                  className="px-4 pt-3 pb-2"
                />
              ) : (
                <p data-qa="thread-huddle-only" className="px-4 pt-3 pb-2 text-xs text-muted">
                  {t('panel.huddleOnly')}
                </p>
              )}
              <CommandAnswer text={command.answer} pending={command.pending} onDismiss={command.dismiss} />
              <MessageInput
                key={`thread:${parentMessage.id}`}
                channelName=""
                placeholder={t('view.reply')}
                autoFocus
                members={members}
                channels={channels}
                canBroadcast={canBroadcast}
                channelMemberCount={channelMembers.length}
                draftKey={draftKeyOf({
                  channelId: parentMessage.channel_id,
                  threadParentId: parentMessage.id,
                })}
                draftPlace={
                  currentWorkspace && inChannel
                    ? {
                        instanceUrl: currentWorkspace.instanceUrl,
                        workspaceId: currentWorkspace.id,
                        channelId: parentMessage.channel_id,
                        threadParentId: parentMessage.id,
                      }
                    : undefined
                }
                slashCommands={inChannel}
                gifs
                onSend={handleSend}
                attachments={attachments}
                workspaceId={currentWorkspace?.id}
                instanceUrl={currentWorkspace?.instanceUrl}
                scheduleTarget={
                  inChannel
                    ? {
                        channelId: parentMessage.channel_id,
                        threadParentId: parentMessage.id,
                        alsoToChannel,
                      }
                    : undefined
                }
                onScheduled={() => setAlsoToChannel(false)}
                pollTarget={
                  inChannel
                    ? {
                        channelId: parentMessage.channel_id,
                        threadParentId: parentMessage.id,
                        instanceUrl: currentWorkspace?.instanceUrl,
                      }
                    : undefined
                }
              />
            </>
          )}
        </div>
      </div>
    </GalleryProvider>
  );
}
