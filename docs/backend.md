# Backend

Three processes over one codebase, sharing a Postgres database, a Redis instance and
the crates under `shared/`:

| Process | Port | Role | Replicas |
|---|---|---|---|
| **`chat-api`** | 3000 | Stateless REST API. Owns the migrations, applied at startup. | scale freely |
| **`chat-worker`** | 3005 | Background consumers: outgoing webhooks, reminders, notifications, huddle history, ending huddles nobody joined, call ringing, analytics rollup, scheduled messages, email delivery, event outbox relay, text extraction from files, custom responses. Serves only `/livez`, `/readyz`, `/metrics`. | scale freely |
| **`chat-realtime`** | 3004 | WebSocket gateway. | scale freely |
| **`chat-push-relay`** | 3100 | The push relay for the phone apps, run by the publisher, not by each instance. Holds the APNs and FCM credentials and forwards what a server hands it. Serves `POST /v1/push` and `/livez`. | one, or more behind a balancer |

`chat-api` serves an OpenAPI document at `/api/v1/openapi.json`, generated from the handlers
themselves, and the frontend's `src/api/schema.d.ts` is generated from that. Every feature
is on it except the SCIM provisioning API (its own standard, its own error format) and the
OIDC redirects; the SCIM *token* routes an instance admin uses are on it. The
route tables below are hand-maintained and kept only as a narrative overview; where the two
disagree, the document is right.

`chat-api` and `chat-worker` are two binaries over the same library crate
(`backend/api`), so they share `AppState`, config and every repo.

**Why the worker is separate.** The consumers used to be driven by Redis pub/sub, which
delivers a copy to *every* subscriber. Running them inside the API meant a second API
replica produced a second notification row, a second outgoing webhook POST and a second
reminder — so the API tier could not actually be replicated despite being stateless.
Moving them into one process fixed that. The worker itself scales because every
consumer now reads through a Redis Streams consumer group — each event reaches exactly
one replica — or claims its row with `FOR UPDATE SKIP LOCKED` first. Delivery is
at-least-once, so the side effects are idempotent on their own: partial unique indexes
make a duplicate mention or call notification impossible, and outgoing webhooks claim
`(hook_id, event_id)` before they POST. A consumer whose database call fails before it has
done anything leaves the event unacknowledged, and it is tried up to five times over about
four to six minutes. The huddle and link preview consumers acknowledge regardless. A message
deleted in the meantime is neither notified nor sent to a webhook.

## Architecture & Rationale

### Why this stack

- **Rust + Axum.** A chat backend is mostly fan-out and connection handling; Rust gives
  predictable latency and memory with no GC pauses, and Axum is a thin, `tower`-based
  layer over `hyper` that composes middleware cleanly.
- **Two binaries, not one.** The REST API is request/response and **stateless**; the
  WebSocket gateway is long-lived and **connection-stateful**. Splitting them lets each
  scale and fail independently — you can run many api replicas and many realtime nodes.
