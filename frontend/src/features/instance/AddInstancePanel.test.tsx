import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import i18n from '@/lib/i18n';
import { ApiError } from '@/lib/errors';
import { useInstanceStore } from '@/stores/instances';
import AddInstancePanel from './AddInstancePanel';

const addInstance = vi.fn();
const hostile = '<img src=x onerror="alert(1)"> {{name}}';

describe.each([
  {
    language: 'en',
    title: 'Add instance',
    hint: 'Connect to another Chat Systems server using its URL and your credentials.',
    serverUrl: 'Server URL',
    advanced: 'Advanced options',
    websocketUrl: 'WebSocket URL',
    email: 'Email',
    password: 'Password',
    passwordPlaceholder: 'Enter your password',
    totpCode: 'Authentication code',
    submit: 'Connect',
  },
  {
    language: 'ja',
    title: 'サーバーを追加',
    hint: 'ほかの Chat Systems のサーバーに、URL とアカウントを入力して接続します。',
    serverUrl: 'サーバーの URL',
    advanced: '詳細設定',
    websocketUrl: 'WebSocket の URL',
    email: 'メールアドレス',
    password: 'パスワード',
    passwordPlaceholder: 'パスワードを入力',
    totpCode: '認証コード',
    submit: 'サインイン',
  },
])('AddInstancePanel in $language', (w) => {
  beforeEach(async () => {
    addInstance.mockReset();
    useInstanceStore.setState({ addInstance, loading: false, error: null, clearError: vi.fn() });
    await i18n.changeLanguage(w.language);
  });

  afterEach(async () => {
    await i18n.changeLanguage('en');
  });

  it('names the panel, its fields and its button', () => {
    render(<AddInstancePanel onClose={vi.fn()} />);

    expect(screen.getByText(w.title)).toBeInTheDocument();
    expect(screen.getByText(w.hint)).toBeInTheDocument();
    expect(screen.getByLabelText(w.serverUrl)).toBeInTheDocument();
    expect(screen.getByLabelText(w.email)).toBeInTheDocument();
    expect(screen.getByLabelText(w.password)).toHaveAttribute('placeholder', w.passwordPlaceholder);
    expect(screen.getByRole('button', { name: w.submit })).toBeInTheDocument();
    expect(screen.queryByLabelText(w.websocketUrl, { exact: false })).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: `▸ ${w.advanced}` }));

    expect(screen.getByLabelText(w.websocketUrl, { exact: false })).toBeInTheDocument();
  });

  it('asks for the authentication code when the server wants one', async () => {
    addInstance.mockRejectedValue(new ApiError(409, 'totp_required'));
    render(<AddInstancePanel onClose={vi.fn()} />);
    fireEvent.change(screen.getByLabelText(w.serverUrl), { target: { value: 'https://chat.example' } });
    fireEvent.change(screen.getByLabelText(w.email), { target: { value: 'ana@chat.example' } });
    fireEvent.change(screen.getByLabelText(w.password), { target: { value: 'secret' } });

    fireEvent.click(screen.getByRole('button', { name: w.submit }));

    expect(await screen.findByLabelText(w.totpCode)).toBeInTheDocument();
  });

  it('shows what went wrong as text', () => {
    useInstanceStore.setState({ error: hostile });
    render(<AddInstancePanel onClose={vi.fn()} />);

    expect(screen.getByText(hostile)).toBeInTheDocument();
    expect(document.querySelector('[onerror]')).toBeNull();
  });
});
