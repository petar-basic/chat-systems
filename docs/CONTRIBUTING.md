# Contributing & Running

How to run Chat Systems for development and production, and the standards the
codebase holds itself to. For the *why* behind the design, see
[backend.md](./backend.md) and [frontend.md](./frontend.md).

## Prerequisites

- **Docker** + Docker Compose v2 (the only hard requirement for running the stack)
- **Rust** stable (with `rustfmt` + `clippy`) — for host-run backend development
- **Node** 22.22+ — for host-run frontend development (required by React Router 8)

## Configuration

All configuration is via environment variables. Copy the template and fill in the
secrets — `docker compose` auto-loads `.env`; the API and the worker refuse to start
without `JWT_SIGNING_KEYS` or `SECRETS_KEYS`, and the gateway without `JWT_PUBLIC_KEYS`.

```bash
cp .env.example .env
key=$(openssl genpkey -algorithm ed25519 -outform DER | base64)
echo "JWT_SIGNING_KEYS=k1:$key"
echo "JWT_PUBLIC_KEYS=k1:$(echo "$key" | base64 -d | openssl pkey -inform DER -pubout -outform DER | base64)"
echo "SECRETS_KEYS=k1:$(openssl rand -base64 32)"
```

The full list with defaults lives in [`backend/api/src/config.rs`](../backend/api/src/config.rs).

## Running

### Full stack in Docker (quickest)

```bash
docker compose --profile frontend up -d --build
ADMIN_PASSWORD=... ./seed.sh         # optional demo data
```

- App: http://localhost:8080 · MailHog: http://localhost:8025
- Convenience ports (Postgres 5433, Redis 6380, MailHog 1025/8025) are bound to
  `127.0.0.1` only.

Huddles need LiveKit. To have them, set these in `.env`:

```bash
LIVEKIT_URL=ws://localhost:7880
LIVEKIT_API_KEY=chat
LIVEKIT_API_SECRET=<openssl rand -hex 32>
```

and start the `calls` profile too:

```bash
docker compose --profile frontend --profile calls up -d --build
```

That LiveKit is published on loopback only, so it serves this machine and no other;
[`docker/livekit/livekit.local.yaml`](../docker/livekit/livekit.local.yaml) configures it.

### Local development (run the binaries on the host)

Run infra in Docker, and the api / realtime / SPA on the host for fast iteration.

```bash
# 1. Infra only (Postgres, Redis, MailHog; for huddles add --profile calls and set the
#    LIVEKIT_* values above in the root .env)
docker compose -f docker-compose.yml -f docker-compose.dev.yml up -d

# 2. backend/.env for the host binaries — reuse the secrets from your root .env, do NOT commit
cat > backend/.env << EOF
DATABASE_URL=postgres://chat:${POSTGRES_PASSWORD}@localhost:5433/chatsystems
REDIS_URL=redis://127.0.0.1:6380
ADMIN_EMAIL=admin@dev.local
ADMIN_PASSWORD=${ADMIN_PASSWORD}
SMTP_HOST=localhost
JWT_SIGNING_KEYS=${JWT_SIGNING_KEYS}
JWT_PUBLIC_KEYS=${JWT_PUBLIC_KEYS}
SECRETS_KEYS=${SECRETS_KEYS}
LIVEKIT_URL=${LIVEKIT_URL}
LIVEKIT_API_KEY=${LIVEKIT_API_KEY}
LIVEKIT_API_SECRET=${LIVEKIT_API_SECRET}
EOF

# 3. Backend (three terminals; chat-worker is optional unless you are working on
#    webhooks, reminders, notifications or scheduled messages)
cd backend && cargo run --bin chat-api
cd backend && cargo run --bin chat-worker
cd backend && cargo run -p chat-realtime

# 4. Frontend — Vite on :3001, proxies /api → :3000 and /ws → :3004
cd frontend && npm install && npm run dev
```

### Production (HTTPS, restart policies, backups)

