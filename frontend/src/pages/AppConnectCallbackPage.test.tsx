import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen } from '@testing-library/react';
import { MemoryRouter } from 'react-router';
import i18n from '@/lib/i18n';
import { typedApiMock } from '@/test/typedApiMock';
import AppConnectCallbackPage from './AppConnectCallbackPage';

const { post, navigate } = vi.hoisted(() => ({ post: vi.fn(), navigate: vi.fn() }));

vi.mock('react-router', async (importOriginal) => ({
  ...(await importOriginal<typeof import('react-router')>()),
  useNavigate: () => navigate,
}));
vi.mock('@/shared/hooks/useCurrentApi', () => ({ getApiForInstance: () => typedApiMock({ post }) }));
vi.mock('@/lib/appConnect', () => ({ takePendingConnect: () => null }));

const hostile = '<img src=x onerror="alert(1)"> {{name}}';

function renderAt(search: string) {
  render(
    <MemoryRouter initialEntries={[`/oauth/apps/callback${search}`]}>
      <AppConnectCallbackPage />
    </MemoryRouter>,
  );
}

const page = () => screen.getByTestId('app-connect-callback');

describe.each([
  {
    language: 'en',
    cancelled: 'You cancelled the connection.',
    noCode: 'The app did not send us back a code.',
    failed: "Couldn't connect the app.",
    back: 'Back to the workspace',
    connecting: 'Connecting…',
  },
  {
    language: 'ja',
    cancelled: '接続をキャンセルしました。',
    noCode: 'アプリから認証コードが返ってきませんでした。',
    failed: 'アプリを接続できませんでした。',
    back: 'ワークスペースに戻る',
    connecting: '接続しています…',
  },
])('AppConnectCallbackPage in $language', (w) => {
  beforeEach(async () => {
    post.mockReset();
    navigate.mockReset();
    await i18n.changeLanguage(w.language);
  });

  afterEach(async () => {
    await i18n.changeLanguage('en');
  });

  it('says the person cancelled, with a way back', () => {
    renderAt('?error=access_denied');
    expect(page().querySelector('p')?.textContent).toBe(w.cancelled);
    expect(screen.getByRole('link')).toHaveTextContent(w.back);
    expect(post).not.toHaveBeenCalled();
  });

  it('says the app sent no code', () => {
    renderAt('?state=s');
    expect(page().querySelector('p')?.textContent).toBe(w.noCode);
  });

  it('says it is connecting while the code is traded', () => {
    post.mockReturnValue(new Promise(() => {}));
    renderAt('?code=c&state=s');
    expect(page()).toHaveTextContent(w.connecting);
  });

  it('says the app could not be connected when the server gives no reason', async () => {
    post.mockRejectedValue(undefined);
    renderAt('?code=c&state=s');
    expect(await screen.findByText(w.failed)).toBeInTheDocument();
    expect(screen.getByRole('link')).toHaveTextContent(w.back);
  });

  it('shows the reason the server gave as text', async () => {
    post.mockRejectedValue(new Error(hostile));
    renderAt('?code=c&state=s');
    expect(await screen.findByText(hostile)).toBeInTheDocument();
    expect(document.querySelector('[onerror]')).toBeNull();
  });
});
