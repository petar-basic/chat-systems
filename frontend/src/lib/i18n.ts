import i18n, { type InitOptions } from 'i18next';
import { initReactI18next } from 'react-i18next';
import { logger } from '@/lib/logger';
import enAdmin from '@/locales/en/admin.json';
import enAuth from '@/locales/en/auth.json';
import enChannel from '@/locales/en/channel.json';
import enCommon from '@/locales/en/common.json';
import enMessages from '@/locales/en/messages.json';
import enHuddle from '@/locales/en/huddle.json';
import enLists from '@/locales/en/lists.json';
import enNotifications from '@/locales/en/notifications.json';
import enPolls from '@/locales/en/polls.json';
import enProfile from '@/locales/en/profile.json';
import enSearch from '@/locales/en/search.json';
import enSidebar from '@/locales/en/sidebar.json';
import enThreads from '@/locales/en/threads.json';
import enWorkflows from '@/locales/en/workflows.json';
import enWorkspace from '@/locales/en/workspace.json';
import jaAdmin from '@/locales/ja/admin.json';
import jaAuth from '@/locales/ja/auth.json';
import jaChannel from '@/locales/ja/channel.json';
import jaCommon from '@/locales/ja/common.json';
import jaMessages from '@/locales/ja/messages.json';
import jaHuddle from '@/locales/ja/huddle.json';
import jaLists from '@/locales/ja/lists.json';
import jaNotifications from '@/locales/ja/notifications.json';
import jaPolls from '@/locales/ja/polls.json';
import jaProfile from '@/locales/ja/profile.json';
import jaSearch from '@/locales/ja/search.json';
import jaSidebar from '@/locales/ja/sidebar.json';
import jaThreads from '@/locales/ja/threads.json';
import jaWorkflows from '@/locales/ja/workflows.json';
import jaWorkspace from '@/locales/ja/workspace.json';

const STORAGE_KEY = 'chat_language';

export const LANGUAGES = ['en', 'ja'] as const;
export type Language = (typeof LANGUAGES)[number];

export const LANGUAGE_NAMES: Record<Language, string> = {
  en: 'English',
  ja: '日本語',
};

export const resources = {
  en: {
    admin: enAdmin,
    auth: enAuth,
    channel: enChannel,
    common: enCommon,
    huddle: enHuddle,
    lists: enLists,
    messages: enMessages,
    notifications: enNotifications,
    polls: enPolls,
    profile: enProfile,
    search: enSearch,
    sidebar: enSidebar,
    threads: enThreads,
    workflows: enWorkflows,
    workspace: enWorkspace,
  },
  ja: {
    admin: jaAdmin,
    auth: jaAuth,
    channel: jaChannel,
    common: jaCommon,
    huddle: jaHuddle,
    lists: jaLists,
    messages: jaMessages,
    notifications: jaNotifications,
    polls: jaPolls,
    profile: jaProfile,
    search: jaSearch,
    sidebar: jaSidebar,
    threads: jaThreads,
    workflows: jaWorkflows,
    workspace: jaWorkspace,
  },
} as const;

const ESCAPED: Record<string, string> = {
  '&': '&amp;',
  '<': '&lt;',
  '>': '&gt;',
  '"': '&quot;',
  "'": '&#39;',
  '/': '&#x2F;',
  '{': '&#123;',
  '}': '&#125;',
};
const UNESCAPED = Object.fromEntries(Object.entries(ESCAPED).map(([char, entity]) => [entity, char]));

export function escapeText(value: unknown): string {
  return String(value).replace(/[&<>"'/{}]/g, (char) => ESCAPED[char]);
}

export function unescapeText(text: string): string {
  return text.replace(/&(?:amp|lt|gt|quot|#39|#x2F|#123|#125);/g, (entity) => UNESCAPED[entity]);
}

export function isLanguage(value: unknown): value is Language {
  return LANGUAGES.some((language) => language === value);
}

export function preferredLanguage(tags: readonly string[]): Language {
  for (const tag of tags) {
    const base = tag.toLowerCase().split('-')[0];
    const match = LANGUAGES.find((language) => language === base);
    if (match) return match;
  }
  return 'en';
}

function browserLanguages(): readonly string[] {
  if (typeof navigator === 'undefined') return [];
  return navigator.languages?.length ? navigator.languages : [navigator.language];
}

function storedLanguage(): Language | null {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    return isLanguage(raw) ? raw : null;
  } catch {
    return null;
  }
}

function remember(language: Language | null) {
  try {
    if (language) localStorage.setItem(STORAGE_KEY, language);
    else localStorage.removeItem(STORAGE_KEY);
  } catch (err) {
    logger.error('i18n', 'remember', err);
  }
}

export const i18nOptions = {
  resources,
  fallbackLng: 'en',
  supportedLngs: LANGUAGES,
  ns: [
    'admin',
    'auth',
    'channel',
    'common',
    'huddle',
    'lists',
    'messages',
    'notifications',
    'polls',
    'profile',
    'search',
    'sidebar',
    'threads',
    'workflows',
    'workspace',
  ],
  initAsync: false,
  interpolation: { escapeValue: false },
  react: { unescape: unescapeText },
} satisfies InitOptions;

void i18n
  .use(initReactI18next)
  .init({ ...i18nOptions, lng: storedLanguage() ?? preferredLanguage(browserLanguages()) });

function markDocument(language: string) {
  if (typeof document !== 'undefined') document.documentElement.lang = language;
}

markDocument(i18n.language);
i18n.on('languageChanged', markDocument);

export function applyLanguage(chosen: unknown): Promise<unknown> {
  const kept = isLanguage(chosen) ? chosen : null;
  remember(kept);
  const language = kept ?? preferredLanguage(browserLanguages());
  if (i18n.language === language) return Promise.resolve();
  return i18n.changeLanguage(language);
}

export default i18n;
