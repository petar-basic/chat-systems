import { useEffect, useRef, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import { autoUpdate, flip, offset, shift, useFloating } from '@floating-ui/react-dom';
import { useEscapeToClose } from '@/shared/hooks/useEscapeToClose';
import { useThemeStore } from '@/stores/theme';
import { useCustomEmojiStore } from '@/stores/customEmoji';
import { pickedEmojiText, pickerCategories, scopePickerData } from '@/lib/customEmoji';
import type { Language } from '@/lib/i18n';

interface Props {
  anchorRef: RefObject<HTMLElement | null>;
  onSelect: (emoji: string) => void;
  onClose: () => void;
}

type PickerCtor = new (props: Record<string, unknown>) => HTMLElement;

const PICKER_TEXT: Partial<Record<Language, () => Promise<{ default: unknown }>>> = {
  ja: () => import('@emoji-mart/data/i18n/ja.json'),
};

const CATEGORIES = [
  'frequent',
  'workspace',
  'people',
  'nature',
  'foods',
  'activity',
  'places',
  'objects',
  'symbols',
  'flags',
];

export default function EmojiPicker({ anchorRef, onSelect, onClose }: Props) {
  const { t, i18n } = useTranslation('messages');
  const language = i18n.resolvedLanguage as Language | undefined;
  const workspaceName = t('emojiPicker.workspace');
  const ref = useRef<HTMLDivElement>(null);
  const theme = useThemeStore((s) => s.resolved);
  const custom = useCustomEmojiStore((s) => s.byName);
  const onSelectRef = useRef(onSelect);
  const onCloseRef = useRef(onClose);
  useEffect(() => {
    onSelectRef.current = onSelect;
    onCloseRef.current = onClose;
  });
  useEscapeToClose(onClose);

  const { refs, floatingStyles, isPositioned } = useFloating({
    placement: 'top-end',
    strategy: 'fixed',
    middleware: [offset(6), flip({ padding: 8 }), shift({ padding: 8 })],
    whileElementsMounted: autoUpdate,
  });

  useEffect(() => {
    refs.setReference(anchorRef.current);
  }, [anchorRef, refs]);

  useEffect(() => {
    let cancelled = false;
    const host = ref.current;
    (async () => {
      const mart = await import('emoji-mart');
      const data = (await import('@emoji-mart/data')).default;
      const text = language ? PICKER_TEXT[language] : undefined;
      const pickerI18n = text ? (await text()).default : undefined;
      if (cancelled || !host) return;
      const categories = pickerCategories(custom, workspaceName);
      scopePickerData(mart.Data, categories);
      mart.SearchIndex.reset();
      const Picker = mart.Picker as unknown as PickerCtor;
      const el = new Picker({
        data,
        i18n: pickerI18n,
        theme,
        custom: categories,
        categories: CATEGORIES,
        previewPosition: 'bottom',
        skinTonePosition: 'search',
        autoFocus: true,
        onEmojiSelect: (e: { id: string; native?: string }) => {
          onSelectRef.current(pickedEmojiText(e));
          onCloseRef.current();
        },
      });
      host.appendChild(el);
    })();
    return () => {
      cancelled = true;
      if (host) host.innerHTML = '';
    };
  }, [theme, custom, language, workspaceName]);

  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      const t = e.target as Node;
      if (ref.current?.contains(t) || anchorRef.current?.contains(t)) return;
      onClose();
    };
    document.addEventListener('mousedown', onDown);
    return () => document.removeEventListener('mousedown', onDown);
  }, [anchorRef, onClose]);

  return createPortal(
    <div
      ref={(node) => {
        ref.current = node;
        refs.setFloating(node);
      }}
      style={{ ...floatingStyles, visibility: isPositioned ? 'visible' : 'hidden' }}
      className="z-60"
    />,
    document.body,
  );
}
