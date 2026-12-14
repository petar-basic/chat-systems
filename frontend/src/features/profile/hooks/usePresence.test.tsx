import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, renderHook, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import i18n from '@/lib/i18n';
import { usePresenceStore } from '@/stores/presence';
import { useSetAway } from './usePresence';

const typed = vi.hoisted(() => vi.fn());
vi.mock('@/shared/hooks/useCurrentApi', () => ({ getApiForInstance: () => ({ typed }) }));
const toastError = vi.hoisted(() => vi.fn());
vi.mock('@/shared/components/Toast', () => ({ toast: { error: toastError } }));
vi.mock('@/lib/logger', () => ({ logger: { error: vi.fn() } }));

function wrapper({ children }: { children: ReactNode }) {
  const client = new QueryClient({ defaultOptions: { mutations: { retry: false } } });
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

describe.each([
  ['en', 'Could not change your status'],
  ['ja', 'ステータスを変更できませんでした'],
])('stepping away (%s)', (language, changeFailed) => {
  beforeEach(async () => {
    typed.mockReset();
    toastError.mockReset();
    usePresenceStore.getState().setStatus('u-bo', 'online');
    await i18n.changeLanguage(language);
  });

  afterEach(async () => {
    await i18n.changeLanguage('en');
  });

  async function failWith(reason: unknown) {
    typed.mockRejectedValue(reason);
    const { result } = renderHook(() => useSetAway('u-bo'), { wrapper });
    act(() => result.current.mutate(true));
    await waitFor(() => expect(result.current.isError).toBe(true));
  }

  it('says the status could not change when there is no reason, and puts it back', async () => {
    await failWith({ status: 0 });

    expect(toastError).toHaveBeenCalledWith(changeFailed);
    expect(usePresenceStore.getState().getStatus('u-bo')).toBe('online');
  });

  it('keeps a reason it is given, as it comes', async () => {
    const hostile = '<img src=x onerror="alert(1)"> {{name}}';
    await failWith(new Error(hostile));

    expect(toastError).toHaveBeenCalledWith(hostile);
  });
});
