# Engineering history

What each shipped ticket changed and why, in the state it shipped. This is the record the
roadmap points at: [ROADMAP.md](./ROADMAP.md) keeps only what is open, the order, and the
decisions not to build something. [CHANGELOG.md](../CHANGELOG.md) is written from this
material, one release at a time.

A shipped section describes the code as it was on the day; where the architecture has moved
since (the conversation tables of Wave 1 and 5 no longer exist, for example), the current
shape is in [backend.md](./backend.md) and [frontend.md](./frontend.md).

---

## Wave 0 — Safety net and structural groundwork ✅ shipped

Wave 0 is done. It is kept here because the rest of the roadmap is written against
the structures it introduced.

### [CS-001] Playwright suite runs in CI
The 12 E2E specs existed and CI never ran them. They now run in an `e2e` job that boots
the real stack with `docker compose --profile frontend`, seeds it, and uploads the
report, screenshots and container logs on failure. Two specs were unrunnable on a
runner — one hard-coded an absolute laptop path, another a MailHog URL — and were fixed
in the same change.

Turning it on immediately paid for itself. Three specs had rotted against the group-DM
rework: the DM picker became multi-select and nothing clicked "Start chat", the
`dm-message` hook was renamed to `conversation-message`, and a constant run stamp made
every message collide with the previous run's — which is also why the suite could not be
re-run against the same database. All three are fixed.

It also surfaced two real product bugs, both fixed. **CS-005a:** role-gated controls
disappeared when the workspace role was not populated — a channel admin could not open
channel settings, a workspace admin could not reach Integrations. The role was copied
into a Zustand store by effects, so its correctness depended on effect scheduling; it is
now derived from live query data on every render
([`useCurrentWorkspaceRole.ts`](../frontend/src/features/workspace/hooks/useCurrentWorkspaceRole.ts)),
and `wsQuerySync` computes it from the query cache instead of reading a mirror. The
second: the scheduled-message reschedule form closed on submit without awaiting the
mutation, so a failed save looked like a successful one.

The suite is green end to end and the `e2e` job blocks merges.

### [CS-002] Central authorization module
`require_workspace_member` had three separate implementations, `require_channel_access`
two, and the role gate two more. All of it now lives in
[`backend/api/src/authz.rs`](../backend/api/src/authz.rs), and `ChannelAccess` carries
the decision so a caller can ask about visibility instead of restating the rule in SQL.

Consolidating surfaced a real drift: the huddle copy of `require_channel_access` had no
guest clause, so a guest could start a huddle in a public channel they were not a member
of. The merged predicate is the strict one.

### [CS-003] Session revocation primitive
`sessions::revoke` is now the only way a session ends: refresh tokens deleted, access
tokens marked invalid, live sockets closed with a reason. A revocation stores the moment
it happened rather than a boolean — a flat flag would have blocked the user from signing
back in with their new password, which is what `CS-008` is about to need. `SessionScope`
supports sparing one named session so "log out my other devices" keeps the device you
are typing on.

### [CS-004] Background workers split out
Every `chat-api` process used to spawn four Redis pub/sub consumers, so a second API
replica meant duplicate notifications, duplicate webhook deliveries and duplicate
reminders — the API tier could not be replicated despite being stateless. They now run
in `chat-worker`, one replica by contract. Two safety nets underneath: a partial unique
index makes a duplicate mention notification impossible, and reminders are claimed with
`FOR UPDATE SKIP LOCKED` the way scheduled messages already were.

### [CS-005] Compile-time-checked queries — done
Decided 2026-08-07 as "new code uses `sqlx::query_as!`, convert the rest opportunistically";
completed as a single pass on 2026-09-02 instead, once the architecture review made the
runtime queries the last place a schema change could hide. Every query is a macro now,
`.sqlx/` is committed, `SQLX_OFFLINE=true` in the image build and
`cargo sqlx prepare --check` in CI are the guardrails. Rationale and the contributor
rule are in [CONTRIBUTING.md](./CONTRIBUTING.md#backend-rust).

## Wave 1 — Access control ✅ shipped

### [CS-006] Invite lifecycle
Every invite ever issued was unlimited, never expired, and was not bound to the address
it was mailed to — one forwarded link was a permanent door at whatever role it carried.
Invites are now bounded by construction: an email invite is single-use, seven days, and
refuses any other account; a link invite must say how many people it is for (capped at
100) and cannot outlive a week. **The migration expires every outstanding invite** — there
is no way to tell a legitimate one from a leaked one, so admins re-send.

### [CS-007] Membership removal reaches the socket
The gateway checked channel membership only at subscribe time, so removing somebody from
a private channel did not stop delivery until their token expired. Removal now publishes
`channel.member_removed` / `workspace.member_removed`; the gateway drops the subscription
and tells the client, which closes the view and forgets what it cached. Workspace removal
also deletes the `channel_members` rows in the same transaction — returning to a workspace
grants nothing back, which is deliberate: re-entry to a private channel should be somebody's
decision, not a leftover row.

### [CS-008] Revoke on password reset and change
Both flows deleted refresh tokens and left access tokens alive, so recovering a
compromised account left the attacker an hour of access. Both now go through
`sessions::revoke`: a reset ends every session, a change ends every session **except the
one making the change**.

### [CS-009] Attachment access control for conversations
`link_attachments` only ever ran for channel messages, so every file sent in a DM kept a
null owner — and a null owner meant `require_file_access` asked for nothing but workspace
membership. Files now carry a `conversation_message_id`, linking moved into
`files::service` so both features share one implementation, and an unowned upload is
readable only by whoever uploaded it. The migration attributes existing DM attachments by
finding their storage key in the message that posted it, so participants keep the files
they already had.

### [CS-010] Guest scoping in search
`require_channel_access` holds guests to explicit channel membership; the search query
re-derived visibility in SQL and dropped that clause, so a guest could read via
`/api/search` what they were refused via `/channels/:id/messages`. The rule is now passed
down from `authz` instead of restated.

## Wave 2 — Abuse and resource limits ✅ shipped

### [CS-011] Streaming upload with an enforced cap
The whole multipart field was read into memory and *then* compared against the limit, so
the check never rejected anything the router had already accepted — and the production API
container is capped at 512 MB. Uploads now stream through an `UploadSink`: the local
backend writes straight to disk, S3 assembles the object from 8 MiB parts, and the byte
count is enforced as it goes. A refused or failed upload removes what it had already
written and leaves no row behind. The 100 MiB body limit now applies only to the upload
route; everything else is capped at 1 MiB, so a 100 MiB JSON body can no longer be posted
to `/api/auth/login`. `MAX_UPLOAD_BYTES` makes the cap configurable.

### [CS-012] Rate limit on every mutating route
The write limiter was attached to two of ten routers, so direct messages, invites,
channels and workspaces were unlimited. Authentication and the limiter are now applied
together by `crate::protected`, so a new feature cannot be wired up without one. The
budget follows the action rather than one global number: messages 120/min, reactions
240/min, invites 20/hour, workspaces 5/hour, channels 30/hour.

### [CS-013] Fail closed where it matters
The limiter swallowed Redis errors and allowed the request. That is right for sending a
message and wrong for `/auth/login`, where it was the only thing between an attacker and
unlimited guesses — a Redis outage silently removed brute-force protection. The policy is
now a property of the call site, auth paths return 503 rather than verifying the password,
and `rate_limit_backend_failures_total` makes the outage visible. `429` responses carry
`Retry-After`.

### [CS-014] Bounded WebSocket input
The socket loop had no throughput limit and most arms hit the database, so one client
could saturate the connection pool with `typing.start`. Frames are now drawn from a
per-connection token bucket, repeated typing for the same channel is coalesced instead of
republished, and frame size is capped. No membership caching — a cache in an
authorization path is what CS-005a was.

### [CS-015] Per-IP limit for incoming webhooks
The only unauthenticated mutating endpoint keyed its limit on the token from the URL, so
varying the token bought a fresh bucket per request and each one still cost a database
lookup. It is now bounded per source address before the database is touched. That address
is only taken from `X-Forwarded-For` when the request actually arrived from one of our own
proxies (`TRUSTED_PROXIES`) — previously the header was believed unconditionally, so a
caller could set it themselves and defeat the limit.

## Wave 3 — Authentication hardening ✅ shipped

### [CS-016] One answer for every login failure
An unknown address, a suspended account, an invited-but-unregistered account and a wrong
password each produced a different response — and the unknown-address path returned
without running Argon2 at all, so the instance's address book was recoverable with a
stopwatch. Every failure now returns the same status and body, and every attempt pays for
one verification against a placeholder hash when no real one exists. The real reason still
goes to the log. The login page carries a hint about unused invites that is shown to
everyone, so it tells an invited user what to do without telling anyone else whether an
account exists. Invalid and expired invite tokens are likewise indistinguishable.

### [CS-017] Mail transport defaults
SMTP gained `SMTP_TLS_MODE` (`starttls` / `implicit` / `none`), defaulting to STARTTLS for
remote hosts and plaintext only for a local catcher. Sending credentials in clear to a
remote relay now aborts startup; an open internal relay still works, with a warning.

## Wave 4 — Governance ✅ shipped

### [CS-018] Audit log coverage
The trail was written from three ad-hoc call sites and could not be read at all. There is
now one writer — `audit::record` with a typed `AuditAction` — reached from every
destructive action: message and channel deletion, channel and workspace membership and
role changes, invites, integrations (create, delete, reveal, rotate), file deletion,
workspace create/delete/restore, and suspend/activate/instance-role. `ip_address` is
populated through the same trusted-proxy rules the rate limit uses, so a caller cannot
write a chosen address into the trail. A write that fails logs and returns; the action has
already happened, and a hiccup on the trail must not turn a successful deletion into a 500
the caller will retry.

Reading it: `GET /api/workspaces/:ws_id/audit-log` for workspace admins and
`GET /api/admin/audit-log` for instance admins, both keyset-paginated on `(created_at, id)`
and filterable by action, actor and time. The UI is a panel in the workspace menu and a tab
in the instance admin page.

Login events are deliberately absent — the decision was to record actions that destroy or
grant, not every successful sign-in, which would bury them.

The `audit_log` foreign keys to `workspaces` and `users` are dropped in migration `…18`:
the trail is append-only history, and with the reference in place a hard workspace delete
would either fail on it or take the record of the deletion down with it.

### [CS-019] Scope outgoing webhooks
An outgoing webhook fired on every `message.created` in the workspace, so one hook created
by any workspace admin streamed every private channel to an external URL, invisibly to the
people in them. `config.channel_ids` is now mandatory and validated against the workspace;
delivery matches on it (`config->'channel_ids' ? $2`). Attaching one to a private channel
requires membership *and* moderator rights there — otherwise an admin outside the channel
could read it through a webhook pointed at themselves. The delivered payload is enumerated
rather than filtered: `id`, `channel_id`, `workspace_id`, `user_id`, `content`,
`created_at`, and nothing the message model grows next.

Every channel with an attached webhook shows an "Integration" badge in its header, readable
by every member, not just admins — the point is that people can see it before they type.

**Breaking:** migration `…19` deactivates every existing outgoing webhook. They carry no
record of which channels they were meant to see, and a silent no-op would look like a
working integration that quietly stopped delivering. Re-create them with a scope.

### [CS-020] File moderation and lifecycle
The uploader was the only person who could delete a file, so an admin could not take down a
leaked credential. A workspace admin and the moderators of the channel a file was posted in
can now delete it, and a non-owner deletion is audited with the uploader's id.

Attachments now follow their message: deleting a channel or conversation message deletes
its attachments, and an edit that drops the link to an attachment deletes that attachment.
Both delete the stored object immediately rather than marking a row — an attachment whose
message is gone is unreachable through the UI but still downloadable by storage key, so
leaving it behind meant "deleted" only ever meant "hidden". The rows and keys come back
from a single `DELETE … RETURNING`, because a read followed by a delete can hand the same
key to two concurrent callers.

---

## Wave 5 — Correctness ✅ shipped

### [CS-021] Re-authorize scheduled messages at delivery
The dispatcher inserted the message with no check that the author could still post there.
Authorization had happened when the message was scheduled, possibly days earlier; after
CS-007 made removal actually cut access, this was the one remaining path that wrote on
behalf of a removed user.

`deliver` now runs the same predicates the interactive handlers run —
`authz::require_channel_access` and `authz::require_conversation_participant` — plus the
two states a permission check cannot see: an archived channel and a soft-deleted
workspace. Using the same helpers is the point: a future change to visibility rules
applies to scheduled delivery for free.

Failure is terminal by construction — the claim already marked the row sent, and retrying
a permission the author does not have never succeeds. The reason is a stable slug
(`not_authorized`, `channel_archived`, `workspace_unavailable`, `internal_error`) rather
than a formatted database string, because it reaches the author's client. The author gets
a notification, and the failed row stays in their scheduled list instead of vanishing —
a message that silently evaporates is worse than one that fails loudly.

Removal cancels proactively as well: leaving a channel cancels what was queued for that
channel, leaving a workspace cancels everything queued in it. Delivery-time checking stays
as the backstop; this is so the author is told now rather than at send time, when they may
have forgotten writing it.

Reminders are the same class and got the same treatment: a reminder whose target has lost
access to the channel it names is dropped, not delivered without the link. It would
otherwise leak the channel's existence and, with a message link, a route into a
conversation they can no longer read.

### [CS-022] Scope the client-supplied message id
Conversation `send_message` let the client choose the primary key and used a unique
violation as the idempotency signal — then looked the row up by primary key alone, with no
check that it belonged to this conversation or that the caller could see it. A caller who
supplied an id that already existed elsewhere got that message's full row back.

**Decision: `client_message_id`, not a scoped lookup.** The ticket allowed either. The
scoped lookup closes the hole but leaves the client owning a global primary key, which is
a collision waiting for the day ids become predictable or land in a URL. The server now
generates the id and the sender's key lives in `client_message_id`, unique per
`(conversation_id, client_message_id)` — scoped by construction, so the same client id in
two conversations is not a conflict at all rather than a conflict we have to answer
carefully. It also has to be a v4 UUID: nil and non-random values are refused.

The frontend keeps its optimistic id as the client key and swaps the row for the server's
on success, which is what stops the websocket echo arriving as a second copy.

**The ticket was wrong about the blast radius.** It stated the channel `send_message` path
does not accept a client id, so it was unaffected. It does, with the same
`find_by_id`-after-unique-violation branch — and worse consequences: the caller only has to
be a member of the channel they are posting to in order to be handed a message from a
private channel they cannot read. Both paths now carry `client_message_id`, unique per
`(channel_id, client_message_id)` and `(conversation_id, client_message_id)`.

Reactions were checked in the same pass and needed no change — `UNIQUE (message_id,
user_id, emoji)` was already correctly scoped.

### [CS-023] Close remaining input validation gaps
Reaction emoji, reminder content and channel topic/description reached the database with no
length check, so an over-long value produced a 500 where the answer is 400 — and a 500 on
user-supplied input is a monitoring false positive that trains people to ignore alerts.

The survey covered every `String` field of every request DTO, and **every one of them now
has an explicit validator** rather than relying on the column to complain:

| Field | Rule |
|---|---|
| reaction emoji (HTTP, both paths) | 1–8 chars, no control characters — the rule the WebSocket path already enforced |
| reminder content | 4000, matching messages |
| channel topic | 500 · channel/workspace description | 4000 |
| workspace `icon_url` | same rule as avatars (http(s) or site-relative) |
| user `bio` | 500 · user `timezone` | IANA-shaped, 1–50 |
| hook `name` | 1–100 · hook `description` | 4000 |
| invite `email` on `create_invite` | validated, as it already was on the provisioning path |

Deliberately unvalidated: `LoginRequest.email`/`password` and `ForgotPasswordRequest.email`
are lookups whose whole design is one indistinguishable answer, so an early 400 would be
an oracle. Tokens are verified rather than validated.

`is_unique_violation` moved from a private helper in `conversations/routes.rs` to
`shared_common::errors`, and duplicate reactions now return 409 instead of a raw database
error — the new test found that one: it was a live 500.

---

## Wave 6 — Performance ✅ shipped

### [CS-024] Static message renderer
`RichTextDisplay` called `useEditor` **per message**, so every rendered message mounted a
full TipTap instance — a ProseMirror state, view, plugin stack, schema and contenteditable
subtree — to display text nobody edits. Messages now render from a parsed tree instead;
TipTap stays where it belongs, in the composer and the inline edit form.

**Measured, not asserted** (`MessageContent.bench.tsx`, `npx vitest bench`):

| Loaded messages | Editor per message | Static tree | |
|---|---|---|---|
| 100 | 512 ms | 9.5 ms | **54× faster** |
| 500 | 27.4 s | 45.5 ms | **601× faster** |

The old path degraded superlinearly — five times the messages cost fifty times the mount —
which is why the list fell over rather than merely slowing down.

The parser is `markdown-it` built from the **`zero` preset** and opened up to exactly the
constructs the composer can serialise, rather than the default preset with the rest turned
off: a parser that cannot represent headings, tables, images, raw HTML or reference links
has no surface there to get wrong. The token stream maps to React elements directly — no
`dangerouslySetInnerHTML` anywhere on this path — so the XSS posture holds by construction
instead of by getting a sanitiser's configuration right. The link allowlist (`http`,
`https`, `mailto`, `rel="noopener noreferrer nofollow"`) is ported deliberately, and a
rejected protocol renders as plain text with no anchor at all rather than an anchor with a
defused href.

Two things the ticket got wrong, found by testing against the real serialiser rather than
against the ticket's list:

- **Underline never reaches storage.** tiptap-markdown drops the mark (`"underline" mark is
  only available in html mode`), so there was nothing to port. The stylesheet rule for `u`
  is now dead and left in place only because the composer still offers the button.
- `![alt](url)` degrades to a link, not an image — there is no image node in either the old
  or the new path, so the behaviour is unchanged.

`createDisplayExtensions` and the ProseMirror mention-decoration plugin are deleted. Mention
highlighting is a pure function over text now (`lib/mentionHighlight.ts`), with the same
rules: longest label first, a boundary check on the left so an email address is not a
mention, no overlapping matches, broadcast words styled as self-mentions.

### [CS-025] Virtualize the message list
Channels and conversations now share one windowed list. Both had the same structure and the
same scroll behaviours to get right, and the conversation view had grown its own fourth copy
of the grouping rule — that is now one structural helper both use.

The old list leaned on `flex-col-reverse`, which gives bottom-anchoring for free but cannot
be windowed. Anchoring is explicit instead, and the three behaviours that break in naive
implementations are tests rather than hopes: an older page must not move the viewport, a new
message must stick to the bottom only when the reader is already there, and a new message
while scrolled up must offer a jump instead of yanking the view. The "jump to latest"
affordance the ticket assumed already existed did not, so it is new.

Grouping is pre-computed into a flat row list before the virtualizer sees it: grouping
depends on the *previous* message, which is usually not mounted once the list is windowed.

**Accepted trade-off:** find-in-page and text selection no longer reach messages outside the
window. The decision was to virtualize unconditionally rather than above a threshold, so
there is one code path and one behaviour; "copy link to message" is the practical substitute
and still works.

A message after a deleted one now shows its header again in channels, matching what
conversations already did — a tombstone breaks the visual run either way.

### [CS-026] Unread counts without subqueries
The channel list ran an `EXISTS` subquery per channel, so the cost grew with message volume
rather than channel count, and it could only answer "any", never "how many".
`channel_members` now carries `unread_count`, `mention_count` and `last_read_message_id`,
maintained in the same transaction as the insert — one statement for the whole channel, not
an N+1 on the hottest path in the product.

Mentions are counted separately because a mention badge and an unread badge are different
things in the UI, and deriving one from the other needs exactly the subquery this removes.
Muting deliberately does not touch the counters: it decides whether you are notified, not
whether you have read something, and letting it change the count would make the badge
disagree with the message list. The sidebar shows a number now, capped at `99+`.

The socket carries the delta — `message.new` gained `mentioned_user_ids` as a top-level
field — so the badge moves without a round trip back to the channel list.

A denormalised counter drifts: a half-committed transaction, a manual fix, a restore. A
reconciler in `chat-worker` recomputes recently-active channels every six hours and **logs
the number it corrected**, which turns "my badge is wrong and nobody knows why" from a bug
report into a metric. One test induces drift and asserts it is corrected; another proves the
new counter equals the old subquery over the same data, so the two definitions were shown
equivalent before the subquery was deleted.

### [CS-027] Presence without a keyspace scan
`get_online_users` walked the **entire Redis keyspace** in `COUNT 100` batches, and ran on
every `subscribe` frame — every WebSocket connection. The same Redis holds rate-limit keys,
revocation flags and huddle membership, so the cost grew with traffic that has nothing to do
with presence. After a deploy, 70 users reconnecting meant hundreds of full keyspace scans
in a few seconds.

Presence is now a sorted set per workspace scored by expiry: `ZADD presence:ws:{id}`,
read with one `ZRANGEBYSCORE` bounded by the workspace's member count. Stale entries are
trimmed with `ZREMRANGEBYSCORE` on read, so a node that dies self-heals without a sweeper.
`SCAN` is gone from the realtime crate entirely, along with `scan_keys` and
`get_online_users`, so it cannot come back by accident.

`node_id` is deleted with it. It existed to disambiguate two nodes holding the same user;
with a sorted set the score is the latest heartbeat from any node, which is the semantics
the per-node keys were approximating. The workspace list is resolved once per connection
instead of on every heartbeat, and `workspace.member_removed` drops the user from that
roster immediately rather than leaving a ghost until the TTL expires.
`realtime_presence_query_duration_seconds` is exported so the improvement is visible and a
regression is not silent.

---

## Wave 7 — Reliability ✅ shipped

### [CS-028] Durable realtime delivery
Events fanned out over pub/sub, which has no backlog: a client that was disconnected when
an event was published never received it. Nothing was permanently lost — the database is
the source of truth and reconnect refetched open views — but delivery over the socket was
at-most-once, and a view that was not open was not refetched, so unread state could sit
stale until something else triggered a fetch.

Durable events now go to a Redis Stream per workspace, `stream:ws:{id}`, capped at 10k
entries and trimmed to an hour by a worker task. Every frame carries the position it
occupies; the client remembers the newest position it has processed and sends it back on
`subscribe`, and the gateway replays the gap with `XRANGE`. Past the window — a position
older than the log, or more than 1000 events behind — it answers `sync.refetch_required`
and the client falls back to the refetch it already had.

**Which events are durable, and which deliberately are not.** Messages, reactions,
conversations and workspace membership go to the log. Typing, presence and WebRTC
signalling stay on pub/sub: replaying a typing indicator from five minutes ago is not
recovery, and a late ICE candidate is worse than none. Keeping two transports is the point
rather than an omission — each carries the traffic it suits.

**A deviation from the ticket, stated rather than buried.** It called for the gateway to
read the live tail from the stream with `XREAD BLOCK` and join it to the replay. The stream
is the log here and pub/sub remains the live tail. The seam between "replay the gap" and
"join the tail" is the part of that design most likely to drop or duplicate an event, and
it has to be right per connection; with the log written alongside the live path, the replay
simply overlaps the tail and the client discards what it has already applied — which it has
to do anyway, because delivery is at-least-once by design. The cost is one extra Redis
write per durable event.

**The client discards what it has already applied.** At-least-once delivery is only safe
if duplicates are actually dropped, so `wsQuerySync` was audited handler by handler. Most
reconcile by id and would not have noticed a repeat — but two **increment**: a thread's
`reply_count` and the unread badge. Both would have double-counted at the seam where the
replay overlaps the live tail. The suppression sits in `dispatch`, where an event at or
behind the position already processed is dropped once, rather than in every handler that
would otherwise have to defend itself.

**Replay uses the live path's visibility rules, not its own.** `handle_event_for` takes an
`Audience` — everyone, or one connection — and every predicate below it is unchanged. This
is the part where a naive implementation leaks a private channel into somebody's backlog,
so there is a test that puts a message the client cannot see in the middle of the gap and
asserts it does not come out.

**Two ordering bugs found by the end-to-end test**, both worth recording because neither
shows up in a unit test:

- A client that had never received an event had no position to resume from, so it silently
  fell back to at-most-once. The gateway now hands out the current tail at subscribe time.
- The client re-subscribed *before* re-declaring its channels on reconnect, so the replay
  ran against an empty subscription set and correctly delivered nothing. Channel joins now
  go first.

**Backpressure now says why.** A slow client is still dropped, but with a close frame
(`4003`) instead of in silence, so it reconnects a second later and replays from its
position rather than waiting up to a heartbeat and then refetching everything.

**Consumer groups for the worker.** The notification and hook consumers read the same
streams through `XREADGROUP` with acknowledgement, which removes the single-replica
constraint CS-004 accepted as a temporary answer — that is the payoff that makes the
transport change worth doing. Delivery becomes at-least-once, so a redelivery after a
worker dies mid-dispatch could call somebody's webhook twice; the (hook, event) pair is
claimed before the request goes out and migration `…22` is the unique index that makes the
claim mean something. Acknowledgement is structured so it cannot be skipped: the per-event
work sits in an async block, where `continue` does not compile.

Groups are created from the start of a stream rather than its tail. Creating at the tail
looks tidier but silently skips everything published between a stream appearing and the
worker noticing it.

---

## Wave 8 — Compliance ✅ shipped

### [CS-029] Message edit history
`update_message` mutated in place, so an edited message could only say *that* it changed.
Editing now writes the pre-image to `message_edits` (channels) or
`conversation_message_edits` (DMs) inside the same transaction as the update, capped at the
50 most recent versions per message.

Two tables of the same shape rather than one with two nullable foreign keys: a nullable
pair is a constraint you have to remember to write in every query, and the DM side has
different visibility rules anyway. The author sees their own history; a workspace admin sees
anyone's and **that read is itself audited** — history is the record of what somebody tried
to take back, and reading it silently is the thing the audit trail exists to prevent.

### [CS-030] Retention and cleanup
`retention_policies` is per workspace, and `NULL` means keep forever for messages and files
— an empty policy row is not a deletion order. Only an owner may change one, and the change
is audited with before and after.

**What runs unconditionally**, because it is cleanup rather than policy: expired refresh
tokens, consumed reset tokens, expired invites and `hook_executions` older than 30 days.
Nothing there is anybody's data. `audit_days` defaults to 730 against `notification_days`'s
90 — the trail has to outlive the thing it describes.

Purging is batched at 500 rows so a first run on a large instance does not hold a
transaction open for minutes, and files delete the object before the row: the reverse
orphans bytes in the bucket with nothing left pointing at them. `RETENTION_DRY_RUN` reports
what would go without deleting it — deletion is irreversible and the first run is where a
misread policy shows up.

### [CS-031] Export and erasure
Workspace export is owner-only, user export is self-or-instance-admin, and both produce a
tar of JSONL plus a manifest. Written by hand rather than by pulling in a tar crate: the
format is a header and 512-byte blocks, and the dependency would have been more surface than
code.

A workspace export **declares every file it references** even when the download is not
included, so "0 conversations" is a statement about the data rather than an artifact of the
exporter. The download link is a single-use token with an expiry, not a path — an export is
the entire workspace in one file, and a URL that keeps working is a permanent leak.

Erasure anonymizes by default and hard-deletes only when asked. Deleting a user's rows
outright takes their messages out of everybody else's threads, which is a different decision
from "this person is gone" and not one an API should make silently.

### [CS-032] SSO (OIDC) and TOTP
**The ticket named a `user_identities` table that does not exist** — the schema has
`oauth_accounts`, which is what the linkage uses; it gained an `email` column. Endpoints come
from the provider's discovery document, so Google, Entra and Okta work from the same three
settings rather than a per-provider branch. PKCE throughout; the verifier lives in Redis
under an opaque handle and the cookie only names it.

