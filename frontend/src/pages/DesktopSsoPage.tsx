import { useEffect, useRef, useState, type ReactNode } from 'react';
import { Link, useSearchParams } from 'react-router';
import { useTranslation } from 'react-i18next';
import { Fingerprint, KeyRound } from 'lucide-react';
import { Spinner } from '@/shared/components/Spinner/Spinner';
import { Button } from '@/shared/components/Button/Button';
import { buttonStyles } from '@/shared/components/Button/buttonStyles';
import { ROUTES } from '@/shared/constants';
import { instanceManager } from '@/lib/instances';
import { toUserMessage } from '@/lib/errors';
import { openUrl, replacePage } from '@/lib/pageLocation';
import { passkeysSupported, requestPasskey, wasCancelled } from '@/lib/webauthn';

const TOKEN = /^[A-Za-z0-9_-]{16,128}$/;

interface Props {
  step: 'handoff' | 'complete' | 'passkey';
}

export default function DesktopSsoPage({ step }: Props) {
  const [params] = useSearchParams();
  const code = params.get('code') ?? '';
  const nonce = params.get('nonce') ?? '';
  if (step === 'passkey') return <Passkey nonce={nonce} />;
  return step === 'handoff' ? <Handoff code={code} nonce={nonce} /> : <Complete code={code} />;
}

function Shell({ title, subtitle, children }: { title: string; subtitle: string; children?: ReactNode }) {
  return (
    <div className="min-h-screen bg-gradient-to-br from-app via-accent-deep to-app flex items-center justify-center p-4">
      <div className="w-full max-w-md text-center">
        <div className="inline-flex items-center justify-center w-16 h-16 bg-purple-600 rounded-2xl mb-4">
          <KeyRound className="w-8 h-8 text-white" />
        </div>
        <h1 className="text-3xl font-bold text-fg">{title}</h1>
        <p className="text-muted mt-2">{subtitle}</p>
        {children && <div className="mt-8 flex flex-col items-center gap-4">{children}</div>}
      </div>
    </div>
  );
}

function BrokenLink() {
  const { t } = useTranslation('auth');
  return <Shell title={t('sso.brokenLink.title')} subtitle={t('sso.brokenLink.body')} />;
}

function Passkey({ nonce }: { nonce: string }) {
  const { t } = useTranslation('auth');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  if (!TOKEN.test(nonce)) return <BrokenLink />;
  if (!passkeysSupported()) {
    return <Shell title={t('sso.noPasskeys.title')} subtitle={t('sso.noPasskeys.body')} />;
  }

  const signIn = async () => {
    setBusy(true);
    setError(null);
    try {
      const api = instanceManager.get(window.location.origin).api;
      const challenge = await api.typed((c) => c.POST('/auth/passkeys/sign-in/start'), { anonymous: true });
      const credential = await requestPasskey(challenge.options);
      const { code } = await api.typed(
        (c) =>
          c.POST('/auth/passkeys/sign-in/desktop', {
            body: { challenge_id: challenge.challenge_id, credential },
          }),
        { anonymous: true },
      );
      replacePage(`/sso/desktop?code=${encodeURIComponent(code)}&nonce=${encodeURIComponent(nonce)}`);
    } catch (err) {
      if (!wasCancelled(err)) setError(toUserMessage(err, t('sso.passkey.failed')));
      setBusy(false);
    }
  };

  return (
    <Shell title={t('signIn.passkey')} subtitle={t('sso.passkey.body')}>
      {error && (
        <p className="text-sm text-danger" role="alert">
          {error}
        </p>
      )}
      <Button
        variant="primary"
        onClick={() => void signIn()}
        loading={busy}
        icon={<Fingerprint className="h-4 w-4" />}
        data-qa="desktop-passkey"
      >
        {t('sso.passkey.use')}
      </Button>
    </Shell>
  );
}

function Handoff({ code, nonce }: { code: string; nonce: string }) {
  const { t } = useTranslation('auth');
  const valid = TOKEN.test(code) && TOKEN.test(nonce);
  const appUrl = `chat-systems://sso?code=${code}&nonce=${nonce}`;

  useEffect(() => {
    if (valid) openUrl(appUrl);
  }, [valid, appUrl]);

  if (!valid) return <BrokenLink />;

  return (
    <Shell title={t('sso.handoff.title')} subtitle={t('sso.handoff.body')}>
      <a href={appUrl} className={buttonStyles({ variant: 'primary' })} data-qa="sso-open-app">
        {t('sso.handoff.open')}
      </a>
    </Shell>
  );
}

function Complete({ code }: { code: string }) {
  const { t } = useTranslation('auth');
  const [error, setError] = useState<string | null>(TOKEN.test(code) ? null : t('sso.complete.brokenLink'));
  const started = useRef(false);

  useEffect(() => {
    if (started.current || !TOKEN.test(code)) return;
    started.current = true;
    instanceManager
      .get(window.location.origin)
      .api.typed((c) => c.POST('/auth/oidc/exchange', { body: { code } }), { anonymous: true })
      .then(({ landing }) => {
        const path = landing.startsWith('/') && !landing.startsWith('//') ? landing : ROUTES.app;
        replacePage(`${path}${path.includes('?') ? '&' : '?'}sso=1`);
      })
      .catch((err: unknown) => setError(toUserMessage(err, t('sso.complete.failed'))));
  }, [code, t]);

  if (error) {
    return (
      <Shell title={t('sso.complete.failedTitle')} subtitle={error}>
        <Link to={ROUTES.addInstance} className="text-accent hover:text-accent-soft text-sm">
          {t('backToSignIn')}
        </Link>
      </Shell>
    );
  }

  return (
    <Shell title={t('sso.complete.title')} subtitle={t('sso.complete.body')}>
      <Spinner className="text-accent" />
    </Shell>
  );
}
