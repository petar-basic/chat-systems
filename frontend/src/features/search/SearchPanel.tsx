import { useState, useCallback, useRef, useEffect, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Trans } from '@/shared/components/Trans/Trans';
import { Spinner } from '@/shared/components/Spinner/Spinner';
import { PanelHeader } from '@/shared/components/PanelHeader/PanelHeader';
import { toUserMessage } from '@/lib/errors';
import { getApiForInstance } from '@/shared/hooks/useCurrentApi';
import { useUserCache } from '@/stores/users';
import { useWorkspaceStore } from '@/stores/workspace';
import type { WorkspaceMember } from '@/stores/workspace';
import type { components } from '@/api/schema';
import { SearchFilterBar } from '@/features/search/SearchFilterBar';
import {
  extractFilters,
  forTab,
  hasFilters,
  searchParams,
  type FilterContext,
  type SearchFilters,
  type SearchTab,
} from '@/features/search/searchFilters';
import { FileHit, type FileSearchHit } from '@/features/search/FileHit';
import { RECENT_ITEM, RecentSearches } from '@/features/search/RecentSearches';
import {
  filtersOf,
  useRecentSearchActions,
  useRecentSearches,
  type RecentSearch,
} from '@/features/search/useRecentSearches';
import { ImageGallery, useConversations } from '@/features/messaging';
import { isRenderableImage } from '@/lib/fileKinds';
import { X, Search } from 'lucide-react';
import { IconButton } from '@/shared/components/IconButton/IconButton';
import { displayNameOf } from '@/lib/userHelpers';
import { Avatar } from '@/shared/components/Avatar/Avatar';
import { useEscapeToClose } from '@/shared/hooks/useEscapeToClose';
import { useWorkspaceChannels } from '@/features/workspace';
import { toPlainText } from '@/lib/plainText';
import { wordRanges } from '@/lib/fold';
import { formatDateTime } from '@/lib/datetime';
import { TextInput } from '@/shared/components/Form/TextInput';
import { Button } from '@/shared/components/Button/Button';

type SearchHit = components['schemas']['SearchHit'];

interface Props {
  members: WorkspaceMember[];
  onClose: () => void;
  onOpenMessage?: (messageId: string) => void;
}

const TABS: SearchTab[] = ['messages', 'files'];

const LIMIT = 20;

function Highlighted({ text, query }: { text: string; query: string }) {
  const ranges = wordRanges(text, query);
  if (ranges.length === 0) return <>{text}</>;
  const parts: ReactNode[] = [];
  let at = 0;
  for (const [start, end] of ranges) {
    parts.push(text.slice(at, start));
    parts.push(
      <mark key={start} className="bg-warning/25 text-fg rounded-sm" data-qa="search-result-match">
        {text.slice(start, end)}
      </mark>,
    );
    at = end;
  }
  parts.push(text.slice(at));
  return <>{parts}</>;
}

function Hit({
  userId,
  content,
  query,
  createdAt,
  context,
  onClick,
  qa,
}: {
  userId: string;
  content: string;
  query: string;
  createdAt: string;
  context?: string;
  onClick?: () => void;
  qa: string;
}) {
  const { getUser } = useUserCache();
  const sender = getUser(userId);
  const displayName = displayNameOf(sender?.display_name);

  return (
    <button
      type="button"
      onClick={onClick}
      data-qa={qa}
      className="w-full text-left px-3 py-2.5 hover:bg-raised/30 rounded-lg transition disabled:cursor-default"
      disabled={!onClick}
    >
      <div className="flex items-center gap-2 mb-0.5 min-w-0">
        <Avatar userId={userId} name={displayName} avatarUrl={sender?.avatar_url} size="xs" />
        <span className="max-w-[60%] shrink-0 truncate text-sm font-semibold text-fg-soft">
          {displayName}
        </span>
        {context && (
          <span className="min-w-0 text-xs text-accent truncate" data-qa="search-result-context">
            {context}
          </span>
        )}
        <span className="text-xs text-muted shrink-0">{formatDateTime(createdAt)}</span>
      </div>
      <p className="text-sm text-muted line-clamp-2">
        <Highlighted text={toPlainText(content)} query={query} />
      </p>
    </button>
  );
}

