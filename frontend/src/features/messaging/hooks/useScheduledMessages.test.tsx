import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { ReactNode } from 'react';
import { renderHook, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import {
  useCancelScheduledMessage,
  useRescheduleMessage,
  useScheduledMessages,
} from './useScheduledMessages';

const api = { GET: vi.fn(), DELETE: vi.fn(), PATCH: vi.fn() };

vi.mock('@/shared/hooks/useCurrentApi', () => ({
  getApiForInstance: () => ({
    typed: async (call: (c: typeof api) => Promise<unknown>) => call(api),
  }),
}));

function setup() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
  );
  return renderHook(
    () => ({
      list: useScheduledMessages('ws-1', 'https://chat.test'),
      cancel: useCancelScheduledMessage('ws-1', 'https://chat.test'),
      reschedule: useRescheduleMessage('ws-1', 'https://chat.test'),
    }),
    { wrapper },
  );
}

describe('a scheduled message that was already sent', () => {
  beforeEach(() => {
    const refused = new Error('That message has already been sent');
    api.GET.mockReset()
      .mockResolvedValueOnce({ data: [{ id: 's-1' }] })
      .mockResolvedValue({ data: [] });
    api.DELETE.mockReset().mockRejectedValue(refused);
    api.PATCH.mockReset().mockRejectedValue(refused);
  });

  it.each([
    ['canceling', (hooks: ReturnType<typeof setup>['result']) => hooks.current.cancel.mutateAsync('s-1')],
    [
      'rescheduling',
      (hooks: ReturnType<typeof setup>['result']) =>
        hooks.current.reschedule.mutateAsync({ id: 's-1', sendAt: new Date('2030-01-01T09:00:00Z') }),
    ],
  ])('leaves the list when %s it is refused', async (_, act) => {
    const { result } = setup();
    await waitFor(() => expect(result.current.list.data).toHaveLength(1));

    await expect(act(result)).rejects.toThrow('already been sent');
    await waitFor(() => expect(result.current.list.data).toEqual([]));
  });
});
