import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render, waitFor } from '@testing-library/react';
import { createRef } from 'react';
import i18n from '@/lib/i18n';
import { useCustomEmojiStore } from '@/stores/customEmoji';
import EmojiPicker from './EmojiPicker';

const shipit = {
  id: '1',
  name: 'shipit',
  url: 'https://files.test/shipit.png',
  created_by: 'u1',
  created_at: '2026-01-01T00:00:00Z',
};

function pickerRoot() {
  return document.querySelector('em-emoji-picker')?.shadowRoot ?? null;
}

async function openPicker() {
  const anchor = createRef<HTMLButtonElement>();
  render(
    <>
      <button ref={anchor}>open</button>
      <EmojiPicker anchorRef={anchor} onSelect={() => {}} onClose={() => {}} />
    </>,
  );
  return waitFor(
    () => {
      const root = pickerRoot();
      if (!root?.querySelector('input[type="search"]')) throw new Error('the picker is not open yet');
      return root;
    },
    { timeout: 5000 },
  );
}

function headings(root: ShadowRoot) {
  return [...root.querySelectorAll('.sticky')].map((node) => node.textContent?.trim());
}

describe.each([
  ['en', 'Search', ['Frequently used', 'Workspace', 'Smileys & People']],
  ['ja', '検索', ['よく使う絵文字', 'ワークスペース', 'スマイリー＆人']],
])('the emoji picker (%s)', (language, search, sections) => {
  const fetchSpy = vi.fn(() => Promise.reject(new Error('no network in tests')));

  beforeEach(async () => {
    vi.stubGlobal('fetch', fetchSpy);
    vi.stubGlobal(
      'IntersectionObserver',
      class {
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    );
    useCustomEmojiStore.getState().populate([shipit]);
    await i18n.changeLanguage(language);
  });

  afterEach(async () => {
    cleanup();
    vi.unstubAllGlobals();
    fetchSpy.mockClear();
    useCustomEmojiStore.getState().populate([]);
    await i18n.changeLanguage('en');
  });

  it('labels the search box and the sections in the language in use', async () => {
    const root = await openPicker();

    expect(root.querySelector('input[type="search"]')?.getAttribute('placeholder')).toBe(search);
    await waitFor(() => expect(headings(root).slice(0, 3)).toEqual(sections));
  });

  it('brings its words with it rather than fetching them', async () => {
    await openPicker();

    expect(fetchSpy).not.toHaveBeenCalled();
  });
});

describe('the emoji picker when the language changes', () => {
  beforeEach(() => {
    vi.stubGlobal(
      'fetch',
      vi.fn(() => Promise.reject(new Error('no network in tests'))),
    );
    vi.stubGlobal(
      'IntersectionObserver',
      class {
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    );
  });

  afterEach(async () => {
    cleanup();
    vi.unstubAllGlobals();
    await i18n.changeLanguage('en');
  });

  it('follows the new language while it is open', async () => {
    await i18n.changeLanguage('en');
    const before = await openPicker();
    expect(before.querySelector('input[type="search"]')?.getAttribute('placeholder')).toBe('Search');

    await act(() => i18n.changeLanguage('ja'));

    await waitFor(() =>
      expect(pickerRoot()?.querySelector('input[type="search"]')?.getAttribute('placeholder')).toBe('検索'),
    );
  });
});