export default function SearchPanel({ members, onClose, onOpenMessage }: Props) {
  const { t } = useTranslation('search');
  useEscapeToClose(onClose);
  const [query, setQuery] = useState('');
  const [filters, setFilters] = useState<SearchFilters>({});
  const [tab, setTab] = useState<SearchTab>('messages');
  const [results, setResults] = useState<SearchHit[]>([]);
  const [files, setFiles] = useState<FileSearchHit[]>([]);
  const [viewing, setViewing] = useState<number | null>(null);
  const [loading, setLoading] = useState(false);
  const [more, setMore] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [searched, setSearched] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const workspaceId = useWorkspaceStore((s) => s.currentWorkspace?.id);
  const instanceUrl = useWorkspaceStore((s) => s.currentWorkspace?.instanceUrl);
  const currentUserId = useWorkspaceStore((s) => s.currentUserId);
  const { data: channels = [] } = useWorkspaceChannels(workspaceId ?? null, instanceUrl);
  const { data: conversations = [] } = useConversations(workspaceId ?? null, instanceUrl);
  const [today] = useState(() => new Date());
  const context: FilterContext = { members, channels, conversations, currentUserId, today };
  const conversationIds = new Set(conversations.map((c) => c.id));
  const { data: recent = [] } = useRecentSearches(workspaceId, instanceUrl);
  const kept = useRecentSearchActions(workspaceId, instanceUrl);
  const inputRef = useRef<HTMLInputElement>(null);
  const recentRef = useRef<HTMLDivElement>(null);
  const debounceRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const requestRef = useRef(0);

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  const doSearch = useCallback(
    async (q: string, all: SearchFilters, on: SearchTab, offset = 0) => {
      const request = ++requestRef.current;
      const active = forTab(all, on);
      const setBusy = offset > 0 ? setLoadingMore : setLoading;
      if ((!q.trim() && !hasFilters(active)) || !workspaceId) {
        setResults([]);
        setFiles([]);
        setMore(false);
        setSearched(false);
        setError(null);
        setLoading(false);
        setLoadingMore(false);
        return;
      }
      setBusy(true);
      setSearched(true);
      setError(null);
      const params = {
        q: q.trim(),
        workspace_id: workspaceId,
        limit: LIMIT,
        offset,
        ...searchParams(active),
      };
      const api = getApiForInstance(instanceUrl);
      try {
        if (on === 'files') {
          const res = await api.typed((c) => c.GET('/search/files', { params: { query: params } }));
          if (request !== requestRef.current) return;
          setFiles((shown) => (offset > 0 ? [...shown, ...res.data] : res.data));
          setMore(res.data.length === LIMIT);
        } else {
          const res = await api.typed((c) => c.GET('/search', { params: { query: params } }));
          if (request !== requestRef.current) return;
          setResults((shown) => (offset > 0 ? [...shown, ...res.data] : res.data));
          setMore(res.data.length === LIMIT);
        }
      } catch (err: unknown) {
        if (request !== requestRef.current) return;
        if (offset === 0) {
          setResults([]);
          setFiles([]);
        }
        setMore(false);
        setError(toUserMessage(err, t('panel.failed')));
      } finally {
        if (request === requestRef.current) setBusy(false);
      }
    },
    [workspaceId, instanceUrl, t],
  );

  const search = (text: string, active: SearchFilters, delay: number, on: SearchTab = tab) => {
    if (debounceRef.current) clearTimeout(debounceRef.current);
    debounceRef.current = setTimeout(() => void doSearch(text, active, on), delay);
  };

  const apply = (text: string, final: boolean) => {
    const extracted = extractFilters(text, context, final);
    const nextText = extracted?.text ?? text;
    const nextFilters = extracted ? { ...filters, ...extracted.filters } : filters;
    const nextTab = extracted?.filters.kind ? 'files' : tab;
    setQuery(nextText);
    if (extracted) setFilters(nextFilters);
    setTab(nextTab);
    search(nextText, nextFilters, final || extracted ? 0 : 400, nextTab);
    if (final) kept.record({ query: nextText.trim(), tab: nextTab, filters: nextFilters });
  };

  const pick = (chosen: RecentSearch) => {
    const chosenFilters = filtersOf(chosen);
    setQuery(chosen.query);
    setFilters(chosenFilters);
    setTab(chosen.tab);
    search(chosen.query, chosenFilters, 0, chosen.tab);
    kept.record({ query: chosen.query, tab: chosen.tab, filters: chosenFilters });
    inputRef.current?.focus();
  };

  const keepThis = () => kept.record({ query: query.trim(), tab, filters });

  const changeFilters = (next: SearchFilters) => {
    setFilters(next);
    search(query, next, 0);
  };

  const changeTab = (next: SearchTab) => {
    setTab(next);
    search(query, filters, 0, next);
  };

  const filtered = hasFilters(forTab(filters, tab));
  const showRecent = !query.trim() && !filtered && recent.length > 0;
  const count = tab === 'files' ? files.length : results.length;
  const showMore = () => void doSearch(query, filters, tab, count);
  const images = files.filter((file) => isRenderableImage(file.mime_type));
  const placeOf = (channelName: string | null | undefined) =>
    channelName ? `#${channelName}` : t('panel.directMessage');
  const openMessage = onOpenMessage
    ? (messageId: string) => {
        keepThis();
        onOpenMessage(messageId);
      }
    : undefined;
  const openFile = (file: FileSearchHit) => {
    if (isRenderableImage(file.mime_type))
      return () => {
        keepThis();
        setViewing(images.indexOf(file));
      };
    return openMessage ? () => openMessage(file.message_id) : undefined;
  };

  return (
    <div className="w-full lg:w-80 max-lg:fixed max-lg:inset-0 max-lg:z-40 max-lg:pt-safe flex flex-col lg:border-l border-line/50 bg-app lg:bg-app/80">
      <PanelHeader
        title={t('panel.title')}
        icon={<Search className="h-4 w-4 text-muted" />}
        onClose={onClose}
      />

      <div className="px-3 py-3 border-b border-line/30 space-y-2">
        <div className="flex gap-1" role="tablist">
          {TABS.map((each) => (
            <button
              key={each}
              type="button"
              role="tab"
              aria-selected={tab === each}
              data-qa={`search-tab-${each}`}
              onClick={() => changeTab(each)}
              className={`rounded-full px-2.5 py-1 text-xs transition ${
                tab === each ? 'bg-purple-600 text-white' : 'text-fg-dim hover:bg-raised'
              }`}
            >
              {t(`panel.tabs.${each}`)}
            </button>
          ))}
        </div>
        <TextInput
          label={t(`panel.label.${tab}`)}
          labelHidden
          ref={inputRef}
          value={query}
          onChange={(e) => apply(e.target.value, false)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') apply(query, true);
            if (e.key === 'ArrowDown' && showRecent) {
              e.preventDefault();
              recentRef.current?.querySelector<HTMLButtonElement>(RECENT_ITEM)?.focus();
            }
          }}
          placeholder={t(`panel.placeholder.${tab}`)}
          data-tooltip={t(`panel.hint.${tab}`)}
          leading={<Search className="w-4 h-4" />}
          trailing={
            query && (
              <IconButton
                label={t('panel.clear')}
                icon={<X className="w-3.5 h-3.5" />}
                onClick={() => {
                  setQuery('');
                  search('', filters, 0);
                }}
              />
            )
          }
        />
        <SearchFilterBar filters={filters} onChange={changeFilters} context={context} tab={tab} />
      </div>

      {searched && !loading && !error && (
        <div
          className="flex items-center justify-between px-4 pt-2 text-xs text-muted"
          data-qa="search-summary"
        >
          <span>{more ? t('panel.resultsMore', { count }) : t('panel.results', { count })}</span>
          {filtered && (
            <button
              type="button"
              onClick={() => changeFilters({})}
              data-qa="search-clear-filters"
              className="text-accent hover:text-accent-soft cursor-pointer"
            >
              {t('panel.clearFilters')}
            </button>
          )}
        </div>
      )}

      <div className="flex-1 overflow-y-auto px-2 py-2">
        {loading ? (
          <div className="flex justify-center py-8">
            <Spinner className="text-accent" />
          </div>
        ) : error ? (
          <div className="text-center py-8 text-danger text-sm" data-qa="search-error">
            {error}
          </div>
        ) : searched && count === 0 ? (
          <div className="text-center py-8 text-muted text-sm">
            {query.trim()
              ? t(filtered ? `panel.noneForFiltered.${tab}` : `panel.noneFor.${tab}`, { query: query.trim() })
              : t(`panel.noneFiltered.${tab}`)}
          </div>
        ) : tab === 'files' && files.length > 0 ? (
          <div className="space-y-1" data-qa="file-results">
            {files.map((file) => (
              <FileHit
                key={file.id}
                hit={file}
                query={query}
                context={placeOf(file.channel_name)}
                onOpen={openFile(file)}
              />
            ))}
            {more && (
              <Button
                variant="ghost"
                size="sm"
                fullWidth
                loading={loadingMore}
                onClick={showMore}
                data-qa="search-show-more"
              >
                {t('panel.showMore')}
              </Button>
            )}
          </div>
        ) : tab === 'messages' && results.length > 0 ? (
          <div className="space-y-1">
            {results.map((msg) => {
              const conversation = conversationIds.has(msg.channel_id);
              return (
                <Hit
                  key={msg.id}
                  qa={conversation ? 'search-result-conversation' : 'search-result'}
                  userId={msg.user_id}
                  content={msg.content}
                  query={query}
                  createdAt={msg.created_at}
                  context={placeOf(msg.channel_name)}
                  onClick={openMessage ? () => openMessage(msg.id) : undefined}
                />
              );
            })}
            {more && (
              <Button
                variant="ghost"
                size="sm"
                fullWidth
                loading={loadingMore}
                onClick={showMore}
                data-qa="search-show-more"
              >
                {t('panel.showMore')}
              </Button>
            )}
          </div>
        ) : showRecent ? (
          <div ref={recentRef}>
            <RecentSearches
              searches={recent}
              context={context}
              onPick={pick}
              onForget={(chosen) => kept.forget(chosen.id)}
              onClear={kept.clear}
              onLeave={() => inputRef.current?.focus()}
            />
          </div>
        ) : (
          <div className="px-4 py-8 text-center text-sm text-muted space-y-1">
            <p>{t(`panel.empty.${tab}`)}</p>
            <p className="text-xs text-subtle">
              <Trans t={t} i18nKey={`panel.tip.${tab}`} components={{ code: <code /> }} />
            </p>
          </div>
        )}
      </div>

      {viewing !== null && (
        <ImageGallery
          items={images.map((image) => ({
            attachment: image,
            userId: image.user_id,
            createdAt: image.created_at,
          }))}
          index={viewing}
          onIndexChange={setViewing}
          onClose={() => setViewing(null)}
        />
      )}
    </div>
  );
}
