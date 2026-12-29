import { useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query';
import { getApiForInstance } from '@/shared/hooks/useCurrentApi';
import { QUERY_KEYS } from '@/shared/constants';
import { ApiError } from '@/lib/errors';
import { instanceInfoQuery } from '@/lib/instanceInfo';
import { logger } from '@/lib/logger';
import i18n from '@/lib/i18n';
import { toast } from '@/shared/components/Toast';

export const useActiveHuddles = (workspaceId?: string | null, instanceUrl?: string) =>
  useQuery({
    queryKey: QUERY_KEYS.workspaceActiveHuddles(workspaceId ?? ''),
    queryFn: async () => {
      if (!workspaceId) throw new Error('No workspace selected');
      const res = await getApiForInstance(instanceUrl).typed((c) =>
        c.GET('/workspaces/{ws_id}/active-huddles', { params: { path: { ws_id: workspaceId } } }),
      );
      return res.data;
    },
    enabled: !!workspaceId && !!instanceUrl,
    staleTime: Infinity,
    refetchOnWindowFocus: false,
  });

type StartHuddleBody = { channel_id: string } | { dm_partner_id: string };

const callsAreOff = (queryClient: QueryClient, instanceUrl: string | undefined) =>
  queryClient
    .fetchQuery({ ...instanceInfoQuery(instanceUrl), staleTime: 0, retry: false })
    .then((info) => !info.calls_enabled)
    .catch(() => false);

export const useStartHuddle = (workspaceId: string, instanceUrl?: string) => {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: async (body: StartHuddleBody) =>
      getApiForInstance(instanceUrl).typed((c) =>
        c.POST('/workspaces/{ws_id}/huddles', { params: { path: { ws_id: workspaceId } }, body }),
      ),
    onError: async (err) => {
      logger.error('useStartHuddle', 'mutationFn', err);
      const notFound = err instanceof ApiError && err.status === 404;
      const off = notFound && (await callsAreOff(queryClient, instanceUrl));
      toast.error(i18n.t(off ? 'huddle:errors.callsOff' : 'huddle:errors.startFailed'));
    },
  });
};

export const useInviteToHuddle = (workspaceId: string, huddleId: string, instanceUrl?: string) =>
  useMutation({
    mutationFn: async (userIds: string[]) =>
      getApiForInstance(instanceUrl).typed((c) =>
        c.POST('/workspaces/{ws_id}/huddles/{huddle_id}/invite', {
          params: { path: { ws_id: workspaceId, huddle_id: huddleId } },
          body: { user_ids: userIds },
        }),
      ),
    onError: (err) => logger.error('useInviteToHuddle', 'mutationFn', err),
  });

export const useHuddleThread = (huddleId: string, instanceUrl?: string, enabled = true) =>
  useQuery({
    queryKey: QUERY_KEYS.huddleThread(huddleId),
    queryFn: () =>
      getApiForInstance(instanceUrl).typed((c) =>
        c.GET('/huddles/{huddle_id}/thread', { params: { path: { huddle_id: huddleId } } }),
      ),
    enabled,
    staleTime: Infinity,
    refetchOnWindowFocus: false,
    retry: 4,
  });
