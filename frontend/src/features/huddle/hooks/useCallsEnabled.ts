import { useQuery } from '@tanstack/react-query';
import { instanceInfoQuery } from '@/lib/instanceInfo';

export function useCallsEnabled(instanceUrl: string | undefined): boolean {
  return useQuery(instanceInfoQuery(instanceUrl)).data?.calls_enabled === true;
}