Three refusals worth stating: an **unverified** email is never linked (anyone who can make
their provider assert somebody else's address would otherwise inherit that account);
provisioning defaults to **invite-only**, because SSO changes how you prove who you are, not
who is allowed in; and an SSO account's password is nulled, with the instance admin as the
deliberate exception — a break-glass local admin has to survive a provider outage.

**TOTP replay was a real gap in the ticket.** Checking the six digits alone accepts the same
code for its full validity, which is exactly long enough for somebody reading over a
shoulder. `user_totp.last_used_step` is claimed atomically, so a code works once — and the
claimed step is the one the *code* belongs to rather than the one the request arrived in,
because a step either side is allowed for clock drift and claiming the request's step would
hand the same digits back to a replay as soon as the clock ticked over. Secrets are
encrypted with a key derived from the instance's JWT secret — a database dump full of TOTP
secrets is the same failure as one full of passwords. Recovery codes are hashed like
passwords and shown once. `REQUIRE_ADMIN_TOTP` makes the factor mandatory for instance
admins and defaults to **off**: turning it on locks out any admin who has not enrolled.

The flow is tested end to end against a real provider — `mock-oauth2-server` in
docker-compose. The redirect, the cookie and the code exchange are exactly where SSO
integrations break, and none of that is exercised by stubbing the token endpoint in-process.

### [CS-033] SCIM deprovisioning
`/api/scim/v2/Users` behind its own bearer token, outside `auth_middleware` entirely: the
caller is a machine, not a session. Tokens are revealed once, rotatable, and stored as a
digest.

Deactivation is the composed operation the ticket asked for and nothing new: suspend,
`sessions::revoke(All)`, then membership removal through the CS-007 path so `channel_members`
cascades and live subscriptions drop. Doing only the first leaves somebody connected; doing
only the first two leaves their private-channel access waiting for the next reactivation.

`DELETE` is deactivation. An identity provider retrying a delete must not be able to take a
workspace's history with it — erasure is CS-031's job and stays an administrator's choice.
**Reactivation restores the account and no memberships**, which is not an omission: CS-007
made removal destructive precisely so that coming back needs a fresh invite.

Both PATCH shapes are read — `{path: "active", value: false}` and Entra's pathless
`{value: {"active": false}}` — because supporting one of them means deprovisioning silently
does nothing for half the market. Audit entries for machine callers carry no `user_id`;
borrowing one would name somebody who did not do it.

---

## Wave 9 — Product parity (partly shipped)

Six of seven shipped. `CS-037` is still ahead and keeps its ticket; `CS-038` moved to Wave
11 and shipped there, with Web Push behind it.

### [CS-034] Search language and DM search ✅ shipped
`content_search` was `GENERATED ALWAYS AS (to_tsvector('english', content)) STORED`, so the
language was a schema decision. For a team writing Serbian that is wrong in both directions:
English stemming mangles the words, and `četvrtak` and `cetvrtak` were different tokens.

The stored vector is now `simple` over `unaccent`, which does no stemming and no stop-word
removal — never actively wrong for a mixed-language instance, unlike a language guess. A
trigram index over the same normalized expression answers the half `to_tsvector` cannot:
substrings and near misses, which is what people actually type into a chat search. Both
signals rank in one expression, so a fuzzy hit always sits below every exact one.

**`SEARCH_TEXT_CONFIG` from the ticket is deliberately absent.** A setting that has to agree
with the contents of a stored column is a setting that will eventually disagree with it.
Instead there is a SQL function, `search_text_config()`, called both by the trigger that
writes the vector and by the query that reads it — they cannot drift. Changing the language
is a migration that replaces the function and rebuilds, which is exactly what the ticket
asked the behaviour to be.

**The migration never rewrites the table.** Replacing a generated column takes ACCESS
EXCLUSIVE for the whole rewrite, which on a large instance is minutes of downtime. Instead:
a nullable column (a catalog change), a trigger, and `CREATE INDEX CONCURRENTLY`. Each
concurrent build is alone in its own migration file because Postgres wraps a multi-statement
string in an implicit transaction and refuses to build concurrently inside one — `--
no-transaction` alone is not enough.

The backfill is not in a migration either: a migration runs as one transaction, so a loop
inside it cannot commit between batches, and a single `UPDATE` over every row would hold its
locks and its snapshot for the whole run. The worker does it in committed batches. While it
runs, old messages are still found through the trigram index, so search degrades to
substring matching rather than going blank.

DMs are searchable for the first time, scoped by participation. Channels and conversations
come back as two lists rather than one merged list — different resources, different
visibility rules, and the guest rule from CS-010 applies to only one of them.

### [CS-035] Web Push ✅ shipped
**The ticket said to add handlers to the existing service worker. There was no service
worker** — the manifest and icons were there, nothing else. `public/sw.js` is new, and it
does push and `notificationclick` and nothing else: no fetch handler, no caching, because an
app shell served from a cache is an app running a version the server has already replaced.

nginx was serving every `.js` with `Cache-Control: immutable` for a year, which would have
made a fix to the worker something nobody receives. It now has its own `no-cache` location.

Sending happens in the worker, on the same path that writes the notification row, and is
suppressed three ways: a muted channel, do-not-disturb, and — the one that matters for
whether people keep notifications on — a live socket for that workspace. Somebody looking at
the message does not need it on their phone as well. Payloads carry a truncated preview
rather than the message: encrypted or not, it passes through a third-party push service.
`410 Gone` is the only reliable signal a subscription is dead, so that is what prunes it.

Delivery is tested against a real HTTP server that records what reached it, rather than
against a mock of our own sender.

### [CS-039] Custom emoji, user groups, bots and slash commands ✅ shipped
Four independent gaps, shipped in the order the ticket set out.

**Bot identity.** Incoming webhook messages appeared as sent by the admin who created the
hook. They now carry the hook's own name and icon. **The ticket implies a bot `users` row;
this uses `messages.metadata`** — a bot account would either have to join every workspace
member list to render, or fail to resolve and show as nobody, and the column exists for
exactly this. `user_id` still points at the creator, which keeps the foreign key and the
audit trail honest. Slack-compatible `username` and `icon_url` overrides come along free.

**Custom emoji.** Per workspace, because a shortcode is shared vocabulary: two workspaces on
one instance can each have their own `:shipit:`. Names that would shadow a standard shortcode
are refused at upload — the renderer resolves the standard set first, so such an emoji would
upload cleanly and then never appear. Size and type limits are enforced because an emoji is
not a file share.

**User groups.** `@backend` resolves to its members, and the fan-out is the intersection of
the group and the channel. Notifying a member who is not in the channel would tell them a
private channel exists and hand them a preview of a message they cannot open. A group mention
carries `group:<uuid>` inside the existing `@[label](target)` form, so the user-mention parser
needed no changes at all. The handle is not editable after creation: messages carry the id
but people read the handle, and renaming would silently rewrite the record of who was asked.

**Slash commands.** Synchronous, through the same SSRF-validated, HMAC-signed transport the
outgoing hooks use, with a three-second timeout and **no retries** — unlike an event, a
command has somebody waiting for it, and a second attempt would do whatever it does twice.
Registered commands are scoped to channels exactly as outgoing hooks are, for the same
reason: invoking one sends what somebody typed to a third-party URL.

**The new realtime delivery mode the ticket called for was not needed.** Synchronous dispatch
means the ephemeral answer comes back in the same HTTP response; nothing is persisted and
nothing new had to be added to the gateway. An unknown command is a 404 and the client sends
what was typed as an ordinary message, so a typo is visible instead of disappearing into an
error.

Built-ins are `/dnd`, `/topic`, `/invite`, `/shrug` and `/remind`, through the same registry.
**`/away` is not shipped**: presence here is derived from whether the gateway holds a socket
(CS-027), so there is no flag for a command to set. What people want from `/away` — saying
what they are doing — is a custom status, which is set on the profile and is not presence.

**A new operator setting, `WEBHOOK_ALLOW_PRIVATE_TARGETS`, default off.** Outbound calls
refuse private, loopback and link-local addresses so that a workspace admin cannot point one
at a cloud metadata endpoint. A self-hosted instance whose CI is on the same private network
has nowhere else to point it, so the operator — not the admin — can allow it, with the cost
stated where it is documented.

### [CS-040] The small Slack gaps ✅ shipped
Six things a team notices in the first week, closed together because each is small and they
share the same surfaces: **threads inside DMs**, **saved items**, **channel bookmarks**,
**message forwarding**, **a status you set yourself**, and **reminders with a panel and
`/remind`**. They came out of [#33](https://github.com/petar-basic/chat-systems/issues/33),
where answering honestly meant writing down what was missing — and the list was short enough
to build instead of document.

**Threads in DMs reuse the channel rule, not a new one.** `thread_parent_id` on
`conversation_messages`, one level deep, and the feed index became partial on
`thread_parent_id IS NULL` so a reply cannot be paged into the conversation. The realtime
handler had to learn the same distinction: without it a reply arrived in the feed *and* the
thread, which is the one place it would have been visibly wrong.

**Forwarding needed no server at all.** A forward is an ordinary message quoting another one.
Adding a table and an id would have bought a "forwarded from" chip and a second delete path
to get wrong.

**`/remind` finally uses the `timezone` column**, which had been stored since the first
migration and read by nothing. `at 15:00` means 15:00 where the person is; Postgres already
ships the IANA database, so no new dependency. A time already past means tomorrow.

**A custom status is not presence.** Presence stays derived from whether the gateway holds a
socket, so `/away` is still not shipped; the status is the manual thing, and an expired one
stops being returned by every read path rather than waiting for a cleanup job.

### [CS-036] Slack import ✅ shipped
A `chat-import` binary rather than an endpoint: an import is long, restartable and
supervised, and nobody is waiting on the response.

**Two passes, because threads are what break single-pass importers.** Users, channels and
memberships first; messages second, so `thread_ts` resolves against a row that exists. A
reply whose parent is missing from the export stays in the channel and says so in the report,
rather than disappearing along with the deleted parent.

**Matching is by email and nothing else.** A Slack handle is not an identity — the same one
belongs to different people in different workspaces, and matching on it would attribute
somebody's history to a stranger. An unmatched address becomes an account with no password,
so the history has an owner who can claim it through the invite flow and nobody else can.

**Idempotency is written down, not remembered.** `messages.slack_ts` and the two mapping
tables are what make a re-run a no-op and an interrupted run resumable. A 200k-message import
*will* be interrupted; that has to be survivable rather than a reason to start over.

**`--dry-run` writes nothing at all**, including the run record, and reports what a real run
would do — counts and the list of what will not convert cleanly.

---

## Wave 11 — Guest containment, operational readiness and mobile ✅ shipped

Written out of the adoption review of 2026-08-14 — could a thirty-five person company with
guest users, guest channels and locked channels move off Slack onto this? — and shipped in
the order that review put them. `CS-047` was deliberately left out: it measures what this
wave changes, so it runs after it.

### [CS-041] Scope the member directory
`list_members` required only workspace membership and returned every member's email, so a
guest invited into one channel received the company's staff directory with addresses. Every
other guest rule was already tight; this was the door still open.

A guest now sees the people they share a channel with, and no addresses at all — not even
for those people. A display name and an avatar are what the UI needs to render a message;
an address is what somebody outside the company needs to phish it. The redaction lives in
the repo query rather than in the handler, because a projection a caller has to remember to
apply is one the next caller forgets.

### [CS-042] Restrict who a guest may DM
`create_conversation` checked workspace membership and nothing else, so a guest who already
knew a user id could open a private channel to anyone. The same predicate CS-041
introduced — "do these two share a channel" — now guards creating one, asked once for
reading and once for writing.

An unknown id and an unreachable member return the same refusal, byte for byte. Three
different answers would have rebuilt the directory CS-041 had just closed. Conversations
that already exist keep working: the rule is on creating one.

### [CS-043] Announcement channels
There was no way to make a channel read-only. `channels.settings` had been carried by the
schema since the first migration and **no route had ever read or written it**.

`post_policy` is `everyone` or `moderators`, enforced by `require_channel_post` in `authz`
rather than in each handler — the writers are the part that gets missed, and there are four
of them in four different files: the composer, thread replies, scheduled sends and slash
commands that answer `in_channel`. A scheduled message written before the channel was locked
is refused at delivery, because CS-021 already re-authorizes at the moment of the effect.

Reading and reacting are untouched: a reaction is not a post. An incoming webhook scoped to
the channel still posts, because a release feed is exactly what such a channel is for, and
the hook's own scoping from CS-019 is what decides it. A command whose answer cannot be
posted degrades to an ephemeral answer instead of an error for work it already did.

### [CS-044] Revocation no longer fails open
A Redis error during the revocation lookup was treated as "not revoked". With the access
token defaulting to an hour, that meant suspending somebody or deprovisioning them through
SCIM quietly did nothing for up to an hour whenever Redis was unavailable — and nothing
alerted on it, which was the worse half. CS-033's whole promise runs through this call.

The lookup now has three answers rather than two. A store that will not respond within
250ms gets one retry; after that the request is refused with a `503` rather than a `401`,
because a client should retry in a second, not throw the session away and send somebody to a
login form over a cache blink. The same fix landed in the realtime gateway, where the thing
being granted is a socket that stays open rather than one request.

The default access token is now 15 minutes, and `auth_revocation_lookup_failures_total`
is exposed so an operator can see revocation failing instead of finding out later.

### [CS-045] Email a mention that reached nobody
Email had two uses in this product — invitations and password resets — and no third.
Somebody mentioned while offline, who had never granted push permission, found out when they
next opened the app.

The worker now queues a digest when nothing else could have reached them: no live socket,
no push subscription, not muted, not in do-not-disturb. Five minutes later it sends one
email per person per workspace, and coming online inside that window cancels it — the badge
is already waiting for them, so the email would be describing what they can see. The queue
is a table rather than Redis, because a worker restart inside the window would otherwise
drop the only notification they were going to get.

The email carries who, where and a link, and no message text: mail sits in an inbox on
somebody else's server indefinitely, and is the least private transport this product
touches. Off entirely when SMTP is unconfigured, exactly as Web Push is off without VAPID
keys.

### [CS-046] Huddle and call consumers onto consumer groups
CS-028 moved the notification and hook consumers onto `XREADGROUP`; the huddle and call
consumers stayed on plain pub/sub, which delivers to every subscriber. That kept
`chat-worker` at one replica — a single point of failure for call ringing, which fails in
the quietest possible way: everything else keeps working.

Huddle membership is history — it is written to a table and read back as a call log — so it
is now durable and read through a consumer group with acknowledgement. The ring stays
ephemeral, because a call announced two minutes late is worse than one not announced, and
instead the notification is claimed by `(huddle_id, to_user_id)` before it is written, the
way CS-028 claims `(hook_id, event_id)`.

Worth stating plainly: `record_join` was already an upsert and `end_session` already only
succeeded once, so those two were no-ops on a redelivery rather than bugs. The ring was the
one place a second replica produced a second effect.

**Revisited 2026-09-02: the ring goes on the stream after all.** Keeping it on pub/sub
protected against a late ring but left the more common failure open — a worker restarting
at the moment of the call rang nobody, ever. The ring is now a durable event read through
the notification consumer's group; the "late ring" concern is handled where it belongs, by
dropping any ring older than sixty seconds at delivery, and the replay path skips rings so
a reconnecting client is never rung for a call that ended. `huddle_ring_claims` is dropped;
a unique index on the notification row absorbs a redelivery. `chat-worker` runs two
replicas in production.

### [CS-038] Mobile client — the responsive PWA
**Decided 2026-08-13: Option A.** Web Push shipped in Wave 9, which was the half that made
an installed PWA worth having on a phone.

The inventory came first, as the ticket demanded, and it showed the drawer and the
right-hand panels were already responsive while the modals, the composer and the shell were
not. What that inventory turned into:

- **The viewport tag was doing half its job.** `viewport-fit=cover` is what makes
  `env(safe-area-inset-*)` non-zero, and `interactive-widget=resizes-content` is what makes
  the virtual keyboard shrink the viewport instead of scrolling the composer out from under
  the person typing.
- **The editor was 14px.** iOS Safari zooms the page whenever a focused editable is under
  16px, so tapping the composer scaled the whole app up and left people pinching back out.
- **Modals were trapped inside the navigation drawer.** The drawer animates with
  `translate-x`, and a transformed ancestor becomes the containing block for
  `position: fixed` — so a dialog opened from the sidebar was laid out inside its 304px
  instead of over the screen. Found by the new mobile spec, fixed by rendering the shared
  `Modal` through a portal. One change, eight callers.
- Modals are now sheets that reach the bottom edge below `sm`, and centred dialogs above it.

A `mobile` Playwright project runs the core journey at a phone width in CI, and
`docs/manual-qa.md` gained the list of things emulation cannot check — the keyboard, safe
areas on a real notch, the back gesture, background/foreground, and push to a closed app.

---

## Wave 12 — Architecture follow-ups ✅ shipped

Not a ticketed wave: a review of the whole codebase on 2026-09-02, once every feature was in,
asking where the code had grown a hand-rolled solution that a library or a different shape
would do better. Seven items, done as one branch, merged 2026-09-03.

### Durable events end to end
`XAUTOCLAIM` recovers a stream entry a crashed worker was holding; the huddle ring moved from
pub/sub onto the workspace stream (migration 42, `huddle_ring_claims` dropped); and every
durable event is now staged in `event_outbox` inside the transaction that writes its row,
appended to the stream after commit, and relayed by the worker if the fast path died in
between (migration 44). The gateway's typing and conversation fan-out lost their per-socket
database checks in favour of the subscriptions it already holds.

### The contract is generated
`utoipa` on every handler, `/api/openapi.json`, `openapi-typescript` for the client types and
`openapi-fetch` behind `ApiClient.typed(...)` — the untyped `get/post` methods are gone. The
WebSocket frames are one `ServerFrame` enum with `ts-rs` generating the frontend union, and
eight frame handlers that nothing ever emitted went with it. Two real bugs surfaced: `@here`
reached nobody (presence was scanned under a key layout the gateway no longer wrote), and
fourteen handler names collided across features so the generated TypeScript mapped paths to
the wrong operation.

### Libraries for the boring parts
`object_store` replaced the file storage abstraction and the AWS SDK; `garde` validates
request DTOs on the field; `askama` renders the invite email; `outbound_emails` (migration 43)
queues every email for the worker to deliver with retries; `ipnet` parses trusted proxies
once at startup; `backon` supervises restarts. Every query became a compile-time-checked
`sqlx` macro with the cache committed, closing CS-005 as a single pass.

### One message model
Migration 45 folded conversations into channels of type `dm`/`group_dm`, ids preserved.
Conversation messages, reactions, edits, attachments, saved and scheduled rows moved onto the
channel tables; the parallel routes, frames, repo and frontend view were deleted and the two
thread rules the DM path had (same channel, one level deep) moved onto the channel path.
Retention policies now reach direct messages.

### Files that had become too large to read
`auth/service.rs` split by concern, `ChannelSidebar.tsx` into eight components and
`useWorkspaceController` into four hooks; one shared test `AppConfig` instead of three copies.

### [CS-047] Prove it at import scale ✅ shipped
The largest dataset the system had run against was about 2,200 messages. A generator now
writes a synthetic Slack export of 500,000 messages (`generate-slack-export.py`, seeded, 22
seconds), the real importer loads it, and `measure-scale.py` times search, history and the
unread counters as a signed-in member. The numbers are in RUNBOOK; the ones that matter:

- **The importer is not the bottleneck.** 500,000 messages in 6 min 50 s, and a second import
  running alongside live searches costs them 15–25% and nothing else. No maintenance window.
- **History and unread counters do not notice the size.** 20 ms and 3 ms.
- **The backfill is fine** at 600,000 rows: 69 s, a third of it its own pauses.
- **Search is not.** A common word takes 1.6 s, and on a restored copy of the same data the
  planner chose a per-channel loop that took up to 13 s. That became CS-048 rather than a
  speculative rewrite here.

**The restore drill found that backups did not restore.** The search functions named
`unaccent` without a schema; `pg_dump` restores with an empty `search_path`, so recreating the
trigram index failed — and the documented command had no `ON_ERROR_STOP`, so it reported one
error, kept going, and left every substring search as a sequential scan on a database whose
row counts all matched. Migration 46 schema-qualifies the function bodies (not `SET
search_path`, which would stop them inlining), the runbook restores with `ON_ERROR_STOP` and
analyzes afterwards, and the upgrade note says what to do with a dump taken before the fix.
After it: 600,000 messages dumped in 15 s and restored in 18 s, counts and indexes identical.

**Docker's 64 MB `/dev/shm` was too small for Postgres.** A parallel `VACUUM` on the messages
table failed with `could not resize shared memory segment`; parallel search scans draw on the
same memory. Postgres now gets `shm_size: 256mb` in both compose files.

---

## Wave 13 — What the scale measurement found ✅ shipped

### [CS-048] Search that holds up at 500,000 messages
CS-047 measured search at 1.6 s for a common word and 2–13 s on a restored copy of the same
data, with three causes visible in `EXPLAIN ANALYZE`. Each got its own change in
`MessageRepo::search`:

- **Every search is planned for its own term.** sqlx keeps the statement prepared, and after
  five calls Postgres may switch to a generic plan that cannot see the term; on the restored
  database that plan looped over all 195 visible channels and scanned both indexes for each.
  The query now runs in a transaction that sets `plan_cache_mode = force_custom_plan` locally
  — `set_config(…, true)` in a checked macro rather than `.persistent(false)`, which the
  macros' return type does not offer.
- **Only the newest 1,000 exact matches are ranked.** A word in 334,000 messages no longer
  sorts all of them, spilling to disk, to return twenty. Chat search wants recent results,
  and page 51 of a common word is not a request anyone makes.
- **Fuzzy matching runs only when exact matching runs short.** The trigram branch was OR-ed
  into every search, so a rare word paid for 43,000 trigram candidates after its 370 exact
  hits had already filled the page. It now runs when the exact matches number fewer than
  the page reaches, takes the newest 1,000 candidates, and ranks them below every exact
  match, as before.

| Search, p95 | Before | After |
|---|---|---|
| a word in 21,000 messages | 190 ms | 24 ms |
| a word in 370 messages | 470 ms | 7 ms |
| a substring | 480 ms | 158 ms |
| a word in 334,000 messages | 1.7 s | 13 ms |
| the same, on a restored and analyzed database | 2.0–13.2 s | 6–147 ms |

What it does not fix: a database with **no statistics at all** still plans badly — up to 3 s
for a common word in the minute between a restore and autovacuum's first `ANALYZE`. The
restore procedure now ends with `vacuumdb --analyze-only`, which closes that window.

---

## Wave 14 — What a team from Slack misses on day one ✅ shipped

### [CS-049] Link previews ✅ shipped
A link now arrives with a card. The worker's `unfurl` consumer reads `message.created` and
`message.updated`, takes the first three links outside code, and fetches each one; the
result goes into `metadata.unfurls` and out as `message.updated`, so the client needed no
new event — only the cache patch for that event, which had been copying content and nothing
else.

- **The fetch connects to the address it checked.** `hooks::ssrf::resolve_outbound` returns
  the resolved addresses and reqwest is pinned to them, so a DNS answer cannot turn private
  between the check and the connection; redirects are followed by hand, each hop checked
  again. Strict mode always: an operator who allows webhooks onto their private network has
  not thereby let every member point the server at it.
- **Idempotent without a claims table.** `metadata.unfurls_source` hashes the link list, and
  the write only happens while the stored source differs and the content is still what was
  read. A redelivered event, the consumer's own `message.updated`, and an edit that keeps
  its links all do nothing; an edit racing a fetch loses the fetch, not the edit.
- **No HTML parser dependency.** A preview needs the `<meta>` tags and `<title>` of the
  head; a small tokenizer that understands quoting and entities does that without pulling
  html5ever into the build.
- **People can say no.** The author removes a message's previews (`DELETE
  /messages/:id/unfurls`, sticky across edits); a workspace admin turns them off.

Not done as the ticket proposed: the end-to-end test that unfurls a page on the stack
itself, because a preview never fetches a private address and CI has no public page to
point at. The fetcher is tested against a local server through its private-address switch
instead, and the refusal of that same server in strict mode is a test of its own.

---

### [CS-050] Mark as unread ✅ shipped
`POST /channels/:id/unread` moves the member's read position to just before the chosen
message and recomputes both counters from the same rule the unread reconciler uses —
undeleted messages by somebody else, at or after the boundary — so the badge it produces is
the one the reconciler would converge on anyway. Mentions are recomputed from the mention
notifications on messages past the boundary; a muted channel never stored those, so marking
one unread brings back its count but not a mention badge. On a 63,000-message channel the
call takes about 30 ms, and 1.7 s cold when the boundary is the very first message.

**The ticket assumed a frame the read path did not have.** Reading a channel never told the
reader's other tabs anything, so the "existing" read frame it meant to reuse did not exist.
`channel.read_state` is new: published by both `/read` and `/unread`, sent by the gateway
only to that user's connections, ephemeral like typing (a missed one is corrected by the
next unread-count fetch). Reading a channel on a phone now clears its badge on the laptop.

The open channel did not need the auto-read suppression the ticket planned: the client only
marks a channel read when you enter it, so a channel marked unread while open stays unread
until you leave and come back. *Mark unread* is in the message menu, the mobile action
sheet, and on Alt+click.

---

### [CS-051] All unreads ✅ shipped
Catching up no longer means clicking through every bold channel. `GET
/workspaces/:id/unreads` reads the CS-026 counters for the channels with anything unread —
muted last, then newest activity first — and fetches each one's newest 20 unread messages
in a single `LATERAL` query rather than one per channel. Guests need no rule of their own:
counters exist only for channel memberships. At 500,000 messages, a member with about 200
unread channels gets the first page in 8 ms at p95; `measure-scale.py` now carries the
scenario.

The view is a route (`/app/:workspace/unreads`), so it survives a reload and the back
button; the routing hook learned not to redirect it to #general. Opening the view marks
nothing read — the per-channel button and Esc on a focused group do, through the ordinary
read endpoint, so the badge clears on every device by way of CS-050's `channel.read_state`.
New messages and read changes refresh the view while it is open.

---

### [CS-052] Custom sidebar sections ✅ shipped
Forty channels can be grouped the way people think about them. A section is a row in
`sidebar_sections` (migration 47), owned by one person in one workspace; a channel's place is
a nullable `section_id` on that person's `channel_members` row, so the layout costs nothing
for anybody who never makes a section, leaving a channel forgets where it was, and deleting a
section sends its channels back to *Channels* by `ON DELETE SET NULL` rather than by code.
Names are unique per person ignoring case.

The collapsed state of the built-in sections moved to the server too
(`sidebar_collapsed_builtins`), so the layout follows the person to another device;
`localStorage` is only the first paint before the layout arrives.

Channels move by drag and drop between sections or by *Move to…* on the row, which is the
keyboard and touch path to the same thing; sections reorder with *Move up* / *Move down* from
their menu rather than by dragging, for the same reason. Every change is optimistic and rolls
back to the server's copy if it fails.

Wave 14 is done with this ticket.

---

## Wave 15 — Links people actually paste at work ✅ shipped

### [CS-053] Rich previews from connected apps (Jira, GitHub, Google Drive) ✅ shipped
The links a team pastes most sit behind a login, so CS-049's anonymous OpenGraph fetch can
say nothing about them. A Jira link now becomes a card built from Jira's API: issue type and
key, summary, status (coloured by Jira's status category), priority, assignee, *Open in Jira*
and the time it was fetched.

**Whose permission is the design.** The card is fetched with the connected account of the
person who posted the link, never with a workspace-wide token; everyone in the channel sees
what the poster could already see and chose to share. A poster who has not connected gets a
private prompt under their message instead of a card, and connecting refreshes that message.

**Setup is the admin's two minutes, not a deployment.** A self-hosted instance cannot ship
OAuth credentials, because Atlassian binds them to the redirect URL, so *Apps* shows exactly
what to paste into Atlassian's console — callback URL, scopes, the steps — and takes the
client ID and secret back. Connecting your own account is the test.

The framework is provider-shaped so GitHub and Google Drive add a matcher, a fetch and a
mapping to the same card: `workspace_apps` and `app_connections` (migration 48) with the
client secret and tokens sealed like TOTP secrets (`sealed.rs`, its own key purpose), OAuth
2.0 with PKCE whose state lives in Redis for ten minutes and is readable once, tokens
refreshed when they are about to expire, connections deleted when a member leaves the
workspace (a foreign key on the membership), is suspended or is erased, and every setup and
connection in the audit log. The client renders every provider's card with one component.

**GitHub** came second, on the same framework with no frontend card code. It is a GitHub
App, not an OAuth App: an OAuth App's only scope for private code is `repo`, which can also
write, while a GitHub App is read-only and limited to the repositories it is installed on.
Public repositories need no setup at all — the card comes from the anonymous API, cached for
ten minutes per URL because that limit is 60 requests an hour per server and the answer is the
same for everyone. A private link falls through to the poster's connection, then to a
*Connect* prompt. Checked against the real API: a `/pull/N` that GitHub serves for an issue
gets the issue card, and an `/issues/N` that is a pull request gets the pull request card.

**Google Drive** came last. It asks for `drive.metadata.readonly` and nothing else — the
card shows a file's type, owner and last change, and the instance can never read what is in
a document. Even the account name comes from Drive's `about` endpoint rather than adding
`openid` and `email` scopes for it. Google has no anonymous API, so every Drive card is the
poster's; Google's token endpoint returns no new refresh token on refresh, which the
token store already allowed for by keeping the old one. RUNBOOK says to make the consent
screen *Internal* where a Workspace organization can: no Google review, and none of the
seven-day expiry an unverified external app's connections get.

---

## Wave 16 — The rest of what a team pastes ✅ shipped

### [CS-054] Slack-grade app previews, Figma and Confluence ✅ shipped
Put next to Slack, CS-053's cards were missing the small things a member notices: the
*Connect* prompt had no way to say *never*, cards had no picture, *Apps* was a list of forms,
a video link was a still image — and a design-and-docs team's two most pasted services were
not covered. What stays different is the admin's one-time setup per service: Slack's apps
are hosted by their vendors, and a self-hosted instance cannot ship OAuth credentials.
Removing that step would mean a broker that every customer's tokens pass through.

**The prompt** offers *Connect*, *Not now* and *Never ask me again*, as Slack's does. The
last is a row per member and app (`app_prompt_optouts`, keyed on the membership); the
unfurl service turns that poster's prompt into an ordinary OpenGraph preview, and
connecting clears it. **Cards** show `image_url` and drop it if it fails to load — provider
thumbnails are signed and expire, and a snapshot does not justify copying them into our
storage. **Apps** shows each app's icon (copied from simple-icons rather than adding a 5 MB
package for eight paths), a line on what it previews and the member's state.

**Video** came before the new apps because it needs none. YouTube, Vimeo and Loom are
described by their oEmbed endpoints — fixed hosts, so the SSRF guard's resolution path is not
involved, and no YouTube consent page — and play in the message on click. The client builds
the player URL from a validated ID and never renders oEmbed's `html`; `frame-src` lists
exactly the three player hosts.

**Figma** is a private Figma OAuth app — no review, only the organization can authorize it —
with `file_metadata:read` and `current_user:read`, the narrowest pair that names a file and
an account. Its token endpoints take client credentials as HTTP Basic, and its refresh
returns no new refresh token, which the token store already allowed for.

**Confluence** is its own provider, as in Slack, on the same Atlassian OAuth client as Jira:
each person consents to it separately, so connecting one never widens what the other reads.
An admin who has Jira set up adds the Confluence API to that app and ticks *Use the Jira app*;
the client ID and sealed secret are copied on the server and the secret never travels back
to the browser. The card is the page plus its space and the owner's and last editor's names,
fetched in parallel; Confluence's v2 API takes only granular scopes.

---

---

## Wave 17 — Files and images ✅ shipped

### [CS-055] Files and images the way Slack does them ✅ shipped
A file used to leave the moment it was picked, pasted or dropped, as a message of its own whose
body was `[file: name](url)`. That body *was* the link between a message and its file: the
server parsed storage keys out of the text to know what to keep and what to delete.

**Attachments belong to the message.** `files.message_id` is now the only link, and the linked
files are copied into `messages.metadata.attachments` in the message's own transaction, so
every path that returns or broadcasts a message carries them with no join and no new frame.
A send takes up to ten of the sender's own *draft* uploads; an edit keeps a subset; a forward
copies the files under new keys so each message still owns exactly its own; a scheduled
message holds its drafts until a day after its send time. Drafts nobody sends are swept after
a day. Migration 52 moved the old links out of message text — only where the file belonged to
that message, so a forward's quote of someone else's file stayed a link. The composer got
Slack's tray: files upload with a progress bar each, can be removed, and go out with the text;
a pasted screenshot is never sent unseen.

**Images.** Uploads are recognised by their bytes. PNG, JPEG, GIF and WebP up to 30 MB are
processed off the request's thread: absurd canvases are refused before decoding, the upright
size is stored so a message reserves the picture's box, wide images get a 720 px thumbnail
(JPEG, or PNG with transparency — `image`'s WebP encoder is lossless only), and EXIF, XMP and
text chunks are stripped from the original without re-encoding it, keeping a minimal EXIF
block where orientation needs one. A phone photo's location never reaches storage.

**Names, viewing, playing, finding.** File names keep what people wrote — *Izveštaj o
radu.pdf* — with an ASCII key underneath and `filename*` on download. The preview became a
gallery over a conversation's images. Downloads stream from storage and answer byte ranges,
which is what lets video and audio play and seek in the message, and stops a download costing
its file's size in memory. A channel's *Files* panel lists what was shared there by kind.
Building it found that `files` had no index on `message_id`, `storage_key` or
`thumbnail_key` — every download and every message's attachments had been a scan — which
migration 54 added.

Left out on purpose: HEIC conversion (libheif), video thumbnails and transcoding (ffmpeg),
alt text and recorded clips.

---

## Wave 18 — What a Slack user notices in the first hour ✅ shipped

### [CS-056] One set of controls ✅ shipped
The *Browse Channels* dialog's *Close* sat 16 px inside the edge its rows ended on, and at
16 px among 14 px text. It was one symptom: with no shared button, every screen hand-styled its
own, and the copies had drifted — 36 primary buttons, 31 spinners and 17 panel headers, ten of
them with a close button a screen reader announced as "button".

`shared/components` now has `Button` (with `buttonStyles` for links), `IconButton`, `Spinner`,
`PanelHeader` and `DialogHeader`/`DialogFooter`, and every modal and panel is built from them;
the forward dialog, which had no visible title and doubled its padding, got both fixed on the
way. Titles went to sentence case. The migration was mostly mechanical — a script turned the
hand-styled buttons into `<Button>` and the spinners into `<Spinner>`, the six buttons with a
spinner inside became `loading` by hand — and two lint rules keep it from drifting back: a
`no-restricted-syntax` pattern for the primary-button and spinner classes, and a twenty-line
local rule for icon-only buttons without a name.

### [CS-057] Later ✅ shipped
Saved messages and reminders were two panels over two tables, and neither could be finished:
a saved message only left by being deleted, and a fired reminder vanished. Slack's *Later* is
the same idea as one list with a status, and that is now the model: `later_items`, an item
being a saved message, a reminder, or a saved message with a due time, *in progress*,
*completed* or *archived*. Migration 55 moved both tables over (a reminder on an already saved
message folds into that item) and dropped them; the saved and reminder routes went with them
rather than living beside `/later`.

The reminder checker moved from the hooks module to `later`, and it now stamps `reminded_at`
instead of a `delivered` flag, so a fired reminder stays in the list until it is ticked and a
new due time re-arms it. Every change sends `later.updated` to the owner's sessions, so the
sidebar count and the list agree across tabs. On a message, the bookmark shows whether it is
saved and the *More* menu has *Remind me about this*. Slack's `A` to save the focused message
waited for keyboard focus on messages, which [Wave 19](#wave-19--getting-around--shipped) added.

---

## Wave 19 — Getting around ✅ shipped

### [CS-058] Getting around like in Slack ✅ shipped
A Slack user moves without the mouse, narrows a search in the box and keeps up with their
conversations from one *Threads* view. Here there were two shortcuts, a search panel with no
filters, and a reply in your thread was visible only by opening it. Three PRs closed it.

**Keyboard.** One table in `navigation/shortcuts.ts` drives both the handler and the ⌘/
dialog, so the list cannot drift from what the keys do. ⌥↑/↓ walk the sidebar in its own order
and ⌥⇧↑/↓ only the unread entries; Esc marks the open channel read and ⇧Esc the whole
workspace, which needed `POST /workspaces/{id}/read` so it is one request rather than one per
channel. Messages are a single Tab stop with a roving `tabIndex`: ↑/↓ move the focus, the
focused row shows its actions, and `E`, `T`, `R`, `A`, `P`, Enter and Esc act on it — which
also gave *Later* the `A` it had been waiting for. Nothing fires while typing.

**Search filters.** `GET /search` gained `has` (file, image, link — attachments read from the
message's metadata, links by URL in the text), `after` and `before`, and runs on filters
alone. The panel has *From*, *In*, *Has* and *Date* chips, and the same modifiers typed into the
box turn into chips once they are finished (a space or Enter), as in Slack; what it cannot
place stays as words rather than failing silently.

**Threads.** `thread_follows` records who follows which thread and how far they have read.
Replying follows and reads it; the first reply follows it for the root's author, read up to
just before, so that reply is their one unread; a mention follows it for the person named.
Unfollowing is a row, not a deletion, so a later reply by someone else leaves it unfollowed.
The `reply` notification type had existed unused since the notifications work; the worker now
sends it to followers, in-app and push but not email, with mute and DND honoured and the
mentioned left out because they already have the mention. Migration 56 follows every existing
thread for its author and repliers, read up to the upgrade, so it arrives quiet. The sidebar's
*Threads* entry counts threads with unread replies; the view shows each with its root, the
latest three replies, *N new replies* and a reply box, and reads them as they are shown. A
`thread.read_state` frame on the new `events:thread` channel keeps tabs in step.

---

## Wave 20 — Dialogs and large calls ✅ shipped

### [CS-059] Dialogs that look finished ✅ shipped
CS-056 had given every dialog the same buttons and close button, but side by side they still
read as five different hands: each picked its own width, the long ones scrolled their title
and buttons away, 67 inputs carried 19 class strings in two heights, confirmations were inline
rows, and one dialog held the profile, the theme, notifications and two-factor with two save
buttons. Three PRs closed it.

**The pieces.** `Modal` has three sizes (400, 520, 720 px), a fixed header and footer around a
body that is the only scroll area, hairlines that appear only while there is more to scroll,
and a 150 ms fade in and 100 ms fade out that `Overlay` runs for the X, Escape, the backdrop
and the dismiss button; a consumer closing it from code closes at once. `Overlay` also holds
the portal, the focus trap and where focus starts (`data-autofocus`, then the first field).
`shared/components/Form` has `Field`, `TextInput`, `TextArea`, `Select`, `Checkbox` and
`RadioCards`, which wire the label, hint, error and counter for assistive technology once.
`ConfirmDialog` focuses its action, shows it busy, and stays open with the reason when the
action fails. The first CI run caught two naming faults the tests had been written for: a
label wrapping its description made the description part of the checkbox's name, and the space
before *(optional)* disappeared inside a span.

**Every dialog, and every field.** No compatibility layer was kept, so every field in the app
moved to the shared controls, sign-in pages and panels included, and a lint rule now refuses a
raw `<input>`, `<textarea>` or `<select>` anywhere else (file pickers excepted). *Create
channel* picks public or private from cards and shapes the name as Slack does, on the client
only. *Browse channels* gained a count, a sort, *Create channel* in the header and one action
per row. Deleting a message or an integration asks in a `ConfirmDialog`; the message one shows
the message and sits outside the row, so its keys never reach the row's shortcuts.

**Profile and Preferences.** *Edit profile* puts the fields on the left and the photo on the
right, and saves the profile and the status with one button: the status is only sent when it
changed, so an untouched status keeps its expiry. *Preferences* is a vertical tab list —
arrow keys, Home and End — over the panels that already saved as they changed. The *You*
menu has both entries.


---

## Wave 21 — Notifications that fit how a team works ✅ shipped

### [CS-060] Notification levels ✅ shipped
A channel was muted or it was not, and the decision of what rang was split between the
server, which wrote a row for a mention, and the browser, which played a sound for any
message it happened to see. A direct message without an `@` never reached a phone: push and
email only knew about mentions.

Every channel member now has a level, *All new messages*, *Mentions* or *Nothing*, and every
workspace member a default that a channel follows until it sets its own. One SQL function,
`effective_notify_level`, resolves the two, with DMs falling back to *All*, and the
notification consumer asks it once per message for every member. The answer is a reason —
mention, reply, direct, or a plain message on *All* — and the reason alone decides the rest:
an Activity row, the frame's new `kind`, push, and email for mentions and DMs that reached
no device. The digest counts mentions and direct messages apart. The browser no longer rings
on `message.new`; it rings on the `notification` frame, and stays quiet for the conversation
it is looking at.

Two behaviours changed on purpose. A mention of someone outside the channel used to notify
them about a message they could not open; only members (and thread followers) are notified
now. And *Nothing* is quieter than a mention, as in Slack: no row, no frame, no push. The
dead `notifications` and `is_muted` columns on `channel_members` went with migration 57.

The bell sits in the channel header, the DM header and on a sidebar row's hover, and the
default is the first panel of *Preferences → Notifications*.

### [CS-061] Keyword notifications ✅ shipped
The words a person cares about more than any channel — the product's name, *outage*, a
customer — could only be heard by setting every channel to *All*. *My keywords* in
*Preferences* holds up to 50 per workspace, and a message containing one notifies its
reader as a mention does, through the same single decision CS-060 introduced: a keyword is
one more reason, after a mention, a followed reply and a DM, so a message is still one
notification per person, and *Nothing* and mute silence it like the rest.

Matching is one query per message, in the database, next to the `search_normalize` that
search already uses, so "the same word" has one definition: case and diacritics are folded,
the keyword's regex characters are escaped, and it has to stand as a whole word. The
client folds the same way to highlight the word in the message, from a store rather than a
query per message. The mention badge deliberately does not move for a keyword — the
counters are written with the message, and a per-member regex scan does not belong on the
send path — and `docs/frontend.md` says so before somebody files it as a bug.

### [CS-062] Notification schedule ✅ shipped
Do not disturb was a timer, so a working day had to be set by hand every evening, and in
practice people got pushes at 23:00 or turned push off. A person now keeps one window — the
same start and end on the days they pick, in their profile's timezone, possibly across
midnight — and outside it notifications wait in Activity.

"Paused" has one definition, `notifications_paused_until(user, at)` in SQL: the later of the
timer and the schedule's next opening. The push path, the email digest, the `/dnd` status
and the member list all ask it, and every caller passes the instant in, so tests pin the
clock instead of trusting the database's (a Docker VM's clock drifts). The window is
compared in local wall time, which keeps 9:00 at 9:00 on the mornings the clocks change.
*Resume* during a scheduled pause stores when the next window opens and ignores the
schedule until then, as Slack does.

The ticket assumed a pause already shown on the profile card and in the *You* menu; neither
existed, the only control being the Activity panel's moon. The pause controls became one
component used in both places, saying whether the schedule or a timer is the reason, and the
member list carries each person's `notifications_paused_until` for the hover card.

---

## Wave 22 — Finding files ✅ shipped

### [CS-063] Search finds files by name ✅ shipped
Search read message text only, so a file posted without a caption, the usual way, could not
be found by its name. `files.search_name` is the name passed through `search_normalize`,
generated by the database and indexed with trigrams: names are `Q3_budget-final(2).xlsx`,
not sentences, and people type pieces of them. A name containing the typed fragment ranks
first, a near miss after it, then the newest. `%` and `_` are escaped, so they are
characters, not patterns.

The channels a search may look in were a CTE inside the message search; they are now
`searchable_channels()` in SQL, called by both searches, so a guest held to membership and a
DM kept to its participants cannot drift apart between them. A file is found only through a
live message: a deleted message's file and an upload never sent are not.

The ticket wanted the server to own the kind rules and the frontend to keep only icons. The
server does own them (`file_kind_of()`, used for the `kind` filter and returned on every hit),
but the composer tray draws a file before the server has seen it and message attachments are
stored without a kind, so the frontend keeps the same rules. One case table,
`fileKindCases.json`, is asserted by a backend test against the SQL function and by a vitest
against `kindOf()`, so the two cannot disagree silently. `code` became `text`, which is what
the icon already said. The route is `GET /search/files` with the query parameters of
`/search` (`workspace_id`, `channel_id`, `user_id`, `kind` for `type:`), not a path under the
workspace, so the panel builds both requests the same way. The gallery shows images only, so
a video opens at its message, where it plays.

### [CS-064] Search inside files ✅ shipped
A contract named `Agreement_v7.pdf` is now found by the client's name written in it. The
worker reads each attached file once into `file_texts`, a table of its own so the `files` row
every message query touches stays small, and the files search matches the name or the text,
ranking every name match above every content match and returning a snippet of the text with
the words marked.

The PDF crate was chosen by measurement, as the ticket asked: over thirteen real PDFs `lopdf`
was three to nine times faster but lost the spaces a PDF expresses by position, joining words
(14 % of the breaks in one paper), while `pdf-extract` kept them and called an encrypted file
an error rather than empty. Office files needed no library of their own: they are zip
archives of XML, and reading the `t` elements with `quick-xml` in part order gives the text,
with a break at every paragraph, cell and slide so runs split mid-word (`Konfe` + `rencija`)
join and neighbours do not.

The ticket's status list had no state for a file being read. Claiming by inserting a
`pending` row (`FOR UPDATE SKIP LOCKED`, `ON CONFLICT DO NOTHING`) is what makes two workers
never read the same file, and `attempts` with `claimed_at` let a claim left by a worker that
died mid-file be taken again, up to three times, before it is `failed`. A password-protected
PDF is `unsupported` rather than `failed`: it is not broken, the server just cannot read it.
Formats are checked before downloading, so the backfill of an instance full of photos costs
nothing. The snippet is `ts_headline` over a copy of `simple` that unaccents each word, so
`cacak` marks `Čačak` as written; its markers are control characters the extractor strips
from every text, and the server turns them into `{ text, hit }` parts, so a file's text can
reach the browser only as text.


## Wave 23 — Structured work: polls, lists, workflows ✅ shipped

### [CS-065] Polls ✅ shipped
"Lunch Thursday or Friday?" was answered with reactions and a hand count. A poll is now an
ordinary message whose content is the question, so search and history find it, and whose
`metadata.poll` carries the options and their counts, never the voters. A vote rewrites that
metadata and stages `message.updated`, the same path an unfurl takes, so every client sees
the counts move without a poll-specific frame.

The ticket asked for a partial unique index to keep a single-choice poll at one vote per
person under concurrent clicks. An index on `poll_votes` cannot see the poll's
`multiple_choice`, so each vote row carries `single_choice`, copied from the poll, and the
index is `(poll_id, user_id) WHERE single_choice`. It is the backstop, not the mechanism: a
vote locks the poll row first (`FOR UPDATE`), so two clicks serialize, the second replaces
the first, and the counts written into the message are always the counts in the table. A
composite foreign key keeps an option of another poll out of the vote.

`/poll` lives in the browser: the message box reads it before sending, opens the dialog for
`/poll` alone and creates the poll for `/poll "Q" "A" "B"`. The server's slash command list
names it, and a client that sends it as a command gets a hint, because the server-side
commands answer with text and cannot open a dialog. Your own choice is
`GET /polls/{id}/vote`, since the metadata deliberately holds no voters. A poll message
cannot be edited: its content is the question its votes were cast on. A vote after
`closes_at` is refused even before the worker has stamped `closed_at`.

The ticket called the vote button a primitive for CS-067's workflow forms. It is built for
polls; what CS-067 can reuse is the shape: state in its own tables, the summary in
`metadata`, a locked write that stages `message.updated`. The live `message.updated` handler
used to patch the channel list only, so a vote in a thread did not move there; it now patches
the thread cache too.

### [CS-066] Lists ✅ shipped
A launch checklist lived in a pinned message edited by hand, or in a spreadsheet somewhere
else. A list is now a table kept in one conversation, or a personal one only its creator
sees: up to 30 typed columns (text, number, select, multi-select, person, date, checkbox,
link) and 10,000 items. Where a list lives decides who sees it, through the conversation's own
access, so there is no second permission system to reason about, and an announcement
channel's list is read-only to everyone but its posters. It shipped in four PRs.

The model took two decisions the ticket left open. `PATCH /list-items/{id}` merges
(`values || $1`), so two people editing different cells of one row both keep their edit; a
column change locks the list row and a cell edit takes a share lock, so edits run side by side
but never against a column that is changing. A kind change that would clear cells is 409
"This change clears N cells" until `confirm_cleared` is that N: a confirmation given before
somebody else filled more cells cannot clear those. `list.columns_changed` says
`items_rewritten` instead of sending up to 10,000 rows, and every frame carries `owner_id` so
a personal list's frames reach its owner's sessions.

The table is an ARIA grid that keeps focus on itself and points `aria-activedescendant` at
the active cell, so virtualized rows can come and go without losing it; the active and edited
cell are kept by item and column id, so a row arriving from somebody else never moves an
edit. Enter commits and moves down as a spreadsheet does, which put *open the item* on
Shift + Enter and *move the row* on Alt + ↑/↓. Hidden columns ended up shared, on the list,
and views did not take them over.

Views are saved on the list and shared, as in Slack, and always at least one. Filtering and
sorting run in the client over the items it already holds; the server stores the rules,
checks each against its column's kind, and prunes every view in the transaction that changes
or deletes a column, so a saved view never points at something gone. `"me"` in a person
filter is whoever looks, which makes one shared *Only mine* view personal.

Every item has a comment thread, written with the message composer and rendered by the
message renderer; commenting takes the right to edit the list, and
`list_items.comment_count` moves in the comment's transaction, so the row's own frame carries
the count. A mention, or a person cell set to somebody new by somebody else, becomes a
`list` notification through the CS-060 consumer, for whoever can still read the list, and
opens the item. The due date is one date column a list marks; the item's title is its first
text column and *done* is its first checkbox. `list_due_assignments()` answers, in each
assignee's own time zone, which open items are due by tomorrow and for whom; the reminder
checker turns those into Later rows (09:00 on the day) and drops the ones no longer due,
assigned or open. Waiting ten minutes for that sweep after assigning somebody felt broken, so
writing an item or a column of a list with a due date also syncs that one list at once; the
sweep is left for the day turning over. Ticking the reminder off in Later checks the item
through the ordinary item update, so it is only done for someone who may still edit the list.

### [CS-067] Workflow builder ✅ shipped
The coordination a team repeats by hand (greet whoever joins `#general`, post "standup in 10"
at 9:50, turn a 🚨 reaction into a post in `#incidents`, collect a time-off request and keep
it in a list) is now built in the app by whoever needs it, without code. It shipped in four
PRs: the engine with schedule and webhook triggers and the builder; reaction and member-joined
triggers; shortcuts and forms; list steps and templates. The `bot` and `scheduled` members of
`hook_type`, declared in the initial schema and used nowhere, are gone.

A workflow is a typed `Definition` (serde-tagged triggers, steps and recipients) with its own
check rather than `garde`, so a refusal names the step: "Step 2: {{webhook.x}} isn't
available for this trigger". Saving also checks, as the builder, everything a step would do:
the channel it posts in, the person it DMs, the list it writes to. A new workflow is a draft
until *Publish*; editing a published one keeps it on and bumps `version`, and a run that
resumes after an edit stops rather than finishing someone else's version. Every step runs
with what its builder can do at that moment, so losing access fails the step and the builder
leaving the workspace turns their workflows off and tells the admins.

Every run is a row unique on `(workflow_id, trigger_key)`: the scheduled instant, the
webhook's `Idempotency-Key`, `event:<stream event id>` for a reaction or a join, so a second
delivery never starts a second run. Each step commits together with its `workflow_run_steps`
row, so a run picked up again after a crash never repeats a step. A schedule's next instant
is computed in Postgres (`workflow_next_run()`, DST-correct); one missed by more than 15
minutes is skipped rather than posted late. Nothing emitted a join before, so adding a member
to a channel now stages a durable `channel.member_joined` event, which `workflow_listener`
reads through its own consumer group. Workflow messages never start workflows, no step adds a
reaction or a member, and past 30 starts a minute a trigger is recorded as a skipped run.

A form step parks the run as `waiting` with the form in `workflow_forms`; the submit records
the step and queues the run again, so it continues within one runner tick, and a form nobody
answers expires after 7 days. Shipping it found a real bug in CI: a refused submit dropped a
transaction holding `FOR UPDATE` on the run, sqlx rolls a dropped transaction back
asynchronously, and the runner's `SKIP LOCKED` claim passed over a run that was free. The
submit now rolls back explicitly before answering.

`add_list_item` fills up to 30 columns of a list its builder can write to; `update_list_item`
names the earlier step that added an item (`from_step`) and sets a person, select or checkbox
column on it, which is how a request becomes *Approved* or gets an owner. The item's id is
kept in `workflow_run_steps.list_item_id`. Text and link columns take any text with variables;
every other column takes one value or one variable. A typed variable is checked when saving:
`{{trigger.user}}` and a person answer fit only a person column, a date answer only a date,
and a choice answer only a select that has every option the question offers. A text variable
fits any column and is checked when the step runs, so "“Days” needs a number, not “three”"
fails that step in the history. The item goes through the list's own `create_item_in` and
`update_item_in`, inside the step's transaction, so its frames, assignment notifications and
due-date reminders behave exactly as for an edit by hand.

The builder's *New* opens a choice of a blank workflow or four templates (welcome new
members, daily standup reminder, incident from a reaction, time-off request into a list),
each an ordinary draft to change before publishing. A list step lists the columns of the
picked list, and *Fill from the form answers* matches columns to questions by name. Moving
or removing a step keeps every update step pointing at the step that adds its item.

