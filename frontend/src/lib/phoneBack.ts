import type { PluginListener } from '@tauri-apps/api/core';
import { onBackButtonPress } from '@tauri-apps/api/app';
import { inAndroidApp } from '@/lib/phoneApp';
import { logger } from '@/lib/logger';

let taken: Promise<PluginListener> | null = null;

export function takeBackButton(onBack: () => void): void {
  if (!inAndroidApp || taken) return;
  taken = onBackButtonPress(onBack);
  taken.catch((error) => logger.error('phoneBack', 'take', error));
}

export function releaseBackButton(): void {
  const listener = taken;
  taken = null;
  listener?.then((l) => l.unregister()).catch((error) => logger.error('phoneBack', 'release', error));
}