The production override adds a Caddy edge proxy (automatic Let's Encrypt TLS),
`restart: unless-stopped`, resource limits, S3 storage (RustFS), real SMTP, an
`autoheal` sidecar that restarts containers Docker marks unhealthy, and two
backup sidecars — `db-backup` (verified `pg_dump`) and `storage-backup`
(`rclone copy` of the upload bucket). Point your domain's DNS at the host first.

```bash
# Required in .env: DOMAIN, ACME_EMAIL, JWT_SIGNING_KEYS, JWT_PUBLIC_KEYS, SECRETS_KEYS, POSTGRES_PASSWORD,
#   MINIO_ROOT_PASSWORD, SMTP_HOST, SMTP_FROM_ADDRESS
# Optional in .env: VERSION (tags the app images for rollback — set to a git SHA
#   or release tag), BACKUP_OFFSITE_REMOTE (off-host copy of each verified dump).
docker compose -f docker-compose.yml -f docker-compose.prod.yml \
  --profile frontend --profile s3 up -d --build
```

Huddles need LiveKit beside this, from its own compose file: [RUNBOOK.md](./RUNBOOK.md),
*Huddle SFU (LiveKit)*.

Caddy is the only service of this stack that publishes public ports (80/443); everything else
stays on the docker network. `PUBLIC_URL=https://$DOMAIN` makes auth cookies
`Secure`; HSTS and other security headers are applied at the edge and in nginx.
Postgres dumps land in the `pg_backups` volume and the copied upload bucket in
`storage_backups`. For backup, restore, upgrade, and rollback procedures see
[RUNBOOK.md](./RUNBOOK.md).

## Project layout

```
backend/
  api/        library + two binaries — chat-api (stateless REST API) and
              chat-worker (background consumers); feature modules under src/
  realtime/   chat-realtime binary — WebSocket gateway
  shared/     shared crates (common errors/CORS/validation, event envelopes)
  migrations/ SQL migrations (run automatically on api start)
frontend/
  src/        React SPA (features/, components/, hooks/, stores/, lib/, shared/)
  e2e/        Playwright end-to-end tests
desktop/      Tauri 2 app for macOS and Windows (see desktop/README.md)
docker/       Caddyfile, bucket init, the Postgres image with pg_bigm, Postgres + upload backup scripts, MinIO → RustFS migration
docs/         this folder
```

## Coding standards

### Backend (Rust)

- **Feature-modular layering.** Each feature owns `mod / models / repo / routes`, plus
  `service / publisher / consumer / executor / storage` where warranted. Routes parse +
  authorize + delegate; **all SQL lives in repos**; features don't reach into another
  feature's repo. CI refuses a query in a route file (`.github/scripts/check-route-sql.sh`).
  What another feature calls does not live in a route file: it belongs in the owner's service,
  publisher, models or a module of its own. CI refuses a feature that reaches into another
  feature's route file (`.github/scripts/check-route-imports.sh`).
  A feature asks another feature's service, not its repo. `WorkspaceService` keeps its repo
  private and offers named reads (`workspace/reads.rs`). The uses of other repos that already
  exist are listed in `.github/scripts/repo-access-baseline.txt`; CI refuses a new one
  (`.github/scripts/check-repo-access.sh`). After removing one, run the script with `--update`.
  A message is posted through `messaging::posting`, whoever its author is.
  See [backend.md](./backend.md) for the full contract.
- **No `unwrap` / `expect` / `panic` in request paths** — return `AppError`. Startup
  config validation is the only place that fails fast.
- **Parameterized SQL only** (sqlx bind params) — never string-built queries.
- **Permission checks come from `authz`.** `backend/api/src/authz.rs` holds the only
  definition of each predicate (`require_workspace_member`, `require_workspace_role`,
  `require_channel_access`, `require_channel_moderator`). A direct message is a channel,
  so `require_channel_access` is the conversation check too. Never re-derive one in a feature module or in
  SQL — the rules drifted that way before and it cost real access-control bugs. A
  query that needs to reproduce channel visibility asks `ChannelAccess`, it does not
  restate the rule.
- **Sessions end through `sessions::revoke`.** Deleting refresh tokens, marking access
  tokens invalid and closing live sockets belong together; the three steps have drifted
  apart before.
- **Every `String` in a request DTO has a validator, declared on the field.** Request DTOs
  derive `garde::Validate` and each field names its rule from
  `shared_common::validation::rules` (`#[garde(custom(rules::message_content))]`, or
  `inner(custom(...))` on an `Option`); the handler's first line is `req.validate()?`.
  `shared_common::validation` is still the only place a limit is written down — the rules
  module wraps those functions so the messages stay the product's, not the library's. A
  column that happens to be wide enough is not validation — it produces a 500 where the
  answer is 400. Deliberate exceptions (login and forgot-password, where an early
  rejection would be an oracle) are listed in the roadmap, not left implicit.
- **A unique violation a user can trigger is a 409.** Use
  `shared_common::errors::is_unique_violation`; never let a raw database string reach the
  wire as a 500.
- **Effects re-check at the moment of the effect.** Anything detached from the request
  that produced it — the scheduled dispatcher, the reminder checker — re-runs the same
  `authz` predicate the interactive handler runs. Authorization granted days ago is not
  authorization now.
- **A durable event is staged in the transaction that writes its row.** `EventPublisher::stage`
  inserts into `event_outbox` on the caller's connection; the route commits, then calls
  `dispatch`, which publishes and marks the row. Repo write methods come in pairs for this —
  `create_message_in(&mut conn, …)` for a caller that owns the transaction, `create_message`
  for one that does not. `publish_scoped` on a durable type still works from anywhere and
  goes through the outbox in a transaction of its own, so it is at-least-once but not atomic
  with anything; use it only where there is no row to be atomic with. The worker's relay
  publishes whatever the fast path missed. The gateway has no `EventPublisher`: for the
  huddle join and leave it originates it does the same three steps itself
  (`ConnectionManager::log_membership`), and the relay only appends those two, because the
  room has already heard them.
- **Every WebSocket frame is a `ServerFrame` variant.** The gateway builds frames from
  `shared_events::frames::ServerFrame` (tagged by `type`), never from ad-hoc JSON, and
  `cargo run --bin chat-ts-events > ../frontend/src/api/serverFrames.ts` generates the
  TypeScript union the frontend switches over. Message shapes inside a frame come from the
  OpenAPI schema, so a field is declared once. A new frame is a new variant, and CI fails
  until the generated file is regenerated.
- **Realtime delivery is at-least-once.** Anything reading the event log has to tolerate
  seeing an event twice: replay overlaps the live tail on purpose, and consumer groups
  redeliver what was not acknowledged. Handlers upsert by id; anything with an outward side
  effect (a webhook call, an email) claims a row first. Acknowledge in a way that cannot be
  skipped: the per-event work is a function that returns whether the event was handled, and
  the loop passes that to `StreamGroup::settle`, so a `continue` cannot skip it. Return
  `false` only where trying again repeats nothing outward.
- **Replay must reuse the live path's routing.** New event types go through
  `handle_event_for`, which takes an `Audience`; never add a second delivery path for
  replayed events. That is where a backlog starts carrying channels the client cannot see.
- **Destructive actions are recorded through `audit::record`.** Anything that deletes,
  removes, grants or reveals takes a `ClientIp` extractor and writes one `AuditEntry`
  with a typed `AuditAction`. Adding a variant to the enum is part of the change, not a
  follow-up — the read side filters on `action`, so a free-string call site is an entry
  nobody will ever find. `record` never returns an error to the handler: the action has
  already happened, and failing the request on the trail turns an audit problem into an
  availability one.
- **Every query is `sqlx::query!` / `query_as!` / `query_scalar!`.** Decided 2026-08-07,
  completed 2026-09-02: the macros check SQL and column types against the schema at
  compile time, so models carry no `sqlx::FromRow` and a column list is spelled out (no
  `SELECT *`). The one runtime query is the search backfill, whose table name is chosen
  at runtime. `backend/.cargo/config.toml` points `DATABASE_URL` at the dev database for
  local builds; after changing a query or a migration run
  `cargo sqlx prepare --workspace -- --all-targets` and commit `.sqlx/` — image builds
  set `SQLX_OFFLINE=true` and have no database, so a macro without a cache entry breaks
  the Docker build. CI enforces this with `cargo sqlx prepare --check`. Column
  annotations: `AS "col: EnumType"` for Postgres enums, `AS "col!"` for NOT NULL columns
  sqlx cannot prove (defaults, aggregates, expressions), `AS "col?"` for columns from a
  `LEFT JOIN`, and `$1::text` when sqlx reports inconsistent parameter types.
- **The API contract is generated, not hand-written.** Handlers carry `#[utoipa::path]`
  and their request and response types derive `ToSchema`; `chat-api` serves the result at
  `/api/v1/openapi.json`, and `cargo run --bin chat-openapi > ../frontend/src/api/openapi.json`
  writes it to the repo. The frontend turns that into `src/api/schema.d.ts` with
  `npm run api:types` and calls the API through `apiClient.typed(...)`, so a route change
  that the frontend has not caught up with fails `tsc`, not a user. CI checks both generated
  files are current. Every feature router except SCIM and OIDC is an `OpenApiRouter` and is
  registered in `openapi::typed_routes` (or `public_routes` for the handful reachable
  without a session); a new route is not mounted until it is on that list, which is the
  point. utoipa uses the handler's function name as the `operationId`, and
  `openapi-typescript` keys its `operations` map by that id, so two features sharing a
  handler name (`send_message` on channels and on conversations) silently hand one path
  the other's types; the `operation_ids_are_unique` test refuses that, and the fix is
  `operation_id = "<feature>_<handler>"` on both. Schema names collide the same way
  (two `MarkReadRequest` structs became one schema), so request/response type names are
  unique across the crate. Ad-hoc `serde_json::json!` responses are not used — shared shapes live in
  `crate::dto` (`DataList<T>`, `DataItem<T>`, `StatusResponse`), feature shapes in the
  feature's `models.rs`.
- **The tests read `DATABASE_URL` and `REDIS_URL` from `backend/.cargo/config.toml`.** Both
  point at the host-side ports compose publishes (5433 and 6380), so the suite runs with no
  environment prefix. Neither is forced, so exporting either one still wins — which is how
  CI aims them at its own services.
- **One statement per `-- no-transaction` migration.** Postgres wraps a multi-statement
  string in an implicit transaction, so `CREATE INDEX CONCURRENTLY` fails with *cannot run
  inside a transaction block* even in a migration marked `-- no-transaction`. A batched
  backfill cannot live in a migration either — there is nowhere to commit between batches;
  put it in the worker (see `search::backfill`).
- **`#[sqlx::test(migrations = "../migrations")]`, always.** A bare `#[sqlx::test]` gets an
  empty database and every test in the file fails with `relation "users" does not exist` —
  which reads like a broken fixture rather than a missing attribute.
- Formatted with `cargo fmt`; lints clean under `cargo clippy --workspace --all-targets -- -D warnings`.

### Frontend (TypeScript / React)

- **Strict TypeScript** — no `any`, no `@ts-ignore`, no `eslint-disable`. `tsc -b` clean.
- **No editor instance for read-only content.** Messages render through
  `MessageContent`, which walks a parsed tree into elements. TipTap belongs in the composer
  and the inline edit form, where something is actually being edited — one instance at a
  time. A `useEditor` call anywhere else is a performance bug (CS-024 measured it at 601× on
  a 500-message channel).
- **No `dangerouslySetInnerHTML` on message content, ever.** The renderer maps parsed nodes
  to elements directly, so the XSS posture is a property of the code rather than of a
  sanitiser's configuration.
- **Feature-modular** under `src/features/*` with barrels; smart logic lives in hooks,
  views stay thin (e.g. `useWorkspaceController` + `WorkspacePage`).
- **State split**: TanStack Query for server state, Zustand for UI state; WebSocket events
  reconcile into the Query cache via `wsQuerySync`.
- **Query keys always go through the `QUERY_KEYS` factory** — never hand-built arrays.
- **No server state inside `MessageContent`.** It renders once per message, and a `useQuery`
  there also makes every test of it need a `QueryClient` to render text. Workspace-wide data
  the renderer needs — custom emoji, your own group ids — is populated into a Zustand store
  by `useWorkspaceController`, the way `useUserCache` already works.
- **Typecheck with `tsc -b`, not `tsc --noEmit`.** The bare form picks up a different
  project in this repo and passes while CI fails.
- Formatted with Prettier; lints clean under ESLint (which includes `react-hooks` rules).

### Both

- **Write zero comments.** Prefer names and structure that don't need them; if a comment
  feels necessary, treat it as a sign to refactor.
- Keep changes surgical and consistent with the surrounding code.

## Formatting

One-time, after cloning:

```bash
git config core.hooksPath .githooks
```

`.githooks/pre-commit` then runs `cargo fmt --all` and `npm run format` whenever a commit
touches a Rust file or a frontend `.ts`/`.tsx`, and re-stages what it changed — the same
two commands CI checks with, so a commit cannot fail CI on formatting alone. A staged file
that also carries unstaged edits is reformatted but left out of the commit, and named, so
partial staging survives. `git commit --no-verify` skips the hook.

## Testing

```bash
# Backend — integration tests against an ephemeral Postgres (+ Redis for realtime)
# cargo-nextest runs each test in its own process and kills one that stops
# making progress after 60s, instead of letting it hang the run.
cd backend && cargo nextest run --workspace

# Frontend — unit/component tests
cd frontend && npm run test

# Frontend — end-to-end (needs the stack running + seeded; set the admin password)
cd frontend && npx playwright install --with-deps
E2E_PASSWORD=<admin password> E2E_BASE_URL=http://localhost:8080 npm run test:e2e
```

The E2E suite drives two logged-in browser contexts against the running stack and
covers the realtime paths (messages, threads, reactions, typing, mentions and
notifications, DMs, unread state), the role matrix, the invite → registration flow,
gateway-restart reconnect/backfill, and hostile-payload rendering. The huddle specs need
the stack started with the `calls` profile. The suite restarts the `realtime` container in one
test, so run it against a local stack, not a shared one.
A global setup clears Redis login-throttle keys before each run
(`E2E_SKIP_THROTTLE_RESET=1` disables that; raise `LOGIN_ATTEMPTS_PER_IP` instead
when the stack is not reachable via `docker compose`).

Backend integration tests provision a real Postgres per test via `#[sqlx::test]`, run
migrations, and drive the full Axum stack — including the authorization matrix
(member-ok / non-member-forbidden / no-token / not-found) for every endpoint. That Postgres
needs pg_bigm: the compose `postgres` has it, and any other needs it installed and preloaded
(RUNBOOK, *Postgres and pg_bigm*).

## CI

[`.github/workflows/ci.yml`](../.github/workflows/ci.yml) runs on every push to
`main` and every PR, all steps **blocking**:

- **Backend:** `cargo fmt --check`, `clippy -D warnings`, `cargo build`, `cargo nextest run`
  (against a live Postgres built from `docker/postgres`, for pg_bigm, and a Redis service
  container), then `cargo audit`.
- **Frontend:** `audit-ci` (`npm audit` failing on high and critical), `prettier --check`,
  `eslint`, `tsc -b`, `vite build`, `vitest`. An advisory that does not apply is allowed in
  `frontend/audit-ci.jsonc` with its reason in `notes` and an `expiry`, after which the
  audit fails again, as `backend/.cargo/audit.toml` does for `cargo audit`.
- **Desktop:** on macOS and Windows, `cargo fmt --check` (macOS), `clippy -D warnings`,
  `cargo test`, then a debug build of the `.app` and of the NSIS installer.

These jobs are **path-filtered**: a `changes` job resolves which trees the PR touched,
and each language job runs only when its tree changed. A docs-only PR runs neither.
Editing `ci.yml` itself re-runs all of them, so a broken filter cannot silently disable the
checks it selects.

- **E2E:** boots the real stack with `docker compose --profile frontend --profile calls`, seeds
  it, and runs the Playwright suite, uploading the report, screenshots and container logs on
  failure. It is most of a PR's CI time, so it does not run on every PR:
  - on `main`, after each merge that changes anything the stack is built from
    (`backend/**`, `frontend/**`, `docker/**`, `docker-compose*.yml`, `seed.sh`);
  - on a release PR (a `chore/release-X.Y.Z` branch), always, whatever it changed, since
    that is the last check before the tag;
  - on any other PR that carries the `e2e` label; adding the label starts it.

**`All checks` is the only job that should be a required status check.** It always runs,
treats skipped jobs as passing, and fails if any job failed or was cancelled, except when
another run of the same commit is still going, which then reports instead: a label added mid-run,
or a PR opened with a label, which starts two runs at once. Which of those two is cancelled does
not follow their run ids, so the gate asks which run is still going, not which is newer. Requiring
`Backend (Rust)`, `Frontend (Node)` or `E2E (Playwright)` directly blocks every
docs-only PR forever: a skipped job reports no status at all, so the check stays pending
rather than green. Adding a new job needs no change to branch protection, only an entry
in the gate's `needs`.

[`.github/dependabot.yml`](../.github/dependabot.yml) opens weekly grouped update
PRs for cargo (`/backend`), npm (`/frontend`), and github-actions.

## Releases

Versions follow semver. A release is major when it breaks something that cannot be put
back: a removed route or frame a client depends on, or a migration that rewrites data
irreversibly. A one-time manual step that leaves the data intact — copying uploads to a new
store, say — is a minor release with an upgrade note at the top of its CHANGELOG entry.

1. In a PR from `chore/release-X.Y.Z` (the branch name is what runs E2E on it), date the
   release's section in [CHANGELOG.md](../CHANGELOG.md) (`## [X.Y.Z] — YYYY-MM-DD`) and make
   sure every operator-facing change has an upgrade note in [RUNBOOK.md](RUNBOOK.md). Merge
   it.
   No document names the release to run: the README and the RUNBOOK point at the latest
   release instead, so nothing goes stale when the next one ships.
2. Tag the merge commit on `main` and push the tag:
   `git tag -a vX.Y.Z -m "Chat Systems X.Y.Z" && git push origin vX.Y.Z`.

A patch release that must leave out something already on `main` is cut from the last tag
instead. Create `release/X.Y` from the last `vX.Y.*` tag (or reuse it), cherry-pick the
merges it takes onto `chore/release-X.Y.Z`, open the PR into `release/X.Y`, and tag its merge
commit there. Afterwards a PR into `main` moves the same CHANGELOG section there, so `main`
keeps every release's notes.

[`.github/workflows/release.yml`](../.github/workflows/release.yml) then refuses a tag
that is not on `main` or a `release/*` branch, or has no dated CHANGELOG section, builds both
images from the tagged commit, pushes them to GHCR as `X.Y.Z`, `X.Y` and `latest`, and creates
the GitHub release with that CHANGELOG section as its notes.

When it succeeds, [`desktop-release.yml`](../.github/workflows/desktop-release.yml) builds the
desktop app at version `X.Y.Z` (universal macOS and the Windows installer) and attaches it to
that release, with the signed update bundles and the `latest.json` installed apps update
from. It needs the `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`
repository secrets, the update key whose public half is in
`desktop/src-tauri/tauri.release.conf.json`; losing that key means installed apps can no
longer update. If it fails, run it by hand with the tag once fixed; a failure there does
not hold back the images or staging.

Staging follows releases, not `main`:
[`deploy-staging.yml`](../.github/workflows/deploy-staging.yml) runs when the Release
workflow succeeds and calls the Coolify deploy webhook, and `docker-compose.coolify.yml`
runs the `latest` images unless Coolify's `VERSION` pins one. A merge to `main` deploys
nothing; to put an unreleased build on staging, run the workflow by hand after setting
`VERSION` in Coolify to an image tag that exists. Coolify still reads the compose file
from `main` at deploy time, so a compose change takes effect on the next deploy.

## The homepage

[`site/index.html`](../site/index.html) is the project's homepage, one static page with no build
step, published to GitHub Pages by [`pages.yml`](../.github/workflows/pages.yml) when a change
to `site/` reaches `main`. A pull request that adds or removes something a team would notice
updates the README's *Features* and the homepage with it.

## Commits & PRs

- Keep commits focused; write a clear subject line describing the *why*.
- A change should leave the build green: run the backend and frontend test/lint steps
  above before opening a PR.
