import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import type { ReactNode } from 'react';
import { renderHook, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import i18n from '@/lib/i18n';
import {
  useColumnActions,
  useCommentActions,
  useItemActions,
  useRenameList,
  useViewActions,
} from './useLists';

const { typed, toastError } = vi.hoisted(() => ({ typed: vi.fn(), toastError: vi.fn() }));

vi.mock('@/shared/hooks/useCurrentApi', () => ({ getApiForInstance: () => ({ typed }) }));
vi.mock('@/shared/components/Toast', () => ({
  toast: { error: toastError, success: vi.fn(), info: vi.fn() },
}));
vi.mock('@/features/channel/context', () => ({ fromChannelContext: vi.fn() }));
vi.mock('@/lib/logger', () => ({ logger: { error: vi.fn() } }));

const HOSTILE = '<img src=x onerror="alert(1)"> {{name}}';

const wrapper = ({ children }: { children: ReactNode }) => (
  <QueryClientProvider client={new QueryClient({ defaultOptions: { mutations: { retry: false } } })}>
    {children}
  </QueryClientProvider>
);

const failures = {
  list: () => renderHook(() => useRenameList('l-1'), { wrapper }).result.current.mutate('New'),
  column: () =>
    renderHook(() => useColumnActions('l-1'), { wrapper }).result.current.setHidden.mutate({
      columnId: 'c-1',
      hidden: true,
    }),
  cell: () =>
    renderHook(() => useItemActions('l-1'), { wrapper }).result.current.update.mutate({
      itemId: 'i-1',
      values: { 'c-1': 'x' },
    }),
  newItem: () => renderHook(() => useItemActions('l-1'), { wrapper }).result.current.create.mutate({}),
  removeItem: () => renderHook(() => useItemActions('l-1'), { wrapper }).result.current.remove.mutate('i-1'),
  moveItem: () =>
    renderHook(() => useItemActions('l-1'), { wrapper }).result.current.move.mutate({
      itemId: 'i-1',
      afterId: null,
    }),
  comment: () => renderHook(() => useCommentActions('i-1'), { wrapper }).result.current.add.mutate('hi'),
  newView: () =>
    renderHook(() => useViewActions('l-1'), { wrapper }).result.current.create.mutate({
      name: 'V',
      kind: 'table',
    }),
  view: () =>
    renderHook(() => useViewActions('l-1'), { wrapper }).result.current.update.mutate({
      viewId: 'v-1',
      body: { name: 'V' },
    }),
};

describe.each([
  [
    'en',
    {
      list: "Couldn't change the list",
      column: "Couldn't change that column",
      cell: "Couldn't save that cell",
      newItem: "Couldn't change that item",
      removeItem: "Couldn't change that item",
      moveItem: "Couldn't change that item",
      comment: "Couldn't save the comment",
      newView: "Couldn't change that view",
      view: "Couldn't change that view",
    },
  ],
  [
    'ja',
    {
      list: 'リストを変更できませんでした',
      column: '列を変更できませんでした',
      cell: 'セルを保存できませんでした',
      newItem: 'アイテムを変更できませんでした',
      removeItem: 'アイテムを変更できませんでした',
      moveItem: 'アイテムを変更できませんでした',
      comment: 'コメントを保存できませんでした',
      newView: 'ビューを変更できませんでした',
      view: 'ビューを変更できませんでした',
    },
  ],
] as const)('a list change that fails (%s)', (language, expected) => {
  beforeEach(async () => {
    typed.mockReset();
    toastError.mockReset();
    await i18n.changeLanguage(language);
  });

  afterEach(async () => {
    await i18n.changeLanguage('en');
  });

  it.each(Object.keys(failures) as Array<keyof typeof failures>)(
    'says what failed when %s fails with no reason',
    async (which) => {
      typed.mockRejectedValue(new Error(''));
      failures[which]();
      await waitFor(() => expect(toastError).toHaveBeenCalledWith(expected[which]));
    },
  );

  it.each(Object.keys(failures) as Array<keyof typeof failures>)(
    'passes the reason from the server on as it is when %s fails',
    async (which) => {
      typed.mockRejectedValue(new Error(HOSTILE));
      failures[which]();
      await waitFor(() => expect(toastError).toHaveBeenCalledWith(HOSTILE));
    },
  );
});
