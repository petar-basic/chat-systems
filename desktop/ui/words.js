const { invoke } = window.__TAURI__.core;

const { lang, own, en } = await invoke('ui_words');

function lookup(table, key) {
  const found = key.split('.').reduce((node, part) => node?.[part], table);
  return typeof found === 'string' ? found : undefined;
}

function find(keys) {
  for (const table of [own, en]) {
    for (const key of keys) {
      const found = lookup(table, key);
      if (found !== undefined) return found;
    }
  }
  return undefined;
}

function fill(text, vars) {
  return Object.entries(vars).reduce((out, [name, value]) => out.replaceAll(`{{${name}}}`, String(value)), text);
}

export function t(key, vars = {}) {
  return fill(find([key]) ?? key, vars);
}

export function count(key, n, vars = {}) {
  const keys = n === 1 ? [`${key}_one`, `${key}_other`, key] : [`${key}_other`, key];
  return fill(find(keys) ?? key, { count: n, ...vars });
}

document.documentElement.lang = lang;
for (const el of document.querySelectorAll('[data-word]')) el.textContent = t(el.dataset.word);
for (const el of document.querySelectorAll('[data-word-placeholder]')) {
  el.placeholder = t(el.dataset.wordPlaceholder);
}
for (const el of document.querySelectorAll('[data-word-label]')) {
  el.setAttribute('aria-label', t(el.dataset.wordLabel));
}
