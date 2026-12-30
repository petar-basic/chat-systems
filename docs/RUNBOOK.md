# Operations Runbook

Day-2 operations for a self-hosted Chat Systems instance: backups, restore,
upgrades, rollback, and the handful of alerts worth wiring up. Assumes the
production stack from [CONTRIBUTING.md](CONTRIBUTING.md):

```bash
docker compose -f docker-compose.yml -f docker-compose.prod.yml \
  --profile frontend --profile s3 up -d --build
```

---

## Processes

| Container | What it does | Safe to scale? |
|---|---|---|
| `api` | REST API; applies migrations at startup | yes |
| `worker` | Background consumers: outgoing webhooks, reminders, notifications, huddle history, ending huddles nobody joined, call ringing, scheduled messages, email delivery, event outbox relay | yes |
| `realtime` | WebSocket gateway | yes |

Every consumer in `worker` either reads through a Redis Streams consumer group, which hands
each event to exactly one replica, or claims its row in the database first, so a second
replica is a second pair of hands rather than a second copy of every side effect. The
production compose runs two. If every replica is down, messages still send and read,
and what sits in Postgres waits: reminders, scheduled messages, queued email and queued
workflow runs. Webhooks, notifications, link previews and workflows started by an event are
read from the Redis streams once a replica returns, and that backlog has limits: about 10,000
events per workspace, and about fifteen minutes after the restart before events older than an
hour are trimmed. A full Redis does not shorten it: it keeps what it holds and refuses new
events, which wait in Postgres (see [Redis memory](#redis-memory)). A call is not rung after a
minute, and a custom response is not given after fifteen. Its `/readyz` is wired to the
autoheal sidecar like the others.

## First run

An instance with no instance admin prints a setup token on every start until one exists:

```bash
docker compose logs api | grep "setup token"
```

Open `PUBLIC_URL` (it moves to `/setup`), paste the token, and give the first admin's name,
email and password and the first workspace's name. The token works once. The database holds
only a nonce; the token is derived from it and the current `SECRETS_KEYS` key, so a database
dump does not hand anyone the instance, and every API replica prints the same one.

Setup ends with *Send a test email* to the new admin's address; *Instance admin → Email*
has the same button later. A failure is named: nothing listening at `SMTP_HOST:SMTP_PORT`,
a TLS handshake or mode that does not match the port, or credentials the server refused.

With `SMTP_HOST` empty the instance sends no email at all. Invites still work: the invite form
and *Workspace settings → Members* hand out each invite's link to copy and send yourself.

Scripted installs can still set `ADMIN_EMAIL` and `ADMIN_PASSWORD`; the API creates that
account on start if it does not exist, and no token is printed. Once the instance is up,
remove `ADMIN_PASSWORD` from `.env`: it is read only to create the account, and a password
left in a file is one somebody can read.

### Who creates workspaces

By default only instance admins and people with the *Workspace creator* role can create a
workspace, so the first admin decides who starts them. Give the role in *Instance admin →
Users*: it allows creating workspaces and importing a Slack export into a new one, and opens
nothing of the admin panel. Everyone else joins the workspaces they are invited to, and the app
does not offer them *Create workspace*. For an instance where anyone who signs in may start a
workspace, *Instance admin → Users → Who can create workspaces* switches to *Everyone*. The
switch is live and audited; it needs no restart.

### Other servers

The web app can hold other Chat Systems servers next to this one, each signed in on its own,
and the desktop app can hold several. A company that wants its people on its own server only
turns off *Instance admin → Users → Let people connect to other servers*. In the browser the
sign-in page then asks for no server URL, the rail offers no *Add instance*, a sign-in to
another server is refused, and a server added before is dropped, with its session, the next
time the app loads. In the desktop app *Add Server…* is gone from the menu and the rail while
this server is in it. Servers already in the desktop app stay: any server could turn the switch
off, and one should not be able to throw out another. The switch is live and audited; it needs
no restart.

The switch is the app's, not the network's. Someone who opens another server's address in a
browser tab still reaches it. To stop that, block the other servers at your proxy or firewall,
or hand out a managed browser and desktop app.

## Single sign-on

SSO is off until `OIDC_ISSUER` is set. Register `<PUBLIC_URL>/api/v1/auth/oidc/callback` as the
redirect URI with the provider, then set:

| Variable | What |
|---|---|
| `OIDC_ISSUER` | The provider's issuer URL; endpoints are read from its `.well-known/openid-configuration` |
| `OIDC_CLIENT_ID`, `OIDC_CLIENT_SECRET` | The client registered with the provider |
| `OIDC_PROVISIONING` | `invite_only` (default): existing accounts may sign in, nobody new is created. `domain_allowlist`: the provider may create accounts for `OIDC_ALLOWED_DOMAINS`. `disabled`: off, configuration kept |

Restart `api`; the sign-in page then offers *Sign in with SSO*, and a new workspace's
checklist ticks *Connect SSO*. Signing in through the provider removes the password from a
non-admin account, so nobody has a second way in; instance admins keep theirs as the
break-glass account.

### authentik in front of an LDAP directory

To sign people in with their directory password and a second factor, put
[authentik](https://goauthentik.io) between the directory and Chat Systems. authentik binds
to the directory and asks for the code; Chat Systems sees an ordinary OIDC provider, and
nothing in it changes. This was tested with authentik 2026.8.5 against
[lldap](https://github.com/lldap/lldap). Active Directory was not tested.

**The second factor belongs in authentik.** An SSO sign-in goes straight to a session:
Chat Systems' own TOTP and `REQUIRE_ADMIN_TOTP` apply to password sign-in only. Set the
validation stage of authentik's authentication flow to TOTP with *Not configured action* on
*Configure*, so somebody without a device enrols on their next sign-in. This applies to
every authentik sign-in, its own admin included.

Three provider settings took some finding:

- **`email_verified`.** Chat Systems refuses an address the provider has not verified,
  because linking on one would hand somebody's account to whoever can claim their address.
  Since 2025.10 authentik's default `email` scope mapping returns `false`. Do not replace it
  with one that returns `true` for everybody: a subject that is not linked yet is linked to
  the account with the same address, so a local authentik user given somebody's address
  could take over an account that never signed in through SSO, an instance admin's for one,
  and skip its TOTP. The mapping below vouches only for users the LDAP source synced. Keep
  *Allow users to change email* off in authentik's system settings (the default in 2026.8),
  and do not let people edit their own `mail` in the directory.
- **Grant types.** A provider created from a blueprint without `grant_types` has an empty
  list and refuses every grant. Set `authorization_code`.
- **Signing key.** Without one, authentik signs the ID token with HS256, which Chat Systems
  does not accept. Choose a certificate, the self-signed one authentik creates will do, and
  the token is signed with RS256.

A blueprint holds all of it. Mount it at `/blueprints/custom` in both `server` and `worker`,
and set `AUTHENTIK_OIDC_CLIENT_SECRET` and `LDAP_BIND_PASSWORD` in their environment:

```yaml
version: 1
metadata:
  name: Chat Systems
entries:
  - model: authentik_blueprints.metaapplyblueprint
    attrs:
      identifiers:
        name: System - OAuth2 Provider - Scopes
      required: true
  - model: authentik_blueprints.metaapplyblueprint
    attrs:
      identifiers:
        name: System - LDAP Source - Mappings
      required: true
  - model: authentik_blueprints.metaapplyblueprint
    attrs:
      identifiers:
        name: Default - Authentication flow
      required: true
  - model: authentik_blueprints.metaapplyblueprint
    attrs:
      identifiers:
        name: Default - TOTP MFA setup flow
      required: true
  - model: authentik_blueprints.metaapplyblueprint
    attrs:
      identifiers:
        name: Default - Provider authorization flow (implicit consent)
      required: true
  - model: authentik_blueprints.metaapplyblueprint
    attrs:
      identifiers:
        name: Default - Provider invalidation flow
      required: true

  - model: authentik_sources_ldap.ldapsource
    identifiers:
      slug: directory
    attrs:
      name: Directory
      enabled: true
      server_uri: ldaps://ldap.example.com:636
      bind_cn: uid=chat-systems,ou=people,dc=example,dc=com
      bind_password: !Env LDAP_BIND_PASSWORD
      base_dn: dc=example,dc=com
      additional_user_dn: ou=people
      additional_group_dn: ou=groups
      user_object_filter: (objectClass=person)
      group_object_filter: (objectClass=groupOfUniqueNames)
      object_uniqueness_field: uid
      sync_users: true
      sync_groups: false
      sync_users_password: false
      password_login_update_internal_password: false
      user_property_mappings:
        - !Find [authentik_sources_ldap.ldapsourcepropertymapping, [managed, goauthentik.io/sources/ldap/default-mail]]
        - !Find [authentik_sources_ldap.ldapsourcepropertymapping, [managed, goauthentik.io/sources/ldap/openldap-uid]]
        - !Find [authentik_sources_ldap.ldapsourcepropertymapping, [managed, goauthentik.io/sources/ldap/openldap-cn]]

  - model: authentik_providers_oauth2.scopemapping
    id: scope-email-verified
    identifiers:
      name: "Chat Systems: email (verified by the directory)"
    attrs:
      scope_name: email
      description: Email address
      expression: |
        from authentik.sources.ldap.models import UserLDAPSourceConnection

        return {
            "email": request.user.email,
            "email_verified": UserLDAPSourceConnection.objects.filter(
                user=request.user, source__slug="directory"
            ).exists(),
        }
  - model: authentik_providers_oauth2.oauth2provider
    id: provider
    identifiers:
      name: chat-systems
    attrs:
      client_type: confidential
      client_id: chat-systems
      client_secret: !Env AUTHENTIK_OIDC_CLIENT_SECRET
      grant_types:
        - authorization_code
      authorization_flow: !Find [authentik_flows.flow, [slug, default-provider-authorization-implicit-consent]]
      invalidation_flow: !Find [authentik_flows.flow, [slug, default-provider-invalidation-flow]]
      issuer_mode: per_provider
      include_claims_in_id_token: true
      signing_key: !Find [authentik_crypto.certificatekeypair, [name, authentik Self-signed Certificate]]
      redirect_uris:
        - matching_mode: strict
          url: https://chat.example.com/api/v1/auth/oidc/callback
      property_mappings:
        - !Find [authentik_providers_oauth2.scopemapping, [managed, goauthentik.io/providers/oauth2/scope-openid]]
        - !Find [authentik_providers_oauth2.scopemapping, [managed, goauthentik.io/providers/oauth2/scope-profile]]
        - !KeyOf scope-email-verified
  - model: authentik_core.application
    identifiers:
      slug: chat-systems
    attrs:
      name: Chat Systems
      provider: !KeyOf provider
      meta_launch_url: https://chat.example.com

  - model: authentik_stages_authenticator_validate.authenticatorvalidatestage
    identifiers:
      name: default-authentication-mfa-validation
    attrs:
      device_classes:
        - totp
      not_configured_action: configure
      configuration_stages:
        - !Find [authentik_stages_authenticator_totp.authenticatortotpstage, [name, default-authenticator-totp-setup]]
```

The source is written for an OpenLDAP-style directory. For Active Directory, the user
filter, the uniqueness field and the property mappings differ; authentik's Active Directory
guide lists them. The test used plain `ldap://` inside one compose network; over `ldaps://`,
authentik must trust the certificate the directory presents. `sync_users_password` and
`password_login_update_internal_password` stay off either way, so the directory keeps the only
copy of every password and authentik writes none back.

Then point Chat Systems at the provider. With `issuer_mode: per_provider` the issuer is the
application's path, and the `api` container must reach it under the same name the browser
uses, or the issuer in the discovery document does not match:

```bash
OIDC_ISSUER=https://auth.example.com/application/o/chat-systems/
OIDC_CLIENT_ID=chat-systems
OIDC_CLIENT_SECRET=<the value of AUTHENTIK_OIDC_CLIENT_SECRET>
```

**Leaving the directory does not end a session.** Disabling somebody there stops their next
sign-in once authentik has synced, but a session already open in Chat Systems lasts until its
refresh token expires (`REFRESH_TOKEN_EXPIRY`, seven days by default). Connect authentik's
SCIM provider to end it at once; see
[Upgrade note: Wave 8](#upgrade-note-wave-8-turns-on-cleanup-sso-totp-and-scim) for what
deprovisioning does. This part was not tested.

## What self-hosting actually costs

### Footprint

Measured on an idle instance with nobody connected:

| Container | Resident memory |
|---|---|
| `api` | ~250 MB |
| `postgres` | ~165 MB |
| `redis` | ~13 MB |
| `frontend` (nginx) | ~13 MB |
| `worker` | ~5 MB |
| `realtime` | ~3 MB |

Roughly 450 MB for the core, plus RustFS and Caddy in the production stack — call it
under 1 GB idle. The per-container limits in `docker-compose.prod.yml` total about 4 GB
and exist to stop one runaway process taking the host down, not because the stack needs
that much. Two CPU cores and 4 GB of RAM is a comfortable starting point for a team of a
few dozen; disk is the part that grows, and it grows with attachments rather than with
messages.

None of these numbers include LiveKit, which huddles run on.
`docker-compose.livekit.yml` limits it to 2 CPUs and 1 GB.

### On somebody's laptop, or on a server?

A laptop is fine for trying it out with a couple of people on the same network. For a team
that depends on it, four things break, and none of them is about performance:

- **Sleep.** A closed lid stops the containers. Everyone loses real-time delivery; messages
  sent meanwhile are still delivered on reconnect, but push notifications stop, because the
  worker that sends them is asleep too.
- **A reachable address.** Home connections change IP. Without a stable name, every client
  has to be reconfigured when the ISP renumbers you. Dynamic DNS solves this; port
  forwarding for 80 and 443 is then required for Caddy to obtain a certificate at all.
- **TLS.** Service workers — and therefore Web Push and the installable PWA — need a secure
  context. `http://192.168.x.x` does not get one, so a laptop deployment without a real
  certificate loses notifications entirely on top of the sleep problem.
- **Huddles across networks.** Huddles run on LiveKit, and every browser has to reach it: its
  media ports, and `coturn` for a browser behind a strict NAT, have to be reachable on a public
  address. On a home connection that means forwarding those ports too.

None of this is exotic — a €5/month VPS with a DNS name removes all four at once. The
honest summary: a laptop is a demo, not a deployment.

### What upkeep looks like

Automated already: migrations run forward at api startup, an `autoheal` sidecar restarts
anything Docker marks unhealthy, `db-backup` dumps Postgres and verifies each dump with
`gzip -t` before keeping it, `storage-backup` copies uploads, and retention/cleanup jobs run
in the worker.

What still needs a person:

| Task | How often | Roughly |
|---|---|---|
| Apply an upgrade (snapshot, pull, rebuild, check `/readyz`) | per release | 15–30 min |
| Read the release's upgrade note in this file | per release | 5 min |
| Confirm backups are current and off-site | monthly | 10 min |
| Practice a restore onto a scratch host | quarterly | an hour, and worth it |
| Act on a dependency advisory | as they land | varies |

Budget an hour a month in the steady state, plus the upgrade time for whatever cadence you
choose to follow. The two things that actually bite people are skipping the off-site backup
target — the backup volumes sit on the same host as the live data — and never testing a
restore until they need one.

### Measured at 500,000 messages

What a company arriving from Slack brings on day one, measured rather than reasoned about
(`CS-047`, 2026-10-21). The corpus is synthetic and reproducible:
`./generate-slack-export.py --out export.zip` writes a Slack export of 500,000 messages across
180 public and 20 private channels, 30 DMs and 10 group DMs, 40 people, two years of history,
27% of messages in threads, 283,000 reactions and 10,000 file references. It is imported with
`chat-import --no-files`, then timed with `./measure-scale.py`. The host was Docker Desktop on
a 10-core Mac with a 12 GB VM and Postgres at its defaults, so treat the numbers as a shape,
not a promise.

| Operation | Time |
|---|---|
| Generate the export (49 MB zip) | 22 s |
| Import 500,000 messages into an idle instance | 6 min 50 s (~1,200 messages/s) |
| Import 100,000 messages while the instance serves searches | 1 min 44 s |
| Search vector backfill, 600,000 rows | 69 s, 24 s of it the deliberate pauses |
| `pg_dump` + gzip + `gzip -t` (92 MB) | 15 s |
| Restore that dump into an empty database | 18 s |

Latency per request, one signed-in member of 66 channels, 20 runs each, warm cache; the
last column is p95 while a second, 100,000-message import runs into another workspace:

| Request | p50 | p95 | During an import |
|---|---|---|---|
| Channel history, newest page | 4–22 ms | 6–29 ms | 4 ms |
| Channel history, page 100 | 3–17 ms | 5–20 ms | 4 ms |
| Unread counters, channel list | 2–3 ms | 3–6 ms | 3 ms |
| All unreads, first 20 of ~200 unread channels | 6 ms | 8 ms | — |
| Search, a word in 21,000 messages | 21 ms | 24 ms | 44 ms |
| Search, the same word, page 11 | 20 ms | 25 ms | 28 ms |
| Search, a word in 370 messages | 6 ms | 7 ms | 14 ms |
| Search, a substring | 137 ms | 158 ms | 165 ms |
| Search, a word in 334,000 messages | 11 ms | 13 ms | 15 ms |

History and the unread counters do not notice the size (the spread in the history rows is a
cold versus a warm cache), and an import costs searches a few milliseconds while it runs,
so it does not need a maintenance window.

Search was the one thing that did not hold up — 1.6 s for a common word, and 2 to 13 s on a
restored copy of the same data, because the planner's generic plan looped over every
visible channel. CS-048 ranks only the newest 1,000 exact matches, reaches for fuzzy
matches only when the exact ones run short, and plans every search for its actual term. The
same numbers on a restored and analyzed database are within a few milliseconds of the
table above. **On a database with no statistics at all** — straight after a restore,
before `ANALYZE` or autovacuum has run — a common word still takes up to 3 s, which is why
the restore below ends with `vacuumdb --analyze-only`.

### Requests on start and per channel switch

Counted with `frontend/scripts/measure-requests.mjs` (`CS-072`, 2026-10-26), which signs in
through the browser, counts every request to `/api` until the first channel has drawn, then
switches channels and counts again. It runs against a local stack:

```bash
cd frontend && node scripts/measure-requests.mjs
```

`E2E_BASE_URL`, `MEASURE_EMAIL` and `MEASURE_WORKSPACE` point it elsewhere, and
`MEASURE_CHANNEL=chrome` uses the installed Chrome when Playwright's own browser is missing.
Start was measured as a member of three workspaces (each asks for its own notification
count), the switches as a member of several channels in one.

| | Before | After |
|---|---|---|
| Sign-in to the first message | 31, two of them twice | 24, none twice |
| Switch to a channel not opened before | 8 | 2 |
| Switch back to a channel opened before | 1 | 1 |

The switch used to ask for the channel's members, pins, bookmarks, lists and workflow
shortcuts one by one, mark the channel's notifications read, and fetch the unread count
again. Now it asks for `GET /channels/{id}/context` and the newest page of messages, which
carries the read mark. A switch back within 30 seconds asks for the messages only.

## Upgrade note: Wave 1 expires every outstanding invite

The `20240305000016_invite_lifecycle` migration backfills an expiry onto every invite that
had none, which retires every outstanding invite link. Invites were previously unlimited
and eternal, and there is no way to tell a legitimate outstanding link from a leaked one.
Tell admins to re-send before you deploy, or expect a short window of "my invite link
stopped working".

`20240305000017_conversation_attachments` attributes existing DM attachments to the
message that posted them. Anything it cannot attribute becomes readable only by its
uploader — that is the intended fail-closed default, not data loss; the file is untouched.

## Upgrade note: Wave 4 deactivates every outgoing webhook

`20240305000019_scope_outgoing_hooks` turns off every existing outgoing webhook. They now
require an explicit `channel_ids` allow-list, and an old hook carries no record of which
channels it was ever meant to see. Re-create them from *Workspace settings → Integrations* with the channels
they may read; the alternative was leaving them running against every channel in the
workspace, which is the leak the change closes. Incoming webhooks are unaffected.

Two more changes ship with it and need no action:

- `20240305000018_audit_trail` drops the `audit_log` foreign keys to `workspaces` and
  `users`. The trail is append-only history and has to outlive what it describes — with
  the reference in place, a hard workspace delete either fails on it or takes the record
  of the deletion with it.
- Attachments now follow their message. Deleting a message, or editing it to drop the
  link, **hard-deletes the stored object immediately**. There is no grace period and no
  purge job to run; restoring one means restoring from backup.

## Upgrade note: Wave 5 changes the DM send contract

`POST /api/channels/:id/messages` no longer accepts `id`. The server owns the message id; a
sender that wants an idempotent retry passes `client_message_id` instead, unique within the
channel. An old client that
still sends `id` is not rejected — the field is ignored, so its retries stop being
idempotent and a double-send stores two rows. Ship the frontend and the API together.

`20240305000020_client_message_id` adds the column to both tables with a partial unique
index. Existing rows keep `client_message_id NULL`, which the index excludes; nothing is
backfilled and nothing breaks.

Scheduled messages are now re-authorized at delivery. A message whose author has since lost
access to the destination is not delivered: the row records a reason
(`not_authorized`, `channel_archived`, `workspace_unavailable`), the author gets a
notification, and the row stays visible in their scheduled list rather than disappearing.
Expect a small burst of these on the first tick after upgrading if people have been removed
from channels while messages were queued. Removal now also cancels pending messages for
that scope, so the burst is one-off.

## Upgrade note: Wave 6 backfills unread counters

`20240305000021_unread_counters` adds `unread_count`, `mention_count` and
`last_read_message_id` to `channel_members` and backfills the first from the message table.
On an instance with a large `messages` table this is the slow statement in the migration —
it is a single pass, but budget for it and do not run it during peak.

`mention_count` is **not** backfilled: reconstructing who was mentioned in historical
messages would mean re-parsing every message body. It starts at zero and is correct from the
first message after the upgrade. Expect mention badges to be missing for pre-upgrade
messages until people read those channels.

A reconciler runs in `chat-worker` every six hours over channels active in the last day and
logs `Unread reconciler corrected drifted unread counters` with a count when it finds drift.
A non-zero number there is worth reading — it means something wrote a message without going
through `create_message`, or a restore reset the read state.

## Upgrade note: Wave 6 changes the presence key layout

Presence moved from `presence:{user_id}:{node_id}` (one key per user per node, 60s TTL) to
one sorted set per workspace, `presence:ws:{workspace_id}`, scored by expiry. The old keys
are **not** migrated: they expire on their own within a minute, and during a rolling deploy
users on old nodes are simply absent from the new roster until they reconnect. Presence is
recomputed from live connections, so nothing is lost permanently.

There is no sweeper to run. Expired entries are trimmed on read, so a node that dies takes
its users offline within the TTL by itself.

`realtime_presence_query_duration_seconds` is a new histogram. If it grows with anything
other than workspace size, something is wrong.

## Upgrade note: Wave 7 adds a replay log in Redis

Durable events (messages, reactions, conversations, workspace membership) are now written
to a Redis Stream per workspace, `stream:ws:{workspace_id}`, in addition to being published
live. **Budget Redis memory for it:** each stream is capped at 10,000 entries and trimmed to
one hour by a worker task, so the steady state is roughly "an hour of a workspace's events",
a few MB for an active workspace. `stream:index` is the set of live stream keys; the worker
reads it instead of scanning.

The gateway is backwards compatible with an old client — one that sends no `last_event_id`
simply gets no replay, exactly as before — but an old **gateway** with a new client is not
useful, so deploy realtime before or with the frontend.

**The notification and hook consumers stopped being the reason for one replica.** They read
through `XREADGROUP` with acknowledgement, so events are distributed across replicas and an
unacknowledged event is redelivered rather than lost with the process holding it: every
replica runs `XAUTOCLAIM` on each stream every 30 seconds and takes over anything that has
sat unacknowledged for 60 seconds, whoever was holding it. An event that has been delivered
five times without ever being acknowledged is given up on and acknowledged unprocessed:
either it kills its consumer, or the database refused the consumer's queries every time. The
five deliveries are spread over about four to six minutes. A database that is down for longer
does not use them up in the shipped production stack: the worker's `/readyz` fails, autoheal
restarts it after about two minutes, and it cannot start again until the database answers, so
what limits the wait is the one-hour trim. Without autoheal, or when the database answers but
keeps refusing one consumer's queries, the event is lost for that consumer.
`dropping <stream> <id> after N deliveries` in the worker log is that happening; the id is the
stream entry's, not the event's. The scheduled dispatcher and reminder checker claim their rows
in the database, which was already safe for multiple replicas.

**At the time this shipped, two consumers were still on plain pub/sub** — the huddle
consumer and the call notification consumer — and that kept `chat-worker` at one replica.
Both have since moved to consumer groups; see the ring note under migration 42 below.

Delivery to the worker is at-least-once as a result. Outgoing webhooks claim a
`(hook_id, event_id)` row before dispatching (migration `…22`), so a redelivery does not
call the same endpoint twice. If you see `Hook consumer: already dispatched, skipping
redelivery` in the logs, that is the guard doing its job, not an error. This lists the
webhooks whose result was never written, usually because their worker died mid-call. They may
or may not have arrived, and they are not sent again:

```sql
SELECT hook_id, event_id, executed_at FROM hook_executions
 WHERE event_type = 'pending' AND executed_at < NOW() - INTERVAL '5 minutes';
```

**Nothing to migrate.** The streams start empty; there is no backfill and no dual-run
period. Rolling back means clients stop sending positions and delivery returns to
at-most-once — the streams are then trimmed away by age on their own.

## Upgrade note: Wave 8 turns on cleanup, SSO, TOTP and SCIM

**Retention starts deleting things you never configured — but only cleanup.** Expired
refresh tokens, consumed password-reset tokens, expired invites and `hook_executions` older
than 30 days are purged unconditionally on every pass. None of that is anybody's data.
Messages, files, notifications and audit rows are only touched where a workspace owner has
set a policy; a workspace with no `retention_policies` row keeps everything forever. A policy
covers direct and group messages too — they are messages in `dm`/`group_dm` channels, and a
retention rule that skipped them would keep exactly the history people assume is gone.

An owner sets the policy in *Workspace settings → Data retention*, which shows how many
messages and files the new periods would remove now before it saves. With *Let channels keep
messages for their own period* on, a channel's admins may set a shorter or longer period, or
forever, in *Channel details → Settings*; the pass applies each channel's own period in the same
`DELETE`, and that is the number the dry run reports too. Turning it off leaves their periods
stored and ignored.

Set `RETENTION_DRY_RUN=true` for the first run on a real instance. It logs and counts what
each pass *would* delete and deletes nothing. Deletion is irreversible, and a misread policy
is visible in those numbers before it is visible in a support ticket. The metric is
`retention_rows_deleted_total{table}`; a purge is also written to the audit log.

**SSO is off until `OIDC_ISSUER` is set.** Endpoints are read from the provider's
`.well-known/openid-configuration`, so the settings are the issuer, the client id and the
secret. The redirect URI to register with the provider is
`<PUBLIC_URL>/api/v1/auth/oidc/callback`. `OIDC_PROVISIONING` defaults to `invite_only`:
existing accounts may sign in through the provider, but nobody new is created. Set it to
`domain_allowlist` with `OIDC_ALLOWED_DOMAINS` if the provider is allowed to create
accounts, or `disabled` to turn the door off without removing the configuration.

Signing in through the provider **removes the password** from a non-admin account. That is
deliberate — an SSO account with a working password has a second way in that nobody is
watching — but it means people cannot fall back to a password if the provider is down.
Instance admins keep theirs on purpose: that is the break-glass account. *Forgot password* on
an SSO account sends a note pointing at *Sign in with SSO* instead of a reset link. An invite
link offers *Continue with SSO*; the invite is carried through the provider and used on the
way back, so `invite_only` provisioning still lets an invited person in.

**`REQUIRE_ADMIN_TOTP=true` will lock out an admin who has not enrolled.** Turn it on only
after every instance admin has a factor set up (Profile → Two-factor authentication).
Enrolment is two steps and nothing is enforced until a code confirms it, so a half-finished
setup cannot lock anybody out. Recovery codes are shown once; the count remaining is
visible in the same panel.

**SCIM needs a token minted here first.** An instance admin creates one in *Workspace
settings → SCIM provisioning* (or `POST /api/v1/admin/scim/tokens`), which shows it once — there
is nowhere to read it again. Point the provider at `<PUBLIC_URL>/api/v1/scim/v2` with that token
as a bearer credential. *Rotate* (`POST /api/v1/admin/scim/tokens/:id/rotate`) issues the
replacement and revokes the old one in the same call.

Be aware of what deprovisioning does, because it is not reversible from the provider's side:
`active: false` (and `DELETE`, which means the same thing) suspends the account, ends every
session, and **removes every workspace and channel membership**. Setting `active: true`
again restores the account and *no* memberships — the person needs a fresh invite. That is
the CS-007 behaviour on purpose; an identity provider must not be able to hand somebody back
their old private channels by flipping a flag.

**Exports are single-use links.** A workspace export is the whole workspace in one file, so
the download token works once and expires. If somebody says the link is dead, the answer is
a new export, not a longer expiry. Exports are started and downloaded in *Workspace settings →
Exports*; a person's export and erasure are on their row in *Members*, for an instance admin.

**What an erase removes.** Either way, the account becomes *Deleted user* with a
`deleted-<id>@invalid` address and no password, timezone or preferences; every workspace
profile loses its name, photo, bio, title, pronouns and status, and so does the name and photo
kept for a workspace they had left; every photo under
`avatars/<user id>/` in storage goes, including those of workspaces the person had already
left; their passkeys, authenticator and recovery codes, notification keywords, push
subscriptions, sidebar sections, sign-in codes and reset links are deleted; their sessions end,
SSO and app connections are unlinked, and what they built stops. A hard erase also removes what
they wrote (messages, earlier versions, reactions, poll votes, list comments, scheduled messages,
*Later* items, files) and the polls they asked, options and votes included; a thread root that
someone else answered stays as an empty tombstone. The `user.data_erased` audit row counts each
kind under `removed` and `account`.

**What a workspace export contains.** One JSONL file per kind: `channels`, `messages`,
`message_edits`, `reactions`, `members`, `files`, `polls`, `poll_votes`, `lists` (with a CSV per
list), `audit_log` and `users`, plus `manifest.json` with each file's row count and SHA-256.
`users.jsonl` gives `id`, `name` and `email` for every person the other files mention, so a
message's `user_id` resolves to a person even when they have left the workspace; an erased
account reads as it does now, *Deleted user*. Without `include_dms`, direct messages and the
files posted in them are left out.

**Nothing to migrate by hand.** Migrations `…23` through `…26` add the edit-history,
retention, export, TOTP and SCIM tables and one column on `oauth_accounts`. They are
additive; rolling back the binaries leaves the tables unused.

## Upgrade note: the dependency refresh changes no data, but rebuild everything

**Nothing to migrate, but the whole backend has to be rebuilt.** The Rust dependency set
moved forward across several majors — axum 0.8, sqlx 0.9, redis 1.x among them — and sqlx 0.9
needs rustc 1.94 or newer. `docker compose build api worker realtime` handles it; a partial
rebuild that leaves one service on the old image is fine on the wire, since nothing about the
HTTP or WebSocket protocol changed.

**One behavioural fix worth knowing about.** redis 1.x gives a connection manager a 500 ms
response timeout by default, which is shorter than the two-second blocking read the worker
uses to pull from the event streams. A read that times out on the client still counts as
delivered on the server, so those events landed in the consumer's pending list and were never
offered again — webhooks and notifications would have gone quietly missing under the new
client. The stream reader now sets its own response timeout past the block. If you are
running a build from between these releases, this is the symptom to look for.

## Upgrade note: Wave 9 rebuilds the search index and adds push

**The search migration does not lock the table, but the backfill takes a while.** Migrations
27 to 32 add a `search_vector` column, a trigger, and four indexes built `CONCURRENTLY`;
none of that holds an exclusive lock, so the instance keeps serving throughout. What they do
*not* do is fill in existing rows — the worker does that in committed batches of 5,000 with
a short pause between them, starting at boot and stopping when there is nothing left.

Watch `search_backfill_rows_total` or the `search backfill: N rows in messages` log line.
Until it finishes, older messages are found through the trigram index only, which means
substring matches work and exact word ranking is incomplete. On a few hundred thousand
messages this is minutes; the pause is deliberate, so that a backfill cannot saturate the
pool of an instance that is serving traffic.

If a concurrent index build is interrupted it leaves an `INVALID` index behind, which
Postgres will not use. Find them with:

```sql
SELECT indexrelid::regclass FROM pg_index WHERE NOT indisvalid;
```

Drop and recreate any that show up; nothing else needs doing.

**Search language is a migration, not a setting.** `search_text_config()` returns `simple`,
which does no stemming and folds diacritics through `unaccent`. Both the trigger that writes
the vector and the query that reads it call that one function, so they cannot disagree. To
stem for a single-language instance, write a migration that replaces the function and
rebuilds the vectors — there is no environment variable, on purpose.

**Web Push is off until you generate VAPID keys.** One pair per instance:

```
npx web-push generate-vapid-keys
```

Set `VAPID_PUBLIC_KEY`, `VAPID_PRIVATE_KEY` and `VAPID_SUBJECT` (a `mailto:` the push
service can use to reach you). **Rotating the pair silently invalidates every existing
subscription** — every browser has to be re-registered, and nobody is told — so treat it as
permanent. Both `api` and `worker` need the values: the API stores subscriptions, the worker
sends.

Nothing is pushed to somebody who has a live socket for that workspace, is inside their
do-not-disturb window, or has muted the channel. Subscriptions are pruned when the push
service answers `410 Gone`, which is the only reliable signal one is dead.

The service worker is served from `/sw.js` with `Cache-Control: no-cache`. Keep that: a
service worker cached for a year is a bug fix nobody receives.

**Slash commands call out synchronously, with a three-second timeout and no retries.** A
command that needs longer should acknowledge and post back through an incoming webhook.
Outbound targets are still refused if they resolve to a private, loopback or link-local
address. If your CI is on the same private network and you accept that anyone who can create
a hook then has the server's network position, set
`WEBHOOK_ALLOW_PRIVATE_TARGETS=true` on both `chat-api` and `chat-worker`, because both call
out: the api checks an app's request URL when it is saved and before each slash command or
interaction it sends, and the worker checks the address on every delivery of an outgoing
webhook or an app event, and on a command's retry. An outgoing webhook's or a slash command's
URL only has to be http(s) to be saved, so one that points at an address the instance refuses
is saved and then never called.

**Nothing to migrate by hand.** Migrations 27 to 35 are additive apart from dropping the old
`content_search` column, which is a catalog change rather than a rewrite.

## Upgrade note: Wave 11 changes who guests can see and how sessions fail

**Guests see less, immediately and without a migration.** A guest now gets only the people
they share a channel with, and no email addresses at all. If you were relying on the member
list as a directory for guest accounts, that is gone on deploy — it was handing external
people your staff list. Members, admins and owners are unaffected.

A guest also cannot start a conversation with somebody they share no channel with.
Conversations that already exist keep working.

**Announcement channels.** `PATCH /api/v1/channels/:id` accepts `post_policy`: `everyone` (the
default, and what every existing channel is) or `moderators`. Under `moderators` the
composer, thread replies, scheduled sends and `in_channel` slash commands are refused for
everybody but workspace admins and that channel's admins; reading and reacting are
unchanged, and an incoming webhook scoped to the channel still posts. Changes are audited as
`channel.post_policy_changed` with before and after.

**`ACCESS_TOKEN_EXPIRY` now defaults to 900, not 3600.** Clients refresh transparently, so
this is invisible in use — it is the window in which a revoked session would still work if
the revocation store could not be reached. Raising it back raises that window.

**A revocation lookup that fails now refuses the request.** Redis gets 250ms and one retry;
after that the API answers `503` and the realtime gateway refuses the socket, rather than
treating "cannot check" as "not revoked". Watch `auth_revocation_lookup_failures_total`: any
sustained non-zero rate means Redis is unhealthy *and* people are being turned away, and both
need looking at. This is the trade — a Redis outage now degrades sign-in instead of silently
disabling deprovisioning.

**Email leaves through the worker.** Invites, password resets and mention digests are
queued in `outbound_emails` by the api and delivered by `chat-worker`, so the worker needs
the same `SMTP_*` settings as the api — an api that can queue and a worker that cannot send
looks like "the invite never arrived". `outbound_emails` rows with `sent_at IS NULL` and a
`last_error` are the first thing to look at.

**Mention emails.** If SMTP is configured, somebody who has turned mention emails on and is
mentioned while offline, with no push subscription, not muted and not in do-not-disturb, gets one digest email five minutes
later — cancelled if they come online first. It carries who and where and a link, never the
message text. It is off for every new member, since the desktop app and push already reach
them; individuals turn it on per workspace at `PATCH /api/v1/workspaces/{id}/notifications/email`; with SMTP
unconfigured the whole feature is off and logs nothing.

**Realtime events go through an outbox too.** Every durable event (messages, reactions,
membership, rings) is written to `event_outbox` inside the transaction that writes the row
it describes, published to Redis right after the commit, and marked `published_at`. If the
API crashed or Redis was down at that moment, the worker's relay publishes it within a few
seconds and the client sees it late rather than never. A join or a leave of a huddle is
written there by `realtime`, where it happens, and reaches the call's record of who is in it
the same way. Rows are pruned a day after publishing. A growing count here means Redis is
unreachable from the API or from `realtime`, or full (see [Redis memory](#redis-memory)):

```sql
SELECT event_type, COUNT(*) FROM event_outbox WHERE published_at IS NULL GROUP BY 1;
```

**Invites and password resets go through an outbox.** Neither is sent inside the request
any more: the row lands in `outbound_emails` and the worker delivers it within a couple of
seconds, retrying with backoff (1, 4, 16, 64 minutes, then every four hours) up to eight
attempts. After the last one the row is parked with `next_attempt_at` null and the SMTP
error in `last_error`, which is what to look at when somebody says the invite never came:

```sql
SELECT to_address, subject, attempts, next_attempt_at, last_error
  FROM outbound_emails WHERE sent_at IS NULL ORDER BY created_at DESC;
```

Setting `next_attempt_at = NOW()` on a parked row puts it back in the queue once the SMTP
problem is fixed. With SMTP unconfigured nothing is queued and a warning is logged instead.

**`chat-worker` can now run more than one replica.** The huddle consumer reads through a
consumer group like the others, and the ring claims `(huddle_id, to_user_id)` before it
sends, so a second replica loses the race instead of ringing twice. The scheduled dispatcher
and reminder checker already claimed their rows. Nothing forces you to scale it — at a few
dozen people one replica is plenty — but it is no longer a correctness constraint.

**Migration 42 moves the ring itself onto the stream.** The ring was the last event still
on pub/sub, which is at-most-once: a worker that was restarting when somebody started a
call simply never rang anyone. It is now written to the workspace stream like every other
durable event and read by the notification consumer through its group, so a ring that
lands while every worker is down is delivered when one comes back — unless it is older than
sixty seconds by then, in which case it is dropped, because a call announced a minute late
is worse than one not announced. The `huddle_ring_claims` table is gone; a redelivery is
absorbed by `idx_notifications_call_dedup`, one call notification per person per call.
Reconnecting clients never see a ring in their replay.

**Migrations 39 and 40** add `pending_mention_emails`, `users.mention_emails` and
`huddle_ring_claims`. All additive.

## Upgrade note: the 2026-09 follow-ups fold direct messages into channels

Migrations 43–45 ship together. **Take a backup first** (see below): 45 is not reversible.

- **Migration 45 makes every conversation a channel** of type `dm` or `group_dm`, moves
  its messages, reactions, edit history, attachments, saved and scheduled rows onto the
  channel tables with their ids preserved, and drops the conversation tables. Old clients
  break: the `/conversations/…/messages` routes and the `conversation.message.*` frames are
  gone, so deploy api, worker, realtime and frontend in one go. Retention policies now cover
  direct messages, which they previously did not reach.
- **Migration 44 adds `event_outbox`** and migration 43 `outbound_emails`. Both are additive,
  but email is now delivered by `chat-worker`, so the worker needs the same `SMTP_*`
  settings as the api (the compose files carry them; a hand-written deployment must add
  them). The relay and the outbox prune themselves.
- **Every query is now a compile-time-checked macro.** A build from source needs either
  `DATABASE_URL` pointing at a migrated database or the committed `.sqlx/` cache with
  `SQLX_OFFLINE=true`; the Docker build uses the cache.

## Upgrade note: the scale pass makes backups restorable

**Every dump taken before this upgrade restores incompletely.** The search functions called
`unaccent` without a schema, and `pg_dump` restores with an empty `search_path`, so
recreating `idx_messages_content_trgm` fails. Without `ON_ERROR_STOP` psql prints one
error and carries on: the data is all there and every substring search is a sequential
scan. Migration 46 qualifies the names, so dumps taken after the upgrade restore cleanly.
**Take a fresh backup right after upgrading** rather than relying on an older one; if an
older dump is all there is, restore it and then run the step in
[Restore Postgres](#2-restore-postgres) for older dumps.

`docker-compose.yml` now gives Postgres a 256 MB `shm_size`. Docker's default of 64 MB is
too small for parallel queries and parallel vacuum on a table this size; they fail with
`could not resize shared memory segment`. Recreate the container to pick it up:
`docker compose up -d postgres`.

## Upgrade note: RustFS replaces MinIO

**MinIO can no longer be installed.** Its images were deleted from Docker Hub in September
2026, quay.io stopped serving them anonymously two weeks later, and the project was archived
in April. Every compose file now runs [RustFS](https://github.com/rustfs/rustfs) instead —
an S3-compatible server built as a MinIO replacement — and `rclone` instead of `mc` for
creating the bucket and for backups. The application talks S3 and did not change.

What changes for an instance on the `s3` profile:

- Services: `minio` → `rustfs`, `minio-init` → `rustfs-init`, `minio-backup` →
  `storage-backup`. Volumes: `minio_data` → `rustfs_data`, `minio_backups` →
  `storage_backups`. The old volumes are left alone.
- `S3_ENDPOINT` defaults to `http://rustfs:9000`. **If you set it to `http://minio:9000`
  yourself, change or remove it.**
- `MINIO_ROOT_USER` / `MINIO_ROOT_PASSWORD` keep their names and are now RustFS's
  credentials, so an existing `.env` works unchanged.

**Existing files have to be copied across once**, because RustFS starts with an empty
volume. The MinIO image is very likely still on a host that ran it, which is all the copy
needs. After deploying, on that host:

```bash
docker volume ls | grep minio_data          # the old volume's full name
docker network ls                            # the network the rustfs container is on
OLD_VOLUME=<project>_minio_data NETWORK=<project>_default \
MINIO_ROOT_USER=... MINIO_ROOT_PASSWORD=... \
  ./docker/migrate-minio-to-rustfs.sh
```

It starts the old MinIO on its old volume, copies the bucket into
RustFS with `rclone`, verifies the copy with `rclone check`, and removes the helper
container. Remove the old volumes once uploads open correctly. Under Coolify the volume and
network names carry the resource UUID — `docker volume ls` shows them.


## Upgrade note: files move out of message text (2.4.0)

**Take a backup before upgrading to 2.4.0 or later.** Migration 52 rewrites old messages:
every `[file: …](…)` link that pointed at the message's own upload moves out of the text into
`metadata.attachments`, and a message that was only a file is left with no text. Quotes of
other people's files, as in forwards, stay as links. The text cannot be put back from the
database alone, so the backup is the way back. Migration 54 builds three indexes on `files`;
on a large instance the upgrade pauses for them.

Image uploads are processed in the API process (thumbnail, size, EXIF stripped) and hold up to
30 MB each in memory while they are; size the API's memory limit with that in mind if many
people upload large photos at once.

## Upgrade note: Later replaces saved messages and reminders (3.0.0)

**This is a major release because two routes are gone.** Migration 55 copies every saved
message and every reminder into `later_items` and then drops `saved_messages` and
`reminders`. Nothing is lost — a delivered reminder arrives already fired, a reminder on a
saved message folds into that item, and only rows of people who had already left the
workspace are skipped — but the old tables do not come back on a downgrade. Take a backup
first.

`GET`/`POST /workspaces/{id}/saved`, `DELETE /saved/{id}` and the
`/workspaces/{id}/reminders` routes are replaced by `/workspaces/{id}/later` and
`/later/{id}`. The web app moves with them; a script or integration calling the old routes
needs the new ones (see `docs/backend.md`, *later*). `/remind` keeps working and now writes a
Later item.

The realtime service subscribes to one more Redis channel, `events:later`; deploy the backend
and the realtime images together, as always.

## Upgrade note: followed threads (3.1.0)

Migration 56 creates `thread_follows` and fills it: every thread with a reply is followed by
its root's author and by everyone who replied, read up to the moment the migration runs, so
the *Threads* view starts with nothing unread and nobody is notified about old replies. On a
large instance the upgrade pauses while it reads every reply once.

The realtime service subscribes to one more Redis channel, `events:thread`; deploy the backend
and the realtime images together.

## Upgrade note: text inside files becomes searchable

Migration 61 only creates the `file_texts` table and returns at once. The text is filled in
by `chat-worker`'s `file_text_extractor`, which starts at boot, reads every file attached to
a message once, newest first, 20 at a time, and then keeps up with new uploads; until it
reaches a file, that file is found by its name only. Nothing needs to be run by hand.

**What the backfill costs.** Only PDFs, Office documents and text files are downloaded;
images, video, audio and archives are recorded as `unsupported` without being read, so the
cost follows the documents, not the bucket. One worker reads one file at a time on one
core. Measured on a laptop core: PDFs take about 0.35 s per MB (a 2.8 MB licence in under a
second), Office and text files a few milliseconds each, so 10 GB of PDFs is roughly an hour
of one core and 10 GB read from the object store. Text-heavy PDFs yield about half their size
in text, capped at 1 MB a file, and the GIN index adds about as much again; scans and slide
decks yield almost none. A second worker replica shares the work without reading any file
twice.

**How to watch it.** On the worker's `/metrics` (`:3005`): `file_text_backlog` is the number
of files still to read (refreshed every minute) and falls to 0 when the backfill is done;
`file_text_extraction_total{status=…}` counts `done`, `empty`, `unsupported`, `too_large`,
`failed` and `abandoned` (a claim given up on after three crashed attempts). A steady rise
in `failed` is worth a look in the worker log, which names the file id and the reason. To
see the same from SQL:

```sql
SELECT status, COUNT(*) FROM file_texts GROUP BY status;
```

A file is read once. To read one again, for instance after an upgrade that teaches the
extractor a new format, delete its row (`DELETE FROM file_texts WHERE status = 'unsupported'`)
and the worker picks it up.

## Upgrade note: lists

Migration 63 creates the list tables empty. The realtime service subscribes to `events:list`;
deploy the backend and realtime images together, as always.

A workspace with a message retention window now loses list items nobody has edited within
that window, and lists deleted longer ago than it, on the same nightly pass as messages: a
list kept in a conversation is that conversation's content. A launch checklist that is
still wanted but untouched for longer than the window goes too. Run a pass with
`RETENTION_DRY_RUN=true` first; `retention_rows_deleted_total{table="list_items"}` and
`{table="lists"}` count what it would remove.

## Upgrade note: account photos get a place of their own

An account photo used to be a file of whichever workspace was open when it was uploaded, so
other workspaces could not show it and that workspace's file retention deleted it. Photos
now live under `avatars/<user id>/` in the object store, outside retention, and are shown to
anyone who shares a workspace with the person. On its first start the worker copies each
existing account photo there and points the account at the copy; a photo whose object is
already gone is left as it was and logged as `photo of <id> was not moved`. The originals stay
where they were and go with their workspace's files. Nothing to do beyond deploying the
`api` and `worker` images together; `storage-backup` already copies the whole bucket.

## Upgrade note: addresses are lowercase

Migration 81 lowercases every account's and invite's email address and refuses a mixed-case
one from then on, so `Ana@Firma.com` and `ana@firma.com` are one person to sign-in, invites and
SSO. If two accounts already differ only in case the migration stops before changing anything,
and the `api` does not start, with the error naming both spellings and their ids:

```
accounts whose addresses differ only in case: Ana@Firma.com (…), ana@firma.com (…)
```

Keep the account the person uses. Either erase the other from *Admin → Users* (or
`DELETE /admin/users/{id}/data`), or give it an address of its own:

```sql
UPDATE users SET email = 'ana+old@firma.com' WHERE id = '<the other id>';
```

then start the `api` again. The workspace photos move in the same release; see the next note.

## Upgrade note: workspace photos get a place of their own

A photo set for one workspace's profile was uploaded as an ordinary file of that workspace, so
its file retention deleted it with the old attachments. Workspace photos now live under
`avatars/<user id>/<workspace id>/`, outside retention, and are shown to that workspace's
members. On its first start the worker copies each existing one there, as it did for account
photos; one whose object is already gone is left as it was and logged as
`workspace photo of <id> was not moved`.

## Upgrade note: workspace icons get a place of their own

A workspace icon was uploaded as an ordinary file with no message, so only the admin who
uploaded it could load it and file retention could delete it. Icons now live under
`icons/<workspace id>/`, outside retention, and are shown to the workspace's members. On its
first start the worker copies each existing one there; one whose object is already gone is left
as it was and logged as `icon of workspace <id> was not moved`.

## Upgrade note: SECRETS_KEYS seals stored secrets (4.0.0)

Until 3.7.0 the connected apps' client secrets, everyone's app tokens, the TOTP secrets and
the setup token were all keyed from `JWT_SECRET`, so rotating the signing secret meant setting
every app up again and everyone reconnecting. They now use their own keys:

1. Before upgrading, add `SECRETS_KEYS` to `.env` (or the Coolify resource):
   `echo "k1:$(openssl rand -base64 32)"`. The `api` and the `worker` refuse to start without
   it; `realtime` does not read it.
2. Keep `JWT_SECRET` as it is. On its first start the `api` opens every value sealed the old
   way with `JWT_SECRET` and seals it again with the first `SECRETS_KEYS` key, logging
   `stored secrets: N re-sealed, every one is on key "k1"`.
3. A value it could not read is logged by name (`workspace app <id> <provider>`,
   `access token <workspace> <user> <provider>`, …) and left as it was; that app or
   connection has to be set up or connected again. It happens only when `JWT_SECRET` was
   already changed before the upgrade.

The setup token is derived from `SECRETS_KEYS` too, so an instance still waiting for its first
admin prints a new one after the upgrade.

## Rotating SECRETS_KEYS

`SECRETS_KEYS` is a comma-separated list of `id:base64-key`, 32 bytes each. The first key
seals; every key listed can open. Every stored secret records the id of the key that sealed
it, and on each start the `api` re-seals any value not on the first key.

1. **Add** the new key second, `SECRETS_KEYS=k1:<old>,k2:<new>`, on the `api` and the
   `worker`, and restart them. Nothing changes yet, but every process can now read both.
2. **Promote** it, `SECRETS_KEYS=k2:<new>,k1:<old>`, and restart. The `api` re-seals every
   stored secret with `k2` and logs `every one is on key "k2"`.
3. **Remove** the old key, `SECRETS_KEYS=k2:<new>`, once that line is in the log, and restart.

Removing a key that something is still sealed with is safe to recover from: the `api` names
what it could not open, and putting the key back in the list makes it readable again. Doing
step 2 before step 1 has finished on every replica means a replica on the old list cannot read
what the new one sealed until it restarts too. Rotating `SECRETS_KEYS` signs nobody out; it is
`JWT_SIGNING_KEYS` that signs the session tokens. Step 2 does void the slash-command
`response_url`s handed out in the last 30 minutes, since they are signed with the first key: a
command still working answers with a 404, so promote outside a deploy window if apps answer
late.

## Upgrade note: sessions are signed with Ed25519 (4.0.0)

Until 3.7.0 sessions were HS256 tokens under `JWT_SECRET`, which the realtime gateway held
too, so whoever could read the gateway's configuration could mint a session for anybody.
Sessions are now signed with Ed25519 keys only the `api` and the `worker` hold; the gateway
gets the public halves.

1. Generate a key and its public half:
   ```bash
   key=$(openssl genpkey -algorithm ed25519 -outform DER | base64)
   echo "JWT_SIGNING_KEYS=k1:$key"
   echo "JWT_PUBLIC_KEYS=k1:$(echo "$key" | base64 -d | openssl pkey -inform DER -pubout -outform DER | base64)"
   ```
   Set `JWT_SIGNING_KEYS` on the `api` and the `worker` and `JWT_PUBLIC_KEYS` on `realtime`.
   Each refuses to start without its own.
2. Upgrade all three together. **Everybody is signed out once**: an HS256 token is refused,
   so every browser goes back to the sign-in page. Schedule the upgrade for a quiet hour.
3. Leave `JWT_SECRET` on the `api` for this start, for the re-seal in the note above. Once the
   `api` has logged `every one is on key …`, remove `JWT_SECRET` everywhere; nothing else
   reads it, and `realtime` and the `worker` no longer take it at all.

The `api` logs the gateway's line on every start, `Sessions are signed with key "k1"; the
gateway's JWT_PUBLIC_KEYS=k1:…`, so the public half can also be copied from there.

## Rotating the session signing keys

`JWT_SIGNING_KEYS` is a comma-separated list of `id:base64` Ed25519 private keys (PKCS#8 DER);
`JWT_PUBLIC_KEYS` lists the same ids with their public halves. The first signing key signs;
every listed key verifies. Each token names its key in its `kid` header, and a token naming a
key that is not listed is refused, so the order of the steps matters:

1. **Add** the new key last on the `api` and the `worker`, `JWT_SIGNING_KEYS=k1:<old>,k2:<new>`,
   and its public half on `realtime`, `JWT_PUBLIC_KEYS=k1:<old>,k2:<new>`. Restart all three.
   Nothing is signed with `k2` yet, but every process can verify it.
2. **Promote** it: `JWT_SIGNING_KEYS=k2:<new>,k1:<old>` on the `api` and the `worker`, and
   restart them. New sessions, and every session as it refreshes, are signed with `k2`.
   Anyone using the app is on `k2` within the access-token lifetime (15 minutes by default).
3. **Retire** the old key once `REFRESH_TOKEN_EXPIRY` (seven days by default) has passed
   since step 2: drop `k1` from both lists and restart. A refresh token `k1` signed has
   expired by then, so nobody is signed out.

To cut a leaked key off at once, skip the wait in step 3: everyone still on it signs in again,
and nobody else does.

## Upgrade note: only creators and admins create workspaces

The upgrade turns *Who can create workspaces* to *Workspace creators and admins* on every
instance, including one where an admin had already chosen *Everyone*. After it, members no
longer see *Create workspace*, and creating a workspace or importing a Slack export into a new
one is refused for them; their workspaces and everything in them stay as they were. Give the
*Workspace creator* role in *Instance admin → Users* to the people who start workspaces, or
switch *Who can create workspaces* back to *Everyone* to keep things as they were.

## Upgrade note: search needs pg_bigm

Message, file and keyword search find a word inside other text through
[pg_bigm](https://github.com/pgbigm/pg_bigm), which is how Japanese, written without spaces, is
found at all. The migration that adds it refuses to run on a server without it and says so,
so the api does not start until it is there. The compose files now run
`chat-systems-postgres`, which is `postgres:16-alpine` with pg_bigm built in and loaded:

- **Docker Compose:** pull or build the new `postgres` along with the app (see [Upgrade](#upgrade));
  it opens the same `postgres_data` volume, so there is nothing to dump or restore. With release
  images, add `POSTGRES_IMAGE=ghcr.io/petar-basic/chat-systems-postgres` to `.env`.
- **Coolify:** `docker-compose.coolify.yml` already names the image and loads the library.
- **A Postgres of your own:** see [Postgres and pg_bigm](#postgres-and-pg_bigm).

The indexes are built concurrently after the extension, so writes go on while they build.

## Upgrade note: every route moves under /api/v1 (5.0.0)

The API answers at `/api/v1` and the realtime socket at `/ws/v1`; the old `/api` and `/ws`
answer 404, with no redirect. Upgrade `api`, `realtime`, `worker` and `frontend` together.
Migration 128 moves the file links stored in avatars, workspace icons and message
attachments, and in emails still waiting in the outbox. Then change what points at the old
paths from outside:

- the redirect URI at the identity provider: `<PUBLIC_URL>/api/v1/auth/oidc/callback`;
- the SCIM base URL at the provider: `<PUBLIC_URL>/api/v1/scim/v2`;
- every incoming webhook and workflow webhook URL pasted into another system;
- the base URL of every bot and script;
- a proxy of your own only if it matches exact paths rather than the `/api` and `/ws`
  prefixes; the shipped nginx and Caddy files need nothing.

Everyone signs in once more: the refresh cookie moved to `/api/v1/auth`. Links in emails
sent before the upgrade (unsubscribe, export downloads) stop working.

## Upgrade note: calls need LiveKit (5.0.0)

Every huddle now runs on LiveKit from the first person. The mesh, in which browsers sent their
audio and video straight to each other, is gone, and so is the move to LiveKit past six people.

- **You already run LiveKit:** nothing to set up. The `api` keeps its three `LIVEKIT_*`
  variables, and huddles of every size use it.
- **You do not, and want calls:** set it up as
  [Huddle SFU (LiveKit)](#huddle-sfu-livekit) says before you upgrade, and set `LIVEKIT_URL`,
  `LIVEKIT_API_KEY` and `LIVEKIT_API_SECRET` on the `api`.
- **You do not, and do not want calls:** nothing to do. There is no call button, and the API
  answers `404` to starting a huddle or inviting to one. Huddle messages and their threads stay
  readable.
- **You want calls without running LiveKit:** stay on 4.x.

`HUDDLE_SFU_THRESHOLD`, and `LIVEKIT_URL` on `realtime`, do nothing any more and can be
deleted. `HUDDLE_SFU_MAX_PARTICIPANTS` on `realtime` still sets how many people a huddle holds
(default 100) and must be at least 1: with 0 `realtime` does not start. A `coturn` relay you
run stays as it is: it now sits between a browser and LiveKit.

## Postgres and pg_bigm

pg_bigm has to be installed on the server and preloaded, and the migration creates the
extension, which needs a superuser (the compose stack's `chat` is one).

- **`chat-systems-postgres`** (`docker/postgres/Dockerfile`) builds a pinned pg_bigm release,
  checked against its SHA-256, on `postgres:16-alpine`, and starts with
  `-c shared_preload_libraries=pg_bigm`. A `command:` of your own replaces that, so keep
  `-c shared_preload_libraries=pg_bigm` in it, as `docker-compose.coolify.yml` does.
- **Any other server:** build a [release](https://github.com/pgbigm/pg_bigm/releases) from
  source with `make USE_PGXS=1` and `make USE_PGXS=1 install` against the server's `pg_config`
  (the Dockerfile shows the steps); a server built with LLVM also wants `with_llvm=no` on both.

Then set `shared_preload_libraries = 'pg_bigm'` (keeping whatever is already listed) and restart
Postgres. `SHOW shared_preload_libraries;` should list it, and
`SELECT * FROM pg_available_extensions WHERE name = 'pg_bigm';` should return a row. A managed
database works only where its provider offers pg_bigm.

## Redis memory

Redis runs with a memory limit and `maxmemory-policy noeviction`: 256 MB in
`docker-compose.yml`, 128 MB in `docker-compose.coolify.yml`. When it is full it refuses new
writes and keeps everything it holds. Any other policy makes room by deleting keys, and this
server keeps things in Redis that must not be deleted: a workspace's events that the `worker`
has not handled yet, and the record that ends a suspended person's sessions. That record
expires by itself and nobody reads it until the person comes back, so both `allkeys-lru` (what
the compose files set until now) and the `volatile-*` policies may take it.

What a running Redis uses:

```bash
docker compose ... exec redis redis-cli CONFIG GET maxmemory-policy
docker compose ... exec redis redis-cli INFO memory | grep -E '^(used_memory_human|maxmemory_human|maxmemory_policy)'
```

The first should answer `noeviction`. **A Redis of your own needs the same setting**, in its
configuration file or its provider's parameter group, because several managed services
default to a policy that deletes keys. Where the provider turns `CONFIG` off, `INFO memory`
still shows `maxmemory_policy`.

**What the memory goes to.** Nearly all of it is the workspace streams. Each holds at most
10,000 events and one hour, at about 0.8 KB an event: about 8 MB for a workspace at its cap,
a few MB for a busy one. 256 MB is about thirty workspaces at their cap at the same moment,
128 MB about fifteen. Events a consumer has been handed and has not acknowledged take some
more while the `worker` is behind. The rest is small and expires by itself: presence,
rate-limit counters, sign-in state, huddle membership, session revocations and a day of link
previews. An idle instance uses about 13 MB.

**When Redis is full**, the `api`, `worker` and `realtime` logs carry
`OOM command not allowed when used memory > 'maxmemory'`. Nothing that is stored is lost, and
messages are still saved and read, but until there is room again:

- A new message, reaction or membership change reaches other people only when they reload.
  Its event stays in `event_outbox` in Postgres and the worker's relay tries it again about
  once a minute, so it arrives late, and its notifications, outgoing webhooks and workflow
  runs with it. The query under *Realtime events go through an outbox too* counts what is
  waiting.
- A workspace whose first event arrived just before Redis filled up waits for its
  notifications, outgoing webhooks and workflow runs, because the `worker` cannot start
  reading a new workspace's events while Redis refuses writes. Its log says
  `failed to create group on stream:ws:<workspace id>` every thirty seconds for each of its
  consumers, and every other workspace is handled as usual. Once there is room the `worker`
  reads that workspace's events from the first one, less those that passed the one-hour mark
  in the meantime.
- Signing in by password, emailed code or passkey answers `503`, and so does a password reset
  request. Starting an SSO sign-in or connecting an app answers `500`. People who are signed
  in stay signed in.
- Suspending or deprovisioning someone still deletes their refresh tokens and closes their
  sockets, but an access token they hold works until it expires (`ACCESS_TOKEN_EXPIRY`, 15
  minutes by default).
- The write rate limits let everything through
  (`rate_limit_backend_failures_total{policy="open"}` rises).
- People show as offline or away, and `@here` reaches nobody.
- Someone who joins a huddle gets its sound and video, which go through LiveKit, but the
  gateway cannot add them to its list of who is in it: the others do not see whether they are
  muted, a screen they share, their raised hand, reactions or drawing, and that person cannot
  invite anyone. A huddle that is running carries on. A person who leaves it in that time is
  gone for the others at once, and the call's record catches up when there is room again: the
  join or the leave waits in `event_outbox` with the other events.
- Each link is fetched again for every message it is in, instead of once a day.

Typing, drafts, *Later* and whatever else is not kept for replay still arrive live. This list
was worked out from the code and from which commands Redis 7 refuses when it is full. It was
not tested against a full Redis.

It ends by itself as events pass the one-hour mark: the worker trims the streams every
fifteen minutes whether Redis is full or not, Redis takes writes again and the relay
delivers what waited. To end it sooner, raise the limit on the running server:

```bash
docker compose ... exec redis redis-cli CONFIG SET maxmemory 320mb
```

That takes effect at once and lasts until the container restarts. `docker-compose.prod.yml`
and the Coolify file also limit the container (384 MB and 192 MB, one and a half times
`maxmemory`, which leaves room for the copy Redis makes while it saves to disk), so stay
under that limit or the kernel stops Redis instead. To keep a larger limit, change
`--maxmemory` in the compose file and that container limit with it, then
`docker compose ... up -d redis`. An instance that fills Redis again and again has more busy
workspaces than its limit holds: count 8 MB for each workspace that can be at its cap in the
same hour.

## Audit log

`GET /api/v1/workspaces/:ws_id/audit-log` (workspace admin) and `GET /api/v1/admin/audit-log`
(instance admin), both keyset-paginated on `(created_at, id)` via `before`/`before_id` and
filterable by `action`, `user_id`, `since` and `until`. The UI is *Workspace settings → Audit log*
(`?settings=audit-log`) and a tab in the instance admin page.

`ip_address` is resolved with the same `TRUSTED_PROXIES` rules as the rate limit. Behind a
proxy that is not listed there, the column records the proxy's address rather than the
caller's — if the trail shows one repeated address, that is the setting to check.

The table has no retention policy yet (`CS-030`). On a busy instance it is the table that
grows without bound; watch it.

## Mail transport

SMTP transport security is `SMTP_TLS_MODE` (`starttls` / `implicit` / `none`). With it
unset, a local catcher gets `none` and any other host gets `starttls`. The API **refuses
to start** when the mode is `none`, the host is remote, and SMTP credentials are set —
that combination puts the relay password on the wire in clear. An open internal relay with
no credentials still starts, with a warning.

*Instance admin → Email → Send a test email* sends one to your own address straight away,
not through the outbox, and says what went wrong if it did not go.

Every email comes from `SMTP_FROM_NAME <SMTP_FROM_ADDRESS>`. The name can be any text,
parentheses, commas, colons and Japanese included. The address must be a bare one such as
`noreply@example.com`: with anything else the `api` and the `worker` **refuse to start**
and name the value.

## Rate limits and upload size

Writes are limited per user, per class of action: messages 120/min, reactions 240/min,
invites 20/hour, workspaces 5/hour, channels 30/hour, app requests 10/hour, everything else
120/min. **The workspace budget only began to be enforced on 2026-09-04**: the classifier
matched `/api/workspaces` while `nest("/api", …)` hands the middleware `/workspaces`, so creating
workspaces had silently been on the 120/min default class. Nothing else was affected — every
other class matches on a suffix — but an instance that leaned on the loose behaviour will
now see a 429 on the sixth workspace in an hour. Auth paths
(`/auth/login`, `/auth/forgot-password`) **fail closed** — if Redis is unreachable they
return 503 rather than verifying a password, so a Redis outage cannot silently remove
brute-force protection. Watch `rate_limit_backend_failures_total{policy="closed"}`: a
non-zero rate means logins are failing for infrastructure reasons, not credentials.

`WRITE_RATE_LIMIT_MULTIPLIER` scales all of the write budgets at once and is 1 everywhere
except the CI stack (5), where three Playwright workers act as a single admin account and
would otherwise trip the 120/min default class mid-suite — the symptom was a slash command
or an import that silently did nothing, with a 429 in the trace. That the limiter works is
proved in `http_tests/rate_limits.rs` against the smallest budget, so no test fights this
setting.

`MAX_UPLOAD_BYTES` (default 100 MiB) caps uploads and is enforced while streaming, so an
oversized file never lands in memory. `client_max_body_size` in `docker/nginx.conf` must
move with it — nginx rejects first, and a mismatch surfaces as a bare 413.

## Link previews

`chat-worker` fetches the pages linked in messages to build preview cards, so the worker
needs outbound HTTPS, and the sites people link to see requests from the server's address
with a `Chat-Systems/<version> (link preview)` user agent. Only public addresses are ever
fetched — `WEBHOOK_ALLOW_PRIVATE_TARGETS` does not apply here, because any member can post
a link while only an admin can create a webhook. Results are cached in Redis for a day per
URL. Preview images load in the reader's browser straight from the linked site. A workspace
that wants none of this turns previews off under *Workspace settings → Link previews*.

## Connected apps (Jira Cloud, Confluence, GitHub, Google Drive, Figma, calendars)

Links to Jira issues get a card with the issue's type, status, priority and assignee once a
workspace admin connects Jira and the person posting the link connects their own Atlassian
account. The card is fetched with that person's account, so it only ever shows what they
can see in Jira.

**Setting it up (an admin, once per workspace, about two minutes):**

1. In the app: *Workspace settings* → **Apps** → *Jira Cloud* → *Set up*. Keep this open; it shows
   every value you need with a copy button.
2. Go to <https://developer.atlassian.com/console/myapps/> → **Create** → **OAuth 2.0
   integration**, and name it after your instance.
3. **Permissions**: add **Jira API** and grant `read:jira-work`; add **User identity API**
   (`read:me`).
4. **Authorization**: choose **OAuth 2.0 (3LO)** and paste the *Callback URL* from the app
   — `PUBLIC_URL` + `/oauth/apps/callback`. `PUBLIC_URL` has to be the address people open
   the app at, or Atlassian sends them somewhere else.
5. **Settings**: copy the **Client ID** and **Secret** into the app, keep *On* ticked, save.
6. Press **Connect my account**. Atlassian asks for consent and you come back connected —
   that is the test that the credentials work.

From then on, anyone who posts a Jira link without having connected gets a private *Connect
Jira to show a preview* under their message; connecting fetches the card for that message.

The client secret and everyone's tokens are stored encrypted (ChaCha20-Poly1305, key derived
from `SECRETS_KEYS`); rotating that key re-seals them on the next start, so nobody sets the
app up again or reconnects (see *Rotating SECRETS_KEYS*). Turning the app off stops new cards; **Remove app** also disconnects
everyone. Suspending or erasing a user deletes their connections. `ATLASSIAN_AUTH_URL` and
`ATLASSIAN_API_URL` exist for an egress proxy and are otherwise left alone.

### GitHub

**Public repositories need no setup at all.** A link to a public pull request, issue, commit
or repository gets a card from GitHub's API anonymously. Those requests share GitHub's limit
of 60 an hour per server address, so each public card is cached for ten minutes.

**Private repositories need a GitHub App**, not an OAuth App. An OAuth App's only scope for
private code is `repo`, which also grants write access; a GitHub App can be limited to
read-only and to the repositories it is installed on.

1. In the app: *Workspace settings* → **Apps** → *GitHub* → *Set up*.
2. On GitHub: **Settings → Developer settings → GitHub Apps → New GitHub App**. Use the
   organization's settings instead for an app the organization owns.
3. Name it, set the homepage to your instance, and paste the *Callback URL* from the app.
   Leave **Expire user authorization tokens** ticked.
4. **Webhook**: untick *Active*.
5. **Repository permissions**: *Contents*, *Issues*, *Pull requests* and *Metadata*, all
   **Read-only**. Nothing else.
6. Create it, choose **Generate a new client secret**, and copy the **Client ID** and secret
   into the app.
7. **Install App** on your organization, for the repositories that should get cards.
8. Press **Connect my account**.

A private link from someone who has not connected gets the same private *Connect GitHub*
prompt as Jira. `GITHUB_WEB_URL` and `GITHUB_API_URL` exist for an egress proxy.

### Google Drive

Links to Google Docs, Sheets, Slides, Forms, Drawings, Drive files and folders get a card with
the file's type, owner and when it was last changed. The app asks Google for
`drive.metadata.readonly` only: it can read names, types, owners and dates, never what is
inside a document. Google has no anonymous API, so every Drive card needs the poster's
connection.

1. In the app: *Workspace settings* → **Apps** → *Google Drive* → *Set up*.
2. In the Google Cloud console (<https://console.cloud.google.com/>), create a project for
   this instance or pick one, and **enable the Google Drive API** (*APIs & Services →
   Library*).
3. **OAuth consent screen**: choose **Internal** if your organization uses Google Workspace —
   only your organization can connect and Google does not review the app. An *External* app
   works too, but until Google verifies it, it is limited to test users you list and their
   connections expire after seven days. Add the `drive.metadata.readonly` scope.
4. **Credentials → Create credentials → OAuth client ID → Web application**, and add the
   *Callback URL* from the app under *Authorized redirect URIs*.
5. Copy the **Client ID** and **Client secret** into the app and save.
6. Press **Connect my account**.

`GOOGLE_ACCOUNTS_URL`, `GOOGLE_OAUTH_URL` and `GOOGLE_API_URL` exist for an egress proxy.

### Confluence

Links to Confluence pages and blog posts get a card with the space, the owner, and who last
updated it and when. Confluence is its own app with its own connection, like Slack's
*Confluence Cloud*: a person's Jira connection never reads Confluence, and Atlassian asks
each person to consent to it separately. The scopes are Confluence's **granular** ones —
`read:page:confluence`, `read:space:confluence`, `read:user:confluence` — plus `read:me` and
`offline_access`; Confluence's v2 API refuses the classic scopes.

**If Jira is already set up, reuse its Atlassian app:**

1. Open that app in <https://developer.atlassian.com/console/myapps/> → **Permissions** →
   add **Confluence API** → *Configure* → **Granular scopes** → add the three scopes above.
   The callback URL is the same one Jira uses, so *Authorization* needs no change.
2. In the app: *Workspace settings* → **Apps** → *Confluence* → *Set up*, keep **Use the Jira Cloud
   app** ticked and save. The client ID and the sealed secret are copied on the server; the
   secret never comes back to the browser.
3. Press **Connect my account**.

People already connected to Jira keep working: their tokens carry only Jira's scopes.
Without Jira, set Confluence up exactly like Jira above, with the Confluence API instead of
the Jira API, and paste its Client ID and Secret.

### Figma

Links to Figma designs, prototypes, FigJam boards and Slides get a card with the file's
thumbnail, its project, and who last edited it and when; a branch link previews the branch.
The app asks Figma for `file_metadata:read` and `current_user:read` only: it can read a
file's name, project, dates and thumbnail, never its layers or comments. Every card needs
the poster's connection.

1. In the app: *Workspace settings* → **Apps** → *Figma* → *Set up*.
2. Go to <https://www.figma.com/developers/apps> and create a new app **inside your
   organization's team**, named after your instance.
3. **OAuth credentials**: add the *Callback URL* from the app as a redirect URL, and copy the
   **Client ID** and **Client secret** into the app.
4. **OAuth scopes**: tick `file_metadata:read` and `current_user:read`, nothing else.
5. **Publish**: choose **Private**. A private app needs no Figma review and only people in
   your organization can authorize it, which is what a self-hosted workspace wants. A
   draft app works only for you and plan admins.
6. Save, then press **Connect my account**.

Figma's access tokens last 90 days and are refreshed with the stored refresh token, so
people do not have to reconnect. Thumbnails are links Figma signs and eventually expires;
a card whose picture has expired drops it, and the card's refresh button fetches a new one.
`FIGMA_WEB_URL` and `FIGMA_API_URL` exist for an egress proxy.

### Google Calendar and Outlook Calendar

Each person connects their own calendar under *Preferences* → **Calendar**; an admin sets
the app up once. From then on the worker (`calendar_worker` in `chat-worker`) reads that
person's primary calendar every five minutes, for the next 48 hours, and:

- sets their status to 🗓️ *In a meeting* during an accepted meeting with other people, and
  clears it when the meeting ends; a private event says *Busy*;
- shows them away with ⛔ *Out of office* for an out-of-office event;
- sends them a direct message from the calendar's bot a minute before each event they
  accepted, with a **Join** button for a Meet, Teams, Zoom, Webex or Whereby link;
- sends them the day's events at 09:00 in their time zone, or the time they pick, on days
  that have any.

A status the person wrote themselves is never replaced, and one they cleared stays cleared
until the next meeting. A private event is stored without its title. Each of the three can be
turned off in *Preferences*. Disconnecting deletes the person's stored events and clears the
status the calendar set; **Remove app** does that for everyone. A sync that fails is kept and
shown under the calendar in *Preferences*, and the next one tries again. Erasing a person
deletes their events; their export has `app_connections.jsonl` (no tokens) and
`calendar_events.jsonl`.

**Google Calendar.** The app asks for `calendar.events.readonly` only. If Google Drive is set
up, reuse its OAuth client:

1. In the Google Cloud console, in the Drive app's project, **enable the Google Calendar
   API** (*APIs & Services → Library*), and add the `calendar.events.readonly` scope to the
   *OAuth consent screen*. The callback URL is the same one Drive uses.
2. In the app: *Workspace settings* → **Apps** → *Google Calendar* → *Set up*, keep **Use the
   Google Drive app** ticked and save.

Without Drive, set it up exactly like Google Drive above, with the Google Calendar API and
the `calendar.events.readonly` scope.

**Outlook Calendar** reads Microsoft 365 work and school calendars through Microsoft Graph,
with `Calendars.Read` and `offline_access`:

1. In the app: *Workspace settings* → **Apps** → *Outlook Calendar* → *Set up*.
2. In the Microsoft Entra admin center (<https://entra.microsoft.com/>) → *App registrations*
   → **New registration**, named after your instance.
3. **Supported account types**: *Accounts in any organizational directory*. The app signs
   people in through the `organizations` endpoint, which refuses a single-tenant
   registration. Personal Microsoft accounts are not supported.
4. **Redirect URI**: platform **Web**, and paste the *Callback URL* from the app.
5. **API permissions** → *Add a permission* → **Microsoft Graph** → *Delegated permissions* →
   `Calendars.Read` and `offline_access`, then **Grant admin consent** so nobody in your
   organization is asked on their own, and nobody is refused where user consent is off.
6. **Certificates & secrets** → *New client secret*. Copy its **Value** (not the *Secret ID*)
   into the app, with the **Application (client) ID** from *Overview*, and save. A secret
   expires after at most two years: note the date, and paste a new one before it does.
7. Press **Connect** under *Preferences* → **Calendar**.

`MICROSOFT_LOGIN_URL` and `MICROSOFT_GRAPH_URL` exist for an egress proxy.

## Huddle relay (TURN)

A huddle's audio and video go between each browser and LiveKit (below). Most browsers reach it
directly, over its UDP ports or `7881/tcp`. One behind a strict NAT or a firewall that lets
neither out cannot, and that person cannot join. The `coturn` service is the relay for them: the
browser sends to it, and it passes the media on to LiveKit.

It runs from `docker-compose.turn.yml`, on the host, next to the stack rather than inside
it. TURN needs the host network namespace — its relay ports have to be reachable directly —
and a Coolify compose resource cannot express that, because Coolify attaches its own
network to every service it manages. The relay shares nothing with the application anyway:
two configuration values are the entire contract between them.

The API serves STUN-only until **both** `TURN_SECRET` and `TURN_URLS` are set, so the
sequence matters — an advertised TURN server that is not answering is worse than none,
because the browser waits on it before giving up.

1. On the server, from a checkout of this repository:

   ```bash
   TURN_SECRET=$(openssl rand -hex 32) TURN_REALM=stage.example.com \
     docker compose -f docker-compose.turn.yml up -d
   ```

   Keep that secret: the api needs the same value. Leave `TURN_URLS` **unset** for now.
2. Open `3478/udp`, `3478/tcp` and `49160-49200/udp` on the host firewall. The relay range
   is bounded in `docker/coturn/turnserver.conf` so it can be opened explicitly.
3. Confirm the relay answers before anything depends on it. On
   [Trickle ICE](https://webrtc.github.io/samples/src/content/peerconnection/trickle-ice/),
   enter `turn:<host>:3478` with a username of `<unix-expiry>:<any-user-id>` and a
   credential of `base64(hmac_sha1(TURN_SECRET, username))`. A candidate of type `relay`
   means it works; only `srflx` means the port is closed or the secret does not match.
4. Now set `TURN_URLS=turn:<host>:3478` on the api and restart it. `GET
   /api/v1/workspaces/{id}/ice-servers` should return two entries — the STUN one and a TURN
   one with credentials that expire after `TURN_TTL_SECS` (default 12h).

Credentials are minted per user and time-limited (TURN REST API); coturn validates them
against the same secret, which is why the two must match exactly. The relay refuses to
forward to private, loopback and link-local ranges, so it cannot be turned into an SSRF
primitive against the host it runs on. It therefore reaches LiveKit only at a public address.

## Huddle SFU (LiveKit)

Huddles run on LiveKit, a selective forwarding unit: each person sends their audio and video
once, to LiveKit, and it forwards them to the others. Without `LIVEKIT_URL` on the api there
are no calls. `GET /api/v1/instance/info` answers `calls_enabled: false`, the app shows no call
button, and starting a huddle, inviting to one and `POST /api/v1/huddles/{id}/sfu-token` answer
404. Huddle messages and their threads stay readable.

The API decides who may join, with the same check the realtime gateway runs on `huddle.join`,
and signs a LiveKit access token for that one room and that one person, valid for ten minutes.
LiveKit only checks the signature, so it has no permission model of its own to keep in step.
The room is `huddle-<huddle id>` and is recorded in `huddle_sessions.livekit_room`.

It runs from `docker-compose.livekit.yml`, on the host network beside the stack, for the reason
coturn does: browsers reach its media ports directly. It opens no TURN of its own; a browser
behind a strict NAT reaches it through the existing coturn. For a developer machine or CI, the
`calls` profile of `docker-compose.yml` runs one on localhost instead
([CONTRIBUTING.md](CONTRIBUTING.md#full-stack-in-docker-quickest)).

| Port | Protocol | Open on the firewall | What |
|------|----------|----------------------|------|
| 7880 | TCP | **no**, only behind TLS | signalling, proxied as `wss://` |
| 7881 | TCP | yes | media over TCP, for networks that block UDP |
| 50000–50200 | UDP | yes | media; bounded in `docker/livekit/livekit.yaml` |

The container is limited to 2 CPUs and 1 GB.

1. Pick a key name and a secret of at least 32 characters, and start it on the server:

   ```bash
   LIVEKIT_API_KEY=chat LIVEKIT_API_SECRET=$(openssl rand -hex 32) \
     docker compose -f docker-compose.livekit.yml up -d
   ```

   Keep the secret: the api needs the same value, and refuses to start with a shorter one.
   On a host with no checkout, such as a Coolify server, fetch the two files first:

   ```bash
   mkdir -p ~/livekit/docker/livekit && cd ~/livekit
   curl -fsSLO https://raw.githubusercontent.com/petar-basic/chat-systems/main/docker-compose.livekit.yml
   curl -fsSL -o docker/livekit/livekit.yaml \
     https://raw.githubusercontent.com/petar-basic/chat-systems/main/docker/livekit/livekit.yaml
   ```

   `curl localhost:7880` on the host answers `OK` once it is up.
2. Open `7881/tcp` and `50000-50200/udp`, on the provider's firewall and on the host's own.
   Leave `7880` closed to the world, but let the proxy reach it: LiveKit is on the host network,
   so `ufw` filters what the proxy container sends to it, and without this rule the proxy
   answers `504` after thirty seconds:

   ```bash
   ufw allow 7881/tcp
   ufw allow 50000:50200/udp
   ufw allow from 10.0.0.0/8 to any port 7880 proto tcp
   ufw allow from 172.16.0.0/12 to any port 7880 proto tcp
   ```
3. Give signalling a name with TLS, e.g. `sfu.example.com` pointing at the host. Behind
   Cloudflare the record must be *DNS only*: its proxy carries no UDP and no `7881`.
   - **`docker-compose.prod.yml`**: add a site to `docker/Caddyfile` and restart `caddy`
     (the service can reach the host as `host.docker.internal`):

     ```
     sfu.example.com {
     	reverse_proxy host.docker.internal:7880
     }
     ```

   - **Coolify** with Traefik: *Servers → your server → Proxy → Dynamic Configurations →
     Add*, a file named `livekit.yaml`:

     ```yaml
     http:
       routers:
         livekit:
           rule: Host(`sfu.example.com`)
           entryPoints:
             - https
           service: livekit
           tls:
             certResolver: letsencrypt
       services:
         livekit:
           loadBalancer:
             servers:
               - url: http://host.docker.internal:7880
     ```

     With the Caddy proxy, the same site as above.

   `curl https://sfu.example.com` answers `OK` once it is through.
4. Set `LIVEKIT_URL=wss://sfu.example.com`, `LIVEKIT_API_KEY` and `LIVEKIT_API_SECRET` on the
   api and restart it. The api refuses to start with a URL and no key, or with a secret shorter
   than 32 characters. `GET /api/v1/instance/info` then answers `calls_enabled: true`, and a tab
   that was already open shows the call buttons after a reload.

If the host sits behind NAT with a private address, LiveKit finds its public one over STUN
(`use_external_ip`); where that fails, set `rtc.node_ip` in `docker/livekit/livekit.yaml`.

A huddle holds `HUDDLE_SFU_MAX_PARTICIPANTS` people, set on `realtime` (default 100); the next
one is told it is full. The limit is at least 1: `realtime` refuses to start with 0, which is
not a way to say "no limit". A browser that cannot get a token or reach LiveKit says so, and that
person is not in the huddle. When a connection drops mid-call, LiveKit's client retries by
itself; if it cannot restore it, the person is told and is out of the huddle until they join
again.

A person whose connection to `realtime` closes without them pressing *Leave* stays in the
huddle for 15 seconds, and is taken out only if they are not back by then. Every connection
closes when its sign-in token runs out (`ACCESS_TOKEN_EXPIRY`, 15 minutes) and is replaced a
second later, and the wait is what keeps that from showing as a leave and a join, or from
ending a huddle with one person in it. Someone who closes the tab or loses the network is
therefore listed for 15 seconds more, and a huddle they were the last in ends 15 seconds
later. The wait is kept in Redis (`huddles:leaving`, and `huddle:<id>:leaving` per huddle), and
every `realtime` replica finishes the ones that are due, so a replica that restarts in those
15 seconds loses none and nothing needs configuring for more than one replica. While Redis
refuses writes there is no wait: the person is gone for the others at once, as before.

Redis also records through which connections a person is in a huddle (`huddle:<id>:sockets`),
and a person leaves when the last of them is gone. Several `realtime` replicas therefore need
no sticky routing for huddles: a person whose connection moved to another replica, or who has
the app open twice through two replicas, is not taken out when the other replica closes the
connection it had.

When the app opens a new connection it tells `realtime` which one it replaces, and Redis
keeps that for 5 minutes (`huddle:<id>:replaced`). A connection that died without its replica
noticing, after a network change for example, stays open on that replica for up to two
minutes; it no longer keeps the person in the huddle once they leave or close the app. An app
or a browser tab still on a version before this says nothing of the kind, and for it the
dead connection counts until the replica closes it.

Stopping a `realtime` replica (`docker compose stop`, `restart`, `up -d` after an upgrade, a
rolling update) does not take anybody out of a huddle by itself:

- On SIGTERM the replica starts the 15-second wait for every connection it has in a huddle,
  which takes a moment, and then exits. It logs
  `held the leave of N huddle sockets`. Leave it the default 10 seconds between SIGTERM and
  SIGKILL, or more.
- People reconnect by themselves, to another replica or to this one when it is back, and
  nobody sees them leave. Whoever does not reconnect is taken out and recorded as having left
  at the moment the replica stopped.
- A replica takes nobody out in its first 35 seconds. With one replica, a restart that lasts
  longer than 15 seconds would otherwise take everybody out the moment it is back, before
  their apps have tried again, and end the huddles. So after a restart of the only replica, a
  person who left during it stays listed for up to 35 seconds after it is back.
- A replica that is killed (SIGKILL, out of memory, a host that dies) starts no wait. People
  reconnect as above; somebody who closed the app at that moment and never comes back stays
  in the huddle's list, and a huddle they were the last in does not end. The connections the
  dead replica had stop counting within 90 seconds, so they keep nobody else in.

A huddle that nobody got into ends by itself. The app that started it ends it when it could
not get in, for example when the microphone was refused. When that app is gone too (a closed
tab, a lost network), the `worker` ends the huddle two minutes after it was started: it looks
every 15 seconds for huddles that old that nobody was ever in. Its message then says *Nobody
joined*. Two minutes leaves time for the browser's microphone prompt, which waits for the
person as long as they take. This needs the `worker` running and Redis answering; while
either is down such a huddle stays open and is ended when both are back. The `worker` ends
only huddles nobody was ever in: one that a killed replica left somebody listed in, as above,
stays open. A call that is not answered rings for one minute on the other person's screen and
then stops.

### How many people one LiveKit holds

That depends on the host, so there is no number here to copy. What is fixed is the port range:
every person takes two UDP ports (one to send, one to receive), so `50000–50200` is about 100
people however fast the CPU is, which is why `HUDDLE_SFU_MAX_PARTICIPANTS` defaults to 100. To
go past it, widen the range in `docker/livekit/livekit.yaml` and on both firewalls first.

Below that, the CPU decides. The container is limited to 2 CPUs; measure on your own host
before you promise a size, from another machine with plenty of upload (the load generator
sends everybody's media, and a hundred people listening to a hundred microphones is about
300 Mbit/s to it):

```bash
ulimit -n 65535
lk load-test --url wss://sfu.example.com --api-key chat --api-secret <LIVEKIT_API_SECRET> \
  --room load-test --audio-publishers 50 --subscribers 50 --duration 5m
lk load-test --url wss://sfu.example.com --api-key chat --api-secret <LIVEKIT_API_SECRET> \
  --room load-test --video-publishers 25 --subscribers 25 --duration 5m
```

`lk` is LiveKit's CLI (`brew install livekit-cli`). While it runs, log CPU and memory on the
host:

```bash
while true; do echo "$(date +%T) $(docker stats chat-livekit --no-stream \
  --format '{{.CPUPerc}} {{.MemUsage}}')"; sleep 5; done | tee lk-stats.log
```

`docker stats` shows no network for a container on the host network; the CLI prints what each
subscriber received and lost, and their sum is what LiveKit sent. A size holds when nobody
drops, no track loses more than 1% of its packets for the five minutes, and CPU stays under
70%, which leaves room for cameras being turned on. Set `HUDDLE_SFU_MAX_PARTICIPANTS` to the
largest microphone-only size that held, or move LiveKit to a bigger host.

The load test talks to LiveKit directly with the API key, so it measures the SFU alone. That
the browsers, the api and the gateway work together over it is checked with real browsers
(`docs/manual-qa.md`, 9.7).

## Phone push (the relay)

Apple and Google take a push only from the publisher of an app, so a phone app with the
app closed hears about a message only through `chat-push-relay`, run by whoever publishes that
app. That is normally you, next to your own server: [phone-apps.md](./phone-apps.md#4-push)
sets both up. One relay can also serve several instances whose people share one app.

**On an instance.** Set `PUSH_RELAY_URL` and `PUSH_RELAY_KEY` on both `chat-api` and
`chat-worker` (the api tells the app the relay is there and stores the phones, the worker
sends). Without them nothing changes: the phone apps notify only while they are open, and
browsers keep Web Push. The relay sees a device token and a payload sealed with a key the
phone gave this instance only, never who wrote what. Nothing is pushed to someone with an
active session, in DND or in a muted channel, the same as Web Push. A phone is forgotten on
sign-out, when any of its owner's sessions is revoked (the phone still signed in registers
again when it opens), on erasure, and when the relay reports its token dead. Watch
`phone_push_failed_total` on the worker: a steady rise is a relay that is down or refuses
the key.

**Running the relay.** For whoever publishes the apps:

```
docker compose --profile relay up -d push-relay
```

It needs `RELAY_SECRET` (32 characters or more; keys are signed with it, so changing it
invalidates every key handed out) and, per platform, credentials mounted read-only from
`RELAY_CREDENTIALS_DIR` at `/credentials`:

- **APNs:** `APNS_KEY_FILE` (the `.p8` auth key from the Apple Developer account),
  `APNS_KEY_ID`, `APNS_TEAM_ID`, `APNS_TOPIC` (the app's bundle id). Use
  `APNS_ENDPOINT=https://api.sandbox.push.apple.com` for development builds.
- **FCM:** `FCM_SERVICE_ACCOUNT_FILE`, a service-account JSON of the Firebase project with
  the *Firebase Cloud Messaging API* on.

A platform without credentials answers `503`, so the relay can start with one of the two.
A key for an instance is printed by

```
docker compose --profile relay run --rm push-relay issue-key
```

and is `<server id>.<HMAC>`: the relay keeps no list of instances. To cut one off, add its
server id (the part before the dot) to `RELAY_REVOKED_SERVERS`, comma-separated, and
restart. `RELAY_PUSHES_PER_MINUTE` (600) caps one instance; past it the relay answers `429`
and the instance drops that push. The log has one line per push with the server, platform,
kind and outcome, never a token or a payload. It serves `POST /v1/push` and `/livez` on `:3100`,
published on the host's loopback only: an instance in the same compose project reaches it at
`http://push-relay:3100`, and one elsewhere needs a TLS proxy in front of it.

## Importing a Slack export

Slack gives you a ZIP. **The ordinary way is the app**: as a workspace admin, *Workspace settings
→ Slack import*, choose the zip, leave *Dry run* ticked, and read the report. Untick it and
upload again to do it for real. The upload is one request; the import itself runs in the
worker, and the panel shows the counts as they move.

The CLI below is for the two cases the browser cannot serve: an export larger than 512 MB, and
a migration you want to watch from a shell.

```bash
docker compose run --rm -e SERVICE=chat-import \
  -v /path/to/slack-export.zip:/import.zip api \
  --workspace <slug-or-uuid> --export /import.zip --dry-run
```

**A whole Slack workspace becomes a workspace here.** Tick *Import into a new workspace* and
the app suggests the name from the file — `Acme Slack export Jul 27 2026 - Aug 26 2026.zip`
becomes `Acme` — because that is the only place Slack writes it. Nothing inside the archive
names the workspace, manifest included.

**Read the notes, not only the counts.** Slack's ordinary export (`MANUAL_NON_COMPLIANCE`)
carries public channels and nothing else: no DMs, no private channels. An export whose
`channels.json` is present and empty is a workspace with no public channels, which looks
identical to a broken import until the report says which it was. Both are stated in the run.

**What comes across.** Public channels from `channels.json`, private ones from `groups.json`,
and direct and group messages from `dms.json` / `mpims.json` — the last two become `dm` and
`group_dm` channels, which the channel list never shows, so a two-person history does not land
in everybody's sidebar. Only some Slack plans export DMs at all; the report names every listing the
export did not carry.

**Always dry-run first.** It writes nothing and prints the counts the real run would produce,
plus every item that will not convert and why. Read that list before the real run: it is where
you find the accounts with no email address, the bots, and the replies whose parent was
deleted in Slack years ago.

Then the same command without `--dry-run`. It is safe to run twice — a second run finds what
the first wrote and skips it — which is also what makes it safe to interrupt. Without files,
500,000 messages took under seven minutes ([measured](#measured-at-500000-messages)) and
the instance stayed usable throughout; with files the time is Slack's download rate times
the size of your attachments, which can be hours. Running it under `tmux` or `nohup` costs
nothing either way.

**Attachments and custom emoji need a token — put it in the environment, not the command.**
`SLACK_TOKEN=xoxb-…` rather than `--slack-token xoxb-…`: an argument is visible in `ps` to
every user on the host, and this one is a live credential with `files:read` and `emoji:read`.

Slack's file URLs are private and expire, and custom emoji are not in the export at all — the
import reads them from `emoji.list`. Without a token the messages still import; every file
and the emoji are named in the report as not fetched, and imported messages keep their
`:shortcodes:` as text. **Running the import again with a token picks the files up** without
duplicating anything. `--no-files` skips both deliberately, which is the faster way to
rehearse an import.

The token only ever goes to Slack's own hosts, and every URL from the export is checked
against the same guard outgoing webhooks use before anything is fetched.

**What people will see afterwards.** Imported messages keep their original timestamps, so
they appear in the channel's history where they belong rather than as a wall of new activity —
no unread counters move, and nothing is pushed to anybody's phone. Accounts created by the
import have no password: those people go through the normal invite flow, and until they do,
their history is attributed to an account only they can claim. Slack guests arrive as guests,
people who had left Slack arrive suspended with their name on their messages, and archived
channels arrive archived.

**A run that stops with the worker.** If the worker restarts mid-import, the run is marked
failed within five minutes (*The import stopped when the worker did*). Press *Start again*
under the run, or `POST /api/v1/workspaces/{id}/slack-imports/{run}/retry`; it picks up where it
stopped. Migration 79 adds the heartbeat column the sweep reads. *Start again* is the same run,
so it still finishes the channels that run made: their Slack members and, for one archived in
Slack, the archiving.

**A failed run keeps its export for a week.** The uploaded zip is the whole Slack history, DMs
included, and it is kept only so the run can be started again. The worker deletes it
`SLACK_IMPORT_KEEP_FAILED_DAYS` days (default 7) after the run failed, checking hourly; after
that the run says the export was deleted and can't be started again, and finishing the import
means uploading the zip once more. *Discard* under a failed run deletes the export at once, and
is in the audit log as `slack_import.discarded`. A run that finished deletes its export
straight away. A retry skips everything written by an account that has since been erased, so
*Start again* never brings back what an erasure removed. Messages that retention purged do come
back, with their Slack dates, and the next retention run purges them again.

**Re-importing over channels that were already here.** A second run adds nobody to a channel it
didn't make. A channel the first run made, or one that was here before any import, keeps the
members it has now, so somebody an admin took out of a channel stays out, and the report names
each channel with Slack members who were left out. A channel is archived only by the run that
made it, so one an admin restored stays open. Nobody is added to a channel, or to a DM, unless
they are in the workspace: somebody removed from it is skipped, and a DM imported while they
are away comes back to them if they rejoin. Migration 101 records which run made each channel;
channels from runs before it count as already here. Private Slack channels never merge: a name
already taken here becomes `<name>-slack`.

**Analytics include the imported history.** At the end of a run, the import counts the days it
wrote into *Workspace settings → Analytics*, on their Slack dates. On a fresh instance the
worker's one-time analytics backfill counts them instead when it runs after the import. History
imported before this release is not counted.

## What gets backed up

| Data | Where it lives | Backed up by | Backup volume |
|------|----------------|--------------|---------------|
| Postgres (messages, users, workspaces, …) | `postgres_data` | `db-backup` sidecar (`pg_dump`, hourly/daily) | `pg_backups` |
| File uploads (attachments, avatars) | RustFS `rustfs_data` | `storage-backup` sidecar (`rclone copy`) | `storage_backups` |
| Caddy TLS certs | `caddy_data` | not automated — see below | — |

Both sidecars run on `BACKUP_INTERVAL_SECS` (default `86400` = daily). The
Postgres dump is **verified with `gzip -t` before it is kept** — a truncated or
corrupt dump is discarded and logged as `FAILED`, never reported as `ok`.

> **The backup volumes sit on the same host as the live data.** A disk or host
> loss takes both with it. For real durability set an off-site target (below).

### Off-site copy (strongly recommended)

Set `BACKUP_OFFSITE_REMOTE` to an [rclone](https://rclone.org/) remote and mount
rclone + its config into the `db-backup` container; each verified dump is then
copied off-host. Example `.env`:

```
BACKUP_OFFSITE_REMOTE=s3:my-org-backups/chat-systems
```

Caddy certs re-issue automatically from Let's Encrypt on a fresh host, so they
don't strictly need backing up; to avoid rate limits during a rebuild, also copy
the `caddy_data` volume off-host periodically.

---

## Restore onto a fresh host

Goal: bring a new machine up from the backup volumes (or off-site copies). Do
this with the app **stopped** so nothing writes mid-restore.

### 0. Prerequisites
- Docker + the repo checked out, `.env` restored with the **same** `POSTGRES_PASSWORD`, `JWT_SIGNING_KEYS`, `JWT_PUBLIC_KEYS`, `SECRETS_KEYS`, `MINIO_ROOT_*` as the old host. Without the `SECRETS_KEYS` key the dump was sealed with, the connected apps and the second factors cannot be read.
- The backup files available: a `chatsystems-*.sql.gz` dump and the mirrored bucket tree.

### 1. Start only the data services
```bash
docker compose -f docker-compose.yml -f docker-compose.prod.yml \
  --profile s3 up -d postgres redis rustfs
```

### 2. Restore Postgres
Copy your chosen dump into the `db-backup` container (or any psql-capable one),
then load it:
```bash
# pick the newest verified dump
docker compose ... exec db-backup sh -c 'ls -1 /backups/chatsystems-*.sql.gz | tail -1'

# verify integrity, then restore into an empty DB
docker compose ... exec db-backup sh -c '
  gzip -t /backups/chatsystems-YYYYMMDD-HHMMSS.sql.gz &&
  gunzip -c /backups/chatsystems-YYYYMMDD-HHMMSS.sql.gz |
  PGPASSWORD="$POSTGRES_PASSWORD" psql -h postgres -U chat -d chatsystems -v ON_ERROR_STOP=1 &&
  PGPASSWORD="$POSTGRES_PASSWORD" vacuumdb -h postgres -U chat -d chatsystems --analyze-only'
```
If restoring into a DB that already has schema, drop/recreate it first:
`PGPASSWORD=… psql -h postgres -U chat -d postgres -c 'DROP DATABASE chatsystems; CREATE DATABASE chatsystems OWNER chat;'`

`ON_ERROR_STOP` matters: without it psql prints an error and carries on, and a restore
that skipped an index looks exactly like one that did not. `vacuumdb --analyze-only`
gives the planner statistics straight away instead of whenever autovacuum gets there.
At 500,000 messages the restore takes under 20 seconds.

**A dump taken before migration 46** stops at `idx_messages_content_trgm` with
`text search dictionary "unaccent" does not exist`. Drop and recreate the database, restore
again without `-v ON_ERROR_STOP=1` (that one error is the only one), start the api so
migration 46 runs, then build the index the restore skipped:
```bash
docker compose ... exec postgres psql -U chat -d chatsystems -c \
  'CREATE INDEX IF NOT EXISTS idx_messages_content_trgm ON public.messages
     USING gin (public.search_normalize(content) public.gin_trgm_ops)'
```

### 3. Restore the file objects
Copy the backed-up bucket tree back into RustFS:
```bash
docker compose ... run --rm --entrypoint sh storage-backup -c '
  rclone mkdir "store:$BUCKET_NAME" &&
  rclone copy "/backups/$BUCKET_NAME" "store:$BUCKET_NAME"'
```

### 4. Start the app and verify
```bash
docker compose -f docker-compose.yml -f docker-compose.prod.yml \
  --profile frontend --profile s3 up -d
# both must report ready:
curl -fsS http://127.0.0.1:3000/readyz   # api  → "ready"
curl -fsS http://127.0.0.1:3004/readyz   # realtime → "ready"
```
Then log in and spot-check: a channel with history, an uploaded file opens, a new message
broadcasts in real time, and a search for a common word returns. Comparing
`SELECT count(*) FROM messages` with the old host is the quickest proof the data is all
there.

---

## Upgrade

The API runs `sqlx` migrations forward on startup; they are **forward-only**.
Always snapshot before upgrading so a bad migration is recoverable, and read the release's
entry in [CHANGELOG.md](../CHANGELOG.md) and any upgrade note above that it points to.

```bash
# 1. Snapshot first (on-demand dump, independent of the timer). Dump to a file and
#    test it: `pg_dump | gzip` reports success even when pg_dump dies halfway.
docker compose ... exec db-backup sh -c '
  f=/backups/pre-upgrade-$(date +%Y%m%d-%H%M%S).sql &&
  PGPASSWORD="$POSTGRES_PASSWORD" pg_dump -h postgres -U chat -d chatsystems > "$f" &&
  gzip "$f" && gzip -t "$f.gz" && ls -lh "$f.gz"'

# 2a. Release images (recommended): set in .env, X.Y.Z being the release you upgrade to
#       BACKEND_IMAGE=ghcr.io/petar-basic/chat-systems-backend
#       FRONTEND_IMAGE=ghcr.io/petar-basic/chat-systems-frontend
#       POSTGRES_IMAGE=ghcr.io/petar-basic/chat-systems-postgres
#       VERSION=X.Y.Z
docker compose -f docker-compose.yml -f docker-compose.prod.yml \
  --profile frontend --profile s3 pull postgres api worker realtime frontend
docker compose -f docker-compose.yml -f docker-compose.prod.yml \
  --profile frontend --profile s3 up -d

# 2b. Or build from source at a release tag
git fetch --tags && git checkout vX.Y.Z
VERSION=X.Y.Z docker compose \
  -f docker-compose.yml -f docker-compose.prod.yml --profile frontend --profile s3 \
  up -d --build

# 3. Gate on health
curl -fsS http://127.0.0.1:3000/readyz && curl -fsS http://127.0.0.1:3004/readyz
```

Release images are built by CI from the tagged commit, so the host only pulls — nothing
compiles on a 2-core box. Each release is published as `X.Y.Z`, `X.Y` and `latest`; pin
`VERSION` to `X.Y.Z` so the previous release stays addressable for rollback. Building from
source tags the local `chat-api` / `chat-worker` / `chat-realtime` / `chat-frontend` images
with `VERSION` instead.

## Rollback

```bash
# Code-only regression (migrations unchanged): just re-point to the old images
VERSION=<previous-version> docker compose \
  -f docker-compose.yml -f docker-compose.prod.yml --profile frontend --profile s3 up -d

# Bad migration: restore the pre-upgrade dump (see "Restore" above) onto the
# previous VERSION, since migrations don't run backward.
```

---

## Alerts worth wiring

Both services expose Prometheus metrics at `/metrics` (api on `:3000`, realtime
on `:3004`). At minimum, alert on:

| Alert | Condition | Why |
|-------|-----------|-----|
| Service unhealthy | `/readyz` returns 5xx for > 2 min | DB/Redis down, or (realtime) the event consumer stalled — no real-time delivery |
| Stale backup | newest `chatsystems-*.sql.gz` older than `26h` | the backup timer has silently stopped |
| Disk pressure | backup/data volume > 85 % full | dumps will start failing |
| Worker falling behind | `worker_oldest_unhandled_seconds` above 3600 for any `group` | after 24 hours, or 10 000 newer events in one workspace, the events it has not handled are gone |
| Redis near its limit | `used_memory` above 80 % of `maxmemory` (`redis-cli INFO memory`) | at the limit Redis refuses writes: events arrive late and nobody can sign in (see [Redis memory](#redis-memory)) |

Useful series exposed today: `http_requests_total`,
`http_request_duration_seconds` (api); `realtime_ws_connections`,
`realtime_consumer_heartbeat_age_seconds`, `realtime_events_total` (realtime);
`file_text_backlog`, `file_text_extraction_total`, `phone_push_sent_total`,
`phone_push_failed_total`, `phone_push_devices_pruned_total`,
`worker_events_unhandled_total`, `worker_events_dropped_total`, `worker_events_waiting`,
`worker_events_pending`, `worker_oldest_unhandled_seconds` (worker, on `:3005`). A
`file_text_backlog` that stops falling while files are being posted means the
extractor is stuck. The two `worker_events` counters carry the consumer in `group`:
`worker_events_unhandled_total` counts tries that failed and left the event pending, and a rising
`worker_events_dropped_total` means events are being given up on.

When `worker_events_unhandled_total` climbs, look at PostgreSQL first: is it up, is it out of
connections or disk. Then find the consumer by the `group` label and read its warning in the
worker log, which carries the error. An error that will never go away counts too, once per try,
so a few counts with a healthy database point at one event rather than at an outage. Nothing is
lost while `worker_events_dropped_total` stays flat. A dropped event cannot be recovered from
the stream: its notifications, webhooks, workflow runs or response have to be redone by hand.

Three gauges, refreshed every 30 seconds, say how far behind each consumer `group` is over all
workspaces: `worker_events_waiting` (not read yet), `worker_events_pending` (read, not finished)
and `worker_oldest_unhandled_seconds`. Every worker replica reports the same numbers, so take
the `max`, not the `sum`. While the worker is down there is nothing to scrape; alert on the
missing target too.

A worker can be down for up to 24 hours without losing events, as long as no workspace
publishes more than 10 000 of them meanwhile and Redis keeps its data.

A rising `realtime_consumer_heartbeat_age_seconds` is the early signal that
real-time delivery is wedged even while the process is still alive.

The prod stack already runs an `autoheal` sidecar that restarts any container
Docker marks unhealthy (api/realtime via their `/readyz` healthcheck), so a
wedged process self-heals without paging anyone.