## Wave 24 — Ready for a company ✅ shipped

### [CS-068] Workflows without drafts ✅ shipped
*Save draft* saved a workflow that did not run, but only once it was complete and valid, so
it was not a draft in any sense a person expects; and the editor stayed open over the list,
so the saved row was out of sight and, once closed, looked exactly like a workflow somebody
had turned off. Drafts are gone. *Create workflow* saves and turns it on in one statement
(`next_run_at` computed in the insert), and an existing one has *Save changes*, which keeps it
on or off, and *Turn off* / *Turn on*. `POST /workflows/{id}/publish` became
`/workflows/{id}/enable`, the pair of `/disable`; nothing outside this repository used it in
the two days since 3.3.0. A draft saved before the upgrade is simply a workflow that is off.

### [CS-069] Small UI fixes and a README that says what ships ✅ shipped
What a new team sees in its first hour. The channel header had *Channel members* twice, the
count and an icon, and a pin count beside a pin icon; now the count is the one members
button, the pin button carries the count, and *Channel settings*, used by moderators and
rarely, moved into the ⋯ menu, which on desktop only a moderator has. Every icon has a
tooltip. The rail showed one letter on a grey tile, so three workspaces named D… were three
identical tiles; a workspace without an icon now gets a tile coloured from its id, from the
avatar palette, and up to two letters (`Dev Team` → `DT`, `Design` → `De`), with its name
as the accessible name.

A workflow's form summary was a stack of bold labels and answers, taller than the screen for
five questions. The summary step still appends the same Markdown, which stays the content
so search, notifications and other clients keep working, and also stores the answers as
`metadata.fields`. The web client lays those out as a two-column grid, a long answer across
both, and splits the intro off the content only when the content still ends in exactly that
Markdown; anything else renders as it is. `create_bot_message_in` takes the whole metadata
object now rather than building `{ bot }` itself. The README's *Features* lists what ships as
of 3.3.0, grouped the way the app is.

### [CS-070] Workspace admin in one place, with the settings that had no screen ✅ shipped
An admin's work was nine entries of the workspace menu, each a narrow right panel, and part
of what a company needs existed only as an API. Three PRs. The first put *General*,
*Members*, *User groups*, *Custom emoji*, *Apps*, *Integrations*, *Slack import* and *Audit
log* in one *Workspace settings* dialog built like *Preferences*, saving as you change a
setting, with `?settings=<section>` as a deep link; a member gets the four sections they use.
Escape now closes only the topmost layer, from one stack.

The second gave the API-only settings a screen. *Data retention* (owner) shows what a change
would remove now, counted by the purge's own queries through
`GET /workspaces/{id}/retention/preview`, before it saves; it saves with a button, the one
place that does, because nothing it deletes comes back. *Exports* lists past exports from a
new `GET /workspaces/{id}/exports`, with the single-use link only for whoever asked for it.
An instance admin exports or erases a person from their *Members* row, the erasure behind a
list of what goes and their name typed; both stay instance-admin only, as the endpoints were,
since a person's export is everything they wrote on the instance. *SCIM provisioning* mints,
rotates and revokes tokens, each shown once, and the token routes moved onto the OpenAPI
router.

The third lets a channel keep its messages for its own period. The owner allows it beside
the policy (`retention_policies.channel_overrides`); a channel moderator then sets a number
of days, forever, or the workspace default in *Channel settings*, stored in
`channel_retention` (`NULL` days meaning forever), announced in the channel by a message and
audited as `retention.changed` with the channel and both ends. The purge and its dry-run
count resolve each message's period in the same `DELETE` — a `LEFT JOIN` on
`channel_retention` gated by the flag — so a workspace kept forever still trims a channel
that asked for it, and a channel kept forever outlives a workspace period. While overrides
are off the rows stay and are ignored. Files and list history keep the workspace period.

### [CS-071] First run, and an empty workspace that says what to do ✅ shipped
A new instance got its first admin only from `ADMIN_EMAIL` and `ADMIN_PASSWORD` in `.env`.
Leave them out and nobody could sign in; set them and the password stayed in that file for
the life of the instance. Two PRs. The first gave an instance with no instance admin a
setup token, logged on every start until it is used, and a `/setup` page that takes it with
the first admin and the first workspace. The table keeps a nonce and the token is an HMAC
of it under `JWT_SECRET`, so a database dump does not hand anyone the instance and every
replica prints the same one. It is claimed by one `DELETE … RETURNING` guarded by "no
instance admin yet", and put back if the account cannot be created. The environment
variables still work for scripted installs and are optional now. *Send a test email*, at
the end of setup and in *Instance admin → Email*, sends past the outbox and names what went
wrong: nothing listening at `SMTP_HOST:SMTP_PORT`, a TLS mode that does not match the port,
or credentials refused.

The second tells a new workspace's admin what comes next. While a workspace has fewer than
three members or no channel but `#general`, its admins see *Get <workspace> going* above
the messages: *Invite your team*, *Create a channel*, *Set an icon* and *Connect SSO*, the
last a link to the RUNBOOK. Each step is ticked from what is already there (a pending
invite or a second member, a channel of its own, an icon, SSO configured), not from a
record of clicks, so doing it anywhere counts. Dismissing it is remembered in the browser,
like the app-connect prompt. An empty channel now says what it is for (its description or
topic, or what `#general` is) and offers *Add people* and *Add a bookmark* to whoever may
do them: in `#general`, or while the admin is alone in the workspace, that is inviting to
the workspace; elsewhere the channel's member list opens already adding. Creating a channel
now opens it: the app used to navigate before the channel list knew about it and fell back
to `#general`.

### [CS-072] Fewer round trips on start and on switching channels ✅ shipped
Signing in made 31 requests before the first channel was drawn, two of them twice, and each
switch to a channel not opened before made eight: the channel's members, pins, bookmarks,
lists and workflow shortcuts one by one, then the messages, a call marking the channel's
notifications read and a second fetch of the unread count it had just changed. One PR,
measured before and after with `frontend/scripts/measure-requests.mjs`; the numbers are in
the RUNBOOK. `GET /channels/{id}/context` answers the five in one request with the same
authorization as each, except that it gives an empty shortcut list instead of a 403 in a
channel the caller can read but not post in. The five hooks ask for the context when theirs
is the first fetch for the channel, and the context seeds every key, so the components
still read the keys they read before. When the context is under 30 seconds old, a fetch can
only be an invalidation of one key, so it goes to that key's own route. The newest page of
messages carries the read mark: `mark_read=true` moves the read position, marks the
channel's notifications read and answers with the workspace's notification count, which
replaces the two separate calls and the refetch. A channel opened from the address bar or
on start is now marked read on the server too. Before, only a click in the sidebar did
that, and only once the messages were already loaded. The sign-in page reads
`/instance/info` through the same query as the rest of the app. Start is down to 24
requests with none twice, a first switch to two, and a switch back to one.

### [CS-073] One frontend structure ✅ shipped
Code for one feature sat in three places: `components/`, `hooks/queries/` and `features/`,
and which one a new file went into depended on who wrote it. Three PRs. The first moved
every file in `components/` and `hooks/queries/` into the feature it belongs to, with a new
`features/instance` for sign-in, instance administration and the install prompt, and
`models/` into `shared/models/`. The second split the two files that did several jobs:
`MessageItem` is now the row, with its actions bar, body, editor and reactions beside it,
and `HuddleWindow` is the frame around the stage, its tiles and the control bar. The third
adds `structure/feature-structure`, an ESLint rule that refuses a file outside `features/`,
`shared/`, `pages/`, `lib/`, `stores/`, `api/`, `test/` and `types/`, and a feature
importing another feature's files except through its `index.ts`. 108 imports in 56 files
went through a barrel for the first time, and `instance`, `later`, `polls` and `search`
gained one. A barrel imports its whole feature, so features that use each other now form
import cycles; that is safe while no module reads another feature's export as it loads, and
the one that did, search's file-kind filter, now reads `lib/fileKinds`, which moved out of
messaging because both use it. `docs/frontend.md` describes the layout once, at the top.

### [CS-074] A channel shows what posts into it, and its admin can add a webhook ✅ shipped
Every integration lived in the workspace admin's panel and nothing in a channel said which
of them touched it, and making any hook took a workspace admin, so the team that owns
`#deploys` asked one each time it wanted a CI notification. Two PRs. The first added
`GET /channels/{id}/integrations`: the incoming webhooks bound to the channel, the outgoing
webhooks and slash commands whose `channel_ids` include it, and the workflows whose trigger
listens to it or whose `send_message` step posts into it, one SQL query per kind, for anyone
with access and with no URL, token or secret in it. `authz::can_manage_channel_hook` lets a
channel admin create, reveal, rotate and delete the incoming webhooks of their own channel;
outgoing webhooks and slash commands send what people type to a third-party URL, so they
stay with workspace admins, and every write keeps its audit row. A private channel the
caller is not in answers 403 like every other channel route, not the 404 the ticket named.
The second turned *Channel settings* into *Channel details*, which everyone in the channel
opens from ⋯: *About* (editable by a moderator, text for everyone else), *Settings*
(announcement channel and message retention, moderators only) and *Integrations*. A channel
admin adds an incoming webhook there and sees its URL once, under it; a workflow row opens
the workflow in the *Workflows* panel for someone who may build them; the *Integration* badge
in the header opens the tab. The workspace *Integrations* section links each hook's
channels.

### [CS-075] Who may notify a whole channel, and who may make one ✅ shipped
Anyone who could post could ping a whole channel with `@channel`, `@here` or `@everyone`, and
any member could create channels, so a company of a few hundred had no way to keep either to
the people meant to. Two PRs. The first put three rules beside `workflow_builders` in the
workspace settings, `broadcast_mentions`, `public_channel_creators` and
`private_channel_creators`, all `WhoMay` (`members` by default, or `admins`), and a channel's
own `allow_broadcast_mentions`. `authz::broadcast_refusal` gives the reason: a channel that
turned broadcasts off refuses everyone, admins included; an admins-only rule leaves workspace
admins and the channel's admins. A message, poll or scheduled message the author may not
broadcast is refused with 403 and that reason; a workflow is refused when it is saved, and
anything already queued still posts but notifies nobody, since `expand_mentions` checks the
same rule. Creating a channel checks the rule for its kind. The second is the frontend: a
*Permissions* group in *General*, the channel switch in *Channel details → Settings*, a
composer that leaves the broadcasts out of its suggestions for someone who would be refused
and asks before notifying a channel of more than 25 people, and *Create channel* offering only
the kinds the person may make. `lib/channelPermissions.ts` mirrors the server's checks so the
UI does not offer what will be refused; the server stays the boundary. A refused send now
shows the server's reason instead of *Message failed to send*.

## Wave 25 — One person, several workspaces ✅ shipped

### [CS-076] A profile and notification settings of your own in each workspace ✅ shipped
A status set in a hobby workspace showed at work, and pausing one workspace silenced all of
them, because the name, photo, bio, status and every notification setting lived on the
account. Slack keeps them per workspace, and now so does this. What stays with the account
belongs to the person or the device: email, password, second factor, SSO, time zone, theme,
sound, desktop notifications and push subscriptions. Two PRs, each backend and frontend, so
`main` worked between them.

The first moved the profile. Migration 73 gives `workspace_members` a name, photo, bio and
status, copies each live status into every workspace the person is in (a custom emoji only
where that workspace has it) and drops the status from `users`, along with
`user_preferences` and `bookmarked_messages`, which nothing had read since *Later* replaced
the second. Name, photo and bio fall back to the account's when a workspace has none, so a
name changed by SCIM or SSO still reaches every workspace nobody customised; the status has
no fallback. `GET`/`PATCH /workspaces/{id}/profile` and `PUT`/`DELETE
/workspaces/{id}/profile/status` replaced `/users/me/status`, and every read of a person
inside a workspace — the member list, push and email names, a workflow's mention, list
exports, the audit log, the Slack import's mapping — goes through the workspace profile.
*Edit profile* edits the current workspace's and says so, with the account's values as
placeholders and *Use account photo*; *Preferences → Account* edits the account's.

The second moved notifications. Migration 74 gives `workspace_members` the `/dnd` timer, the
schedule override and the mention-email switch, rebuilds `notification_schedules` keyed by
workspace and member (cascading when someone leaves), copies today's values into every
workspace, and drops them from `users`. `notifications_paused_until(workspace, user, at)`
is still the one definition of paused, now per workspace, and push, the email digest, the
huddle ring and the member list pass the workspace they are about. `/dnd` pauses the
workspace of the channel it is typed in. The routes moved under `/workspaces/{id}/notifications/`,
and *Preferences → Notifications* names the workspace it changes.

## Wave 26 — What the survey found ✅ shipped

### [CS-077] Access that holds: huddles, email invites, private channels ✅ shipped
A product survey after 3.5.0 found four checks that did not hold. The gateway authorised
`huddle.join` against the `channel_id` the client sent, so anyone in a channel could join a
private channel's huddle by naming its id next to their own channel, and `active-huddles`
handed those ids out. The join now looks the huddle up in `huddle_sessions` and asks whether
the caller is in its workspace and in its channel, one of its two DM people, or invited;
migration 75 adds `huddle_invites`, written by the invite route, which now needs an open
huddle and an inviter who is in it. `active-huddles` lists only channels the caller is in.

An emailed invite was a seven-day registration JWT carrying its own role and never compared
with the invite row, so revoking it changed nothing. The token now carries only `invite_id`
and expires with the invite; verify, accept and complete-registration load the row, refuse
one that is gone, expired or used up, take the role from it and claim a use. Links sent
before the change are refused and the changelog says to re-send them.

`GET /channels/{id}/members` took workspace membership as enough; it now uses
`require_channel_access`. The Slack import merged a channel into any same-named one, private
into public included; it now merges only into the same kind and otherwise creates
`<name>-slack`, naming the rename in the report.

### [CS-078] A suspended or removed person stops acting ✅ shipped
Suspending an account revoked its sessions and app connections and nothing else: its
scheduled messages still sent, its workflows still ran, and its outgoing webhooks kept
forwarding private channels to somebody else's server. Scheduled messages and workflow runs
re-checked membership and channel access when they fired but never the account's status, and
the hook consumer checked nothing at all.

`authz::still_acting(workspace, user, channel?)` is now the one question every executor asks
when it fires: is the account active, still in the workspace, and able to read the channel. A
scheduled message fails with `author_inactive`; a workflow run fails, and a builder who is
suspended or gone turns the workflow off and tells the admins; an outgoing webhook, or an
incoming one when it is called, is turned off with the reason in `hooks.disabled_reason`
(migration 76), which *Integrations* shows. Suspending or erasing an account turns off every
hook and workflow the person made, audited as the admin who did it; removing someone from a
workspace does the same there, now hooks included. Activating the account turns none of them
back on.

A workflow whose builder had left could only be deleted, since only its builder could edit or
enable it. `Workflow.creator_gone` says so, and `POST /workflows/{id}/owner` lets a workspace
admin take it over — *Take over* in the editor — leaving it off for its new owner to check and
turn on, with `workflow.taken_over` in the audit log.

### [CS-079] Opening a message lands on it ✅ shipped
A push, an Activity row, a desktop notification or a search hit opened
`/app/{ws}/{channel}/{message}`, and the router only knew the channels in the sidebar: a DM or
a channel the person had not joined redirected to `#general`, and a thread reply, which is not
in the channel's timeline, was paged for forever. Search stopped at twenty.

`GET /messages/{id}/location` answers where a message lives — workspace, channel, `channel`,
`dm` or `group_dm`, its thread parent and whether the caller is in the channel — and a 404 for
one the caller cannot read. `useOpenMessage` resolves it and navigates, and every entry point
uses it: Activity, desktop notifications, search (messages and files), *Later*, pins and
channel files. The message route resolves through the same query, so an old link to a DM
moves to `/app/{ws}/c/{conversation}/{message}`, a reply opens its parent with the thread
beside it scrolled to the reply, and a gone message says so and opens its channel. A public
channel not in the sidebar now opens as a preview with a *Join channel* bar in place of the
composer, from a link or after leaving it. Push payloads and the `notification` frame carry
`thread_parent_id`, which the service worker turns into `?thread=1`. Search pages with
*Show more* for messages and files.

### [CS-080] Threads that keep up ✅ shipped
The thread panel loaded fifty replies and stopped. `reply_count` only went up, an open thread
did not see other people's reactions or deletions, and when retention or an erasure removed a
thread's parent its replies fell into the channel as top-level messages. There was no *Also
send to #channel*, and the thread composer could not schedule.

`GET /messages/{id}/thread` now pages newest first by cursor, with reactions, and the panel is
an infinite query with *Show earlier replies*. Deleting a reply takes it off the parent's count
in the same statement and announces the parent; the thread caches take message, reaction, pin
and delete frames through the same patch as the channel. A thread is a unit (DAT-1): a parent
with live replies is kept as a tombstone with its content and metadata emptied, so the thread
stays listed, followed and repliable, and retention removes root and replies together once the
newest of them is past the period. An erased person's answered roots become tombstones the
same way. `also_to_channel` marks a reply `metadata.also_in_channel`; the channel lists it with
a *Replied to a thread* line that opens the thread on it, and it notifies like a channel
message. Scheduled messages carry `thread_parent_id` and `also_in_channel` (migration 77) and
deliver as replies, failing with `thread_gone` when the thread no longer exists.

### [CS-081] Sending never loses work ✅ shipped
A failed send kept its row but *Retry* dropped its files, a thread could not retry at all, and
a refetch while a row was failed removed it with its text. Composer files were cleared on
switching channel while the draft text stayed, and a failed upload was dropped silently at
send. A failed scheduled message looked like it was still waiting, and both *Cancel* and
*Reschedule* answered an error. Forwarding quoted the original, so its mentions notified
again.

A failed send now also lands in an unsent store keyed by channel or thread, merged into the
list and the thread panel, so a refetch cannot drop it; *Retry* resends with the same client
id and files, *Discard* puts the text into that composer's draft and the files back in its
tray. Composer trays are a store keyed by channel, conversation or thread: uploads keep going
while another channel is open, and a failed upload keeps its file and reason and blocks
*Send* until it is retried or removed, named by its cause (the connection dropped, the server
did not answer). A row not yet on the server offers no reactions, thread, pin or save, which
would refer to an id the server never saw. A failed scheduled message can be deleted,
rescheduled (queued again) or sent with `POST /scheduled-messages/{id}/send`, which answers
the reason when delivery is refused; *Scheduled* shows it with *Send now* and *Remove*. A
forward sends `forwarded_from` (formerly `copy_attachments_from`), recorded as
`metadata.forwarded_from`, and the server reads mentions and broadcasts only from the lines
outside the quote.

### [CS-082] Unread, Activity and the badge agree ✅ shipped
A mention in the channel already open still left a badge and an unread Activity row, reading
a channel also cleared its thread mentions while reading a thread cleared nothing, and thread
replies counted toward the channel's unread even when they were never shown there. The app
icon badge flipped between one workspace's count (push) and the total (the app), a realtime
mention from another workspace could land in the open one's lists, and a channel always
opened at the bottom, with no divider on a cold load.

One rule now, written down in `docs/frontend.md`: a channel notification clears when the
channel is read, a thread notification when the thread is read, and the message on screen
counts as read. Reading a channel, a conversation or a whole workspace marks only its channel
notifications read; `POST /threads/{id}/read` marks that thread's and always announces the
new state. A reply counts toward the channel only when it is also sent to the channel. A
message that arrives in the channel or conversation open in a focused window is read up to
the newest delivered message, debounced per channel. Realtime read state and new messages
for a channel that belongs to another workspace leave the open workspace alone, and push
`badge_count` is the total across workspaces. `GET /channels/{id}/messages?mark_read=true`
answers `last_read_before`, so a cold load opens on the first unread with the *New* divider,
and *Jump to first unread* shows while the divider is above the view.

### [CS-083] Notifications that arrive once, where they should ✅ shipped
*Email me what I missed* was queued only when no push device accepted the notification, so a
push the service took but nobody saw never became an email, and the digest dropped everything
the moment the person had any socket open, read or not; its link opened `/app`. Push was held
back whenever any socket was open, including a tab left in the background for hours. A pause
silenced the push for a huddle ring but not the ring the gateway delivers, and the pause menu
did not say which workspace it paused. A webhook posts under its creator's id, so the creator
was never notified of it, and a notification about a bot message was titled with the
creator's name. The in-tab desktop notification switch had no control.

A mention or DM with email on is queued once per person and message (a unique index), whatever
happened to push. The sweep drops the rows whose Activity notification has been read and
sends one digest per person and workspace for the rest, claiming the rows and queueing the
email in one transaction, with a link to the message when there is one and to the workspace
otherwise. The client reports `activity` over the socket — active while the page is visible
and has had input in the last two minutes, idle as soon as it is hidden — and the gateway
keeps a per-person hash of connection expiries refreshed on its heartbeat; push is held only
while one has not expired. Reporting hidden at once is what makes a phone's background socket
harmless: how long the browser keeps it no longer matters to push. A ring to a paused person
carries `quiet` and the gateway drops it, while the `Call` row still lands in Activity; the
pause menu reads *Pause notifications in {workspace}*. A message with `metadata.bot.hook_id`
excludes nobody as its author, and every notification about a bot message carries the bot's
name. *Preferences → Notifications* gains *Desktop notifications while the app is open*, and
the in-tab notification takes its channel as its tag, as the push does, so the two replace
each other.

