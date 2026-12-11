import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { MemoryRouter } from 'react-router';
import i18n from '@/lib/i18n';
import DesktopSsoPage from './DesktopSsoPage';

const { typed, openUrl, replacePage, requestPasskey } = vi.hoisted(() => ({
  typed: vi.fn(),
  openUrl: vi.fn(),
  replacePage: vi.fn(),
  requestPasskey: vi.fn(),
}));

vi.mock('@/lib/webauthn', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/webauthn')>()),
  requestPasskey,
}));

vi.mock('@/lib/instances', () => ({
  instanceManager: { get: () => ({ api: { typed } }) },
}));

vi.mock('@/lib/pageLocation', () => ({ openUrl, replacePage }));

const CODE = 'c29tZS1vbmUtdGltZS1jb2Rl';
const NONCE = '0123456789abcdef0123';

function renderAt(path: string, step: 'handoff' | 'complete' | 'passkey') {
  render(
    <MemoryRouter initialEntries={[path]}>
      <DesktopSsoPage step={step} />
    </MemoryRouter>,
  );
}

describe('DesktopSsoPage', () => {
  beforeEach(() => {
    typed.mockReset();
    openUrl.mockReset();
    replacePage.mockReset();
    requestPasskey.mockReset();
    vi.unstubAllGlobals();
  });

  it('hands the code from the browser back to the app', () => {
    renderAt(`/sso/desktop?code=${CODE}&nonce=${NONCE}`, 'handoff');

    const appUrl = `chat-systems://sso?code=${CODE}&nonce=${NONCE}`;
    expect(openUrl).toHaveBeenCalledWith(appUrl);
    expect(screen.getByTestId('sso-open-app')).toHaveAttribute('href', appUrl);
  });

  it('opens nothing for a link that was tampered with', () => {
    renderAt(`/sso/desktop?code=${CODE}&nonce=x%27%3B`, 'handoff');

    expect(openUrl).not.toHaveBeenCalled();
    expect(screen.getByText('This link is broken')).toBeInTheDocument();
  });

  it('trades the code for a session in the app and lands where the sign-in was going', async () => {
    typed.mockResolvedValue({ landing: '/app/w1' });
    renderAt(`/sso/complete?code=${CODE}`, 'complete');

    await waitFor(() => expect(replacePage).toHaveBeenCalledWith('/app/w1?sso=1'));
    expect(typed).toHaveBeenCalledOnce();
  });

  it('says so when the code was already used or expired', async () => {
    typed.mockRejectedValue(new Error('This sign-in expired, please try again'));
    renderAt(`/sso/complete?code=${CODE}`, 'complete');

    expect(await screen.findByText('This sign-in expired, please try again')).toBeInTheDocument();
    expect(replacePage).not.toHaveBeenCalled();
  });

  it('uses a passkey in the browser and hands the app a code, not a session', async () => {
    vi.stubGlobal('PublicKeyCredential', function PublicKeyCredential() {});
    typed
      .mockResolvedValueOnce({ challenge_id: 'challenge', options: { publicKey: {} } })
      .mockResolvedValueOnce({ code: CODE });
    requestPasskey.mockResolvedValue({ id: 'credential' });
    renderAt(`/passkey/desktop?nonce=${NONCE}`, 'passkey');

    fireEvent.click(screen.getByTestId('desktop-passkey'));

    await waitFor(() => expect(replacePage).toHaveBeenCalledWith(`/sso/desktop?code=${CODE}&nonce=${NONCE}`));
    expect(requestPasskey).toHaveBeenCalledWith({ publicKey: {} });
  });

  it('stays put when the person closes the passkey sheet', async () => {
    vi.stubGlobal('PublicKeyCredential', function PublicKeyCredential() {});
    typed.mockResolvedValueOnce({ challenge_id: 'challenge', options: { publicKey: {} } });
    requestPasskey.mockRejectedValue(new DOMException('closed', 'NotAllowedError'));
    renderAt(`/passkey/desktop?nonce=${NONCE}`, 'passkey');

    fireEvent.click(screen.getByTestId('desktop-passkey'));

    await waitFor(() => expect(screen.getByTestId('desktop-passkey')).not.toBeDisabled());
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    expect(replacePage).not.toHaveBeenCalled();
  });

  it('refuses a passkey link the app did not make', () => {
    vi.stubGlobal('PublicKeyCredential', function PublicKeyCredential() {});
    renderAt('/passkey/desktop?nonce=x', 'passkey');

    expect(screen.getByText('This link is broken')).toBeInTheDocument();
    expect(screen.queryByTestId('desktop-passkey')).not.toBeInTheDocument();
  });
});

