import { describe, it, expect, vi, afterEach } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { MemoryRouter } from 'react-router';
import type { DesktopShell } from '@/lib/desktopShell';
import i18n from '@/lib/i18n';
import { ApiError } from '@/lib/errors';
import AddInstancePage from './AddInstancePage';

const store = vi.hoisted(() => ({
  addInstance: vi.fn(),
  addInstanceWithPasskey: vi.fn(),
}));

vi.mock('@/stores/instances', () => ({
  useInstanceStore: () => ({
    addInstance: store.addInstance,
    addInstanceWithPasskey: store.addInstanceWithPasskey,
    instances: [],
    hydrated: true,
    loading: false,
    error: null,
    clearError: vi.fn(),
  }),
}));

const server = vi.hoisted(() => ({
  name: 'Northwind',
  emailCode: false,
  othersAllowed: true,
  none: false,
  pending: false,
}));
const phone = vi.hoisted(() => ({ app: false }));

vi.mock('@/lib/phoneApp', () => ({
  get inPhoneApp() {
    return phone.app;
  },
}));

vi.mock('@/features/instance/hooks/useInstanceInfo', () => ({
  useInstanceInfo: () =>
    server.pending
      ? { data: undefined, isError: false }
      : server.none
        ? { data: undefined, isError: true }
        : {
            data: {
              name: server.name,
              sso_enabled: true,
              email_code_sign_in: server.emailCode,
              setup_required: false,
              other_servers_allowed: server.othersAllowed,
            },
            isError: false,
          },
}));

function openInDesktop() {
  window.chatSystemsDesktop = {
    version: 1,
    reportWorkspaces: vi.fn(),
    notify: vi.fn(),
    onCommand: () => () => {},
  } satisfies DesktopShell;
}

function renderPage() {
  render(
    <MemoryRouter>
      <AddInstancePage />
    </MemoryRouter>,
  );
}

