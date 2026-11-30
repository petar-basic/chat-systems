import { addPluginListener, invoke, type PluginListener } from '@tauri-apps/api/core';
import { isPermissionGranted } from '@tauri-apps/plugin-notification';
import type { ApiClient } from '@/lib/api';
import { inPhoneApp } from '@/lib/phoneApp';
import { logger } from '@/lib/logger';

interface Registration {
  platform: 'ios' | 'android';
  token: string;
  voipToken?: string | null;
  keyId: string;
  p256dh: string;
  auth: string;
}

export interface PhoneRing {
  huddle_id: string;
  workspace_id: string;
  from_user_id?: string | null;
}

export interface OpenedByPush {
  server: string;
  path: string;
  huddle?: PhoneRing | null;
}

const relayed = new Set<string>();

export function pushedInstead(server: string | undefined): boolean {
  return inPhoneApp && document.visibilityState === 'hidden' && !!server && relayed.has(server);
}

export async function registerPhonePush(server: string, api: ApiClient): Promise<void> {
  if (!inPhoneApp || !(await isPermissionGranted())) return;
  const device = await invoke<Registration | null>('plugin:push|register', { server });
  if (!device?.token) return;
  const registered = await api.typed((c) =>
    c.POST('/push/devices', {
      body: {
        platform: device.platform,
        token: device.token,
        voip_token: device.voipToken ?? null,
        key_id: device.keyId,
        keys: { p256dh: device.p256dh, auth: device.auth },
      },
    }),
  );
  if (registered.relay) relayed.add(server);
  else relayed.delete(server);
}

export async function leavePhonePush(server: string, api: ApiClient): Promise<void> {
  if (!inPhoneApp) return;
  relayed.delete(server);
  try {
    const forgotten = await invoke<{ token?: string | null } | null>('plugin:push|forget', { server });
    const token = forgotten?.token;
    if (token) await api.typed((c) => c.DELETE('/push/devices', { body: { token } }));
  } catch (err) {
    logger.error('phonePush', 'leave', err);
  }
}

export async function takeOpenedByPush(): Promise<OpenedByPush | null> {
  if (!inPhoneApp) return null;
  return (await invoke<OpenedByPush | null>('plugin:push|take_opened')) ?? null;
}

export function onOpenedByPush(listener: () => void): Promise<PluginListener> {
  return addPluginListener('push', 'opened', listener);
}