- **Redis as the bus, Postgres as the ledger.** The api never talks to sockets directly.
  A durable event (message, reaction, membership, ring) is written to `event_outbox` in
  the same transaction as the row it describes, then appended to the workspace's Redis
  Stream (`stream:ws:{id}`) and published live; a relay in the worker re-sends anything
  the fast path missed. Every realtime node reads the live channel and pushes to *its*
  connected clients, and a reconnecting client replays the stream from its cursor. The
  worker's consumers read the streams through consumer groups, so each event reaches
  exactly one replica. Redis also backs presence (TTL-keyed per node, self-healing) and
  rate-limit counters. It runs with `maxmemory-policy noeviction`: a full Redis refuses the
  write and the outbox keeps the event, where a policy that evicts could drop a stream of
  unhandled events or a session revocation without an error anywhere
  ([RUNBOOK, *Redis memory*](./RUNBOOK.md#redis-memory)). The gateway originates two
  durable events itself, a huddle join and a leave, and writes each to `event_outbox`
  before it appends it, so the relay covers them too.
- **PostgreSQL + sqlx.** Every query is a `sqlx::query!` macro checked against the schema
  at compile time (the committed `.sqlx/` cache makes that work without a database, which
  is how the image builds); fully parameterized, soft deletes, partial indexes, and for
  search a GIN full-text index, a pg_bigm index for a word inside other text and a trigram
  index for near misses. pg_bigm is not in the official image, so the stack runs its own
  (`docker/postgres`). Migrations run automatically on api startup (`sqlx::migrate!`).
- **Boring libraries for boring problems.** `object_store` for local disk and S3, `garde`
  for request validation, `askama` for email templates, `utoipa` for the OpenAPI document,
  `ts-rs` for the WebSocket frame types, `ipnet` for proxy trust, `backon` for retries.
  Each replaced a hand-rolled version that had accumulated its own bugs.

### Feature-modular layering

Every feature under `api/src/` (`auth`, `workspace`, `conversations`, `messaging`, `files`,
`hooks`, `notifications`, `scheduled`, `later`, `groups`, `emoji`, `retention`, `export`, `analytics`,
`slack_import`, `scim`, `push`, `commands`, `huddle`, `admin`) follows the same shape, with
files added only where warranted:

| File | Responsibility |
|------|----------------|
| `routes.rs` | parse request, authorize the caller, delegate — no business logic, no SQL |
| `service.rs` | business logic / orchestration across repos |
| `repo.rs` | **all** SQL for the feature; the only place that touches the pool |
| `models.rs` | request/response and row types |
| `publisher.rs` / `consumer.rs` / `executor.rs` | Redis publish / background consumers / outbound execution |
| `storage.rs` | the `object_store`-backed file store (files) |

Rules that keep it from rotting: routes never write SQL, a feature never reaches into
another feature's repo or route file, and `AppState` (`state.rs`) is the single composition
root wired in `main.rs`. CI checks the SQL rule with `.github/scripts/check-route-sql.sh` and
the route-file rule with `.github/scripts/check-route-imports.sh`; outside the feature that
owns it, only `openapi.rs` and `lib.rs` name a route file, to wire the routers, and the tests in
`http_tests/`.

### Cross-cutting concerns

- **Auth.** Argon2id password hashing, run on the blocking pool (`spawn_blocking`) so it never
  stalls a runtime worker; Ed25519-signed (EdDSA) JWTs with an `access` /
  `refresh` token-type claim and a `kid` naming the key. `shared_common::session_keys` signs
  with the first of `JWT_SIGNING_KEYS` and verifies against every listed key; the gateway
  gets only `JWT_PUBLIC_KEYS`. Any other algorithm, a missing `kid` or an unlisted one is
  refused. Refresh tokens are DB-backed, single-use, and rotated. The links emailed for a
  password reset and an invite carry no JWT: each is 32 random bytes (43 characters,
  base64url) of which only the SHA-256 is stored, in `password_reset_tokens` and
  `invite_links`. A reset link is single-use, lives an hour and revokes all sessions. Auth cookies are `HttpOnly; SameSite=Lax`, and `Secure` whenever
  `PUBLIC_URL` is https.
- **Passkeys** (`auth/passkey*.rs`, `webauthn-rs`). The relying party is the host of
  `PUBLIC_URL` and its origin (any port on `localhost`), so a passkey belongs to one server and
  changing `PUBLIC_URL`'s host strands every passkey on it. A ceremony's state waits in Redis
  under `passkey:challenge:{id}` for two minutes and is taken on first use, so a replayed or a
  late answer finds nothing. The credential, its counter included, is a JSONB row in `passkeys`.
- **Emailed sign-in codes** (`auth/email_code*.rs`). One row per account in
  `email_sign_in_codes`: an Argon2 hash of six digits, good for ten minutes and five tries, a new
  code replacing the old. Every check claims a try first, so parallel guesses cannot go past
  five. The code stands in for the password only, so `second_factor` runs after it as after a
  password, and the code is spent when the whole sign-in is: a 409 for the TOTP step leaves it
  usable for the retry, and a passkey second step spends it when the passkey is accepted. Off
  while the instance has no SMTP, and switchable in `instance_settings`. Wrong codes are also
  counted per account for a day (`failures`, `failures_since`), which a new code does not reset:
  after 20 (`DAILY_CEILING`) every code is refused and none is sent until the day is over, so
  five tries a code times five codes a quarter-hour does not add up to ~960 guesses a day.
  Asking for a code answers as soon as the limits pass, and the lookup, hashing and sending run
  in a task of their own, so an active account and an unknown address take the same time.
- **Secrets at rest.** Connected apps' client secrets and tokens and TOTP secrets are sealed
  with ChaCha20-Poly1305 by `sealed/`, under a per-purpose key derived from `SECRETS_KEYS`
  (a list of `id:base64` keys, the first one current). Each row stores the key id beside the
  nonce; on start the API re-seals any row not on the current key (`sealed::reseal`), including
  rows 3.7.0 sealed under `JWT_SECRET`, which is read for nothing else. The setup token is an HMAC under the same keyring.
- **Authorization** is re-derived per request from the verified token (`auth.user_id`),
  never trusted from the body — and re-checked against the DB on every WebSocket
  subscribe/join.
- **Rate limiting.** A shared Redis fixed-window limiter (`rate_limit.rs`) guards auth
  endpoints (per-email and per-IP on login, the same under keys of its own on checking an emailed code so guessing codes does not lock the password out, per-email on forgot-password, per-email and per-IP on asking for a code) and incoming
  webhooks (per-token). A per-user `write_rate_limit` middleware caps write methods on the
  messaging and files routers (120 writes / 60s per user).
- **Error handling.** `AppError` (`shared/common`) maps to status codes; 500-class errors
  log detail but return an opaque body so internals/SQL never leak (with tests proving it).
- **Files.** `FileStorage` wraps an `object_store` backend (local disk or any S3-compatible store; the compose stack runs RustFS) and
  streams multipart uploads; downloads go through the authenticated `/api/v1/files/download`
  route, so the object store stays private and access is gated by channel membership —
  which covers direct messages, since a DM is a channel.
- **Validation.** Request DTOs derive `garde::Validate` with the rule declared on the
  field; a handler calls `req.validate()?` and a violation is a 422 with the field named.
- **Email.** Every email is an `email::message::Email` (subject, heading, paragraphs, an
  optional code, an optional button, notes, the footer's reason and unsubscribe link) with
  its strings in `locales/en.json` under `email.*`. `Email::render` writes a text part and
  an HTML part in one `askama` layout (`templates/email/layout.html`): the instance's icon
  (`INSTANCE_ICON_URL` over HTTPS, else the app's own when `PUBLIC_URL` is HTTPS) and name,
  the button with its link written out under it, and *This email was sent to … by …*.
  Emails are queued in `outbound_emails` inside the request and delivered by the worker with
  retries and backoff. Its `From` is a `lettre` mailbox built from `SMTP_FROM_NAME` and
  `SMTP_FROM_ADDRESS`, never a string parsed back, so any name works and is quoted or
  encoded as it needs; an address that is not one stops `chat-api` and `chat-worker` at
  start. Each one carries `Auto-Submitted: auto-generated` and a `Message-ID` made of its
  outbox row's id and the domain of `SMTP_FROM_ADDRESS`, the same on every retry. An email is in the reader's language (`text::reader_language`): their
  `preferences.language`, else, while that is `browser`, the first language the app has in
  the `Accept-Language` of the request that caused it (*Forgot password*, *Email me a code*),
  else English; the layout's `<html lang>` says which. An invite is in the language of the
  admin who sent it by the same rule, and sent again from the sign-in page it follows that
  request. The unsubscribe page follows the person the link names.
- **The API contract is generated.** Handlers carry `#[utoipa::path]`, the document is
  served at `/api/v1/openapi.json`, and the frontend's types and WebSocket frame union are
  generated from the backend; CI fails when either is stale.
- **Webhooks.** Outbound delivery is SSRF-hardened (scheme allow-list, DNS resolution with
  private/loopback/link-local/metadata-IP blocking, redirects disabled) and HMAC-signed.
  `WEBHOOK_ALLOW_PRIVATE_TARGETS` lets an operator lift the address check for outgoing
  webhooks, slash commands and apps' request URLs; link previews and Slack import files stay
  strict.

### Testing

Integration tests live in `api/src/http_tests/` and `realtime/src/tests/`. Each
`#[test_macros::db_test]` gives its test a database nobody else is touching and drives the
full Axum router via `tower::oneshot` — real middleware, real auth, real JSON — asserting
the authorization matrix per endpoint. Realtime tests use real Redis + Postgres and assert
the right frames reach the right subscribers.

**Where the databases come from.** Running all 45 migrations per test cost about 0.4s and
there are several hundred tests. The first test in a process builds a *template* database
instead — migrations once, behind an advisory lock so parallel test binaries do not race —
and every test after it clones the template with `CREATE DATABASE ... TEMPLATE`, which costs
about 0.1s. The template is named after a fingerprint of the migration versions and
checksums, so editing or adding a migration builds a new one rather than testing yesterday's
schema. A test that panics leaves its database behind; the next run drops anything older
than an hour.

---

## chat-api (REST API)

All routes below are nested under the **`/api/v1`** prefix (e.g. `POST /api/v1/auth/login`);
the tables omit it for brevity. Only the health probes (`/livez`, `/readyz`) and
`/metrics` live at the root, outside `/api/v1`. The realtime socket is `/ws/v1`, and an
app's socket `/ws/v1/apps`. Nothing answers at the paths before 5.0.0 (`/api`, `/ws`).

**Versions.** Within `v1`, fields and routes are added, never removed or changed in
meaning. A change that would break a client is `v2`, served beside `v1` for at least one
major release. `GET /instance/info` reports `api_version` (1) and `min_client_version`, the
oldest client the server still serves (`MIN_CLIENT_VERSION` in `client_version.rs`, 5.0.0).
A client sends its own version in `X-Client-Version`; one older than `min_client_version`
gets `426` with `{ error, min_client_version }` on every route, and says *This server needs
a newer app*. A request without the header, or with one that is not a version, is served,
so bots, scripts and development builds are never refused. The web client sends its
release version and nothing in development; a client that finds no `/api/v1` but an
answer at the old `/api/instance/info` says the server is too old for it.

**Where the version lives.** The server names its paths once, in `shared_common::paths`:
`API_VERSION`, `API_V1`, `WS_V1`, and `api_url(public_url, path)`, which every URL the server
hands out goes through (webhooks, `response_url`s, SCIM, the SSO redirect, downloads, email
links). `lib.rs` mounts one router per version it serves, so `v2` is one more
`.nest(API_V2, …)` beside `v1`, never a rename of it. The web client speaks one version,
`API_VERSION` in `frontend/src/lib/apiVersion.ts`, and the desktop app's SSO start has its own
`API_PATH`; moving a client to `v2` is that one line and regenerated types. Tests keep the
literal `/api/v1` paths: they hold `v1` to its contract.

On success, login / complete-registration / refresh all return the same `AuthSession`
shape: `{ user: UserPublic, expires_in, access_token, refresh_token }`. They also set
the `access_token` / `refresh_token` cookies (see Cross-cutting concerns).

### auth

An email address is stored lowercase (`users_email_lowercase` and
`workspace_invites_email_lowercase` refuse anything else), and every lookup lowercases what it
is given, so sign-in, invites and SSO match an address in any case.

Handles user identity — login, registration, JWT, and profile.

**Input / Output:**

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| POST | `/auth/login` | `{ email, password, totp_code? }` | `AuthSession`. A right password that needs a second factor is a 409 saying which: `totp_required`, `totp_or_passkey_required` when the account also has a passkey, or `passkey_required` for an instance admin under `REQUIRE_ADMIN_TOTP` whose only factor is a passkey |
| GET | `/auth/passkeys` | JWT | `{ offered, data: PasskeySummary[] }` — `{ id, name, created_at, last_used_at }`; `offered` is false for an SSO account (no password), which is refused every passkey route below |
| POST | `/auth/passkeys/registration` | `{ password?, code? }` | `{ challenge_id, options }` — the password or a TOTP code first, rate-limited per account; `options` go to `navigator.credentials.create` and ask for a discoverable credential with user verification, excluding the account's own. 409 at ten passkeys |
| POST | `/auth/passkeys` | `{ challenge_id, name, credential }` | `PasskeySummary` — `name` 1–64 characters; audited `passkey.added` |
| PATCH | `/auth/passkeys/{id}` | `{ name }` | `{ status: "renamed" }` |
| POST | `/auth/passkeys/{id}/remove` | `{ password?, code? }` | `{ status: "removed" }`, audited `passkey.removed`; 403 for an admin's last passkey when it is their only factor under `REQUIRE_ADMIN_TOTP` |
| POST | `/auth/passkeys/sign-in/start` | — | `{ challenge_id, options }` for `navigator.credentials.get` with no credentials named, so the device offers whichever it holds for this server |
| POST | `/auth/passkeys/sign-in` | `{ challenge_id, credential }` | `AuthSession` and the auth cookies. The device verified the person, so no TOTP code is asked and `REQUIRE_ADMIN_TOTP` is met; a suspended or SSO account is a 401/403. Audited `passkey.used` with `stage: "sign_in"` |
| POST | `/auth/passkeys/sign-in/desktop` | `{ challenge_id, credential }` | `{ code }` and no cookies, for the system browser the desktop app sent: the same single-use one-minute code an SSO sign-in hands over, traded at `/auth/oidc/exchange`. Audited `passkey.used` with `stage: "desktop_sign_in"` |
| POST | `/auth/passkeys/second-factor/start` | `{ email, password?, email_code? }` | `{ challenge_id, options }` naming the account's passkeys, after the password or an emailed code, under the login rate limits; 400 for an account with none |
| POST | `/auth/passkeys/second-factor` | `{ challenge_id, credential }` | `AuthSession`, as a TOTP code would have given; audited `passkey.used` with `stage: "second_factor"` |
| GET | `/auth/invites/:token/verify` | — | `{ email, workspace_name, workspace_id, already_registered }` — 401 once the invite the link names is revoked, expired or used up |
| POST | `/auth/invites/:token/accept` | JWT | `{ workspace_id, workspace_name }` — an email invite for an account that already exists; same checks, claims a use |
| POST | `/auth/complete-registration` | `{ token, password, display_name }` | `AuthSession` — joins the invite's workspace with the invite's role and claims a use; 401 for a revoked, expired or used-up invite |
| POST | `/auth/refresh` | `{ refresh_token }` (or refresh cookie / Bearer) | `AuthSession` |
| POST | `/auth/logout` | refresh cookie, or the refresh token as a Bearer | `{ status: "logged_out" }` — only a refresh token ends the session; an access or media token sent here is ignored, so a leaked file link cannot sign anyone out |
| POST | `/auth/media-token` | JWT | `{ token, expires_in }` — for a client signed in with tokens, which cannot send a cookie with an `<img>`. A JWT of type `media` for the caller and the session, lasting an hour; bots are refused |
| POST | `/auth/forgot-password` | `{ email }` | `{ status: "sent" }` whoever asks; a password account gets a reset link, an account still waiting on its invite gets that invite again, and an SSO account is told to sign in with SSO |
| POST | `/auth/email-code` | `{ email }` | `{ status: "sent" }` whoever asks, as forgot-password: a password account gets a six-digit code (audited `email_code.sent`) unless it is past the day's ceiling, an account still waiting on its invite gets the invite again, or an email saying it expired and to ask the workspace's admins when none is live, and an SSO account is told to sign in with SSO. Five a quarter-hour per address; 400 while the option is off |
| POST | `/auth/email-code/verify` | `{ email, code, totp_code? }` | `AuthSession` and the auth cookies, audited `email_code.used`. The 409 answers of `/auth/login` follow it for an account with a second factor. A wrong, expired, used or replaced code is a 401; the fifth wrong try is audited `email_code.exhausted` and the code takes no more |
| POST | `/auth/reset-password` | `{ token, password }` | `{ status: "reset" }` — the password is checked before the link is spent, so a too-short one leaves it usable |
| GET | `/auth/oidc/start` | Query: `invite?` | Redirect to the provider. With `invite` (an email invite's link token), the callback redeems it for the account that signed in, activates it if it was waiting on the invite, and lands on `/app/:ws_id`; a link for another address lands back on `/invite/:token`. With `client=desktop&nonce=` (16–128 URL-safe characters) the callback sets no cookies: it stores a single-use code for a minute and sends the browser to `/sso/desktop?code=…&nonce=…`, which hands both to the desktop app |
| POST | `/auth/oidc/exchange` | `{ code }` | `{ landing, session: AuthSession }` and the auth cookies, for the desktop app's own window; an app that signs in with tokens takes the session and gets no cookies. The code works once, within its minute, on the server that issued it; anything else is a 401 |
| GET | `/instance/info` | — | `{ name, icon_url, sso_enabled, email_code_sign_in, calls_enabled, max_upload_bytes, setup_required, workspace_creation_restricted, other_servers_allowed }` — `email_code_sign_in` is the admin's switch and an instance that can send email; `calls_enabled` is true when `LIVEKIT_URL` is set, and false tells the clients to draw no call button; `workspace_creation_restricted` says only workspace creators and instance admins may create workspaces; `other_servers_allowed` false tells the clients to offer no other server |
| POST | `/setup` | `{ token, display_name, email, password, workspace_name }` | `{ session: AuthSession, workspace_id }` and the auth cookies; 403 for a wrong token, 409 once an instance admin exists |
| GET | `/users/me` | JWT | `UserPublic` — `instance_role` is `member`, `workspace_creator` or `admin`; `timezone` is `null` until the person or their browser sets one; the notification schedule and `/remind` read `null` as UTC |
| PATCH | `/users/me` | `{ display_name?, avatar_url?, bio?, title?, pronouns?, timezone? }` | `UserPublic` — `title` is at most 100 characters and `pronouns` 30, trimmed, `""` clearing either; a `timezone` Postgres does not know (`pg_timezone_names`) is a 422 and nothing is saved; replacing or clearing a photo stored under `avatars/` deletes the old object |
| POST | `/users/me/avatar` | multipart `file`: PNG, JPEG, GIF or WebP, at most 10 MB | `UserPublic` with the new `avatar_url` — the photo is sniffed, decoded and stripped of metadata (one wider than 720 px is stored at 720), saved as `avatars/{user_id}/{uuid}.{ext}` with no `files` row, so retention never sees it, and set on the account; the previous one is deleted |
| PATCH | `/users/me/password` | `{ current_password, new_password }` | `{ status: "password_changed" }` |
| PUT | `/users/me/presence` | `{ away }` | `{ away }` — sets `users.manual_away`, which shows the person away in every workspace and on every device until they set it back; publishes `presence.recompute` for the gateway |
| GET | `/workspaces/{ws_id}/profile` | — | `WorkspaceProfile` — the caller's own name, photo, bio, title, pronouns and live status in that workspace; `null` where the account's is shown |
| PATCH | `/workspaces/{ws_id}/profile` | `{ display_name?, avatar_url?, bio?, title?, pronouns? }` | `WorkspaceProfile` — a field left out stays; `""` goes back to the account's; `title` is at most 100 characters and `pronouns` 30; replacing or clearing a workspace photo deletes its object |
| POST | `/workspaces/{ws_id}/profile/avatar` | multipart `file`, as `/users/me/avatar` | `WorkspaceProfile` with the new `avatar_url` — processed like an account photo and stored as `avatars/{user_id}/{ws_id}/{uuid}.{ext}`, outside retention; the previous workspace photo is deleted |
| PUT | `/workspaces/{ws_id}/profile/status` | `{ emoji?, text?, expires_at? }` | `WorkspaceProfile` — a status in that workspace only; needs an emoji or some text, the emoji being a character or a `:shortcode:` that workspace has (422 otherwise), and an expiry in the future. An expired status stops being returned by every read; the row itself is only overwritten the next time the person sets one |
| DELETE | `/workspaces/{ws_id}/profile/status` | — | `WorkspaceProfile` |
| PUT | `/workspaces/{ws_id}/profile/theme` | `{ theme: { sidebar, selected, presence, badge } \| null }` | `WorkspaceTheme` — the caller's sidebar theme in that workspace, four `#rrggbb` colours kept in lower case (422 otherwise), in `workspace_members.theme`; `null` goes back to the default. Nobody else sees it |
| GET | `/users/me/themes` | — | `{ data: WorkspaceTheme[] }` — the caller's theme in every active workspace that has one, so switching workspaces needs no request |
| GET | `/users/me/preferences` | — | `Preferences` — `{ colour_mode, density, previews, enter_key, open_channel_at, language, clock, text_size, typeface }` from `users.preferences`, every key at its default until set: `colour_mode` is `null` until the person picks one, `density` `clean`, `previews` `shown`, `enter_key` `send` (or `newline`), `open_channel_at` `where_left` (or `newest`), `language` `browser` (or `en`, `ja`), `clock` `h24` (or `h12`), `text_size` `"100"` (or `"90"`, `"112"`, `"125"`), `typeface` `system` (or `inter`, `atkinson_hyperlegible`, `open_dyslexic`) |
| PATCH | `/users/me/preferences` | `{ colour_mode?, density?, previews?, enter_key?, open_channel_at?, language?, clock?, text_size?, typeface? }` | `Preferences` — merged into what is kept, so a key left out stays as it was; an unknown key or value is a 422 and nothing is saved |

#### Clients the server does not serve

The web client signs in with cookies on the server's own origin. A client bundled into an app
(the phone apps, CS-144) runs on the app's origin and signs in with tokens: `AuthSession` from
any sign-in route, the refresh token as a Bearer for `/auth/refresh` and `/auth/logout`, and the
access token as a Bearer everywhere else.

- `APP_ORIGINS` lists those origins, by default the Tauri ones (`tauri://localhost`,
  `http://tauri.localhost`, `https://tauri.localhost`). CORS lets them reach `/api/v1/*`
  without credentials, except the routes machines call: SCIM, incoming hooks, workflow
  webhooks and the command and interaction response URLs. `CORS_ORIGINS` stays the list of web
  origins allowed credentials.
- A request from an app origin that carries a cookie is a 400, and a response to one has its
  `Set-Cookie` removed, so a cookie and a token are never mixed in one client
  (`app_origin::tokens_not_cookies`).
- Files, photos and emoji are links an `<img>` opens with no header, so such a client asks
  `/auth/media-token` for a token and appends it as `?media=`. The token downloads files and
  nothing else (`middleware::media_or_session`), is checked against the session revocation
  record like an access token, and lasts an hour. Signing out of one session leaves a link
  already handed out working until it expires, as an access token does; revoking the
  sessions ends it at once.
- The gateway accepts the same origins on `/ws/v1`.

---

### workspace

Manages workspaces, members, invites, and channels. (Direct messages are their own
feature — see `dm` below.)

**Role model** (`Guest` 10 < `Member` 20 < `Admin` 40 < `Owner` 50):

| Action | Required |
|--------|----------|
| Read channels/messages, post, react, thread | Member of the workspace; **Guest** additionally must be a member of that channel (Guests never get implicit access to public channels) |
| Be added to a channel as a guest | A multi-channel guest anywhere; a single-channel guest only while in no other open channel — a second is a 409 that names them and says to make them multi-channel first. Converting a group DM counts as adding everyone in it |
| Create a channel | `Member` |
| Browse public channels and self-join one | `Member` — Guests are refused; an open private channel is never listed, an archived one only to its members, and archived ones are listed to read but cannot be joined |
| Rename/archive/unarchive a channel, change a channel member's role, remove someone from a channel | **Channel admin** (`channel_members.role = 'admin'`) or workspace `Admin`; a Guest never moderates, even holding the channel-admin row |
| Add someone to a channel | `Member` of the workspace, and — for a private channel — a member of that channel; the person being added must already be in the workspace |
| Invite people | `Admin`; any `Member` when `settings.inviters` is `members`, for a role no higher than their own. Never a Guest |
| Ask an admin to invite people | `Member` while `settings.inviters` is `admins` (the default); never a Guest |
| Manage invites, answer invite requests, change workspace settings | `Admin` |
| Define profile fields, fill in anyone's, including an *admins only* one | `Admin` |
| Fill in your own profile fields, except an *admins only* one | Anyone in the workspace, a Guest included |
| See custom responses | `Member`; never a Guest |
| Add, change or delete custom responses | `Member`, or `Admin` when `settings.custom_responders` is `admins`; never a Guest |
| Rename the workspace's responses bot | `Admin` |
| Change a member's role | `Admin`, and the actor must strictly outrank the target and may not grant a role above their own; the Owner cannot be demoted |
| Remove a member | `Admin` and strictly outranking the target, or the member removing themselves; the Owner cannot be removed |
| Soft/hard delete or restore a workspace | `Owner` (or instance admin) |

**Workspaces:**

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces` | — | `{ data: Workspace[] }` |
| POST | `/workspaces` | `{ name, description? }` | `Workspace` — a 403 for a `member` while the instance restricts workspace creation |
| GET | `/workspaces/:ws_id` | — | `Workspace` |
| PATCH | `/workspaces/:ws_id` | `{ name?, description?, icon_url?, link_previews?, gifs?, gif_rating?, workflow_builders?, broadcast_mentions?, public_channel_creators?, private_channel_creators?, inviters?, custom_responders? }` | `Workspace` — admins; each is merged into `settings`. `link_previews` and `gifs` default to on, `gif_rating` to `pg`; the six rules are `members` or `admins`, `members` unless set, except `inviters`, which is `admins` unless set. `icon_url: ""` removes the icon; a replaced or removed stored icon is deleted |
| POST | `/workspaces/:ws_id/icon` | multipart `file`, as `/users/me/avatar` | `Workspace` with the new `icon_url` — admins; processed like a photo and stored as `icons/{ws_id}/{uuid}.{ext}`, outside `files` and retention, readable by the workspace's members; the previous icon is deleted, and so is the icon on a hard delete |
| DELETE | `/workspaces/:ws_id` | Query: `hard=bool` | `{ status: "soft_deleted" \| "hard_deleted" }` |
| POST | `/workspaces/:ws_id/restore` | — | `Workspace` |
| GET | `/workspaces/deleted` | — | `{ data: Workspace[] }` |

**Members:**

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/members` | — | `{ data: MemberWithUser[] }` — name, photo, bio, title and pronouns as shown in that workspace (its own, else the account's), its status, `notifications_paused_until` (`null` unless their notifications are paused now), the account's `timezone` (`null` until set), for a guest `guest_kind` (`single` or `multi`) and `guest_until` (both `null` in what a guest is shown), `deactivated`, and `profile_fields`, the person's profile field values keyed by field id. A deactivated account, one whose `users.status` is `suspended` (by an admin or SCIM, a removed app's bot, or an erase, which keeps the membership so old messages keep an author), is left out, as Slack's directory and people pickers leave it out; `?include_deactivated=true` brings it back with `deactivated: true`. The web client asks for it in the roster it names people from and lists in *Settings → Members*, and leaves it out of the sidebar's *People*, the DM picker, the quick switcher and @-mention suggestions; the *People* directory does not ask. `?q=` keeps the people whose name, title, address or a `text` field's value contains it (any case); `?filter=field_id:value,…` keeps those whose value of each `options` or `person` field is the one given (an option id or a user id), every pair at once. 422 for a pair that is not two uuids, an unknown field, or a field of another kind |
| GET | `/workspaces/:ws_id/former-members` | — | `{ data: FormerMember[] }` — `{ user_id, display_name, avatar_url }` of everyone who left and has not come back, with the name and photo they had in the workspace (else the account's), so old messages keep their author. A guest gets only the ones who wrote in a conversation the guest is in. Leaving keeps that snapshot in `workspace_departures`; joining again puts it back on the new membership (where it set nothing of its own) and drops the row; an erase clears it, so the name becomes *Deleted user* |
| PATCH | `/workspaces/:ws_id/members/:user_id/role` | `{ role }` | `WorkspaceMember` — admins, for someone below them and to a role no higher than their own; an owner may step down to `admin` on their own row while another active owner remains, else 403 "Make someone else an owner first"; nobody demotes another owner. Becoming a guest makes them multi-channel; leaving the guest role drops the kind and the end date |
| PATCH | `/workspaces/:ws_id/members/:user_id/guest` | `{ guest_kind, guest_until }` | `GuestSeat` `{ user_id, guest_kind, guest_until }` — admins; 404 for someone who is not a guest, 422 for an end date already past, 409 for `single` while they are in more than one open channel. `guest_until: null` clears the date; moving it lets the three-day notice come again. Audited as `guest.updated` |
| DELETE | `/workspaces/:ws_id/members/:user_id` | — | `{ status: "removed" }` — yourself, or someone below you as an admin; an owner leaves only while another active owner remains, with the same 403; the person's name and photo in the workspace are kept in `workspace_departures` |

When the owner `workspaces.owner_id` names steps down or leaves, it moves to the remaining
active owner who joined first, in the same transaction, which locks the workspace row so two
owners stepping down at once can't both go. The Slack import makes its channels and emoji as
`owner_id`, so it names somebody still in the workspace.

**Invites:**

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/invites` | — | `{ data: WorkspaceInvite[] }` |
| POST | `/workspaces/:ws_id/invites` | `{ email?, role?, guest_kind?, channel_ids?, guest_until? }` | `CreatedInvite` — admins, or any member when `settings.inviters` is `members` (403 otherwise, saying to ask with a request, and always for a guest), for a role no higher than their own (an admin's `owner` invite is a 403); the invite plus `invite_url` (an email invite's registration link) and `email_status`: `sent`, `not_configured` (`SMTP_HOST` is empty) or `failed` (it could not be queued); `null` for a link invite. A guest invite goes to one address and names its channels (422 without an email, without channels, for a `single` guest with more than one, or an end date already past); each must be an open channel of this workspace the inviter can read (403 for an archived one or a private one they are not in). `guest_kind` defaults to `multi`. Other roles take none of the three |
| GET | `/workspaces/:ws_id/invites/:invite_id/link` | — | `{ url }` — a fresh registration link for a pending email invite; 400 once it is used up or expired |
| DELETE | `/workspaces/:ws_id/invites/:invite_id` | — | `{ status: "revoked" }` |
| GET | `/workspaces/:ws_id/invite-requests` | — | `{ data: WorkspaceInviteRequest[] }` — the requests still waiting, oldest first: all of them for an admin, a member's own for anyone else; 403 for a guest or an outsider. Each carries `emails`, `role`, `guest_kind`, `guest_until`, `channel_ids` and `channel_names`, `reason`, `requester_name` and `expires_at` (30 days after it was made) |
| POST | `/workspaces/:ws_id/invite-requests` | `{ emails, role, guest_kind?, guest_until?, channel_ids?, reason? }` | `WorkspaceInviteRequest` — a member who may not invite directly (400 for one who may, 403 for a guest or an outsider). 1–20 addresses, trimmed and lowercased; `role` is `member` or `guest` (403 for anything else), and guest terms are checked as an invite's are, with the requester as the inviter. 422 for an address listed twice, 409 for one already in the workspace or in another waiting request. Every admin and owner gets an Activity item (`system`, notice `invite_requested`, with `invite_request_id`, `invite_emails`, `requested_by` and `sender_name`) and an email in their own language that opens *Workspace settings → Members*. Audited as `invite_request.created` |
| POST | `/workspaces/:ws_id/invite-requests/:request_id/approve` | `{ terms? }` | `{ request, invites: CreatedInvite[] }` — admins; `terms` (`emails`, `role` and the guest fields) replaces what was asked, checked as the request was but with the admin as the inviter. One email invite per address, made by the admin as `POST /invites` would, in the language `Accept-Language` or the admin's setting gives. 409 once the request is answered, or for an address that has joined since. The requester gets `invite_request_approved`. Audited as `invite_request.approved` (with `edited`), and each invite as `invite.created` with `invite_request_id` |
| POST | `/workspaces/:ws_id/invite-requests/:request_id/decline` | `{ note? }` | `WorkspaceInviteRequest` — admins; 409 once answered. The requester gets `invite_request_declined` with the `note`. Audited as `invite_request.declined` |
| POST | `/invites/:token/accept` | — | `WorkspaceMember` — somebody already in the workspace gets their membership back as it is, role included, and uses nothing up |

An email invite's link is a random token whose hash `invite_links` maps to the invite row
and the person invited; it says nothing about either. Every use of it loads the row, so
revoking the invite, its expiry and its use limit hold for the emailed link as they do for a
shared one, and the role is the row's. Each link sent for an invite works while the invite
does, and goes with it.

A guest invite keeps its channels in `workspace_invite_channels` and its kind and end date on
the row. Accepting it makes the person a guest with that kind, that date and the inviter as
`guest_invited_by`, and joins them to those channels that are still open, in the same
transaction, instead of the default channels. An invite whose end date has passed is spent.
`workspace_members` holds `guest_kind` exactly when the role is `guest` (a check constraint),
so every way in — invite, role change, SCIM, the Slack import, `join_workspace` — gives a
guest a kind, `multi` unless told otherwise.

The `guest_expiry` loop in `chat-worker` runs every 30 seconds. It takes each guest whose
`guest_until` has passed (`FOR UPDATE SKIP LOCKED`, so two workers never take the same one)
and removes them through `membership::detach_in`, the path an admin's removal takes:
channels, `workspace.member_removed` with `reason: "guest_expired"`, scheduled messages,
hooks, workflows, apps and link invites; sessions are the account's, so other workspaces are
untouched. It audits `guest.expired` with no actor. It also claims the guests whose date is
within three days and not yet announced (`guest_warned_at`), and gives each workspace admin
and owner, and the inviter if still a member, an Activity item (`system`, notice
`guest_ending`, with `guest_user_id`, `guest_name` and `guest_until`).

An invite request is a row of `invite_requests` (its guest channels in `invite_request_channels`)
that stays `pending` until an admin answers it or it expires. Making one and approving one each
take a transaction-scoped advisory lock on the workspace, so two requests for one address, or
an approval and a new member, cannot both pass the checks. Approving claims the row before it
makes the invites, so two admins never send them twice. Each invite keeps the requester in
`workspace_invites.requested_by`, and its email, a resend included, says the admin invited
them at the requester's request. Answers go to the requester only while they are still a
member. The `invite_request_expiry` loop in `chat-worker` runs every ten minutes and expires
pending requests 30 days old (`FOR UPDATE SKIP LOCKED`, 200 a run), auditing
`invite_request.expired` with no actor and telling the requester (`invite_request_expired`).

**Profile fields:**

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/profile-fields` | — | `{ data: ProfileField[] }` in the admin's order — anyone in the workspace, or a bot with `users:read`. Each has `label`, `hint`, `kind` (`text`, `link`, `date`, `options` or `person`), `options` (`{ id, label }[]`, empty unless `options`), `admins_only`, `on_card`, `position` and `value_count` |
| POST | `/workspaces/:ws_id/profile-fields` | `{ label, kind, hint?, options?, admins_only?, on_card? }` | `ProfileField` — admins. A label of 1–50 characters, unique in the workspace whatever the case (409); a hint of at most 150; an `options` field needs 1–100 distinct options of 1–80 characters, and no other kind takes any (422). 409 past 50 fields, or for a third field on the hover card. Audited as `profile_field.created` |
| PATCH | `/workspaces/:ws_id/profile-fields/:field_id` | `{ label?, hint?, options?, admins_only?, on_card? }` | `ProfileField` — admins; the kind never changes. `options` is the whole new list: an entry with an `id` keeps that option (renamed if its label changed), one without is new, and the values that picked a dropped option are deleted. Audited as `profile_field.updated` with `values_dropped` |
| DELETE | `/workspaces/:ws_id/profile-fields/:field_id` | — | `{ status: "deleted" }` — admins; the field's values go with it. Audited as `profile_field.deleted` with the number of values |
| PUT | `/workspaces/:ws_id/profile-fields/order` | `{ field_ids }` | `{ data: ProfileField[] }` — admins; every field of the workspace exactly once, else 422 |
| PUT | `/workspaces/:ws_id/members/:user_id/profile-fields` | `{ values: { field_id: string \| null } }` | `ProfileValues` `{ user_id, values }` — your own, or anyone's as an admin (403 otherwise); 403 naming the field for a member writing an *admins only* one. Only the fields named change; `null` or a blank clears one. Each value is checked against its field, and a refusal (422) starts with the field's label: `text` is one line of at most 200 characters, `link` an `http(s)` address, `date` a real `YYYY-MM-DD`, `options` the id of one of its options, `person` the id of someone in the workspace who is not a bot |

A field lives in `profile_fields`, with its options as a JSON array of `{ id, label }`, so
renaming an option keeps the profiles that picked it. A value is a row of
`profile_field_values` keyed by workspace, person and field, and its foreign keys to the field
and to the person's `workspace_members` row delete it with either: a person who leaves keeps
no values, and a deleted field takes its values with it. Creating a field, changing which
fields show on the hover card and reordering take a transaction-scoped advisory lock on the
workspace, so the limits of 50 fields and two on the card hold under races. The directory
filters run on the member list the caller may see, so a guest filters only the people they
share a channel with.

**Channels:**

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/channels` | — | `{ data: ChannelListing[] }` — each channel with the caller's `muted`, `notify_level` (`null` when it follows the default) and `effective_notify_level` |
| GET | `/workspaces/:ws_id/channels/unread` | — | `{ channel_ids: string[], counts: { channel_id, unread_count, mention_count, last_read_msg, last_read_at }[] }` — `last_read_msg` is where the *New* line goes; a list that has paged back past `last_read_at` without finding it stops paging and draws no line |
| GET | `/workspaces/:ws_id/channels/browse` | — | `{ data: BrowsableChannel[] }` — every public channel, and every archived private channel the caller is a member of, with `member_count`, `is_member` and `is_archived`; archived ones last, the private ones under the public ones, so an archived private channel, which the sidebar leaves out, can still be reached and unarchived (Members and up; Guests are refused) |
| POST | `/workspaces/:ws_id/channels` | `{ name, channel_type?, description?, is_default?, post_policy? }` | `Channel` — Members and up; only admins when `settings.public_channel_creators` (or `private_channel_creators` for a private one) is `admins` |
| GET | `/channels/:ch_id` | — | `Channel` — anyone who can read the channel (`authz::require_channel_access`): a private channel to its members only, and any channel a guest is not in is refused, so a tab opened on such a channel goes back to the workspace |
| PATCH | `/channels/:ch_id` | `{ name?, topic?, description?, post_policy?, allow_broadcast_mentions? }` | `Channel` — `topic` and `description` alone: a moderator, or a member of the channel with the Member role or above who may post in it (`authz::require_channel_edit`); anything else in the body needs a moderator. `post_policy` and `allow_broadcast_mentions` are merged into `settings` and each change is audited. Everything is written in one transaction (`workspace::details::update`), and the channel hears it as in Slack: a changed name posts `renamed the channel from “a” to “b”` (`channel_renamed`), a changed topic `set the channel topic: …` or `cleared the channel topic` (`channel_topic_changed`), a changed description the same with *description* (`channel_description_changed`); the same value again posts nothing, and settings post nothing. Every call publishes `channel.updated` with the whole channel. Refused on a `dm` or `group_dm` |
| DELETE | `/channels/:ch_id` | — | `{ status: "archived" }` — channel moderators; posts a `channel_archived` system line and publishes `channel.updated`; refused on a `dm` or `group_dm`. An archived channel refuses every write with 403 until it is unarchived: posts, replies, reactions, scheduled messages, incoming webhooks, editing, deleting and pinning a message, its link previews, poll votes and closing, files, renaming and settings, adding, removing and re-roling members, bookmarks and starting a huddle |
| POST | `/channels/:ch_id/unarchive` | — | `{ status: "unarchived" }` — channel moderators; posts `channel_unarchived` and publishes `channel.updated` |
| GET | `/channels/:ch_id/privacy` | — | `ChannelPrivacy` `{ private, messages, files }` — what making it public would open to the whole workspace: its messages and files that are not deleted. Workspace admins who can read the channel (`workspace::privacy::require_changeable`), so an admin outside a private channel is refused; a `dm`, a `group_dm` and an archived channel answer 403, a default channel 400 |
| PUT | `/channels/:ch_id/privacy` | `{ private }` | `Channel` — the same rule. One transaction (`workspace::privacy::set`) changes `channel_type`, posts `made this channel private` or `made this channel public` (`channel_privacy_changed`) and stages `channel.updated` and `channel.privacy_changed`; audited as `channel.privacy_changed` with `{ name, from, to }`. The type it already has changes nothing and posts nothing. Everything else follows from `channel_type`, read on every call: a non-member of a channel that went private loses its messages, threads, pins, files, search hits and message links, and a bot with `chat:write.public` or a hook whose owner is not in it stops |
| PATCH | `/channels/:ch_id/notifications` | `{ muted }` | `{ muted: bool }` — members only (403 otherwise) |

**Channel members:**

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/channels/:ch_id/members` | — | `{ data: ChannelMember[] }` — anyone who can read the channel; a private channel's to its members only, and any channel a guest is not in is refused |
| POST | `/channels/:ch_id/members` | `{ user_id }` | `ChannelMember` — Members and up, unarchived channels; a private channel's members or moderators only; audited as `channel.member_added`. `/invite` is the same function, `membership::invite` |
| POST | `/channels/:ch_id/join` | — | `ChannelMember` — self-join, public and unarchived channels only; idempotent |
| PATCH | `/channels/:ch_id/members/:user_id/role` | `{ role: "member" \| "admin" }` | `ChannelMember` — channel moderators only |
| DELETE | `/channels/:ch_id/members/:user_id` | — | `{ status: "removed" }` — yourself, or anyone as a channel moderator |

A `dm` or `group_dm` keeps the people and settings it was created with: adding, removing,
leaving, the role route, archive, unarchive and `PATCH` all answer 403, for its participants and
for workspace admins alike, with "A direct message keeps the people and settings it started
with".

**Channel bookmarks** (the link bar under the channel header):

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/channels/:ch_id/bookmarks` | — | `{ data: ChannelBookmark[] }` — any channel member |
| GET | `/channels/:ch_id/context` | — | `{ workspace_id, members, pins, bookmarks, lists, workflow_shortcuts }` — what the members, pins, bookmarks, `lists?channel_id=` and workflow-shortcuts routes return, in one request; refused where pins and bookmarks are, and `workflow_shortcuts` is empty rather than 403 in a channel the caller cannot post in |
| POST | `/channels/:ch_id/bookmarks` | `{ label, url, emoji? }` | `ChannelBookmark` — channel moderators only; the URL must be `http(s)` |
| DELETE | `/channels/:ch_id/bookmarks/:bookmark_id` | — | `{ status: "deleted" }` — channel moderators only |

---

### conversations

A direct message is a channel of type `dm` (two people) or `group_dm` (up to nine) that nobody
can browse or join: participants are its `channel_members`, its messages are `messages`, and
reactions, edit history, threads, pins, attachments, saved and scheduled messages are the
channel ones. These routes only find and open conversations; everything else goes through the
channel and message routes with the conversation id as `ch_id`. Every message route already
requires membership of a non-public channel, so a conversation is readable by its participants
and nobody else. `GET /workspaces/:ws_id/channels` leaves dm channels out; the unread endpoint
counts them.

Leaving a workspace, or being removed from it, moves the person's rows in its DMs and group
DMs from `channel_members` to `conversation_departures`, so they receive nothing from them
while the others keep the history. A `dm` with somebody who left refuses new messages with a
403 *<name> is no longer in this workspace*; a `group_dm` carries on without them. Joining the
workspace again, by invite, an admin, SCIM or a Slack import, moves the rows back with the read
position they left with and a recounted unread, and stages `channel.member_joined` for each, so
`POST /conversations` finds the same DM again.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/conversations` | — | `{ data: ConversationSummary[] }` — newest message first, with `participant_ids`, `last_message_at`, the caller's `unread_count` (the counter `/unreads` reads, so neither their own messages nor thread replies count), and `departed`: who left the workspace, with the `display_name` and `avatar_url` of their account |
| POST | `/workspaces/:ws_id/conversations` | `{ participant_ids }` | `Conversation` — one other person returns the existing `direct` thread if there is one; more return the `group` that has exactly these people and nobody who left it, or create one. This is how *Add people* in a DM or group DM works: a new group with everyone in it, the old conversation unchanged |
| POST | `/conversations/:conversation_id/convert` | `{ name }` | `Channel` — a group DM of three or more people becomes a private channel in place (`conversations::convert`): same id, so its messages, threads, files, reactions, pins and read positions stay. Anyone in it who may make private channels (`private_channel_creators`); someone outside it gets 403, a `dm` or anything not a group DM 400, a name another channel has 409 before anything changes. The converter becomes the channel's admin and everyone else a member; a person with no notification level of their own gets `all`, which is what the group DM gave them. Departures recorded for the group are dropped, so somebody who had left the workspace is not put back in a private channel when they return. One transaction posts `converted this conversation into a private channel` (`converted_to_channel`) and stages `channel.updated` and `conversation.converted`; audited as `conversation.converted` with `{ name, participants }`. It cannot be turned back |

Creating one publishes `conversation.created`, which the gateway delivers to every participant
so the new thread shows up for the other side, and converting one `conversation.converted`
with the `Channel`, so it moves from *Direct messages* to *Channels* and an open tab follows
it to the channel's route; messages in it are ordinary `message.*` and
`reaction.*` events on that channel id, delivered to the sockets that joined it.

---

### scheduled

Messages queued for later delivery, aimed at one channel — a conversation id is a channel id
here. The author must be able to post to the target at scheduling time, and the send window is
capped at 120 days out.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/scheduled-messages` | — | `{ data: ScheduledMessage[] }` — the caller's pending queue |
| POST | `/workspaces/:ws_id/scheduled-messages` | `{ channel_id, content, send_at, attachment_ids?, thread_parent_id?, also_to_channel? }` | `ScheduledMessage` — the drafts are held until a day after `send_at` and attached at delivery; a `thread_parent_id` delivers it as a reply, and one whose thread is gone by then fails with `thread_gone`, as one whose file is gone fails with `attachment_gone` |
| PATCH | `/scheduled-messages/:id` | `{ send_at }` | `ScheduledMessage` — author only, pending or failed; a failed one is queued again; 409 once it has been sent or canceled |
| DELETE | `/scheduled-messages/:id` | — | `{ status: "canceled" }` — author only, pending or failed; 409 once it has been sent or canceled |
| POST | `/scheduled-messages/:id/send` | — | `{ status: "sent" }` — author only, pending or failed: delivers it now; 409 with the reason when delivery is refused, which is also recorded as its `failure`, and 409 when it was sent, canceled or moved meanwhile |

A background dispatcher in the worker ticks every 15s, lists the due rows and sends each one in
a single transaction. Its first statement stamps the row as sent, and the message, its
attachments and its `message.created` event are written after it, so a worker that stops halfway
leaves the message due, and two workers cannot both send it. Delivery reuses the normal send
path, mentions included. A refusal is recorded on the row at the first try and the author gets a
notification; so does a file that is gone by then (`attachment_gone`). A server error leaves the
row due and is retried on each tick. When it has kept failing for 10 minutes, counted from the
first failed try and not from `send_at`, it is recorded as `internal_error` and the author is told.
The count is kept in the memory of the worker, so a restart, or a tick that cannot read the queue,
starts it again. The author is checked again when it fires: a suspended account fails with
`author_inactive` and gets no notification, a lost channel or workspace with `not_authorized`,
and a DM whose other person left the workspace with `recipient_left`. The executor asks
`authz::posting_blocked`, the same question the message route, `invoke` and a command's later
answer ask.

---

### drafts

What someone was writing and has not sent, one per place: a channel or conversation, or a
thread in one. Only its author sees it. Writing in a place needs a seat in it, so both routes
answer 404 for a channel of another workspace or one the caller is not in, and a save also for
a thread root that is gone, is in another channel or is itself a reply. The last writer wins: a
save carries the moment it was typed (`updated_at`, cut to the server's clock when it is
ahead), and an older one changes nothing and gets back the draft that stayed. Clearing is a
save of empty content, not a delete, so a clear from a device that was offline loses to what
was typed after it; the cleared row stays as that marker. Sending a message clears the draft of
its place in the send's transaction. Every change goes as a `draft.updated` frame to the
author's sessions and nobody else's. Drafts go with the workspace membership and with the
channel or thread root; a person export writes them to `drafts.jsonl`, and an erase deletes
them (`account.drafts`, cleared places not counted).

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/drafts` | — | `{ data: Draft[] }` — the ones with text, newest first, in places the caller can still write in; a thread's draft stays while its root is there or still has replies |
| PUT | `/workspaces/:ws_id/drafts` | `{ channel_id, thread_parent_id?, content, files_left_behind?, updated_at }` | `Draft` — the one that stayed; whitespace counts as cleared; `files_left_behind` says the composer held files, which a draft does not carry |
| GET | `/workspaces/:ws_id/sent-messages` | Query: `limit=30` (1–100), `cursor?` (a message id) | `{ data: Message[] }` — the caller's own messages in the workspace, newest first, without deleted ones, system or bot messages, and those in channels the caller has left |

---

### searches

The searches someone ran, so the search box can offer them again. The client keeps a search
when it is submitted or one of its results is opened, never on a keystroke. A search is its
words, its tab (`messages` or `files`) and the filters that tab uses (`from`, `in`, `has` on
messages, `kind` on files, and `on` or `after`/`before` as `YYYY-MM-DD` days). Keeping one again,
with its words differing only in case or spacing, moves it to the top rather than repeating
it, and only the newest 20 per person and workspace stay. A search names its channel by id;
`in` must be a channel or conversation the caller is in, the places the client can name, and
once they are not (they left it, or it is gone) the list leaves `in` out and keeps the rest. The
list reads the view `recent_searches_seen`, which applies that rule, so a search it turns into
the twin of another shows once, and removing it removes both. Only the
person sees their searches. They go with the workspace membership; a person export writes them
to `recent_searches.jsonl`, and an erase deletes them (`account.searches`).

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/searches/recent` | — | `{ data: RecentSearch[] }` — `{ id, query, tab, filters, searched_at }`, newest first |
| POST | `/workspaces/:ws_id/searches/recent` | `{ query, tab, filters? }` — `query` up to 500 characters, whitespace collapsed; a filter the tab does not use is dropped, and so are `after`/`before` beside `on`; unknown filters answer 422 | `RecentSearch` — 422 without words or a filter, 404 for an `in` the caller is not in |
| DELETE | `/workspaces/:ws_id/searches/recent/:id` | — | `{ status: "deleted" }` — 404 for another person's search |
| DELETE | `/workspaces/:ws_id/searches/recent` | — | `{ status: "cleared" }` |

---

### gifs

GIFs come from GIPHY, on GIPHY's terms: the browser searches GIPHY itself with the
instance's key, and a message links to the MP4 that GIPHY served. The server never proxies a
search and keeps no copy of a GIF. The key is GIPHY's public kind, so every member of a
workspace with GIFs on is given it. An instance admin sets the key
(`PATCH /admin/settings { giphy_api_key }`); a workspace admin turns GIFs off
(`gifs: false`) or caps their rating (`gif_rating`: `g`, `pg`, `pg-13` or `r`, `pg` unless
set). The rating goes with every search the app sends, so it binds the app's own picker,
not a client that leaves it out.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/gifs` | — | `GifSettings` — `{ provider: "giphy", api_key, rating }` for a member; 404 when the instance has no key or the workspace turned GIFs off |

A message carries its GIF as `gif` on send: `{ provider, id, title, url, still, width,
height }`, stored as `metadata.gif`. The server checks its shape, not GIPHY: `id` is 1–64
letters and digits, `title` up to 200 characters (trimmed), each side 1–4096, and `url` and
`still` are https on a GIPHY media host (`i.giphy.com`, `media.giphy.com` or
`mediaN.giphy.com`) with no port or credentials, kept as sent, query string included. A GIF
goes without files or a forward (422), `content` may be empty beside it, and an edit may
empty it too. With GIFs off a GIF is a 404 and plain text still goes. A notification about one
reads *GIF: title*. `/giphy` is a built-in command: the app's message box opens the picker on
it, run on the server it only says where GIFs are picked, and it leaves the command list
while GIFs are off.

---

### messaging

Sends and manages messages, threads, reactions, pins, read tracking, and search.

**Messages:**

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/channels/:ch_id/messages` | Query: `limit=50, cursor?, mark_read?` | `{ data: Message[], unread_notifications?, last_read_before?, last_read_before_at? }` — with `mark_read=true` and no cursor, the newest message becomes the caller's read position (as `POST /channels/:ch_id/read`), `unread_notifications` is the workspace's count afterwards, and `last_read_before` is the message the caller had read up to when anything after it was unread (where the *New* line goes), read at `last_read_before_at` |
| POST | `/channels/:ch_id/messages` | `{ content, thread_parent_id?, also_to_channel?, client_message_id?, attachment_ids?, forwarded_from?, gif?, blocks?, attachments? }` | `Message` — the one send path; a `thread_parent_id` makes it a reply (one level deep, same channel; 404 once the root is deleted and has no replies left), `also_to_channel` shows that reply in the channel too (`metadata.also_in_channel`), and `client_message_id` makes a retry idempotent. `attachment_ids` (at most 10, the sender's own drafts) are linked in the message's transaction and listed in `metadata.attachments`; `content` may then be empty. `forwarded_from` (a forward) copies that message's files, if the sender can read it, and records `metadata.forwarded_from`; the quoted lines (`>`) of a forward neither mention nor broadcast, only the sender's own words do. `gif` is a GIPHY GIF (see *gifs*), recorded as `metadata.gif`. `blocks` and `attachments` (Slack's layout, see [bot-api.md](./bot-api.md#blocks)) are taken from a bot token only, 403 from a person; `content` may then be empty |
| PATCH | `/messages/:msg_id` | `{ content, attachment_ids?, blocks?, attachments? }` | `Message` — `attachment_ids` is the set of files to keep; the rest are deleted. A bot that sends `blocks` or `attachments` replaces the message's layout, and one that sends only `content` keeps it; a person cannot edit a message built from blocks (403) |
| DELETE | `/messages/:msg_id` | — | `{ status: "deleted" }` |
| DELETE | `/messages/:msg_id/unfurls` | — | `Message` — the author removes its link previews; they stay removed across edits |
| POST | `/messages/:msg_id/unfurls` | bot token, `links:write`; `{ unfurls: { <url>: { blocks } } }` | `{ status: "ok" }` — an app's own previews of the links `link_shared` sent it, within 30 minutes; 403 for a message not shared with it, 422 for a URL not shared with it or no longer in the message, or a block a preview does not take, 409 once the author removed the previews or while previews are off |

**Link previews.** `chat-worker`'s `unfurl` consumer reads every `message.created` and
`message.updated`, takes the first three `http(s)` links outside code spans, and fetches
each through `hooks::ssrf::resolve_outbound` in strict mode — whatever
`WEBHOOK_ALLOW_PRIVATE_TARGETS` says, since any member can post a link — connecting to the
addresses it checked, re-checking every redirect hop, with a 3 s timeout, a 512 KB cap and
`text/html` only. OpenGraph tags, falling back to `<title>` and `<meta name=description>`,
become `metadata.unfurls`, written only while the content is still the content that was
read and announced with `message.updated`. `metadata.unfurls_source` (a hash of the link
list) is what makes a redelivered event and the consumer's own update a no-op, and an edit
that keeps the links free. Each URL's result is cached in Redis for 24 hours. A workspace
turns previews off with `PATCH /workspaces/:ws_id { link_previews: false }`.

**App previews** (`app_unfurls`). `app_unfurl_domains` holds an app's domains, `(app_id,
domain)` the key and `(workspace_id, domain)` unique. Before fetching, the consumer asks
`app_unfurls::route` which links an app claims: the longest claimed domain that covers the
host, unless a built-in integration for that host is on. Claimed links are not fetched. Once
the previews are stored, `app_unfurls::ask` writes an `app_link_shares` row per app (the
message, the URLs, `expires_at` 30 minutes on) and queues `link_shared` as an
`app_deliveries` event, but only for an app that is on, reachable, a member of the channel,
subscribed and holding `links:read`, and only for links it has not answered yet. The answer
(`parse::unfurl`, the message blocks on `Surface::Unfurl` without actions, inputs or element
accessories) becomes an unfurl with `kind: "blocks"`, `blocks` and `app { id, bot_user_id,
name, icon_url }`. `put_app_unfurls_in` replaces that URL's preview in the same statement that
refuses a message whose previews were removed. `store_unfurls_in` keeps app previews of the
links still in the message, so the consumer's next write does not drop an answer. The event
sender's sweep deletes shares a day after they expire.

YouTube, Vimeo and Loom links (`unfurl::video`) skip the page and ask the service's oEmbed
endpoint — a fixed host, so no SSRF resolution is involved — about the canonical form of the
link, which also sidesteps YouTube's consent page. The result is `kind: "video"` with
`embed: { provider, id, hash?, start? }`; the client builds the player URL from those and
never renders oEmbed's `html`. The CSP's `frame-src` lists exactly the three player hosts.
A video oEmbed refuses (private, removed, not embeddable) falls back to the OpenGraph
fetch.

**Threads:**

A thread is one unit. Deleting a root that has live replies keeps it as a tombstone:
`deleted_at` set, `content` and `metadata` served empty, still listed in the channel so its
replies stay reachable and still repliable. A root with no live replies goes, as any deleted
message does. Deleting a reply takes it off the root's `reply_count` and announces the root
with `message.updated`. A reply never appears in the channel list unless it was sent with
`also_to_channel`. Retention removes a thread once its newest message is past the period,
root and replies together, and erasing a person tombstones their roots that others answered.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/messages/:msg_id/thread` | Query: `limit=50 (≤200), cursor?` (the last reply of the previous page) | `{ data: MessageWithReactions[] }` — newest reply first, with reactions; the root may be a tombstone |
| GET | `/messages/:msg_id/location` | — | `{ workspace_id, channel_id, kind: channel \| dm \| group_dm, thread_parent_id?, joined }` — where a message lives, for opening it from a link, a notification or a search hit; `joined` is false for a public channel the caller can read but is not in. A message the caller cannot read is a 404, as is a deleted one, unless it is a thread root that still has replies |

**Mentions.** Sending a channel message or thread reply expands the mentions in its body
into the `mentioned_user_ids` carried by `message.created`, which the notifications
consumer turns into per-user notifications for the channel's members (still subject to
their notification level, channel mute and DND; a mentioned non-member gets nothing). A mention is either a picked token (`@[Label](uuid)`) or one of the broadcasts —
`@channel` / `@everyone` (every channel member) and `@here` (channel members with a live
`presence:*` key in Redis). Broadcasts count whether the author picked them from the
composer (`@[channel](channel)`) or simply typed the word; the author is never notified of
their own message, and a named user inside a broadcast is notified once, not twice.
`authz::can_broadcast` decides who may: nobody in a channel whose
`settings.allow_broadcast_mentions` is `false`, and only workspace admins and the channel's
own admins when the workspace's `settings.broadcast_mentions` is `admins`. Sending a
message, creating a poll and scheduling a message answer 403 with the reason for a
broadcast the author may not make; saving a workflow whose `send_message` step would make
one answers 422. A scheduled message or a workflow run whose author lost the right still
posts, but `expand_mentions` leaves the broadcast out and nobody is notified by it.

**Reactions:**

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/messages/:msg_id/reactions` | — | `{ data: Reaction[] }` |
| POST | `/messages/:msg_id/reactions` | `{ emoji }` | `Reaction` — a character of at most eight code points, or a `:shortcode:` the workspace has a custom emoji for (`422` otherwise) |
| DELETE | `/messages/:msg_id/reactions/:emoji` | — | `{ status: "removed" }` |

**Pins:**

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/channels/:ch_id/pins` | — | `{ data: Message[] }` |
| POST | `/messages/:msg_id/pin` | — | `{ status: "pinned" }` |
| DELETE | `/messages/:msg_id/pin` | — | `{ status: "unpinned" }` |

**Read tracking & search:**

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| POST | `/channels/:ch_id/read` | `{ message_id }` | `{ status: "read" }` — for channels and conversations alike; the read position becomes the newest message the channel shows (top level, or a reply also sent to it) at or before `message_id`. Also marks the channel's own notifications read, a reply's that was also sent to the channel among them; its threads' other notifications stay until each thread is read |
| POST | `/workspaces/:ws_id/read` | — | `{ status: "read" }` — moves the caller to the newest message shown in every unread channel and conversation of the workspace, by the same rule, one `channel.read_state` per channel, and marks their notifications read (not threads') |
| GET | `/workspaces/:ws_id/unreads` | Query: `limit=20 (≤50), offset=0` | `{ data: UnreadGroup[], next_offset }` — every channel and DM the caller has unread messages in, muted last and otherwise newest activity first, each with its newest 20 unread messages (oldest first, the caller's own left out) |
| POST | `/channels/:ch_id/unread` | `{ message_id }` | `ReadState` — moves the caller's read position to just before that message and recomputes their unread and mention counts for the channel |
| GET | `/search` | Query: `q?, workspace_id, channel_id?, user_id?, has? (file \| image \| link), after?, before?, scope?, limit=20, offset=0` | `{ data: SearchHit[] }` — each a `Message` plus `channel_name`, the channel's name (also for a public channel the caller is not in), `null` in a conversation; `q` may be empty when a filter is set (newest first); `channel_id` takes a channel or a conversation; `after` is inclusive and `before` exclusive (RFC 3339 instants); `has=file` counts images too |
| GET | `/search/files` | Query: `q?, workspace_id, channel_id?, user_id?, kind?, after?, before?, limit=20, offset=0` | `{ data: FileSearchHit[] }` — attachment fields plus `kind`, `message_id`, `channel_id`, `channel_name` (as on `/search`), `user_id`, `created_at` and `snippet`. A name that contains every word of `q` matches, ignoring case, accents and the width of the characters (a near miss also matches, ranked after), and so does a file whose extracted text holds every word of `q`, as a word or inside other text, ranked after every name match by `ts_rank`; then newest first. A content match carries `snippet: { text, hit }[]`, up to two fragments of the text around the words, or a passage around the first one when it was found only inside other text, with `hit` on the words themselves — parts, never markup, so the client cannot render the file's text as HTML. `q` may be empty when a filter is set. `kind` is one of `pdf, image, video, audio, spreadsheet, presentation, document, archive, text, other`. Only files of live messages in channels the caller can search: the same `searchable_channels()` set as `/search` |

Search is access-scoped: results come only from public channels in the workspace
plus the private/DM channels the caller belongs to.

**Three tiers.** A message whose words include every word of `q` comes first, ranked by
`ts_rank` (`search_vector`, the `simple` configuration). Next comes one that holds every word
of `q` inside its text: `search_fold(content) LIKE` each word, newest first. Last comes a near
miss through the trigram index (`<%`, `word_similarity`). Each tier runs only while the ones
above it leave room on the page. The middle tier is what finds Japanese, Chinese or Thai,
written without spaces: the whole sentence is one token to `to_tsvector`, so 会議 is never a
word of 明日の定例会議は10時からです. `search_fold()` is `search_normalize()` (unaccent), then
NFKC, so half-width ﾐｰﾃｨﾝｸﾞ meets ミーティング and full-width ＡＷＳ meets AWS, then
lower case. `search_like_patterns()` turns `q` into one escaped `%…%` pattern per word, longest
first: `%`, `_` and `\` are matched literally. The longest word is looked up in the pg_bigm
index (`gin_bigm_ops`), which holds two-character grams, so a one- or two-character word is an
index lookup too; on the trigram index it was a scan of the whole table (506 ms at 200,000
messages, against 0.4 ms). The query runs with `plan_cache_mode = force_custom_plan`, so the
patterns are constants when it is planned and the index can be chosen.

---

### files

File upload and download. Supports both local storage and S3 (RustFS in the compose stack).
A message's files belong to it through `files.message_id` and are copied into
`messages.metadata.attachments` when they are linked, so every path that returns a message —
a page, a thread, search, pins, a realtime frame — carries them without a join. A composer
uploads with `?draft=true`: the file is the uploader's alone until a send claims it, and
`chat-worker`'s draft sweeper deletes drafts nobody sent within a day. Avatars and custom
emoji upload without it and are never swept. Deleting a file that is attached removes it from
its message and announces the update.

**Images** are recognised by their first bytes (PNG, JPEG, GIF, WebP), not by the client's
`Content-Type`, and stored with the sniffed type. Up to 30 MB they are buffered and processed
on a blocking thread (`files::imaging`): a canvas over 50 megapixels or 20,000 px a side is
refused before decoding; EXIF orientation is applied and the upright `width`/`height` stored;
an image wider than 720 px gets a thumbnail (JPEG, or PNG when it has transparency) under
`thumbnail_key`; and the original's EXIF, XMP, comments and PNG text chunks are removed without
re-encoding its pixels — a JPEG that was not upright keeps an EXIF block holding only its
orientation. GIFs keep their animation. An image that does not decode, or is larger than
30 MB, is stored as it came. Thumbnails are served through the download route under the same
access rule as their file, and every download is `Cache-Control: private, max-age=31536000,
immutable` because a key never changes content.

**Names.** `files.filename` is the name as uploaded, normalised to NFC, with any path, control
characters and leading dots removed and at most 200 characters (a long name keeps its
extension). The storage key uses an ASCII form of it (`files::names::storage_name`), so a key
is always one safe path segment and keeps its extension. Downloads send both
`filename="ascii fallback"` and `filename*=UTF-8''…` (RFC 6266 / 5987).

**Clips.** A clip recorded in the composer is a file like any other, with `files.clip` (JSONB,
migration 120) saying what it is: `{ kind: "audio" | "video", duration_ms, waveform? }`. It is
uploaded through `POST /files/clip/:ws_id`, a multipart body whose parts come in a fixed order,
so the recording can stream to storage after everything about it has been checked:
- `clip`, the metadata as JSON (at most 8 KB). A clip lasts from 1 ms to five minutes. An audio
  clip carries a waveform of exactly 100 peaks from 0 to 100, and a video clip carries none.
  Unknown fields are refused.
- `poster`, a video clip's first frame, which an audio clip must not send. It is at most 5 MB
  and must decode as PNG, JPEG, GIF or WebP; metadata is stripped and a wide poster is cut to
  720 px. It becomes the file's `thumbnail_key`, and its size the file's `width` and `height`.
- `media`, the recording: `audio/` or `video/` matching the kind, MP4 or WebM by its declared
  type and by its first bytes (`ftyp`, or the EBML header). The type is stored without its
  codecs. It streams under `MAX_UPLOAD_BYTES` like any upload.

Anything wrong is `422` and leaves nothing in storage. Retention, erasing a person, deleting a
message, forwarding (which copies the clip's metadata with it), the export and file search treat
a clip as the file it is; the poster goes wherever the file goes, as a thumbnail does.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| POST | `/files/upload/:ws_id` | Query: `draft?`; multipart form (files) | `FileUploadResponse[]` |
| POST | `/files/clip/:ws_id` | Query: `draft?`; multipart `clip`, `poster` (video only), `media`, in that order | `FileUploadResponse` with `clip` |
| GET | `/files/:file_id` | — | `{ file: FileRecord, url: string }` |
| GET | `/files/download/*key` | Header: `Range?`; Query: `media?` | The file, streamed from storage, to a session or to a `?media=` token from `/auth/media-token`, which opens this route and no other — a single `bytes=` range answers `206` with `Content-Range`, an unsatisfiable one `416`, several ranges the whole file; always `Accept-Ranges: bytes`. A custom emoji's image is served here too, to anyone in its workspace, an account photo (`avatars/{user_id}/…`) to its owner and anyone who shares a workspace with them, and a workspace photo (`avatars/{user_id}/{ws_id}/…`) to its owner and that workspace's members; anyone else gets `403` |
| DELETE | `/files/:file_id` | — | `{ status: "deleted" }` |
| GET | `/files/workspace/:ws_id` | Query: `limit=50, offset=0` | `{ data: FileRecord[] }` |
| GET | `/channels/:ch_id/files` | Query: `kind?` (`image`, `video`, `audio`, `document`), `cursor?` (a file id), `limit=50` | `{ data: ChannelFile[] }` — the files of the channel's live messages, newest first, to whoever can read the channel |

**Text inside files.** `chat-worker`'s `file_text_extractor` (`files::extractor`) reads every
file attached to a message once and writes `file_texts` (`file_id` → `status`, `content`,
generated `search_vector`), a table of its own so the hot `files` row stays small. It claims
up to 20 files with no row by inserting `pending` rows (`FOR UPDATE SKIP LOCKED`, `ON CONFLICT
DO NOTHING`, newest first), so two workers never read the same file, and the same loop is the
backfill for files that existed before migration 61. A claim older than ten minutes is a
worker that died mid-file: it is taken again, and after three attempts it is `failed`.
Every other outcome is final — `done`, `empty`, `unsupported`, `too_large` or `failed` — so
a file that cannot be read is never retried. Deleting the file, by hand, by retention or with
its channel, cascades to its text; the export leaves it out, being derived data.

`files::text::extract` picks the format from `file_kind_of()` and the extension: PDF with
`pdf-extract`; DOCX (body, headers, footers, notes), XLSX (shared and inline strings) and PPTX
(slides in order, then speaker notes) by reading their XML parts with `zip` and `quick-xml`;
plain text, Markdown, CSV and source code as UTF-8. Images, media, archives and the old
binary Office formats are `unsupported` and never downloaded. The text is NFKC-normalised
(ligatures such as `ﬁ` become `fi`), control characters become spaces and whitespace is
collapsed. Because these are untrusted files: an object over 25 MB is `too_large` before it
is downloaded; a zip with more than 10,000 entries, or whose XML parts would inflate past
64 MB, is `too_large`, checked against the declared size and again while reading; text stops
at 1 MB on a character boundary; each extraction runs on a blocking thread inside
`catch_unwind` under a 30 s timeout, so a parser that panics or loops costs one `failed` row,
not the worker. A password-protected PDF is `unsupported`. If Postgres refuses the
`tsvector` as too long, the text is halved until it fits.

**Why `pdf-extract`.** Both candidates were run over thirteen real PDFs (licences, manuals,
papers, a Serbian contract, an encrypted file, truncated and garbage input). `lopdf`'s own
text extraction is three to nine times faster (197 ms against 966 ms for a 2.8 MB licence)
but drops the space between words wherever the PDF positions them instead of writing one —
14 % of the word breaks in one paper were lost, joining words into tokens nobody searches
for. `pdf-extract` (built on `lopdf`) keeps them, reports an encrypted file as a decryption
error where `lopdf` returned empty text, and rejected every malformed file without panicking.
Search is what the text is for, so correct word breaks won over speed on a background path.

The snippet is `ts_headline` with `public.search_headline`, a copy of `simple` that passes
words through `unaccent` first: the query is matched without accents while the fragment keeps
the original spelling (`Čačak` is marked for `cacak`). A file found only by a word inside other
text, as in Japanese, gets `search_passage()` instead: up to 40 characters before the first word
of `q` the text holds, the word, and 80 after, found case-insensitively in the original text.
Both run only on the page of results.

---

### hooks

Incoming/outgoing webhooks, bots and slash commands. A background task executes hooks from Redis events; reminders live in `later`.

**Hooks:**

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/hooks` | — | `{ data: Hook[] }` |
| POST | `/workspaces/:ws_id/hooks` | `{ hook_type, name, description?, config?, app_id? }` | `Hook` — `app_id` hangs it off an app of the workspace (admin; a slash command needs the app's `commands` scope), and it is removed with the app |
| GET | `/hooks/:hook_id` | — | `Hook` |
| PATCH | `/hooks/:hook_id` | `{ is_active: true }` | `{ hook, secrets }` — turns a stopped hook back on for someone allowed to make it (its type's role and every channel it is bound to), who becomes its creator; `disabled_reason` clears and `hook.enabled` is audited with the `credential` it minted. An incoming webhook gets a new `token` and an outgoing one a new `secret`, returned once in `secrets` (the `reveal` shape), so the URL or secret the last creator had stops; a slash command carries none and `secrets` is `null`, as it is for a hook that was already on. `false` is a 422: a hook is turned off by deleting it |
| POST | `/hooks/:hook_id/reveal` | — | `{ hook_id, hook_type, config, incoming_url }` — config unredacted, written to `audit_log` |
| POST | `/hooks/:hook_id/rotate` | — | same shape, after minting a fresh `token` (incoming) or `secret` (outgoing); the previous value stops working immediately |
| DELETE | `/hooks/:hook_id` | — | `{ status: "deleted" }` |
| POST | `/hooks/incoming/:token` | `{ text?, blocks?, attachments?, username?, icon_url? }` | `{ status: "ok", message_id }` — `text` is required unless `blocks` or `attachments` are sent ([bot-api.md](./bot-api.md#blocks)) |
| GET | `/channels/:ch_id/integrations` | — | `{ incoming_webhooks, outgoing_webhooks, slash_commands, workflows, can_add_webhook }` — what touches the channel, for anyone with access to it: incoming webhooks bound to it, outgoing webhooks and commands whose `channel_ids` include it, workflows whose trigger listens to it or whose steps post into or act on it; names and authors only, never a URL, token or secret |

Hook types: `incoming_webhook`, `outgoing_webhook`, `slash_command`. An outgoing webhook and a
slash command need a non-empty `config.channel_ids`; without one the 422 names the type asked
for (*slash_command requires a non-empty channel_ids array in config*).

Built-in commands run before any registered one and never leave the instance: `/away`,
`/dnd`, `/topic`, `/invite`, `/shrug`, `/remind` and `/giphy`. `/topic` and `/invite` run what
`PATCH /channels/:ch_id` and `POST /channels/:ch_id/members` run, checks and audit row
included; `/topic` answers with an empty `in_channel`, since the topic message is the answer.
An `in_channel` answer where the caller may not post comes back ephemeral, and one from a thread is a reply in that thread. `/away` switches `manual_away` on or off. `/remind` understands `me in 30m to ship`,
`me at 15:00 to call back` and `me tomorrow at 9am standup`; clock times are resolved in the
caller's own timezone and a time already past means tomorrow. Reminding somebody else needs
workspace admin, the same rule `POST /workspaces/:ws_id/later` applies. A reminder lands in the person's *Later* list.

`GET`/`POST`/`DELETE` on `/hooks` and `/workspaces/:ws_id/hooks` require a workspace
admin session, with one exception: a channel admin creates, reveals, rotates and deletes the
`incoming_webhook`s of their own channel (`authz::can_manage_channel_hook`). Outgoing
webhooks and slash commands send what people type to a third-party URL, so they stay with
workspace admins, and attaching any hook to a private channel needs its membership. Secrets in `config` (`token`, `secret`, …) are redacted on read — `reveal`
is the only way back to the plaintext value, and it leaves an audit trail. Creating an
`outgoing_webhook` requires an http(s) `config.url` and mints `config.secret` when omitted.
The address is checked on each delivery, not when the hook is saved: a private, loopback or
link-local target is refused unless the operator set `WEBHOOK_ALLOW_PRIVATE_TARGETS`, as for a
slash command or an app's request URL, and the refusal is recorded in `hook_executions` with
its reason. Redirects are never followed.

**A hook acts for the person who made it.** Every time an outgoing webhook would fire and every
time an incoming webhook is called, `authz::hook_still_acting` asks whether its creator's
account is active, they are still in the workspace, they can still read the channel, and they
still hold the role it takes to make that hook (an admin for outgoing webhooks and slash
commands, a channel moderator for incoming ones). If not, the hook is
turned off with the reason in `Hook.disabled_reason` and nothing is sent or posted. A
registered slash command asks the same of its creator before `invoke` dispatches it
(`authz::command_still_acting`, without a channel, since a workspace-wide command is called from
channels its creator was never in): one that fails is turned off and the caller gets
`unknown_command`, and a command an app owns answers `unknown_command` while the app is off.
`membership::stand_down` is what a departure runs: suspending or erasing an account does it for
every workspace and removing someone from a workspace for that one. It turns off the person's
hooks, workflows and apps, and deletes the link invites they made (email invites stay: they name
somebody else). Each is audited, `hook.disabled`, `workflow.disabled`, `bot_app.disabled` and
`invite.revoked`, by the admin who suspended the person, or with no actor for a removal.
Activating the account again turns nothing back on.
Creating an `incoming_webhook` requires `config.channel_id`, and the server mints a
`config.token`. **`POST /hooks/incoming/:token` is authenticated by that URL token,
not a session** (Slack-compatible `{ "text", "blocks", "attachments" }`); it posts to the bound channel
under the hook's creator's id with `metadata.bot = { hook_id, name, icon_url }`, and is
rate-limited per token. Blocks go to `metadata.blocks`, Slack's legacy attachments to
`metadata.legacy_attachments`; `crate::blocks` checks them against Slack's limits, turns their
`mrkdwn` into this app's markdown, and refuses an image on an address that is not public. Without
`text`, `content` is the text flattened from them and `metadata.flattened` is `true`; `content`
is what search, notifications, email and the edit history read. A message with either skips
link previews. The creator is notified of it like any other member, and a
notification about it names the bot as its sender.

**Slash commands:**

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/commands` | — | `{ data: CommandInfo[] }` — built-in and registered commands the caller can run |
| POST | `/channels/:ch_id/commands` | `{ command, text, thread_parent_id? }` | `CommandResponse` — `{ response_type: "ephemeral" \| "in_channel" \| "pending", text }`; `thread_parent_id` runs it from that thread of the channel, a reply standing for its root (422 for a thread of another channel) |
| POST | `/commands/responses/:token` | `{ text?, blocks?, attachments?, response_type?, replace_original? }` | `{ status: "ok" }` — authenticated by the token in the URL, not a session; `text` is required unless `blocks` or `attachments` are sent |

A registered command is a `slash_command` hook whose `config.url` receives a signed POST
(`X-ChatSystems-Signature`, the outgoing-webhook HMAC) with `{ command, text, channel_id,
thread_parent_id, workspace_id, user_id, request_id, response_url }`, `thread_parent_id` being
the thread it was typed in or null, as Slack's `thread_ts`, and the header `X-Chat-Request-Id` equal to
`request_id`. The app has three seconds. A body of `{ text, blocks, attachments, response_type }` is the answer
there and then (blocks that break the rules are a 400 naming the path); an empty 2xx body acknowledges, and the caller sees */deploy is working on it…*
until the app answers through `response_url`. That URL takes up to five answers within 30
minutes (`command_invocations.uses_left`, `expires_at`); after that, or with a forged token, it
is a 404. It is `{PUBLIC_URL}/api/v1/commands/responses/{id}.{mac}`, the mac an HMAC of the
invocation id under the `command-responses` key of `SECRETS_KEYS`, so the token itself is never
stored. `in_channel` posts a bot message as the caller, if they may post there, as a reply when
the command came from a thread (`command_invocations.thread_parent_id`), and
`replace_original` edits the one the invocation posted before, blocks and attachments included; `ephemeral` (the default) goes
as a `command.response` frame, with the text flattened from any blocks, carrying `thread_parent_id`, to the caller's sockets only. An answer still needs the caller to
read the channel and the hook to be on (403 otherwise).

A connection error, a timeout or a 502–504 is retried by the worker's `command_retrier` after 2
and then 8 seconds, with ten seconds each and the same `X-Chat-Request-Id`, so an app can drop
a repeat; meanwhile the caller sees */deploy is taking a moment…*. After the third failure the
caller is told */deploy could not be reached*. Any other 4xx or 5xx is the app's answer and is
never retried: on the first attempt it is a 400 with the reason, on a retry an `error` frame.
Rows past `expires_at` are purged every five minutes.

**Reminders:**

| Method | Route | Input | Output |
--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/reminders` | — | `{ data: Reminder[] }` |
| POST | `/workspaces/:ws_id/reminders` | `{ target_user_id, content, remind_at, channel_id?, message_id? }` | `Reminder` |
| DELETE | `/workspaces/:ws_id/reminders/:reminder_id` | — | `{ status: "deleted" }` — only the person the reminder is for |

---

### notifications

In-app notifications for mentions, DMs, replies, reactions, calls, reminders, and system events. Created by a background consumer listening on Redis.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/notifications` | Query: `limit=50, offset=0` | `{ data: Notification[] }` |
| POST | `/notifications/read` | `{ notification_ids: string[] }` | `{ updated: number }` |
| POST | `/workspaces/:ws_id/notifications/read-all` | — | `{ updated: number }` |
| POST | `/workspaces/:ws_id/channels/:ch_id/notifications/read` | — | `{ updated: number }` |
| GET | `/workspaces/:ws_id/notifications/unread-count` | — | `{ unread_count: number }` |
| GET | `/workspaces/:ws_id/notifications/dnd` | — | `{ dnd_until, schedule_paused_until }` — the running timer in that workspace and, if its schedule is pausing notifications now, when it resumes |
| PATCH | `/workspaces/:ws_id/notifications/dnd` | `{ dnd_until: timestamp \| null }` | `{ dnd_until, schedule_paused_until }` — `null` during a scheduled pause also resumes until the next window opens |
| GET | `/workspaces/:ws_id/notifications/schedule` | — | `{ enabled, days, start_minute, end_minute, timezone }` (weekdays 9:00–18:00, off, when never set) |
| PUT | `/workspaces/:ws_id/notifications/schedule` | `{ enabled, days: 1–7 (ISO, Monday = 1), start_minute, end_minute }` | the schedule — minutes 0–1439, start ≠ end (422 otherwise); an end before the start crosses midnight |
| GET | `/workspaces/:ws_id/notifications/email` | — | `{ mention_emails, available }` — `mention_emails` is false for a new member until they turn it on; `available` is false without SMTP |
| PATCH | `/workspaces/:ws_id/notifications/email` | `{ mention_emails }` | `{ mention_emails, available }` |
| PUT | `/channels/:ch_id/notify-level` | `{ level: "all" \| "mentions" \| "nothing" \| null }` | `{ notify_level, effective_notify_level }` — members only; `null` returns the channel to the default |
| GET | `/workspaces/:ws_id/notify-default` | — | `{ notify_default }` |
| PUT | `/workspaces/:ws_id/notify-default` | `{ level: "all" \| "mentions" \| "nothing" }` | `{ notify_default }` |
| GET | `/workspaces/:ws_id/notification-keywords` | — | `{ keywords: string[] }` |
| PUT | `/workspaces/:ws_id/notification-keywords` | `{ keywords: string[] }` | `{ keywords }` — replaces the list; each 2–64 characters, not starting with `@` or `#`, at most 50 (422 otherwise); a keyword equal to an earlier one after normalization is dropped |

All workspace-scoped routes require workspace membership.

**Notification levels.** Every channel member has a `notify_level` on `channel_members`
(`all`, `mentions`, `nothing`, or `NULL` to follow the default), and every workspace member a
`notify_default` on `workspace_members` (`mentions` unless changed). The SQL function
`effective_notify_level(stored, default, channel_type)` resolves them: a stored level wins, a
DM or group DM otherwise means `all`, and a channel otherwise takes the workspace default. The
consumer decides each recipient's reason for one `message.created`:

| Reason | When | Activity row | Frame `kind` | Push | Email |
|--------|------|--------------|--------------|------|-------|
| Mention | named or broadcast, level is not `nothing` | yes | `mention` | yes | yes |
| Reply | follows the thread, level is not `nothing` | yes | `reply` | yes | no |
| Direct | DM on `all`, not a thread reply (one also sent to the channel counts) | yes (`dm`) | `dm` | yes | yes |
| Keyword | one of the person's keywords is in the text | yes (`keyword`) | `keyword` | yes | no |
| Message | channel on `all`, not a thread reply (one also sent to the channel counts) | no | `message` | yes | no |

The first row that applies wins, so a message is one notification per person. Keywords live
in `notification_keywords`, stored with `normalized = search_fold(keyword)`, the same folding
search uses. One query per message finds the channel members whose keyword appears in
`search_fold(content)` as a whole word, the quoted lines of a forward left out as they are for
mentions: `keyword_pattern()` escapes the regex characters and requires a non-word character,
the text's edge or a character of a script written without spaces on both sides, so `deploy`
matches "Deploy!", "deploý" and "deployしました" but not "redeployed", and `c++` matches
literally. On a side where the keyword itself ends in such a script (Japanese, Chinese, Thai,
Lao, Khmer, Myanmar) no boundary is asked for, since the text has none: 会議 matches
明日の定例会議は10時から, and AWS請求 matches 今月のAWS請求書 but not xAWS請求書. The client's
`keywordRanges` highlights by the same rule.
A keyword does not bump the unread or mention counters, which are written with the message —
and only for a message shown in the channel: a reply kept in its thread counts in that thread
(*Threads*), not in the channel, unless it was also sent to the channel. A push carries
`badge_count`, the person's unread Activity across every workspace on the instance, the same
total the app shows on its icon.

Muted and `nothing` mean no reason at all. DND — `notifications_paused_until(workspace, user, at)` in
SQL, the one definition of "paused" — keeps the Activity row and drops the rest; a
frame goes to every session and push to every device unless a session is *active* (below).
A mention or DM with email on is queued in `pending_mention_emails`, once per person and
message, except a calendar reminder (see *calendars*); five minutes later the digest sweep
drops what has been read since, and emails one digest per person and workspace for what is
still unread, linking to the message when there
is one (`/app/{ws}/{channel}/{message}`) and to the workspace otherwise. The rows are claimed
and the email queued in one transaction, so two workers cannot send it twice. Its subject
names the workspace, and it says who and where, never what was said. It carries
`List-Unsubscribe` and `List-Unsubscribe-Post: List-Unsubscribe=One-Click` (RFC 8058),
pointing at `/api/v1/email/unsubscribe/{token}`, which its footer links to as well. The token
is the person's and the workspace's ids with an HMAC from `SECRETS_KEYS`. A `POST` there
turns off that person's mention emails in that workspace without signing in; a `GET`
shows a page whose button does it, so a link scanner opening the URL changes nothing. The
page then links to `/app/{ws}?preferences`, which opens *Preferences → Notifications*. The frame's `kind` also carries `reaction`, `call`, `reminder` and
`system` from the other producers; the client rings and counts on it rather than deciding
for itself. Channel listings and conversation summaries carry the caller's `notify_level` and
`effective_notify_level`.

**In the reader's words.** A notification has no title. Its `data` (`NotificationData`) holds
the ids it opens and what its words need: `sender_name`, `channel_name`, `keyword`,
`item_title`, `list_title` and `assigned`, and on a `system` row a `notice`
(`workflow_stopped` with `workflow_name` and `stopped`, `workflow_app_gone` with
`workflow_name` and `app_name`, `app_requested` with `app_request`,
`not_delivered` with `failure`). `body` is only what somebody wrote: the message, the comment,
the request. The `notification` frame carries the same `kind`, `body` and `data`, so the client
writes the title, and any line the server used to write, from its own translations in
Activity and in a desktop banner. Push and the email digest are written on the server by
`notifications::text` from `api/locales/{en,ja}.json`, whose `activity` keys are the
client's `notifications:activity` keys. The catalog is the recipient's `preferences.language`;
`browser`, which the server cannot see, reads English, and so does a string a language does not
have yet. A test refuses an `email` string with no Japanese unless it is on the test's
`AWAITING_JAPANESE` list, and refuses a listed string once its Japanese is in. So a feature can
ship its English, and the translation takes the key off the list. Counts take `key_one` for one, else `key_other`, else `key`, as i18next does.

**Active, not just connected.** An open socket is not someone looking: a tab left in the
background, or a phone that kept its socket for a while, used to hold back every push. The
client sends `{ "type": "activity", "active": bool }` — active while its page is visible and
has had input in the last two minutes, idle the moment it is hidden or unloaded — and the
gateway keeps `active:user:{user}`, a hash of connection → expiry refreshed on each heartbeat
and removed on idle or disconnect. A heartbeat renews only a connection that answered within
the last interval, give or take five seconds (`ACTIVITY_GRACE`, so a pong that comes back a
little later than the one before still counts), and removes one that did not, so a laptop shut
mid-use stops holding push back within about 35 seconds. Push is held only while some entry has not expired. Its badge is
the person's unread notifications in the workspaces they are still a member of, the number
the app shows.

**Phones.** Only the publisher of an app can push to it through APNs and FCM, so the
phone apps reach a self-hosted server's people through `chat-push-relay`, which the publisher
runs. An instance with `PUSH_RELAY_URL` and `PUSH_RELAY_KEY` set says so in `GET /push/key`
(`relay: true`), and a phone app then registers with `POST /push/devices`: its platform, its
APNs token or Firebase Installation ID (FCM sends to the `fid`), on an iPhone a VoIP token
too, and a P-256 key and auth secret it made for this server alone (`key_id` picks it on the
phone). A device is the user's until they sign out
(`DELETE /push/devices`), until any session of theirs is revoked (every phone of theirs is
forgotten; the one still signed in registers again when it opens), or until the relay answers
`410`. The worker sends a phone the same push a browser gets, under the same rules: nothing
while a session is active, in DND or in a muted channel. The push is a JSON `PhonePush`
(`title`, `body`, `path` to open, `badge`, `group`), sealed with RFC 8291 `aes128gcm`, the
encryption of Web Push, under the phone's key, so the relay carries ciphertext and the token
and nothing else; the phone opens it (a Notification Service Extension on iOS, the
`FirebaseMessagingService` on Android) and shows it. A huddle ring that finds nobody active
goes out the same way with `kind: ring` and a `huddle` in the payload, through a VoIP push on
iOS (CallKit) and a high-priority data message on Android (ConnectionService); an iPhone that
gave no VoIP token gets no ring. The worker counts `phone_push_sent_total`,
`phone_push_failed_total` and `phone_push_devices_pruned_total`.

The relay checks the bearer key, a server id with an HMAC of `RELAY_SECRET`, so it keeps no
list of servers and `RELAY_REVOKED_SERVERS` turns one off; it takes at most
`RELAY_PUSHES_PER_MINUTE` from a server (`429` with `Retry-After` past it), refuses a token or
payload that is not plain base64url, answers `503` for a platform it has no credentials for,
`410` for a token APNs or FCM call dead and `502` for any other failure, and logs the server,
platform, kind and outcome, never a token or a payload. APNs is HTTP/2 with an ES256 provider
token; FCM is HTTP v1 with an OAuth token from the service account.

**Paused.** A pause belongs to one workspace: `notifications_paused_until(workspace, user,
at)` is the later of the `/dnd` timer (`workspace_members.dnd_until`) and
`schedule_paused_until(workspace, user, at)` over that member's row of
`notification_schedules`, which is `NULL` inside the
person's window and otherwise the next time a window opens. The window is one start and
end, the same on every selected day, in `users.timezone`: the instant is turned into local
wall time, so 9:00 stays 9:00 across a DST change, and a window whose end is before its
start runs past midnight into the next day. Resuming during a scheduled pause stores the
next window's start in `workspace_members.dnd_override_until`; until then the schedule is ignored. The
push path, the email digest (pending emails wait until the person is unpaused) and the
member listing all call the same function, with the instant passed in by the caller.

---

### slack_import

Reads a Slack export into a workspace, from the app or from a shell.

**From the app** — a workspace admin uploads the zip and watches the run. The upload is one
request; the import is not. It is queued, claimed by the worker the way an export job is, and
writes its counters as it goes so a run that takes an hour has something to show.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| POST | `/workspaces/{ws_id}/slack-imports` | multipart: `archive` (the zip), `dry_run` | `ImportRun` — status `pending`; workspace admins only |
| POST | `/slack-imports` | multipart: `archive`, `workspace_name`, `dry_run` | Creates the workspace, then queues — an export *is* a workspace, and there is nothing to import into yet. The name is the caller's: Slack writes it into the file name and nowhere inside the archive, not even the manifest. Restricted like `POST /workspaces` |
| GET | `/workspaces/{ws_id}/slack-imports` | — | `{ data: ImportRun[] }` — the last 20 runs |
| GET | `/slack-imports/{import_id}` | — | `ImportRun` — status, live counts, what was skipped, and `retryable` |
| POST | `/workspaces/{ws_id}/slack-imports/{import_id}/retry` | — | `ImportRun` back to `pending`, its report cleared; workspace admins only. Only a `failed` run whose archive is still stored (`retryable`) can be retried, otherwise `409` |
| DELETE | `/workspaces/{ws_id}/slack-imports/{import_id}/archive` | — | `ImportRun` with `retryable: false` and `archive_deleted_at` set; workspace admins only. Deletes a failed run's stored archive now, audited as `slack_import.discarded`. Any other run is `409` |

**A run the worker lost fails instead of running for ever.** While a run is being imported the
worker writes `slack_imports.heartbeat_at` every 30 seconds; each poll first marks any
`running` row whose heartbeat is older than five minutes `failed` with *The import stopped
when the worker did*. A failed run keeps its archive, so *Start again* re-queues it, and the
import's idempotency makes the second attempt pick up where the first stopped. It keeps it for
`SLACK_IMPORT_KEEP_FAILED_DAYS` (default 7): once an hour the worker's `delete_kept_archives`
clears `storage_key` and sets `archive_deleted_at` on every failed or finished run older than
that which still has one, then deletes the objects. Clearing the key first is what stops a
retry racing the deletion, since `requeue` needs the key. Without a key a run is not
`retryable`, and `archive_deleted_at` is what lets the app say why.

The archive is checked for a zip's magic bytes before anything is stored, capped at 512 MB
(past that the answer is the CLI, and the error says so), kept in the same storage uploads
use, and **deleted once the worker has read it** — it is a copy of somebody's entire Slack
history and there is no reason to keep it. A finished run's `storage_key` goes and its
`archive_deleted_at` is set; migration 101 did the same for the finished runs before it.

**From a shell** — for an export too large to travel through a browser, or a migration
somebody wants to watch over ssh:

```
chat-import --workspace <uuid|slug> --export <zip-or-directory> [--dry-run] [--no-files] [--slack-token <token>]
```

**All four listings, and it says which ones were there.** `channels.json` becomes public
channels, `groups.json` private ones, and `dms.json` / `mpims.json` become `dm` and
`group_dm` channels, which the channel list never shows, so a two-person history stays out
of everybody's sidebar. A listing the export does not carry is named in the report rather
than assumed empty: an export without private channels and an export whose private channels
were quietly dropped should not look the same. A public Slack channel merges into an existing
public one of the same name. Any other one, and every private one, lands in `<name>-slack`
(then `-slack-2`, …) and the report says so, so a private history never ends up in a public
channel and nobody from Slack joins a private channel that was already here.

**Two passes, because threads are what break single-pass importers.** The first creates
users, channels, conversations and memberships; the second writes messages, so a `thread_ts`
resolves against a row that already exists. A reply whose parent is missing from the export
stays in the channel as an ordinary message rather than being dropped, and says so in the
report.

**Users are matched by email and by nothing else.** A Slack handle is not an identity.
Somebody with no matching account is created with no password, so their history is
attributed to an account only they can claim through the ordinary invite flow; a bot, or a
current account the export carries no address for, is reported rather than guessed at. A
Slack guest (`is_restricted` or `is_ultra_restricted`) joins as a guest, so it sees only the
channels it was in. An account deleted in Slack is created **suspended** — with
`slack-<id>@deleted.invalid` when the export kept no address — so its messages keep its name
and nobody can sign in as it or be invited into it; an existing account matched by email is
left as it is. Reactivating such an account sets it to `pending`, so an invite lets the person
choose a password.

**Archived stays archived, once.** A channel archived in Slack is created, filled and then
archived by the run that made it. `slack_channels.created_by_run` names that run, and
`Import::created_channels` holds only the channels whose mapping names the current run, so a
later run neither archives one an admin restored nor archives one that merged into a channel
here; the report says so for a merged one. *Start again* keeps the run's id, so a retry still
archives what its first attempt created.

**A second run leaves memberships alone.** Members are added only to a channel the current run
made. For any other channel, merged or mapped by an earlier run, `leave_members_alone` compares
its Slack members with `channel_members` and counts those who are not in it into
`memberships_left_alone`, with a note naming the channel. A mapped channel is reused as it is here, so
a later run keeps the name and the type an admin gave it. `Import::members` is the workspace's
member set, read after the mappings and grown by `import_users`; nobody outside it joins a
channel, and a DM imported with somebody who has left is created with the others and records
the absent person in `conversation_departures`, so rejoining gives it back
(`restore_conversations_in`). Both count into `memberships_not_in_workspace`.

**An erased account's writing stays erased.** `user_mappings` reports `erased` for an account
whose email is the tombstone `deleted-<id>@invalid`, and the import writes no message, file or
reaction of theirs; `messages_by_erased` counts what it left out.

**Reactions map the way the composer does.** `slack_import/emoji_shortcodes.tsv` is the full
emoji-mart shortcode set with its aliases and skin tones (`+1::skin-tone-3` is 👍🏼), generated
from the frontend's `@emoji-mart/data` by `node scripts/emoji-shortcodes.mjs` in `frontend/`.
A reaction that is not in it stays `:name:`, which renders as the workspace's custom emoji when
one of that name exists; a name that is neither is listed in the report once.

**Idempotent by construction.** `messages.slack_ts` carries the Slack timestamp the row came
from, unique per channel, and `slack_users` / `slack_channels` record what a previous run
mapped. A re-run finds them and moves on, which is also what makes an interrupted import
resumable — a 200k-message import will be interrupted.

**`--dry-run` writes nothing**, not even the run record, and reports the same counts the real
run would produce, including which items would not convert.

**An attachment becomes its own message.** This product's attachment form is a message whose
whole body is `[file: name](url)`, so a Slack message carrying both text and a file arrives as
two: the text, then the attachment. That is what makes it render and what puts it under the
same access rules as a native upload, at the cost of one extra row.

**Files are fetched, not linked.** Slack's URLs expire, so the bytes are downloaded during
the import and stored through `FileStorage`. Every fetch goes through the same SSRF guard the
webhook path uses, the token is attached only for Slack's own hosts — an export names those
URLs, and it is a file that arrives from outside — and the response is read with the size cap
applied as it streams rather than after it has all arrived; the message that carries one is written in the
composer's own attachment form, which is what makes CS-009's access rules apply to it. A file
that cannot be fetched is named in the report with the reason — deleted in Slack, hosted
outside it, no token, or a URL the guard refused — and the message it belonged to is still
imported. Running the import again with a token picks up the files a tokenless run left
behind, without duplicating the messages.

**The archive is checked against its own manifest.** `.slack-manifest.json` states a file
count and a total size; both are verified before the import starts, which catches a truncated
download before an hour of work goes into it. Its checksum is an undocumented aggregate
(`sha256-agg-v2`), so that is reported rather than pretended to be verified. The report also
carries what the manifest says the export *is* — a `MANUAL_NON_COMPLIANCE` export has public
channels only, which is worth saying before somebody concludes the import lost their DMs.

**Notes, not just failures.** The report separates what could not be imported from what is
merely worth knowing: a listing that is present but empty (different from absent), the kind of
export it was, and an account created under Slack's placeholder address for a deactivated
member — which needs to exist so their history has an owner, but which nobody will ever be
able to claim.

**Custom emoji are not in the export.** Slack keeps them behind `emoji.list`, so the import
reads them with the same token it uses for files (`emoji:read`) — or from an `emoji.json` in
the export, which some tools write, and which wins when it is there. Aliases point at the
image they alias rather than downloading it twice, and a name our own rules reject (uppercase,
too long, or one that shadows a standard emoji) is reported instead of being mangled into
something else. Without a token the run says so, rather than leaving somebody to discover it
from a message full of `:shortcodes:`.

**What it does not carry over.** Message `attachments` and Block Kit `blocks` (the `text`
fallback is imported instead), per-person starred items, edit history,
and anything an integration posted — a bot has no account here, and inventing one would put a
stranger in the member list. Each of those is counted in the report rather than passed over
in silence.

| Table | What it holds |
|---|---|
| `slack_imports` | One row per run: source, dry-run flag, status, the report as JSON, the error if it failed, and the worker's `heartbeat_at` while it runs |
| `slack_users` | `(workspace, slack user id)` → our user |
| `slack_channels` | `(workspace, slack channel id)` → our channel, DMs included |
| `messages.slack_ts` | The Slack timestamp a message came from; unique per channel |

---

### later

Slack's *Later*: one person's list of saved messages and reminders, each *in progress*,
*completed* or *archived*. An item is a saved message (`message_id`), a reminder (`text` and
`remind_at`), or both — a saved message given a due time. Saving a message is idempotent and
brings a completed or archived one back; reading the message is what entitles you to save it,
the same channel access check the message routes use. A reminder for somebody else needs
workspace admin, as `/remind` does. `chat-worker`'s reminder checker claims due items, sends
the push (unless the person lost the channel it names) and stamps `reminded_at`; the item
stays *in progress* until it is ticked, and a new `remind_at` re-arms it. Every change sends a
`later.updated` frame to the owner's sessions. Items go with the workspace membership.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/later` | Query: `status?` (`in_progress`, default; `completed`; `archived`) | `{ data: LaterItem[] }` — with the message (author, channel, content, attachments) in one round trip; in progress sorted by due time, the rest by last change |
| POST | `/workspaces/:ws_id/later` | `{ message_id }` or `{ text, remind_at, channel_id?, for_user_id? }`, `remind_at?` on either | `{ id }` |
| PATCH | `/later/:id` | `{ status?, remind_at?, clear_reminder?, note? }` | `{ status: "updated" }` — owner only |
| DELETE | `/later/:id` | — | `{ status: "deleted" }` — owner only |

---

### threads

The threads a person follows, as Slack's *Threads* view lists them. `thread_follows` holds one
row per person and thread root: whether they follow it and how far they have read. Replying
follows the thread and reads it up to the reply; the first reply follows it for the root's
author, read up to just before it; a mention in a reply follows it for the person mentioned.
A workflow's reply follows it for the author and the people mentioned the same way, but not for
the workflow's creator, who did not write it.
*Unfollow* is a row with `following = false`, so a later reply does not bring it back — only a
reply of their own or a mention does. A reply from someone else after `last_read_at` is
unread. A thread drops out of every count and list once its follower can no longer read the
channel, the same check the message routes use. Every change sends a `thread.read_state`
frame to the follower's sessions, and `chat-worker` sends followers the `reply` notification
(in-app and push, never email; mute and DND apply), except the reply's author and anyone it
mentions, who already have the mention. A huddle's thread counts its open huddle's current participants among those who can read it, so an invitee from outside the channel is notified while they are in the huddle and not after. Rows go with the workspace membership and the root.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/threads` | Query: `cursor?` (the previous page's `next_cursor`), `limit=20 (≤50)` | `{ data: ThreadSummary[], next_cursor }` — followed threads with replies, newest reply first, each with its root, its `channel` (`{ name, channel_type, is_archived, is_member }`, so a thread in an archived channel or a public one the reader left can be named), the latest three replies (oldest first), `unread_count`, `last_read_at` and `last_reply_at` |
| GET | `/workspaces/:ws_id/threads/unread` | — | `{ count }` — followed threads with an unread reply |
| POST | `/threads/:root_id/read` | — | `ThreadState` (`{ root_message_id, following, unread_count }`) — a reply's id reads its root; marks the thread's notifications read and announces `thread.read_state` |
| PUT | `/threads/:root_id/follow` | — | `ThreadState` |
| DELETE | `/threads/:root_id/follow` | — | `ThreadState` |

---

### polls

A poll is a message: its content is the question, so search finds it, and `metadata.poll`
carries the question, the options with their counts, `voters`, `closes_at`, `closed_at` and
`created_by`, never who voted. `polls`, `poll_options` (2–10, in order) and `poll_votes` hold
it; `poll_votes` has one row per option a person picked, keyed `(option_id, user_id)`, and a
partial unique index keeps a single-choice poll at one row per person. A vote locks the poll
row, replaces the caller's choice, recounts and rewrites `metadata.poll` in one transaction,
then stages `message.updated` through the outbox, so every client sees the new counts. A
closed poll refuses votes; `chat-worker`'s reminder checker closes a poll at its `closes_at`.
Creating needs the right to post in the channel (`require_channel_post`), voting needs only
read access, so everybody votes in an announcement channel; closing is for the creator or a
channel moderator. Voters of an anonymous poll are refused to everybody, its creator
included. A poll message cannot be edited. Workspace export writes `polls.jsonl` with counts
and `poll_votes.jsonl` for polls that are not anonymous.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| POST | `/channels/:ch_id/polls` | `{ question, options[], multiple_choice?, anonymous?, closes_at?, thread_parent_id? }` | `Message` — the poll message, in a thread when `thread_parent_id` is set |
| GET | `/polls/:poll_id/vote` | — | `{ option_ids }` — the caller's own choice |
| PUT | `/polls/:poll_id/vote` | `{ option_ids }` — an empty list withdraws the vote | `{ option_ids, poll }` — 409 when closed, 422 for an unknown option or two on a single-choice poll |
| GET | `/polls/:poll_id/votes` | — | `{ data: [{ option_id, user_ids }] }` — 403 on an anonymous poll |
| POST | `/polls/:poll_id/close` | — | `PollSummary` — creator or channel moderator; 409 when already closed |

---

### lists

A list is a table kept in one conversation (a channel, DM or group DM) or, with no
`channel_id`, a personal list only its creator sees. Reading it is the conversation's read
access (`require_channel_access`), editing it is the right to post there
(`require_channel_post`), so an announcement channel's list is read-only to everyone but its
posters; there is no permission system of its own. Deleting a list is for its creator or a
channel moderator. `list_columns` (at most 30) have a kind — `text`, `number`, `select`,
`multi_select`, `person`, `date`, `checkbox`, `link` — and `options`: a select's `choices`
(`{ id, label, color }`) and a number's `number` format (`plain`, `percent`, `currency` with a
three-letter code, 0–6 decimals), and `hidden`, which hides the column from the table for
everyone who sees the list. `list_items` (at most 10,000) keep `values` keyed by column
id and a `rank`, a fractional index, so moving an item rewrites that one row.

Every cell is checked against its column on the server: a select takes one of its choice ids,
a person must be a member of the list's conversation (of the workspace, for a personal list),
a date is `YYYY-MM-DD`, a link starts with `http://` or `https://`. `null` clears a cell.
`PATCH /list-items/:id` merges (`values || $1`), so two people editing different cells of one
row both keep their edit, and the same cell is last write wins. Changing a column's kind or
options converts the cells it can (number ↔ text, select ↔ text by label, a renamed choice
keeps its cells) and clears the rest, but only when `confirm_cleared` names how many: without
it the change is 409 "This change clears N cells". `POST /list-columns/:id/preview` gives the
numbers first. A change to a list's structure locks the list row; a cell edit takes a share
lock, so edits run side by side but never against a column that is changing.

`list_views` (at most 20 a list, never fewer than one; a new list starts with a "Table") are
saved on the list and shared by everyone who sees it, as in Slack; changing one takes the
right to edit the list. A view is a `table` or a `board` with a `config`: `group_by` (a board's
single-select column), `sort` (at most 3 `{ column_id, direction }`) and `filters` (at most 10,
all of which must hold, `{ column_id, op, value? }`). The server checks each rule against its
column's kind: `contains` for text and links, `is`/`is_not` with choice ids or people (`"me"`
is whoever looks), `lt`/`gt` for numbers and dates, `this_week`/`overdue` for dates,
`empty`/`not_empty`, `checked`/`unchecked`. Filtering and sorting run in the client over the
items it already holds. A column change or deletion prunes every view in the same
transaction — a deleted column's rules, a removed choice, a filter the new kind cannot take,
a board's grouping by a column that is no longer a single-select — so a saved view never
refers to what is gone.

Each change is staged in the outbox in its transaction and sent to the list's audience: the
channel for a channel list, the owner's sessions for a personal one. Frames: `list.upserted`
(created, renamed), `list.deleted`, `list.columns_changed` (the columns as they now are;
`items_rewritten` when cells were converted or dropped, so the client refetches items),
`list.views_changed` (the views as they now are), `list.item_upserted` (the row as written),
`list.item_deleted`, `list.comment_upserted` and `list.comment_deleted`. A deleted channel takes its
lists with it; retention's message window also removes list items not edited within it,
comments older than it, and deleted lists; a workspace export writes `lists.jsonl` (each list
with its columns and comments) and every list as `lists/<id>.csv`, a DM's list and personal
lists only when DMs are included.

Every item has a comment thread (`list_item_comments`, at most 4,000 characters a comment,
oldest first). Commenting takes the right to edit the list; a comment is edited by its author
and deleted by its author or a channel moderator; `list_items.comment_count` moves in the same
transaction, so the row's `list.item_upserted` carries the new count. A comment's `@[Name](id)`
mentions and a `person` cell set to someone new (not to whoever set it) stage
`list.comment_upserted` (with `mentioned_user_ids`) and `list.assigned`; the notifications
consumer turns them into a `list` notification — "Ana mentioned you on *Fix login*", "Ana
assigned you to *Fix login*" — for whoever named can read the list, with `list_id` and
`item_id` in its data and in the `notification` frame. One `date` column a list can be the
due date (`PATCH /list-columns/:id { due }`, 422 for any other kind). `list_due_assignments()`
gives every open item (its first checkbox column unchecked) with a due date by tomorrow in the
assignee's own time zone, for every person cell, if that person can still read the list; an
item due today or tomorrow becomes a Later reminder (`later_items.list_item_id`, 09:00 on the
day in their zone), kept in step when an item of that list is written and every ten minutes by
the reminder checker, which also removes one that is no longer due, assigned or open.
Completing it in Later checks the item's first checkbox column, when the person can still edit
the list.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/lists` | Query: `channel_id?` | `{ data: List[] }` — the caller's personal lists and those in conversations they can read; with `channel_id`, that conversation's |
| POST | `/workspaces/:ws_id/lists` | `{ title, description?, channel_id?, columns?: [{ name, kind, options? }] }` | `ListDetail` (`{ list, columns, views }`) |
| GET | `/lists/:list_id` | — | `ListDetail` |
| PATCH | `/lists/:list_id` | `{ title?, description? }` | `List` |
| DELETE | `/lists/:list_id` | — | `{ status: "deleted" }` — creator or channel moderator |
| GET | `/lists/:list_id/items` | — | `{ data: ListItem[] }` in rank order |
| POST | `/lists/:list_id/items` | `{ values?, after_id? }` — at the end unless `after_id` | `ListItem` |
| POST | `/lists/:list_id/columns` | `{ name, kind, options? }` | `ListColumn` |
| PUT | `/lists/:list_id/column-order` | `{ column_ids }` — every column once | `{ data: ListColumn[] }` |
| PATCH | `/list-columns/:column_id` | `{ name?, kind?, options?, hidden?, due?, confirm_cleared? }` | `ListColumn` — 409 when cells would be cleared unconfirmed |
| POST | `/list-columns/:column_id/preview` | `{ kind, options? }` | `{ converted, cleared }` |
| DELETE | `/list-columns/:column_id` | — | `{ status: "deleted" }` — its cells go too |
| PATCH | `/list-items/:item_id` | `{ values }` — only the cells named | `ListItem` |
| POST | `/list-items/:item_id/move` | `{ after_id }` — `null` moves it to the top | `ListItem` |
| DELETE | `/list-items/:item_id` | — | `{ status: "deleted" }` |
| POST | `/lists/:list_id/views` | `{ name, kind, config? }` | `ListView` — 422 for a rule its column cannot take |
| PUT | `/lists/:list_id/view-order` | `{ view_ids }` — every view once | `{ data: ListView[] }` |
| PATCH | `/list-views/:view_id` | `{ name?, kind?, config? }` — without `config`, a kind change keeps the rules that still fit | `ListView` |
| DELETE | `/list-views/:view_id` | — | `{ status: "deleted" }` — 422 for a list's last view |
| GET | `/list-items/:item_id/comments` | — | `{ data: ListComment[] }`, oldest first |
| POST | `/list-items/:item_id/comments` | `{ content }` | `ListComment` |
| PATCH | `/list-comments/:comment_id` | `{ content }` — the author only | `ListComment` |
| DELETE | `/list-comments/:comment_id` | — | `{ status: "deleted" }` — the author or a channel moderator |

---

### custom_responses

A custom response is a set of trigger phrases and a set of answers. When someone writes one of
the phrases, the workspace's responses bot posts one of the answers, picked at random, in the
same channel, or in the thread when the message was a reply.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/custom-responses` | — | `CustomResponses` `{ data, can_edit, can_rename, bot }` — members, not guests (403). `data` is oldest first, each `{ id, triggers, answers, created_by, created_at, updated_at }`; `bot` is `{ user_id, name, avatar_url }`, with `user_id` null and the instance's name and icon until the bot exists |
| POST | `/workspaces/:ws_id/custom-responses` | `{ triggers, answers }` | `CustomResponse` — an editor (`settings.custom_responders`, `members` unless set; never a guest). Phrases are trimmed, inner whitespace collapsed, blanks dropped and repeats dropped whatever the case: 1–20 of at most 100 characters. Answers are trimmed and blanks dropped: 1–20 of at most 4000 bytes (422 otherwise). 409 past 500 in a workspace. Makes the bot on first use. Audited as `custom_response.created` with the phrases |
| PATCH | `/workspaces/:ws_id/custom-responses/:response_id` | `{ triggers?, answers? }` | `CustomResponse` — an editor; each list given replaces the old one, checked as on create. Audited as `custom_response.updated` |
| DELETE | `/workspaces/:ws_id/custom-responses/:response_id` | — | `{ status: "deleted" }` — an editor. Audited as `custom_response.deleted` |
| PUT | `/workspaces/:ws_id/custom-responses/bot` | `{ name }` | `WorkspaceBot` — admins; a display name of 1–100 characters, trimmed. Makes the bot if there is none yet. Audited as `workspace_bot.renamed` |

**Built-in bots.** A workspace's own bots are rows of `workspace_bots` keyed by workspace and
`kind` (`responses` only, for now), each pointing at a `users` row with `is_bot` and a
`workspace_members` row, as an app's bot has, but with no app and no token. One is made on
first use under a transaction-scoped advisory lock on the workspace and kind, named after the
instance (`INSTANCE_NAME`) with its icon (`INSTANCE_ICON_URL`), and staging
`workspace.member_joined` so open clients load it. Its messages carry no `metadata.bot`, so
they show under its user's name with the *App* badge.

**Matching.** `consumer.rs` is `custom_responses_consumer` in `chat-worker`, consumer group
`custom_responses` on the workspace streams. On `message.created` it loads the message and
gives up when it is deleted, older than 15 minutes (a backlog after an outage is not answered),
written by a bot user, or carries `metadata.bot` (hooks, workflows, commands) or
`metadata.kind` (system messages). Text and phrases are folded the same way (`matcher.rs`):
a mention token becomes `@Label`, then NFKC, lower case, and runs of whitespace as one space. A
phrase matches where neither neighbour glues on: a letter or digit next to a letter or digit at
the phrase's edge is a word going on, unless either is in a script written without spaces
(Han, kana, Thai, Lao, Khmer, Myanmar), so *パスワード* matches inside *Wi-Fiのパスワードは？*.
The earliest match wins, the longest on a tie, skipping responses that answered in this
channel in the last 60 seconds. The bot then answers only where the author could post now
(`authz::require_channel_post`: not archived, not moderators-only for a non-moderator) and
never in a DM or a group DM, as Slack's never post in DMs with other people. In one
transaction it locks the response row, inserts a
`custom_response_replies` row keyed by the message id unless the response answered in the
channel within the minute, posts the reply and stages its `message.created`. The key makes a
replayed stream entry a no-op, and the row lock makes two messages racing in one channel
answer once.

---

### workflows

A workflow is a trigger and up to 20 steps, counting those inside branches, stored as a typed `Definition` in
`workflows.definition` and checked on every save: `models.rs` for the shape and the variables
each trigger offers, `service::check_authority` for what the builder may do (see the channel
a trigger listens to, post in the channel, message the person, a real timezone). `runner.rs`
is the `workflow_runner` loop in `chat-worker`: every 5 seconds it queues the schedules that
are due and runs queued runs. `listener.rs` is `workflow_listener`, consumer group `workflows`
on the workspace streams: a `reaction.added` or `channel.member_joined` event queues a run for
every enabled workflow listening to that channel (and emoji), with the person, channel and
message in the run's `context`. `workspace::membership::add_to_channel` and the default-channel
joins stage `channel.member_joined` with the membership row.

A `shortcut` trigger is started by a person who can post in its channel, from
`POST /workflows/:id/start` or the built-in `/workflow <name>`. A `form` step posts a card
(`metadata.form`) in the DM between the builder and its recipient, or in the trigger channel
when the recipient is the builder, writes a `workflow_forms` row and leaves the run `waiting`,
which the runner does not claim. `service::submit_form` checks the answers against the stored
fields, merges them into `context.form`, records the step done and sets the run `pending`
again, in one transaction with the card's `submitted_at` and its `message.updated`. A later
step inserts `{{form.<name>}}`; a person answer is a mention and notifies, a text answer does
not. The tick also expires forms past `expires_at` (7 days): the run becomes `expired` and the
card `expired`.

`add_list_item` writes an item into a list its builder can write to (`lists::service::writable`)
and `update_list_item` sets person, select or checkbox columns on the item an earlier step
added (`from_step`), found through `workflow_run_steps.list_item_id`. A cell is a template:
`cells::check` validates it against its column when saving (a static value parsed as the
column would, a typed variable — `{{trigger.user}}`, a person, date or choice answer — only
where it fits, any text in a text or link column) and `cells::value` turns the rendered text
into the stored value at run time, failing the step with the column's reason. The write is
`lists::service::create_item_in` / `update_item_in` on the step's transaction, followed by the
returned `ItemWrite::announce`, so list frames, assignment notifications and the due-date sync
are the ones a hand edit gives.

A `branch` tests one value: a trigger variable or form answer (`form.urgency`), a profile field
of the person who set the workflow off (`profile.<field_id>`), or a column of the item an
earlier step added or updated (`step.<n>.column.<column_id>`). It uses `equals`, `contains`,
`is_empty`, `greater_than` (a number, else an ISO date) or `one_of`, ignoring case and outer
spaces. A choice compares its label and a person its id. `then` and `otherwise` are lists of
steps, nested at most 2 deep, and the run joins after them. Steps are numbered depth first (a
branch, its `then`, its `otherwise`, then the step after it). That number is the `position` in
`workflow_run_steps`, a later step's `from_step` and the `N` of `{{step.N.…}}`. What a step on
a path asks or makes is available only further down that path. A branch's row stores
`matched`, and a step on the path not taken gets no row.

A `delay` waits `{ kind: "for", amount, unit }` (minutes, hours or days) or `{ kind: "until",
date, time, timezone }`, at most 30 days, and Postgres computes the moment. The run becomes
`waiting` with `waiting_at` and `resume_at`. Each tick, `repo::resume_due` sets due runs back
to `pending` and records the delay step in one statement under `FOR UPDATE SKIP LOCKED`, so two
workers resume a run once. A form sets `waiting_at` too, and `WorkflowRun.waiting` says where a
run waits and until when (the resume time, or when the form expires).

`add_reaction` and `reply_in_thread` act on the message a `reaction_added` trigger fired on.
`create_channel` makes a public or private channel from a name template (lowercased, spaces
to dashes), with the builder as its admin, under the workspace's channel-creator rules. It
offers `{{step.N.channel}}` and `{{step.N.channel_link}}`, and `reply_in_thread` offers
`{{step.N.message_link}}`. `add_to_channel`, `set_topic` and `archive_channel` take a
`ChannelRef`: a fixed channel, the trigger's channel, or the one an earlier step created
(`from_step`). The people to add are the trigger's person, a person answer or a user group, at
most 10, added through `membership::invite`. At run time each step checks that the builder may
still create the channel, edit its topic or archive it, and fails with the reason; saving
checks the same for a fixed channel.

An `app_step` runs a step an app offers (`app_workflow_steps`, see
[bot-api.md](./bot-api.md#workflow-steps)). The step keeps a copy of its `title`, `inputs` and
`outputs`, which `service::with_current_app_steps` refreshes from the app on every save; saving
is refused while the app can't run it (off, removed, missing `workflow.steps:execute` or
`function_executed`, nowhere to deliver) or no longer offers the step. `values` maps an input
to a template, checked against the input's kind like a list cell: a fixed value must parse, a
lone `{{…}}` must be a variable of that kind (`Definition::param_kind`), and text takes any
template. Its outputs are `{{step.N.<name>}}`. At run time the runner renders the inputs into
typed JSON, writes a `workflow_app_calls` row (`expires_at` an hour on), leaves the run
`waiting` and queues `function_executed` in `app_deliveries` (the run id as its `channel_id`),
all in one transaction. `settle_app_step` takes the app's answer under `FOR UPDATE`: outputs
checked by `app_workflow_steps::checked_outputs`, stored with the inputs on the step's
`workflow_run_steps` row, and the run `pending` again; a failure stores the app's message and
fails the run. Each tick `expire_app_calls` fails the steps nobody finished as *The app did not
finish*. Turning an app off (`stand_down`) or removing it tells the owner of each enabled
workflow that uses it once, as a `workflow_app_gone` notice.

Every save also writes `workflow_versions (workflow_id, version, definition)`. A run executes
the version it started on (`WorkflowRun.workflow_version`), so a run waiting through an edit
finishes the old way, and its history labels each step (`RunStep.label`) from that version.

A run is a row in `workflow_runs`, unique on `(workflow_id, trigger_key)` — the schedule
instant, the webhook request or the stream event id — so a trigger delivered twice is one run.
Every trigger shares one limit of 30 runs a minute per workflow (`RUNS_PER_MINUTE`); an event
past it is stored as a failed run saying it was skipped. Each step's message
commits with its `workflow_run_steps` row, and a step already recorded is skipped when a run
is picked up again. A step authorizes as the builder at that moment; the first that fails
stops the run with `Step N (…): why`. A builder who is no longer a member turns their
workflows off (`workspace::membership::detach` does it on removal, a run does it if it finds
them gone) and every admin gets a `system` notification.

Messages are bot messages (`metadata.bot = { workflow_id, name }`) whose `user_id` is the
builder. A step with *summary* appends the form answers to its text as Markdown, which stays
the content for search, notifications and other clients, and stores them as `metadata.fields`
(`[{ label, value }]`, a person as a mention) for the web client to lay out as a grid. Only mentions in the builder's text and `{{trigger.user}}` notify, not ones inside
webhook values or the reacted message.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/workflows` | — | `{ data: Workflow[] }` — yours; an admin's has everyone's |
| POST | `/workspaces/:ws_id/workflows` | `{ name, description?, definition }` | `Workflow`, on at once (`next_run_at` set for a schedule) — a builder (no guests; admins only when `settings.workflow_builders` is `admins`) |
| GET | `/workflows/:workflow_id` | — | `Workflow` — its builder or an admin |
| PUT | `/workflows/:workflow_id` | as POST | `Workflow`, `version` + 1, on or off as it was — its builder only |
| POST | `/workflows/:workflow_id/enable` | — | `Workflow`, `enabled`, `next_run_at` for a schedule — its builder only, re-checked |
| POST | `/workflows/:workflow_id/disable` | — | `Workflow` — its builder or an admin |
| POST | `/workflows/:workflow_id/owner` | — | `Workflow`, now the caller's and off, with a new `webhook_url` — a workspace admin, only when `creator_gone` (its builder left the workspace or is suspended; 409 otherwise) |
| POST | `/workflows/:workflow_id/rotate` | — | `Workflow` with a new `webhook_url`; the old one answers 401 — its builder or an admin; 409 for a workflow not started by a webhook |
| DELETE | `/workflows/:workflow_id` | — | `{ status: "deleted" }` — its builder or an admin |
| GET | `/workflows/:workflow_id/runs` | — | `{ data: WorkflowRun[] }`, the last 50, newest first, each with its steps (`label`, `matched` for a branch, `error`) and `waiting` (`position`, `label`, `until`) while it waits |
| POST | `/workflows/:workflow_id/start` | header `Idempotency-Key` optional | 202 `{ status: "accepted", run_id }` — a shortcut, by someone who can post in its channel; 404 otherwise, 409 turned off, 429 above 30 a minute |
| GET | `/channels/:ch_id/workflow-shortcuts` | — | `{ data: Shortcut[] }` — the enabled shortcuts of a channel you can post in |
| GET | `/workspaces/:ws_id/workflow-step-apps` | — | `{ data: StepProvider[] }` — a builder; the apps that offer steps, each with its steps and a `problem` (`null`, or why it can't run them now) |
| POST | `/workflow-executions/:execution_id/complete` | bot token, `workflow.steps:execute`; `{ outputs }` | `{ status: "ok" }` — the app the step was sent to (404 otherwise); 422 an output it doesn't declare, a required one missing or one of the wrong kind; 409 finished, timed out or no longer waiting |
| POST | `/workflow-executions/:execution_id/fail` | bot token, `workflow.steps:execute`; `{ error }` | `{ status: "ok" }` — as complete; `error` is 1 to 500 characters and shows in the run history |
| POST | `/workflow-runs/:run_id/forms/:position` | `{ answers: { [name]: string } }` | `{ status: "submitted" }` — its recipient only (403); 422 a bad answer, 409 answered, expired or no longer waiting |
| POST | `/workflows/webhook/:token` | any JSON object; header `Idempotency-Key` optional | 202 `{ status: "accepted", run_id }`; 401 unknown token, 409 turned off, 429 above 30 a minute |

The webhook route is public, authenticated by the token in `Workflow.webhook_url`. Audit
actions: `workflow.created`, `.updated`, `.enabled`, `.disabled`, `.deleted`, `.taken_over`.
A run checks its builder first (`authz::still_acting`): one who is suspended or gone turns the
workflow off and tells the workspace admins, and one who can no longer read the trigger's
channel fails the run.

---

### integrations (apps)

Per-workspace connected apps — Jira Cloud, Confluence, GitHub, Google Drive, Figma, Google Calendar and Outlook Calendar — and each person's own connection to them.
An admin stores the app's OAuth client (`workspace_apps`, secret sealed); a member connects
through OAuth 2.0 with PKCE, the pending `state` and verifier held in Redis for ten minutes
and readable once (`GETDEL`), bound to the member who started it. Tokens live sealed in
`app_connections`, keyed to the workspace membership so leaving the workspace removes them,
and are refreshed when they are within a minute of expiry. The unfurl consumer asks
`integrations::service::unfurl` first: a Jira issue link yields an app card fetched with the
**poster's** connection, a prompt when the poster has none, or nothing when the app is off. A
GitHub pull request, issue, commit or repository link uses the poster's connection when there
is one, otherwise GitHub's anonymous API for public repositories (cached ten minutes, shared
by everyone because it is public), and only then prompts. `/pull/N` that is really an issue,
and `/issues/N` that is really a pull request, get the right card. A Google Docs, Sheets,
Slides, Forms, Drawings or Drive link needs the poster's connection, scoped to
`drive.metadata.readonly`. A Figma file needs the poster's Figma connection
(`file_metadata:read`, `current_user:read`; client credentials go as HTTP Basic). A
Confluence page or blog post needs the poster's **Confluence** connection — its own
provider on the same Atlassian OAuth client, so a Jira connection never reads Confluence —
and its card joins the page with its space and the owner's and last editor's names
(`users-bulk`), fetched in parallel. A poster who chose *Never ask me again* for an app
(`app_prompt_optouts`) gets no prompt and the OpenGraph preview instead.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/apps` | — | `{ data: AppStatus[] }` — setup values (callback URL, scopes, steps), the caller's own connection and whether they turned the app's prompts off |
| PUT | `/workspaces/:ws_id/apps/:provider` | `{ client_id, client_secret?, enabled, reuse_from? }` | `{ status: "saved" }` — admin; the secret is required the first time. `reuse_from: "jira"` (Confluence only) or `"google_drive"` (Google Calendar only) copies that app's client ID and sealed secret server-side |
| DELETE | `/workspaces/:ws_id/apps/:provider` | — | `{ status: "removed" }` — admin; disconnects everyone |
| POST | `/workspaces/:ws_id/apps/:provider/connect` | `{ return_to? }` | `{ authorize_url }` |
| POST | `/apps/connections` | `{ code, state }` | `{ workspace_id, provider, external_account, return_to }` |
| DELETE | `/workspaces/:ws_id/apps/:provider/connection` | — | `{ status: "disconnected" }` |
| PUT | `/workspaces/:ws_id/apps/:provider/prompts` | — | `{ status: "off" }` — *Never ask me again*: the caller's links to that app fall back to the OpenGraph preview; connecting turns prompts back on |
| DELETE | `/workspaces/:ws_id/apps/:provider/prompts` | — | `{ status: "on" }` |
| POST | `/messages/:msg_id/unfurls/refresh` | — | `{ status: "refreshing" }` — author; re-runs the previews |

### calendars

Google Calendar and Outlook Calendar are two more `integrations` providers; connecting one
starts a `calendar_syncs` row for the person, and disconnecting it or removing the app deletes
it, and by `ON DELETE CASCADE` their `calendar_events`. The `calendar_worker` in `chat-worker`
ticks every 15 seconds (`calendars::service::tick`):

- **Sync.** It claims due syncs (`next_sync_at`, a two-minute lease, `SKIP LOCKED`), refreshes
  the token and reads changes: Google's `events.list` with `singleEvents` and a `syncToken`,
  Graph's `calendarView/delta` with its `deltaLink` (followed only on the Graph host). The
  first sync, and any after a 410 or Graph's `syncStateNotFound`, is a full read of the next 48
  hours, which then replaces what is stored; the window is renewed daily. Cancelled, declined
  and working-location events are removed; a private one is kept without its title. A failure
  goes to `last_error` and the next sync is five minutes later.
- **Status.** For each person whose status is on, the out-of-office event wins, otherwise the
  current accepted meeting with others that ends last. It writes 🗓️ *In a meeting* (*Busy* for
  a private one) or ⛔ *Out of office* with `status_source` set to the provider and
  `status_event_id`, expiring when the event ends. A status the person set (`status_source IS
  NULL`) is never written over, and one they cleared for that event stays cleared;
  setting or clearing it through `/workspaces/:ws_id/profile/status` clears `status_source`.
- **Away.** An out-of-office event sets `users.calendar_away_until`; the realtime presence
  query treats it like `manual_away` until then.
- **Reminders.** A minute before each event the person attends, the provider's workspace bot
  (`workspace_bots` kind `google_calendar` / `outlook_calendar`) sends a DM with the time in
  their clock format and a **Join** link button. `reminded_at` makes it once per start time.
  The message carries `metadata.calendar = "reminder"` (the agenda's says `"agenda"`), and a
  reminder is pushed and lands in Activity like any DM but never queues an email: the
  meeting has begun by the time the digest would arrive.
- **Agenda.** At `agenda_at` in the person's time zone (within two hours of it, once a day via
  `agenda_sent_on`), the day's events in one message, up to 20, on days that have any.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/calendars` | — | `{ data: CalendarState[] }` — both providers: whether set up, the caller's account and settings (`status`, `reminders`, `agenda`, `agenda_at`, `last_synced_at`, `last_error`) |
| PATCH | `/workspaces/:ws_id/calendars/:provider` | `{ status?, reminders?, agenda?, agenda_at? }` | `CalendarState` — 404 before connecting, 422 for an `agenda_at` that is not `HH:MM`; turning `status` off clears the status and away the calendar set |

Erasing a person deletes their calendar events and clears both; the person's export has
`app_connections.jsonl` (no tokens) and `calendar_events.jsonl`.

### bots

Apps a workspace builds for itself, each with a bot user and a token; the guide for whoever
writes one is [bot-api.md](./bot-api.md).

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/bot-apps` | — | `{ data: BotApp[] }` — admin |
| POST | `/workspaces/:ws_id/bot-apps` | `{ name, description?, icon_url?, scopes }` | `BotApp & { token }` — admin; 409 for a name the workspace already has |
| GET | `/bot-apps/me` | bot token | `BotApp` — the app the token belongs to |
| GET | `/bot-apps/:app_id` | — | `BotApp` — admin of its workspace |
| PATCH | `/bot-apps/:app_id` | `{ name?, description?, icon_url?, scopes?, events?, request_url?, socket_mode?, interactivity?, home_enabled? }` | `BotApp` — admin; the bot user's name and photo follow; a new `request_url` must answer the challenge first, `""` clears it |
| POST | `/bot-apps/:app_id/rotate` | — | `BotApp & { token }` — admin; the old token stops at once |
| POST | `/bot-apps/:app_id/enable` | — | `BotApp & { token }` — admin, for an app that stopped with its creator; a new bot token (shown once) and signing secret, no app-level token, and the admin becomes `created_by`; `bot_app.enabled` is audited; 409 for an app that is on |
| DELETE | `/bot-apps/:app_id` | — | `{ status: "deleted" }` — admin |
| GET | `/bot-apps/:app_id/signing-secret` | — | `{ app_id, signing_secret }` — admin |
| POST | `/bot-apps/:app_id/app-token` | — | `{ app_id, app_token }` — admin; replaces the last one and closes its sockets |
| DELETE | `/bot-apps/:app_id/app-token` | — | `{ status: "revoked" }` — admin |
| GET | `/bot-apps/:app_id/shortcuts` | — | `{ data: AppShortcut[] }` — admin |
| PUT | `/bot-apps/:app_id/shortcuts` | `{ shortcuts: [{ kind: global\|message, name, description, callback_id }] }` | `{ data: AppShortcut[] }` — admin; the whole list, at most five of each kind, `callback_id` unique in the app; audited as `bot_app.updated` |
| GET | `/bot-apps/:app_id/unfurl-domains` | — | `{ domains }` — admin |
| PUT | `/bot-apps/:app_id/unfurl-domains` | `{ domains }` | `{ domains }` — admin; the whole list, lowercased, at most five; 422 without `links:read` and `links:write` or for something that is not a host name; 409 for a domain another app holds or a built-in preview's while it is on; audited as `bot_app.updated` |
| GET | `/bot-apps/:app_id/workflow-steps` | — | `{ steps: AppWorkflowStep[] }` — admin |
| PUT | `/bot-apps/:app_id/workflow-steps` | `{ steps: [{ callback_id, title, description?, inputs, outputs }] }` | `{ steps }` — admin; the whole list, at most 20, `callback_id` unique in the app, up to 10 inputs and 10 outputs `{ name, title, kind, required }`; a step keeps its id while its `callback_id` stays; audited as `bot_app.updated` |
| PUT | `/bot-apps/me/workflow-steps` | bot token, `workflow.steps:execute`; as above | `{ steps }` — the app defines its own steps |
| POST | `/apps/connections.open` | `capp-` app-level token | `{ url }` — a `ws(s)://…/ws/v1/apps?ticket=` good once, for 30 seconds; 403 while socket mode is off |

Creating an app inserts a `users` row with `is_bot = true`, an address under `bots.invalid`,
no password and status `active`, makes it a `member` of the workspace, and stores the app in
`bot_apps` with the SHA-256 of a `cbot-` token. `find_by_email` and the instance's user list
leave bots out, so nothing that starts from an address (sign-in, password reset, SSO, SCIM,
invites) can reach one, and the mention digest skips them. Removing the app deletes the row
(and with it, by `ON DELETE CASCADE`, every hook whose `app_id` is the app), suspends the bot
user and takes it out of the workspace and its channels.

**An app stops with the admin who made it.** `stand_down` sets `bot_apps.disabled_at` and
`disabled_reason` on the apps the person created, clears the app-level token and deletes the
app's sockets. `BotRepo::authenticate` and `by_app_token` refuse a stopped app, `subscribers`,
`claim_http` and the realtime socket queries skip it, and the app directory shows it as
`disabled` with the reason. Turning it back on is `POST /bot-apps/:app_id/enable`.

**A bot token is refused everywhere by default.** `auth_middleware` resolves a `cbot-` bearer
token through `BotRepo::authenticate` (the workspace must not be deleted, the app must be on) and puts an
`AuthUser` with `bot: Some(BotToken { app_id, workspace_id, scopes })` in the request. The
`AuthUser` extractor then answers 403 for it, so a handler accepts a bot only by taking
`bots::Caller` instead and calling `caller.scoped(Scope::…)`, which is a no-op for a person
and a 403 naming the scope for a bot without it. Those handlers carry `tags = [.., "bot"]` and
a `bot` security requirement listing the scope, and `every_route_a_bot_may_call_names_its_scope`
keeps the two together. The history routes pick the scope after loading the channel:
`channels:history` for a public one, `groups:history` for anything else.

`WorkspaceMember.is_bot` makes `ChannelAccess::requires_explicit_membership` true for a bot, so
it reads and writes only where it is a channel member. `authz::require_channel_post_as` is the
one exception: with `chat:write.public` a bot posts in a public channel it has not joined.
`bots::audit_bot_writes` (inside `protected`, after the rate limit) writes `bot_app.called`
with the method and route template for every successful write a bot token makes. Writes count
against the person budgets keyed by the bot user; reads by a bot token add a `bot-read` budget
of 300 a minute.

**Events** (`app_events`). `BotApp` carries `events`, `request_url`, `socket_mode`,
`has_app_token`, `connected_sockets` and `failing_since`/`last_failure`. The signing secret is
made with the app and sealed under `bot-app-signing-secrets` (the start-up re-seal covers it).
The worker's `app_event_consumer` reads the workspace streams in its own group, turns
`message.created`, `reaction.added/removed`, `channel.member_joined`, `channel.created` and
`channel.updated` (when its `channel.is_archived` is true) into envelopes, and for each app subscribed to the event, holding
its scope and a member of its channel (`channel_created`: any public channel), inserts an
`app_deliveries` row. The row's `event_id` is derived from the stream event and the event type,
and `(app_id, event_id)` is unique, so a stream redelivery queues nothing twice. The consumer
acks the stream entry only after every row is written.

`app_deliveries` is the queue for both transports and outlives a restart of either. Only the
oldest undelivered row per app and channel may be claimed, which is what keeps a channel in
order; a claim sets a lease and counts the attempt. The worker's `app_event_sender` claims rows
of HTTP apps (lease 30 s), posts them signed with `X-ChatSystems-Signature` and, from the
second attempt, `X-Chat-Retry-Num`, and on anything but a 2xx sets `next_attempt_at` by the
5 s / 30 s / 2 m / 5 m / 10 m / 15 m ladder. Every 10 seconds it marks rows past `expires_at`
(an hour for events, a minute for commands) failed, sets the app's `failing_since` and
`last_failure`, and purges settled rows after a day; a delivery clears the failing state.

Socket mode lives in `chat-realtime` (`app_socket.rs`). `connections.open` stores the SHA-256 of
a ticket in `app_sockets`; `GET /ws/v1/apps?ticket=` consumes it (30 seconds, once, socket mode on,
an app-level token present) and marks the row connected. Each gateway node claims the head rows
of the apps with a socket on it (lease 3 s, the ack window) every 250 ms or as soon as an ack
arrives, sends each to one of the app's sockets in turn, and settles a row on
`{ "envelope_id" }`. Every 2 seconds it bumps `seen_at` on its sockets' rows; a row that is
gone (the token was replaced or revoked, socket mode was turned off, the app was removed: the
API deletes the rows or the cascade does) gets a `disconnect` frame and close code 4003. A
command owned by a socket-mode app is queued as a `slash_command` row instead of being called,
and refused at once when the app has no live socket (`seen_at` within 30 seconds).

**Interactivity** (`interactions`). Buttons, menus and modals reach the app whose message they
are in, when its `bot_apps.interactivity` is on and it has a request URL or socket mode.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/active-apps` | — | `{ data: ActiveApp[] }` — member; every app that is on, with `interactive` (its elements may be used), `home`, `hook_ids` and its global `shortcuts` (none for a guest) |
| POST | `/messages/:msg_id/actions` | `{ block_id, action_id, value? }` | `{ status: "ok" }` — reader of the channel; 404 for an element not in the message, 409 while the app's interactivity is off, 503 *The app did not respond* |
| POST | `/views/:view_id/actions` | `{ block_id, action_id, value?, values }` | `{ status: "ok" }` — the view's person |
| POST | `/views/:view_id/submit` | `{ values }` | `{ outcome: closed\|updated\|pushed\|cleared\|errors, errors }` — the top view only (409 otherwise) |
| POST | `/views/:view_id/close` | `{ all? }` | `{ status: "closed" }` — back one view, or all of them |
| POST | `/views/open`, `/views/push`, `/views/update` | bot token; `{ trigger_id, view }` or `{ view_id\|external_id, hash?, view }` | `AppView` — 422 for a used or expired trigger or a fourth view, 409 for a stale `hash` |
| POST | `/interactions/responses/:token` | no session; `{ text?, blocks?, attachments?, response_type?, replace_original?, delete_original? }` | `{ status: deleted\|replaced\|posted\|shown }` — five uses in 30 minutes; 403 for `replace_original` or `delete_original` on a message the app does not own, and for `in_channel` when the person who used the element could not post in the channel (archived, an announcement channel they do not moderate, no access to it any more) |
| GET | `/channels/:ch_id/message-shortcuts` | — | `{ data: AppShortcut[] }` — reader; the message shortcuts of the interactive apps whose bot is a member, none for a guest; also in the channel context as `message_shortcuts` |
| POST | `/app-shortcuts/:shortcut_id/run` | `{ channel_id?, message_id? }` | `{ status: "ok" }` — member, not a guest (403); a message shortcut needs `message_id` (422) in a channel the bot is in (403); 409 while the app's interactivity is off, 503 *The app did not respond* |
| GET | `/apps/:app_id/home` | — | `HomeTab { app_id, home: AppHome\|null }` — member, the caller's own Home; 404 while the app's Home tab is off or the app is off |
| POST | `/apps/:app_id/home/opened` | `{ channel_id }` | `{ status: queued\|ok }` — the caller's DM with the bot (422 otherwise); queues `app_home_opened` when the app subscribes and has a URL or socket |
| POST | `/apps/:app_id/home/actions` | `{ block_id, action_id, value? }` | `{ status: "ok" }` — an element in the caller's Home |
| POST | `/views/publish` | bot token; `{ user_id, view, hash? }` | `AppHome` — 403 for a person's token, 401 for an app that is off (its token no longer authenticates), 409 while its Home tab is off or for a stale `hash`, 422 for a `user_id` that is not a person in the workspace |

A message belongs to an app when its author is the app's bot user, or when its
`metadata.bot.hook_id` names a hook whose `app_id` is the app: a command's answer carries the
hook. Composing blocks gives every interactive element without a `block_id` or `action_id` a
short generated one. `act_on_message` checks the person can read the channel and the element
is in the message, makes a trigger (`app_triggers`, three seconds, used once) and a response URL
(`app_interactions`, five uses, 30 minutes, its token signed with `sealed::sign_id` under
`interaction-responses`, as command response URLs are under theirs), audits
`bot_app.interaction` and calls `interactions::exchange`. Over HTTP that is a signed `POST`
with a three-second timeout and no retry; over a socket it is an `app_deliveries` row of kind
`interactive` with a fresh `channel_id`, so it is a head at once, which expires with the three
seconds, so the gateway never sends it twice. The gateway's frame carries
`accepts_response_payload: true`, and the ack's `payload` is stored in
`app_deliveries.response`, which the API polls every 50 ms. No answer is a 503.

Views live in `app_views`, one row per view, `(stack_id, position)` unique; opening a view
deletes the person's other stacks in that workspace, `push` inserts at `MAX(position) + 1` only
while the stack has fewer than three, and `update` checks the `hash` in the `UPDATE`. Every change
publishes an ephemeral `views.changed` with the person's whole stack, which the gateway sends to
that user as `ServerFrame::ViewsChanged`. A submission is checked first (required inputs, text
lengths, members and channels the person may name); a refusal is answered without asking the
app. A trigger made for a command carries its invocation, so opening a modal with it tells the
person's client the command is done (`command.response` with `response_type: "modal"`).

**Home and shortcuts** (`app_home`, `app_shortcuts`). `app_homes` keeps one row per app and
person, `(app_id, user_id)` unique. `views.publish` parses the view with `parse::home` (the
message blocks on `Surface::Home`, up to 100, no `input`), upserts it with a fresh `hash`, and
when a `hash` is sent the `ON CONFLICT … DO UPDATE` carries `WHERE app_homes.hash = $6`, so a
stale one changes nothing and answers 409. It publishes an ephemeral `views.home_changed` that
the gateway sends only to that person. `app_home_opened` is an `app_deliveries` row of kind
`event`, keyed by a fresh source event, on the DM's channel.

`app_shortcuts` holds both kinds, `(app_id, callback_id)` unique; saving the list deletes the
callback IDs it no longer has and upserts the rest, so a shortcut keeps its id. A shortcut's
payload goes through `interactions::exchange` like an element's: a trigger, and for a message
shortcut an `app_interactions` row on that message for the `response_url`. Because that message
may be anybody's, `respond` refuses to replace or delete a message whose app is not the one
answering. Every change to an app (its settings, its shortcuts, turning it on, removing it,
`stand_down`) publishes `workspace.apps_changed`, which the gateway broadcasts to the
workspace; clients drop their app list, Homes and message shortcuts on it.

### app_directory

One listing of everything connected to a workspace, for *Workspace settings → Apps*.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/app-directory` | — | `AppDirectory` — any member |
| POST | `/workspaces/:ws_id/app-requests` | `{ name, reason? }` | `{ status: "requested" }` — member or above; a `system` notification for every admin and owner but the requester |

`AppDirectory` is `{ can_manage, available, installed, bot_scopes }`. `available` is the five
connected-app providers with what each may see in plain words (`Provider::permissions`) and
whether it is set up. `installed` is one `InstalledApp` per connected app, bot app, incoming
webhook, outgoing webhook, slash command and workflow, built from one query per kind:
`{ kind, id, name, description, added_by, added_by_name, added_at, permissions, every_channel,
channels, hidden_channels, health, app_id }`. `id` is the provider for a connected app and the
row's id otherwise; `app_id` is the bot app a hook belongs to. Permissions are `{ key, text }`:
a bot app's scopes through `Scope::text`, a hook's from its type and the host of its URL (never
the path or the token), a workflow's from its trigger and its kinds of step. `bot_scopes` is
every scope with its text, for the form that makes an app.

Channels come from a hook's `channel_id`/`channel_ids`, a bot user's memberships and a
workflow's trigger and `send_message` steps. One query resolves them against the viewer: a
public channel or one they are in is named, any other only counted in `hidden_channels`. A slash
command without `channel_ids` has `every_channel`. `health` is `{ state, reason?, since? }`:
`disabled` for a hook with a `disabled_reason`, `off` for one turned off or a workflow not
enabled or a connected app switched off, `failing` for a bot app with `failing_since` or a
workflow whose last run failed (its `error`), `ok` otherwise.

An admin sees everything. Anyone else sees connected apps, bot apps, slash commands for every
channel, what they added themselves, and anything touching a channel they can see, so a private
channel's webhooks and workflows stay out of the listing. Requests have their own rate budget,
`app-request`, of 10 an hour.

### sidebar

One person's sidebar layout in one workspace: their own sections, which channel sits in
which, and which of the built-in sections (`channels`, `dms`, `people`) they keep collapsed.
Nobody else ever sees it, and every query is scoped to the caller, so another member's
section id is simply not found. A channel's section lives on its `channel_members` row, so
leaving a channel forgets it and deleting a section returns its channels to *Channels*.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/sidebar` | — | `{ sections, placements, collapsed_builtins }` |
| POST | `/workspaces/:ws_id/sidebar/sections` | `{ name }` | `SidebarSection` — 1–80 characters, unique per person ignoring case (409), at most 50 |
| PATCH | `/workspaces/:ws_id/sidebar/sections/:section_id` | `{ name?, collapsed? }` | `SidebarSection` |
| DELETE | `/workspaces/:ws_id/sidebar/sections/:section_id` | — | `{ status: "deleted" }` |
| PUT | `/workspaces/:ws_id/sidebar/order` | `{ section_ids }` | `{ status: "reordered" }` |
| PUT | `/workspaces/:ws_id/sidebar/builtins` | `{ section, collapsed }` | `{ status: "saved" }` |
| PUT | `/channels/:ch_id/section` | `{ section_id \| null }` | `{ status: "moved" }` — the caller must be a channel member and own the section |

---

### admin

Instance-level administration. Requires the `admin` instance role, read from `users` on each
request whose token claims it (`auth_middleware`), so a demoted admin is refused at once with
the token they hold; the same holds for every other instance-admin check. The roles are a
ladder: a `member` signs in and joins the workspaces they are invited to, a
`workspace_creator` can also create workspaces (and import a Slack export into a
new one) without any of the admin panel, and an `admin` has all of it. A member
creates workspaces too only when an admin sets `workspace_creation_restricted` to
false; it is true by default.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/admin/health` | — | `{ status, service, version }` |
| GET | `/admin/stats` | — | `{ users, workspaces, messages, files }` |
| POST | `/admin/email/test` | — | `{ sent_to, error }`: sent now to the caller's address; `error` says in words why it did not go |
| GET | `/admin/settings` | — | `{ email_code_sign_in, email_configured, workspace_creation_restricted, other_servers_allowed, giphy_api_key }` |
| PATCH | `/admin/settings` | `{ email_code_sign_in?, workspace_creation_restricted?, other_servers_allowed?, giphy_api_key? }` | the same; changes only the settings it names (none is a 422); audited `instance.settings_changed` with what changed. `giphy_api_key` is up to 128 letters and digits, `""` removes it, and the audit row says `set` or `cleared`, never the key |
| GET | `/admin/users` | Query: `limit?, offset?` | `{ data: AdminUser[] }` — `{ id, email, display_name, status, instance_role, created_at }` |
| POST | `/admin/users/:user_id/suspend` | — | `{ status: "suspended" }` — also revokes sessions and app connections and turns off the person's hooks and workflows |
| POST | `/admin/users/:user_id/activate` | — | `{ status: "activated" }` — an account with no password and no SSO link goes back to `pending`, waiting for its invite; SCIM `active: true` does the same |
| PATCH | `/admin/users/:user_id/instance-role` | `{ role: "member" \| "workspace_creator" \| "admin" }` | `{ role }`; a 404 for an unknown user or a bot; audited `user.instance_role_changed`, and an `user.instance_role_changed { role }` frame goes to every socket of the person |
| GET | `/admin/workspaces` | Query: `limit?, offset?` | `{ data: AdminWorkspace[] }` — `{ id, name, slug, owner_id, is_active, created_at, owners }`, `owners` each `{ user_id, display_name, email, role, status }` so a workspace whose owners are all suspended shows |
| GET | `/admin/workspaces/:ws_id/members` | — | `{ data: WorkspacePerson[] }` — everyone in it but apps, with their account `status` |
| POST | `/admin/workspaces/:ws_id/owners` | `{ user_id }` | `WorkspaceMember` — makes a member an owner, for a workspace whose owner is gone; 404 outside the workspace, 400 for an app or an account that isn't active; `owner_id` moves to them when it names nobody who is still an active owner; audited `workspace.role_changed` with `instance_admin: true` |
| DELETE | `/admin/workspaces/:ws_id` | — | `{ status: "deleted" }` |
| DELETE | `/admin/users/:user_id/data` | `{ hard_delete?: bool }` | `{ status: "erased", hard_delete, removed, account }` — either way the account is tombstoned (no password, timezone or preferences), signed out and unlinked from SSO, and its passkeys, authenticator, recovery codes, keywords, push subscriptions, phones registered for push, sidebar sections, profile field values, drafts, recent searches, sign-in codes and reset links are deleted, with every photo under `avatars/<user id>/`; `account` counts `passkeys`, `authenticators`, `recovery_codes`, `keywords`, `push_subscriptions`, `push_devices`, `sidebar_sections`, `profile_fields`, `drafts`, `searches` and `photos`. `hard_delete` also removes what they wrote: their messages (a thread root someone else answered stays as an empty tombstone, its poll removed), every earlier version of them, the notifications that quote them, their reactions, poll votes, list comments, scheduled messages and *Later* items, and their files with the stored objects; `removed` counts `messages`, `edits`, `reactions`, `votes`, `comments`, `scheduled`, `polls` and `files` |
| GET | `/admin/scim/tokens` | — | `{ data: ScimToken[] }` |
| POST | `/admin/scim/tokens` | `{ description? }` | `{ id, description, token }`, the token only here |
| POST | `/admin/scim/tokens/:id/rotate` | — | `{ id, description, token }`; the old one is revoked |
| DELETE | `/admin/scim/tokens/:id` | — | `{ status: "revoked" }` |

`suspend` revokes the user immediately: it deletes their refresh tokens, sets a
Redis revocation flag the auth middleware checks (so an unexpired access token is
rejected), and closes their live WebSockets; `activate` clears the flag. Workspace
delete is a soft-delete (reversible via restore), audited in the same transaction.

---

### retention and export

| Method | Route | Who | Output |
|--------|-------|-----|--------|
| GET | `/workspaces/:ws_id/retention` | admin | `{ policy }`, `null` for keep-everything |
| PATCH | `/workspaces/:ws_id/retention` | owner | `{ policy }`; the whole policy, a missing period is *forever* |
| GET | `/workspaces/:ws_id/retention/preview` | owner | Query `message_days?, file_days?, channel_overrides?` → `{ messages, files }` past those periods now |
| GET | `/channels/:ch_id/retention` | channel access | `{ overrides_allowed, workspace_message_days, channel }` |
| PUT | `/channels/:ch_id/retention` | channel moderator | `{ message_days }`, `null` for forever; 409 while the owner has overrides off |
| DELETE | `/channels/:ch_id/retention` | channel moderator | back to the workspace's period |
| GET | `/workspaces/:ws_id/exports` | admin | `{ data: { export, download_url }[] }`, newest 50 |
| POST | `/workspaces/:ws_id/exports` | owner | `{ export }`, queued |
| POST | `/users/:user_id/exports` | self or instance admin | `{ export }`, queued |
| GET | `/exports/:id` | requester or instance admin | `{ export, download_url }` |

The list holds the workspace's exports and the person exports the caller started for its
members, which belong to no workspace. `download_url` is there only for whoever asked for the
export (or an instance admin) and only while the single-use link is unspent and unexpired.
`users.jsonl` names everyone the other files mention (`user_id`, `created_by` or `edited_by`
anywhere in a row, and the people in a list's person columns) as `{ id, name, email }`: the
workspace profile name for a member, and for someone who has left the name they had in the
workspace when they left (else the account name).
A person export writes their profile field values to `profile_fields.jsonl`, one row per
value with its `workspace_id`, `field_id`, the field's `label` and `kind`, and the `value`; an
options value also carries the option's `option_label`, since the value is the option's id.
Their drafts go to `drafts.jsonl`, one row per place with text, with its `workspace_id`,
`channel_id`, the channel's `channel_name`, the `thread_parent_id`, the `content`,
`files_left_behind` and `updated_at`. Their recent searches go to `recent_searches.jsonl`, one
row per search with its `workspace_id`, `query`, `tab`, `filters` and `searched_at`.
`files.jsonl` follows the same choices as `messages.jsonl`: without `include_dms` it leaves out
files posted in DMs, and `since`/`until` bound files by their upload time. Edits, reactions, polls and votes follow their message's date. Each workspace's
purge is audited as one `retention.purge` row with that workspace's counts; the run's total
goes only to the log and the metrics.
A channel's period change posts a message in the channel and an audit row; direct messages
keep the workspace's period.

---

### analytics

| Method | Route | Who | Output |
|--------|-------|-----|--------|
| GET | `/workspaces/:ws_id/analytics` | admin | Query `days` (7, 30 or 90), `guests?` (default true) → `{ from, to, members, active_members, daily, weekly }`: for each UTC day the members who had joined by then, those active, those who joined, messages in public channels, private channels and DMs, files and reactions; `weekly` counts distinct active members per ISO week |
| GET | `/workspaces/:ws_id/analytics/members` | admin | Same query → `{ data: { user_id, role, days_active, messages, last_active }[] }` for every current member, bots left out; `last_active` is the last day ever, not only in the window |
| GET | `/workspaces/:ws_id/analytics/channels` | admin | Same query → `{ data: { channel_id, name, channel_type, is_archived, created_at, members, guests, messages, posters, viewers, reactions, last_message_at }[] }` for every public and private channel, archived ones too, busiest first, the columns of Slack's *Channels* tab; `members` leaves guests out with `guests=false` while `guests` always counts them, `posters` and `viewers` are the members who posted in or viewed the channel in the window, `reactions` those added to its messages, `last_message_at` the last message ever |
| GET | `/workspaces/:ws_id/analytics/quiet-channels` | admin | Query `days` (30, 60, 90 or 180) → `{ data: { channel_id, name, channel_type, members, last_message_at, created_at }[] }`: the channels not archived and not default with no message in that many days (a channel never posted in counts from its creation; a system message such as a join or an archive is not a message here, nor in `last_message_at` above), the longest quiet first |
| POST | `/workspaces/:ws_id/analytics/quiet-channels/archive` | admin | `{ channel_ids }` (1 to 200) → `{ archived }`. Every id is checked first: one outside the workspace or a DM is 404, a default channel 400, and then nothing is archived. Each is archived as *Channel settings* would: a `channel.archived` audit row, the system message and `channel.updated`. One already archived is left out of `archived` |
| GET | `/channels/:ch_id/analytics` | channel moderator | → `{ from, to, channel }`, the same row as above for the last 30 days, guests counted |

`chat-worker`'s `analytics` consumer keeps `member_daily_activity`, one row per member per UTC
day they were active, from the workspace stream: `message.created` adds a message by its
channel's type and the files on it, `reaction.added` a reaction, and `channel.read_state`, now
durable, marks the reader active. Only people count: a system message (`metadata.kind`), a bot
or a webhook's message is left out. The daily totals are sums of these rows, so leaving guests
out applies to messages too, and nothing scans `messages`. Delivery is at least once, so each
counted event's id goes into `analytics_counted_events` first and a second delivery adds
nothing; ids older than a week are forgotten. `analytics_backfill.counted_from`, the time
migration 97 ran, splits the history: the worker's backfill counts every message and reaction
before it, once, and the consumer only what came after. `channel_member_activity` keeps one row
per member per channel per day they posted in it (`messages`), reacted in it (`reactions`) or read it (`read`), in the same
statement as the member row, so a channel's numbers add up to the workspace's. Migration 97
emptied the rollup and moved `counted_from` so the backfill counts both tables from the start.

Imported messages publish no `message.created`, so `insert_imported` writes each one's id into
`analytics_uncounted_imports` in its own transaction, and at the end of a run
`count_imported` deletes the workspace's rows and adds their days to both tables the way the
backfill does. It does nothing while the backfill has not finished: the backfill leaves those
messages out of its own counts and ends with the same step for every workspace, so a message is
counted by exactly one of them, and a failed run's messages are counted by the next run that
finishes. Members, the member list and the active-people counts (`daily`'s `active_members`,
`weekly`, `active_between`) take accounts that are `active`, so a suspended leaver and an
unclaimed imported account are neither members nor active members, and *Active in these days*
can't exceed *Members*. What they wrote still counts in the message, file and reaction totals.

---

### huddle

Live voice/video rooms (Slack-style huddles) on LiveKit. The media goes between each browser and LiveKit; who is in a huddle and what they are doing there runs over `chat-realtime`; this REST surface covers what the browser needs from the API.

Calls are on only while `LIVEKIT_URL` is set. Without it, start, invite and sfu-token answer 404 `Calls are off on this server`: start and invite after the workspace membership check, so a non-member still gets 403, and before anything is posted or anyone rung. Active-huddles, cancel, ice-servers and a huddle's thread answer as usual.

| Method | Route | Input | Output |
|--------|-------|-------|--------|
| GET | `/workspaces/:ws_id/ice-servers` | — | `{ ice_servers: IceServer[], ttl: number }` |
| GET | `/workspaces/:ws_id/active-huddles` | — | `{ data: { huddle_id, channel_id, initiator_id }[] }` — channels the caller is in only |
| POST | `/workspaces/:ws_id/huddles` | `{ channel_id }` XOR `{ dm_partner_id }` | `{ huddle_id, message_id }` — a DM partner must be someone the caller could message (a guest: someone they share a channel with), else 403; `message_id` is the `huddle_started` message, the root of the huddle's thread |
| GET | `/huddles/:huddle_id/thread` | — | `HuddleThread` (`{ message, in_channel }`) — the huddle's thread root; 404 for a huddle without one. Someone who cannot read the channel gets it only while they are in the huddle, with `in_channel: false`, else 403 |
| POST | `/workspaces/:ws_id/huddles/:huddle_id/invite` | `{ user_ids: string[] }` | `{ status: "ok" }` — 404 unless the huddle is open in this workspace, 403 unless the caller is in it; an invitee the caller could not message is skipped |
| POST | `/workspaces/:ws_id/huddles/:huddle_id/cancel` | — | `{ status: "ended" }` or `{ status: "active" }` — 403 unless the caller is in the workspace and is the person who started the huddle, 404 unless the huddle is in this workspace. Ends the huddle when nobody is in it and nobody is on the way in, and answers `active` when it left it open; a huddle that is already over answers `ended` |
| POST | `/huddles/:huddle_id/sfu-token` | — | `{ url, room, token, expires_at }` — 404 while calls are off, 403 unless the caller may join the huddle (the gateway's `huddle.join` check) |

**Sfu-token** signs an HS256 LiveKit access token with `LIVEKIT_API_SECRET` for the room `huddle-<huddle_id>` (recorded in `huddle_sessions.livekit_room`) and the caller as identity, valid for ten minutes, allowed to publish and subscribe. Who may join is `shared_common::huddle_access::may_join_huddle`, which reads the same `huddle_seat` the realtime gateway reads, so the two cannot drift; LiveKit only checks the signature. See "Huddle SFU (LiveKit)" in the RUNBOOK.

`IceServer` is the WebRTC `RTCIceServer` shape: `{ urls: string[], username?, credential? }`. STUN entries are always returned; a TURN entry with time-limited credentials (TURN REST API, `username = "<expiry-unix>:<user-id>"`, `credential = base64(hmac_sha1(TURN_SECRET, username))`) is added only when `TURN_SECRET` and `TURN_URLS` are configured. The browser hands the list to LiveKit's client, which uses it to reach LiveKit. See the coturn service in `docker-compose.yml` and the TURN section of `.env.example`.

**Start** generates a `huddle_id` and, in one transaction, posts a `metadata.kind="huddle_started"` system message and persists the `huddle_sessions` row with that message as `message_id`; a channel huddle then publishes `huddle.started`, a DM huddle posts its message in the two people's DM (opened if they had none) and publishes `huddle.ring` to the partner. That message is the huddle's thread. Someone in the huddle who cannot read the channel, an invitee from outside, may read the thread, react and reply in it, open its files and edit or delete their own replies, and nothing else in the channel: `authz::require_message_access` and `require_thread_post_as` fall back on `HuddleRepo::hears`, true while the message's root is the root of an open huddle and they are a participant who has not left (`huddle_participants.left_at IS NULL`). Leaving closes it. The gateway keeps the huddle's thread on each socket that joined it and delivers that thread's `message.*` and `reaction.*` events to it as well, which is why `message.deleted` and `reaction.*` carry `thread_parent_id`. When the last person leaves, the consumer merges `ended_at` and `participant_ids` (in the order they joined) into the message's metadata and stages `message.updated`, so the message can say how long the huddle lasted and who was in it. **Invite** records a `huddle_invites` row for each workspace-member invitee, which is what lets them join, and publishes `huddle.ring`. **Active-huddles** returns currently-live huddles in channels the caller is a member of — open DB sessions (`ended_at IS NULL`) intersected with live Redis room membership (`SCARD huddle:{id}:members > 0`), so abrupt-drop sessions that never emitted `huddle.ended` are excluded. The frontend fetches it on workspace load and on WS reconnect to backfill the channel huddle banner (so late-joiners see "Join" and stale banners self-heal). Live membership is ephemeral — see the `events:huddle` WS surface below. Session/participant history is persisted by `chat-worker`'s huddle consumer, which also emits `huddle.ended` when the last participant leaves; on a join it follows the huddle's thread for the person, and `huddle_participants.followed_on_join` records that a join turned the follow on: once set it stays set while they are in the call, however many more joins arrive for them (a second window, another device, a socket that reconnected before the old one was noticed gone), and a join after a leave starts it from unset; on their leave it unfollows the thread again if it is set, unless they replied there; ring/invite also raise a `Call` notification (DND-respecting). A ring to somebody who has paused the workspace carries `quiet: true`: the gateway does not deliver it, and the `Call` row still lands in Activity.

**How a join or a leave reaches that record.** A join or a leave happens on a socket, so the gateway is the one writer of a durable event outside the api: it inserts `huddle.member_joined` or `huddle.member_left` into `event_outbox`, appends it to the workspace stream, and marks the row published when the append worked (`ConnectionManager::log_membership`). The event's `timestamp` is the row's `created_at`, so every node dates it by the database's clock. A leave the gateway held (see *Huddle messages* below) is written when the wait is over, with `created_at` set back to the moment the socket closed, so a join that came after the close stays the newer of the two; its row is written with `claimed_at` set, because the relay takes any unpublished row older than five seconds and this one is older than that the moment it exists. A row Redis refused, or one the gateway did not get to mark, is appended by the worker's relay like any other, except that the relay does not publish these two live again (`EventPublisher::relay`): the room heard the event when it happened, and a client told a minute late that somebody left would drop a person who has come back. The consumer can therefore be handed a join or a leave late, twice, or after the event that followed it, and applies each by its time. `huddle_participants.changed_at` is the time of the last one applied for that person; an event older than it changes nothing, and a leave that arrives before its join is recorded so that the join does not put the person back. Only an event that changed the record follows or unfollows the thread. The huddle ends when nobody is recorded as present and no join is still on its way, meaning an `event_outbox` row for the huddle newer than what the record holds for that person (`HuddleRepo::is_over`), so a leave that overtakes somebody else's join does not close a call they are in.

**A huddle nobody joined.** Start writes the `huddle_sessions` row before anybody is in the huddle, and the consumer ends a huddle only when it applies a leave. A starter whose client never sent `huddle.join` (a refused microphone, ICE servers that did not answer, a closed tab) would leave it open for good: the channel keeps its banner, the other person's ring keeps ringing, and the message never says it is over. Two things end it, both through `huddle::service::end_if_empty`:

- **Cancel**, which the client that started the huddle calls when it could not get in. Only the starter may: anybody else in the channel could otherwise end a huddle whose starter is still answering the microphone prompt.
- **The sweep** (`huddle/expiry.rs`, supervised in `chat-worker` as `huddle_expiry`), which does not depend on that client. Every 15 seconds it takes the open huddles started more than `JOIN_GRACE` (two minutes) ago that have no `huddle_participants` row at all, oldest first and at most 100 a run, and ends each. Migration 131 indexes the open huddles for it.

`end_if_empty` ends a huddle only when its room in Redis is empty (`SCARD huddle:{id}:members`; a Redis that does not answer ends nothing) and `HuddleRepo::is_over` holds, so a first `huddle.member_joined` still waiting in `event_outbox` keeps the huddle open: the gateway adds the person to the room before it writes that row, and the row is there until the consumer has recorded the join. `service::end` is what the consumer calls on the last leave as well. `HuddleRepo::end_session` sets `ended_at` only where it is null, and only the caller whose update set it writes the message and publishes `huddle.ended`, so a cancel, the sweep on two `chat-worker` replicas and a late leave end a huddle once between them. The message gets `ended_at` and an empty `participant_ids`.

Two minutes is how long a client may take between creating the huddle and sending `huddle.join`. It makes one request for the ICE servers and opens the microphone in that time, and the second is where a person is asked: the browser's or the system's permission prompt has no timeout of its own, and somebody reading it for the first time takes a while. Two minutes covers that, and leaves the other person of a DM, who may answer at the end of a ring that lasts a minute, a minute for the same prompt. Somebody who takes longer gets `huddle.ended` in answer to their join and is told the huddle has ended. The sweep touches only huddles nobody was ever recorded in. One that somebody joined is not its business, whether everybody left and it stayed open or a killed node left a person in it (see *A person is in a huddle through their sockets* below): ending it there would date the end by the sweep and not by the last leave.

---

## chat-realtime (WebSocket Gateway)

Single WebSocket endpoint. Validates the JWT on the upgrade handshake against `JWT_PUBLIC_KEYS`, so it holds nothing that can sign one, re-checks channel/workspace membership against the DB on every subscribe/join, then relays events from Redis to connected clients: the live pub/sub channels for latency, and the per-workspace stream for replay after a reconnect. Every frame it sends is a `ServerFrame` variant (`shared/events`), and the frontend's frame union is generated from that enum. The socket is also closed when the access token's `exp` passes, so a long-lived connection can't outlive its token.

The upgrade additionally checks the `Origin` against the configured CORS origins and rejects a token covered by a revocation record. A revocation stores the moment it happened rather than a boolean, so it invalidates every token issued up to that point while leaving a later sign-in working, and it can spare one named session (`except_jti`) — which is what lets "log out my other devices" keep the device you are typing on. `session.revoked` closes the matching live sockets with close code `4001` and a reason; suspending a user closes all of theirs. Alongside `/ws/v1`, the gateway serves `/livez`, `/readyz` (DB + Redis + event-consumer liveness — it reports unhealthy if the consumer has stalled), and `/metrics` (Prometheus: connection count, consumer heartbeat age, events, backpressure drops). Presence is workspace-scoped: a client only sees the online roster and status changes for workspaces it shares. See [RUNBOOK.md](RUNBOOK.md) for ops.

**Connection:** `wss://<host>/ws/v1` — the browser sends the `access_token` `HttpOnly` cookie on the upgrade automatically (no token in the URL).

**Incoming client messages (subscribe / join / typing):**

```json
{ "type": "subscribe",     "workspace_id": "..." }
{ "type": "channel.join",  "channel_ids": ["...", "..."] }
{ "type": "channel.leave", "channel_id": "..." }
{ "type": "typing.start",  "channel_id": "..." }
{ "type": "typing.stop",   "channel_id": "..." }
{ "type": "activity",      "active": true }
{ "type": "ping" }
```

**`channel.join` takes the whole set at once.** A client joins every channel it can see the
moment it connects, and one frame per channel is what the inbound flood guard (20/s, burst 40)
exists to stop — a workspace with more channels than that used to have its socket closed by
the act of arriving. One frame, one membership query for the set, capped at 1 000 ids so the
batch cannot become the flood it replaced.

**Presence follows what a connection subscribes to.** A connection is online in every
workspace its person belonged to when it opened, and `subscribe` adds the workspace it names:
it is marked online there before the `presence.batch` is read, the heartbeat keeps it fresh,
and a clean disconnect clears it. A workspace joined after the socket opened (accepting an
invite, creating one) shows the person online as soon as they switch to it, without a
reconnect.

**A connected person is `online` or `away`.** Away is either chosen (`users.manual_away`, set
with `PUT /users/me/presence` or `/away`, and kept until the person sets it back) or idle:
`last_active:user:{id}` holds the last moment any of their connections reported input
(`activity` frames, CS-095, renewed by the heartbeat while active), and eight minutes without
it — about ten after the last keystroke, since a client reports idle after two — shows them
away. Arriving counts as activity when there is none on record. Every connection works the
status out on connect, on each `activity` frame and on each heartbeat; `presence:status:{id}`
holds the last one announced, and `SET … GET` on it means a change is published once however
many connections or nodes notice it. `presence.recompute` (from the API) is worked out only by
a node holding one of the person's sockets. `presence.batch` carries each member's status and
`presence.changed` reaches the person's own connections too, so their other devices follow.

**Replay is bounded twice.** Each workspace stream keeps 10 000 entries and an hour
(`STREAM_MAXLEN`, the worker's stream trimmer). The hour stretches to 24 while a worker
consumer still owes an entry: the trimmer never removes one that a group in `CONSUMER_GROUPS`
has not read and acknowledged, until it is a day old. The 10 000 entries are a hard limit, so a
workspace that publishes more than that during a worker outage loses the oldest. An entry is about 0.8 KB, so a busy workspace
holds about 8 MB, which is the headroom the worker's consumer group needs when it falls
behind. A reconnecting client is replayed at most 1 000 events (`REPLAY_MAX_EVENTS`, under a
megabyte through its socket). Three events in the stream are never replayed to a client:
`huddle.ring`, because the call may be over, and `huddle.member_joined` and
`huddle.member_left`, because a socket in the huddle heard them live and gets the list from
`huddle.members` when it joins, and a join after a held leave is not in the stream at all. A
client's position still moves past them. A longer gap, a position the stream has trimmed past,
or a stream that is gone answers `sync.refetch_required`, and the client refetches messages,
threads, unread counts, pins, the sidebar, Activity, *Later*, workspaces with their channels
and members, lists,
custom emoji, apps and their Home, *Sent* and drafts. The trimmer leaves a quiet workspace's
stream empty, so what was trimmed is read from `XINFO STREAM`: while entries remain, a position
older than the oldest one; once none remain, a position older than `last-generated-id`, which
outlives the entries. A client that subscribes without a position is handed `last-generated-id`
for the same reason, so it has one to resume from in a workspace quiet for over an hour. If its
socket drops before a frame reaches it, the reconnect is answered `sync.complete` when nothing
was published meanwhile and `sync.refetch_required` when something was, because the stream
cannot show that nothing was trimmed between that position and its oldest entry.

**Huddle messages (incoming client messages).** The socket carries who is in a huddle and what they are doing there; no audio or video passes through the gateway, which connects to nothing on LiveKit. After membership is verified, the server relays them to the room:

```json
{ "type": "huddle.join", "huddle_id": "...", "replaces_connection_id": "..." }
{ "type": "huddle.leave", "huddle_id": "...", "replaces_connection_id": "..." }
{ "type": "huddle.mute",   "huddle_id": "...", "audio_muted": true }
{ "type": "huddle.camera", "huddle_id": "...", "camera_on": true }
{ "type": "huddle.screenshare", "huddle_id": "...", "sharing": true }
{ "type": "huddle.hand",   "huddle_id": "...", "raised": true }
{ "type": "huddle.reaction", "huddle_id": "...", "emoji": "👍" }
{ "type": "huddle.drawing", "huddle_id": "...", "enabled": false }
{ "type": "huddle.draw", "huddle_id": "...", "sharer_id": "...", "stroke": 41, "points": [[0.25, 0.5], [0.2612, 0.5133]], "done": false }
```

A join is authorised against the huddle's own `huddle_sessions` row, never against anything the client sends: it must be open, and the caller must be in its workspace and either in its channel, one of the two people of a DM huddle, or invited (`huddle_invites`). Apart from join and leave, each is relayed only from somebody in the room, to the whole room. On join the caller gets a `huddle.members` snapshot, `{ huddle_id, user_ids }`. `replaces_connection_id` is optional on both: the `connection_id` from the `hello` of the socket this client had before the one it is on (below). A huddle holds at most `HUDDLE_SFU_MAX_PARTICIPANTS` people (default 100): the check and the insert are one Lua script on the room's Redis set, so two people racing for the last place cannot both get it, and the one past the limit gets `huddle.full { limit }` on their own socket and is not added. The limit counts people, not sockets. Someone already in the room rejoining after a reconnect always keeps their place. `huddle.member_left` is published for a user the room held, and for one this socket let in: a join fails open when Redis refuses the write, so the room may never have recorded somebody the others were told about. A person turned away gets none. When a room empties, the API consumer emits `huddle.ended`. A huddle nobody joined is ended by its starter's cancel or by the worker's sweep (see *A huddle nobody joined* under `huddle`).

**A person is in a huddle through their sockets.** The set `huddle:{id}:members` holds the people: it is what the limit counts, what `huddle.members` lists and what the API reads. Beside it the sorted set `huddle:{id}:sockets` holds one entry per socket that joined, `{user id}:{connection id}`, scored by the time until which that socket counts:

- The join script adds the entry, and the socket's node renews it on every heartbeat (30 seconds) for another 90 (`HUDDLE_SOCKET_TTL`). The times are read from Redis's clock inside the scripts, so the nodes' clocks do not have to agree.
- A socket that leaves or closes takes out its own entry and nothing else. The person leaves only when no other socket of theirs counts, and the script that removes the entry is the one that decides, so the answer is the same on every node. That is what keeps a person in the call when a window that was replaced by another one sends `huddle.leave`, when one of two tabs closes, and when a node closes, a minute late, a socket that died after the client had already joined again through another node.
- A node that is killed removes nothing. Its entries stop counting when they run out, at most 90 seconds after the last heartbeat, and the next script that reads the set deletes them, so a socket that no longer exists does not keep anybody in a huddle.
- Nothing turns an entry that ran out into a leave. If it did, a Redis that was unreachable for longer than 90 seconds would take everybody out of every huddle the moment it came back. So a person whose node was killed and who never reconnects stays in the list and in the call's record; a node that is stopped with SIGTERM does not leave that behind (below).
- A client that opened a new socket says which one it replaces: its `huddle.join` and its `huddle.leave` carry `replaces_connection_id`, the `connection_id` from the `hello` of the socket it had before. The join script and the leave script remove that socket's entry and write it into the sorted set `huddle:{id}:replaced`, where it is kept for 5 minutes (`HUDDLE_REPLACED_TTL`), longer than a dead socket lasts on its node. Both scripts do it with one function of the shared preamble (`replace_socket`) and under the caller's own user id, so naming another person's connection changes nothing. A join was authorised before its script runs; a leave is not, so its script records the socket only for a person the room lists, and a `huddle.leave` for a huddle somebody is not in still writes nothing to Redis.
- A `huddle.leave` may come from a socket that never joined. A person who leaves while their socket is down has nothing to send the leave on, so the client sends it on its next socket, and no join went before it there. The dead socket is still counted then: without the name the leave finds it, keeps the person in and is forgotten, and they stay listed until the pong timeout closes that socket and the held leave runs out. Named, it is taken out by the script that decides, so the person leaves at once when no other socket of theirs counts, and `huddle.member_left` is published by the node the leave arrived on. A person who is in the huddle through another socket stays, as with any leave, and a leave that names a socket and finds the person already out publishes nothing, so a client may send the same leave again on a later socket.
- A socket in `huddle:{id}:replaced` counts on no node. Its node's heartbeat stops renewing it, and the leave, hold and end-of-hold scripts are handed the person's other sockets on the node that runs them and count only those that were not replaced. Without that, a socket that died without its node noticing kept the person in the huddle until the pong timeout closed it, within two minutes: somebody who had left through the new socket, or closed the app, was taken out 15 seconds after the dead one was closed. That is still what happens to a client that sends no `replaces_connection_id`.
- A node closing a socket that was replaced is no leave while the person is out of the room or a hold for them is running, so nobody is told twice. When the person is still listed and no socket of theirs counts, which is the case when the node of the newer socket was killed, it holds a leave like any other close. A socket that was replaced counts again once it sends `huddle.join` itself.

**A socket that closes is not a leave yet.** A socket goes away without `huddle.leave` when the tab closes, the network drops, or the access token runs out and the gateway closes it, which happens to every client every `ACCESS_TOKEN_EXPIRY` (15 minutes) and is followed by a new socket a second later. The gateway holds that leave for 15 seconds (`HUDDLE_LEAVE_GRACE`):

- `cleanup` runs one script that removes the socket's entry and, when that was the person's last socket, writes a marker for them into the hash `huddle:{id}:leaving` and an entry into the sorted set `huddles:leaving`, scored by the time of the close. The person stays in the room's set. When another socket of theirs is still in the room, nothing is held and nothing is published.
- A `huddle.join` from the same person in that time, on any node, removes the marker in the script that takes the place. Nothing is written to `event_outbox`, so the call's record never hears of it, and `huddle.member_joined` goes out live only: the others answer with what they have on, and nobody sees the person leave and come back.
- Every node reads `huddles:leaving` once a second and finishes the holds that are due (`ws_handler::finish_held_leaves`). One script removes the entry, checks that the marker is still the one that hold wrote and that no socket of the person is in the room, and takes the person out; the node whose script did so publishes `huddle.member_left`, dated by the close. A hold that a join or a `huddle.leave` ended has no marker left and is only tidied away, and so is one for a person a heartbeat has since shown on another socket.
- The holds are in Redis and not in a node's memory, so a node that stops while it holds one loses nothing: another node finishes it, or the same one when it is back.
- A node that gets SIGTERM writes the same hold for every socket it has in a huddle before it exits (`ws_handler::hold_huddles_for_shutdown`), and from that moment lets nobody into a huddle and renews nothing, so a join arrives on the client's next socket. Whoever reconnects to another node within the 15 seconds never left; whoever does not is taken out by a node that is running, dated by the shutdown. The node has 5 seconds for this.
- A connection the node gives up on is closed by the node, and that close is like any other. The node gives up when a frame cannot be queued for a connection, because 256 are already waiting to be written (`WRITER_CHANNEL_CAP`) or because its writer has ended. That is found in the middle of a fan-out, which cannot wait for Redis, so `ConnectionManager` only marks the connection and wakes the socket's own task. The task stops serving the socket at once and runs the same `cleanup` as for any close: the hold for each huddle the socket was in, and offline for a person whose last connection it was. Until `cleanup` has run the connection stays in the node's map, so a shutdown in between still writes its hold, and it is sent nothing more, because a later frame would hide the ones the client missed. A client that is still there opens a new socket and catches up from the last event it had; when it joins again within the 15 seconds, the person never left.
- That client is told why with close code `4003` (`BACKPRESSURE_CLOSE_CODE`). The frame cannot go through the queue that was just found full, so the task hands it to the socket's writer directly, before `cleanup`. The writer finishes the frame it is in the middle of, sends the close frame and stops; what was still queued is never sent, since the client catches up from the last event it had. The web client reconnects 1 second after `4003`, as it does after any other close of a socket that had opened: the code changes what its log and the browser's network panel say, not what it does.
- After `cleanup`, whatever ended the socket, its task gives the writer at most 2 seconds (`WRITER_CLOSE_WAIT`) to write what it still has, a close frame included, and then closes the connection. A client that reads nothing delays neither `cleanup` nor the hold: it keeps the task for those 2 seconds and finds the connection closed without a close frame.
- A node finishes no hold in its first 35 seconds (`HELD_LEAVE_STARTUP_WAIT`). When the only node restarts and that takes longer than 15 seconds, every hold it wrote on the way down is already due when it is back, while the clients are still waiting out their reconnect delay, which grows to 30 seconds. Nodes that were running all along finish holds on time.
- `huddle.leave` is never held: it takes the person out at once when it comes from their last socket, or names that one as replaced. When Redis refuses the hold, the leave goes out at once.

Fifteen seconds comes from the client: it opens a new socket 1 second after the close, again within 2 seconds of that failing and within 4 of the next, so three attempts have started 7 seconds after the close and each has had more than 2 seconds for the token refresh and the handshake. The cost is that somebody who has really gone stays in the others' list for 15 seconds, and a huddle they were the last in ends that much later.

A `huddle.join` for a huddle that has ended answers `huddle.ended` on the socket that sent it, when the caller is somebody the huddle would have let in; anybody else gets no answer, as before. That answer carries the huddle and its workspace and no channel: the client takes a channel's banner down on a `huddle.ended` that names the channel, and a newer huddle may be running there by then. The live `huddle.ended` goes to the channel, or to the two people of a DM huddle, and also to everyone invited to it (`huddle_invites`), who may be outside the channel and still have its ring on screen.

**Drawing on a shared screen.** `huddle.screenshare` also records the share in the hash `huddle:{id}:screens` (sharer → `on` or `off`), which lives as long as the member set:
- A new share starts with drawing on. The write is `HSETNX`, so the screenshare frame every client re-sends when somebody joins keeps the sharer's choice.
- Stopping the share or leaving the huddle removes the entry.
- `huddle.drawing` is the sharer's switch. It is relayed only while that person is sharing.
- `huddle.draw` is relayed, with the sender's `user_id`, only when the sender is in the room and the hash says `on` for `sharer_id`; both checks are one pipelined round trip. A frame carries 1 to 64 points, each 0 to 1 on both axes, relative to the shared video; an empty one only ends a stroke (`done: true`).
- Draw frames skip the socket's flood guard, which would close a socket that drew for a few seconds. They go through their own bucket per person on each gateway node instead (`DRAW_PER_SEC` 30, `DRAW_BURST` 30). Past it they are dropped, not closed, and counted in `realtime_draw_dropped_total`.

Nothing of a drawing is stored. The frames ride `events:huddle-signal` and the room broadcast, not LiveKit.

**Outgoing events pushed to client** (live copies arrive on these pub/sub channels; the durable ones are also on `stream:ws:{id}` for replay):

| Redis channel | Event types |
|---------------|-------------|
| `events:message` | `message.created`, `message.updated`, `message.deleted`, `message.pinned` |
| `events:reaction` | `reaction.added`, `reaction.removed` |
| `events:notification` | `notification.push` |
| `events:conversation` | `conversation.created` and `conversation.converted` — fanned out to the participants; a conversation's messages are ordinary `message.*` / `reaction.*` events on its channel id |
| `events:presence` | `presence.changed` (fanned out only to workspaces shared with the subject, the subject included), `presence.recompute` (worked out by the node holding the person's socket) |
| `events:typing` | `typing.indicator` |
| `events:workspace` | `workspace.deleted`, `workspace.restored`, `workspace.emoji_changed` — a custom emoji was added or removed; members refetch the set; `workspace.member_joined` becomes `workspace.joined` for the new member on every socket, `workspace.member_removed` becomes `workspace.access_revoked` for the one who left, with `reason` `removed` or `guest_expired` (the client then says their guest access ended), and both send `workspace.members_changed` to the members subscribed to the workspace |
| `events:user` | `user.suspended` — consumed by the gateway to close the user's sockets (not pushed to clients) |
| `events:huddle` | `huddle.started`, `huddle.ended`, `huddle.ring`, `huddle.member_joined`, `huddle.member_left` — lifecycle; also consumed by the API for history + call notifications |
| `events:list` | `list.upserted`, `list.deleted`, `list.columns_changed`, `list.item_upserted`, `list.item_deleted` — to the list's channel, or to the owner of a personal list |
| `events:thread` | `thread.read_state` — sent only to the user whose thread state changed (a reply, `/read`, follow or unfollow), with its `following` and `unread_count` |
| `events:channel` | `channel.read_state` — sent only to the user whose read position moved (by `/read` or `/unread`), so their other tabs and devices update their badges; it is durable, for the analytics rollup, so a reconnect replays it to that user; `channel.member_removed` becomes `channel.access_revoked` for the removed user; `channel.updated` (the whole `Channel`) goes to everyone in the channel whenever its name, topic, description, settings, type or archived state is written; `channel.privacy_changed` `{ channel_id, workspace_id, private }` goes to the whole workspace, which is how a client that is not in the channel, and so hears none of its frames, learns that it went private and drops it, and how every client refreshes *Browse channels* |
| `events:draft` | `draft.updated` `{ workspace_id, draft }` — ephemeral, to every socket of the draft's author and nobody else's; a cleared draft comes with empty `content` |
| `events:huddle-signal` | `huddle.mute`, `huddle.camera`, `huddle.screenshare`, `huddle.hand`, `huddle.reaction`, `huddle.drawing`, `huddle.draw` — high-frequency relay, realtime-only (kept off `events:huddle` so the API consumers don't parse every draw frame) |

All events use the envelope: `{ id, event_type, payload, timestamp }`.

---

## Shared

### shared-common
- `AppError` — unified error type mapped to HTTP status codes (400, 401, 403, 404, 409, 422, 429, 500)
- CORS layer configuration
- Input validation helpers

### shared-events
- `Event` envelope with `id`, `event_type`, `payload` (`serde_json::Value`), `timestamp`
- Typed event payloads for auth, messaging, workspace, and huddle domains

---

## Event Flow

```
HTTP Request
  → API handler
  → PostgreSQL write + event_outbox row (one transaction)
  → XADD stream:ws:{id} + PUBLISH events:*      (outbox relay covers a crash in between)
  → chat-realtime event consumer → WebSocket PUSH to subscribed clients
  → chat-worker consumer groups  → notifications, webhooks, history (each event once)

Huddle join or leave on a socket
  → chat-realtime: event_outbox row → XADD stream:ws:{id} → row marked → PUBLISH events:huddle
    (the outbox relay appends a row the gateway could not, and does not publish it again)
  → chat-worker huddle consumer → call record, thread follow, huddle.ended

Socket in a huddle closes without huddle.leave, or its node gets SIGTERM
  → chat-realtime: entry removed from huddle:{id}:sockets
  → another socket of the person is still in the room → nothing more
  → the socket was replaced by a newer one, and the person is out or a leave is held → nothing more
  → otherwise: marker in huddle:{id}:leaving + entry in huddles:leaving
  → same person joins again within 15 s, on any node → marker removed, PUBLISH only
  → otherwise any node, once a second → person removed → the leave above, dated by the close

Huddle started and nobody sends huddle.join
  → the starter's client: POST …/huddles/{id}/cancel when it could not get in
  → chat-worker huddle_expiry, every 15 s: open huddles older than 2 min with nobody recorded
  → either: Redis room empty and no join waiting in event_outbox → message updated, huddle.ended
```