const words = {
  en: {
    broken: ['This link is broken', 'Start signing in again from the Chat Systems app.'],
    noPasskeys: [
      'No passkeys here',
      'This browser cannot use passkeys. Open the link in another one, or sign in with your password in the app.',
    ],
    passkey: [
      'Sign in with a passkey',
      'The Chat Systems app sent you here to use a passkey on this device. It takes you back to the app afterwards.',
    ],
    usePasskey: 'Use a passkey',
    passkeyFailed: 'Could not sign in with a passkey. Try again.',
    handoff: [
      'Back to the app',
      "You're signed in. Chat Systems opens on its own; if it doesn't, open it here. You can close this tab afterwards.",
    ],
    openApp: 'Open Chat Systems',
    signingIn: ['Signing you in', 'One moment.'],
    brokenSignIn: ["Sign-in didn't finish", 'This sign-in link is broken.'],
    failed: ["Sign-in didn't finish", 'Could not finish signing in. Try again.'],
    backToSignIn: 'Back to sign in',
  },
  ja: {
    broken: ['このリンクは正しくありません', 'Chat Systems のアプリから、もう一度サインインしてください。'],
    noPasskeys: [
      'パスキーを使えません',
      'このブラウザはパスキーに対応していません。リンクを別のブラウザで開くか、アプリでパスワードを使ってサインインしてください。',
    ],
    passkey: [
      'パスキーでサインイン',
      'この端末のパスキーを使うため、Chat Systems のアプリからこのページが開かれました。サインインのあと、アプリに戻ります。',
    ],
    usePasskey: 'パスキーを使う',
    passkeyFailed: 'パスキーでサインインできませんでした。もう一度お試しください。',
    handoff: [
      'アプリに戻る',
      'サインインしました。Chat Systems のアプリが自動で開きます。開かない場合は、下のボタンから開いてください。そのあと、このタブは閉じてかまいません。',
    ],
    openApp: 'Chat Systems を開く',
    signingIn: ['サインインしています', '少々お待ちください。'],
    brokenSignIn: ['サインインを完了できませんでした', 'このサインイン用のリンクは正しくありません。'],
    failed: [
      'サインインを完了できませんでした',
      'サインインを完了できませんでした。もう一度お試しください。',
    ],
    backToSignIn: 'サインイン画面に戻る',
  },
};

const shown = () => [
  screen.getByRole('heading').textContent,
  screen.getByRole('heading').nextElementSibling?.textContent,
];

describe.each(['en', 'ja'] as const)('DesktopSsoPage in %s', (language) => {
  const w = words[language];

  beforeEach(async () => {
    typed.mockReset();
    requestPasskey.mockReset();
    vi.unstubAllGlobals();
    await i18n.changeLanguage(language);
  });

  afterEach(async () => {
    vi.unstubAllGlobals();
    await i18n.changeLanguage('en');
  });

  it('says a link that was tampered with is broken', () => {
    renderAt(`/sso/desktop?code=${CODE}&nonce=x`, 'handoff');
    expect(shown()).toEqual(w.broken);
  });

  it('sends the person back to the app', () => {
    renderAt(`/sso/desktop?code=${CODE}&nonce=${NONCE}`, 'handoff');
    expect(shown()).toEqual(w.handoff);
    expect(screen.getByTestId('sso-open-app')).toHaveTextContent(w.openApp);
  });

  it('says it is signing in while the code is traded', () => {
    typed.mockReturnValue(new Promise(() => {}));
    renderAt(`/sso/complete?code=${CODE}`, 'complete');
    expect(shown()).toEqual(w.signingIn);
  });

  it('says a sign-in link is broken, with a way back', () => {
    renderAt('/sso/complete?code=x', 'complete');
    expect(shown()).toEqual(w.brokenSignIn);
    expect(screen.getByRole('link', { name: w.backToSignIn })).toBeInTheDocument();
  });

  it('says the sign-in did not finish when the server gives no reason', async () => {
    typed.mockRejectedValue(undefined);
    renderAt(`/sso/complete?code=${CODE}`, 'complete');
    await screen.findByText(w.failed[1]);
    expect(shown()).toEqual(w.failed);
  });

  it('shows the reason the server gave as text', async () => {
    const hostile = '<img src=x onerror="alert(1)"> {{name}}';
    typed.mockRejectedValue(new Error(hostile));
    renderAt(`/sso/complete?code=${CODE}`, 'complete');
    await screen.findByText(hostile);
    expect(shown()).toEqual([w.failed[0], hostile]);
    expect(document.querySelector('[onerror]')).toBeNull();
  });

  it('says a browser without passkeys cannot use one', () => {
    vi.stubGlobal('PublicKeyCredential', undefined);
    renderAt(`/passkey/desktop?nonce=${NONCE}`, 'passkey');
    expect(shown()).toEqual(w.noPasskeys);
  });

  it('offers a passkey, and says so when it fails without a reason', async () => {
    vi.stubGlobal('PublicKeyCredential', function PublicKeyCredential() {});
    typed.mockRejectedValue(undefined);
    renderAt(`/passkey/desktop?nonce=${NONCE}`, 'passkey');
    expect(shown()).toEqual(w.passkey);
    expect(screen.getByTestId('desktop-passkey')).toHaveTextContent(w.usePasskey);

    fireEvent.click(screen.getByTestId('desktop-passkey'));

    expect(await screen.findByRole('alert')).toHaveTextContent(w.passkeyFailed);
  });
});