describe('AddInstancePage', () => {
  afterEach(async () => {
    delete window.chatSystemsDesktop;
    vi.unstubAllGlobals();
    store.addInstance.mockReset();
    store.addInstanceWithPasskey.mockReset();
    server.name = 'Northwind';
    server.emailCode = false;
    server.othersAllowed = true;
    server.none = false;
    server.pending = false;
    phone.app = false;
    await i18n.changeLanguage('en');
  });

  it('in the desktop app signs in to the server the window shows, without asking for it', () => {
    openInDesktop();
    renderPage();

    expect(screen.getByRole('heading', { name: 'Sign in to Northwind' })).toBeInTheDocument();
    expect(screen.queryByLabelText('Server URL')).not.toBeInTheDocument();
    expect(screen.queryByText('Advanced options')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Sign in' })).toBeInTheDocument();
    expect(screen.getByText('Sign in with SSO')).toBeInTheDocument();
  });

  it('in Japanese names the server as text, whatever it is called', async () => {
    server.name = '<img src=x onerror="alert(1)"> {{name}}';
    openInDesktop();
    await i18n.changeLanguage('ja');
    renderPage();

    expect(
      screen.getByRole('heading', { name: '<img src=x onerror="alert(1)"> {{name}} にサインイン' }),
    ).toBeInTheDocument();
    expect(document.querySelector('img[src="x"]')).toBeNull();
    expect(screen.getByRole('button', { name: 'サインイン' })).toBeInTheDocument();
  });

  it('in a browser lets you pick the server to connect to', () => {
    renderPage();

    expect(screen.getByRole('heading', { name: 'Welcome to Chat Systems' })).toBeInTheDocument();
    expect(screen.getByLabelText('Server URL')).toHaveValue(window.location.origin);
    expect(screen.getByRole('button', { name: 'Connect' })).toBeInTheDocument();
  });

  it('in a browser signs in only to this server when it lets nobody connect to others', () => {
    server.othersAllowed = false;
    renderPage();

    expect(screen.getByRole('heading', { name: 'Welcome to Chat Systems' })).toBeInTheDocument();
    expect(screen.queryByLabelText('Server URL')).not.toBeInTheDocument();
    expect(screen.queryByText('Advanced options')).not.toBeInTheDocument();

    fireEvent.change(screen.getByLabelText('Email'), { target: { value: 'ana@chat.example' } });
    fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'secret' } });
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
    expect(store.addInstance).toHaveBeenCalledWith(
      window.location.origin,
      'ana@chat.example',
      'secret',
      undefined,
      undefined,
    );
  });

  it('on a page no server serves, asks which server and offers it an emailed code', () => {
    server.none = true;
    renderPage();

    expect(screen.getByLabelText('Server URL')).toHaveValue('');
    expect(screen.queryByRole('link', { name: 'Email me a sign-in code' })).not.toBeInTheDocument();
    expect(screen.queryByText('Sign in with SSO')).not.toBeInTheDocument();

    fireEvent.change(screen.getByLabelText('Server URL'), { target: { value: 'https://chat.example' } });
    expect(screen.getByRole('link', { name: 'Email me a sign-in code' })).toBeInTheDocument();
    expect(screen.queryByRole('link', { name: 'Forgot password?' })).not.toBeInTheDocument();

    fireEvent.change(screen.getByLabelText('Email'), { target: { value: 'ana@chat.example' } });
    fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'secret' } });
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
    expect(store.addInstance).toHaveBeenCalledWith(
      'https://chat.example',
      'ana@chat.example',
      'secret',
      undefined,
      undefined,
    );
  });

  it('in the phone app asks which server at once, since nothing serves the app', () => {
    phone.app = true;
    server.pending = true;
    vi.stubGlobal('PublicKeyCredential', function PublicKeyCredential() {});
    renderPage();

    expect(screen.getByLabelText('Server URL')).toHaveValue('');
    expect(screen.queryByRole('button', { name: 'Sign in with a passkey' })).not.toBeInTheDocument();
    expect(screen.queryByRole('link', { name: 'Forgot password?' })).not.toBeInTheDocument();
  });

  it('offers an emailed code only where the server sends them', () => {
    renderPage();
    expect(screen.queryByRole('link', { name: 'Email me a sign-in code' })).not.toBeInTheDocument();

    server.emailCode = true;
    renderPage();
    expect(screen.getByRole('link', { name: 'Email me a sign-in code' })).toHaveAttribute(
      'href',
      '/sign-in/code',
    );
  });

  it('signs in with a passkey and no email when the browser can make one', async () => {
    vi.stubGlobal('PublicKeyCredential', function PublicKeyCredential() {});
    store.addInstanceWithPasskey.mockResolvedValue(undefined);
    renderPage();

    fireEvent.click(screen.getByRole('button', { name: 'Sign in with a passkey' }));

    await waitFor(() =>
      expect(store.addInstanceWithPasskey).toHaveBeenCalledWith(window.location.origin, undefined),
    );
  });

  it('offers no passkey where the browser has none, or in a desktop app too old to hand it over', () => {
    renderPage();
    expect(screen.queryByRole('button', { name: 'Sign in with a passkey' })).not.toBeInTheDocument();

    vi.stubGlobal('PublicKeyCredential', function PublicKeyCredential() {});
    openInDesktop();
    renderPage();
    expect(screen.queryByRole('button', { name: 'Sign in with a passkey' })).not.toBeInTheDocument();
  });

  it('in the desktop app sends the passkey to the system browser', () => {
    openInDesktop();
    const startPasskey = vi.fn();
    window.chatSystemsDesktop = { ...window.chatSystemsDesktop!, startPasskey };
    renderPage();

    fireEvent.click(screen.getByRole('button', { name: 'Sign in with a passkey' }));

    expect(startPasskey).toHaveBeenCalled();
    expect(store.addInstanceWithPasskey).not.toHaveBeenCalled();
  });

  it('after the password, lets a passkey stand in for the code', async () => {
    vi.stubGlobal('PublicKeyCredential', function PublicKeyCredential() {});
    store.addInstance.mockRejectedValue(new ApiError(409, 'totp_or_passkey_required'));
    store.addInstanceWithPasskey.mockResolvedValue(undefined);
    renderPage();

    fireEvent.change(screen.getByLabelText('Email'), { target: { value: 'ana@example.com' } });
    fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'correct horse' } });
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }));

    fireEvent.click(await screen.findByRole('button', { name: 'Use a passkey instead' }));

    await waitFor(() =>
      expect(store.addInstanceWithPasskey).toHaveBeenCalledWith(window.location.origin, {
        email: 'ana@example.com',
        password: 'correct horse',
      }),
    );
  });
});