### [CS-084] Reconnecting, presence and new versions ✅ shipped
After a laptop slept, the socket waited out its backoff — up to thirty seconds — and a socket
the sleep left half-open still looked open until the server's heartbeat gave up on it.
Presence was written for the workspaces a person belonged to when the socket opened, so a
workspace joined later showed them offline until they reconnected. The README promised a
replay of 10 000 events while the gateway stopped at 1 000, and the fallback refetch left
unread counts, pins and the sidebar stale. After a deploy an open tab still ran the old
bundle, and a lazy page or the emoji picker asked for chunks the new image no longer had.

The client reconnects at once on `online` and when the tab is shown with a closed socket, and
probes one that still looks open with a `ping`, replacing it if nothing comes back within two
seconds. `subscribe` marks the person online in that workspace before the roster is read and
adds it to what the heartbeat refreshes and the disconnect clears. The stream keeps 10 000
entries for the worker's sake (about 0.8 KB each, measured, so 8 MB for a busy workspace) and
a client is replayed at most 1 000; the README now says both, and the gap fallback
invalidates every key a missed event could touch. nginx serves `index.html` and
`version.json` uncached; the client compares `version.json` with the build it is running when
the tab returns, the network does and every ten minutes, and offers *Reload*. A
`vite:preloadError` reloads once (guarded through `sessionStorage`, so a chunk that is really
missing surfaces instead of looping), and the release image copies the previous release's
chunks in beside its own, listed in `release-assets.txt` so they last one release and do not
pile up.

### [CS-085] Archive, export and retention that say what they did ✅ shipped
Archiving a channel only hid it from the sidebar: the composer stayed, posts, reactions,
scheduled messages and webhooks still landed, nobody else viewing it heard, and there was no
way back. An export without DMs still listed the files posted in them, and ignored its own
date range for files. The retention job added each workspace's purge to one running total and
audited that total, so every workspace's row also counted the ones purged before it.

`authz::can_post` refuses an archived channel and `require_not_archived` guards reactions and
incoming webhooks; the scheduled executor fails such a message with `channel_archived`.
Archiving (`DELETE /channels/{id}`) and the new `POST /channels/{id}/unarchive` share one
transaction that flips `is_archived` only if it changes, posts a system line
(`channel_archived` / `channel_unarchived`) and stages `channel.updated`; the audit log gains
`channel.unarchived`. The client patches the open channel from that frame, so the composer
becomes an *Archived* bar with *Unarchive* for workspace and channel admins, and the person who
archives stays in the channel instead of being sent to `#general`. *Browse channels* lists
archived channels to read, without *Join*. `files.jsonl` joins each file to its message's
channel and applies the same DM filter and `since`/`until` as `messages.jsonl`. The purge
counts each workspace on its own, audits that, and adds it to the run's total only for the log
and the metrics.

Checking it live turned up an older gap: opening a channel you are not in sends `channel.join`,
which the gateway refuses, but the client remembered the channel as joined, so after *Join
channel* it never asked again and the channel stayed silent until a reconnect. A successful
join now calls `rejoinChannel`, which forgets the refused id and sends it again, and refetches
the messages the preview could not hear.

### [CS-086] Getting people in ✅ shipped
An instance without SMTP said *Invite sent* and the link existed only in a log line. An invite
link signed in through SSO forgot the invite on the way to the provider, so a new SSO user
landed in no workspace. *Forgot password* sent a reset to people who had never set a password
(the invited but unregistered, who it could not let in, and SSO accounts), and the reset
spent its link before checking the new password, so a typo of a short password burned it.
Pending invites could not be seen or revoked in the app.

Creating an email invite returns its `invite_url` and `email_sent`; `can_send_email` is false
for an empty `SMTP_HOST`, which is now how an instance runs without email. A pending email
invite's link can be fetched again (`/invites/{id}/link`), minted from the invite's own expiry
so revoking it still ends every copy. *Members* shows the link after inviting and a list of
pending invites with *Copy invite link* and *Revoke*. `/auth/oidc/start?invite=` stores the
link token with the pending login in Redis; the callback redeems it for the account that came
back, which SSO activates if it was still pending, and lands on the workspace — or back on the
invite page when the provider's address is not the invited one. `forgot_password` returns
whether the account is still waiting on an invite, and the route re-sends that invite;
password-less accounts get a note about SSO instead; `reset_password` validates before it
consumes the token.

### [CS-087] A photo that shows everywhere ✅ shipped
An account photo was uploaded as a file of whichever workspace was open, so the others got
`403` for it and that workspace's file retention deleted it with its old files. `is_avatar`
made the file readable inside its own workspace by matching `users.avatar_url`, which is the
one place an account photo was never needed alone.

`POST /users/me/avatar` takes the photo itself: sniffed, decoded and stripped of metadata like
any image, shrunk to 720 px when wider, and stored as `avatars/{user_id}/{uuid}.{ext}` with no
`files` row, which is what keeps retention, file search and attachments away from it. It is
set on the account in the same call and the previous object is deleted, as it is when
`PATCH /users/me` replaces or clears a photo and when an account is erased, so no orphan is
left behind. The download route reads the owner out of the key and lets through the owner
and anyone who shares a workspace with them. `is_avatar` now only matches workspace photos,
which stay workspace files (CS-076). The move of existing photos needs the object store, so it
is a worker start-up task rather than a SQL migration: it copies each account photo still
under a workspace prefix, swaps the URL only if it has not changed meanwhile, and leaves the
original to its workspace's retention; it runs to nothing on the next start.

CI caught a race in *Edit profile* on the way: with the profile query not yet enabled the
fields rendered empty, and the profile's arrival reset the status a person had started to
pick. The form now waits for the profile, as its *Save* button already did.

### [CS-088] A Slack import that keeps what it found ✅ shipped
The import made Slack's guests full members and skipped every deleted account with no address,
taking its messages with it. Archived channels came in open, reactions knew fifteen standard
emoji and left every other one as text, and an import that was running when the worker
restarted said `running` for ever, with nothing to start it again from.

`is_restricted` and `is_ultra_restricted` users join as guests. A deleted account is created
suspended — under `slack-<id>@deleted.invalid` when the export kept no address — so its messages
keep an author and a name, and nobody can sign in as it or claim it through an invite; an
existing account matched by email is not touched. A channel archived in Slack is archived once
its messages are in, and on every re-run; one merged into an existing channel stays open and
the report says why. Reactions resolve through `emoji_shortcodes.tsv`, the emoji-mart set the
composer uses, generated from `@emoji-mart/data` with its aliases and skin tones, and anything
else keeps its `:name:`, which is how a custom emoji renders; a name that is neither is reported
once. The worker beats `slack_imports.heartbeat_at` every 30 seconds around a run and, before
each claim, fails `running` rows silent for five minutes. Since a failed run keeps its archive,
`POST …/retry` puts it back to `pending`, and the import's idempotency turns the second attempt
into a resume.

## Wave 27 — What the second survey found ✅ shipped

### [CS-089] Gone means gone: SSO, erase, demotion, workflow links ✅ shipped
A survey of 3.6.0 found four ways to keep what had been taken away. `link_or_create` returned an
account found through its `oauth_accounts` link before looking at its status, so a suspended or
erased person signed in through the provider got an access token for its whole lifetime. A hard
erase kept an answered message as a tombstone but left its `message_edits`, so every earlier
version of the text was still there, along with the person's files (objects included), reactions
and the rest. The hook executor's `still_acting` asked whether the creator was active, a member
and able to read the channel, not whether they still held the role the hook needed. And a
taken-over workflow kept its `webhook_token`.

`link_or_create` refuses a suspended account whichever way it found it, and erasing one deletes
its SSO links. The hard erase moved from `MessageRepo::erase_author` to
`ExportRepo::erase_writing`, one transaction that removes the notifications quoting the person's
messages, their pending mention emails, every edit of their messages, their reactions, poll
votes, list comments, scheduled messages and *Later* items, then tombstones or deletes the
messages as before; `files::service::erase_uploads` then deletes their stored objects and file
rows. `removed` in the response and the audit row counts each. `authz::hook_still_acting` adds
`can_manage_hook` to the creator check and stops a hook with `Stopped::Demoted`; the executor and
the incoming webhook use it. Taking over a workflow mints a new token, and
`POST /workflows/{id}/rotate` (*New URL* in the editor, `workflow.link_rotated` in the audit log)
mints one on demand. The ticket said the old URL would answer 404; it answers 401, as any unknown
token always has.

### [CS-090] A Slack import that respects what is already here ✅ shipped
CS-077 stopped a private Slack channel merging into a public one, not into a private one: a
private Slack `#hr` landed in the local private `#hr`, its Slack members were added, and both
sides read each other's history. CS-088 left a merged channel open when Slack had it archived,
but the mapping that run recorded sent the channel down the reuse path on any later run, and
that path queued every mapped archived channel for archiving. And someone who had left Slack,
imported suspended with no password, came back from an unsuspend as an active account nobody
could get into: login refused it, *Forgot password* sent an SSO reminder, an invite found the
account already there.

`place_channel` merges only public into public; anything else takes `<name>-slack`, and the note
says a private channel never joins one already here. Migration 80 adds
`slack_channels.created_by_import`, `load_existing_mappings` reads it into `created_channels`,
and the reuse path archives only a channel the import made. `AuthRepo::reactivate`, used by the
admin *Activate* and SCIM `active: true`, sets an account with no password and no
`oauth_accounts` row to `pending`, where the invite flow finishes it.

### [CS-091] An archived channel is read-only all the way ✅ shipped
CS-085 closed posting, reacting, scheduling and incoming webhooks in an archived channel and
left the rest: editing, deleting and pinning a message, its link previews, poll votes and
closing, file deletion, renaming, members and their roles, bookmarks and huddles all still
wrote. And an archived private channel had no way back, since the sidebar leaves archived
channels out and *Browse channels* listed public ones only.

Every one of those writers calls `authz::require_not_archived` after its permission check, so
the refusal is the same 403 in each. The client reads `is_archived` off the open channel
(`useChannelArchived`) and drops the controls: message actions lose reacting, pinning, editing
and deleting, reaction pills and poll options go inert, and the header, members panel and
bookmark bar lose their writers. `list_browsable_channels` adds archived private channels the
caller is a member of, ordered under the archived public ones, and opening one lands on the
archived bar with *Unarchive* for its admins.

The on-screen mention E2E turned up a race on the way: the messages query resolves only after
`settleChannelNotifications`, so a `message.new` arriving between the GET and that settling found
no cache, and `patchChannel` dropped it while the page it was waiting for had been read before
the message existed. `message.new` now invalidates the channel's messages when there is no cache
yet, which refetches an open channel and leaves one nobody is looking at alone.

### [CS-092] Read state that matches what you read ✅ shipped
The read position is the message the *New* line is drawn after, and three writers each had their
own idea of it. `mark_workspace_read` took the channel's newest message, a thread-only reply
included, which the list never finds, so it paged back to the start of the channel looking. The
conversation read route moved the counters and left the position where it was, so a DM opened at
an old line. And a mention in a reply also sent to the channel kept its notification after the
channel was read, because reading a channel cleared only notifications with no thread, which is
also what the mention email checks before it goes out.

Both writers now take the newest message the channel shows, top level or sent to the channel,
not deleted: `mark_workspace_read` per channel, and `mark_read` at or before the message it is
given, so a client cannot leave it on something the list does not show either. DMs read through
`POST /channels/{id}/read`, and the conversation route is gone; a conversation's list asks the
first page to mark it read as a channel's does. The notification for a reply sent to the channel
records `in_channel`, and both channel reads clear it, so the digest finds it read. For a
position written before this, or a message deleted since, unread counts carry `last_read_at` and
the first page `last_read_before_at`: once a page reaches back past that time without finding
the boundary, the list stops and draws no line. `/location` looks a message up with `find_root`,
so a deleted root that still has replies opens its thread, and keyword matching gets the
forwarder's own words, as mentions do. *Mark all read* also refetches the unread counts, which
had kept the old position for up to half a minute.

