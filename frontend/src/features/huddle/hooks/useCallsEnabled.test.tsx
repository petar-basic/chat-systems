import { describe, it, expect, vi, beforeEach } from 'vitest';
import { renderHook, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { instanceInfoQuery } from '@/lib/instanceInfo';
import { useCallsEnabled } from './useCallsEnabled';

const answer = vi.fn();
vi.mock('@/lib/instances', () => ({ instanceManager: { get: () => ({ api: { typed: () => answer() } }) } }));

const server = 'https://chat.example.com';

function callsEnabled() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  const { result } = renderHook(() => useCallsEnabled(server), { wrapper });
  const settled = () =>
    waitFor(() => expect(client.getQueryState(instanceInfoQuery(server).queryKey)?.fetchStatus).toBe('idle'));
  return { result, settled };
}

describe('useCallsEnabled', () => {
  beforeEach(() => {
    answer.mockReset();
  });

  it('is on when the server says calls are on', async () => {
    answer.mockResolvedValue({ calls_enabled: true });
    const { result } = callsEnabled();
    await waitFor(() => expect(result.current).toBe(true));
  });

  it.each([
    ['says calls are off', { calls_enabled: false }],
    ['does not mention calls', { name: 'Chat Systems' }],
  ])('is off when the server %s', async (_case, info) => {
    answer.mockResolvedValue(info);
    const { result, settled } = callsEnabled();
    await settled();
    expect(result.current).toBe(false);
  });

  it('is off while the answer is on its way', () => {
    answer.mockReturnValue(new Promise(() => {}));
    expect(callsEnabled().result.current).toBe(false);
  });

  it('is off when the server cannot be asked', async () => {
    answer.mockImplementation(async () => {
      throw new Error('offline');
    });
    const { result, settled } = callsEnabled();
    await settled();
    expect(result.current).toBe(false);
  });
});
