import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import type { ReactNode } from 'react';
import { renderHook, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import i18n from '@/lib/i18n';
import { useWorkspaceStore, type Workspace } from '@/stores/workspace';
import { useUpdateCalendar } from './useCalendars';

const HOSTILE = '<img src=x onerror="alert(1)"> {{name}}';

const { typed, toastError } = vi.hoisted(() => ({ typed: vi.fn(), toastError: vi.fn() }));

vi.mock('@/shared/hooks/useCurrentApi', () => ({
  useCurrentApi: () => ({ typed }),
}));
vi.mock('@/shared/components/Toast', () => ({ toast: { error: toastError } }));
vi.mock('@/lib/logger', () => ({ logger: { error: vi.fn() } }));

const wrapper = ({ children }: { children: ReactNode }) => (
  <QueryClientProvider client={new QueryClient({ defaultOptions: { mutations: { retry: false } } })}>
    {children}
  </QueryClientProvider>
);

describe.each([
  ['en', "Couldn't save the calendar settings"],
  ['ja', 'カレンダーの設定を保存できませんでした'],
])('a calendar setting that fails to save (%s)', (language, saveFailed) => {
  beforeEach(async () => {
    typed.mockReset();
    toastError.mockReset();
    useWorkspaceStore.setState({ currentWorkspace: { id: 'ws-1' } as unknown as Workspace });
    await i18n.changeLanguage(language);
  });

  afterEach(async () => {
    useWorkspaceStore.setState({ currentWorkspace: null });
    await i18n.changeLanguage('en');
  });

  it('says the calendar settings could not be saved', async () => {
    typed.mockRejectedValue(new Error(''));
    const { result } = renderHook(() => useUpdateCalendar(), { wrapper });
    result.current.mutate({ provider: 'google_calendar', changes: { reminders: false } });
    await waitFor(() => expect(toastError).toHaveBeenCalledWith(saveFailed));
    expect(toastError).toHaveBeenCalledTimes(1);
  });

  it('shows what the server said went wrong exactly as it said it', async () => {
    typed.mockRejectedValue(new Error(HOSTILE));
    const { result } = renderHook(() => useUpdateCalendar(), { wrapper });
    result.current.mutate({ provider: 'google_calendar', changes: { reminders: false } });
    await waitFor(() => expect(toastError).toHaveBeenCalledWith(HOSTILE));
    expect(toastError).not.toHaveBeenCalledWith(saveFailed);
  });
});
