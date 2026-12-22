import { lazy, Suspense, useEffect } from 'react';
import { Spinner } from '@/shared/components/Spinner/Spinner';
import { BrowserRouter, Routes, Route, Navigate, Outlet } from 'react-router';
import { QueryClientProvider } from '@tanstack/react-query';
import { ReactQueryDevtools } from '@tanstack/react-query-devtools';
import { queryClient } from '@/lib/queryClient';
import { useWebSocketQuerySync } from '@/lib/wsQuerySync';
import { useInstanceStore } from '@/stores/instances';
import { ErrorBoundary } from '@/shared/components/ErrorBoundary';
import { Toaster } from '@/shared/components/Toast';
import { RailHint, TooltipLayer } from '@/shared/components/Tooltip';
import { NotificationStream } from '@/features/notifications';
import { HuddleController } from '@/features/huddle';
import { logger } from '@/lib/logger';
import { isSessionExpired } from '@/lib/errors';
import { registerWorker } from '@/lib/push';
import { applyLanguage } from '@/lib/i18n';
import { useEmptyRailWhenSignedOut, useReportOtherServers } from '@/lib/desktopRail';
import NewVersionBanner from '@/features/instance/NewVersionBanner';
import ServerSupportBanner from '@/features/instance/ServerSupportBanner';
import { AppLinks } from '@/features/instance/AppLinks';
import { PhonePush } from '@/features/instance/PhonePush';

const Router = BrowserRouter;

const AddInstancePage = lazy(() => import('@/pages/AddInstancePage'));
const SetupPage = lazy(() => import('@/pages/SetupPage'));
const CompleteRegistrationPage = lazy(() => import('@/pages/CompleteRegistrationPage'));
const WorkspacePage = lazy(() => import('@/pages/WorkspacePage'));
const ResetPasswordPage = lazy(() => import('@/pages/ResetPasswordPage'));
const EmailCodePage = lazy(() => import('@/pages/EmailCodePage'));
const DesktopSsoPage = lazy(() => import('@/pages/DesktopSsoPage'));
const InstanceAdminPage = lazy(() => import('@/pages/InstanceAdminPage'));
const AppConnectCallbackPage = lazy(() => import('@/pages/AppConnectCallbackPage'));

function SplashScreen({ height = 'h-screen' }: { height?: string }) {
  return (
    <div className={`${height} flex flex-col items-center justify-center bg-app`}>
      <div className="w-12 h-12 rounded-2xl bg-purple-600 flex items-center justify-center text-2xl font-bold text-white mb-4">
        C
      </div>
      <Spinner className="text-accent" />
    </div>
  );
}

function ProtectedRoute({ children }: { children: React.ReactNode }) {
  const hydrated = useInstanceStore((s) => s.hydrated);
  const instances = useInstanceStore((s) => s.instances);

  if (!hydrated) return <SplashScreen />;
  if (instances.length === 0) return <Navigate to="/add-instance" replace />;
  return <>{children}</>;
}

function SignedInLayout() {
  return (
    <ProtectedRoute>
      <div className="h-dvh flex flex-col bg-app pt-safe">
        <NewVersionBanner />
        <ServerSupportBanner />
        <div className="flex-1 min-h-0 flex flex-col">
          <Suspense fallback={<SplashScreen height="flex-1" />}>
            <Outlet />
          </Suspense>
        </div>
      </div>
    </ProtectedRoute>
  );
}

function AppContent() {
  const { hydrated, restoreInstances, instances } = useInstanceStore();

  useEffect(() => {
    void restoreInstances();
    // Registering is not subscribing and shows no prompt: the worker has to be
    // in place before anybody clicks the button, or the first click fails.
    void registerWorker();
  }, [restoreInstances]);

  useEffect(() => {
    const onError = (event: ErrorEvent) => {
      logger.error('App', 'window.error', event.error ?? event.message);
    };
    const onUnhandledRejection = (event: PromiseRejectionEvent) => {
      if (isSessionExpired(event.reason)) return;
      logger.error('App', 'window.unhandledrejection', event.reason);
    };
    window.addEventListener('error', onError);
    window.addEventListener('unhandledrejection', onUnhandledRejection);
    return () => {
      window.removeEventListener('error', onError);
      window.removeEventListener('unhandledrejection', onUnhandledRejection);
    };
  }, []);

  useWebSocketQuerySync();
  useEmptyRailWhenSignedOut();
  useReportOtherServers();

  const signedIn = instances.length > 0;
  useEffect(() => {
    if (hydrated && !signedIn) void applyLanguage(null);
  }, [hydrated, signedIn]);

  if (!hydrated) {
    return <SplashScreen />;
  }

  return (
    <Router>
      <NotificationStream />
      <HuddleController />
      <AppLinks />
      <PhonePush />
      <Suspense fallback={<SplashScreen />}>
        <Routes>
          <Route path="/add-instance" element={<AddInstancePage />} />
          <Route path="/setup" element={<SetupPage />} />
          <Route path="/invite/:token" element={<CompleteRegistrationPage />} />
          <Route path="/complete-registration" element={<CompleteRegistrationPage />} />
          <Route path="/forgot-password" element={<ResetPasswordPage />} />
          <Route path="/sign-in/code" element={<EmailCodePage />} />
          <Route path="/sso/desktop" element={<DesktopSsoPage step="handoff" />} />
          <Route path="/sso/complete" element={<DesktopSsoPage step="complete" />} />
          <Route path="/passkey/desktop" element={<DesktopSsoPage step="passkey" />} />
          <Route path="/reset-password" element={<ResetPasswordPage />} />
          <Route element={<SignedInLayout />}>
            <Route path="/oauth/apps/callback" element={<AppConnectCallbackPage />} />
            <Route path="/app/admin" element={<InstanceAdminPage />} />
            <Route path="/app/:workspaceId/c/:conversationId/:messageId" element={<WorkspacePage />} />
            <Route path="/app/:workspaceId/c/:conversationId" element={<WorkspacePage />} />
            <Route path="/app/:workspaceId/unreads" element={<WorkspacePage />} />
            <Route path="/app/:workspaceId/threads" element={<WorkspacePage />} />
            <Route path="/app/:workspaceId/people" element={<WorkspacePage />} />
            <Route path="/app/:workspaceId/lists/:listId" element={<WorkspacePage />} />
            <Route path="/app/:workspaceId/:channelId/:messageId" element={<WorkspacePage />} />
            <Route path="/app/:workspaceId/:channelId" element={<WorkspacePage />} />
            <Route path="/app/:workspaceId?" element={<WorkspacePage />} />
          </Route>
          <Route
            path="/"
            element={<Navigate to={instances.length === 0 ? '/add-instance' : '/app'} replace />}
          />
          <Route
            path="/login"
            element={<Navigate to={instances.length === 0 ? '/add-instance' : '/app'} replace />}
          />
          <Route path="*" element={<Navigate to="/app" replace />} />
        </Routes>
      </Suspense>
    </Router>
  );
}

export default function App() {
  return (
    <ErrorBoundary>
      <QueryClientProvider client={queryClient}>
        <AppContent />
        <Toaster />
        <TooltipLayer />
        <RailHint />
        <ReactQueryDevtools initialIsOpen={false} />
      </QueryClientProvider>
    </ErrorBoundary>
  );
}
