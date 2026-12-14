import type { CustomEmoji } from '@/features/workspace/hooks/useCustomEmoji';

export type EmojiSpan = { text: string; emoji: CustomEmoji | null };

const SHORTCODE = /:([a-z0-9_-]{2,32}):/g;

/**
 * Splits text around `:name:` runs that a workspace has an image for. Standard
 * shortcodes never reach here — the composer has already turned them into the
 * Unicode character, and the upload path refuses a custom name that would
 * shadow one.
 */
export function splitCustomEmoji(text: string, byName: Map<string, CustomEmoji>): EmojiSpan[] {
  if (byName.size === 0 || !text.includes(':')) return [{ text, emoji: null }];

  const spans: EmojiSpan[] = [];
  let cursor = 0;

  for (const match of text.matchAll(SHORTCODE)) {
    const emoji = byName.get(match[1]);
    if (!emoji) continue;
    const start = match.index ?? 0;
    if (start > cursor) spans.push({ text: text.slice(cursor, start), emoji: null });
    spans.push({ text: match[0], emoji });
    cursor = start + match[0].length;
  }

  if (spans.length === 0) return [{ text, emoji: null }];
  if (cursor < text.length) spans.push({ text: text.slice(cursor), emoji: null });
  return spans;
}

export function matchCustomEmoji(query: string, byName: Map<string, CustomEmoji>, limit = 8): CustomEmoji[] {
  const wanted = query.toLowerCase();
  const leading: CustomEmoji[] = [];
  const inside: CustomEmoji[] = [];
  for (const emoji of byName.values()) {
    if (emoji.name.startsWith(wanted)) leading.push(emoji);
    else if (emoji.name.includes(wanted)) inside.push(emoji);
  }
  return [...leading, ...inside].slice(0, limit);
}

export function pickerCategories(byName: Map<string, CustomEmoji>, name: string) {
  if (byName.size === 0) return [];
  return [
    {
      id: 'workspace',
      name,
      emojis: [...byName.values()].map((emoji) => ({
        id: emoji.name,
        name: emoji.name,
        keywords: [emoji.name],
        skins: [{ src: emoji.url }],
      })),
    },
  ];
}

type PickerEmoji = string | { id: string };

interface PickerCategory {
  id?: string;
  name?: string;
  emojis: PickerEmoji[];
}

export interface PickerData {
  emojis: Record<string, unknown>;
  originalCategories?: PickerCategory[];
}

export function scopePickerData(data: PickerData | undefined, custom: PickerCategory[]) {
  const categories = data?.originalCategories;
  if (!data || !categories) return;
  for (const category of categories) {
    if (!category.name) continue;
    for (const emoji of category.emojis) delete data.emojis[typeof emoji === 'string' ? emoji : emoji.id];
  }
  data.originalCategories = [...categories.filter((category) => !category.name), ...custom];
}

export function pickedEmojiText(picked: { id: string; native?: string }): string {
  return picked.native ?? `:${picked.id}:`;
}
