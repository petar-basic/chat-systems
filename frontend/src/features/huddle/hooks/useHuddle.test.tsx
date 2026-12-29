import { describe, it, expect, vi, beforeEach } from 'vitest';
import { act, renderHook } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { ApiError } from '@/lib/errors';
import { QUERY_KEYS } from '@/shared/constants';
import { toast } from '@/shared/components/Toast';
import { useStartHuddle } from './useHuddle';

const typed = vi.hoisted(() => vi.fn());
const readInfo = vi.hoisted(() => vi.fn());

vi.mock('@/shared/components/Toast', () => ({ toast: { error: vi.fn() } }));
vi.mock('@/shared/hooks/useCurrentApi', () => ({
  getApiForInstance: () => ({ typed }),
}));
vi.mock('@/lib/instanceInfo', () => ({
  instanceInfoQuery: (url: string | undefined) => ({
    queryKey: ['instance', 'info', url ?? ''],
    queryFn: () => readInfo(url),
    staleTime: 60 * 60 * 1000,
  }),
}));

const SERVER = 'https://chat.example.com';
const CALLS_OFF = 'Calls are off on this server.';
const START_FAILED = "Couldn't start the call. Try again in a moment.";

async function startRefusedWith(error: Error) {
  typed.mockRejectedValue(error);
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: 1, retryDelay: 0 } } });
  queryClient.setQueryData(QUERY_KEYS.instanceInfo(SERVER), { calls_enabled: true });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
  );
  const { result } = renderHook(() => useStartHuddle('ws-1', SERVER), { wrapper });
  await act(async () => {
    await result.current.mutateAsync({ channel_id: 'ch-1' }).catch(() => null);
  });
  return queryClient.getQueryData<{ calls_enabled: boolean }>(QUERY_KEYS.instanceInfo(SERVER));
}

describe('useStartHuddle', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('says that calls are off once the server that refused says so, and remembers it', async () => {
    readInfo.mockResolvedValue({ calls_enabled: false });

    const known = await startRefusedWith(new ApiError(404, 'Not found'));

    expect(readInfo).toHaveBeenCalledExactlyOnceWith(SERVER);
    expect(toast.error).toHaveBeenCalledExactlyOnceWith(CALLS_OFF);
    expect(known).toEqual({ calls_enabled: false });
  });

  it('does not blame the server for a channel that is gone', async () => {
    readInfo.mockResolvedValue({ calls_enabled: true });

    const known = await startRefusedWith(new ApiError(404, 'Not found'));

    expect(toast.error).toHaveBeenCalledExactlyOnceWith(START_FAILED);
    expect(known).toEqual({ calls_enabled: true });
  });

  it('does not say calls are off when the server could not be asked, and asks it only once', async () => {
    readInfo.mockRejectedValue(new TypeError('Failed to fetch'));

    const known = await startRefusedWith(new ApiError(404, 'Not found'));

    expect(readInfo).toHaveBeenCalledOnce();
    expect(toast.error).toHaveBeenCalledExactlyOnceWith(START_FAILED);
    expect(known).toEqual({ calls_enabled: true });
  });

  it.each([
    ['the person may not call there', new ApiError(403, 'Forbidden')],
    ['the server fails', new ApiError(500, 'Internal error')],
    ['the server cannot be reached', new TypeError('Failed to fetch')],
  ])('says so when the call could not be started because %s', async (_why, error) => {
    await startRefusedWith(error);

    expect(toast.error).toHaveBeenCalledExactlyOnceWith(START_FAILED);
    expect(readInfo).not.toHaveBeenCalled();
  });
});
