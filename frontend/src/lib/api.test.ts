import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from './api';
import { ApiError } from './errors';
import { useServerSupportStore } from '@/stores/serverSupport';
import i18n from '@/lib/i18n';

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeResponse(status: number, body: unknown = {}): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });
}

function requested(input: string | URL | Request, init?: RequestInit) {
  const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
  const method = init?.method ?? (input instanceof Request ? input.method : 'GET');
  return { url, method };
}

function urlOf(call: unknown[]): string {
  return requested(call[0] as string | URL | Request, call[1] as RequestInit | undefined).url;
}

function isRefreshCall(call: unknown[]): boolean {
  const { url, method } = requested(call[0] as string | URL | Request, call[1] as RequestInit | undefined);
  return url.endsWith('/auth/refresh') && method === 'POST';
}

const flush = () => new Promise<void>((r) => setTimeout(r, 0));

describe('ApiClient single-flight refresh', () => {
  let fetchMock: ReturnType<typeof vi.fn>;

  beforeEach(() => {
    fetchMock = vi.fn();
    vi.stubGlobal('fetch', fetchMock);
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it('issues exactly ONE POST /auth/refresh when two requests 401 concurrently, then retries both', async () => {
    const client = new ApiClient('http://api.test');

    const firstGet = deferred<Response>();
    const secondGet = deferred<Response>();
    const refreshCall = deferred<Response>();
    const firstRetry = deferred<Response>();
    const secondRetry = deferred<Response>();

    fetchMock.mockImplementation((input: string | URL | Request, init?: RequestInit) => {
      const { url, method } = requested(input, init);
      if (url.endsWith('/auth/refresh') && method === 'POST') {
        return refreshCall.promise;
      }
      if (url.endsWith('/users/me')) {
        return fetchMock.mock.calls.filter((c) => urlOf(c).endsWith('/users/me')).length === 1
          ? firstGet.promise
          : firstRetry.promise;
      }
      if (url.endsWith('/workspaces')) {
        return fetchMock.mock.calls.filter((c) => urlOf(c).endsWith('/workspaces')).length === 1
          ? secondGet.promise
          : secondRetry.promise;
      }
      throw new Error(`unexpected fetch: ${method} ${url}`);
    });

    const p1 = client.typed((c) => c.GET('/users/me'));
    const p2 = client.typed((c) => c.GET('/workspaces'));
    await flush();

    firstGet.resolve(makeResponse(401));
    secondGet.resolve(makeResponse(401));
    await flush();

    const refreshCalls = fetchMock.mock.calls.filter(isRefreshCall);
    expect(refreshCalls.length).toBe(1);

    refreshCall.resolve(makeResponse(200, { ok: true }));
    await flush();

    firstRetry.resolve(makeResponse(200, { id: 'a' }));
    secondRetry.resolve(makeResponse(200, { id: 'b' }));

    await expect(p1).resolves.toMatchObject({ id: 'a' });
    await expect(p2).resolves.toMatchObject({ id: 'b' });

    const refreshCallsAfter = fetchMock.mock.calls.filter(isRefreshCall);
    expect(refreshCallsAfter.length).toBe(1);
  });

  it('allows a fresh refresh on a later 401 after the in-flight one has settled', async () => {
    const client = new ApiClient('http://api.test');

    let getN = 0;
    let refreshN = 0;
    fetchMock.mockImplementation((input: string | URL | Request, init?: RequestInit) => {
      const { url, method } = requested(input, init);
      if (url.endsWith('/auth/refresh') && method === 'POST') {
        refreshN += 1;
        return Promise.resolve(makeResponse(200, { ok: true }));
      }
      if (url.endsWith('/users/me')) {
        getN += 1;
        return Promise.resolve(getN % 2 === 1 ? makeResponse(401) : makeResponse(200, { id: getN }));
      }
      throw new Error(`unexpected fetch: ${method} ${url}`);
    });

    await expect(client.typed((c) => c.GET('/users/me'))).resolves.toMatchObject({ id: 2 });
    await expect(client.typed((c) => c.GET('/users/me'))).resolves.toMatchObject({ id: 4 });

    expect(refreshN).toBe(2);
  });

  it('surfaces a 401 ApiError and calls onSessionExpired when refresh fails', async () => {
    const client = new ApiClient('http://api.test');
    const onExpired = vi.fn();
    client.onSessionExpired = onExpired;

    fetchMock.mockImplementation((input: string | URL | Request, init?: RequestInit) => {
      const { url, method } = requested(input, init);
      if (url.endsWith('/auth/refresh') && method === 'POST') {
        return Promise.resolve(makeResponse(401));
      }
      return Promise.resolve(makeResponse(401));
    });

    await expect(client.typed((c) => c.GET('/users/me'))).rejects.toBeInstanceOf(ApiError);
    expect(onExpired).toHaveBeenCalledTimes(1);

    const refreshCalls = fetchMock.mock.calls.filter(isRefreshCall);
    expect(refreshCalls.length).toBe(1);
  });

  it('treats a 401 from an anonymous call as the answer, without refreshing or expiring a session', async () => {
    const client = new ApiClient('http://api.test');
    const onExpired = vi.fn();
    client.onSessionExpired = onExpired;

    fetchMock.mockImplementation(() =>
      Promise.resolve(makeResponse(401, { error: 'Invalid email or password' })),
    );

    await expect(
      client.typed((c) => c.POST('/auth/login', { body: { email: 'a@b.test', password: 'wrong' } }), {
        anonymous: true,
      }),
    ).rejects.toMatchObject({ status: 401, message: 'Invalid email or password' });
    expect(onExpired).not.toHaveBeenCalled();
    expect(fetchMock.mock.calls.filter(isRefreshCall)).toHaveLength(0);
  });
});

describe('ApiClient and the server version', () => {
  let fetchMock: ReturnType<typeof vi.fn>;

  beforeEach(() => {
    fetchMock = vi.fn();
    vi.stubGlobal('fetch', fetchMock);
    useServerSupportStore.setState({ problems: {} });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it('asks for every route under /api/v1', async () => {
    const client = new ApiClient('http://api.test');
    fetchMock.mockResolvedValue(makeResponse(200, { name: 'Chat' }));

    await client.typed((c) => c.GET('/instance/info'), { anonymous: true });

    expect(urlOf(fetchMock.mock.calls[0])).toBe('http://api.test/api/v1/instance/info');
  });

  it('says the server needs a newer app when it answers 426', async () => {
    const client = new ApiClient('http://api.test');
    fetchMock.mockResolvedValue(
      makeResponse(426, { error: 'This server needs a newer app', min_client_version: '6.0.0' }),
    );

    await expect(client.typed((c) => c.GET('/users/me'))).rejects.toMatchObject({
      status: 426,
      message: 'This server needs a newer app: Chat Systems 6.0.0 or later.',
    });
    expect(useServerSupportStore.getState().problems['http://api.test']).toEqual({
      kind: 'needsNewerApp',
      minVersion: '6.0.0',
    });
  });

  it('says the server is too old when it has no /api/v1 but answers at the old path', async () => {
    const client = new ApiClient('http://api.test');
    fetchMock.mockImplementation((input: string | URL | Request) => {
      const url = requested(input).url;
      if (url === 'http://api.test/api/instance/info')
        return Promise.resolve(makeResponse(200, { name: 'Old' }));
      return Promise.resolve(new Response('', { status: 404 }));
    });

    await expect(client.typed((c) => c.GET('/instance/info'), { anonymous: true })).rejects.toMatchObject({
      status: 404,
      message: 'This server runs an older Chat Systems. This app needs 5.0 or later there.',
    });
    expect(useServerSupportStore.getState().problems['http://api.test']).toEqual({ kind: 'serverTooOld' });
  });

  it('keeps a 404 with a reason as it is, without asking the old path', async () => {
    const client = new ApiClient('http://api.test');
    fetchMock.mockResolvedValue(makeResponse(404, { error: 'Channel not found' }));

    await expect(client.typed((c) => c.GET('/users/me'))).rejects.toMatchObject({
      status: 404,
      message: 'Channel not found',
    });
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(useServerSupportStore.getState().problems).toEqual({});
  });

  it('says the server is too old when a request to another server never gets an answer', async () => {
    const client = new ApiClient('http://api.test');
    fetchMock.mockImplementation((input: string | URL | Request) => {
      const url = requested(input).url;
      if (url === 'http://api.test/api/instance/info')
        return Promise.resolve(makeResponse(200, { name: 'Old' }));
      return Promise.reject(new TypeError('Failed to fetch'));
    });

    await expect(client.typed((c) => c.GET('/users/me'))).rejects.toMatchObject({
      message: 'This server runs an older Chat Systems. This app needs 5.0 or later there.',
    });
  });
});

describe('ApiClient and the server version in Japanese', () => {
  let fetchMock: ReturnType<typeof vi.fn>;

  beforeEach(async () => {
    fetchMock = vi.fn();
    vi.stubGlobal('fetch', fetchMock);
    useServerSupportStore.setState({ problems: {} });
    await i18n.changeLanguage('ja');
  });

  afterEach(async () => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    await i18n.changeLanguage('en');
  });

  it('says the server needs a newer app when it answers 426', async () => {
    const client = new ApiClient('http://api.test');
    fetchMock.mockResolvedValue(
      makeResponse(426, { error: 'This server needs a newer app', min_client_version: '6.0.0' }),
    );

    await expect(client.typed((c) => c.GET('/users/me'))).rejects.toMatchObject({
      status: 426,
      message: 'このサーバーには新しいアプリが必要です（Chat Systems 6.0.0 以降）。',
    });
  });

  it('says the server is too old when it has no /api/v1 but answers at the old path', async () => {
    const client = new ApiClient('http://api.test');
    fetchMock.mockImplementation((input: string | URL | Request) => {
      const url = requested(input).url;
      if (url === 'http://api.test/api/instance/info')
        return Promise.resolve(makeResponse(200, { name: 'Old' }));
      return Promise.resolve(new Response('', { status: 404 }));
    });

    await expect(client.typed((c) => c.GET('/instance/info'), { anonymous: true })).rejects.toMatchObject({
      status: 404,
      message:
        'このサーバーの Chat Systems は古いバージョンです。このアプリを使うには、サーバー側が 5.0 以降である必要があります。',
    });
  });
});

describe.each([
  ['en', 'The connection dropped', 'The server did not answer', 'Upload failed'],
  ['ja', '接続が切れました', 'サーバーから応答がありませんでした', 'アップロードに失敗しました'],
])('an upload that fails (%s)', (language, dropped, noAnswer, failed) => {
  type Outcome = { status: number; response: unknown } | 'drop';
  let outcome: Outcome = 'drop';

  class FakeXhr {
    status = 0;
    response: unknown = null;
    responseType = '';
    withCredentials = false;
    upload: { onprogress?: unknown } = {};
    onload: (() => void) | null = null;
    onerror: (() => void) | null = null;
    onabort: (() => void) | null = null;
    open() {}
    setRequestHeader() {}
    abort() {}
    send() {
      queueMicrotask(() => {
        if (outcome === 'drop') return this.onerror?.();
        this.status = outcome.status;
        this.response = outcome.response;
        this.onload?.();
      });
    }
  }

  beforeEach(async () => {
    vi.stubGlobal('XMLHttpRequest', FakeXhr);
    await i18n.changeLanguage(language);
  });

  afterEach(async () => {
    vi.unstubAllGlobals();
    await i18n.changeLanguage('en');
  });

  async function upload(result: Outcome) {
    outcome = result;
    const error = await new ApiClient()
      .uploadWithProgress('/files/upload/ws-1', new FormData(), () => {})
      .catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ApiError);
    return (error as ApiError).message;
  }

  it('says the connection dropped', async () => {
    expect(await upload('drop')).toBe(dropped);
  });

  it('says the server did not answer', async () => {
    expect(await upload({ status: 502, response: null })).toBe(noAnswer);
  });

  it('says the upload failed', async () => {
    expect(await upload({ status: 400, response: null })).toBe(failed);
  });

  it("keeps the server's own reason as it comes", async () => {
    const hostile = '<img src=x onerror="alert(1)"> {{name}}';
    expect(await upload({ status: 413, response: { error: hostile } })).toBe(hostile);
  });
});
