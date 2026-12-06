import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { render, screen } from '@testing-library/react';
import i18n from '@/lib/i18n';
import { useServerSupportStore } from '@/stores/serverSupport';
import ServerSupportBanner from './ServerSupportBanner';

describe('ServerSupportBanner', () => {
  beforeEach(() => {
    useServerSupportStore.setState({ problems: {} });
  });

  it('shows nothing while every server serves this app', () => {
    render(<ServerSupportBanner />);
    expect(screen.queryByRole('status')).toBeNull();
  });

  it('says which server needs a newer app, and from which version', () => {
    useServerSupportStore.getState().report('https://chat.example.com', {
      kind: 'needsNewerApp',
      minVersion: '6.0.0',
    });
    render(<ServerSupportBanner />);

    expect(screen.getByRole('status')).toHaveTextContent(
      'chat.example.com needs a newer app — it serves Chat Systems 6.0.0 or later. Reload to get it, or update the app.',
    );
    expect(screen.getByRole('button', { name: 'Reload' })).toBeInTheDocument();
  });

  it('says which server is too old for this app', () => {
    useServerSupportStore.getState().report('https://old.example.com', { kind: 'serverTooOld' });
    render(<ServerSupportBanner />);

    expect(screen.getByRole('status')).toHaveTextContent(
      'old.example.com runs an older Chat Systems — this app needs 5.0 or later there. Ask its admin to update it.',
    );
    expect(screen.queryByRole('button')).toBeNull();
  });
});

describe('ServerSupportBanner in Japanese', () => {
  const hostile = '<img src=x onerror="alert(1)"> {{name}}';

  beforeEach(async () => {
    useServerSupportStore.setState({ problems: {} });
    await i18n.changeLanguage('ja');
  });

  afterEach(async () => {
    expect(document.querySelector('[onerror]')).toBeNull();
    expect(document.querySelector('img')).toBeNull();
    await i18n.changeLanguage('en');
  });

  it('says which server needs a newer app, and from which version, naming the server as it is', () => {
    useServerSupportStore.getState().report(hostile, { kind: 'needsNewerApp', minVersion: '6.0.0' });
    render(<ServerSupportBanner />);

    expect(screen.getByRole('status').textContent).toBe(
      `${hostile} には新しいアプリが必要です。このサーバーは Chat Systems 6.0.0 以降です。再読み込みして新しいアプリを読み込むか、アプリを更新してください。再読み込み`,
    );
    expect(screen.getByRole('button', { name: '再読み込み' })).toBeInTheDocument();
  });

  it('says which server is too old for this app, naming the server as it is', () => {
    useServerSupportStore.getState().report(hostile, { kind: 'serverTooOld' });
    render(<ServerSupportBanner />);

    expect(screen.getByRole('status').textContent).toBe(
      `${hostile} の Chat Systems は古いバージョンです。このアプリを使うには、サーバー側が 5.0 以降である必要があります。サーバーの管理者に更新を頼んでください。`,
    );
    expect(screen.queryByRole('button')).toBeNull();
  });

  it('has Japanese for every one', () => {
    const english = Object.keys(i18n.getResource('en', 'common', 'serverSupport'));
    const japanese = Object.keys(i18n.getResource('ja', 'common', 'serverSupport'));
    expect(english.length).toBeGreaterThan(0);
    expect(japanese).toEqual(english);
  });
});