### [CS-093] A failed send stays where you sent it ✅ shipped
CS-081 kept a failed message in the channel and the thread panel, and three paths still lost
one. A reply from a *Threads* card failed into the thread panel's cache, which the card does not
read. When the request timed out after the server had saved the message, `message.new` dropped
the unsent copy first and `onError` kept it afterwards, and `withUnsent`, deduping by id, could
not see that the delivered row (keyed by the server's id) was the same message. The unsent
store lived in memory, so a reload lost everything in it; and scheduling sent only the files
that had finished uploading, then cleared the tray.

The card renders `useUnsent(root.id)` under its replies with *Retry* and *Discard*. It still sends
with `mutate`, not the `mutateAsync` the ticket named: the failed reply carries its text and
*Discard* puts it back in the draft, as in the panel, so handing it to the composer as well would
show it twice. A session-wide set of delivered client ids, filled by `message.new` and by
`onSuccess` through `deliver`, makes `keep` ignore a message the server already has, and
`withUnsent` dedupes on `client_message_id` too. The store saves to `chat_unsent` in local
storage on every change and reads it back at start; `useUnsent` shows only the current user's,
so another account on the same browser does not see them. Attachments are already uploaded,
so a kept message refers to its files by id and no file content is stored. `handleSchedule` refuses a
tray with a failed file in the words sending uses.

### [CS-094] Addresses, workspace photos and hooks that keep working ✅ shipped
Three leftovers that each broke something a while after it worked. Nothing but SSO lowercased an
address, so an invite to `Ana@Firma.com` stored that spelling, the provider's `ana@firma.com`
missed it in `find_by_email`, and SSO refused or made a second account; a password sign-in in
another case failed too. A workspace photo went through `/files/upload` as an ordinary file,
readable only because `is_avatar` searched every profile for its key, and the workspace's file
retention deleted it with the old attachments, the problem CS-087 fixed for account photos. And
a hook switched off because its creator left or lost the channel could only be deleted and made
again.

Migration 81 refuses to run while two accounts differ only in case, naming both, and otherwise
lowercases users and invites and adds a `CHECK (email = lower(email))` to each; the existing
unique index then covers case. `AuthRepo` lowercases in SQL on every insert and on
`find_by_email`, and invites are stored lowercase. Workspace photos go through
`POST /workspaces/{id}/profile/avatar`, the account photo's `avatar::store` with the workspace
in the key, `avatars/{user}/{workspace}/`; the download checks membership of that workspace,
`forget` only deletes a key of the workspace it is asked about, so clearing a workspace photo
never removes the account's, and `avatar::migrate` copies existing workspace photos on the
worker's start. Erasing an account deletes its workspace photos too. `is_avatar` is gone, so a
file uploaded the old way is a draft again. `PATCH /hooks/{id}` with `is_active: true` checks
what creating that hook would (`require_hook_maker`: the type's role and every bound channel),
refuses a slash command whose name was taken meanwhile, and hands the hook to the caller, which
is what keeps it on the next time `hooks_to_fire` checks its creator.

### [CS-095] Push to the right device, from the right server ✅ shipped
Push is held while a session is active, and three things made that rule miss. The gateway's
heartbeat renewed `active:user:{user}` whatever the socket did, and a dead socket is noticed only
after the 90-second pong timeout, so a laptop shut mid-use held push to the phone for two to two
and a half minutes. `unread_count_everywhere` counted every unread notification, the app only
those of workspaces the person is in. And the event bus did not say which server a frame came
from, so a desktop notification from a second instance located its message through the current
one's API, got 404 and called it deleted.

The heartbeat now goes through `renew_activity`, which renews the connection's entry when a frame
arrived within the last interval and removes it when none did — removing, not just leaving it to
expire, is what brings a mention to the phone within about a heartbeat. `lib/activity.ts` goes
idle on `pagehide` as it already did on hiding. The badge query joins `workspace_members`.
`globalEventBus.emit` takes the instance URL the `WebSocketClient` was built for, handlers get
it as a second argument, and `useOpenMessage` takes an optional instance to locate through;
navigating to the message's workspace then switches the active instance as any workspace
switch does.

### [CS-096] The survey's small things ✅ shipped
Eight smaller findings from the survey. Six held and are fixed; two were dropped.

Fixed:
- **Guest huddles.** A DM huddle checked only that the partner was in the workspace. It now goes
  through `require_reachable`, the rule a conversation is opened by, and so does inviting into
  a huddle, which skips an invitee the caller could not message.
- **Channel names in search.** `/search` returns `SearchHit` (a `Message` plus `channel_name`)
  and `FileSearchHit` gained the same field, both from one `channel_names` lookup over the page's
  channels. `SearchPanel` labels a hit by it rather than by the sidebar's channels, so a public
  channel the person is not in is named too.
- **A deleted thread with no replies.** `find_root` already hid a deleted root with no replies;
  `thread_root` turned that into 422, the answer for a parent in another channel. It is 404 now,
  and `ThreadPanel` swaps the composer for *This thread was deleted* when `isClosedThread`
  holds: the root is deleted, nothing is loading and no delivered reply is left.
- **Export ranges.** `message_edits`, `reactions`, `polls` and `poll_votes` take the message's
  `created_at` against `since`/`until`, as messages do.
- **Invite email.** `email_sent: bool` became `email_status`: `sent`, `not_configured` or
  `failed`, which is now possible only when queueing to the outbox fails. *Members* words each
  through `inviteMessage`.
- **Threads view composer.** The card had neither scheduling nor *Also send to*. It now passes
  `scheduleTarget`, the workspace and instance to `MessageInput`, and sends `alsoToChannel` from
  a checkbox worded as the panel's.

Dropped:
- **Huddle Activity under a pause.** Writing the *Incoming huddle* row before the pause check
  is the rule every notification follows. A mention or a DM under DND also lands in Activity
  and only the push is held, and manual QA 8.5 asks for exactly that for a ring.
- **Presence on joining.** The claim does not hold. Opening the new workspace sends
  `subscribe`, which adds it to the connection's presence set, writes presence there and
  publishes `presence.changed` to its members at once.

### [CS-097] A workspace icon everyone sees, and that stays ✅ shipped
CS-094 gave workspace photos their own storage place and left the workspace icon for later.
*General* uploaded the icon through `/files/upload` and saved its URL. The file had no message,
so `require_file_access` treated it as the uploader's draft: every other member got 403 and a
broken image. As a row in `files` it was also within reach of retention, and a replaced or
removed icon stayed in storage.

`POST /workspaces/{id}/icon` (admin) stores the icon under `icons/{workspace}/` through
`workspace::icon`. It reuses the photo pipeline, `avatar::shrink` and `avatar::image_field`,
which were split out of `store` and the profile routes. The download route serves an `icons/`
key to members of its workspace. The upload, a `PATCH` that changes `icon_url` and a hard delete
call `icon::forget`, which deletes only a key of the same workspace. `icon::migrate` runs after
the photo migration on the worker's start and copies each `/api/files/download/` icon outside
`icons/` into place.

## Wave 28 — What 4.0.0 needs ✅ shipped

### [CS-098] A project people can find ✅ shipped
Feedback on 3.7.0 found the repository had no description, website or topics, so it did not
come up in GitHub search, and that the README's image example named 3.3.0 while 3.7.0 was out.
There was also no page that showed what the app looks like.

`site/index.html` is the homepage: one static page with no build step and no third-party
requests, in the app's own palette with light and dark themes. It covers what the project is,
the features, the stack, how to run it, and what differs from Slack. `pages.yml` publishes it
to GitHub Pages from `main` and, on a pull request, checks that every local link resolves. The
app is drawn in HTML rather than shown in screenshots. A screenshot shows a real instance's data,
needs a copy per theme and goes stale with every change to the interface; the drawing follows
the theme and stays sharp at any size. The README, the RUNBOOK and `.env.example` now point at the
latest release instead of naming one. CONTRIBUTING says so, and that a change a team would notice
updates the README's *Features* and the homepage. The repository's description, website and
topics are set in its settings, not in the code.

### [CS-099] Away, on purpose and when idle ✅ shipped
Presence came only from whether the gateway held a socket, so a laptop left open overnight
showed green, and nobody could say *I am away* without signing out. The client already
reported input (`activity` frames, CS-095), but only push routing used it.

`users.manual_away` (migration 82) is set with `PUT /users/me/presence` or the new `/away`,
which replaces the comment in `commands/builtin.rs` that had ruled `/away` out. The gateway
now works out `online` or `away` for a connected person. They are away if they chose it, or if
`last_active:user:{id}` is more than eight minutes old. The client reports idle two minutes
after the last input, so that is about ten minutes without input. Each connection does this
on connect, on every `activity` frame and on every heartbeat. `SET presence:status:{id} … GET`
means a change is announced once, however many connections or nodes see it. The API's
`presence.recompute` is handled only by a node holding one of the person's sockets.
`presence.batch` carries each member's status. The frames' status is now a typed `Presence`
enum, so the generated TypeScript says `"online" | "away" | "offline"`. `presence.changed` now
also reaches the person themselves, which is how their other devices and their own dot
follow. The frontend already drew an amber dot for `away`; *You* gained *Set yourself
away / active* and the dot on your own avatar.

The ticket named the states `active`/`away`/`offline`. The wire already said `online`, and
the client already handled `online`, so the names stayed as they were.

### [CS-100] Stored secrets get a key of their own ✅ shipped
Connected apps' client secrets and tokens and every TOTP secret were sealed with a key hashed
from `JWT_SECRET`, and the setup token was an HMAC under it. Rotating the session secret, the
first thing to do when it leaks, made every connected app unreadable and locked everyone with
two-factor out.

`SECRETS_KEYS` is a list of `id:base64` 32-byte keys; the first seals, any listed one opens.
The API and the worker refuse to start without it, or with a key of the wrong length.
`sealed/` is now the one sealing module: `seal` returns the key id with the ciphertext, each
table stores it beside the nonce (migration 83), and `open` uses the key the row names and
fails with that id when the list no longer has it. TOTP uses the same module with its own
purpose, and the setup token is an HMAC under a key derived from the current one. After this,
`JWT_SECRET` signs sessions and nothing else, which is what CS-101 needs to replace it.

The ticket had the worker re-seal in the background, in batches. The API does it on start,
straight after migrations, instead. Every secret is one row per app or person, so it takes
milliseconds. Doing it before the API serves means no request ever meets a value on a key that
is about to go, and an instance upgraded from 3.7.0 is fully converted before anybody uses it.
A value with no key id is one 3.7.0 sealed: only the startup re-seal opens it, with
`JWT_SECRET`, and at runtime it is an error rather than a second code path. Each update is
conditional on the key id it read, so two replicas starting together do not overwrite each
other. A value neither key can open is logged by name and left alone. The RUNBOOK has the
upgrade note and the three-step rotation.

### [CS-101] Sessions signed with EdDSA, with keys that rotate ✅ shipped
Sessions were HS256 under `JWT_SECRET`, and the realtime gateway held that secret to verify
them, so anybody who could read the gateway's configuration could mint a session for an
instance admin. There was one key and no way to tell which key had signed a token, so
rotating it signed everybody out. The ROADMAP had deferred this on 2026-09-02 until a security
review asked for it, and the feedback on 3.7.0 did.

`shared_common::session_keys` holds both halves. `SigningKeys` parses `JWT_SIGNING_KEYS`, a
list of `id:base64` Ed25519 private keys in PKCS#8 DER (what `openssl genpkey -algorithm
ed25519 -outform DER` writes). It signs with the first and writes its id into the token's
`kid`, and it derives every key's public half, so the API verifies its own tokens without a
second setting. `VerifyingKeys` parses `JWT_PUBLIC_KEYS`, the same ids with SubjectPublicKeyInfo
DER, which is what `openssl pkey -pubout` writes. It looks the key up by `kid` and checks with
EdDSA only. A token with another algorithm, no `kid` or an unlisted one fails before its
signature is checked. The gateway is given `VerifyingKeys` and nothing else. The API logs the
gateway's line on start, because deriving a public key by hand is the step most likely to go
wrong.

Keys are single-line base64 rather than PEM, because a multi-line value does not survive a
`.env` file or a Coolify field. Rotation is add, promote, then retire after
`REFRESH_TOKEN_EXPIRY`: a refresh re-signs with the current key, so an active session moves
to the new key within one access-token lifetime, and a dormant one stops needing the old key
once its refresh token expires. Nothing verifies with `JWT_SECRET` any more. The API reads it
only for the CS-100 re-seal, and the worker and the gateway do not take it at all. HS256 is
refused rather than accepted for a grace period, so upgrading signs everybody out once. The
alternative was a second verification path kept for the refresh-token lifetime, and an
instance would carry it for good.

### [CS-102] Slash commands that may take their time ✅ shipped
A registered command had three seconds to answer in its HTTP response, and anything slower
was an error in the composer. A deploy, a report or a search cannot answer that fast, and
Slack's contract, the one app authors already know, is to acknowledge and answer later.

`POST /channels/{id}/commands` records an invocation in `command_invocations` before it calls
the app, and the payload gains `request_id` and `response_url`. A body is the answer as
before; an empty 2xx acknowledges, and the composer shows *working on it…* until the answer
arrives. The URL takes five answers within 30 minutes. It carries the invocation id and an
HMAC of it under the `command-responses` key that CS-100 derives from `SECRETS_KEYS`, so the
database holds no token to leak and rotating `SECRETS_KEYS` voids the outstanding ones. The
uses are spent by one `UPDATE … WHERE uses_left > 0 AND expires_at > now()`, so two answers
racing for the last use cannot both win. Unknown, forged, used up and expired are all a 404,
because the app can do nothing different about any of them.

An `in_channel` answer is a bot message like an immediate one, and `replace_original` edits
the message that invocation posted. An `ephemeral` one existed only as the HTTP response
before; now it is a `command.response` frame on `events:command`, which the gateway sends to
the caller's sockets and nobody else's. An `in_channel` answer sends one too, with no text,
so the caller's *working on it…* clears.

The three seconds stay, because the person is waiting on that request. A connection error, a
timeout or a 502–504 is retried by the worker, not the API, after 2 and 8 seconds with ten
seconds each, so a slow deploy of the app does not lose the command; the rows are claimed with
`FOR UPDATE SKIP LOCKED` and a 60-second lease, so two workers never call twice and a worker
that dies mid-call leaves the row to the next. Every attempt carries the same
`X-Chat-Request-Id`, which is what lets an app that did the work but answered too slowly drop
the repeat. A 500 or a 4xx is not retried: the app answered, and calling again could run the
command twice.

### [CS-103] Apps with bot users and a Web API ✅ shipped
Integrations were separate parts: an incoming webhook posts to one channel, an outgoing
webhook and a slash command call out, and a workflow runs steps. None of them could read a
channel, answer in a thread or look a person up, so the small internal tools a team builds on
Slack had nothing to stand on.

An app is a `bot_apps` row with a bot user, a `users` row with `is_bot` set, no password and
an address under `bots.invalid` that nothing which starts from an address can find. The token
is `cbot-` and 32 random bytes, stored as its SHA-256 like the SCIM tokens: there is nothing to
guess, and every request looks it up by value. The bot is a workspace `member`, so the rules
that already govern a member govern it, and `WorkspaceMember.is_bot` adds the one difference
that matters: it needs explicit channel membership even in a public channel, the way a guest
does. `chat:write.public` lifts that for posting only.

The Web API is the existing API rather than a second set of routes. The risk of that is a bot
token reaching a route nobody meant it to, so the default is closed: `auth_middleware` admits
the token, but the `AuthUser` extractor every handler already takes refuses it. A handler
opens to bots only by taking `bots::Caller` and naming a scope, and the OpenAPI test makes the
`bot` tag and the scope travel together, so the documentation cannot claim a route the code
refuses or miss one it allows. Twelve routes take a bot token: post, edit, delete, thread,
history, reactions, upload, channels, members, DMs and `/bot-apps/me`.

Every successful write is audited as `bot_app.called` with the route template, by a layer
rather than in each handler, so a route opened to bots later is audited without anyone
remembering to. Writes already had per-user budgets, which for a bot user are per token;
reads by a bot get a budget of their own. An app's slash commands and webhooks carry its id
and go with it. Removing an app suspends the bot user rather than deleting it, so what it
posted keeps its author.

### [CS-104] Events for apps, over HTTP or a socket ✅ shipped
A bot from CS-103 could act but not listen: the only thing that called out was an outgoing
webhook, bound to channels by an admin, carrying new messages only and retrying without saying
so. A bot that answers a mention, watches reactions or welcomes people had nothing to
subscribe to, and an app behind a firewall could not be reached at all.

The events come from the workspace streams, read by a consumer group of their own in the
worker, so nothing in the request path changes. Two events had never been in the streams:
`channel.created` was not published, and `channel.updated` (which carries archiving) went only
to pub/sub. Both are now durable; the gateway already handled one and ignores the other.
Whether an app hears an event is decided when the stream entry is read, against the app's
subscription, its scopes and its bot's membership of the channel at that moment, which is what
makes *an app never hears about a channel it is not in* true without a second check later.
`channel_created` is the exception, for public channels only, because no app could ever be in
a channel that did not exist.

Postgres is the queue, not Redis. Each event becomes an `app_deliveries` row with an id derived
from the stream event and the event type, unique per app, so a stream redelivery after a worker
dies queues nothing twice, and the stream entry is acked only once the rows are written. Both
transports read the same table, which is what makes a restart of either lose nothing: an
unacknowledged row is leased, and a lease runs out. Order per channel comes from claiming only
the oldest undelivered row per app and channel. That puts a failing event in front of the rest
of its channel for up to an hour, which is the price of the ordering the ticket asked for; the
rows behind it expire with it, and the app is shown failing with the last error until something
gets through.

Over HTTP the request is signed like an outgoing webhook, with a signing secret sealed under
`SECRETS_KEYS` rather than kept in plain JSON as the hooks' are, and a URL is saved only after
it echoes a signed challenge, so a typo fails at the form rather than for an hour. Socket mode
is in the gateway, which already holds sockets and talks to Postgres. `connections.open` hands
out a one-use ticket good for 30 seconds, so the long-lived `capp-` token never travels in a
URL. Each gateway node claims rows only for the apps with a socket on it, with a three-second
lease that doubles as the ack window, and shares them out between the app's sockets; a node
that dies takes no events with it, because its leases run out and another node claims the
rows. Revocation is a row going away: replacing or revoking the token, turning socket mode off
and removing the app all delete the app's `app_sockets` rows, and the node that holds the
socket notices within two seconds, says why and closes it. A slash command owned by an app in
socket mode is queued on the same table instead of being called, which is how an app with no
public URL has commands; it is refused straight away when the app has no live socket rather
than leaving the person waiting.

### [CS-105] An app directory ✅ shipped
What a workspace had connected was spread over four places: connected apps in one section,
webhooks and slash commands in *Integrations*, workflows in their own panel, and the
workspace's own apps above the connected ones. None of them said in one place who added
something, what it may do, or whether it still works.

*Workspace settings → Apps* is now that place, fed by one route that builds the listing from a
query per kind rather than a view or a table of its own, so nothing has to be kept in step when
an integration is added or removed. What each thing may do is written on the server, in plain
words: a bot app's scopes through the same text the form shows, a hook's from its type and the
host it sends to, a workflow's from its trigger and its kinds of step. The server is the one
place those words live, so the consent step, the app page and the listing cannot drift apart.
Health reuses what was already stored: a hook's `disabled_reason`, an app's failing state from
CS-104, a workflow's last run.

The listing is for every member, which raised what a member may learn from it. The rule is the
one the channel's *Integrations* section already follows: a member sees what touches a channel
they can see, connected apps and bot apps (both were already visible to members), slash
commands that work everywhere, and what they added themselves. A channel they cannot see is
counted, not named, so a workflow posting into a private channel shows as touching *1 private
channel you are not in* and a webhook only into it does not show at all.

Consent is in the client, before the call that makes a token or a connection: a new app lists
its scopes and gets a token only once an admin agrees, a scope it did not have asks again, and
a connected app is set up only after the admin has read what it will see for each person who
connects. Taking a scope away does not ask. A member who wants something asks for it in the
directory, which writes a `system` notification for every admin and owner, under a rate budget
of its own so a request cannot be used to flood them.

### [CS-037] SFU for large huddles ✅ shipped
A huddle was a mesh: everybody sent their audio and video to everybody else, so each person's
upload and CPU grew with every other person, and a call stopped working somewhere between six
and eight. Four PRs added LiveKit for the calls above that. The mesh stays, because the two-
and three-person calls most huddles are need no media server at all.

**Tokens, not a second permission model.** LiveKit runs beside the stack from its own compose
file, on the host network as coturn does, and only checks signatures.
`POST /huddles/{id}/sfu-token` runs the same check the gateway runs on `huddle.join`, through
one function both call, and signs a ten-minute token for one room and one person. Without
`LIVEKIT_URL` the route is 404 and every huddle stays on the mesh.

**One huddle, two transports.** `MeshManager` and `SfuTransport` both implement
`HuddleTransport`, and `HuddleController` sees only the interface. Mute, raised hands,
reactions and the huddle history stay on the gateway, so none of them care which transport
carries the media.

**Promotion.** The decision lives in the join script that already counted members: it sets
`huddle:{id}:transport` in the same atomic step, so two people joining at the threshold
promote the huddle once and the gateway sends `huddle.transport` once. `huddle.members` carries
the transport, so whoever joins later goes straight to LiveKit. On the SFU the cap is
`HUDDLE_SFU_MAX_PARTICIPANTS` instead of eight, and the gateway refuses to start with a
threshold of eight or more, because a full mesh could then never move. In the browser,
`Promotion` holds the LiveKit tracks and keeps the mesh playing until everybody it was
connected to is heard over LiveKit, or eight seconds pass, and only then closes the mesh, so
nobody hears a gap. A browser that cannot reach LiveKit keeps the mesh and says so. A huddle
never moves back.

**The ceiling.** The ticket asked for measured numbers. A load test on the staging host would
have measured one two-CPU machine and the upload of whoever ran the load generator: a number
nobody else could reuse. The RUNBOOK keeps what is fixed instead. Every person takes two UDP
ports, so the `50000–50200` range bounds one LiveKit at about a hundred people, which is the
default cap. For the rest it gives the commands and the rule for measuring on your own host.
What was checked on the deployed 4.0.0 is the path: with `HUDDLE_SFU_THRESHOLD=1`, a second
person joining moved the huddle, both browsers joined LiveKit, and audio and video crossed in
both directions. Bringing LiveKit up there found three things the RUNBOOK lacked, and now has:
`ufw` filters the proxy's way to port 7880 on the host network, the DNS name has to bypass
Cloudflare's proxy, and the Coolify Traefik file.

## Wave 29 — A desktop app ✅ shipped

### [CS-106] Does a Tauri shell hold a huddle? ✅ shipped
The plan chose Tauri 2 over Electron for a bundle around a tenth the size and the system's own
web view, and that choice rested on one risk: whether WKWebView on macOS gives a remote page the
camera, the microphone and the screen. A throwaway app on the staging server answered it before
any real code: sign-in survives a restart, a huddle carries voice, camera and a shared screen
both ways on LiveKit, and the in-app sound plays in the background. What was missing, a
notification banner and a Dock badge, is what the app was going to bridge anyway. The spike
also found that macOS asks for the camera on behalf of whoever launched the app, so it must be
tested started from Finder or `open`, never from a terminal.

### [CS-107] A desktop app that opens any server ✅ shipped
The app bundles no web client. Each server the person adds is a webview of its own in one
window, loading that server's own web app, so the app is always the version of the server it
talks to and no API compatibility promise is needed for it. Adding a server checks the address
answers as a Chat Systems instance before saving it. A link to another origin opens in the
system browser, a download is saved instead of navigated to, and a server's page may call only
the commands granted to its own origin at run time, so a page the app shows but does not
control reaches nothing that touches files or a shell.

### [CS-108] One rail, notifications, badge and tray ✅ shipped
The web app's own workspace rail could only show one server. In the app the rail is native,
fed by what each server's page reports through `window.chatSystemsDesktop`: its workspaces,
their icons from that server only, and their unread Activity. A click on the rail is handed
back to the page as a command, so opening or creating a workspace still runs the page's own
code. Every server's page stays loaded with background throttling off, so a server out of
sight keeps its socket, its unread count on the rail and the Dock, and raises native
notifications whose click shows that server and runs the page's handler. Closing the window
hides it to the tray, the app can open at login, and right-clicking the rail hides a workspace,
leaves one, or removes a server.

### [CS-109] SSO that finishes in the app ✅ shipped
Providers such as Google refuse to sign in inside an embedded web view, so *Sign in with SSO*
opens the system browser, and the session has to come back to the app. The app starts the
sign-in with a nonce it keeps; the callback then sets no cookies but hands the browser a code
that lives a minute and works once, and the server's `/sso/desktop` page opens
`chat-systems://sso?code=…&nonce=…`. The app accepts the link only for a nonce it issued, loads
`/sso/complete` in that server's window, and the page trades the code at
`POST /auth/oidc/exchange` for the session cookies there. The ticket put the server in the link;
the nonce replaced it, because the app already knows the server from it and a crafted link can
no longer sign the app in to somebody else's account. The code lives in the issuing server's
Redis, so no other server can redeem it.

Two things the first real use found went in before the release. The rail and the title bar
followed the system's appearance rather than the app's theme, so a light page sat between a
black rail and a black title bar; the page now reports the theme it shows and the app paints
both to match. And the rail grouped workspaces under their server with a divider and a create
tile each, when what a person cares about is the workspace: it is now one list of every
workspace on every server, with the server's name in the tooltip, and a server shows as a tile
of its own only before it has a workspace on the rail. Creating a workspace and adding a server
moved to the *+* menu.

### [CS-110] Desktop builds with every release ✅ shipped
After the Release workflow succeeds, `desktop-release.yml` builds a universal macOS app and the
Windows installer at the tag's version and attaches them, with signed update bundles and
`latest.json`, to the release. It is a workflow of its own because staging deploys only when
Release succeeds, and a failed app build should hold back neither the images nor staging.

The installed app checks the latest release at start and every six hours, downloads in the
background and asks to restart. An update must be signed with the project's key and, through
`requireSignedVersion`, signed for the version it announces, so a tampered `latest.json` cannot
pair a new version number with an older release. The updater is configured only in the release
build's extra config, so an app built from source never replaces itself with a release. CI
builds the app on macOS and Windows for every PR that touches it; the first Windows build found
an import used only on macOS. The app is not signed with an Apple Developer ID or a Windows
certificate yet; the README says how to open it on each system until that decision is made.

## Wave 30 — Make it yours ✅ shipped

### [CS-111] A theme for each workspace ✅ shipped
A theme is four colours kept on the member, in `workspace_members.theme`, so it follows the
person to every browser and to the desktop app, and each workspace they are in has its own.
*Preferences → Appearance* offers seven presets. The four colours become the full set of
tokens for the rail and the channel sidebar, with the text colour picked for AA contrast, and
only the chrome wrapper gets them: messages, dialogs and the workspace and You menus keep the
light or dark mode, because a theme is about telling workspaces apart, not about reading.

### [CS-112] Custom themes, shared themes, and a desktop window in the workspace's colours ✅ shipped
*Custom* edits the four colours with the sidebar behind the dialog changing as you go, and
*Cancel* drops the preview. A theme can be shared as one line of colours and imported back,
and Slack's 8- or 10-colour line imports too, mapped onto sidebar, selected item, presence and
badge. *Surprise me* picks colours whose text passes AA, and a colour that cannot reach AA is
flagged. The desktop app takes the workspace in front's colours through a new `report_colours`
command, granted to server pages like `report_theme`, and accepts only `#rrggbb`: the rail
follows them, and so does the title bar, transparent over the window on macOS and through
`DWMWA_CAPTION_COLOR` on Windows 11.

### [CS-113] Preferences that follow you, and how messages look ✅ shipped
`users.preferences` keeps an account's settings, behind `GET` and `PATCH /users/me/preferences`,
which return every key at its default and refuse an unknown key or value with nothing saved.
They have a route of their own rather than riding on the user, so no user query had to change.
Light, dark or system moved there; a browser whose account has no mode yet uploads the one it
has, once, so nobody's choice was lost on upgrade. *Messages & media* adds a compact layout and
collapsed images and link previews. The ticket's display name or full name choice was left out:
there is no full name to choose.

### [CS-114] Enter to send or for a new line, and where a channel opens ✅ shipped
With Enter set to start a new line, ⌘Enter or Ctrl+Enter sends, in the composer, threads and
edits alike, since they share one `MessageInput`. One function decides each press: an open
picker keeps Enter, and inside a list or a code block Enter adds an item or a line in both
modes. That last part changed what people had: Enter in a list used to send. *Mark as read*
can open every channel at its newest message, without the unread line.

### [CS-115] Time zones and local time ✅ shipped
`users.timezone` had defaulted to UTC with no way to set it, so UTC could not be told from
unset. Migration 90 made unset `NULL`; the app now fills it from the browser at sign-in and asks
once when they later differ. A time zone Postgres does not know is refused. A 12- or 24-hour
clock is a preference, and every time on screen goes through `lib/datetime`. The hover card,
which is the profile card, shows the person's local time, and a DM says when it is early or
late for them.

### [CS-116] Title and pronouns on the profile ✅ shipped
Both are on the account and on each membership, like the name and photo: a workspace's own
value wins, the account's is the default. They are trimmed and bounded in characters, not
bytes. Searching people matches the title too, on the client, because the member directory is
the member list the client already holds; the ticket's backend test for it became a frontend
one. Erasing a person clears both everywhere.

### [CS-117] Text size and typeface ✅ shipped
The size is the root font size, so everything in `rem` follows it, and the arbitrary pixel
classes that would not have followed became tokens on the scale. The typefaces ship with the
app, because the CSP allows fonts only from the server itself, and each is its own CSS chunk,
loaded only when picked. `boot.js` applies the last values from `localStorage` before React
mounts, so a reload does not jump in size; the server's values win once preferences load.

### [CS-117a] Conversations outlive a departure ✅ shipped
A bug found on 2026-11-05. Leaving a workspace, or being removed from it, deleted the person's
rows in every DM and group DM, so the other side kept a DM with nobody in it, and coming back
started a new one. The rows now move to `conversation_departures` and come back when the person
does, with their read position and a recounted unread, so `find_direct` finds the old DM.
`channel_members` keeps meaning "in the conversation now", so fan-out, unread counts and every
membership check stayed as they were. The list carries who left with their account's name and
photo, which the ticket had as bare ids, since the client no longer has them among the members.
A DM with somebody who left refuses new messages; a group DM carries on. Migration 93 rebuilt
the participants lost before the fix from the messages they wrote, but in a group DM only those
no longer in the workspace, since somebody still in it may have left the group on purpose.

## Wave 31 — Signing in ✅ shipped

### [CS-118] Passkeys ✅ shipped
`webauthn-rs` with the host of `PUBLIC_URL` as the relying party, and any port on `localhost`.
A ceremony's state waits in Redis for two minutes and is taken with `GETDEL`, so a replayed or
late answer is refused. A passkey signs in with no email, since it is discoverable and the
device verifies the person, and so it asks for no TOTP code and meets `REQUIRE_ADMIN_TOTP`.
After a password it can stand in for the code, which is why `/auth/login` now says
`totp_or_passkey_required` or `passkey_required`. Adding or removing one asks for the password
or a code first, and an admin's last factor is kept. The ticket's tests needed a resident key
that the soft authenticator cannot hold, so they relax `residentKey` before handing it the
options, after checking the server asked for a discoverable credential. A webview is not
trusted with any server's passkeys, so the desktop app runs the ceremony in the system browser
and comes back through the same one-minute code as SSO; passkeys are added from a browser.

### [CS-119] Sign in with a code sent by email ✅ shipped
One row per account holds the code's hash, so a new code replaces the old one, and a try is
counted before the code is checked, so five tries are five even when they race. The code
stands in for the password only: what follows it is the login's second step, moved into a
function both share, and the code is spent only once that step passes, so a TOTP prompt does
not cost it. A passkey after the code takes the code in place of the password. Asking answers
the same for every address, and a pending or SSO account gets its invitation or an SSO
reminder instead of a code. The switch is the first row of a new `instance_settings` table,
not an environment variable, because the ticket wanted the instance admin to turn it off.

## Wave 32 — What an admin can see ✅ shipped

### [CS-120] Workspace analytics ✅ shipped
The ticket had a table of daily workspace totals beside the member rows; there is only
`member_daily_activity`, one row per member per UTC day they were active, and a day's totals
are sums of it, so leaving guests out works for messages too and nothing has to agree with
anything else. The `analytics` consumer group in `chat-worker` counts from the workspace
stream, which delivers at least once, so the event's id goes into `analytics_counted_events`
in the same statement as the increment and a second delivery adds nothing. To make reading a
conversation count, `channel.read_state` became a durable event. `analytics_backfill.counted_from`
splits the history: the backfill counts what came before it once, under `SKIP LOCKED` so two
workers cannot both do it, and the consumer what came after. System messages, bots and webhooks
are left out, so the numbers are about people.

### [CS-121] Channel analytics and quiet channels ✅ shipped
`channel_member_activity` is written in the same statement as the member row, by chained
data-modifying CTEs, which is what lets the test check that the channels add up to the
workspace. Migration 97 emptied the rollup and moved `counted_from` so the backfill counts both
tables from the start; 4.4.0 was not out yet, so nobody lost numbers. A quiet channel is one
with no message from a person in the period: at first a join or an archive notice counted, and
archiving a channel and bringing it back took it off the list. Archiving a selection checks
every id before archiving any, then archives each through the same function as *Channel
settings*, so each has its audit row and system message. The table took the columns of Slack's
*Channels* tab when it was reviewed against it, *Viewed* among them; Slack has no list of
quiet channels, only an Enterprise API that archives up to a hundred at once.

## Wave 32a — What the third survey found

### [CS-121a] A conversation stays between the people in it ✅ shipped
The ticket kept the topic with moderators, the route's rule at the time. Slack lets anyone in a
channel who may post there set its topic and description, guests aside, so that became the
rule for the panel, `PATCH /channels/{id}` and `/topic` alike: a moderator, or a member of the
channel with the Member role or above who passes `can_post`. A `PATCH` that carries a name, the
posting policy or broadcast mentions is a settings change and still needs a moderator. A `dm`
or `group_dm` refuses every change to its people and settings, leaving included, for its
participants and for admins, with one message, which archive and unarchive now give too:
they used to ask for a moderator first. *Add people* does what Slack does: the DM header opens
the new-message picker with everyone already there, and *Add* opens the group of all of them,
leaving the old conversation as it was. `POST /workspaces/{id}/conversations` returns the group
that has exactly those people and no departures (`find_group`) before it creates one, so adding
the same person twice does not make two groups. The departure rule moved from
`require_posting` into `authz::posting_blocked`, which says why a write is blocked, so the
message route, `invoke`, a command's later answer and the scheduled executor ask the same
question, and the executor can fail a DM to someone who left with `recipient_left` rather than
`not_authorized`. `/invite` and the member route became one function, `membership::invite`,
and `/topic` and the panel another, `workspace::details::update`, each writing the audit row the
route wrote. That function does the whole `PATCH` in one transaction, settings included, and
posts what Slack posts for a new name, topic or description (not for settings, and not for the
same value again), so `/topic` answers with an empty `in_channel` instead of its own bot line.
Every write publishes `channel.updated` with the whole channel instead of `is_archived` alone,
and `applyChannel` puts it into the open channel, so the people already looking at a channel
see the change without a reload; the app-event fan-out reads `channel.is_archived` from it.
Retention on an archived channel is saved and audited without a system message. Trying it
in the app turned up two older faults: the header kept the topic it had when the channel was
opened, because `currentChannel` is a copy taken when it is selected, so `useUpdateChannel`
now writes the answer into it the way `applyChannelArchived` does; and `/invite` answered with
`<@id>`, which nothing renders, so it names the person as a mention token with the name from
their account rather than the label that was typed.

### [CS-121b] Ownership is handed over, never taken ✅ shipped
`create_invite` holds an invite to the inviter's own role, the rule `update_member_role` already
had, and `accept_invite` answers somebody already in the workspace with the membership they
have before it claims a use, then inserts with `add_member_if_absent_tx`, so the link neither
promotes nor demotes and a person in the workspace doesn't use it up. Stepping down and leaving
live in `workspace::ownership`: one transaction locks the workspace row, counts the other owners
whose accounts are active, refuses with "Make someone else an owner first" when there are none,
and moves `owner_id` to the remaining owner who joined first. The ticket asked whether anything
needs `owner_id` to be somebody still there: the Slack import makes its channels and emoji as
`owner_id`, and a channel imported after its owner left would say it was created by somebody
gone, so it moves. Leaving needed the removal inside that transaction, so `membership::detach`
became `detach_in`, which stages, and `Detached::settle`, which cancels the scheduled messages,
dispatches and stands the person's hooks down after the commit. An owner steps down to admin and
no further, and still can't change another owner, which is Slack's rule for owners who are not
the primary one; there is no primary owner here, `owner_id` is only who the workspace names.
For a workspace whose owners are all gone the instance admin gets a *Workspaces* tab, which the
page didn't have: `GET /admin/workspaces` now carries the owners with their account status, and
`POST /admin/workspaces/{id}/owners` makes a member an owner, taking `owner_id` when it names
nobody who is still an active owner, audited as a role change with `instance_admin: true`. The
list query moved from the admin route into `WorkspaceRepo::list_for_instance`.

### [CS-121c] What someone built stops when they lose the right to it ✅ shipped
Wave 27 stopped hooks and workflows with their creator; five things were left out. `invoke` now
asks `authz::command_still_acting` before it dispatches a registered command: the creator's
account is active, they are still in the workspace and still an admin. It checks without a
channel, not with `hook_still_acting`, because a workspace-wide command is called from private
channels its creator was never in, and that is no reason to stop it. A command that fails is
turned off with the reason and the caller gets `unknown_command`; one an app owns answers the
same while the app is off. Turning a hook back on mints a new incoming `token` or outgoing
`secret` inside `HookRepo::enable`, so `PATCH /hooks/{id}` answers `{ hook, secrets }` with the
new value once; the shape changed because the redacted hook alone could not carry it, and
`rotate_hook` and the turn-on share `credential_key`. Apps follow the hooks' rule, which is
stricter than Slack's: `bot_apps` gained `disabled_at` and `disabled_reason`, `stand_down`
turns off the apps the person created, clears the app-level token and deletes the sockets, and
the bot-token lookup, the app-token lookup, `subscribers`, `claim_http` and the realtime socket
queries all skip a stopped app. `POST /bot-apps/{id}/enable` is the admin's way back, with a
new bot token, a new signing secret, no app-level token and the admin as `created_by`, the
same hand-over turning a hook on does. `stand_down` also deletes the link invites the person
made, and keeps email invites, which name somebody else. Apps and invites stop only for a
suspension or a removal, not a demotion: an admin demoted to member keeps their apps, as in
Slack, and their links already carry no role above the one they made them with (CS-121b).
`stand_down` returns `StoodDown`, whose `audit` writes `hook.disabled`, `workflow.disabled`,
`bot_app.disabled` and `invite.revoked`, by the admin who suspended the person or with no actor
when they were removed, so a removal is now audited too. SCIM deactivation already went through
`detach`, so it needed nothing of its own. The two bot-app read routes went to admins; the only
screen that calls them was already an admin's.

### [CS-121d] A Slack import that respects what changed since the last run ✅ shipped
A re-run is now a run that adds what is new and leaves what admins changed. "A channel this run
created" needed a definition that survives *Start again*, which re-queues the same row:
`slack_channels.created_by_run` replaced the `created_by_import` flag, and only a mapping that
names the current run puts a channel in `created_channels`, so members and the archiving happen
in that run alone and a retry still finishes them. Every other channel keeps its members;
`leave_members_alone` compares the Slack list with `channel_members` so the report names a
channel only when somebody was actually left out, not on every quiet re-run. The workspace's
member set is read once after the mappings, and nobody outside it joins a channel or a DM. A
DM with somebody who has left is still created, since the person who stayed wants the history,
and the absent one goes into `conversation_departures`, the state removal itself leaves, so a
rejoin gives it back. A failed run's export goes after `SLACK_IMPORT_KEEP_FAILED_DAYS`: the
sweep and *Discard* clear `storage_key` before they delete the object, because `requeue` needs
the key and that order means a retry can't start on a file that is about to vanish; *Discard*
puts the key back if the delete fails, so an admin who was told it failed can try again. The
ticket asked to check retention first: retention purges by `created_at`, which an import
writes from Slack, so a purged message that a retry brings back is purged again on the next
run, and only a hard erase needed the import's help, which is the `erased` flag on
`user_mappings`. Analytics was the subtle part. The import publishes no events, and the
one-time backfill counts by `created_at`, which for imported history is years before
`counted_from`, so an import counted by both would count twice and one counted by neither
never. Each imported message is marked in `analytics_uncounted_imports` in its own insert
transaction; the backfill skips marked messages and ends by counting all of them, and
`count_imported` at the end of a run counts the workspace's marks only once the backfill has
finished. A message is counted by exactly one of the two, and a failed run's messages by the
next run that finishes. History imported before this release can't be told apart from what
the backfill already counted, so it stays as it was. Members in *Analytics* are `active`
accounts, as the ticket chose. Checking it by hand showed what that alone does after an
import: *Active in these days* read "4 of 2 members", because the people who wrote were
pending or suspended. So the active-people counts take the same accounts, while the message,
file and reaction totals keep everything that was written: a fresh import shows its messages
at once, and its people as they claim their accounts.

### [CS-121e] A new message lands at the bottom ✅ shipped
A channel's cache keeps its newest page first, and every insert asked for `'lastPage'`, which
is the oldest. Reproduced in the app before the change: with three pages loaded, a message
sent from the top of the channel showed up between #39 and #41 of 170. Both caches that take
inserts, channels and threads, keep their newest page first, so `InsertEdge` and the parameter
went and `upsertMessage` always inserts into `pages[0]`. With the message at the end, two older
faults of `VirtualMessageList` showed. The anchor that holds the reader still while an older
page lands stayed armed after its page had landed, and the next append went to it instead:
no *New messages*, and the view slid down with the new row. An append now disarms an anchor
whose page has landed. *New messages* scrolled to the `scrollHeight` it read on the click,
and rows mount at an estimated height, so after a long jump it stopped about 500px short of
the newest message; it now calls the virtualizer's `scrollToEnd`, which keeps correcting until
the rows are measured. Sending while scrolled up also takes you down to your message, as in
Slack: `MessageList` passes the last row's key as `followKey` when the message is yours, and
somebody else's message still waits behind *New messages*.

### [CS-121f] Read when you read it, and a *New* line that knows what you read ✅ shipped
One rule for every read: `windowInUse()` (visible and focused) or nothing is marked. The first
page's `mark_read` asks it through `marksRead`, so the refetch `backfillAfterReconnect` sets off
in a hidden tab no longer reads the open channel, and a marking fetch tells `readOnScreen` what
it read (`noteRead`) so coming back does not post it again. The thread panel and *Threads* ask
it through `useWindowInUse`, a `useSyncExternalStore` over focus, blur and visibility, and read
what they hold back when it turns true. The `useThreadState` refetch that `refetchAfterGap`
sets off still reads the open thread; it needs a gap longer than the replay log and was left.
The *New* line stopped reading `useUnreadChannels`, a 30-second cache that `message.new` and the
read-state events never touch. Each first page now carries a `fetch` number, and `MessageList`
takes the boundary from the first page numbered after the channel opened: a page copied by
`upsertMessage` keeps its number, so a cached page from an earlier visit cannot pass for the
opening fetch. When the boundary's message is gone, `messageRows` puts the line above the first
message newer than `last_read_before_at`, once the list reaches back that far, the same rule
`boundaryReached` already paged by. After `sync.complete` with `replayed > 0`,
`recountAfterReplay` refetches the unread counts and the conversations and hydrates the store
itself: the refetch usually returns the counts it had, and structural sharing then keeps the
old object, so the effect in `useWorkspaceData` would never run again. Reproduced by hand before
the change: three messages while away from the workspace showed 6 on return, and 3 after.

### [CS-121g] Threads that know where they are ✅ shipped
`list_followed` already returned threads in archived channels and in public channels the
reader had left; the client placed them by the sidebar's channels, which carry neither, so
`placeOf` took them for conversations. `ThreadSummary` now carries the root's `channel`
(`name`, `channel_type`, `is_archived`, `is_member`), read in the same query, and `placeOf`
goes by that. The card's name opens the channel route by id, where `useChannelPreview` already
showed an archived channel read-only and a public one with *Join*; `WorkspacePage` used to
drop the click when the sidebar did not have the channel. A public channel you left keeps its
composer: the server lets a member of the workspace reply there, as it lets them post in a
public channel they have not joined. The conversation route had no fallback, so an id that is
not one of your conversations now refetches the list once (a DM made a moment ago may not be
in it yet) and, if still absent, opens the workspace's root and drops the remembered place.
The panel already read its root live with `useLiveMessage`, but `deleteMessageById` removes a
root with no replies instead of marking it, and the hook then fell back to the copy the panel
opened with; it now also listens for `message.deleted` on that id. The panel took its channel
from the sidebar or the open channel, so a thread of an archived channel opened from *Threads*
offered a composer; it now falls back to `GET /channels/{id}`, and its archived note became an
i18n key. Scheduling cleared the editor but not *Also send to*, which lives in the panel and
the card; `MessageInput` takes `onScheduled`. Checked by hand: the three cards (DM, left,
archived), each name opening its place, a remembered dead conversation landing on #general, a
new group DM opened at once staying put, a root deleted under an open panel, and the box after
scheduling.

### [CS-121h] Slash commands in every message box ✅ shipped
Only `useComposer`, the channel composer, read commands, so a DM, a thread and a *Threads*
card sent `/away` as a message, and their `MessageInput` had `slashCommands` off. The command
branch became `useSlashCommand(channelId, threadParentId, instanceUrl)`, which the four share;
the server already took any channel, and CS-121a already refuses what does not belong in a DM.
`invoke` takes `thread_parent_id`, resolved to the root with `thread_root` so a reply stands for
its thread and another channel's thread is a 422, and keeps it on `command_invocations`. A
built-in `in_channel` answer and a registered one through `response_url` both post as a reply:
`create_bot_reply_in` writes the bot message into the thread, counts it on the root and leaves
the channel's unread alone, and the reply follows the thread as one from a person does. A
registered command receives `thread_parent_id` in its payload, Slack's `thread_ts`, and the
`command.response` frame carries it so the answer finds its way back to the thread. Answers
were one value for the whole app, so a second command anywhere replaced the first one's; the
store now keys them by place, and a pending one had no end: it now turns into *No answer from
/x* when the response URL's 30 minutes run out, and on a reconnect, since the frame is live and
lost while the socket is down.
Checked by hand: `/` offering commands in a DM, the thread panel and a *Threads* card; `/away`
in a DM answering only its caller with nothing sent to the other person; `/shrug` in a thread
posting a reply there; a registered command answering a thread and its channel separately, an
`in_channel` answer landing live in its card, and a reconnect turning the channel's wait into
*No answer from /qaslow*.

### [CS-121i] Emailed codes with a ceiling, and instance roles that apply at once ✅ shipped
A code took five tries, a new one reset them, an address could ask five times a quarter-hour,
and checking a code shared the password's limiter: about 960 guesses a day at a six-digit code,
with no total, and the password locked out while it went on. Wrong codes are now counted per
account for a day on `email_sign_in_codes` (`failures`, `failures_since`), which `replace` does
not touch; past 20 every code is refused and the request sends nothing while still answering
"sent". Checking a code goes through `limit_tries` with keys of its own. Asking for a code used
to hash and queue before answering for an active account and answer at once for an unknown
one; it now answers when the limits pass and does the rest in a spawned task, so the HTTP tests
wait for the email instead of reading the outbox at once. `resend_invite` did nothing without a
live invite, which is every Slack-imported person and anyone whose invite lapsed; it now emails
that the invitation expired, naming the workspace of the latest invite or membership. Admin
routes read `is_instance_admin` from the access token, so a demotion took up to the token's 15
minutes; `auth_middleware` now confirms the claim against `users` when the token makes it, one
query for admins only, and that covers every instance-admin check, not just `/admin`. A role
change sends `user.instance_role_changed` to the person's sockets; the client refreshes its session
and instance user, so *Create workspace* follows at once. `refreshSession` now shares a refresh
already in flight, since refresh tokens rotate and two at once would spend the same one.
The frame was first called `instance_role.changed`, which the api publishes on
`events:instance_role`, a channel the gateway does not listen to; it rides `events:user` as
`user.instance_role_changed`, and the realtime test now checks the channel too. Checked by hand:
an active and an unknown address answering in the same few milliseconds; a 20th wrong code
refusing the right one and the next request sending nothing, and codes working again once the
day is aged; code guesses counted under their own key; the expired-invite email from *Email me
a code* and from *Forgot password*; a demoted admin's held token getting 403 from `/admin`; and
*Create workspace* appearing and going on the rail of a signed-in member as the role changed.

### [CS-121j] Erase and export that cover everything about a person ✅ shipped
`erase_user_data` predated passkeys, TOTP, keywords and push, and its `UPDATE users` predated
`timezone` and `preferences`, so a GDPR erase left a passkey's name, a keyword's text and the
settings behind. The tombstone writes moved out of the route into `ExportRepo::erase_account`,
one transaction that also deletes passkeys, the authenticator and recovery codes, keywords,
push subscriptions, sidebar sections (their names are the person's words), sign-in codes and
reset links; `Erased.account` and the audit row count each. `erase_writing` emptied a kept root's
`content` and `metadata` while its `polls` row, which cascades only with the message, kept the
question and options; it now deletes the person's polls first and counts them. Photos were found
through `workspace_members`, so a workspace already left kept its photo; `FileStorage::delete_under`
now lists and deletes `avatars/<user id>/`, and `ProfileRepo::workspace_photos` went. On local
storage the empty folders stay, which object_store cannot remove and which hold nothing. A
workspace export carried `user_id` alone and no row for anyone who had left; `users.jsonl` names
everyone the export mentions by id, name and email, found by walking each written row for
`user_id`, `created_by` and `edited_by` plus a list's person columns, so it follows the export's
own DM and date choices instead of repeating them in SQL. The erase dialog in *Members* now says
what else goes. Checked by hand: a hard erase of an account with a passkey, a confirmed
authenticator and 10 recovery codes, two keywords, a push subscription, a section, a poll answered
in its thread and three photos, one from a workspace already left, leaving none of them and the
thread readable under *This message was deleted*; a soft erase from *Members* removing two
photos and a keyword; and an export through the worker whose `users.jsonl` named a member who had
left and the erased account as *Deleted user*.

Seen in the same work and fixed with it: a departed member's messages read *Unknown user*, where
Slack keeps the name. Every author name comes from the user cache, and the cache was filled from
`GET /members` alone, which drops whoever left, since leaving deletes the `workspace_members` row
and with it the workspace name and photo. Leaving now moves that name and photo into
`workspace_departures` in the same statement that deletes the row; a migration fills the table,
without names, for everyone who wrote in a workspace or sat in one of its DMs and is no longer
in it. `GET /former-members` returns the ones who have not come back, a guest getting only those
who wrote in a conversation the guest is in, and the shell puts them in the cache marked `left`,
members winning over a stale entry. That one change names them everywhere the cache is read
(messages, threads, search, pins, files, the export list). A DM's `departed` list and the
*no longer in this workspace* notice read the account name, so they now prefer the departure's;
and `settle_in`, which every join goes through, puts the kept name and photo back on a returning
member and drops the departure, as Slack does for a reactivated account. The card
of someone who left says so and offers no DM or huddle, which would fail. Their account photo was
served only to someone sharing a workspace with them, so `has_shared_a_workspace` counts a
departure too; an erase clears the departure's name and photo, and `users.jsonl` uses them.
Checked by hand: a member named *Nina from Sales* with a workspace photo posted in a channel, a
thread and a DM to the admin, then left; as the admin, the channel, the thread, search, the card
(*No longer in this workspace*, no buttons) and the DM's sidebar row, header and notice all read
*Nina from Sales* with her photo; invited back, she was a member named *Nina from Sales* again.
The first run looped: the shell defaulted both lists to a fresh `[]`, harmless while only a
loaded member list filled the cache, and the effect now ran whenever either list was there, so
both defaults are constants.

### [CS-121k] The desktop app after signing out and after a reload ✅ shipped
The page reported its workspaces to the desktop app only from `useDesktopRail`, which lives on
the workspace page, and the app drops a server's report only when the server is removed. Signing
out leaves that page, so the last report stood: the server's workspaces stayed on the rail and
on ⌘1–9, each opening the sign-in page, and its unread stayed in the Dock and the tray until the
app quit. The same happened when a reload found the session gone, since the app keeps reports
across a reload. `useEmptyRailWhenSignedOut`, in `App` so it outlives every route, reports no
workspaces and no current one whenever the store is hydrated with no session for the page's own
server; it sits in its own file in `lib/` so the main bundle does not pull in the workspace page.
Notification keys came from a counter that starts at 0 on every load, while a banner lingers for
an hour and the app's waiting thread hands its click to whatever page is loaded then; after the
reload a new version asks for, an old banner's key matched a newer notification's handler. A key
now starts with eight random bytes chosen once per load (`getRandomValues`, not `randomUUID`, so a
server on plain http still loads), and an unknown key finds no handler, so the click only shows
the server. On macOS the late click does arrive: `notify-rust` with `preview-macos-un` blocks on
the response until the click or the hour's timeout. Windows was read in the code, not watched.
Checked by hand on the Docker build, the page loaded with a stand-in for the app's bridge that
recorded every call: two DMs raised keys `…-0` and `…-1`; after a reload a DM from someone else
raised a key with a new prefix, the old `…-0` handed to the new page left it where it was, and
the new key opened the new DM; signing out reported no workspaces once; and a reload after the
session was revoked on the server reported no workspaces where the app had held 36 with 3 unread.

### [CS-121l] The third survey's small things ✅ shipped
Five smaller findings from the survey of 4.6.0, and two more found while checking them.

- **An active reader turned inactive for a beat.** `renew_activity` kept a connection active only
  while its last frame was at most `HEARTBEAT_INTERVAL` old, and that frame is usually the pong to
  the previous tick's ping. When the tick fires a moment late, or the last pong came back a moment
  early, the gap is a little over 30 seconds and the entry was dropped, so someone reading without
  typing got a push for what they were looking at. The check now allows `ACTIVITY_GRACE`, five
  seconds; a silent socket is still dropped within about 35 seconds.
- **Enter did not send a message ending in an emoticon.** The survey read the code as sending
  `:)`; in the app nothing was sent at all. TipTap runs input rules on Enter (and ⌘Enter) as a
  typed `\n`, and `EMOTICON_RULE` ended in `\s`, so it matched, converted the emoticon, put the
  newline in as text and took the keypress. The rule now ends in a space or tab, not a newline.
  That uncovered a second trap: the emoji suggestion counts as active for any `:` followed by
  text, `:)` included, though it offers nothing under two characters, and the composer left Enter
  to an active picker, so Enter split the line and ⌘Enter added a break. The picker now records in
  `editor.storage.emojiSuggestion.open` whether it shows emoji, as the command picker already did,
  and the composer holds Enter back only then. `convertTrailingEmoticon` turns an emoticon that ends
  the message into its emoji when it is sent, outside code.
- **The new-version banner was only on the workspace page.** `SignedInLayout`, a layout route in
  `App` around every signed-in page, shows `NewVersionBanner` above the page, so *Instance admin*
  offers the reload too and the banner stays up when moving between pages. The pages fill the
  layout (`flex-1`) instead of the viewport. In the desktop app the banner sits above the workspace
  top bar.
- ***Instance admin* scrolled the whole window.** Found while checking the banner there: the
  `sr-only` labels and select chevrons in the user table are absolutely placed with no positioned
  ancestor, so they hung below the scroller and the window scrolled to 5,500 pixels behind it. The
  scroller is `relative`.
- **Drafts were shared by everyone who signs in on a browser.** `stores/drafts.ts` keys a draft
  `<user id>:<place>`, the user being the current instance's (`currentUserOf`, now shared with
  `useCurrentUser`). Drafts saved before this release are left under the old keys and no longer
  shown.
- **A slash command without channels was refused as an outgoing webhook.** `parse_channel_ids`
  takes the hook type and names it in the 422.
- **Argon2 stalled the runtime.** Found in CI: `email_code::asking_too_often_is_rate_limited` got a
  503 now and then (three runs). `send_code` hashes the code with Argon2 in a spawned task, on the
  thread that also serves the next request; in the test build the hash takes over half a second,
  the next request's limiter call to Redis outlived the client's 500 ms response timeout, and the
  sign-in limiter fails closed. `hash_password` and `verify_password` are async and run Argon2 on
  the blocking pool, so a sign-in no longer holds up the other requests on its worker in
  production either.
- **The E2E suite on main had been red since CS-121a.** `channel-permissions.spec.ts` still
  expected a plain member to see the read-only About; since CS-121a anyone who can post edits the
  topic and description, so the spec looks for the topic field and no name field.

Checked by hand on the Docker build. Two raw sockets on the gateway left the pings unanswered and
sent one pong each: 29.8 seconds after the first ping, the next-but-one tick found it 30.2 seconds
old and renewed the entry; 24 seconds after, 36 seconds old, and the entry was gone. In the
browser, `thanks :)` with the Send button, `ok :D` with ⌘Enter and `bye :(` with Enter were sent as
`thanks 🙂`, `ok 😃` and `bye 🙁`, and `nice :smil` with Enter picked 😄 and sent nothing. With
`version.json` changed in the running container the banner came up on *Instance admin* and was
still there after going back to the workspace, and neither page scrolled the window. A draft
typed as the admin in #general was not in Alice's composer after she signed in on the same tab;
hers was kept apart, and signing back in as the admin brought back the admin's. Registering
`/deploy` with no `channel_ids` and with `[]` answered *slash_command requires a non-empty
channel_ids array in config*, and an outgoing webhook still names itself.

### [CS-121m] Notifications in the reader's language ✅ shipped
Every notification title was an English string the server wrote and stored: *You were
mentioned*, *Matched "deploy" in #ops*, *Ana assigned you to Fix login*, *Incoming huddle*, and
the bodies of a call, a stopped workflow and an unsent scheduled message as well. A person using
the app in Japanese saw English in *Activity*, in desktop banners, in push and in email. The
`title` column is gone. A notification keeps its `kind` and a typed `NotificationData` with what
its words need (who, where, the keyword, the item, the list, and for a system row which notice it
is), and `body` keeps only what somebody wrote. `notificationText` on the client writes the title
and body from `notifications:activity`, for an Activity row and a desktop banner alike, so both
follow the language the app is in and change with it. Push and the email digest are written on
the server by `notifications::text` from `backend/api/locales/{en,ja}.json`, keyed like the
client's strings, in the language stored in the recipient's preferences; *Same as my browser*
reads English, since the server cannot see the browser, and so does any string a language does
not have yet. The `notification` frame lost its flat ids and title for the same `data`, so a
banner and its row are written from one shape. The migration moves what the old titles said into
`data` (the DM sender, the keyword and channel, the list item and its sender, the workflow and
the requester), so existing rows still read as before, then drops the column. The scheduled
message reasons the client already had are reused; the new strings are in English only, for the
translator.

Checked by hand on the Docker build. Bob mentioned Alice in #general, wrote her a DM and a
message with her keyword: *Activity* read *You were mentioned*, *Bob Smith* and *Matched
"deploy" in #general*, and the API sent no title, with the sender, channel and keyword in
`data`. With a stand-in for the app's bridge, a desktop banner read *Bob Smith* over *Dev Team*
and the message. The migration ran on the dev database and its old rows read as they did. With
Alice's language set to Japanese and no Japanese strings yet, the titles stayed English inside a
Japanese page, and her digest said *You have a direct message*. With two strings put in Japanese
for the check on the dev server, *Activity* and the banner read メンションされました, and the
keyword row #general で「deploy」に一致. A digest in Japanese is left to its test, since the
server has no Japanese strings yet.

### [CS-121n] Search that reads Japanese ✅ shipped
A contributor translating the search panel found that Japanese search missed a word in the
middle of a sentence (#372). With no spaces, `to_tsvector` turns a whole sentence into one token
and the trigram fallback only reaches a word at its start, so 会議 was not found in
明日の定例会議は10時からです. The same word boundary kept a Japanese keyword from notifying, a
word inside a Japanese document from being found, and a one-character hit from being marked. A
substring match finds them all, but the trigram index has nothing to look up for a one- or
two-character pattern, which is most Japanese words: 506 ms at 200,000 messages. pg_bigm, a GIN
index on two-character grams, serves the same `LIKE` in 0.4 ms. It is required rather than
optional, so there is one way search works and no instance where Japanese search is quietly
slow: the stack runs `chat-systems-postgres`, `postgres:16-alpine` with a pinned, checksummed
pg_bigm built in and preloaded, in every compose file, in CI and in each release, and it opens
an existing data volume as it is. The migration stops with a hint on a server without it.
`search_fold()` (unaccent, NFKC, lower case) is what every substring match and the indexes use,
so half-width katakana and full-width letters meet their usual forms. Message search gained a
tier between the whole words and the near misses: every word typed is contained, `%` and `_`
literally. File names and texts match the same way, a text hit with no word match gets a passage
from `search_passage()`, and keyword boundaries are not asked for next to a script written
without spaces, on the server and in the client's highlighting, which now folds with NFKD and
marks a one-character CJK term.

Checked by hand on the Docker build. The dev database's volume, made by `postgres:16-alpine`,
opened under the new image as it was, with pg_bigm preloaded and every message there. As Alice,
会議 found 来週の部長会議に出席します, 会議室を予約しました and 明日の定例会議は10時からです and marked
the word in each, 稟 alone found 稟議書の承認をお願いします, ミーティング found and marked ﾐｰﾃｨﾝｸﾞは15時に変更,
会議 10時 found only the one with both, and % found only 見積は100%確定です. With the keywords 会議
and AWS請求, Bob's 来週の部長会議に出席します and 今月のAWS請求書を確認してください reached Alice's
*Activity* and were marked in the channel, and 今月のxAWS請求書 was not. A Markdown file named
見積書_2025.md was found by 見積 in its name, and by 納期 and 来月末 in its text, with a passage that
marks the word. `EXPLAIN` showed the bigm indexes serving a two-character pattern on messages,
file names and file texts; on 200,000 rows `LIKE '%稟議%'` took 0.37 ms there, against 506 ms
as a scan of the trigram-indexed table.

## Wave 32b — Email

### [CS-121o] Short links that say nothing about who they are for ✅ shipped
A password reset link was 426 characters on a local server and an invite link about 500,
because each carried a signed JWT. The reset's JWT did nothing its `password_reset_tokens` row
did not do already, and the invite's held the invitee's address, user id and invite id in a
payload anyone who saw the link could read: in browser history, in a proxy's log, in a chat
where an admin pasted it. Both links now end in 32 random bytes, base64url, of which only the
SHA-256 is kept, the way SCIM and bot tokens are: `password_reset_tokens` is keyed by it, and
`invite_links` maps it to the invite and the person, going with either. Expiry, use limits and
revocation stay on the invite and are checked where they were, and every link sent for an
invite works while the invite does. The `reset` and `registration` token types and
`Claims.invite_id` are gone. The paths did not change, so the client did not either. Links
sent before the upgrade stop working, which the CHANGELOG says.

Checked by hand on the Docker build. An invite from the admin to a new address arrived with a
72-character link, `http://localhost:8080/invite/` and 43 characters with no dot and no address,
the same one `invite_url` returned, and one hashed row in `invite_links`. The link opened
*Complete registration* for Dev Team, registered the account, and then answered 401. *Forgot
password* sent an 86-character link whose page asked for the new password; the token was refused
as a bearer token, reset the password once, said *reset link already used or expired* the second
time, and the new password signed in. A JWT-shaped token was refused by both routes.

### [CS-121p] Emails that look like they come from a company ✅ shipped
Every email was a few lines of plain text, except the invite, which had a template of its own.
They now share one layout: `email::message::Email` holds a subject, a heading, paragraphs, an
optional code, an optional button, notes, and for the digest a reason and an unsubscribe link,
and `render` turns it into a text part written line by line and an HTML part from
`templates/email/layout.html`. The layout is tables and inline styles, 520px at most, with the
instance's name and, over https, its icon at the top, the link under the button for clients that
drop it, and a footer naming the address and the instance. Every string comes from the catalog,
so CS-121q only has to choose the reader's language. Subjects name the instance or the
workspace: *Reset your Chat Systems password*, *Join Dev Team on Chat Systems*, *You were
mentioned in Dev Team*. An invite says who sent it and when it runs out. Each message carries a
`Message-ID` on the sender's domain and `Auto-Submitted: auto-generated`, and the digest
`List-Unsubscribe` with `List-Unsubscribe-Post: List-Unsubscribe=One-Click`: its link holds the
user and workspace and a truncated HMAC from a key derived for it, so it needs no table, and a
POST turns mention emails off for that workspace while a GET only asks, so a scanner that opens
links changes nothing. The page it leaves on links to `/app/{ws}?preferences`, which opens
Preferences on Notifications and drops the parameter. `outbound_emails` keeps the header, and
the old invite template is gone.

Checked by hand on the Docker build. An invite, a reset, a sign-in code, the expired-invite
notice, the SSO reminder for an SSO-only account and the admin test email each arrived with a
text and an HTML part, a `Message-ID` ending in `@dev.local` and `Auto-Submitted`; the invite
read *Admin invited you to the Dev Team workspace* and *expires in 7 days*. A mention of Alice
in #general, aged past the window, sent *You were mentioned in Dev Team* with a button to the
message and the two unsubscribe headers. Opening its link showed *Turn off mention emails from
Dev Team?* and left the setting on; the one-click POST answered 200 and turned it off; the same
link with its last characters changed answered 400. The HTML rendered at desktop width and at
320px without sideways scrolling, and `/app/{ws}?preferences` opened Preferences on
Notifications.

### [CS-121q] Emails in the reader's language ✅ shipped
Since CS-121m the digest and push followed *Preferences → Language & region*, and every other
email was English. Now each account email is written with `notifications::text` in the
reader's language, chosen by `text::reader_language`: the person's `preferences.language`;
while that is *Same as my browser*, the first language the app has in the `Accept-Language`
of the request that caused the email, by quality, which for *Forgot password* and *Email me a
code* is their own browser; otherwise English. `AuthService::language_for` applies it, each
`send_*` takes the result, and an `AcceptLanguage` extractor reads the header. An invite has
nobody to ask yet, so it is in the language of the admin who sent it (`Inviter` carries it
into `create_invite`); sent again from the sign-in page it follows that request. The admin
test email follows the admin, the unsubscribe page the person its link names, and a forged
link the browser. The digest keeps its rule, as it has no request behind it. The layout's
`<html lang>` names the language, and a string the language lacks is English, one string at
a time; `ja.json` has no email strings yet, which are the translator's.

Checked by hand on the Docker build, reading `<html lang>` from MailHog. With the setting on
*Same as my browser*, a reset asked from a Japanese browser came in Japanese, and a code asked
from an English browser or with no header in English. With the setting on Japanese a reset
asked from an English browser came in Japanese. An admin set to Japanese sent an invite in
Japanese from an English browser, and the same invite sent again from the invitee's English
browser came in English; the admin's test email was Japanese. Back on *Same as my browser*,
the admin's invite from a Japanese browser was Japanese. The unsubscribe page for Alice, whose
setting follows the browser, was Japanese for a Japanese browser and English without the
header, and a forged link answered 400 in Japanese. The settings were put back afterwards.

## Wave 33 — Channels and the people in them

### [CS-122] A channel that becomes private, or public ✅ shipped
A channel's type was fixed when it was made. Now a workspace admin changes it in *Channel
details → Settings*, through `GET` and `PUT /channels/{id}/privacy`. `require_changeable`
asks for a workspace admin who can read the channel, so an admin outside a private one cannot
open it, and refuses a DM, a group DM, an archived channel and a default channel, which
everyone joins when they arrive. `privacy::set` changes the type with the old one in the
`WHERE`, so a second request for the same type finds nothing to change and posts nothing; the
change, its system message (`channel_privacy_changed`), `channel.updated` and
`channel.privacy_changed` go in one transaction, and the audit log records the old type and
the new.

Who reads a channel was already decided from `channel_type` on every call, by
`require_channel_access`, `searchable_channels()` and the file routes, and so were bots with
`chat:write.public` and hooks, through `still_acting`. The ticket adds the tests that hold it:
every read path for a non-member before and after, the authorization matrix, the bot and the
hook, and a Slack re-run, which reuses the mapped channel and leaves its type alone.

What was missing was the open tab. The gateway subscribes a socket only to the channels its
user is in, so a non-member reading a public channel hears none of its frames.
`channel.privacy_changed` carries the id alone and goes to the whole workspace;
`applyChannelPrivacy` refreshes *Browse channels*, and when the channel went private and is
not in the user's list, drops its cached preview and runs `forgetChannel`, the removal path
since CS-007, now shared with `channel.access_revoked`. The routing hook then fetches the
preview again, gets 403 and moves the tab to the workspace. Making a channel public asks
first: the dialog counts the messages and files that are not deleted and waits for a
checkbox that says everyone will read them.

Checked by hand on the Docker build. Bob, who is not in the channel, had a public channel open
with a message in it; when the admin made it private his tab moved to #general without a
reload, its messages and privacy routes answered 403 for him, and *Browse channels*, left
open, did not list it. Made public again, it appeared in his open *Browse channels* at once.
Bob, who moderates a channel of his own but is not a workspace admin, saw *Settings* without
the privacy control, and so did the admin on #general. The admin's dialog to make a channel
public counted 4 messages and 0 files, kept its button off until the box was ticked, and the
channel header showed the lock while the channel was private. Each change posted its line in
the channel and wrote `channel.privacy_changed` with the old type and the new.

### [CS-123] A group DM that becomes a private channel ✅ shipped
A group DM had no name and no way in for a fourth person, so a conversation that grew into a
project had to start again in a channel and leave its history behind. Now anyone in a group of
three or more who may make private channels turns it into one from the `#` button in its
header, through `POST /conversations/{id}/convert`. `require_convertible` asks for a
participant, refuses a DM, a channel and a smaller group, and applies
`private_channel_creators`.

The conversion happens in place. `convert_in` changes the type and the name of the same row
where it is still a group DM, so the messages, threads, files, pins and read positions stay
where they were and nothing is copied. The converter becomes the channel admin and the others
members; members who never chose a level get `all`, which is what a group DM meant for them.
`conversation_departures` is emptied, because someone who left the group and comes back to the
workspace would otherwise be put back into what is now a private channel. A name taken in the
workspace hits the unique index inside the transaction and comes back as 409 with nothing
changed. The system message `converted_to_channel`, `channel.updated` and the new
`conversation.converted`, sent to each participant with the channel, are staged with the row.

On the client `applyConversion` moves the entry from the conversations cache to the channels
cache, on the response and on the frame, and the routing hook moves an open conversation tab to
the channel route, so the others follow without a reload.

Checked by hand on the Docker build. Bob's 1:1 DM with Alice had no button; his group with
Alice and Charlie had it. The dialog refused "General" as taken before asking the server, then
converted the group: the tab moved to the channel route with the lock, the three members, the
earlier message and the system line, and the channel appeared under *Channels*. For Alice and
Charlie it left the conversations list and appeared among the channels as private; the admin,
outside it, got 403 on its messages until Bob added the admin, who then read the history. A second
conversion answered 400, and the audit log recorded the name and three participants. With Bob
holding a second group open, Alice converted it through the API and his tab moved to the new
channel without a reload. A new group of the same three people became a new conversation, not
the channel.

### [CS-124] Guests for one channel or several, until a date ✅ shipped
A guest was one kind of member, kept until someone remembered to remove them, and a guest invite
landed in the default channels like anyone else's. Now `workspace_members` carries `guest_kind`
(`single` or `multi`), `guest_until` and `guest_invited_by`, and two CHECK constraints hold the
shape: a guest always has a kind and only a guest has one, and only a guest has an end date. The
migration makes every existing guest multi-channel with no date. Every insert path sets the kind,
and changing a role sets or clears the guest fields with it.

A guest invite now says where the guest goes. `invite_terms` asks for an email, since a link
anyone can forward is no way to let one outsider in, at least one channel, exactly one for a
single-channel guest, channels of this workspace that are open and that the inviter can read, and
a date in the future. The channels are kept in `workspace_invite_channels`, and accepting joins
them in the same transaction instead of the default channels; an invite whose end date has
passed counts as expired.

A single-channel guest stays in one channel. `require_room_in` locks the members' rows and
refuses with 409, naming them, when a single-channel guest is already in another open channel,
both when someone is added to a channel and when a group DM becomes a channel, which adds everyone
in it at once. An admin changes the kind or moves or clears the date through `PATCH
/workspaces/{id}/members/{user}/guest`, and making a guest single while they are in two channels
is refused the same way.

The `guest_expiry` loop in chat-worker runs every 30 seconds. It takes one expired guest at a
time with `SKIP LOCKED` and removes them through `detach_in`, the admin's removal path, so their
channels and open tabs go the same way, and their other workspaces are untouched; `workspace.member_removed`
now carries a reason, and the `workspace.access_revoked` frame tells the tab `guest_expired`, which
shows a toast that stays until it is dismissed. Three days before, the loop claims the guest with
an `UPDATE … RETURNING` on `guest_warned_at` and leaves an Activity item for the admins and the
inviter, once; moving the date clears the claim. The members list shows the kind and the date, and
a filter keeps the guests whose access ends in the next 30 days. The Slack import maps
`is_restricted` to multi-channel and `is_ultra_restricted` to single-channel, with no date. SCIM
is unchanged.

Checked by hand on the Docker build. In *Workspace settings → Members* the admin chose Guest and
Single-channel: the Invite button stayed off with no channel, ticking a second channel unticked
the first, and the invite went to one channel. The guest registered through the link and found
only that channel, no #general; adding them to a second channel answered 409 with their name. The
row read "Single-channel guest", and the edit dialog set an end date two days ahead; within 30
seconds the admin's Activity showed "QA Guest's guest access is ending", Alice, the other admin,
got the same, and the filter left that one guest. With the guest signed in and the date moved into
the past, the tab showed "Your guest access to Dev Team has ended." 17 seconds later and left the
workspace; the outbox held `workspace.member_removed` with `guest_expired`, the guest was in no
channel, and the audit log had `guest.updated` from the admin and `guest.expired` with no actor.
The check found two faults, fixed here: the dialog's *No end date* button covered the date
picker's calendar icon, and moved below the field; and the toast, which stays until dismissed,
was still there for the next person to sign in on that tab, so signing out now clears toasts.

The same check showed the guest, signed in on a tab whose last route was #general, a channel
header with an error and a *Join channel* button. `GET /channels/{id}` asked only for workspace
membership, so a guest got the preview of any public channel, and anyone in the workspace the
name, topic and description of a private one; it now goes through `require_channel_access`,
and the routing hook, which sends a refused preview back to the workspace, does the rest. Diana,
a guest in #general alone, opened the link to #random: the request answered 403 and the tab
moved to #general, while Charlie, a member outside #random, still got its preview.

### [CS-125] Asking an admin to invite someone ✅ shipped
Only admins could invite, so a member who wanted a colleague in asked an admin in a DM and the
admin typed the address again. The workspace now has a fifth `WhoMay` rule, `inviters`, which,
unlike the other four, is `admins` when unset: `WhoMay::of_or` takes the default per rule, and
the client's `ruleOf` does the same. With `members`, `POST /invites` lets any member through for
a role no higher than their own; with `admins` it answers a member 403 and says to ask instead.
A guest never invites and never asks.

A request is a row of `invite_requests`, its guest channels in `invite_request_channels`, with
CHECK constraints for its shape: one to twenty addresses, `member` or `guest`, a kind exactly
for a guest, an end date only for one, and a decision time exactly when it is no longer
pending. Its guest terms go through `invite_terms`, the CS-124 check, with the requester as the
inviter when it is made and the approving admin when it is approved, so a member cannot ask for
a channel they cannot read and an admin cannot approve one that has since been archived. Making
a request and approving one take `pg_advisory_xact_lock` on the workspace, so the checks for an
address already in the workspace or in another waiting request hold when two arrive together;
approving claims the row with `WHERE status = 'pending'` before it makes the invites, so two
admins cannot both send them.

Each admin and owner gets an Activity item and an email in their own language that opens
*Workspace settings → Members*. Approving makes one email invite per address as the admin, with
the requester kept in `workspace_invites.requested_by`, so the email, and any resend, reads
"… invited you to … at Rita's request". The requester hears each answer in Activity, a decline
with the admin's note, and only while still a member. The `invite_request_expiry` loop in
chat-worker expires requests nobody answered in 30 days, every ten minutes, with `SKIP LOCKED`.
The Activity frame for a request carries `invite_request_id`, and the client refreshes the
request lists when one arrives.

The new response type was first called `InviteRequest`, the name of the huddle invite body;
utoipa keeps one schema per name, so the generated types lost the huddle's `user_ids` and the
frontend build failed in `useHuddle`. It is `WorkspaceInviteRequest` now.

Checked by hand on the Docker build. Diana, a guest, had no *Invite people* in the workspace
menu or in *Members*, and the request route answered her 403, as it did Maya from another
workspace. With the rule left at admins, Bob's *Invite people* opened the request form; he
asked for two addresses, one typed with capitals, with a reason, and the form listed the
request as waiting, both lowercased. Asking again for one of them answered 409, an address
listed twice 422, Alice 409, and the admin role 403. Admin and Alice each got "Bob Smith asked
to invite people" in Activity and the email. The admin edited the request and approved it; the
invite email read "Admin invited you to the Dev Team workspace on Chat Systems, at Bob Smith's
request", and Bob's Activity said the admin approved it. A guest request for #random, declined
with a note, reached Bob with the note. Charlie's request, moved 31 days back, expired when the
loop next ran, with `invite_request.expired` and no actor, and Charlie was told. With the rule
set to members, Bob's *Invite people* invited directly, offering Member and Guest only; asking
then answered 400, and an admin invite from him 403.

The check found one fault, fixed here. Editing the addresses, a mistyped paste joined two into
`ana@example.comana@example.com`, and the approval sent an invite to it: `validate_email` took
everything after the first `@` as the domain and wanted only a dot in it. It now refuses a
second `@` and a space inside an address, which is what two addresses without a separator look
like, everywhere an address is checked.

### [CS-126] Profile fields of the workspace's own ✅ shipped
A profile had a title and a bio and nothing a company could rely on, so "who is in Finance"
or "who reports to Ana" had no answer but asking around. An admin now defines up to 50 fields
for the workspace in *Workspace settings → Profile fields*, each with a label, an optional
hint and a kind: text, link, date, options or person. A field can be *admins only*, which
everyone reads but only an admin fills in, as for an employee number, and up to two can show
on the hover card. The kind is fixed once the field exists, because a value written for one
kind means nothing to another.

Fields are rows of `profile_fields`, ordered by `position`; an options field keeps its options
as `{ id, label }` in JSONB, so renaming an option keeps every value that picked it and
removing one drops those values, which the audit row counts as `values_dropped`. Values are
rows of `profile_field_values`, one per member and field, as `TEXT` rather than the ticket's
`jsonb`, since every kind's value is one string: the text, the link, `YYYY-MM-DD`, the option's
id or the person's id. Both foreign keys carry the workspace, `(workspace_id, field_id)` to the
field and `(workspace_id, user_id)` to `workspace_members`, so a value cannot point into
another workspace, and deleting a field or a membership deletes its values with no code of its
own. Creating, editing and reordering take `pg_advisory_xact_lock` on the workspace, so the
50-field and two-on-card limits hold when two admins save at once. Each value is checked
against its kind, and a refusal names the field: "Website: a link starting with http:// or
https://". A person value must be someone in the workspace who is not a bot, checked for all
person values of a request in one query.

The member list carries each member's values as `profile_fields`, keyed by field id, from one
`jsonb_object_agg` per row, and takes `?q=` and `?filter=field:value,…`. The filter runs on the
server over the list the caller may already see, so a guest's directory stays within a guest's
view, and only an options or a person field can be filtered on. The new *People directory*
page keeps its search and filters in the query string, so a filtered view survives a reload
and can be sent to someone. A member fills in their own fields at the bottom of *Edit profile*;
an admin fills anyone's, admins-only ones included, from *Edit fields* on the person's profile
panel. That panel is new too: *View full profile* on the hover card opens it on the right, and
a person value in it opens that person's panel. A bot with `users:read` gets the values in the
member list and the definitions from `GET /workspaces/{ws}/profile-fields`. A person export
writes `profile_fields.jsonl`, and erasing someone deletes their values and counts them.

Checked by hand on the Docker build. As the admin, Department (options), Manager (person),
Office (text), Employee number (admins only), Start date, Website and Pet were added; a third
field on the hover card answered 409, a second Office 409, an options field with no options or
with "A" and "a " 422, and Bob 403. Bob filled in his own fields; the admins-only one answered
him 403 naming it, Charlie's fields 403, and 30 February, an option of no field, Maya from
Northwind as manager, `javascript:` as a link and 201 characters each answered 422 with the
field's name. People filtered by Department = Finance listed Bob and Charlie, by Manager =
Alice the same two, and adding Manager = Admin found nobody and offered to clear; a search for
"novi" with Finance kept only Charlie, after a reload too. The hover card showed Department and
Manager and not Office; the panel showed all of Bob's, the date as 1 Mar 2024, and Alice's name
opened hers. A bot with `users:read` read the fields and Bob's office, one with `chat:write`
got 403. In settings an arrow key and a drop each moved a field and kept the order; renaming
Finance kept Bob's and Charlie's value, removing Support dropped Alice's, and deleting Pet said
it held one value. Leaving the workspace, tried inside a rolled-back transaction, took
Charlie's three values with it.

The check found three faults, fixed here. A person export listed an options value as the
option's id, which says nothing to the person reading it; each such row now carries
`option_label` too. *Edit profile* put a refused field's message at the bottom of its
scrolling body, under the fold now that the fields make the form longer; it sits in the
footer beside *Save changes*. And a field dragged in the settings list set no drag data, which
Firefox needs before it starts a drag; it sets the field's id.

### [CS-127] Drafts that follow you, and *Drafts & sent* ✅ shipped
A half-written message lived in the `localStorage` of the browser it was typed in, so a reply
started on the laptop was not on the desktop app, and nothing listed the drafts left around a
workspace. A draft is now also a row of `drafts`, one per place, `(user_id, channel_id,
thread_parent_id)` under `UNIQUE NULLS NOT DISTINCT`, so a channel's own draft, with no thread,
is one row too. Only its author ever reads it, and writing it needs a seat in the channel, so
a place the person cannot reach answers 404 whichever way it is out of reach.

The ticket asked for `PUT` and `DELETE`; there is no `DELETE`. A clear is a save of empty
content, and its row stays, because the place has to remember when it was cleared: a laptop
that was offline while the draft was sent from the desktop would otherwise put its older text
back when it reconnects. Every save carries the moment it was typed, and the upsert keeps it
only `WHERE drafts.updated_at < EXCLUDED.updated_at`; that moment is cut to `NOW()` when the
device's clock is ahead, so a fast clock cannot make a draft that nothing later replaces. A
save that loses gets back the row that stayed. Sending a message clears its place's draft in
the send's own transaction, at the server's time. The list leaves out cleared rows and the
places the person can no longer write in.

The composer still writes locally first and sends a place 1.2 seconds after the typing stops,
one request per place at a time, so the answer it settles on is the answer to the last thing
it sent; it takes the server's row unless more was typed meanwhile. `draft.updated` goes to the
author's sockets only, on `events:draft`, and is not kept for replay, since a reconnect lists
the drafts again anyway. An open composer takes a draft from elsewhere only while it is not
focused, so text never moves under someone's cursor, and setting it is not typing: it is not
sent back and starts no typing indicator. A save refused outright, for a channel left
meanwhile, keeps the draft on that device rather than trying again forever. Files stay out of
drafts, since an upload belongs to its message and a pending one is held for a day only;
`files_left_behind` says the composer held some.

*Drafts & sent* replaces *Scheduled* in the *You* menu, with *Scheduled* as one of its tabs
(`ScheduledMessagesPanel` became the body-only `ScheduledList`). *Sent* pages the person's own
messages, newest first, on a `(created_at, id)` cursor over a new partial index, without
deleted ones, system or bot messages, or channels they have left. A sidebar row holding a draft
shows a pencil while it is not open. A person export writes `drafts.jsonl`. Erasing someone
deletes their drafts whether or not `hard_delete` is set, unlike their messages: nobody else
ever saw a draft, so there is nothing for anyone to keep, and it is counted with the account,
as `account.drafts`, leaving out the cleared places.

Checked by hand on the Docker build, as Bob, with curl standing in for a second device. A save
answered 200, an older one got back the newer text, and one stamped two hours ahead was stored
at the server's time. A channel Bob is not in, a channel of Northwind, a reply given as a thread
root and a root given with another channel each answered 404; Northwind's list 403, 4001
characters 422, and Alice's list was empty. A draft put from curl reached Bob's unfocused
composer in #general at once, and one put while he was typing there did not touch it; what he
typed next went up 1.2 seconds later and replaced it. #random, holding a draft, showed a pencil
in place of its `#`, as did the DM with Alice on its right. *Drafts* listed three places with
plain text, the thread one with *#general · thread* and the note about files; opening it opened
the thread with the draft in its composer, and sending it cleared that draft on the server and
left the channel's. The bin cleared #random's draft on the server and its pencil. *Sent* paged
Bob's 59 messages, the same count SQL gives for his own messages in channels he is still in,
left out the rest of his 1181, and opened a DM message and a thread reply where they were.
Offline was the api stopped: text typed then stayed pending, lost to a newer one written
meanwhile, which the composer then showed, and once typed after that newer one won when the
api came back. Bob's export held `drafts.jsonl` with his three places.

The check found one fault, fixed here. *Sent* showed a message Bob had just sent only after
its tab was opened again; a `message.created` of one's own now refetches it. Writing this entry
found another: the first cut deleted drafts only on an erase with `hard_delete`, so a plain
erase left them, though nobody else could ever have read them. CI found a third: the client
knew the answer to a save belonged to the draft still held by comparing their times, so a
second edit in the same millisecond took the answer to the first, was marked saved and never
went up. It now compares the draft itself.

### [CS-128] Recent searches ✅ shipped
The search box forgot everything once it was closed, so the same `from:@alice in:#ops` was typed
again each time, on each device. A search is now a row of `recent_searches`: its words, its tab
(`search_tab`, `messages` or `files`) and the filters that tab uses as JSONB, at most the newest
20 per person and workspace, trimmed in the transaction that keeps a new one. Keeping the same
search again moves it to the top, through a unique index on `lower(query)`, the tab and the
filters, and the server collapses whitespace and drops what the tab does not use (`has` on
files, `kind` on messages, `after`/`before` beside `on`), so two clients cannot store one search
in two shapes. An unknown filter is a 422. The rows go with the workspace membership through
its foreign key, a person export writes `recent_searches.jsonl`, and an erase deletes them as
`account.searches`.

A search is kept when Enter submits it, when one of its results is opened, or when it is picked
from the list, never on a keystroke; a failed keep is only logged, since nobody asked for it.
While the box is empty and no filter is set, the panel lists them under *Recent*, each with its
filters and tab as chips, a remove button and *Clear* for all; the ticket said while the box is
focused, but clicking a row takes the focus away and the list would close under the pointer.
Picking one fills the box, the filters and the tab, and runs it. ↓ from the box goes into the
list, ↑ from its first row back. The rows are plain buttons, not a `listbox`, because each holds
its own remove button.

A search names its channel by id, so `in` must be a channel or conversation the caller is in, or
keeping it answers 404. Once they are not, the list leaves `in` out and keeps the rest. That rule
lives in the view `recent_searches_seen`, and the list takes the newest row of each search as the
view shows it: a row keeps its `in` after access is lost, so running it again stores a second row
that the person sees as the same search. Removing one removes its twins. Rewriting the stored rows
instead would need a hook in every way there is of losing a channel.

Checked by hand on the Docker build, as Bob, with curl beside the browser. Ten keeps of
`"  Deploy  "` left one row reading `Deploy`; on *Files* `has` and `after` were dropped; an
unknown filter, an empty search and 501 characters answered 422, and a channel of another
workspace 403. Alice's list was empty, and her removing or clearing left Bob's alone, with 404
for his id. Twenty-five more searches left the newest 20. `deploy in:#general` submitted from
the box went to the top with an *In #general* chip; picking it filled the box and the chip and
ran it, and picking a *Files* search from *Messages* switched the tab. ↓ from the box reached
the first row, ↓↓ the third, ↑↑↑ the box again, and Enter on a row ran *deploy* with *Has Links*.
Typing `thread root` kept nothing until a result was opened. After Bob left a private channel
he had two `deploy` searches for, one with it and one without, the list showed *Deploy · Links*
once, and its remove button deleted both rows; *Clear* emptied the server and a reload showed
the old tip.

The check found two faults, fixed here. A public channel Bob had left still counted as a place
he could search, so a search in it kept its `in`, and the panel, which names places from the
sidebar, showed *In Conversation*; `in` now needs membership, for keeping a search and for
listing it. And picking a search whose private channel was gone stored a second row without
`in`, so the list showed it twice, which is why the list reads the view.

### [CS-129] GIFs ✅ shipped
A GIF could only be sent by saving one and uploading it, and `/giphy` is the first thing a team
from Slack reaches for. GIFs now come from GIPHY. The ticket had the API search GIPHY on the
person's behalf, keep the key on the server, rate-limit each person and, if the terms allowed,
copy the chosen GIF into object storage. GIPHY's terms rule all of that out: requests are not
to be proxied, media is not to be cached or stored, the URLs keep their query string, and the
picker says *Powered by GIPHY*. So the browser searches GIPHY itself and the message links to
GIPHY's MP4, which also means GIPHY sees each viewer's address; the admin setting says so. The
key is GIPHY's public kind, handed to every member of a workspace with GIFs on, so it is kept
as plain text (`instance_settings.giphy_api_key`) rather than sealed: sealing a value that the
server gives out protects nothing. With no proxy there is nothing of ours to rate-limit, and
the workspace's rating binds the app's own picker, which sends it with every search, not a
client that leaves it out. The CSP already allowed `https:` for images, media and fetches.

An instance admin sets the key under *Instance admin*, beside who may create workspaces; the
audit row says `set` or `cleared`, never the key. A workspace admin turns GIFs off or picks the
highest rating (G, PG, PG-13 or R, PG unless set) in *Workspace settings → General*.
`GET /workspaces/{id}/gifs` gives a member the provider, key and rating, or 404 when either
switch is off, and that 404 is all the client needs to draw no button. A message carries the
GIF as `gif`, stored in `metadata.gif`, and the server checks its shape: a short alphanumeric
id, a title of up to 200 characters, sides up to 4096, and https URLs on a GIPHY media host
with no port or credentials, kept exactly as sent. A GIF goes without files or a forward, the
text beside it may be empty, an edit may empty it, and a notification reads *GIF: title*.
`/giphy` became a built-in so it is listed while GIFs are on; run on the server it only says
where GIFs are picked, since the message box opens the picker on it instead of sending.

In the message box, the GIF button opens the picker on trending GIFs and a pick sends the GIF
with whatever was typed; `/giphy happy cat` opens it searched for those words and sends the GIF
alone. The grid shows GIPHY's small WebP, the message gets the original MP4 with its still as
the poster. A GIF plays muted and looping only while it is on screen. The app has no *Reduce
motion* setting of its own, so the system's is the one that counts: under it a GIF holds on its
still until pointed at or focused, and the picker shows stills.

Checked by hand on the Docker build, as Bob and the admin, with a placeholder key, since GIPHY
answers a made-up key with 401. That 401 was the picker's error state; for the rest the page's
requests to `api.giphy.com` were answered locally with real GIPHY media. Without a key the
route was 404, `/giphy` was missing from the command list and answered that GIFs are off, and a
GIF in a message was 404. Bob setting the key was 403 and a key with a space 422; the admin's
was audited as `{"giphy_api_key": "set"}`, and Bob then got the key and `pg`. Bob changing the
rating was 403, `nc-17` 422, and `g` reached the picker's next request without a reload. A GIF
with text kept its URL, query string included, and a trimmed title; one alone and an edit to
empty went through. A URL on another host, over http, with a port or credentials, on
`giphy.com.evil.com` or `mediax.giphy.com`, or a `javascript:` one was 422, as were a bad id, a
201-character title, a side of 0 or 99999, an unknown field, a `tenor` provider, and a GIF
with a file or a forward; `i.giphy.com` and `media4.giphy.com` passed. Alice's DM with a GIF
notified Bob as *GIF: Typing cat*, and *GIF* untitled; a socket of Alice's received Bob's GIF
as `message.new` with the URL intact. In the browser, typing *keyboard cat* sent one search, ↓
reached the grid and → ↓ moved by one and by a row, Enter sent the GIF and put the focus back in
the message box; a pick from the button sent *look at this* with its GIF, `/gi` offered
`/giphy`, `/giphy dance` opened the picker on *dance* and sent the GIF alone, and only the GIFs
on screen played. A thread reply took a GIF too. Turning GIFs off in *General* hid the rating
and the button; removing and saving the key in *Instance admin* took the button and `/giphy`
away and brought them back without a reload. Reduced motion is covered by the unit tests, since
the browser pane cannot emulate it.

The check found three faults, fixed here. A GIF's box followed the video's own shape once it
loaded, so a message grew after it was drawn and a square GIF passed the 280-pixel cap; the box
now keeps the declared size and fits the video inside. Closing the picker with Escape left the
focus on the page, not in the message box. And the GIF settings and command list waited out
their cache after the key changed, or after *General* turned GIFs off, so the button and
`/giphy` lingered; both are now refetched. The E2E spec sets a key for the whole instance, so
it runs in the batch of specs that cannot share the stack.

### [CS-130] Custom responses from the workspace's bot ✅ shipped
Every team answers the same questions in its channels, the Wi-Fi password, the VPN guide, and
somebody pasted the answer again each time. A workspace now has bot users of its own: a row of
`workspace_bots` per workspace and kind (`responses` now, the calendar bots of CS-140 later)
points at a `users` row with `is_bot` set that is a member of the workspace, with no app and no
token. It is made on first use, by the first response, a rename or an answer, under an advisory
lock so two first uses make one, and takes the instance's name and icon. Its arrival is staged
as `member_joined`, which open clients see as `workspace.members_changed`, so they know its name
before it speaks. An admin renames it in the section, audited as `workspace_bot.renamed`. It
shows with the *App* badge, and the sidebar lists it under *People* as it lists an app's bot.

A response is a row of `custom_responses`: 1–20 phrases of up to 100 characters and 1–20
answers of up to 4000 bytes, at most 500 a workspace. The server collapses the whitespace in a
phrase and drops blanks and phrases that differ only in case. Who may add, change or delete one
is the `WhoMay` rule `custom_responders`, members unless an admin sets admins; guests see none.
Each change is audited with its phrases. *Workspace settings → Custom responses* shows the bot,
the responses with their phrases as chips and the first answer, and under the admins rule a
note where the buttons were.

Matching runs in `chat-worker` on `message.created`, as the consumer group `custom_responses`.
A message from a bot user, a hook or a workflow (`metadata.bot` or `metadata.kind`) is skipped,
as is a deleted one or one older than 15 minutes, so a replayed stream does not answer last
week. Text and phrase are folded alike: a mention becomes `@Label`, then NFKC, lower case and
single spaces. A phrase matches where no letter or digit glues onto either end, except in
scripts written without spaces (CJK, kana, Thai, Lao, Myanmar, Khmer), where it matches
anywhere: *wifi passwords* gets nothing and *会議室の予約方法を教えて* is answered. A message
gets one answer at most, from the phrase that comes first in it, the longest on a tie. The bot
posts where the author could still post, by the posting rule itself, so an archived or
moderators-only channel gets nothing; a 1:1 DM is never answered, a group DM is, and a thread
reply is answered in its thread. The claim is a row of `custom_response_replies` keyed on the
message id, inserted with the response row locked in the transaction that posts the answer, and
only if that response has not answered in that channel in the last 60 seconds. The ticket put
the cool-down on the phrase; it is on the response, since its phrases all give the same answers.
The answer is picked at random.

Checked by hand on the Docker build as Bob, Alice and the admin, with a script beside the
browser. Blank phrases or answers, a 101-character phrase, 21 phrases or answers, a 4001-byte
answer and a missing field were 422, and *WiFi   Password* beside *wifi password* was dropped.
The first response made the bot, *Chat Systems*, a member with `is_bot`. *what's the WiFi
password?* was answered 22–571 ms after it was sent; the answer, which holds the phrase, got no
answer of its own; asking again within the minute got none, and past it one. A thread reply was
answered in the thread and counted in its replies. Eight channels drew both answers. A 1:1 DM
got nothing, a group DM an answer, and an archived channel refused the question itself. Under
the admins rule Bob's list had `can_edit` false and his create, change and delete were 403,
while the admin's change went through; Bob's rename was 403, a blank one 422, and
`  Northwind Helpdesk  ` was kept trimmed. In the browser, a response added through the dialog
in a fresh workspace was answered live under *Chat Systems* with its badge, and a socket of
Bob's received `workspace.members_changed` once, when the bot was made. As Bob the section was
read-only under the admins rule and editable again under members, an edit removed a phrase, and
a delete through its confirmation took the row away, both audited.

The check found three faults, fixed here. A bot made on first use reached no other client, so
its first answers came from an author nobody's member list had; making it now stages
`member_joined`. The section kept its list for the five-minute cache, so after the rule changed
Bob still saw the buttons, or the note; it is fetched each time the section opens. And a save
refused with 403 left the buttons in place; every save, delete and rename now refetches the
list and the members, whether it worked or not, and the refused save flipped the section to
read-only.

### [CS-131] A huddle's own thread ✅ shipped
What was shared in a huddle landed between unrelated messages in the channel, or in a DM to
one person, and nothing tied it to the huddle once it ended. Every huddle now has a thread: the
`huddle_started` message is its root. Start posts that message and writes the
`huddle_sessions` row with it as `message_id` in one transaction, so the two always exist
together. A DM huddle used to post nothing; it now posts its message in the two people's DM,
opening one if they had none, while the session keeps its `dm_partner_id` and no `channel_id`,
so who may join is unchanged. `GET /huddles/{id}/thread` gives the root and whether the reader
can see its channel. The huddle window has a *Thread* button that opens the ordinary
`ThreadPanel` beside the stage, with its composer, and counts unread replies while it is
closed. The count is the thread's `ThreadState` from the cache, never fetched, since fetching
it marks the thread read.

Someone invited from outside the channel may read the thread, react, reply, open its files
and edit or delete their own replies while they are in the huddle, and nothing else in the
channel. The predicate is `HuddleRepo::hears`: the message's root is the root of an open
huddle and the reader is a participant who has not left. `authz::require_message_access` and
`require_thread_post_as` try the channel first and fall back on it only when the channel
refused, so a member's access is never decided by the huddle. The member set is the
database's `huddle_participants`, written by the consumer from the gateway's own join and
leave events, rather than Redis, so the API needs no view of the gateway's rooms. For live
updates the gateway keeps the huddle's thread on each socket that joined it and also delivers
that thread's `message.*` and `reaction.*` events there; `message.deleted` and `reaction.*`
now carry `thread_parent_id` so they can be routed without the outsider hearing anything else
from the channel. Their panel has no *Also send to* box, slash commands, scheduling, polls,
server drafts or pinning, all of which act on the channel, and says the thread is theirs only
while they are in the huddle.

The consumer follows the thread for each person who joins, and records in
`huddle_participants.followed_on_join` whether the join turned it on. On leave it turns it off
again only for them and only if they did not reply there, so someone who already followed the
thread, or wrote in it, keeps it. Replies notify by the CS-080 rules, so nobody else in the
channel hears of huddle chat unless mentioned; `reply_recipients` counts the open huddle's
current participants as readers, so an outsider is notified while in the huddle and not
after. When the last person leaves, the consumer merges `ended_at` and `participant_ids` (in
the order they joined) into the message's metadata and stages `message.updated`, and the
message says how long the huddle lasted and who was in it, three names and a count of the
rest, with the replies link every message has.

Checked by hand on the Docker build with a script of four people on sockets beside the
browser. Charlie, invited from outside a private channel, got 403 for the thread before
joining; in the huddle he read and answered it, reacted and edited his reply, and was refused
a top-level post, a reply to another thread, the channel's history, another message's thread
and a reaction elsewhere. His socket, which also asked to join the channel and was refused,
received the thread's replies, edit, reaction and unfurl and none of the channel's other
messages. After leaving, the thread, its replies and posting there were 403 again. Alice
followed the thread on joining; Diana, a member who never joined, followed nothing and got no
notification; Bob, who replied, kept following after leaving, and Diana, joining and leaving
without writing, followed and then did not. The ended message held `ended_at`, four
participants in join order and both replies, and a DM huddle's thread was in the DM. In the
browser as Bob (with the pane's microphone replaced by a generated stream, since the pane
blocks capture), the window showed *Thread* with 2 unread after Alice and Charlie wrote,
opened the panel beside the stage and cleared the count, offered Charlie in the mention list
above the window and sent the reply, which Charlie got as a mention; the channel's message
read *3 replies* by the time Bob left, and the earlier huddle's message said *Lasted less than
a minute · with Alice Johnson, Bob Smith, Charlie Brown, and 1 other*. As Charlie, accepting
Alice's ring opened the window, and the panel showed the note, no *Also send to* box and no
poll or schedule buttons, took his reply, and closed to him when he left.

The check found one fault, fixed here. The window asked for the thread as soon as the huddle
became active, before the worker had recorded the join, so an outsider got 403, and with no
retry the button never appeared. It now asks once the join has gone out and retries with
backoff.

### [CS-132] Drawing on a shared screen ✅ shipped
Somebody sharing a screen in a huddle could only be pointed at with words. Now anyone in the
huddle can draw on a shared screen, and the strokes fade on their own.

A remote screen tile has a pen while its sharer allows drawing. `DrawLayer`, a canvas laid
over the tile's video, turns the pointer or a finger into strokes:
- Points are 0 to 1 on each axis of the video, not of the tile. `contentRect` works out where
  the `object-contain` video sits inside its tile, letterbox included, so a stroke lands on
  the same spot at every tile size.
- `StrokeBatcher` sends a `huddle.draw` frame every 50 ms, or at once when it holds 64 points.
- Each stroke is in the drawer's avatar colour with their name at its start. It fades three
  seconds after it ends, or ten seconds after its last point if its end never arrived.
- Esc or the pen button puts the pen down, and so does the sharer turning drawing off or
  stopping the share.
- The sharer's preview tile shows the strokes too, and their control bar has a pencil to turn
  drawing off and on. A late joiner hears that switch with the rest of the sharer's state.

The frames go through the gateway like reactions, so a huddle draws the same way on the mesh
and on the SFU. The gateway keeps each share in `huddle:{id}:screens` (sharer → `on` or
`off`):
- A new share starts with drawing on. The write is `HSETNX`, so the screenshare frame every
  client re-sends when somebody joins does not undo the sharer's choice.
- The entry goes when the share stops or the sharer leaves.
- A stroke is relayed only from someone in the room, only onto a screen whose entry says `on`,
  and only with at most 64 points inside the video.
- Drawing at 20 frames a second would have tripped the socket's flood guard, which closes the
  socket, within a few seconds. Draw frames therefore bypass it and go through a bucket of
  their own per person on each node (30 a second). Frames past it are dropped and counted in
  `realtime_draw_dropped_total`, and the socket stays open.

In the desktop app, sharing a whole screen also opens a see-through window over that display,
and the sharer sees the strokes on the real screen. Before building it I checked tao's source:
`set_ignore_cursor_events` is implemented on macOS (`setIgnoresMouseEvents`) and on Windows
(`WS_EX_TRANSPARENT`), so neither OS falls back to the huddle window alone. The window:
- stays on top and on every Space;
- is kept out of screen captures (`content_protected`), so the strokes are not sent back
  inside the video;
- covers the monitor whose pixel size matches the shared video;
- draws only strokes from the server page that opened it, and closes when that page is
  reloaded or left (`pagehide` in the bridge).

Checking it in Docker turned up a fault older than this feature. Since 2.0.0 each end of a
mesh call has made its three transceivers (microphone, camera, screen) before any offer, with
`addTransceiver`. Chrome reuses a transceiver for a remote offer only when `addTrack` made it,
so the answering end gets three new transceivers for the other person's media, next to its own
three. `ontrack` named a slot only by matching our own transceivers, so all three arriving
tracks were taken for the microphone: the video replaced the sound, and a shared screen never
got a tile. `slotOf` now names our own transceivers as before, and otherwise goes by what
arrives: audio is the microphone, the first of the other side's video transceivers is the
camera and the second is the screen.

QA: a script on three sockets checked the gateway rules (19 of 19): a stroke from outside the
huddle, onto a screen nobody shares, after the sharer turned drawing off, past 64 points or
outside the video, and past the per-person bucket, is dropped; the rest is relayed to everyone
in the huddle. In the browser, with Alice sharing a canvas stream:
- Charlie's stroke shows on her preview in his colour with his name, stays three seconds and
  is gone half a second later;
- after the `slotOf` fix Bob gets her screen tile with a pen, and his audio element holds her
  audio track;
- Esc puts Bob's pen down, Alice's pencil takes it away and gives it back, and stopping the
  share removes the tile, the layer and the pencil;
- someone joining later hears that drawing is off, and their stroke is dropped;
- a stroke at the edge keeps its name label inside the tile.
Two tabs in one pane do not connect over ICE, so Bob's mouse drawing on the video and Alice
seeing it are left to the E2E test, which runs two browser contexts with a fake screen. The
desktop overlay is built and linted, not run.

### [CS-133] Clips: recorded audio, video and screen ✅ shipped
Showing a bug used to take a huddle someone had to join right then, or a recording made in
another app and uploaded. Now the composer records a clip, and it goes out as a file of the
message. Clips had been under *left for much later* in ROADMAP; they were chosen for this
release on 2026-11-13.

**Which format plays everywhere.** The ticket asked for this to be checked before anything was
built. What the browsers record:
- Chrome since 126, and so Edge and WebView2, records MP4 with H.264 and AAC. AAC needs the
  operating system's encoder, so an open-source Chromium build does not offer it.
- Safari since 14.1, and so WKWebView, records MP4 with H.264 and AAC.
- Firefox records only WebM, with VP8 and Opus; Mozilla has no MP4 muxer.

What they play:
- MP4 with H.264 and AAC plays in all five places the app runs: Chrome, Firefox, Safari, and
  the desktop app on macOS and on Windows.
- WebM with VP8 and Opus plays in Chrome, Firefox and WebView2. Safari has played WebM since
  14.1, but Opus inside it only since Safari 17.

So the recorder asks for MP4 first and takes WebM only where MP4 is not offered, which in
practice is Firefox. A clip recorded in Firefox therefore will not play in a Safari or macOS
desktop app older than Safari 17.

**Seeking.** Neither recording seeks well as it comes out of `MediaRecorder`:
- Chrome's and Safari's MP4 is fragmented, and every duration in its `moov` is zero.
- Chrome's and Firefox's WebM has no duration and no cues.

A player can only find the middle of such a file by reading up to it. Fixing that on the server
would have meant ffmpeg in the image, which CS-055 had already decided against. Instead the
browser copies the packets into a new file with `mediabunny` (MPL-2.0, no dependencies, loaded
only with the recorder), without re-encoding:
- an MP4 with its `moov` first and real durations;
- a WebM with its duration and cues.

Range requests (`files/ranges.rs`) then fetch only what is played. If the copy fails, the
recording is uploaded as it was, still playable, just not seekable.

**Server.** A clip is a row in `files` with `clip` set (migration 120). It is uploaded through
its own route, `POST /files/clip/{ws}`, with three parts in order:
- `clip`, the metadata, checked first;
- `poster`, which goes through the same image pipeline as uploads (decoded, stripped, cut
  to 720 px) and becomes the file's thumbnail;
- `media`, the recording, checked by declared type and by its first bytes, then streamed under
  the upload cap.

Putting the recording last means nothing is streamed to storage for a clip whose metadata is
already wrong. Because the poster is the thumbnail, retention, erasing a person, deleting a
message and forwarding needed nothing new: they already delete or copy a file's thumbnail with
it. Forwarding copies `clip` with the file.

**Browser.**
- Screen, microphone and camera are opened in that order. The screen comes first because
  `getDisplayMedia` needs the click's user gesture, which a permission prompt for the
  microphone would use up.
- The camera bubble is drawn with the screen onto a canvas. The canvas is ticked from a worker,
  because a hidden tab, which is where someone recording their screen usually is, runs the
  page's own timers once a second.
- `lib/media.ts` moved out of the huddle so both features use it.
- A clip goes into the composer's tray rather than straight into a message, so text goes with
  it the way it goes with any file.

**QA** on the Docker stack, in the pane's Chromium 156, with the microphone, camera and screen
stubbed by an oscillator and canvas streams:
- The recorder picked MP4, H.264 with AAC.
- A 10 s audio clip came out as `.m4a`, its length known at `loadedmetadata`, and its waveform
  showed the tone. It played at 2×, the arrow key moved it 5 s, and it went out with text.
- A 27 s screen clip had the bubble bottom-left and a poster from half a second in. Played from
  the server, its length (27.2 s) was known at once. Seeking to the middle buffered only
  `0–1.3` and `10.6–15.9` s, over 206 responses. It opened in the gallery.
- A camera recording left alone stopped at 5:00 after a "0:25 left" countdown. It previewed
  as 299.99 s, uploaded and played from the server.
- A denied screen said so and never asked for the microphone; a denied microphone said so.
  Neither uploaded anything.
- Bob's file search listed both clips with their metadata.

The QA also fixed a 4:3 clip shown in a 16:9 box: the box is now as wide as the picture's shape
allows within 480 × 320. Not checked by hand: Safari, Firefox and the two desktop apps (the
format findings come from the vendors' notes), and the bubble while the tab is hidden. Another
person playing a clip is checked by the E2E test.

Not in this ticket: transcripts and captions, which need speech recognition beside the stack.

### [CS-134] Messages built from blocks ✅ shipped
The tools teams point at Slack send layout, not text: CI posts a build with its branch and a
*View run* button, alerting sends fields beside a colour bar. Here an incoming hook required
`text` and dropped `blocks` and `attachments`, so a hook copied from Slack that sent only
blocks was refused and one that sent both lost its layout. Now bots, incoming hooks and slash
command answers send Slack's blocks and legacy attachments in Slack's JSON, and the message
shows them.

**What is read.** The blocks `header`, `section`, `divider`, `image`, `context` and `actions`;
the elements `button`, `static_select`, `users_select`, `conversations_select`, `overflow`,
`datepicker` and `image`; and the legacy attachment with its colour, pretext, author, title,
text, fields, image, footer, time and blocks. They are typed in `blocks/models.rs`, so the
OpenAPI document and the generated TypeScript describe them too.

**Refusals name the path.** `blocks/parse.rs` checks a payload in three passes:
- each `type` first, so an unknown one reads ``blocks[1].type: unknown block type `rich_text` ``
  rather than serde's list of variants;
- then the shape, through `serde_path_to_error`, which gives the path of a missing field;
- then Slack's limits: 50 blocks, 20 attachments, 10 fields, 25 actions, the text lengths,
  `http` and `https` links only, a date as `YYYY-MM-DD`.

Each refusal is a `422` with the path first, such as `blocks[0].text: too long, at most 3000
characters`; a slash command's answer is relayed to the person as `/deploy answered with …`.

**Images.** A block's image is loaded by every browser that shows the message, so a block
could point browsers at a private address. Each distinct image URL is resolved through the
unfurl fetcher's rules (`hooks::ssrf::resolve_outbound`) when the message is sent, all at
once, and one on a private, loopback or link-local address is refused with its path. A host
that later starts resolving to a private address is not caught; the browser fetches it, not
the server, without a referrer.

**Slack's mrkdwn becomes this app's markdown on the server.** The converter the Slack import
had (`slack_import/mrkdwn.rs`) moved to `blocks/` so both use it:
- `<@id>` becomes a mention when the id is a member of the workspace, and stays as text
  otherwise. Slack's own `U…` ids are not ours, so they are left alone.
- `<#id>` becomes `#name` for a public channel only, so a block cannot reveal a private
  channel's name to whoever sees the message.
- `<url|label>` becomes a link, `<!date^…|fallback>` its fallback, `*bold*` and `~strike~`
  this app's `**` and `~~`, and `:emoji:` names the emoji, outside code.
- A newline is a hard break, since this app's markdown joins lines, except inside code and
  before lists, quotes and blank lines.

Converting once, on the server, means search, notifications and email read the same markdown
the message shows, and the renderer has one markdown to draw.

**Storage.** The layout is in `metadata.blocks` and `metadata.legacy_attachments`. `text`
stays what notifications, email, search and the edit history read; when it is not sent, it is
flattened from the layout, a line for each header, section, field, image title and context,
cut at 4000 bytes, and `metadata.flattened` says so. As in Slack, `text` beside blocks is only
their fallback, so the message shows the blocks and not the text.

**Who sends them.**
- A bot with `chat:write`, on `POST /channels/{id}/messages` and `PATCH /messages/{id}`. A
  `PATCH` with `blocks` or `attachments` replaces the layout; one with only `content` keeps it.
- An incoming hook, which now needs text, blocks or attachments rather than text.
- A slash command's answer, inline and on its `response_url`.

People's messages stay markdown: blocks from a person's session are refused with `403`, a
message built from blocks is edited only by its app, and blocks do not go with a GIF or a
forward. A message with a layout gets no link previews, which would draw a second card under
the app's own.

**Rendering.** `features/messaging/blocks/` draws each block and element in the message. A
button with a `url` is a link that opens in a new tab. Every other element is drawn with its
initial value or placeholder, `aria-disabled`, with the tooltip *This app has not set up
interactivity*, until CS-135. The renderer's tests check what the GitHub Actions, Grafana,
Sentry and Jenkins fixtures show rather than snapshots, which pass whatever the markup becomes.

**Slack import.** A message an integration posted, which used to be skipped because it has no
account here, comes over when it carries blocks or attachments: under the workspace owner,
with the integration's name and icon, and its mentions resolved against the people imported.

**QA** on the Docker stack, through an incoming hook and a bot in Bob's Dev Team:
- The four fixtures, posted unchanged, came out as their tools draw them. GitHub Actions had its
  header, four fields with their line breaks, a divider and *View run*, a link to the run that
  opens in a new tab. Grafana had its red bar, linked title, bullet list and footer; Sentry its
  short fields side by side; Jenkins its green bar, with its flattened text shown once.
- A message with every element: the two `url` buttons were links, and the seven other
  elements were inert and showed the tooltip on hover. The GitHub images loaded without a
  referrer, `<@Bob>` became a mention and `<#qa-134-builds>` a channel name.
- Refused, each with its path: `rich_text`, a 51st block, `169.254.169.254`, the stack's own
  `postgres` host, which resolves to a private address, a `javascript:` link, and a payload
  with nothing in it.
- A message of blocks alone was flattened, and search found the word only its field held. A
  person's blocks were refused with `403`.
- A bot posted a header and a section with no text. Its mention notified Bob. Editing the text
  kept both blocks; new blocks without text were flattened again; the edit history held both
  earlier texts; Bob could not edit it.

The QA also fixed an attachment's time from another year, which showed without the year.
Slash commands and the Slack import are covered by `http_tests` only: compose refuses private
targets for webhooks, so a command endpoint on the host would not be called.

Not in this ticket:
- An `ephemeral` slash command answer is shown only as its text, flattened from the blocks when
  it has none; the panel that shows it draws no blocks.
- An integration's message with only text is still skipped on import.
- `rich_text`, `input`, `file`, `video` and the other block types, and `option_groups` in a
  select, are refused or not read.
- A mention inside a block notifies only when it is in the text: one in a flattened layout
  does, one in blocks beside the app's own `text` does not.

### [CS-135] Buttons, menus and modals that reach the app ✅ shipped
CS-134 drew an app's buttons and menus but left them inert: a deploy bot could post *Approve*
and *Reject*, and nobody could press them. Slack's interactivity is what most bots are built
on, so an app copied from Slack wants the same payloads, the same answers and the same modals.

**Payloads.** An app turns on *Interactivity* on its page in *Apps*. A button, menu or date
picker in its message then sends Slack's `block_actions`, a modal's submit button
`view_submission`, and closing a modal that asks for it `view_closed`, each with the person,
the channel and message or the view with what its inputs hold, the element's `block_id`,
`action_id` and value, a `trigger_id` and, from a message, a `response_url`. Elements that
come without ids get short generated ones when the message is composed, so each can be told
apart. A payload goes over the app's own transport, a signed `POST` or a socket frame with
`accepts_response_payload`, once, with three seconds to answer; the socket's ack now carries a
`payload`, stored on the delivery for the API to read. An element reaches only the app whose
message it is in: the bot's own messages, and the answers to its commands, which now carry
the command's hook.

**Answers.** A submission is answered in the acknowledgement with Slack's `response_action`:
`errors` by `block_id`, `update`, `push` or `clear`; nothing closes the view. Required inputs
and text lengths are checked before the app is asked, as Slack's client does. `response_url`
takes five answers in 30 minutes: replace or delete the message, post in the channel as the
bot, or answer only the person who clicked. Its token is signed with the same
`sealed::sign_id` the command response URLs now share.

**Modals.** `views.open`, `views.push` and `views.update` take a view with a title, blocks and
`input` blocks holding the CS-134 selects and date picker or a `plain_text_input`,
`checkboxes` or `radio_buttons`, and submit and close labels. A trigger is good for three
seconds and one view; a slash command owned by the app gets one, and opening a modal with it
clears the command's *working on it…*. At most three views stack. The person's stack is sent
to their client as `views.changed`, and the client shows the top view in the shared `Modal`,
its inputs drawn with the shared form components. What was typed in each view is kept by view
id in the client, so a push, *Back* and an update keep it.

**Audit.** Each payload sent is written as `bot_app.interaction`, English only for now.

[`examples/deploy-approval`](../examples/deploy-approval/) is a socket-mode app that does all
of it, and the end-to-end suite runs it: `/request` opens its modal, a bad service name comes
back as the app's error, *Add release notes* pushes a view and *Keep* returns to the first with
what was typed, and *Approve* on the posted request is replaced with *Approved by …*.

**QA** on the Docker stack, with the example app on a socket and Alice in Dev Team:
- `/request` opened *Request a deploy* and cleared the command's line. *Request* with nothing
  typed said the service is required; *The API* came back with the app's own error under it.
- *Add release notes* pushed *Release notes*; *Keep* went back with *The API* still typed.
  `api` and *Production* closed the modal, and the bot posted the request with the notes.
- *Approve* replaced the message with *Approved by Alice Johnson*.
- With interactivity turned off the app left `interactive-apps`, its button became inert with
  the tooltip, and both a click and `views.open` were refused with `409`. A made-up trigger
  was refused with `422`.
- With the app stopped, *Ping* showed *The app did not respond* under its block after three
  seconds.
- Every click was in the audit log as `bot_app.interaction`, with Alice, the message and the
  `action_id`.

The QA found two bugs. Realtime did not subscribe to `events:views`, so no modal reached a
client; it does now, with a test. The example acknowledged before its answer was ready, so
every submission closed the view. The HTTP transport and `response_url`'s limits are covered
by `http_tests` only: compose refuses private targets, so an app on the host would not be
called.

Not in this ticket:
- `view_closed` is sent only when the view asks for it with `notify_on_close`.
- An `ephemeral` answer through `response_url` shows only its text, like a command's.
- `external_select`, `multi_*` selects, `rich_text_input` and the other Slack inputs are
  refused.

### [CS-136] An app's Home tab and its shortcuts ✅ shipped
After CS-135 an app could be pressed, but only from a message it had posted. It had no page of
its own for a person's open requests, and starting it meant remembering its slash command.
Slack apps have a *Home* tab in their DM and shortcuts in the composer and on every message,
and an app copied from Slack uses them.

**Home.** An admin turns *Home tab* on on the app's page. The app's DM then opens on *Home*,
with *Messages* beside it. The app publishes each person's Home with `views.publish`, a view of
the message blocks, and publishing again changes the open tab without a reload, through an
ephemeral `views.home_changed` that only that person's sockets get. Nobody can read another
person's Home. Opening the tab sends Slack's `app_home_opened`, with the Home last published,
and its buttons send `block_actions` with the Home as the view. Until it publishes, the tab
shows the app's name and description.

**Shortcuts.** The app's page lists up to five global and five message shortcuts, each with a
name, a description and a `callback_id`. Global ones are in the composer's ⚡ menu, next to the
workflows, and in the quick switcher; message ones are under *More actions* in the channels
the bot is in. Using one sends Slack's `shortcut` or `message_action`, with a `trigger_id`, the
channel and, for a message shortcut, the message and a `response_url`. That message may be
anybody's, so a `response_url` now replaces or deletes only a message the app owns, for
element answers as well.

**Who sees what.** A guest gets no app shortcuts. Every change to an app, turning it off and
`stand_down` included, broadcasts `workspace.apps_changed`, and clients drop their app list,
Homes and message shortcuts on it, so a turned-off app's tab and shortcuts go without a reload.
`interactive-apps` became `active-apps`: every app that is on, with `interactive`, `home` and
its global shortcuts. A channel's message shortcuts come with the channel context, so opening a
channel still takes two requests.

[`examples/helpdesk`](../examples/helpdesk/) is a socket-mode app with a Home and both
kinds of shortcut, and the end-to-end suite runs it.

**QA** on the Docker stack, with the example app on a socket, Alice and Bob in Dev Team, and
the client's calls made from a script that listened on Alice's socket:
- Opening the Home queued `app_home_opened`; the app published *Your requests*, and the
  `views.home_changed` reached Alice's socket and matched what `GET /apps/{id}/home` returned.
- The Home's *New request*, the composer's shortcut and the quick switcher's (with no
  channel) each opened the app's modal; each request sent republished Alice's Home with it.
- *Create ticket from message* opened *Create a ticket* with the message's text in it, and
  the bot posted *Ticket #4 opened by Alice Johnson: …* in the channel.
- Bob's Home listed nothing of Alice's, and Alice's socket got no frame for Bob's.
- Opening the Home from a channel, publishing with a person's token, for the bot or with an
  `input` block, a stale `hash`, a message shortcut where the bot is not, a sixth global
  shortcut and the same callback ID twice were all refused. The audit log had each
  `shortcut`, `message_action` and `view_submission`.
- Turning interactivity off took the app's shortcuts out of `active-apps` and the channel's
  message shortcuts and refused a run with `409`; turning the Home tab off made the Home `404`
  and a publish `409`. Each change reached Alice's socket as `workspace.apps_changed`.

The QA found one bug, from CS-134: a section read back from the server carries
`"accessory": null`, which the parser took for an element without a type, so an app could not
publish the Home, or a view, it had been sent. A null accessory now counts as none. A guest's
missing shortcuts are covered by `http_tests` only, since Dev Team has no guest.

### [CS-137] Apps that preview their own links ✅ shipped
The built-in previews covered Jira, GitHub, Google Drive, Figma and Confluence. A company's
own tools got the generic page preview, or nothing when they sat behind a login. In Slack an
app claims a domain and draws the preview itself, and an app copied from Slack does that.

**Domains.** An admin lists up to five on the app's page, under *Link previews*, once the app
has `links:read` and `links:write`. A domain covers its subdomains, the longest claim wins, no
two apps of a workspace hold the same one, and a built-in preview's domain is refused while
that integration is on. A link a claim covers is not fetched.

**The event and the answer.** A message that links to a claimed domain, in a channel the bot
is in, sends Slack's `link_shared` with the channel, the message, the poster and the links not
answered yet. Where the bot is not, the link gets no preview and the app hears nothing. Within
30 minutes the app answers `POST /messages/{id}/unfurls` with blocks per link: headers,
sections with fields, context, dividers and images, no buttons or menus. The preview is stored
with the message's others, in the order of its links, sent as `message.updated`, and drawn
under the message with the app's name and icon. Answering again replaces it. An edit asks
about new links only, keeps the previews of the links that stay and drops the rest. *Remove
preview* keeps them all removed, and the app is not asked about that message again. Turning
the workspace's link previews off turns these off too.

[`examples/tracker-previews`](../examples/tracker-previews/) answers `tracker.example.com`
issue links with a header and two fields, and the end-to-end suite runs it in two browsers.

**QA** on the Docker stack, with the example app on a socket, Alice and Bob in Dev Team, and
their clients' sockets listened to from a script:
- Claiming without the links scopes, six domains, a URL, `localhost`, a wildcard, an IP and
  the same domain twice were refused with `422`, and another app's domain with `409`. GitHub
  is not set up in Dev Team, so its domain is covered by `http_tests` only.
- Alice's link to issue 7 got the app's preview, a header and two fields, and both sockets got
  it as `message.updated`. The same link in a channel without the bot got no preview, no share
  and no delivery.
- An edit that added issue 8 asked the app about 8 alone; both previews showed, and the app
  could still change 7's.
- A URL the event did not carry, a message without the link, a message where the bot is not,
  an `actions` block, a person's token, a share aged past 30 minutes and a link edited out of
  the message were all refused.
- After *Remove preview*, an edit that added issue 9 asked nothing, and the app's answer was
  `409`. With link previews off, a new link sent no event and an answer was `409`.

The QA found two bugs, both fixed before the PR. An edit replaced the app's share with the new
links only, so the app could no longer change an earlier preview; a share now adds the new
links to the ones it had. Changing a preview also moved it to the end; previews now keep the
order of the links in the message.

### [CS-138] Workflows that branch, wait and do more ✅ shipped
A workflow ran its steps top to bottom. It could not page on-call for an urgent request and
file the rest, wait a day after someone joined, or make the channel for a new project. Slack's
Workflow Builder does all three.

**Branches.** A *Branch* step tests one value: a trigger variable, a form answer, a profile
field of the person who set the workflow off, or a column of an item an earlier step added.
The test is *is*, *contains*, *is empty*, *is greater than* (a number or a date) or *is one
of*. A person can be tested only against people, and a choice only against its own choices.
Each path is a list of steps, branches nest two deep, and the run carries on after the branch.
Steps are numbered depth first, the way the builder shows them. An answer or a channel made on
one path is offered only to the steps further down that path. The builder draws the two paths
as indented lanes, *If it matches* and *Otherwise*, each with its own *Add a step*.

**Waits.** A *Wait* step waits a number of minutes, hours or days, or until a date and time in
a timezone, at most 30 days. The run waits the way a form does. The worker puts due runs back
in the queue and records the wait in one statement, so two workers resume a run only once.

**New steps,** each run as the workflow's builder and checked against their rights when it
runs: react to the message, reply in its thread, create a public or private channel under the
channel-creator rules, add people to a channel (a person answer, the person who set it off, or
a group), set a channel's topic, and archive a channel. A new channel and a reply become
variables, such as `{{step.2.channel_link}}`, for the steps after them.

**Run history** shows the path each branch took, where a run waits and until when, and a failed
step with its error. Every save keeps a copy of that version, and a run finishes on the version
it started with, so an edit doesn't change a run that is waiting.

**QA** on the Docker stack, with Bob building and Alice setting the workflows off, checked
from a script and the database:
- An *Urgency* form sent *urgent* to the on-call channel and *normal* to the requests channel.
  Both runs then logged in the requests channel, and history showed each branch's path. A
  choice it doesn't offer, three levels of branches and *contains* on a person were refused.
- A project form made `#proj-apollo-…` with the topic from the answer. Bob was its admin, and
  the lead from the form and Alice were added. Alice got a DM with the channel's name and link.
  The same name again failed with *A channel named … already exists*.
- With public channels limited to admins, the same run failed with *Only admins can create
  public channels in this workspace*, and no channel was made. Saving such a step was refused.
- A 👀 on Alice's message got Bob's ✅, a thread reply that mentioned Alice, and a post linking
  to that reply.
- *Member joined → wait 1 day → DM* waited with its resume time a day away, and sent nothing
  before then. The worker was restarted and scaled to two, then the clock was moved: the DM
  went once, with one row per step. 31 days and a moment already past were refused.
- A workflow edited while its run waited for a form finished on version 1.
- Archiving a channel Bob can't archive was refused when saving. Once Bob was no longer that
  channel's admin, the run failed with *Its creator can no longer archive that channel*. As its
  admin again, the run archived it.

The QA found no bugs.

### [CS-139] Workflow steps from apps ✅ shipped
A workflow could only do what the app ships. A team's own systems, such as the help desk, the
HR tool or the deploy pipeline, could start a workflow through its webhook but couldn't take
part in one. In Slack an app offers custom steps, and Workflow Builder lists them next to the
built-in ones.

**Definitions.** An app offers up to 20 steps. An admin defines them on the app's page, or the
app sends the list itself (`PUT /bot-apps/me/workflow-steps`). Each step has a callback ID, a
title, a description, and up to 10 inputs and 10 outputs. Each input or output is text, a
number, true or false, a person, a channel or a date, and an input can be required. The new
scope `workflow.steps:execute` lets an app run its steps and define them.

**In the builder,** the steps of each app that can run them are listed under the app's name.
An input takes a fixed value or a variable from an earlier step of the same kind: a person
input offers *Person who ran it* and person answers, not text. The step's outputs become
`{{step.N.<name>}}` variables for later steps and branches. The server checks the same rules
when a workflow is saved. It also refreshes the step's title, inputs and outputs from the
app, and refuses to save while the app can't run the step.

**Running.** The run sends `function_executed` with the inputs as typed JSON, over HTTP or the
app's socket, and waits the way it waits for a form. The app finishes the step with outputs
the server checks against the definition, or fails it with a message that the run history
shows. A step nobody finishes in an hour fails as *The app did not finish*. The run history
shows what each app step was given and what it handed back.

**When an app goes away.** If an admin turns the app off or removes it, the owner of each
workflow that uses its steps gets one Activity item. The builder warns on the step, and a run
that reaches it fails with the reason. `docs/bot-api.md` documents all of it, and
`examples/ticketing-step` is an *Open ticket* app that the end-to-end suite runs.

**QA** on the Docker stack, with Bob building and Alice running the workflows, checked from a
script and the database, a socket-mode app from `examples/ticketing-step`, and an HTTP app
the script served on the host:
- The example app defined *Open ticket* itself. An app without the scope was refused (403).
  So were 21 steps, a callback ID used twice and a name with spaces (422).
- *Open ticket → post* posted *Ticket HD-101 opened*. History showed the title and Alice's id
  going in and `ticket_id` coming back. A title saying the help desk is down failed the run
  with the app's message, and nothing more was posted.
- Saving refused a number input holding words, a person in a channel input, a channel in a
  person input, a missing required input, a badly written date and an input the step doesn't
  have.
- The HTTP app got severity `3` as a number, the channel id and Alice's id. It answered with
  text for a boolean, an undeclared output, a missing required one, a person from outside the
  workspace and text for a number. Each was refused with its reason, and the run kept waiting.
  Another app, an app without the scope and a person were refused too. A valid answer ran the
  branch on `step.1.urgent` and posted *Paging @Bob Smith, score 9.5*. A second answer got 409.
- The call was set to expire one hour after it was made. With the clock moved past that, the
  run failed with *Step 1 (Triage): The app did not finish*.
- With the app turned off, the builder listed it with *… was turned off*. Saving was refused,
  and a run failed with that reason. Removing the socket app gave Bob one Activity item. Saving
  then said *the app that runs this step was removed*, and a run failed the same way.

The QA found one bug. An answer that came after the step ran out of time was told *This step
already finished*. It now says *This step ran out of time*.

### [CS-140] Google and Outlook calendars ✅ shipped
Nothing in the app knew about anyone's calendar. People set *In a meeting* by hand and forgot
to clear it, and the link to a call sat in another app. Slack's Google Calendar and Outlook
Calendar apps set the status during meetings, remind people before each one and post the
day's schedule in the morning.

**Connecting.** Google Calendar and Outlook Calendar are two more connected apps. An admin sets
each up once: Google Calendar can reuse Google Drive's OAuth client, and Outlook Calendar is an
app registration in Microsoft Entra (RUNBOOK). Each person then connects their own calendar
under *Preferences → Calendar*. Google is asked for `calendar.events.readonly`. Microsoft
Graph is asked for `Calendars.Read` and `offline_access`, through the `organizations`
endpoint. The OAuth flow comes back to `?preferences=calendar`, which opens Preferences at
that section.

**Syncing.** The worker reads the next 48 hours of each calendar every five minutes. It uses
Google's sync token and Graph's delta link, and falls back to a full read when either is
lost. Cancelled, declined and working-location events are dropped. A private event is stored
without its title.

**What the calendar does.** During an accepted meeting with other people, the person's status
is 🗓️ *In a meeting*, or *Busy* for a private one, until the meeting ends. On an out-of-office
event the status is ⛔ *Out of office*, and everyone sees the person away. A status the person
wrote is never replaced. One they cleared stays cleared for that meeting. A minute before each
event they accepted, the calendar's bot sends a DM with a **Join** button for Meet, Teams,
Zoom, Webex or Whereby. Each morning at 09:00 in their time zone, or a time they pick, it
sends the day's events. The status, reminders and agenda can each be turned off.

**Leaving.** Disconnecting deletes the person's stored events and clears what the calendar
set, and so does removing the app. Erasing a person deletes their events. Their export has
their connections, without tokens, and their events.

**QA** on the Docker stack ran against a fake Google and Graph server on the host. Alice used
Google and Bob used Outlook, checked from a script, the database and Bob's and an admin's
sockets:
- Google Calendar reused Drive's client. Outlook could not reuse Drive (422). Settings before
  connecting were 404.
- Both connections came back to Preferences → Calendar with *ana@acme.test* and *Bob Smith
  (bob@acme.test)*. Both code exchanges sent a PKCE verifier, and Graph was asked for UTC
  times.
- The first sync stored everything but the declined event, and the private event had no
  title. Alice showed 🗓️ *In a meeting* until the standup's end. Bob's own *📚 Reading* stayed,
  but he was away until midnight in his zone. Once he cleared it, ⛔ *Out of office*
  appeared.
- On the admin's socket, Bob went from online to away when his out-of-office day synced. He
  stayed away while his own socket reported activity, and came back online when he
  disconnected.
- One reminder came for *Design review prep*, at 12:05 – 12:23 in Alice's zone, with **Join**
  to its Meet link. None came for the tentative invite.
- Alice cleared her meeting status, and it stayed cleared through the next syncs. A new
  meeting set it again, and it was gone when that meeting ended.
- An agenda time of `8:00` was refused (422). The agenda came once, with *All day*, and with
  *Busy* in place of the private event's title.
- A changed, a new and a deleted event arrived through the sync token. A 410 from each
  provider led to a full read, with no error kept.
- Disconnecting removed the events and the status and away. After that the fake servers got
  no more requests.

The QA found one bug. When Bob turned the calendar's status off and on again, ⛔ *Out of
office* did not come back. Clearing its own status left the calendar's record of that event,
which reads as the person having cleared it. The calendar now forgets the event whenever it
clears its own status.

CI on the branch turned up a flaky CS-139 test. An app's refused answer to a step returned
before its transaction ended. sqlx then sends the rollback later, from the task that returns
the connection to the pool, and until it does the run's row stays locked. A run made ready
meanwhile was skipped by the runner's `FOR UPDATE SKIP LOCKED` claim. `settle_app_step` now
rolls back before it answers, as `submit_form` does.

The 4.8.0 release check found that a calendar reminder came back five minutes later as a
"You have a direct message" email, for a meeting that had already started. The bot's DM went
through the same notice as any DM, email included. Calendar messages now say what they
are in `metadata.calendar` (`reminder` or `agenda`), and `notify_message` takes the email off
a reminder's notice, leaving its push and Activity item; the morning agenda still emails.
Checked with the branch's worker run on the host against the Docker stack: a meeting set
100 seconds ahead brought Alice the agenda DM at once, queued for email, and the reminder a
minute before it, in Activity with no `pending_mention_emails` row.

The 4.8.0 release check also found two *Deleted user* cards in Dev Team's *People* directory,
and the same two people in the sidebar's *People* list. Both were accounts an admin had erased.
An erase keeps the `workspace_members` row so that old messages keep an author, and
`GET /workspaces/:id/members` listed every row. Slack leaves a deactivated account out of its
directory and its people pickers, so this does the same. `users.status = 'suspended'` is the
one marker. It covers an erase, an admin's or SCIM's suspension, and a removed app's bot. Each
member row now says `deactivated`, and the list leaves those rows out unless
`include_deactivated=true` asks for them. The web client asks for them in the roster that names
people in messages, workflows and *Settings → Members*. It skips them in the sidebar's
*People*, the DM picker, the quick switcher and @-mention suggestions. The directory never asks
for them, so its search and filters cannot turn them up. Checked with the branch's API and Vite
on the host against the Docker stack, signed in as Bob in Dev Team. The member list went from
26 to 24, and to 18 for Diana, a guest. The directory, a search for *deleted*, the DM picker
and `@Dele` showed neither account, while their two messages in #general still read
*Deleted user* and *Settings → Members* still counted 26.

### [#445] Keeping people to one server ✅ shipped
A company running its own server asked for a way to stop people adding other Chat Systems
servers next to it, in the browser's rail or the desktop app. Slack does this outside the app:
Enterprise Grid admins have the company proxy add `X-Slack-Allowed-Workspaces` to every
request, and mobile devices get the list through device management. Mattermost's desktop app
reads `EnableServerManagement` from a group policy. Both put the lock on the device, where the
person cannot lift it.

This server has no device to manage, so the lock is an instance setting,
`other_servers_allowed`, on by default and read from the public `/instance/info`. The web client
enforces it in the store, not only in the pages: a sign-in to another origin is refused, and a
reload drops servers added before together with their tokens. A `connect-src 'self'` header
would have closed the browser more tightly, but GIF search calls GIPHY from the page, so it
would have broken GIFs.

The desktop app only hides *Add Server…* while a server it holds says no. It does not forget the
others: every server can set the flag, so a server that could empty the app would let any
server throw out the company's. A locked device, read from a managed configuration file as
Mattermost does, is left for when someone needs it.


## Wave 37 — Mobile apps

### [CS-141] `/api/v1`, and a client and a server that know each other's version ✅ shipped
The server always served its own web client, so the two were the same version and nothing
needed to say which version either was. A phone app carries its own client and will meet
servers older and newer than itself. The path was left unversioned in 2026-09 until a
breaking change came; this is it, and it is why the release is 5.0.0.

**The paths.** `chat-api` nests every route under `/api/v1`, OpenAPI included, and
`chat-realtime` serves `/ws/v1` and `/ws/v1/apps`. The old `/api` and `/ws` answer 404 and
nothing redirects: a redirect would keep the old paths as an API that has to keep working.
Every URL the server builds moves with them: incoming and workflow webhooks, command and
interaction `response_url`s, SCIM locations, the SSO redirect URI, export and unsubscribe
links, file downloads, and the socket address `apps.connections.open` hands an app. The
refresh cookie's path is now `/api/v1/auth`, so everyone signs in once more after the
upgrade. The shipped nginx, Caddy and Vite configurations route by prefix and did not change.

**Stored links.** Avatars, workspace icons and message attachments keep a full download URL
in the database. Migration 128 moves them to `/api/v1/files/download/`, along with the
unsubscribe and export links in emails still waiting in the outbox. The audit log's record of
the routes a bot called keeps the old paths, as history.

**Versions.** `GET /api/v1/instance/info` reports `api_version` (1) and `min_client_version`,
the oldest client the server still serves: 5.0.0, a constant in `client_version.rs`. A client
sends its version in `X-Client-Version`, which CORS now lets through. An older one gets 426 with
the version it needs. A request with no header, or one that is not a version, is served, so
bots, curl and development builds are never refused. The web client sends its release version,
which the build already had as `VITE_BUILD_ID`, and nothing in development. It reports a 426 to
a banner that names the server and the version. A server that has no `/api/v1` answers an
empty 404, or for another origin fails the preflight because it does not allow the header. The
client then asks the old `/api/instance/info` once, and if that answers it says the server is
too old for this app. The rule for what may change within `v1` is in `docs/backend.md`.

**One place per side.** Asked in review for a version that changes in one line, the paths
live in `shared_common::paths` on the server, `lib/apiVersion.ts` in the web client and one
constant in the desktop app. On a client that is the whole switch. On the server it is not:
`v2` has to be served beside `v1` for old phones, so it is another router mounted next to
the first, and the server's own links say which version they point at through `api_url`.

**QA** on the Docker stack, built from the branch and started on the 4.8.1 database, ran a
script against nginx on port 8080 and checked the database:
- Migration 128 ran. No avatar, member avatar, workspace icon or message attachment kept an
  old download link, and a moved avatar and a moved attachment both downloaded.
- `/api/v1/instance/info` reported version 1 and 5.0.0; `/api/instance/info` was a 404, and the
  OpenAPI document said `/api/v1`.
- `X-Client-Version: 4.8.1` got 426 with `min_client_version` 5.0.0; `5.0.0` was served. A
  preflight from the CORS origin allowed the header.
- The admin signed in at `/api/v1/auth/login`; the refresh cookie came with
  `Path=/api/v1/auth` and refreshed the session.
- A new incoming webhook showed a URL under `/api/v1/hooks/incoming/`. A post to it reached
  `#general`; the same token under `/api/hooks/incoming/` did not.
- The socket upgraded at `/ws/v1` and not at `/ws`. The sign-in page loaded its instance info
  from `/api/v1`.

### [CS-142] Does a Tauri phone app hold a huddle and receive a push? ✅ shipped
The phone apps were to be iOS and Android targets of the desktop Tauri project, if a huddle
held in the phone's webview and a Tauri plugin could take a push. A throwaway app with a
small Kotlin and Swift plugin ran on an Android 16 emulator, an iOS 27.2 simulator and an
iPhone 13 Pro signed with a free Apple ID; there was no Android phone and no paid Apple
account. The plugin asked for permissions, registered for push and rang a huddle through
ConnectionService and CallKit, so the bridge to native code does what the apps need. The
webviews lack `Notification` and `PushManager`, and Android's lacks `getDisplayMedia`.
On Android the microphone and timers kept going with the screen off. On iOS the simulator
ended the microphone at the lock and suspended the page, while the iPhone was still sending
microphone packets a minute after locking. Capacitor wraps the same two webviews, so none
of this argues for it, and Tauri stays.

What a free account and no Android phone could not show was decided rather than chased: a
ten-minute locked huddle on both phones is checked in the app itself (CS-144), and whatever
fails there becomes a written limitation. Push end to end waits for CS-145 and its accounts,
which also carry the ring, since iOS freezes a locked app in about 30 s and a ring has to
arrive as a VoIP push. The findings are in `docs/native-apps-plan.md`.

### [CS-143] Signing in from a client the server does not serve ✅ shipped
A phone app's client is bundled into the app and runs on the app's origin, where the server's
cookies are never sent, so the server now takes clients that sign in with tokens alone.
`APP_ORIGINS` (by default the Tauri origins) lets those pages call the API and open the socket
without credentials, but not reach SCIM, incoming hooks, workflow webhooks or the command and
interaction response URLs. A request from one of them that carries a cookie is refused, and
its responses never set one. `/auth/logout` takes the refresh token as a bearer, and only a
refresh token ends a session there. `/auth/oidc/exchange` returns the session as well as the
landing.

The bundled client could not show a single image: downloads needed the cookie, an `<img>`
sends no header, and both phone webviews block cross-site cookies. A client signed in with
tokens now asks `/auth/media-token` for an hour-long token that opens file downloads and
nothing else, checked against session revocation like an access token, and puts it on file
links as `?media=`. The web client, talking to a server on another origin, sends no cookies,
signs out with the refresh token, keeps that media token and renews it, and puts it on the
links of its photos, workspace icons, custom emoji, attachments, clips and downloads.
Same-origin, nothing changed.

Run from a static copy of the build on another port, the sign-in page offered no field for
the server, since it only showed one when its own origin said other servers were allowed. A
page whose origin answers no instance info now asks for the server and can sign in to it by
password or by emailed code. Two lookups that went to the page's own origin instead of the
workspace's server, the channels with outgoing hooks and the sidebar themes, now go to the
server.

Keeping the refresh token in the Keychain or Keystore, deep links, and bringing SSO, a passkey
and the emailed code back into the app moved to CS-144, which builds the app they live in.

### [CS-144a] The phone apps: the targets, signing in, the system bars ✅ shipped
The desktop Tauri project builds an iOS and an Android app as well. They carry their own build
of the web client and reach a server across origins with tokens, as CS-143 made possible. The
desktop code moved to `src/desktop/`, and `src/phone.rs` is the whole phone app: one window with
the client, and links that leave it open in the system browser. The Xcode and Android Studio
projects are committed, as `tauri ios init` and `tauri android init` made them, with a phone
icon. Release builds for TestFlight and Play moved to CS-146, which waits on the signing
accounts.

Checked on an iOS 27.2 simulator and an Android 16 emulator against the local stack: adding the
server, signing in by password and by emailed code, staying signed in after a restart, reading,
sending, a photo from the system picker, a link opening in the browser.

Four things did not work at first:
- **The page asked its own origin for instance info.** It did that before it asked for a
  server, so the sign-in page showed the same-origin form for about seven seconds while the
  request retried. The client now knows it runs in the app (`lib/phoneApp`), asks for the server
  at once and never asks its own origin.
- **Both phones drew the page under the status bar.** Android 15 and later draw an app edge to
  edge, so `MainActivity` pads the web view by the bars, the cutout and the keyboard. On iOS the
  page uses `viewport-fit=cover` for the composer and pads only the bottom, so the app pins the
  web view below the status bar and leaves the bottom to the page.
- **A tap on a link did nothing.** The opener plugin catches a link's click and opens it
  through a command that no capability allowed. `capabilities/phone.json` now allows it on a
  phone, for web, mail and phone links only.
- **Copy link copied the app's address.** It copied `tauri://localhost/...` instead of the
  server's. It now uses the workspace's server.

One bug was not specific to the phones: on any phone, *Add instance* in the drawer opened its
form under the drawer. Opening it now closes the drawer.

A polish pass on `feat/mobile` changed how the iOS app sits on the screen. The web view now
fills the screen down to the top of the keyboard (`UIKeyboardLayoutGuide`), so it draws under
the status bar and the page pads its header, drawer and full-screen panels by
`env(safe-area-inset-top)`. Pinned below the status bar it had left a white strip there, and the
keyboard scrolled the whole page up off the screen instead of shrinking it. The bar of arrows
and *Done* that the web view puts above the keyboard is gone, as in Slack: `WKContentView` has no
public switch for it, so the app replaces its `inputAccessoryView` with one that returns nothing,
and a tap outside the composer still closes the keyboard. On a phone the composer is docked to
the bottom edge across the full width, its own padding clearing the home indicator, instead of a
rounded box with a gap on three sides, and its buttons are 36 points on a touch screen rather
than 22. The drawer's footer clears the home indicator, a DM no longer shows a back arrow beside
the drawer button, and the full-screen panels no longer draw the desktop's left border.

On Android a web view from M144 on passes the status and navigation bars to the page as
`env(safe-area-inset-*)` itself, and an inset the app consumes never reaches it (Android's
*Understand window insets in WebView*). On such a web view `MainActivity` now pads only the
keyboard and the sides and leaves the top and bottom to the page, as on iOS, so the bars show the
page's colours; an older web view keeps the padding by the bars. The emulator's web view is M133,
so only the older path was checked.

The walk-through also found a bug outside the phones: a DM opened before the people had loaded
kept *Message Unknown user* as its placeholder, because the composer set the placeholder once,
when the editor was made. The editor now carries it as `aria-placeholder`, which follows the
name, and the placeholder reads it from there.

### [CS-144b] The phone apps: the session in the Keychain and the Keystore ✅ shipped
On a phone the client keeps a server's refresh token in the iOS Keychain or in shared
preferences encrypted with an Android Keystore key, and the access token only in memory. The
page's own storage holds the list of servers and nothing about the session. `src/phone/session.rs`
gives the page three commands, `load_session`, `save_session` and `forget_session`, keyed by the
server's URL, through `keyring-core` and its Apple and Android stores; on iOS the item is in the
data-protection keychain, readable while the phone is unlocked. `lib/sessionVault` is the one
place the client keeps a session: in a browser it is still `chat_tokens` in local storage, for a
server on another origin, and on a phone it is the device's store. The server rotates the
refresh token on every refresh, so each refresh writes the new one; signing out, removing the
server, a refresh the server refuses and a revoked session all delete it.

Checked on the iOS 27.2 simulator and the Android 16 emulator against the local stack: signing
in by emailed code, staying signed in across restarts (on iOS three, so the second ran on the
token the first refresh had rotated), the page's storage holding only the server list, signing
out emptying the Keychain, and an account suspended by an admin signing the app out at once,
emptying the store, and still asking for the server after a restart.

A phone that was offline when the app started could not refresh, so the app forgot the server
and asked for it again, as the web client on another origin already did. A fix on `feat/mobile`
keeps the server, its stored token and the user it had when the refresh cannot reach the server,
and forgets them only when the server refuses the session. The workspace list no longer reads a
server it cannot reach as one with no workspaces, so the app waits with the connection banner
instead of saying the person is not in a workspace.

### [CS-144c] The phone apps: SSO, passkeys and links into the app ✅ shipped
On a phone, *Sign in with SSO* and *Sign in with a passkey* open the server's existing desktop
pages in a sheet over the app, through `tauri-plugin-auth-session`: `ASWebAuthenticationSession`
on iOS, a Custom Tab on Android. The server's page ends at `chat-systems://sso`, the sheet hands
that back to the app instead of to the system, and `addInstanceInBrowser` exchanges the code for
a session as the desktop app does. No server change. Closing the sheet leaves the sign-in page
with no error. *Sign in with SSO* shows once the typed server says SSO is set up.

`tauri-plugin-deep-link` registers `chat-systems://open?url=<link>`. `features/instance/AppLinks`
reads the link the app was opened with and every one that arrives while it runs, and also takes
a click on a link in a message: a link under `/app` of a server the app is signed in to opens in
the app, switching server when it is another one (`lib/appLinks.ts`, `placeOf`); a link to a
server it is not signed in to opens *Add a server* with it filled in. Other links still open in
the system browser.

On Android the deep-link plugin's build script copies its `host=open` filter into every
activity in the manifest, the auth plugin's one included, which would make Android ask which
screen should open a link. The auth plugin's activity is declared once more without a body, so
the script skips it, and an `activity-alias` (`.SsoCallback`) carries the `host=sso` filter
for it.

Checked on the iOS 27.2 simulator and the Android 16 emulator against the local stack and its
mock OIDC provider: SSO in the sheet signing in as `sso@dev.local` with the session in the
Keychain or the Keystore, closing the sheet, the passkey page opening in it, signing in by
emailed code, a message link tapped in a channel opening the message in the app, an outside
link opening in the system browser, and `chat-systems://open` with the app open, in the
background and closed. On Android no dialog asks which app opens either link. One gap stays: on
iOS a link that starts the closed app opens it where it was left, because tao 0.37 drops the URL
a scene is launched with. The fix is in tao 0.38, which Tauri 2.12 does not take yet; CS-146
moves to it before the first release.

QA found one bug in the change itself: following a link re-ran whenever the route changed,
because React Router hands out a new `navigate` per path, so the app went back to the last link
it had been opened with after every navigation. The link handlers now hold `navigate` in a ref
and run once.

### [CS-144d] The phone apps: notifications and huddles ✅ shipped
The phone apps' web views have no `Notification`, so the app takes `tauri-plugin-notification`,
which puts one in the page. The page asks for permission as in a browser, and
`showNotification` sends a message through the plugin with a number for an id, keeping the
click handler under that id until `onAction` reports the notification tapped. On Android the
message goes to a *Messages* channel of high importance, so it shows as a banner, with a
speech-bubble icon drawn for the status bar. A page now counts as away when it is hidden as
well as when it has no focus: a phone app in the background keeps its focus. Preferences calls
the switch *Notifications while the app is open* on a phone.

A huddle keeps going with the screen locked. Android stops a background app's microphone
unless a foreground service of the microphone type holds it, so the app has a plugin of its
own, `tauri-plugin-huddle` (`desktop/src-tauri/plugins/huddle`), whose `begin` starts that
service with an ongoing *In a huddle* notification and whose `end` stops it;
`useHuddleInBackground` calls them while the microphone is open. The iOS app has the `audio`
background mode. The Android manifest now declares the microphone, the camera and the audio
settings, without which the web view never asks for them. The Android web view cannot share
the screen, so the control bar leaves *Share screen* out wherever `getDisplayMedia` is missing.

QA found two faults in the change itself. On Android the first notification came at the
default importance, with no banner, and with the system's info icon, so messages got the
*Messages* channel and an icon of their own. On an iPhone-width screen the huddle's control bar
pushed its first and last buttons off the screen, so the bar now wraps onto a second row.

Checked on the iOS 27.2 simulator and the Android 16 emulator against the local stack: the
permission prompt on both; a direct message sent while the app was in the background showing as
a banner, and tapping it on iOS opening the message; on Android, the microphone prompt, the
*In a huddle* notification with its headset icon, the service running as a microphone
foreground service, and no *Share screen*. In a huddle with the iOS app and a desktop browser
sending sound, the Android screen stayed off for twenty minutes: the phone kept sending and
receiving, and when its sign-in token ran out it reconnected within two seconds with the screen
still off. The iOS simulator, locked for the same twenty minutes, stayed connected and
reconnected the same way. It sends no sound, though: it has no microphone on this Mac, and it
does not suspend a backgrounded app the way an iPhone does. The iPhone side stays unchecked
until the release QA in CS-146.

Two limitations stay. On Android, tapping a notification brings the app forward but does not
open the message: the plugin's Android side drops the notification's data, so the tap arrives
without its id (tauri-apps/plugins-workspace#3550). And the Android web view freezes a page
that has been hidden for about five minutes with nothing playing. If nobody in the huddle makes
a sound for that long, the frozen page cannot reconnect when its sign-in token runs out, so the
phone drops out of the huddle until the screen comes on, and then it rejoins within seconds.

### [CS-145] A push relay for the phone apps ✅ shipped
Apple and Google take a push only from the publisher of an app, so a self-hosted server cannot
reach a closed phone app by itself. The publisher now runs `chat-push-relay` (`backend/relay`),
a small axum service that sends to APNs over HTTP/2 with an ES256 provider token and to FCM
over HTTP v1 with an OAuth token from a service account. It keeps no list of servers: a key is
`<server id>.<HMAC of RELAY_SECRET>`, `issue-key` prints one, and `RELAY_REVOKED_SERVERS` turns
one off. It limits each server to `RELAY_PUSHES_PER_MINUTE`, answers `410` for a token APNs or
FCM calls dead, `503` for a platform it has no credentials for and `502` for anything else, and
logs the server, platform, kind and outcome, never a token or a payload. It runs under the
`relay` compose profile; an instance only gets `PUSH_RELAY_URL` and `PUSH_RELAY_KEY`.

An instance with those set says `relay: true` in `GET /push/key`, and the phone app registers
with `POST /push/devices`: the APNs token (and on an iPhone the PushKit VoIP token) or, on
Android, the Firebase Installation ID, with a P-256 key and auth secret it made for this server
alone. The worker sends a phone the push a browser would get, under the same rules, sealed with
RFC 8291 `aes128gcm` under that key, so the relay carries ciphertext, the token and an expiry
(fifteen minutes for a message, one for a ring) and nothing it could read. On iOS the
`PushService` Notification Service Extension opens it with the key the app left in a shared
keychain group; on Android the app's `FirebaseMessagingService` does. A huddle ring that finds
nobody active goes out as a VoIP push to CallKit on iOS and a high-priority data message to a
self-managed `ConnectionService` on Android, which falls back to a full-screen call notification
when the system refuses the call. Both come through the app's own `tauri-plugin-push`, and the
page's `PhonePush` registers every signed-in server at start, when the app comes forward and
when notifications are first allowed, and opens the message or joins the huddle a tapped push
or an answered ring names, from a cold start too. A phone is forgotten when it signs out, when
any session of its owner is revoked, on erasure and when the relay answers `410`.

QA found these faults in the change itself. The relay's log of a failed send held the device
token, which APNs carries in the URL, so errors now drop the URL. The first push after APNs
closed an idle connection failed, so a send that fails before any answer is tried once more.
The api's call to the relay had no timeout; it now has fifteen seconds. `docker compose build
api worker` stopped on the relay's required `RELAY_SECRET`, which now defaults to empty.
Regenerating the Xcode project dropped the `chat-systems://` link scheme, so `project.yml`
declares it. A message that came while the app was in the background showed twice, once from
the push and once from the page, so the page leaves a hidden phone app to the push when its
server has a relay. Firebase 26 deprecates the registration token, so Android registers with
`FirebaseMessaging.register()` and FCM sends to the `fid`.

Checked against the local stack with the relay on the Mac and a stand-in APNs that hands each
push to `xcrun simctl push`: on the iOS 27.2 simulator the app registered with its key and no
VoIP token; a direct message reached the relay, which sent a JWT-signed push with
`mutable-content` and only ciphertext, and nothing of the message reached either log; with the
app closed the banner came, and tapping it opened the exact message; in the background one
message made one banner; signing out deleted the device before the session, and the next
message pushed nothing. The relay answered `410`, `401`, `400` and `503` where it should. The
Swift and the Kotlin openers both opened payloads the server's sealer made, Unicode, a thread
path and a huddle, and refused a tampered one and a wrong key. The Android 16 emulator build
carries the push service, and without Firebase settings the app starts and registers nothing.

Not checked yet: the simulator does not run a Notification Service Extension for `simctl push`,
so the extension opening a real push waits for an APNs sandbox push and the paid Apple account
in CS-146, with the iPhone build signed with the extension and the keychain group. The
simulator has no VoIP token, so the CallKit ring waits for an iPhone. Android end to end, the
push and the `ConnectionService` ring, waits for the Firebase project.

### [CS-146] Phone release builds, signed by whoever runs the server ✅ shipped

The ticket waited on who would hold the Apple Developer account and the Play upload key. The
answer, on 2026-12-22, is that the project holds neither: each operator publishes their own
phone apps and runs their own push relay. What is left for them is the accounts. A fork takes
its settings as repository variables and secrets, and `phone-release.yml` builds both apps,
sends iOS to TestFlight and, when it has a service account, Android to Play's internal track.
[phone-apps.md](./phone-apps.md) goes through it.

The app's id, name, version and team come from files git ignores: `own.conf.json` for Tauri,
`own.xcconfig` for the push extension, which Tauri does not name, and `own.properties` for
Android, where the Tauri identifier has to stay because it is the Kotlin package. iOS signs in
Apple's cloud with an App Store Connect key, so there is no certificate or profile to make. The
app gained a privacy manifest, which the App Store asks for.

The project moved to Tauri 2.13 and tao 0.38, so a `chat-systems://open` link that starts the
closed iPhone app is no longer dropped.

Building with settings filled in for the first time found these faults:
- Any Firebase value broke the Android build, because Gradle's `resValues` was off.
- `FIREBASE_*` in the environment never reached Gradle, which Tauri starts with an environment of
  its own. The values are read from `own.properties` only.
- With an App Store Connect key Tauri archives unsigned, and then `$(AppIdentifierPrefix)` is
  empty in `Info.plist` and copied as it stands into the signature. The app could not have
  written its push keys. The workflow puts the team id in before the build.
- The push extension kept the project's id and version whatever the app was called.
- The relay's port was open on every interface without TLS; it is on the loopback now.
