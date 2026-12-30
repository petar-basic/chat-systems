# Changelog

What changed between releases, for the people who run an instance. The reasoning behind each
change is in [docs/history.md](docs/history.md); what an upgrade needs from you is in the
upgrade notes of [docs/RUNBOOK.md](docs/RUNBOOK.md).

Images are published for every release:

```
ghcr.io/petar-basic/chat-systems-backend:<version>
ghcr.io/petar-basic/chat-systems-frontend:<version>
ghcr.io/petar-basic/chat-systems-postgres:<version>
```

Set `BACKEND_IMAGE`, `FRONTEND_IMAGE`, `POSTGRES_IMAGE` and `VERSION` in `.env` to run them
instead of building from source (see [Upgrade](docs/RUNBOOK.md#upgrade)).

## [Unreleased]

## [5.0.1] — 2026-12-30

### Upgrading from 5.0.0

- Set `VERSION=5.0.1`, pull the app images and restart `frontend`. There are no migrations and
  nothing to configure.
- The desktop app updates itself.

### Fixed

- The number beside *Huddle* counts the people in it. Before, a shared screen counted as one
  more person.
- In a full-screen huddle, the focus view fits the window. Before, on a wide window, the large
  tile pushed the other people below the edge.

## [5.0.0] — 2026-12-30

### Upgrading from 4.9.0

- Calls and huddles need LiveKit. To keep them, `api` needs `LIVEKIT_URL`, `LIVEKIT_API_KEY`
  and `LIVEKIT_API_SECRET`: an instance that already has the three set does nothing, and one
  without LiveKit sets it up as
  [Huddle SFU (LiveKit)](docs/RUNBOOK.md#huddle-sfu-livekit) in the RUNBOOK says. Without them
  there is no call button, and the API answers `404` to starting a huddle or inviting to one.
  If you want calls without LiveKit, stay on 4.x. `HUDDLE_SFU_THRESHOLD`, and `LIVEKIT_URL`
  on `realtime`, do nothing any more and can be deleted. `HUDDLE_SFU_MAX_PARTICIPANTS` on
  `realtime` still sets how many people a huddle holds (100 unless you set it). It must be at
  least 1: with 0 `realtime` does not start.
- Every API route moves from `/api` to `/api/v1`, and the realtime socket from `/ws` to
  `/ws/v1`. Nothing answers at the old paths, and nothing redirects. Restart `api`,
  `realtime`, `worker` and `frontend` together. The `api` runs migrations 128 to
  132 on start: 128 moves the file links stored in profiles, workspace icons and messages to
  the new path, 129 adds the table of phones that take pushes, 130 adds a column to the
  record of who is in a huddle and an index on the event outbox, 131 adds an index on the
  huddles that are still open, and 132 adds the table of who was notified about which event.
- The first time the new `worker` starts, it ends every old huddle that is still open and has
  nobody recorded in it: up to 100 every 15 seconds, oldest first. The message of each then
  says *Nobody joined*, and nobody is notified.
- Every URL you registered somewhere else changes with it:
  - SSO: the redirect URI at your identity provider becomes
    `<PUBLIC_URL>/api/v1/auth/oidc/callback`.
  - SCIM: the provider's base URL becomes `<PUBLIC_URL>/api/v1/scim/v2`.
  - Incoming webhooks and workflow webhooks: each pasted URL needs the `/v1`.
    *Integrations* and the workflow show the new one.
  - Bots and scripts call `/api/v1`. A socket-mode app keeps working once its base URL is
    changed, because `apps.connections.open` hands it the new socket address.
  - A proxy of your own that routes `/api` and `/ws` by prefix needs nothing. One that
    matches exact paths needs the `/v1`.
- Everyone signs in again once. The browser's refresh cookie now lives under
  `/api/v1/auth`, so the one set before the upgrade is not sent any more.
- Unsubscribe and export links in emails sent before the upgrade stop working. Emails
  still waiting in the outbox get the new links.
- The desktop app updates itself. Until it is on 5.0.0 its SSO sign-in fails, and from
  5.0.0 on it signs in with SSO only to servers on 5.0.0 or later.
- Redis no longer deletes keys to make room. The compose files start it with
  `--maxmemory-policy noeviction` where they had `allkeys-lru`, and `docker compose ... up -d`
  recreates the `redis` container with it. If you run a Redis of your own, set
  `maxmemory-policy noeviction` on it: `redis-cli CONFIG GET maxmemory-policy` shows what it
  runs with, and several managed services default to a policy that deletes keys.
  [Redis memory](docs/RUNBOOK.md#redis-memory) in the RUNBOOK says what a full Redis looks
  like and what to do about it.

### Added

- A client and a server know each other's version. `GET /api/v1/instance/info` reports
  `api_version` and `min_client_version`, the oldest app the server still serves. The web
  client sends its version in `X-Client-Version`. A server that no longer serves that
  version answers `426`, and the app says the server needs a newer app. A server with no
  `/api/v1` gets a banner saying it is too old for this app (CS-141).
- Phone apps for iOS and Android. Each operator builds, signs and publishes their own, under
  their own name and id: a fork, a page of settings and the *Phone release* workflow, which sends
  iOS to TestFlight and makes an APK and an AAB for Android. The apps sign in by password, SSO,
  passkey or emailed code, keep the session in the Keychain or the Keystore, hold huddles with
  the screen locked and open `chat-systems://` links. Step by step in `docs/phone-apps.md`
  (CS-143, CS-144, CS-146).
- Push to the phone apps with the app closed, and a ring for a huddle, through
  `chat-push-relay`, a small service the operator runs next to the server. It forwards encrypted
  payloads and never sees a message. `PUSH_RELAY_URL` and `PUSH_RELAY_KEY` turn it on (CS-145).
- A fork can build the desktop app under its own name and id, with its own updater, Apple
  Developer ID signing and notarisation, and Windows signing, from repository variables and
  secrets alone: *Your own build* in `desktop/README.md`. A fork that sets no updater key gets an
  app that does not update itself, instead of one that updates into this project's app. If your
  fork edited `tauri.release.conf.json`, set `DESKTOP_UPDATER_PUBKEY` now.
- `GET /api/v1/instance/info` reports `calls_enabled`, true when the server has LiveKit. The
  app shows call buttons only where it is.

### Changed

- Every huddle runs on LiveKit from the first person. The peer-to-peer connections between
  browsers that carried a huddle of up to six people are gone, and with them the move to
  LiveKit in the middle of a call.
- The sign-in page, the invitation page and the loading screen show the app's logo, and buttons
  use the logo's purple. The page shows the logo while the app is still loading, instead of
  nothing.

### Fixed

- After switching workspaces, a reconnect could miss events of the workspace you came back to.
  The app now keeps its place in each workspace separately.
- A reminder whose push could not be queued stays due and is tried again. Before, it was marked
  as sent and lost.
- A calendar reminder or daily agenda that could not be sent is tried again. Before, a failed
  agenda was skipped for that day, and a `worker` that stopped midway lost the reminder.
- When notifying one person about a message fails, the retry reaches only the people the first
  try missed. Before, they got no notification.
- Events a stopped or stuck `worker` has not handled are kept for up to 24 hours instead of one,
  up to 10 000 in a workspace. Three new metrics show how far behind each consumer is: see
  [Alerts worth wiring](docs/RUNBOOK.md#alerts-worth-wiring) in the RUNBOOK.
- Copies of forwarded files are removed when the message carrying them could not be saved.
- A lost connection to LiveKit now says so and takes you out of the call. Before, the call
  stayed on screen with nothing coming through.
- Joining a huddle you are already in from another window or device ends it in the first one,
  and says why there.
- A huddle that could not be started says so, instead of nothing happening.
- A person in a huddle no longer leaves it and joins it again on everyone's screen every 15
  minutes, when their sign-in token runs out and the app opens a new connection. A connection
  that closes without the person pressing *Leave* now keeps them in the huddle for 15 seconds,
  and they are taken out only if they are not back by then. Someone who closes the tab or
  loses the network is listed for those 15 seconds, and a huddle they were the last in ends
  15 seconds later. With several `realtime` replicas any of them finishes the wait, so one
  that restarts in that time loses nothing.
- A huddle with one person in it no longer ends when that person's connection is renewed.
  Before, the channel showed it as over and nobody could join it, while the person was still
  in the call.
- With several `realtime` replicas, a person in a huddle is no longer taken out of it by a
  replica they are not connected to any more. It happened after their connection moved to
  another replica (a network change, a renewed sign-in) when the first replica noticed the
  old connection late, and when they had the app open twice and closed or left the huddle in
  one window. The others saw them leave while they were in the call, and a huddle they were
  the only one in ended with *This huddle has ended*. Redis now records through which
  connections a person is in a huddle, and they leave when the last one is gone. Nothing to
  configure, and no sticky routing is needed.
- Stopping or restarting `realtime` no longer leaves people in a huddle who are not there.
  Before, whoever did not reconnect after a restart stayed in the huddle's list, and a huddle
  they were the last in never ended. A replica that is told to stop now starts the 15-second
  wait for everybody it had in a huddle: whoever reconnects never left, and whoever does not
  is taken out and recorded as having left when the replica stopped. A replica takes nobody
  out in its first 35 seconds, so a restart of the only replica that lasts longer than 15
  seconds does not end every huddle before people's apps have reconnected. A replica that is
  killed instead of stopped still leaves such people listed; see
  [Huddle SFU (LiveKit)](docs/RUNBOOK.md#huddle-sfu-livekit) in the RUNBOOK.
- A person who leaves a huddle, or closes the app, soon after their network changed is no
  longer listed in it for up to two minutes more. The connection their app had lost could
  stay open on `realtime` that long and kept them in the huddle: the others saw them in the
  call, and a huddle they were the last in ended that much later. The app now tells
  `realtime` which connection a new one replaces, and the old one stops counting at once. An
  app or a browser tab that is still on the version before behaves as it did until it is
  updated or reloaded. Nothing to configure.
- A person whose connection `realtime` gave up on no longer stays in a huddle, or shown as
  online, with nothing left to take them out. `realtime` stops sending to a connection that
  has 256 messages waiting to be read, which is mostly one whose network went away without a
  word, and in a call where somebody draws on a shared screen that takes under ten seconds.
  Until now it forgot such a connection on the spot, so the 15-second wait never started when
  the connection closed: the person stayed in the huddle's list and was never recorded as
  having left, a huddle they were the last in never ended, and if it was their only
  connection the others were not told that they went offline. An app that had only fallen
  behind could keep a connection on which nothing arrived any more. `realtime` now closes the
  connection at once and treats that like any other close: the person is taken out of the
  huddle after the 15 seconds unless their app is back by then, and is shown offline when it
  was their only connection. An app that was only slow reconnects by itself and catches up.
  Nothing to configure.
- A person who leaves a huddle while their app has no connection to `realtime` is no longer
  listed in it for up to two minutes more. It happened when the network dropped or changed and
  the person pressed *Leave*, or the call gave up, before the app was connected again: the app
  had nothing to send the leave over and dropped it, and the connection it had lost stayed open
  on `realtime` and kept them in the huddle. The others saw them in the call, and a huddle they
  were the last in ended that much later. The app now checks its connection when a person
  leaves, and a leave it cannot tell arrived goes out again over its next connection, together
  with the connection that one replaces; `realtime` then takes the person out at once. An app
  that is closed before it is connected again is still listed until `realtime` closes the old
  connection, and so is an app or a browser tab on the version before. Nothing to configure.
  For WebSocket clients: `huddle.leave` takes the optional `replaces_connection_id` that
  `huddle.join` takes.
- An app that `realtime` disconnected for falling behind is now told so. `realtime` closes such
  a connection with code 4003 (*too far behind*), but until now that code never left the
  server, because it was put behind the 256 messages the app had not read yet. The app saw
  its connection end with no reason, like a network that dropped (code 1006 in a browser).
  The code is now sent ahead of the waiting messages, which the app fetches again when it
  reconnects. `realtime` waits up to 2 seconds for an app to take it and then closes the
  connection anyway, so an app that is gone holds nothing open. What the app does is the same
  as before: it reconnects a second later and catches up. What changes is that the browser's
  network panel and the app's log now tell a connection `realtime` gave up on from one the
  network lost. Nothing to configure.
- Joining a huddle that has ended says that it has ended and closes the window. Before, the
  app said it could not connect, or, after a lost connection, left the window open with
  nobody in it.
- An incoming call stops ringing when its huddle ends, for example when the caller hangs up
  or could not connect, also for someone invited from outside the channel. Before, it rang
  until it was answered or declined.
- A huddle that nobody got into now ends. When the person who started it could not get in
  (the microphone was refused, the call could not be set up, or they left while the browser
  was still asking for the microphone), their app ends it at once. When their app is gone too,
  for example a closed tab, the `worker` ends it two minutes after it was started, which
  leaves time for the browser's microphone prompt. Either way the other person's ring stops
  and the huddle's message says *Nobody joined*. Before, the huddle never ended: the channel
  went on showing it as running and its message offered *Join* until the app reconnected, the
  message never said the call was over, and the other person's ring went on until they
  answered or declined it.
- An incoming call that nobody answers stops ringing after one minute. The call itself goes on
  for as long as the caller stays in it.
- Coming back to a workspace while in one of its huddles no longer plays back who left and
  joined it in the meantime, which made people in the call disappear and come back.
- Desktop notifications from the browser show the app's icon.
- The spinner shown while a workspace loads is in the middle of the page.
- A message or a change that reached the app out of order, or while it was catching up after a
  lost connection, no longer stays missing until the next refresh. After a long time offline,
  lists, the channel list, members and custom emoji refresh too.
- A workflow's reply in a thread puts the thread in front of the person who started it and
  anyone it mentions, as a person's reply does.
- An app's message in the channel, in answer to a button or a message shortcut, is posted only if
  the person who used it could post there: not in an announcement channel they do not moderate,
  nor in a channel they have lost access to. In a thread, the answer now puts the thread in front
  of the person who started it, as any reply does.
- When the database fails before the `worker` has started on an event, it tries the event again
  for about five minutes, instead of losing its notifications, outgoing webhooks, workflow runs
  or custom response.
- A message deleted before its notifications or outgoing webhooks go out is no longer sent.
- After Redis lost its data, a `worker` could stop handling events for every workspace until
  it was restarted. It recovers by itself.
- A Redis that ran out of memory deleted keys to make room, and could delete a workspace's
  events before the `worker` had handled them, or the record that ends a suspended person's
  sessions. It now refuses new writes instead: an event waits in PostgreSQL and arrives late,
  and nothing Redis holds is dropped.
- When the `worker` could not start reading one workspace's events, it stopped handling
  events for every workspace until it could. A full Redis causes that for a workspace that
  has only just become active. The `worker` now handles the others and tries that one again
  every 30 seconds.
- A person who joined or left a huddle while Redis was full or unreachable could be missing
  from the call's record, or stay in it as still there. A call whose last leave was lost
  never ended: its message never said how long it lasted, and somebody invited from outside
  the channel kept its thread. The join or the leave now waits in PostgreSQL like every other
  event and is recorded when Redis takes writes again, in whatever order the two arrive.
  Somebody who showed up in a huddle's list while Redis refused their join is also taken off
  it when they leave, instead of staying there for the rest of the call.
- Leaving a huddle takes its thread back also from someone who joined it a second time while
  in it: from another window or tab, by moving the call to another device, or when their app
  reconnected before the old connection was noticed gone. Before, they went on following the
  thread: it stayed in their *Threads* and later replies notified them, though it was the
  huddle that had made them follow it and they had not written there. A thread they followed
  before the call, or wrote in, stays followed as before. A thread kept that way before the
  upgrade stays followed until the person unfollows it.
- A scheduled message is no longer lost when the `worker` stops or loses the database while
  sending it. It stays due and is tried again. If the server keeps failing for 10 minutes after
  the first try, the message is marked as not sent and its author gets a notification.
- A scheduled message whose attached file was deleted says so and tells its author.
- Rescheduling or canceling a scheduled message at the moment it goes out answers that it was
  already sent, instead of sending it twice or saying it was canceled.
- With `WEBHOOK_ALLOW_PRIVATE_TARGETS` on, an outgoing webhook to a private address was saved
  and then never delivered: the `worker` refused the address whatever the setting said, though
  slash commands and apps were let through. It is delivered now. With the setting off, as it
  is unless you turn it on, nothing changes.
- An app that came back after more than an hour away, to a workspace where nothing had happened
  in the last hour, was told it had missed nothing. Unread counts, the channel list, threads
  and the sidebar kept what they showed before, until a reload. The same happened to an app
  that opened a workspace quiet for over an hour and lost its connection before anything
  arrived. Both now refresh.

## [4.9.0] — 2026-12-28

### Upgrading from 4.8.2

- If you run `docker-compose.prod.yml`, check your mail settings before you restart. It no
  longer reads `SMTP_USE_TLS`. It reads `SMTP_TLS_MODE`, which is `starttls` when unset:
  - `SMTP_USE_TLS` unset or `true` meant implicit TLS, the kind port 465 speaks. To keep it,
    set `SMTP_TLS_MODE=implicit`. Without that, email stops.
  - `SMTP_USE_TLS=false` meant no TLS, as for an internal relay. To keep it, set
    `SMTP_TLS_MODE=none`.
  - For port 587, leave `SMTP_TLS_MODE` unset.
  - Afterwards, *Instance admin → Email → Send a test email* says whether it works.
- Set `VERSION=4.9.0`, pull the app images and restart `api`, `realtime`, `worker` and
  `frontend` together. There are no migrations, and Postgres stays as it is.
- The desktop app updates itself.
- 4.9.0 is cut from 4.8.2 on the `release/4.9` branch. `/api/v1` (CS-141) still waits for
  5.0.0, so no route, webhook or SSO redirect changes.

### Added

- The desktop app speaks the system's language, for its menus, dialogs, tray and *Add a
  server*. It has English, and Japanese from cyberlib. On a system in any other language it
  speaks English (#516, #522).

### Fixed

- `docker-compose.prod.yml` had no way to ask for STARTTLS, so a mail server on port 587
  could not be used. It passes `SMTP_TLS_MODE` now, from ytbjpnu-spec (#517).
- `docker-compose.coolify.yml` did not give the `worker` the `VAPID_*` keys that the `api`
  gets, so the `worker` could not send push notifications (#517).

## [4.8.2] — 2026-12-20

### Upgrading from 4.8.1

- Set `VERSION=4.8.2`, pull the app images and restart `api`, `realtime`, `worker` and
  `frontend` together. There are no migrations, and Postgres stays as it is.
- The desktop app updates itself.
- 4.8.2 is cut from 4.8.1 on the `release/4.8` branch. It carries everything merged since
  4.8.1 except `/api/v1` (CS-141), which waits for 5.0.0, so no route, webhook or SSO
  redirect changes.

### Added

- All of the web app's own text is in Japanese now, from cyberlib. This release brings the
  install banner, the other servers switch, leaving a workspace, the quick switcher, the
  notifications panel, All unreads, Later and reminders, the keyboard shortcuts dialog,
  completing registration from an invite, Lists and list templates, Workflows (the panel, every
  step editor, forms, the run history and the templates), the calendar preferences, the pages
  shown while signing in with SSO or a passkey, the add-server panel, the app connect page, the
  emoji picker, and the remaining notices and error messages (#453 – #509).
- What the server sends is in Japanese too, for people whose language is Japanese: push
  notifications, and what a calendar sets and sends, namely the meeting status, the reminder
  before an event and the morning schedule (#494, #495).
- An untitled list item, and a new list's first view, are named in the reader's language
  (#498, #502).

### Changed

- Dependencies are updated, including jsonwebtoken 12, sqlx 0.9.1, eslint 10.16, vite 8.4
  and vitest 5.1. `<Trans>` from react-i18next replaces the app's own wrapper (#487).

### Fixed

- A DM opened before the workspace's members had loaded (after a reload, or from a link)
  kept saying *Message Unknown user* in the composer after the header showed the name (#468).
- In the workflow editor, *Chosen days* under *Repeats* jumped back to *Every day* or
  *Weekdays*, and the day checkboxes never showed (#482, #484).
- Pausing notifications or marking them read said *We couldn't find that.* when it failed.
  It now says what did not work (#477).
- Advisories in `cross-spawn`, `serde_json` and `libsqlite3-sys` are fixed, and the audit has
  no exceptions left (#483, #487, #500).
- Advisories in `lettre` (SMTP and header injection), `cookie`, `url` and `p521` are fixed:
  lettre 0.11.26, cookie 0.18.4, url 2.5.9, p521 0.14.1.

## [4.8.1] — 2026-11-23

### Upgrading from 4.8.0

- Set `VERSION=4.8.1`, pull the app images and restart `api`, `realtime`, `worker` and
  `frontend` together. The `api` runs migration 127 on start; Postgres stays as it is. The
  migration adds one instance setting, on by default, so nothing changes until an admin turns
  it off.
- The `api` and the `worker` no longer start with an `SMTP_FROM_ADDRESS` that is not a bare
  email address such as `noreply@example.com`, and they name the value. Every email failed
  with such a value anyway (see *Fixed*).
- The desktop app updates itself. Until it is on 4.8.1, it still offers *Add Server…* while
  this server has *Let people connect to other servers* turned off.

### Added

- An instance admin can keep everyone to this server, in *Instance admin → Users → Let people
  connect to other servers*. Turned off, the sign-in page asks for no server URL, the rail
  offers no *Add instance*, a sign-in to another server is refused, and servers added before
  are dropped, with their sessions, the next time the app loads. The desktop app hides *Add
  Server…* while this server is in it. The switch is live and audited as
  `instance.settings_changed` (#445).
- More of the app is in Japanese, from cyberlib: the time zone prompt and the getting-started
  checklist (#443, #448).

### Fixed

- No email went out, the *Send a test email* button included, while `SMTP_FROM_NAME` held a
  `(`, a `,` or a `:`, as in `Chat Systems (Test)`. Any name works now. An `SMTP_FROM_ADDRESS`
  that is not an email address stops the `api` and the `worker` at start, instead of every
  email failing later (#444).

## [4.8.0] — 2026-11-20

### Upgrading from 4.7.2

- Set `VERSION=4.8.0`, pull the app images and restart `api`, `realtime`, `worker` and
  `frontend` together. The `api` runs migrations 112 to 126 on start; Postgres stays as it is.
- Guests already in a workspace become multi-channel guests with no end date, and a guest is
  invited by email from now on (see *Changed*).
- The `worker` reads `WEBHOOK_ALLOW_PRIVATE_TARGETS` too: it delivers outgoing webhooks and
  app events, and checks the address again each time. The compose files pass the setting to
  both services. If you run them another way and turned it on for the `api`, turn it on for
  the `worker` as well.
- Nothing new is required. GIFs wait for a GIPHY API key in *Instance admin*, and each
  calendar for an OAuth app, set up as the
  [RUNBOOK](docs/RUNBOOK.md#google-calendar-and-outlook-calendar) says.
- The desktop app updates itself. Until it is on 4.8.0, someone sharing their screen from it
  sees the others' drawing on their preview only, not over the screen.

### Added

- A workspace admin can make a public channel private, or a private one public, in *Channel
  details → Settings*. Going private, everyone outside the channel loses it at once: its
  messages, files, pins, search results and links, and bots and incoming webhooks of people
  who are not in it stop posting there. Going public asks a second time and says how many
  messages and files the whole workspace can then read; guests still see only their channels.
  A DM, a group DM, an archived channel and a channel everyone joins by default keep their
  type. The channel shows who changed it, and the audit log records it as
  `channel.privacy_changed`.
- A group DM of three or more people can become a private channel, from the button next to
  *Add people* in its header. It keeps its history, threads, files and unread counts, the
  person who converts it names it and becomes its admin, and it moves from *Direct messages*
  to *Channels* for everyone in it, where new people can then be added. It cannot be turned
  back. The workspace's rule for who may make private channels applies, and the audit log
  records it as `conversation.converted`.
- Guests come in two kinds, single-channel and multi-channel, and can have an end date. The
  invite names the guest's channels, and accepting it puts them there and nowhere else. A
  single-channel guest cannot be added to a second channel, nor kept in a group DM that
  becomes a channel, until an admin makes them multi-channel. On the end date the guest leaves
  the workspace within a minute and an open tab says why; the admins, and whoever invited
  them, hear of it in Activity three days before. *Workspace settings → Members* shows each
  guest's kind and date, lets an admin change both, and lists the guests whose access ends in
  the next 30 days. The Slack import keeps a restricted user as a multi-channel guest and an
  ultra-restricted one as a single-channel guest.
- A workspace decides who invites people, in *Workspace settings → General*. Admins only is
  the default: a member's *Invite people* then sends the admins a request, with the
  addresses, member or guest (and a guest's channels and end date) and a reason. Admins hear
  of it in Activity and by email, and approve it, change it and approve, or decline it with a
  note, under *Workspace settings → Members*. The invite goes out from the admin and says who
  asked for it, and the member hears the answer in Activity. A request nobody answers expires
  after 30 days. Set to members, anyone but a guest invites directly, up to their own role.
  The audit log records `invite_request.created`, `approved`, `declined` and `expired`.
- Profile fields of the workspace's own, such as a department, a manager or an office. An
  admin adds them in *Workspace settings → Profile fields* and drags them into order: text,
  a link, a date, a list of options, or a person. Each person fills theirs in under *Edit
  profile*; a field marked *admins only*, such as an employee number, only an admin fills in,
  from the person's profile. The values show on the new profile panel (*View full profile*
  on the hover card), and two fields the admin picks show on the hover card itself. A new
  *People directory* lists everyone, searches names, titles and text fields, and filters by
  an options field or a person, as in *Manager = Ana*; the filters stay in the address, so a
  filtered list can be shared. Bots with `users:read` get the fields and each member's
  values. A person export includes the values, and erasing a person or their leaving deletes
  them. The audit log records `profile_field.created`, `updated` and `deleted`.
- Drafts follow you. What you type in a composer and leave unsent is kept on the server too,
  so it is in the same channel, DM or thread on your other browsers and the desktop app,
  where an open composer takes it when you are not typing there. The newest one wins, so a
  draft typed offline goes up when you are back and does not undo a newer one. Sending a
  message clears its draft everywhere. A channel or DM holding a draft shows a pencil in the
  sidebar. Files are not kept with a draft; it says when some were left behind. Only you ever
  see your drafts. A person export includes them and erasing a person deletes them.
- *Drafts & sent* in the *You* menu, in place of *Scheduled*: your drafts, newest first, each
  opening where it was written and deletable; your scheduled messages; and what you sent
  across channels, DMs and threads, each opening the message.
- Recent searches. With the search box empty, the search panel lists your last 20 searches,
  with their filters and tab, on every device. Picking one runs it again; each can be removed
  and *Clear* removes them all. A search is kept when you submit it or open one of its
  results, not as you type, and repeating it moves it to the top. A search in a channel or
  conversation you have since left keeps its words but no longer names the place.
  A person export includes them and erasing a person deletes them.
- GIFs from GIPHY. Once an instance admin adds a GIPHY API key in *Instance admin*, the
  message box has a GIF button, and `/giphy` followed by words opens the picker on them. The
  picker shows trending GIFs until you type, and a pick sends the GIF with whatever you had
  written, or alone from `/giphy`. GIFs play muted and looping while on screen; with reduced
  motion turned on in the system, they hold still until you point at or focus one. Each
  workspace can turn GIFs off and choose the highest rating, PG unless changed, in
  *Workspace settings → General*. Browsers fetch the search and the GIFs from GIPHY directly,
  as GIPHY requires, so the key is given to every member and GIPHY sees their addresses.
- Custom responses, in *Workspace settings → Custom responses*: when someone writes one of a
  response's phrases, the workspace's bot answers with one of its answers, picked at random, in
  the same channel, or in the thread if it was a reply. Phrases match whole words whatever the
  case, and anywhere in Japanese and other text written without spaces. A response answers at
  most once a minute in a channel, never a message from a bot, an integration or a workflow,
  never in a DM or a group DM, and only where the person who wrote could post. Every member can
  edit them unless an admin sets *Who can edit custom responses* to admins in *General*;
  guests do not see them. The bot is named after the instance until an admin renames it,
  shows the *App* badge, and the audit log records every change as `custom_response.created`,
  `updated` and `deleted`, and a rename as `workspace_bot.renamed`.
- Every huddle has a thread: the *Thread* button in the huddle window opens it beside the
  call, with mentions, files and emoji, and counts unread replies while it is closed. Everyone
  in the huddle follows it while there and keeps following it if they wrote in it; nobody
  else in the channel is notified. Someone invited from outside the channel can read and
  write in that thread, and nowhere else in the channel, until they leave. When the huddle
  ends, its message says how long it lasted and who was in it, and links its replies. A DM
  huddle now posts its message, and keeps its thread, in the two people's DM.
- Anyone in a huddle can draw on a shared screen: the pen on the screen's tile draws in their
  colour with their name at the start, and each stroke fades three seconds after it ends. The
  person sharing sees the strokes on their own preview, and in the desktop app on the real
  screen too, through a see-through, click-through window over a shared display. They can
  turn drawing off from the control bar. Nothing is recorded.
- Clips: the clapperboard in the composer records your voice, your camera, or your screen
  with your voice and, if you like, your camera in a bubble, for up to five minutes. You see
  the clip before it goes, record it again or put it in the message, and send it with text like
  any file. A video clip plays over its first frame and opens in the gallery with the images;
  an audio clip shows its waveform. Both play at 1×, 1.5× or 2× and seek without loading the
  whole clip. Clips are kept, erased, exported and found like the files they are.
- Messages built from Slack's blocks. Bots, incoming webhooks and slash command answers send
  Slack's `blocks` and legacy `attachments` in Slack's JSON, and the message shows them:
  headers, sections with fields, dividers, images, context, buttons, menus and date pickers,
  and attachments with their colour bar, author, fields and footer. A hook copied from Slack
  that sends only blocks is no longer refused, and one that sends text as well keeps its
  layout. What Slack would refuse is refused with a `422` that names the place, such as
  `blocks[0].text: too long`. Search, notifications and emails read the message's `text`, or,
  when a bot sends blocks alone, the text written out from them.
- Buttons, menus and modals that reach the app. An app that turns on *Interactivity* on its
  page hears when someone presses a button or picks from a menu or a date picker in its
  message, as Slack's `block_actions`, over its request URL or its socket. It opens modals
  with `views.open`, `views.push` and `views.update`, and answers a submission with errors by
  block, an updated or pushed view, or nothing to close it. Through the `response_url` it
  replaces or deletes its message, posts in the channel, or answers only the person who
  clicked.
- An app's *Home* tab and its shortcuts. An admin turns *Home tab* on for an app, and its DM
  opens on *Home*, which the app draws for each person with `views.publish`; it changes
  without a reload, and opening it sends `app_home_opened`. An app also offers up to five
  global shortcuts, in the composer's ⚡ menu and the quick switcher, and five message
  shortcuts, under *More actions* on messages in channels its bot is in. Using one sends
  Slack's `shortcut` or `message_action`.
- Apps that preview their own links. An app with `links:read` and `links:write` claims up to
  five domains under *Link previews* on its page. A link to one, in a channel its bot is in,
  sends Slack's `link_shared`, and the app answers with a preview for each link
  (`POST /messages/{id}/unfurls`), drawn under the message with the app's name and icon. A
  claimed link is not fetched by the server.
- Workflows branch, wait and do more. A *Branch* step tests a trigger variable, a form answer,
  a profile field of the person who set the workflow off, or a column of an item an earlier
  step added, with *is*, *contains*, *is empty*, *is greater than* or *is one of*. Each path
  has its own steps, branches nest two deep, and the run carries on after them. A *Wait* step
  waits minutes, hours or days, or until a date and time, up to 30 days. New steps create a
  channel, add people to a channel, set a channel's topic and archive a channel.
- Workflow steps from apps. An app with the new `workflow.steps:execute` scope offers up to
  20 steps of its own, each with typed inputs and outputs, defined on its page or by the app
  (`PUT /bot-apps/me/workflow-steps`). Workflow Builder lists them under the app's name. A run
  that reaches one sends Slack's `function_executed`, and the app finishes the step with its
  outputs, which later steps and branches can use, or fails it with a message the run history
  shows. If the app is turned off or removed, the owner of each workflow that uses it hears of
  it in Activity.
- Google Calendar and Outlook Calendar. Once an admin sets each up, every person connects
  their own calendar in *Preferences → Calendar*. During a meeting with other people their
  status says 🗓️ *In a meeting*, or *Busy* for a private event; an out-of-office event shows
  them away. A minute before each event they accepted, the calendar's bot sends them a DM with
  a **Join** button for a Meet, Teams, Zoom, Webex or Whereby link, by push and in Activity
  but never by email, since the meeting has begun by the time an email would arrive. At 09:00,
  or the time they choose, it sends the day's events. Each of the three can be turned off. A
  status the person wrote themselves is never replaced. Disconnecting deletes the stored
  events and clears the status the calendar set. A person export includes their events and
  erasing a person deletes them.
- More of the app is in Japanese, from cyberlib: the emails, channel privacy and group DMs
  that become channels, guests, invite requests, profile fields and the People directory,
  the audit log, workspace settings and members, retention, exports, the Slack import, SCIM,
  emoji and groups, custom responses, the apps directory and app pages, integrations, app
  Home, shortcuts and interactive messages, link previews, analytics, editing a profile,
  recent searches, drafts and sent, huddles, GIFs, clips, notifications, and the new version
  banner (#385, #393, #395, #396, #397, #399, #400, #402, #406, #410, #411, #413, #416, #419,
  #420, #422, #423, #425, #426, #429, #430, #431, #432, #434, #435, #436).

### Changed

- A guest is invited by email, never by a shared link, and the invite says which channels
  they join; a guest who accepts no longer joins the default channels. Guests already in a
  workspace become multi-channel guests with no end date.

### Fixed

- Opening a link to a channel a guest is not in showed the channel with an error and a *Join
  channel* button the guest could not use; the tab now goes back to the workspace. The same
  request no longer tells someone outside a private channel its name, topic or description.
- An email address with a second `@` or a space in it, which is what two addresses typed
  without a comma between them look like, was accepted, and an invite went to it. It is now
  refused wherever an address is entered.
- In a huddle on the mesh, another person's camera or screen could take the place of their
  sound, and a shared screen did not show. Each track now goes where it belongs. This was
  broken since 2.0.0.
- People whose account was erased or suspended, and the bots of removed apps, were still
  listed in the sidebar's *People*, the DM picker, the quick switcher and @-mention
  suggestions, an erased one as *Deleted user*. They are left out now, as in Slack, and out of
  the new *People directory* too; their old messages keep their author (#439).
- *Workspace settings → General* showed every admin the *Danger zone*, and a soft-deleted
  workspace's banner a *Restore workspace* button, though only an owner or an instance admin
  may delete or restore a workspace. Other admins no longer see them (#407).
- With `WEBHOOK_ALLOW_PRIVATE_TARGETS` on, an outgoing webhook or app request URL on a private
  address was accepted and then never delivered, because only the `api` had the setting. The
  `worker` gets it too, and the Coolify compose file passes it to both (#428).

## [4.7.2] — 2026-11-13

### Upgrading from 4.7.1

- Set `VERSION=4.7.2`, pull the app images and restart `api`, `realtime`, `worker` and
  `frontend` together. There are no migrations; Postgres stays as it is. The desktop app needs
  no update.

### Changed

- Every email is written in its reader's language: the one set in *Preferences → Language &
  region*, or, while that is *Same as my browser*, the browser's language when *Forgot
  password* or *Email me a code* was asked for from it. An invite is in the language of the
  admin who sent it. Text not translated yet shows in English.

## [4.7.1] — 2026-11-12

### Upgrading from 4.7.0

- Set `VERSION=4.7.1`, pull the app images and restart `api`, `realtime`, `worker` and
  `frontend` together. The `api` runs migrations 110 and 111 on start; Postgres stays as it is.
  The desktop app needs no update.
- Password reset and invite links emailed before this release stop working. A reset link
  lived an hour anyway. Somebody whose invite is still open gets a new link from *Forgot
  password* or *Email me a code* on the sign-in page, or from a new invite.

### Changed

- Every email looks the same, in a layout with the instance's icon and name, a button with
  its link written out under it, and a footer saying who it was sent to. Each also has a
  plain-text part. Before, only the invite had more than plain text.
- Every subject names the instance or the workspace: *Reset your … password*, *Sign in to …
  with SSO*, *Your invitation to … has expired*, *You were mentioned in …*. The reset email
  no longer assumes you asked, and says your password stays as it is if you did not.
- An invite says who sent it and when it expires.
- A mention email can be turned off from the email: its footer links to a page that does it,
  and mail apps get a one-click unsubscribe (`List-Unsubscribe`, RFC 8058). The page links to
  *Preferences → Notifications*, which `/app/{workspace}?preferences` now opens.
- Every email has a `Message-ID` on the sender's domain, the same across retries, and
  `Auto-Submitted: auto-generated`, so spam filters and out-of-office replies treat it as
  the automatic mail it is.

### Added

- Setup and the instance admin screens are in Japanese, from cyberlib: first-run setup, the
  users and their roles, who may create workspaces, the workspaces list, the email tab, and the
  screen for somebody in no workspace (#378).

### Security

- The link in a password reset or invite email ends in 43 random characters, and the server
  keeps only their hash. Before, each was a signed token of 400 characters or more, and an
  invite link carried the invitee's address for anyone who saw it.

## [4.7.0] — 2026-11-12

### Upgrading from 4.6.0

- Postgres now has to have [pg_bigm](https://github.com/pgbigm/pg_bigm). The compose files run
  the new `chat-systems-postgres` image, `postgres:16-alpine` with pg_bigm built in, on the same
  data volume: there is nothing to dump or restore. With release images, add
  `POSTGRES_IMAGE=ghcr.io/petar-basic/chat-systems-postgres` to `.env`. On a Postgres of your
  own, install it and add it to `shared_preload_libraries` first; until then the migration stops
  the `api` with a message that says so. See the
  [upgrade note](docs/RUNBOOK.md#upgrade-note-search-needs-pg_bigm).
- Set `VERSION=4.7.0`, pull `postgres` and the app images, and restart `postgres`, `api`,
  `realtime`, `worker` and `frontend` together. The `api` runs migrations 100 to 109 on start;
  the search indexes are built without blocking writes. The desktop app needs no update: it
  shows the server's own pages.

### Added

- More of the app is in Japanese, from cyberlib: search, huddles, the channel screens and
  *Channel details*, threads, the profile card and the DM header, forwarding, scheduled
  messages and polls, and a workspace that couldn't be created (#350, #351, #352, #355, #369,
  #373, #374).

### Changed

- Anyone in a channel who may post in it can change its topic and description, in *Channel
  details → About* or with `/topic`, as in Slack. Guests and people outside the channel can't,
  and in an announcement channel only its moderators can. Renaming a channel still needs a
  moderator.
- The channel hears what changed, as in Slack: "set the channel topic: …", "cleared the channel
  topic", the same for the description, and "renamed the channel from “a” to “b”". Everyone
  viewing the channel sees the new name, topic, description and settings at once, without a
  reload.
- An owner can step down to admin, or leave the workspace, while another owner remains, in
  *Members* and *Leave workspace…*. The only owner is told to make someone else an owner first.
- *Instance admin → Workspaces* lists every workspace with its owners and marks one whose
  owners are all suspended. *Make an owner* makes one of its members an owner, and it is in the
  audit log.
- *Add people* in a DM or group DM starts a group conversation with everyone in it plus the
  people you pick, as in Slack; the conversation you were in stays as it is. Starting a group
  with people who already have one opens that one instead of a second.
- *Analytics* counts imported Slack history on its Slack dates: messages, active people and
  channels for the imported months. History imported before this release stays uncounted.
- *Analytics* counts people with active accounts only, as members and as active members. A
  person who left Slack, imported as a suspended account, and an imported account nobody has
  claimed are no longer counted; what they wrote still counts in the message totals.
- Sending a message while scrolled up in a channel takes you down to it, as in Slack. A message
  from somebody else still waits behind *New messages*.
- A registered slash command typed in a thread is told so: its payload carries
  `thread_parent_id` (null outside a thread), as Slack's `thread_ts`, and an `in_channel`
  answer to it is posted as a reply in that thread.
- Notifications are written in your language. *Activity* and desktop notifications follow the
  language the app is in; push notifications and the mention email digest follow the language
  set in *Preferences → Language & region*, and are English while it is *Same as my browser*.
  A text not translated yet shows in English.
- **API:** a notification has no `title` any more, and neither has the `notification` frame.
  Both carry `data` (`NotificationData`) with what the text is written from (`sender_name`,
  `channel_name`, `keyword`, `item_title`, `list_title`, `assigned`, a system `notice`), and
  the frame's ids moved into it. `body` is only what somebody wrote. Existing notifications
  keep their sender, keyword and item.

### Security

- Nobody can add people to a direct message or a group DM, remove or promote anyone in it,
  leave it, archive it, rename it or set its topic, workspace admins included. Before, a
  participant or an admin could add somebody, who then read the whole conversation.
- An admin can't make an invite for the owner role, and opening an invite link as somebody
  already in the workspace keeps the role they have. Before, an admin could make themselves an
  owner through the API, and an owner or a guest who opened a member link became a member.
- `/invite` follows the rules of adding someone in *Channel details*: guests can't, an archived
  channel takes nobody, and it is in the audit log.
- A slash command stops when its creator is demoted, suspended or removed, as webhooks already
  did: it answers `unknown_command`, and *Apps* says why it stopped. Before, it kept sending
  what people typed to its creator's server.
- Turning a webhook back on gives it a new URL (incoming) or signing secret (outgoing), shown
  once. Before, the URL a removed admin still had posted again, in the new admin's name.
- An app stops when the admin who made it is suspended, removed or deprovisioned through SCIM:
  its token answers 401, its socket closes and no events go out, and its page says why. An
  admin turns it back on from its page, which gives it a new token and signing secret; the old
  ones stay refused.
- Removing or suspending someone deletes the invite links they made, so a removed admin can't
  come back through their own link. Email invites stay.
- Only admins can read a workspace's apps through the API (`GET /workspaces/{id}/bot-apps` and
  `GET /bot-apps/{id}`), which carry each app's request URL and scopes. Members and guests get
  403; the app directory still shows them what it showed before.
- A second Slack import, or *Start again*, no longer puts people back into channels. A channel
  that was already here keeps the members it has, and the report names the channels whose
  Slack members were left out. Somebody removed from the workspace is added to none of its
  channels or DMs. Before, a re-run put a person an admin had removed back into private
  channels.
- A failed Slack import's export, somebody's whole Slack history, is deleted
  `SLACK_IMPORT_KEEP_FAILED_DAYS` days after the run failed (default 7), and the run then says
  it can't be started again. *Discard* under a failed run deletes it at once. Before, it was
  kept for ever.
- *Start again* skips everything written by an account that has since been erased, so it never
  writes back what an erasure removed.
- Emailed sign-in codes have a daily ceiling: after 20 wrong codes in a day an account can't
  sign in by code until the day is over, whatever new codes it asks for, and none are sent.
  Before, about 960 guesses a day were possible with no end. Guessing codes no longer locks the
  account's password sign-in out either.
- Asking for a sign-in code takes the same time for an account and for an address with none,
  so the timing no longer tells them apart.
- An instance admin who is demoted loses the admin panel and every admin action at once. Before,
  the session they held kept it for up to 15 minutes.
- Erasing someone's data deletes their passkeys, authenticator and recovery codes, notification
  keywords, push subscriptions and sidebar sections, and clears their timezone and preferences.
  A hard erase also removes the polls they asked, even on a thread root kept for its replies.
  Every photo of theirs goes from storage, including one from a workspace they had already left.
  The audit row counts each kind, and the erase dialog in *Members* says what goes.

### Fixed

- Search finds a word inside Japanese, Chinese or Thai text, which has no spaces: 会議 finds
  明日の定例会議は10時からです, one character is enough, and half-width ﾐｰﾃｨﾝｸﾞ finds ミーティング.
  The same goes for a word inside a file's name or its text, which then shows a passage around
  it, and in every language a message that holds the word inside a longer one now comes after
  the ones that have the whole word and before the near misses. Every word typed has to appear,
  and `%` or `_` are matched as themselves. Reported in #372.
- A keyword in Japanese notifies inside a sentence (会議 for 明日の定例会議は10時から, AWS請求 for
  今月のAWS請求書) and is highlighted there, and a one-character match is highlighted in search
  results.
- Someone reading a channel without typing no longer gets a push on their phone for what they
  are looking at now and then: a heartbeat answer that comes back a moment later than the one
  before keeps them active.
- Enter sends a message that ends in an emoticon, as `thanks 🙂`. Enter and ⌘Enter used to turn
  the emoticon into its emoji and start a new line, and send nothing. Enter still picks from the
  emoji list while it shows emoji.
- *Instance admin* no longer scrolls the whole window behind its user table.
- *A new version is available* shows on *Instance admin* too, not only in a workspace.
- Unsent messages belong to the person who wrote them: someone else signing in on the same
  browser no longer finds them in the composer.
- Channel visibility reads パブリック and プライベート in Japanese, and the newest English-only
  strings are translated (#358, #370).
- Registering a slash command without channels says *slash_command requires a non-empty
  channel_ids array in config*, not the same for an outgoing webhook.
- Checking a password or a sign-in code no longer holds up other requests on the same server
  thread, which could make a sign-in code request answer *Authentication is temporarily
  unavailable*.
- Messages from someone who has left the workspace keep their name and photo, as in Slack, in
  channels, threads, DMs, search and the sidebar, instead of *Unknown user*. Their profile card
  says *No longer in this workspace* and has no *Message* or *Huddle*. People who left before
  this release get their account name and photo; from now on the name and photo they had in the
  workspace are kept, and they get them back if they rejoin. An erased account reads *Deleted
  user*. Apps with `users:read` get the same list from `GET /workspaces/{ws_id}/former-members`.
- A DM with someone who has left shows the name they had in the workspace, in the sidebar, the
  header and *… is no longer in this workspace*, not their account name.
- A workspace export has `users.jsonl`, naming every person it mentions by id, name and email,
  people who have left included, so every message's author can be told without the database.
- In the desktop app, signing out of a server, or a session that did not survive a restart or
  a password reset, takes its workspaces off the rail and ⌘1–9 and its unread off the Dock and
  the tray at once. Before, they stayed until the app quit, each opening the sign-in page.
- In the desktop app, clicking a notification raised before the page reloaded (as it does for
  a new version) shows that server and nothing else. Before, it could open a different, newer
  message. Both fixes come with the server; the desktop app does not change.
- In the desktop app, clicking a link to another site in a message, a link preview, a bookmark
  or a list opens it in your browser. On a Mac a plain click did nothing and only ⌘-click
  opened it. This needs the desktop app on this release; the server does not change.
- A message scheduled into a DM whose other person has left the workspace is not delivered; it
  fails with "The person you wrote to has left the workspace." A command's answer there is
  shown only to you.
- `/topic` no longer changes the topic of an archived channel.
- `/invite` says who it added by name, not by an id, and saving a channel's topic or
  description updates the channel's header at once instead of after a reload.
- Archiving or unarchiving a DM says that a direct message keeps its settings, instead of that
  only moderators can do it.
- Changing an archived channel's message retention no longer posts a message into it.
- A channel a Slack import archived, and an admin then restored, stays open after the next
  import.
- Once you have scrolled back past the newest 50 messages of a channel, a message you send, one
  that arrives and a thread reply sent to the channel too appear at the bottom, instead of a
  page or more up the history until the window was refocused.
- *New messages* goes all the way to the newest message instead of stopping short of it after a
  long jump, and shows for a message that arrives just after older messages have loaded.
- A channel, DM or thread is no longer marked read while the app is in the background or its
  tab is hidden: a reconnect, a server restart or a new reply used to read it, so the badge went
  out and the mention email was never sent. It is read when you come back to it.
- The *New* line marks what arrived since you last read the channel each time you open it,
  without a reload: it no longer goes missing after messages arrive while you are elsewhere,
  and no longer comes back above messages you have already read. If the last message you read
  was deleted, the line is above the first message after it.
- Unread counts no longer double after switching back to a workspace, or after the connection
  comes back: three new messages show as 3, not 6.
- *Threads* names the channel of a thread in an archived channel or in a public channel you
  left, instead of *Direct message*, and its name opens that channel. An archived channel's
  thread takes no reply there. Before, the name opened a spinner, and the app went back to it
  after switching workspaces.
- A link or a remembered place that is no longer one of your conversations opens the
  workspace instead of a spinner.
- A thread whose first message is deleted while it is open says *This thread was deleted* when
  it has no replies, instead of offering a reply that fails.
- Scheduling a thread reply with *Also send to channel* ticked clears the box, so the next reply
  goes to the thread only.
- Someone invited by email whose invitation has expired, Slack-imported people among them, is
  told so by email when they ask for a sign-in code or a password reset, and to ask the
  workspace's admins for a new one. Before, both screens said an email was sent and none came.
- Making someone a workspace creator or an instance admin shows them *Create workspace* and the
  admin entry at once, in every open tab and in the desktop app, without a reload; taking it
  away hides them the same way.
- Slash commands work in a DM, a group DM, a thread and a *Threads* card as they do in a
  channel, and `/` offers them there too. Before, `/away` or `/dnd 60` typed in a DM was sent to
  the other person as a message. A command typed in a thread answers in that thread: `/shrug`
  posts its reply there.
- A command whose app never answers stops waiting after 30 minutes with *No answer from /x*,
  and one waiting when the connection drops says so once it is back. Each channel, DM and
  thread keeps its own answer, so a second command elsewhere no longer replaces the first one's.

## [4.6.0] — 2026-11-10

### Upgrading from 4.5.0

- Set `VERSION=4.6.0`, pull both images and restart `api`, `realtime`, `worker` and `frontend`
  together. The `api` runs two small migrations on start. After them only instance admins and
  workspace creators can create workspaces, on every instance; give the *Workspace creator*
  role, or switch *Who can create workspaces* to *Everyone*, as the
  [upgrade note](docs/RUNBOOK.md#upgrade-note-only-creators-and-admins-create-workspaces)
  describes. The desktop app updates itself to 4.6.0 within six hours, or at its next start.
  Until it does, its menus still offer *Create workspace* to members, and the server refuses
  it with a message.

### Added

- Only instance admins and people with the new *Workspace creator* role can create a workspace
  or import a Slack export into a new one; everyone else joins the workspaces they are invited
  to, and the rail, the desktop app and the empty start page stop offering to create one. The
  role is given in *Instance admin → Users* and opens nothing of the admin panel. *Who can
  create workspaces → Everyone* in the same place lets anyone who signs in start one again.
  The upgrade applies this to every instance; see the
  [upgrade note](docs/RUNBOOK.md#upgrade-note-only-creators-and-admins-create-workspaces).
- The sidebar, its dialogs, the workspace rail, the desktop top bar, the messages and the
  composer are in Japanese too.

### Fixed

- In the desktop app on a Mac, the first workspace on the rail is no longer hidden under the top
  bar, and the window's close, minimise and zoom buttons stay centred in the bar instead of
  moving back up to where macOS puts them.
- Replies in a thread run together like messages in a channel: several in a row from the same
  person show their name and picture once, not on every reply.
- *Also send to the channel* above a thread's reply box has room above and below it and lines
  up with the box, in the thread panel and in *Threads*.
- Messages scroll all the way down to the message box instead of being cut off a line above
  it. *Someone is typing* floats over the bottom of the messages instead of keeping an empty
  strip for itself.
- A message that arrives in the open channel or conversation while the app is in the background
  is marked read when you come back to the app, as in Slack, so its notification and the badge
  clear instead of waiting until you switch away and back.
- With four or more people typing, *someone is typing* counts all of them instead of leaving
  some out.
- In Japanese, the error under the default notification level in *Preferences* calls
  notification settings by the same name as the rest of the app.

## [4.5.0] — 2026-11-09

### Upgrading from 4.4.2

- Set `VERSION=4.5.0`, pull both images and restart `api`, `realtime`, `worker` and `frontend`
  together. There is no migration and no new setting. The desktop app updates itself to 4.5.0
  within six hours, or at its next start. Its new top bar and the rail's tooltips need both the
  server and the desktop app on 4.5.0. With only one of them updated everything still works,
  but the bar does not line up with the top of the window.

### Added

- The channel header, the huddle buttons in it and the channel's notification menu are in
  Japanese too.

### Changed

- The desktop app has a top bar across the window, like the rail's colour: back and forward
  through where you have been, and a search box for the workspace you are in. The search icon
  in the channel header is gone there, since the bar has it. On a Mac the window buttons sit in
  the bar and the bar moves the window; double-clicking it zooms. The window title is always
  *Chat Systems*, never the server's name. This needs the desktop app and the server both on
  this release.

### Fixed

- On a Mac, the tooltips of *All unreads* and of *Bold*, *Italic* and *Underline* name the keys
  a Mac has (⌥⇧A, ⌘B, ⌘I, ⌘U) instead of Alt, Shift and Ctrl.
- In the desktop app, the workspaces on the rail show the app's own tooltip beside the rail,
  like every other button, instead of the system's. It names the workspace and its shortcut,
  not the server. This needs the desktop app and the server both on this release.

## [4.4.2] — 2026-11-06

### Upgrading from 4.4.1

- Set `VERSION=4.4.2`, pull both images and restart `api`, `realtime`, `worker` and `frontend`
  together. There is no migration and no new setting. The desktop app updates itself to 4.4.2
  within six hours, or at its next start.

### Added

- *Account* and *Security* in Preferences, that is two-factor authentication and passkeys, are
  in Japanese too, so all of Preferences is.
- The few words the shared parts of the app say on their own, such as *(optional)* next to a
  label, *Nothing matches*, *Close* and *Cancel*, are in Japanese too.

### Changed

- Each workspace remembers the channel, conversation or view you left it on, and switching back
  opens it there. The app also starts in the workspace and place you were last in.
- The first switch to another workspace after the app starts shows its channels and messages at
  once: once the current workspace is ready, the app loads up to ten others in the background.

### Fixed

- The empty states in workspace Analytics keep a margin from their dashed border on narrow
  screens instead of running into it.
- A typed emoticon such as `:D` turns into emoji only once a space follows it, so a custom
  emoji shortcode that starts like one (`:Dasd:`) can be typed out.
- Images in messages and link previews that were already shown no longer flash an empty box
  when you switch back to their workspace or channel.
- With `REQUIRE_ADMIN_TOTP` on, members who are not instance admins can turn two-factor
  authentication off again, and an admin who also has a passkey can turn TOTP off and keep the
  passkey as their second factor.

## [4.4.1] — 2026-11-06

### Upgrading from 4.4.0

- Set `VERSION=4.4.1`, pull both images and restart `api`, `realtime`, `worker` and `frontend`
  together. There is no migration and no new setting. The desktop app updates itself to 4.4.1
  within six hours, or at its next start.

### Added

- Signing in with a passkey or an emailed code is in Japanese too.

### Changed

- Tooltips are the app's own: they match the theme, come up quicker than the browser's, open
  at once on the next button while one is showing, and show on keyboard focus too. Touch
  screens never get them.

### Fixed

- A direct message no longer shows as unread when nothing new came in. The sidebar compared
  the last message with when the conversation was read, so your own last message or a reply
  in a thread marked it unread, and *All unreads* counted it while showing nothing. It now
  uses the same count as *All unreads*.
- The bell beside your name shows when notifications are paused, by you or by your schedule:
  it is crossed out, and its tooltip says until when. It turns back on its own when the pause
  ends.
- Every button that shows only an icon names itself on hover: the actions over a message
  (the quick reactions, *Reply in thread*, *Add reaction*, *Save for later*, *More actions*),
  closing and paging an image, *Insert emoji*, *Show formatting*, *Leave huddle* and the rest.
- On a phone, settings and preferences keep the section you are on in view in the row of
  sections at the top, instead of leaving it scrolled off to the side.
- The newest message no longer slips under the composer when someone starts typing or the
  note that it is late for them appears. *Is typing* now has a line of its own that is always
  there, and the list stays at the bottom when the space for it shrinks, so a longer draft or
  an attachment does not hide the last message either.
- In the desktop app on Windows, Ctrl+1 to Ctrl+9 open the first nine entries on the rail and
  Ctrl+Shift+N adds a server, as the *Workspaces* menu says. The page in the window kept the
  keys to itself, so the menu never saw them.
- The Japanese line after asking for a password reset names the service the way the line
  after asking for a sign-in code does.

## [4.4.0] — 2026-11-06

### Upgrading from 4.3.0

- Set `VERSION=4.4.0`, pull both images and restart `api`, `realtime`, `worker` and `frontend`
  together. There is no new setting.
- Migration 96 adds the analytics rollup and migration 97 counts it per channel. Neither scans
  `messages` while it runs: the first `worker` to start after the upgrade counts the history
  once, in one transaction, and the numbers fill in when it finishes. On a large instance that
  can take a few minutes; *Analytics* shows what has been counted meanwhile.
- Who viewed a channel is counted from the upgrade on: the history does not say who read what.
  Messages, the members who posted and reactions go back to the start.
- `channel.read_state` is now a durable event, so the workspace streams in Redis carry one more
  event each time somebody reads a conversation.

### Added

- Workspace analytics. *Workspace settings → Analytics*, for admins, shows the last 7, 30 or 90
  days: members active each day and each week against the total, who joined, and messages each
  day in public channels, private channels and direct messages. A table lists every member
  with the days they were active, the messages they posted and the last day they were active,
  sorted by any column. A member is active on a day they post, react or read a conversation.
  Guests can be left out, and each table exports as CSV. Only counts are kept, never what
  anyone wrote, and the history from before the upgrade is counted once when the worker starts.
- Channel analytics. *Analytics → Channels* lists every channel with the date it was created,
  its members and guests, messages, reactions, the members who posted and viewed it in the
  period and its last message, sortable and exported as CSV. *Quiet channels* lists the
  channels with no message in 30, 60, 90 or 180 days and archives one or a selection after
  asking once; each is archived and audited as from
  *Channel settings*. A channel admin sees their channel's last 30 days in *Channel details →
  Activity*.

## [4.3.0] — 2026-11-05

### Upgrading from 4.2.1

- Set `VERSION=4.3.0`, pull both images and restart `api`, `realtime`, `worker` and `frontend`
  together. There is no new setting. The desktop app updates itself to 4.3.0 within six hours,
  or at its next start; only from then on does it offer *Sign in with a passkey*.
- A passkey belongs to the host in `PUBLIC_URL`, so check that it is the address people open.
  Browsers make passkeys only over HTTPS, or on `localhost`.
- Migration 94 adds `passkeys`; migration 95 adds `email_sign_in_codes` and `instance_settings`,
  with signing in by emailed code on. An instance with SMTP set up offers it at once; turn it
  off in *Instance admin → Email* if you would rather not.

### Added

- Passkeys. *Preferences → Security* adds one (after your password or a code), names, renames and
  removes them, up to ten. *Sign in with a passkey* on the sign-in page needs no email, and
  since the device checks your fingerprint, face or PIN it does not then ask for a TOTP code and
  counts as an admin's second factor under `REQUIRE_ADMIN_TOTP`. After a password, a passkey can
  stand in for the code. A passkey belongs to the host in `PUBLIC_URL`. SSO accounts are not
  offered passkeys. In the desktop app *Sign in with a passkey* opens the system browser, which
  hands the app back the sign-in as SSO does; passkeys are added from a browser.
- Sign in with a code sent by email. *Email me a sign-in code* on the sign-in page emails six
  digits that work once, for ten minutes and five tries; an account with two-factor still gives
  its TOTP code or a passkey after it. The answer is the same whether or not the address has an
  account. *Instance admin → Email* turns it off; it is off while the instance has no SMTP.
  Asking for a code and using it, and a code that runs out of tries, are in the audit log.

### Fixed

- The notification schedule and the "Off" lines for desktop and email notifications say that
  notifications wait in *Notifications*, the list the bell opens. They named an *Activity*
  screen the app does not have.

## [4.2.1] — 2026-11-05

### Upgrading from 4.2.0

- Set `VERSION=4.2.1`, pull both images and restart `api`, `realtime`, `worker` and `frontend`
  together. There is no migration and no new setting; only the web app and the desktop app
  changed. The desktop app updates itself to 4.2.1 within six hours, or at its next start.

### Fixed

- On Windows the desktop rail's tooltips name the workspace shortcut as Ctrl+1 to Ctrl+9, the
  keys that work there. They said ⌘1 to ⌘9 on every system.
- The time zone in *Preferences → Language & region* is one field you type a city or an offset
  into, such as *Tokyo* or *GMT+9*, with a list of matching zones under it showing each one's
  offset and local time. The separate search field narrowed a long system list you could not
  see, and the `Etc/GMT` zones, whose sign reads backwards, are gone from the list. Picking a
  zone there no longer asks at once whether to use this device's instead.
- A value with braces in it, such as `{{name}}`, shows as it was typed in a translated
  sentence. It used to be read as a placeholder and change the sentence around it; today that
  is the address on the page that says a password reset link was sent.

## [4.2.0] — 2026-11-05

### Upgrading from 4.1.1

- Set `VERSION=4.2.0`, pull both images and restart `api`, `realtime`, `worker` and `frontend`
  together. There is no new setting. The desktop app updates itself to 4.2.0 within six hours,
  or at its next start; its rail and title bar take a workspace's custom colours only from then
  on.
- Migration 88 adds `workspace_members.theme`; migration 89 adds `users.preferences`; migration
  90 drops the `'UTC'` default of `users.timezone` and turns every `'UTC'` or empty value into
  "not set", so each person gets their browser's time zone at their next sign-in; migration 91
  adds `title` and `pronouns` to `users` and `workspace_members`; migration 92 turns mention
  emails off by default for members who join from now on; migration 93 adds
  `conversation_departures` and puts back the DM participants that a departure removed before
  this release.

### Added

- A theme for each workspace. *Preferences → Appearance* offers seven themes for the sidebar of
  the workspace you are in, kept on the server, so they follow you to every browser and to the
  desktop app. Only you see your theme, and each workspace has its own. Messages and dialogs keep
  following light, dark or system.
- Custom themes. Pick the four colours of a workspace's sidebar yourself and watch the sidebar
  change as you go, share a theme as one line of colours, import one (a theme copied from Slack
  works too), or let *Surprise me* pick colours that stay readable. In the desktop app the rail
  and the title bar take the colours of the workspace in front.
- Preferences that follow you. Light, dark or system is kept on your account, so another browser
  or the desktop app opens in the mode you picked. *Preferences → Messages & media* adds a
  compact message layout, with the time and the sender on the same line as every message, and
  can collapse images and link previews until you open them.
- Enter can start a new line. *Preferences → Advanced* makes Enter start a new line and ⌘Enter
  or Ctrl+Enter send, in the message box, threads and edits. In both modes Enter keeps working in
  lists, code blocks and the mention and emoji pickers. *Preferences → Mark as read* can open
  every channel at its newest message instead of where you left off.
- Time zones. Your time zone is set from your browser when you sign in, and if they later
  differ the app asks once whether to update it. *Preferences → Language & region* holds it, the
  language, and a 12-hour or 24-hour clock for every time shown. A profile card shows the
  person's local time, and a DM says when it is late or early for them. The notification
  schedule uses the same time zone.
- A title and pronouns on your profile. Set them in *Edit profile* for one workspace, or under
  *Preferences → Account* for every workspace that has none of its own. The profile card shows
  the title under the name and the pronouns beside it, and finding people in the quick
  switcher, a new message or an @mention matches their title as well as their name.
- Text size and typeface. *Preferences → Appearance* makes all text 90, 100, 112 or 125 % and
  offers Inter, Atkinson Hyperlegible and OpenDyslexic besides the system font; code stays
  monospace. Both follow you to other browsers and the desktop app, and a reload opens at the
  size you picked. The fonts come with the app and load only when picked.

### Fixed

- A DM outlives the other person leaving the workspace, or being removed from it. It keeps
  their name, photo and the whole history, says they are no longer in the workspace, and takes
  no new messages until they are back; a group DM carries on without them. When they come back,
  the same DM carries on instead of a new, empty one. DMs that lost their other side before this
  release show that person again after the upgrade.
- Mention emails are off for anyone who joins a workspace from now on, since the desktop app and
  push notifications already reach them. Turn them on in *Preferences → Notifications*. Members
  who were already in a workspace keep the setting they had.
- A message you mark unread in the channel or DM you are reading stays unread until you leave.
  A new message arriving there, or the app reconnecting, used to mark it read again at once.
- A workspace icon with a transparent background sits on the rail's own surface, white in the
  light theme and dark in the dark one, as it does in the web app. The desktop rail used to put
  the colour it gives a workspace's initials behind it.

## [4.1.1] — 2026-11-03

### Upgrading from 4.1.0

- Set `VERSION=4.1.1`, pull both images and restart `api`, `realtime` and `frontend` together.
  There is no migration and no new setting. The desktop app updates itself to 4.1.1: it finds the
  release within six hours, or at its next start, and asks to restart.

### Fixed

- Notifications from the desktop app pop up on Windows. They were sent under PowerShell's app id
  instead of the app's own, which Windows does not show as the app's banner.
- In the desktop app the sign-in page reads "Sign in to" the server's name and asks only for
  your email and password, or SSO. It used to ask for the server's address again, which the
  app already had, and offered to connect to a different server from inside this one's window.
- In the desktop app, ⌘1 to ⌘9 (Ctrl on Windows) open the first nine workspaces on the rail, in
  the rail's order. They used to switch between servers, so with two servers only ⌘1 and ⌘2 did
  anything. The *Workspaces* menu lists the same entries, and each rail tooltip shows its
  shortcut.
- The desktop rail shows each workspace's uploaded icon instead of its initials. The rail
  loaded the icon without the server's session, which the server refuses; the server's page now
  draws it and hands it to the rail.
- Joining or leaving a workspace shows up live. Someone who accepts an invite now sees the new
  workspace in their other tabs and in the desktop rail without a reload, and the members who
  stay see the member list change when someone joins or leaves. Before, only the person who
  left was told.
- A channel's member count and member list refresh when they change. The channel header loads
  its members, pins and bookmarks in one request and kept that answer for five minutes, so
  after the first half minute a refresh got the old list back.

## [4.1.0] — 2026-11-03

### Upgrading from 4.0.2

- Set `VERSION=4.1.0`, pull both images and restart `api`, `realtime`, `worker` and `frontend`
  together. There is no migration and no new setting: SSO from the desktop app uses the SSO you
  already have.

### Added

- A desktop app for macOS and Windows, attached to every release from this one on. It opens
  any Chat Systems server, and several at once:
  - one rail with every workspace you are in on every server, the server's name in each tooltip;
  - native notifications that open the message on a click, and the unread count on the Dock
    and the tray;
  - closing the window keeps it running in the tray, and it can open at login;
  - *Sign in with SSO* goes through the system browser and comes back to the app signed in;
  - the rail and the title bar follow the page's light or dark theme;
  - it updates itself from the latest release, and installs only updates signed with the
    project's key.

  It is not signed with an Apple or a Windows certificate yet, so each system warns the first
  time you open it; [desktop/README.md](desktop/README.md#download) says how to open it.
- *Leave workspace…* in the workspace menu and on the desktop rail. An owner cannot leave, and
  is told so.
- Setting up two-factor shows a QR code of the setup link, drawn in the browser, so a phone's
  authenticator can scan it from a computer screen.
- The RUNBOOK explains [authentik in front of an LDAP directory](docs/RUNBOOK.md#authentik-in-front-of-an-ldap-directory),
  for signing in with directory accounts through SSO.

### Fixed

- Being removed from a workspace or a private channel, or leaving one, takes you to another
  workspace or channel at once, instead of leaving "Something went wrong" on the one you lost.
- Someone in no workspace at all sees "You're not in a workspace yet" and how to create one or
  be invited, instead of an empty page; an old link to a workspace they left opens the app.
- The sign-in, invite and password-reset pages follow the light or dark theme you chose. They
  were always dark until a workspace had been opened.
- The background blur in a huddle loads the MediaPipe files that match its library (1.2.0)
  instead of an older version's.

## [4.0.2] — 2026-10-31

### Upgrading from 4.0.1

- Set `VERSION=4.0.2`, pull both images and restart. Only the frontend changed, and there is no
  migration.

### Fixed

- A failed sign-in says why: a wrong password reads "Invalid email or password" and a wrong
  second-factor code "That code did not match", instead of "Your session expired" for every
  failure. The same goes for an invalid invite or reset link.

### Added

- *Forgot password?* on the sign-in form. It opens the reset page with the email already filled
  in; the emailed link works for an hour, and setting a new password signs out every device. The
  reset pages match the sign-in page.

## [4.0.1] — 2026-10-30

### Upgrading from 4.0.0

- Pull both images and restart `api`, `realtime`, `worker` and `frontend` together so all four
  run 4.0.1; there is no migration.

### Fixed

- Renaming a workspace shows the new name at once in the sidebar header, the tab title, the
  checklist and the notifications menu, instead of after a reload.
- *Workspace settings → Apps* waits for the connected apps before showing the directory, so the
  list no longer jumps under the pointer while it loads.
- Opening a thread puts the cursor in its reply box, so what you type next goes to the thread
  instead of the channel. On a touch screen it waits for a tap, so the keyboard does not cover the
  thread.
- The @mention and :emoji: suggestions stay inside the window: near the right edge, as in a
  thread's reply box, they open leftwards instead of running off screen.
- A deleted message disappears at once, as it does after a reload. Only a message with
  replies stays behind as "This message was deleted", so its thread can still be opened.
- A workspace icon that fails to load shows the workspace's initials instead of a broken
  image, in the workspace rail and in workspace settings.
- Opening a workspace no longer flashes "No channels yet" while its channels are still
  loading.
- The getting-started checklist lays its steps out by its own width, so they no longer wrap
  beside a side panel, and on a phone it starts folded to one line with "Show steps".
- Creating a workspace opens it, instead of sending you back to the workspace you were in.
- A message that arrives while a channel is still loading its history shows up at once,
  instead of only after the channel is opened again.
- A custom emoji added or removed by someone else shows for everyone at once, instead of as
  its `:name:` until a reload.
- The emoji picker offers only the open workspace's custom emoji. After visiting another
  workspace it used to keep offering the first one's.

### Changed

- Typing `/` at the start of a message lists the slash commands this workspace knows, with
  what each one takes. An unknown command is no longer posted as a message: it is refused with
  a note, and stays in the composer to fix.
- *Workspace settings → Apps* keeps the setup of an app nobody has set up folded behind
  "Set up", so five setup forms no longer fill the page.
- Preferences, Workspace settings and Channel details keep one height whichever tab is open,
  and their tabs stay in view while the section scrolls. A workspace setting that saves on its
  own says "Saved" beside the field that changed.
- "(edited)" sits at the end of the message text, and reactions sit above the "1 reply" link.
- Search marks the words that matched in each result, and a long channel name no longer
  pushes the sender's name onto two lines.
- The sidebar's People section says when you are the only one there, with *Invite people* for
  admins.
- The RUNBOOK's *Huddle SFU (LiveKit)* covers a Coolify host: fetching the compose file without
  a checkout, the `ufw` rule that lets the proxy reach LiveKit (without it, `504` after thirty
  seconds), a DNS name that bypasses Cloudflare's proxy, and the Traefik file. *How many people
  one LiveKit holds* explains the hundred-person bound and how to measure your own host.

## [4.0.0] — 2026-10-29

### Upgrading from 3.7.0

- **Set `SECRETS_KEYS` before you upgrade**: `echo "k1:$(openssl rand -base64 32)"`, on the
  `api` and the `worker`. Both refuse to start without it. Keep `JWT_SECRET` unchanged for
  this start: the `api` re-seals what 3.7.0 sealed with it (see the RUNBOOK upgrade note).
- **Set `JWT_SIGNING_KEYS` and `JWT_PUBLIC_KEYS` before you upgrade** (the commands are in
  `.env.example` and the RUNBOOK): the private keys on the `api` and the `worker`, the public
  halves on `realtime`. Upgrade all three together. **Everybody is signed out once**, because
  the HS256 sessions 3.7.0 issued are refused. Remove `JWT_SECRET` once the `api` has logged
  that every stored secret is on a `SECRETS_KEYS` key.
- Migration 82 adds `users.manual_away`; migration 83 adds a key id beside every sealed
  secret; migration 84 adds `command_invocations`; migration 85 adds `users.is_bot`,
  `bot_apps` and `hooks.app_id`; migration 86 adds the event settings to `bot_apps`,
  `app_deliveries` and `app_sockets`; migration 87 adds `huddle_sessions.livekit_room`.
- For WebSocket clients: `presence.batch` and `presence.changed` carry `away` as well as
  `online` and `offline`, and `presence.changed` now also reaches the person it is about.
  For API clients: `PUT /users/me/presence` with `{ "away": true }` sets yourself away.
- For WebSocket clients: a `command.response` frame carries a slash command's late answer to
  whoever ran it. For slash-command apps: the payload has `request_id` and `response_url`,
  the request an `X-Chat-Request-Id` header, and an empty 2xx body now means *answering
  later* instead of an error.
- For API clients: `MemberWithUser` has `is_bot`, `Hook` has `app_id`, and the routes a bot
  token may call carry the `bot` tag and security scheme in `/api/openapi.json`.
- For API clients: `GET /workspaces/{id}/app-directory` lists what is connected and
  `POST /workspaces/{id}/app-requests` asks the admins for an app (10 an hour per person).
- If something other than the bundled nginx sits in front of `realtime`, route `/ws/apps` to it
  as you route `/ws`: socket-mode apps connect there. For WebSocket clients: `channel.updated`
  is now in the replay log, and a `channel.created` event is published when a channel is made.
- Nothing to do for the huddle SFU unless you want it: LiveKit is a separate, optional compose
  file, and without `LIVEKIT_URL` every huddle stays on the mesh as before (see *Huddle SFU
  (LiveKit)* in the RUNBOOK). To turn it on, set `LIVEKIT_URL` on `realtime` as well as on the
  `api`; `HUDDLE_SFU_THRESHOLD` (6) and `HUDDLE_SFU_MAX_PARTICIPANTS` (100) are optional.
  For API clients: `POST /huddles/{id}/sfu-token`. For WebSocket clients: `huddle.members`
  carries the huddle's `transport`, and `huddle.transport` says a huddle moved to the SFU.

### Added

- **Away.** *You → Set yourself away* (or `/away`) shows you away to everyone, in every
  workspace and on every device, until you set yourself active. Ten minutes without using the
  app shows you away too, and the next keystroke shows you active.
- **Slash commands that take their time.** A command's app may answer at once, or acknowledge
  and answer up to five times in the next 30 minutes through a `response_url`, in the channel
  or only to whoever ran it. An app that does not answer in three seconds is tried twice more
  with the same request id, and the person sees *taking a moment…* instead of an error.
- **Apps with a bot user.** An admin makes an app in *Workspace settings → Apps* with the
  scopes it needs and gets a token for it. With that token the app posts, replies in threads,
  reacts, uploads, reads history, opens DMs and looks people up through the same API the web
  client uses, only in the channels it has been added to. Its messages carry an *APP* label,
  what it changes is in the audit log under the app, and removing it revokes the token and
  its slash commands. [docs/bot-api.md](docs/bot-api.md) is the guide, and
  [examples/echo-bot](examples/echo-bot/) a bot in one file.
- **Events for apps, over HTTP or a socket.** An app subscribes to messages, mentions,
  reactions, people joining, and channels being made or archived, in the channels its bot is
  in. Events are posted, signed, to a request URL that has answered a challenge, and retried
  for an hour, after which the app shows as failing; or, in socket mode, an app-level token
  opens sockets to the instance that share the app's events and its slash commands, so an app
  behind a firewall needs no public URL. Delivery is at least once and in order per channel,
  and survives a restart of the worker or the gateway.
- **An app directory.** *Workspace settings → Apps* lists everything connected to the
  workspace: connected apps, the workspace's own apps, webhooks, slash commands and workflows,
  each with who added it and when, what it can do in plain words, the channels it touches and
  whether it is working. Each has a page with *Reinstall*, *Rotate token* and *Remove*, and the
  channel's *Integrations* section links to it. A new app gets its token, and a connected app is
  set up, only after an admin agrees to what it may do, and giving an app another scope asks
  again. Members see the directory read-only, without what touches channels they cannot see,
  and can ask the admins for an app.
- **LiveKit beside the stack, for large huddles.** `docker-compose.livekit.yml` runs a
  LiveKit SFU next to the app, and the API signs a ten-minute token for one huddle's room
  after the same check the realtime gateway runs on join. A huddle moves to it mid-call when
  a join takes it past six people, and nobody's audio drops on the way: each browser keeps
  the mesh playing until it hears everyone over LiveKit. On LiveKit a huddle holds up to 100.

### Security

- **Stored secrets have keys of their own.** Connected apps' client secrets and tokens, TOTP
  secrets and the setup token are sealed with `SECRETS_KEYS` instead of `JWT_SECRET`.
  Rotating `JWT_SECRET` no longer breaks every connected app and second factor, and
  `SECRETS_KEYS` rotates on its own: add a key, put it first, restart, and the API re-seals
  everything, so nobody sets an app up again or reconnects.
- **Sessions are signed with Ed25519, and the realtime gateway can no longer sign one.**
  Tokens are EdDSA with a `kid`; the API and the worker hold the private keys and the gateway
  only the public halves, so a leaked gateway configuration mints nothing. HS256, unsigned
  tokens and unknown key ids are refused. Signing keys rotate without signing anybody out:
  add a key, promote it, retire the old one after the refresh-token lifetime.

## [3.7.0] — 2026-10-29

### Upgrading from 3.6.0

- Pull both images and restart `api`, `realtime`, `worker` and `frontend` together; the API
  runs migrations 80–81 on start, which add `slack_channels.created_by_import` and lowercase
  every email address, so snapshot first. On its first start the worker moves workspace photos
  into the object store's `avatars/` prefix and workspace icons into `icons/`, outside file
  retention (see the RUNBOOK upgrade notes); going back to 3.6.0 means restoring the snapshot.
- **Check for addresses that differ only in case.** Migration 81 refuses mixed-case addresses
  from then on. If two accounts differ only in case it stops before changing anything and names
  them, and the `api` does not start until one is erased or given an address of its own; the
  RUNBOOK says how.
- Channels mapped by an earlier Slack import count as ones it merged into, so a re-run never
  archives them.
- Reactivating an account that has no password and no SSO link (an imported Slack leaver), from
  the admin page or with SCIM `active: true`, leaves it `pending` instead of `active`; invite
  the person to let them in.
- For API clients: `DELETE /admin/users/{id}/data` reports `removed.edits`, `reactions`,
  `votes`, `comments`, `scheduled` and `files` beside `messages`. Taking over a workflow
  gives it a new `webhook_url`, and `POST /workflows/{id}/rotate` makes one on demand; the
  old URL answers 401 in both cases.
- For API clients: `POST /conversations/{id}/read` is gone; a conversation is read like a
  channel, `POST /channels/{id}/read` with the message read up to. Unread counts carry
  `last_read_at` and a first message page `last_read_before_at`, the time of the read.
- For API clients: a workspace photo is uploaded with `POST /workspaces/{id}/profile/avatar`
  and a workspace icon with `POST /workspaces/{id}/icon`; either uploaded through
  `/files/upload` is an ordinary file and no longer readable by the workspace.
  `PATCH /hooks/{id}` with `{ "is_active": true }` turns a stopped hook back on.
- For API clients: `POST /workspaces/{id}/invites` answers `email_status` (`sent`,
  `not_configured`, `failed`, or `null` for a link invite) instead of `email_sent`. Search hits
  from `/search` and `/search/files` carry `channel_name`. A reply to a deleted root with no
  replies left answers 404 instead of 422.

### Security

- **SSO lets nobody around a suspension.** An account already linked to the provider was
  signed in without its status being checked, so a suspended or erased person got a session
  through SSO. Erasing an account now also removes its SSO link.
- **A hard erase removes everything they wrote.** A message others answered kept every earlier
  version in its edit history, and their files, reactions, votes, list comments, scheduled
  messages and the notifications quoting them stayed. All of it goes now, files with their
  stored objects.
- **A hook stops when its creator loses the role.** An outgoing webhook or slash command made
  by an admin who is now a member kept sending channel traffic; it turns off, saying why.
- **A taken-over workflow gets a new URL.** The old owner could still start it from the link
  they knew. *New URL* in the workflow replaces it at any time.
- **A Slack import keeps out of private channels.** A private Slack channel merged into a local
  private channel of the same name, adding Slack's members to it and its history to theirs.
  Private channels never merge now; a taken name becomes `<name>-slack`.
- **A re-import leaves a merged channel open.** Running an import again, or *Start again*,
  archived a local channel the first run had merged an archived Slack channel into.
- **An archived channel is read-only all the way.** Editing, deleting and pinning a message,
  voting in a poll, adding or removing members, bookmarks, renaming and starting a huddle still
  changed an archived channel; every one answers 403 now, and the client hides them.
- **A guest calls only whom they could message.** Starting a DM huddle checked only that the
  other person was in the workspace, so a guest could ring a member they could not message, and
  invite them into a huddle. Both follow the DM rule now.

### Fixed

- **An archived private channel can be found again.** The sidebar leaves archived channels out
  and *Browse channels* listed public ones only, so nobody could reach one to unarchive it. Browse
  now lists those you are a member of, under the archived public ones.
- **A message that arrives while a channel opens is shown.** The first page of a channel was
  still loading when a new message came in over the socket, so the message was dropped until
  the next reload. It now reloads the page instead.
- **Read state matches what you read.** *Mark all read* could leave a channel's read position
  on a reply kept in its thread, so opening it loaded the whole history looking for it. A
  mention in a reply also sent to the channel stayed unread after reading the channel, and its
  email went out. A reply notification under a deleted message opened nothing, a DM opened at
  an old *New* line, and a keyword quoted in a forward alerted its owner. Each now behaves as
  it does in a channel.
- **A failed send stays where you sent it.** A reply from the *Threads* view that failed
  vanished from its card, a failed message was lost on reload, a send the server took just before
  the request failed showed twice, and scheduling dropped a file that had failed to upload. The
  card shows the failed reply with *Retry* and *Discard*, failed messages survive a reload, a
  delivered message never keeps a failed copy, and scheduling refuses a failed file as sending
  does.
- **An address works in any case.** An invite to `Ana@Firma.com` made an account SSO could not
  find as `ana@firma.com`, so it refused or made a second one, and signing in with the password
  needed the exact case. Addresses are stored lowercase now.
- **A workspace photo stays.** It was a file of that workspace, so file retention deleted it with
  old attachments. It has a place of its own now, shown to that workspace's members.
- **A stopped hook can be turned back on.** One switched off because its creator left or lost
  the channel could only be deleted and made again; *Integrations* has *Turn on*, and whoever
  turns it on becomes its creator.
- **Push goes to the device you are using.** A laptop shut mid-use counted as active for up to
  two and a half minutes, holding back push to the phone; it now stops within about 30 seconds,
  and leaving or hiding the page says so at once. The push badge counted notifications from
  workspaces you had left, and a desktop notification from a second server opened nothing. The
  badge now matches the app's, and the click opens the message on its server.
- **The survey's small things.** A search hit from a public channel you are not in names its
  channel. A thread whose deleted root lost its last reply shows no composer. An export's date
  range covers edits, reactions, polls and votes, not only messages and files. An invite whose
  email failed says so instead of claiming email is not set up. A card in *Threads* has
  *Also send to* and scheduling, as the thread panel does.
- **Everyone sees the workspace icon, and it stays.** It was an ordinary file with no message,
  so only the admin who uploaded it could load it, file retention could delete it, and a
  replaced one was never removed. It has a place of its own now, shown to the workspace's
  members.

## [3.6.0] — 2026-10-28

### Upgrading from 3.5.0

- Pull both images and restart `api`, `realtime`, `worker` and `frontend` together; the API
  runs migrations 75–79 on start, which add the `huddle_invites` table,
  `hooks.disabled_reason`, a thread target on scheduled messages, one pending mention email
  per person and message, and `slack_imports.heartbeat_at`, so snapshot first. On its first
  start the worker moves every account photo into the object store's `avatars/` prefix (see
  the RUNBOOK upgrade note); 3.5.0 cannot read photos there, so going back means restoring
  the snapshot.
- **Re-send pending email invites.** An emailed invite link now names the invite it stands
  for, and links sent before the upgrade do not: they answer *Invalid or expired invite*.
  Revoke and re-send any email invite that has not been accepted yet. Shared invite links are
  unaffected.
- For WebSocket clients: `huddle.join` needs only `huddle_id`; `channel_id`, `workspace_id`
  and `dm_partner_id` are ignored.
- For API clients: `GET /messages/{id}/thread` takes `limit` and `cursor` instead of
  `offset`, returns the newest replies first, and includes reactions. A deleted message with
  replies is listed as a tombstone (`deleted_at` set, empty `content`).
- For API clients: `copy_attachments_from` on `POST /channels/{id}/messages` is now
  `forwarded_from`; it also records `metadata.forwarded_from`.
- For API clients: reading a channel no longer marks its threads' notifications read;
  `POST /threads/{id}/read` does. A push's `badge_count` is the total across workspaces, and a
  thread reply not sent to the channel no longer counts in the channel's unread counters.
- For WebSocket clients: send `{ "type": "activity", "active": bool }` when the person starts
  or stops using the app. Push is held back only while a session says it is active, so a
  client that never sends it gets push even with its socket open. A `huddle.ring` to somebody
  who paused the workspace is no longer delivered.
- For API clients: `POST /users/me/avatar` takes a multipart `file` and sets the account photo.
  An account photo set with `PATCH /users/me` to a workspace file is no longer readable to the
  workspace.
- For API clients: `ImportRun` carries `retryable`, and
  `POST /workspaces/{ws_id}/slack-imports/{import_id}/retry` queues a failed run again. An
  import report counts `guests`, `users_suspended` and `channels_archived`.
- Building the frontend image yourself: pass `--build-arg PREVIOUS_IMAGE=<the frontend image
  you run now>` to keep its chunks for tabs opened before the upgrade, and
  `--build-arg APP_VERSION=<version>` to name the build. A proxy in front of the frontend
  should not cache `index.html` or `version.json`; nginx now sends `no-cache` for both.
- For API clients: posting, reacting, scheduling and incoming webhooks answer 403 on an
  archived channel. `POST /channels/{id}/unarchive` undoes `DELETE /channels/{id}`, both
  publish `channel.updated` (`is_archived`), and *Browse channels* lists archived channels
  with `is_archived`.
- For API clients: `POST /workspaces/{id}/invites` returns the invite with `invite_url` and
  `email_sent`, and `GET /workspaces/{id}/invites/{invite_id}/link` hands out a pending email
  invite's link again. An empty `SMTP_HOST` now means no email: invites say so instead of
  claiming they were sent.

### Security

- **A private channel's huddle is its members'.** Joining a huddle is checked against the
  huddle itself: its channel's members, the two people of a DM huddle, or someone invited
  from inside it. *Active huddles* lists only channels you are in, and only someone in a
  huddle can invite to it.
- **An email invite ends when the invite does.** Revoking it, its expiry and its use limit now
  stop the emailed link too, and the role it grants is the one the invite has today.
- **A private channel's member list is its members'.** `GET /channels/{id}/members` follows
  the same access as reading the channel.
- **A suspended or removed person stops acting.** Suspending or erasing an account turns off
  every webhook, slash command and workflow that person set up, and removing someone from a
  workspace turns off theirs there; activating the account again does not turn them back on.
  Each scheduled message, workflow run and webhook also checks its author when it fires: a
  suspended author's scheduled message fails with `author_inactive`, and a webhook whose
  creator can no longer read its channel turns itself off and says why under *Integrations*.
- **A workflow whose builder left can be taken over.** A workspace admin opens it under
  *Workflows* and chooses *Take over*; it becomes theirs, stays off until they turn it on, and
  the audit log records it.
- **A private Slack channel stays private.** The Slack import merges a channel into an
  existing one of the same name only when both are the same kind; otherwise it imports it as
  `<name>-slack` and says so in the report.

### Fixed

- **Opening a message lands on it.** From *Activity*, a desktop notification, a phone push or
  search, a direct message opens its conversation, a thread reply opens its thread scrolled to
  it, and a public channel you have not joined opens on the message with *Join channel*. Old
  message links resolve the same way, and a message that is gone says so instead of opening
  `#general`. `GET /messages/{id}/location` says where a message lives; push payloads and the
  `notification` frame carry `thread_parent_id`.
- **Search goes past twenty.** *Show more* pages through message and file results.
- **Threads keep up.** A long thread reads back to its first reply with *Show earlier
  replies*. Deleting a reply takes it off the count, and an open thread shows other people's
  reactions, pins and deletions as they happen. A deleted parent with replies stays as *This
  message was deleted*, so its thread stays together; retention removes a thread once its last
  reply is past the period, and no reply ever appears in the channel on its own. Replies can
  be sent to the channel too with *Also send to #channel*, and scheduled from the thread
  composer.
- **Sending never loses work.** A message or thread reply that fails to send keeps its text
  and files, survives a refresh of the list, and offers *Retry* (with the same files) or
  *Discard* (back into the composer). Files in the composer stay with their channel when you
  switch away, and a file that failed to upload says why and must be retried or removed
  before sending. A scheduled message that failed shows the reason with *Send now* and
  *Remove*. Forwarding a message no longer notifies the people or the `@channel` in the
  quote.
- **Unread, Activity and the badge agree.** Reading a channel or DM clears its Activity rows,
  reading a thread clears the thread's, and a message or mention that arrives in the channel
  you are looking at is read at once instead of leaving a badge. A reply kept in its thread no
  longer marks the channel unread. A mention from another workspace no longer lands in the
  open one's sidebar, and the app icon always shows the total across workspaces, push
  included. A channel with unread messages opens on the first of them under the *New* line,
  also on a fresh load, with *Jump to first unread* while it is above the view; *New
  messages* sits over the list again instead of under it.
- **Notifications arrive once, where they should.** *Email me what I missed* goes out for a
  mention or DM still unread five minutes later, whether or not a push was sent, never for one
  you have read, once however often the event is redelivered, and with a link to the message
  (or the workspace, for several). An open tab nobody is using no longer holds back push:
  push waits only while a window is in front and in use. A paused workspace does not ring for
  huddles, and the pause menu names the workspace it pauses. A webhook's creator is notified
  of what their hook posts, under the bot's name. *Preferences → Notifications* has the
  *Desktop notifications while the app is open* switch, and a desktop notification and a push
  about the same channel replace each other instead of showing twice.
- **Waking up reconnects, and a deploy no longer breaks an open tab.** The socket reconnects
  as soon as the network comes back or the tab is shown again, instead of waiting out its
  backoff, and a socket left half-open by sleep is replaced within two seconds. Switching to
  a workspace you joined after connecting shows you online there at once. A gap too long to
  replay now also refreshes unread counts, pins and the sidebar. After a deploy, an open tab
  shows *A new version is available* with *Reload*, a lazy page or the emoji picker whose
  chunk is gone reloads once onto the new build, and release images keep the previous
  release's chunks.
- **An archived channel is closed.** Nothing can be posted, reacted, scheduled or sent by a
  webhook into it; its composer becomes an *Archived* bar, and workspace admins and the
  channel's admins can *Unarchive* it there. Archiving and unarchiving post a line in the
  channel and reach everyone viewing it at once.
- **An export without DMs has no DM files.** `files.jsonl` follows the same DM choice and date
  range as the messages.
- **A retention audit row counts its own workspace.** Each workspace's *Retention purge* entry
  used to carry the totals of every workspace purged before it in the same run.
- **Joining a channel you were looking at goes live.** After *Join channel* on a channel opened
  without being in it, new messages and changes arrived only after a reconnect.
- **Inviting works without email.** Every invite shows its link to copy, and the form says
  when email is not set up instead of *Invite sent*. *Workspace settings → Members* lists
  pending invites with *Copy invite link* and *Revoke*.
- **SSO from an invite lands in the workspace.** The invite page offers *Continue with SSO*,
  and the invite is used on the way back from the provider, activating the invited account.
- **Forgot password does the right thing.** Somebody invited but not registered gets their
  invite again, an SSO account is told to sign in with SSO, and a too-short new password no
  longer uses up the reset link.
- **An account photo shows everywhere and stays.** A photo set under *Preferences → Account*
  is the account's, not a file of the workspace that was open: every workspace you share with
  someone shows it, and file retention no longer deletes it. Replacing or removing a photo
  deletes the old one.
- **A status picked as *Edit profile* opens is kept.** The form showed before the workspace
  profile had arrived, and its arrival then reset the emoji already picked.
- **A Slack import keeps what it found.** Slack guests arrive as guests, people who had left
  Slack arrive as suspended accounts with their name still on their messages, and archived
  channels arrive archived. Reactions map through the full emoji set, skin tones included, and
  the workspace's custom emoji. An import that was running when the worker restarted is marked
  failed after five minutes, and *Start again* picks it up where it stopped.

## [3.5.0] — 2026-10-27

### Upgrading from 3.4.2

- Pull both images and restart `api`, `worker` and `frontend` together; the API runs
  migrations 73–74 on start, so snapshot first. Migration 73 copies each live status into every workspace
  the person is in (a custom emoji only where that workspace has it), then drops the status
  columns from `users` and the unused `user_preferences` and `bookmarked_messages` tables.
- Migration 74 does the same for notifications: a running pause, the notification schedule
  and the mention-email switch are copied into every workspace the person is in, and leave
  `users`. Nobody loses a pause or a schedule. Both drop columns, so going back to 3.4.2
  means restoring the snapshot.
- For API clients: `PUT`/`DELETE /users/me/status` are now
  `PUT`/`DELETE /workspaces/{id}/profile/status`, and `UserPublic` no longer has
  `status_emoji`, `status_text` or `status_expires_at`. Members gain `bio`.
  `/notifications/dnd`, `/users/me/notification-schedule` and `/notifications/email` are now
  `/workspaces/{id}/notifications/dnd`, `…/schedule` and `…/email`.

### Added

- **A profile of your own in each workspace.** Name, photo, bio and status are set per
  workspace in *Edit profile*; a status set in one workspace no longer shows in the others. A
  name, photo or bio left empty shows the account's, edited in *Preferences → Account*. The
  hover card shows the bio. API: `GET`/`PATCH /workspaces/{id}/profile`.
- **Notification settings of your own in each workspace.** Pausing notifications (the *You*
  menu, the Activity panel or `/dnd`), the notification schedule and *Email me what I missed*
  apply to the workspace they were set in; the others keep notifying. *Preferences →
  Notifications* names the workspace it changes.

## [3.4.2] — 2026-10-27

### Upgrading from 3.4.1

- Pull both images and restart `api`, `worker` and `frontend` so all three run 3.4.2; there is no migration.

### Fixed

- **React with a custom emoji.** The emoji picker has a *Workspace* category with the
  workspace's own emoji, in the composer, on a message and for a workflow's reaction trigger.
  A reaction used to be refused above eight characters, so `:party-parrot:` could not be one.
  API: `POST /messages/{id}/reactions` takes a `:shortcode:` the workspace has, and answers 422
  for one it does not.
- **The status emoji comes from the picker**, workspace emoji included, instead of a text box
  that took any sixteen characters. A custom one shows as its image wherever the status does;
  in a workspace without it, as its `:shortcode:`.

## [3.4.1] — 2026-10-27

### Upgrading from 3.4.0

- Pull both images and restart `api`, `worker` and `frontend`; there is no migration.

### Fixed

- **Custom emoji show.** Their image answered 404, because the download route only knew
  uploaded files, so a custom emoji was a broken image everywhere: in *Custom emoji*, in
  messages and in reactions. Anyone in the workspace can now load it, and a new one is stored
  under its image type, so local storage serves it as an image.
- **Typing `:name` offers the workspace's own emoji**, first, above the standard ones;
  choosing one inserts `:name:`.

## [3.4.0] — 2026-10-27

### Upgrading from 3.3.0

- Pull both images and restart `api`, `worker`, `realtime` and `frontend` together; the API
  runs migrations 71–72 on start, so snapshot first. Neither rewrites existing rows.
- For API clients, two shapes change in a way a strict client notices:
  `POST /workflows/{id}/publish` is now `POST /workflows/{id}/enable`, and
  `PATCH /workspaces/{id}/retention` replaces the whole policy, so a client that saves it must
  now send `channel_overrides` too, or it switches them off. Everything else is added.
- Migration 71 adds `retention_policies.channel_overrides` and the `channel_retention` table;
  channel periods are off for every workspace until an owner turns them on.
- Migration 72 (`instance_setup`) needs nothing on an instance that already has an instance
  admin, and it prints no setup token. `ADMIN_PASSWORD` is optional now; once the instance is
  up, remove it from `.env`.
- `POST /workspaces/{id}/workflows` creates a workflow that is already on. A workflow saved as
  a draft before the upgrade is one that is off; *Turn on* starts it.
- `GET /instance/info` gains `setup_required`. `GET /channels/{id}/messages` answers
  `{ data, unread_notifications? }`; the second field is there only when the request asked for
  `mark_read=true`, so a client that reads `data` sees no change.

### Added

- **A new workspace says what to do next.** While it has fewer than three members or no
  channel but `#general`, its admins see a checklist above the messages: *Invite your team*,
  *Create a channel*, *Set an icon*, *Connect SSO*. Each is ticked once done, and the list can
  be dismissed. An empty channel says what it is for and offers *Add people* and *Add a
  bookmark*.
- **First run from the browser.** With no instance admin, the API logs a one-time setup
  token on every start, and `/setup` takes it with the first admin's name, email and password
  and the first workspace's name. `ADMIN_EMAIL`/`ADMIN_PASSWORD` still work for scripted
  installs. API: `POST /setup`.
- **Send a test email**, at the end of setup and in *Instance admin → Email*, says in words
  why mail did not go: nothing listening at `SMTP_HOST`, the wrong TLS mode, or credentials
  refused. API: `POST /admin/email/test`.
- **Retention per channel.** An owner can let channels keep messages for their own period
  (*Data retention → Let channels keep messages for their own period*); a channel's admins then
  choose a number of days, forever, or the workspace default in *Channel settings*. The
  channel gets a message saying who changed it, and the audit log a `retention.changed` row.
  Files and lists keep the workspace period. API: `GET`/`PUT`/`DELETE
  /channels/{id}/retention`, and `channel_overrides` on the workspace policy.
- **Screens for what was API only.** *Workspace settings* gains *Data retention* (owner): keep
  messages and files forever or for a number of days, with the count the change would remove
  now shown before saving; *Exports*: start a workspace export, follow it, download it once;
  and *SCIM provisioning* (instance admins): create, rotate and revoke tokens, each shown once.
  An instance admin exports or erases a person from their row in *Members*; erasing names what
  goes and asks for the person's name.
- **API:** `GET /workspaces/{id}/exports` lists a workspace's exports and
  `GET /workspaces/{id}/retention/preview` counts what given periods would remove; the
  `/admin/scim/tokens` routes are in the OpenAPI document. Rotating a revoked SCIM token now
  answers 404 instead of minting a replacement.
- **API:** `GET /channels/{id}/context` returns a channel's members, pins, bookmarks, lists
  and workflow shortcuts in one request. `GET /channels/{id}/messages?mark_read=true` marks the
  channel read along with its newest page.
- **What touches a channel, in the channel.** *Channel details → Integrations* lists the
  incoming webhooks, outgoing webhooks, slash commands and workflows that post into or read
  a channel, for everyone in it. A channel admin adds an incoming webhook there without a
  workspace admin, sees its URL once, and can make a new URL or remove it. The workspace
  *Integrations* section links each hook's channels.
- **Who may notify a whole channel, and who may make one.** *Workspace settings → General*
  has a *Permissions* group: who can build workflows, use `@channel`, `@here` and
  `@everyone`, and create public or private channels, each every member or admins only.
  *Channel details → Settings* turns the three broadcasts off for one channel. The composer
  offers them only to someone who may use them, and in a channel of more than 25 people asks
  *This notifies N people. Send anyway?* first. *Create channel* offers only the kinds the
  person may make, and is gone when they may make neither.
- **API: who may notify a whole channel, and who may make one.** Workspace `settings` take
  `broadcast_mentions`, `public_channel_creators` and `private_channel_creators`
  (`members`, the default, or `admins`) through `PATCH /workspaces/{id}`, and a channel's
  `settings.allow_broadcast_mentions` (on by default) through `PATCH /channels/{id}`. A
  message, poll or scheduled message with `@channel`, `@here` or `@everyone` the author may
  not use is refused with 403 and the reason; one already queued, or sent by a workflow,
  goes out without notifying anyone. In the OpenAPI document `WorkflowBuilders` is now
  `WhoMay`.
- **API:** `GET /channels/{id}/integrations` lists the incoming webhooks, outgoing webhooks,
  slash commands and workflows that touch a channel, for anyone in it, without URLs or
  secrets. A channel admin may now create, reveal, rotate and delete the incoming webhooks of
  their own channel; every other hook still needs a workspace admin.
- **Form answers as fields.** A workflow message with the form answers below it shows them as
  labelled fields in two columns instead of a tall stack of paragraphs; the message text is
  unchanged.

### Changed

- **A message the server refuses says why** (*Only workspace admins and this channel's admins
  can use @channel, @here and @everyone*) instead of *Message failed to send*. A network or
  server failure still says the latter.
- **Channel settings is now *Channel details*,** open to everyone in the channel from ⋯, with
  *About*, *Settings* (moderators) and *Integrations*. The header's *Integration* badge opens
  *Integrations*.
- **Workspace settings in one dialog.** The workspace menu is down to *Invite people*,
  *Workflows* and *Workspace settings*; the last opens one dialog with *General*, *Members*,
  *User groups*, *Custom emoji*, *Apps*, *Integrations*, *Slack import* and *Audit log* for an
  admin, and the four a member uses for everyone else. *General* saves as you change it, like
  *Preferences*. `?settings=<section>` in the address opens a section.
- **Escape closes only the topmost thing**: a confirmation inside a dialog, not both.
- **The invite form shows only to admins**, who are the only ones the server lets invite.
- **The channel header has one members button**, the people count, and the pin button shows
  how many are pinned. *Channel settings* moved into the header's ⋯ menu. Every header icon
  has a tooltip.
- **Workspaces without an icon differ in the rail**: a tile coloured from the workspace and up
  to two letters (*Dev Team* → *DT*, *Design* → *De*).
- **The README lists what ships**, grouped as the app is.
- **Fewer requests.** Signing in makes 24 requests instead of 31, and none of them twice. Opening
  a channel for the first time makes two instead of eight.
- **Workflows have no drafts.** *Create workflow* saves a new workflow and it starts running;
  an existing one has *Save changes*, *Turn off* and *Turn on*. A draft had to be complete to
  save anyway, and once saved it looked exactly like a workflow somebody had turned off.

### Fixed

- **A channel opened on start or from a link is marked read.** Only a click in the sidebar
  used to mark it, so its unread count came back after a reload.
- **A new channel opens once created.** It used to leave you in `#general`, because the app
  went to the channel before its list knew about it.

## [3.3.0] — 2026-10-24

### Upgrading from 3.2.0

- Pull both images and restart `api`, `worker`, `realtime` and `frontend` together; the API
  runs migrations 57–70 on start, so snapshot first. Two upgrade notes in the RUNBOOK cover
  what runs after: [text inside files](docs/RUNBOOK.md#upgrade-note-text-inside-files-becomes-searchable)
  and [lists](docs/RUNBOOK.md#upgrade-note-lists).
- For API clients, three shapes change in a way a strict client notices: `ChannelMember`
  loses `notifications` and `is_muted`, the `notification` frame's `priority` is now `kind`,
  and `GET`/`PATCH /notifications/dnd` answer `{ dnd_until, schedule_paused_until }`. The web
  client in this release already speaks the new shapes. Everything else is added.
- Migration 57 adds the `notify_level` type, `workspace_members.notify_default`,
  `channel_members.notify_level` and `pending_mention_emails.direct`, and drops
  `channel_members.notifications` and `channel_members.is_muted`, which nothing read. The
  `ChannelMember` API shape loses those two fields, and the `notification` frame's
  `priority` is now `kind`.
- Migration 58 adds the `keyword` notification type, the `notification_keywords` table and the
  `keyword_pattern()` function.
- Migration 59 adds `notification_schedules`, `users.dnd_override_until` and the
  `schedule_paused_until()` / `notifications_paused_until()` functions. `GET`/`PATCH
  /notifications/dnd` now answer `{ dnd_until, schedule_paused_until }` rather than
  `{ dnd_until }`.
- Migration 60 adds `files.search_name` (generated) with a trigram index, the `file_kind`
  type and `file_kind_of()`, and `searchable_channels()`, which message search now uses too.
  `idx_files_workspace` becomes `idx_files_workspace_created`.
- Migration 61 adds the `file_texts` table and the `search_headline` text search
  configuration. `chat-worker` then reads the text of existing files in the background; see
  [the upgrade note](docs/RUNBOOK.md#upgrade-note-text-inside-files-becomes-searchable) for
  what that costs and how to watch it.
- Migration 62 adds the `polls`, `poll_options` and `poll_votes` tables.
- Migration 63 adds the `list_column_kind` type and the `lists`, `list_columns` and
  `list_items` tables. The realtime service subscribes to one more Redis channel,
  `events:list`; deploy the backend and realtime images together. A workspace's message
  retention window now also removes list items nobody has edited within it; see
  [the upgrade note](docs/RUNBOOK.md#upgrade-note-lists).
- Migration 64 adds `list_columns.hidden`. `ListColumn` gains `hidden`, and `PATCH
  /list-columns/{id}` takes it.
- Migration 65 adds the `list_view_kind` type and the `list_views` table, and gives every
  existing list a "Table" view. `ListDetail` gains `views`, and a new frame,
  `list.views_changed`, goes to the list's audience; deploy the backend and realtime images
  together.
- Migration 66 adds the `list` notification type, the `list_item_comments` table,
  `list_items.comment_count`, `list_columns.is_due`, `later_items.list_item_id` and the
  `list_due_assignments()` function. `ListItem` gains `comment_count`, `ListColumn` gains `due`,
  `LaterItem` gains `list_item`, and the `notification` frame gains `list_id` and `item_id`.
  Two new frames, `list.comment_upserted` and `list.comment_deleted`, go to the list's
  audience; deploy the backend and realtime images together.
- Migration 67 adds the `workflows`, `workflow_runs` and `workflow_run_steps` tables, the
  `workflow_run_status` type and the `workflow_next_run()` function, and removes `bot` and
  `scheduled` from `hook_type` (nothing ever created either; any such row is deleted).
  `chat-worker` runs one more supervised loop, `workflow_runner`. A message's `bot` identity
  gains `workflow_id`, and its `hook_id` is optional, as slash-command replies already left it
  out. The workspace settings take `workflow_builders`.
- Migration 68 indexes workflows by the channel their trigger listens to. `chat-worker` runs
  `workflow_listener`, a new consumer group (`workflows`) on the workspace streams; like any new
  group it starts at the beginning of each stream, and as nothing listens yet that backlog
  starts no runs. Joining a channel now emits a durable `channel.member_joined` event, which the
  gateway ignores. `WorkspaceService::join_workspace` and `accept_invite` return the events
  they staged.
- Migration 69 adds `waiting` and `expired` to `workflow_run_status` and the `workflow_forms`
  table. A message's metadata gains `form`, and both message steps of a workflow definition an
  optional `summary`. `/workflow` joins the built-in commands, so a registered command of that
  name is shadowed.
- Migration 70 adds `workflow_run_steps.list_item_id`, the item a list step wrote, which a
  `RunStep` in the run history now carries. A workflow definition takes two more steps,
  `add_list_item` and `update_list_item`.

### Added

- **Notification levels.** Each channel can notify about *All new messages*, *Mentions* or
  *Nothing*, from a bell in the channel header and on the sidebar row; every person sets a
  default per workspace in *Preferences → Notifications*. `PUT /channels/{id}/notify-level`,
  `GET`/`PUT /workspaces/{id}/notify-default`.
- **Direct messages reach a phone.** A DM notifies on push, appears in Activity, and is
  counted in the email digest when no device received it.
- **Keyword notifications.** *Preferences → Notifications → My keywords* lists up to 50 words
  or short phrases per workspace. A message with one of them, in a channel you are in,
  notifies you as a mention does (Activity, push, desktop), but without email and without
  moving the mention badge. Case and accents are ignored, whole words only, and the word is
  highlighted in the message for you. `GET`/`PUT /workspaces/{id}/notification-keywords`.
- **Notification schedule.** *Preferences → Notifications → Notification schedule* sets the
  days and hours you want to be notified, in your profile's timezone; a window may cross
  midnight. Outside it, notifications wait in Activity: no push, desktop notification or
  email. *Resume* lasts until the next window opens. The *You* menu now has the pause
  controls and says why notifications are paused, and a member's hover card shows when
  their notifications resume. `GET`/`PUT /users/me/notification-schedule`.
- **Find a file by its name.** Search has a *Files* tab: any part of a file's name finds it,
  ignoring case and accents, in every channel and DM you can read. Narrow by person, place,
  date and *Type* (`type:pdf`). An image opens in the gallery, any other file at its message.
  The channel's *Files* panel filters by name. `GET /search/files`.
- **Find a file by what is inside it.** File search also reads the text of PDFs, Word,
  Excel and PowerPoint files and plain-text files, and shows the matching line under the
  file name with the words marked. A name match still comes first. Text in images is not
  read. `file_text_backlog` and `file_text_extraction_total` on the worker's metrics.
- **Polls.** The poll button next to the paperclip, or `/poll`, opens a dialog: a question, 2 to
  10 options in any order, one answer or any number, anonymous, and an optional closing time.
  `/poll "Lunch?" "Thursday" "Friday"` skips the dialog. The card shows each option's count and
  bar, your own choice, and who voted unless the poll is anonymous; a vote shows at once and
  reaches everybody live. Press a chosen option again to take the vote back. The creator or a
  channel moderator closes a poll, or it closes itself at its time. Works in channels, DMs and
  threads; everybody can vote in an announcement channel. `POST /channels/{id}/polls`,
  `PUT /polls/{id}/vote`, `GET /polls/{id}/votes`, `POST /polls/{id}/close`.
- **Lists, the API.** A list is a table in a channel or DM, or a personal one: typed columns
  (text, number, select, multi-select, person, date, checkbox, link), up to 30 columns and
  10,000 items, checked on the server, merged per cell when two people edit one row, and sent
  live to everyone in the conversation. Exports include each list as CSV. The board and
  comments in the app follow. `/workspaces/{id}/lists`, `/lists/{id}`, `/list-columns/{id}`,
  `/list-items/{id}`.
- **Lists, the table.** *Lists* at the start of a channel's bookmark bar shows the channel's
  lists and *New list*, from blank or a template: project tracker, bug intake, on-call rota. A
  list opens in place of the conversation, at `/app/{workspace}/lists/{list}`. The table is a
  keyboard grid: the arrows move, Enter or typing edits, Escape cancels, Tab moves right,
  Delete clears, Alt + ↑/↓ moves a row and Shift + Enter opens it. Each kind has its own
  editor: a select, a member picker, a date picker, a checkbox that toggles. Rows are
  virtualized, so 10,000 items scroll smoothly; drag a row by its handle to move it. A column's
  header menu edits it (name, kind, choices; a change that clears cells says how many first),
  moves, hides or deletes it. An item opens in a side panel with every field, hidden ones
  included. Edits from others arrive live.
- **Lists, views.** Tabs above a list hold its saved views, shared by everyone who sees the
  list. A *Board* groups items by a single-select column, a lane per choice; drag a card to
  another lane, or press Alt + ←/→ on it, to change its value, and *New* in a lane adds an
  item there. Any view sorts by up to three columns and filters by up to ten rules: text that
  contains, a choice or person that is or is not, numbers and dates before or after, due this
  week, overdue, empty. *Only mine* and *Due this week* are one click. While a table is sorted
  or filtered its rows stay where the view puts them, and items you just added stay in sight.
  `POST /lists/{id}/views`, `PATCH`/`DELETE /list-views/{id}`, `PUT /lists/{id}/view-order`.
- **Lists, comments and due dates.** Every item has a comment thread under its fields, with
  mentions, formatting and edits, live for everyone; a row and a card show how many comments
  it has. Mentioning someone in a comment, or setting a person cell to them, puts it in their
  Activity ("Ana assigned you to *Fix login*"), and the notification opens the item. Mark a
  date column *Use as due date*: an item due tomorrow and assigned to you waits in Later as a
  reminder at 9:00 on the day, and ticking it off there checks the item's checkbox.
  `/list-items/{id}/comments`, `PATCH`/`DELETE /list-comments/{id}`.
- **Workflows.** *Workflows* in the workspace menu lists yours (an admin sees everyone's) and
  builds new ones in a full-height editor: one trigger, then steps in order. A workflow starts
  on a schedule (every day, weekdays or chosen days, at a time in a timezone), when its secret
  webhook URL is called with a JSON object, when someone adds a chosen emoji to a message in a
  channel, when someone joins a channel, or from a shortcut: the ⚡ button in a channel's
  composer, or `/workflow <name>` there. It then posts in a channel or sends someone a DM
  (or the person who set it off), as a message tagged *Workflow*, with the webhook's values,
  that person, the channel, or the reacted message and its link inserted where you put them.
  A form step sends someone a *Fill in* card that opens a dialog of short and long answers,
  choices, people and dates; the run waits for the answers (7 days at most), later steps insert
  them, and a message step can append them all as a summary.
  A list step adds an item to a list, filling its columns from values and variables (a form's
  person, date or choice answer is checked against the column when saving), and a later step
  can set a person, choice or checkbox column on that same item. *New* starts from a blank
  workflow or a template: welcome new members, daily standup reminder, incident from a
  reaction, time-off request into a list.
  Every step runs with what its builder can do at that moment, so losing access to a channel
  fails that step, and a builder leaving the workspace turns their workflows off and tells the
  admins. *Run history* shows the last 50 runs and why a step failed. Admins can keep building
  to admins in *Settings*. `/workspaces/{id}/workflows`, `/workflows/{id}` (with `/publish`,
  `/disable`, `/runs`, `/start`), `POST /workflows/webhook/{token}`,
  `GET /channels/{id}/workflow-shortcuts`, `POST /workflow-runs/{id}/forms/{position}`.

### Changed

- **The server decides what rings.** The browser plays a sound and shows a desktop
  notification only for a `notification` frame, not for every message it receives, and stays
  quiet for the conversation on screen.
- **A mention notifies members only.** Mentioning somebody outside the channel no longer
  notifies them about a message they cannot open.

- **A huddle holds at most eight people.** Past that a peer-to-peer call degrades for
  everyone in it, so the ninth person to press *Join* is told the huddle is full and no call
  starts. Larger calls wait for the SFU in 4.0.0.

### Fixed

- **Uploading from a phone.** *Upload photo* in *Edit profile*, *Upload icon* in workspace
  settings and the composer's paperclip did nothing in the installed app on a phone: they
  opened a hidden file input from script, which an iOS home-screen app ignores. Each is now a
  label the tap goes through to the input itself.
- CI actions: `actions/cache` 6 and `docker/build-push-action` 7. Dependabot no longer
  proposes `dtolnay/rust-toolchain` versions, which it offered before they exist (1.120.0);
  the toolchain moves by hand with `rust-version` and the build image.

## [3.2.0] — 2026-10-23

### Upgrading from 3.1.0

- Nothing is required: there are no migrations and the API is unchanged, so only the frontend
  image differs in behaviour. The sign-in fields no longer carry the ids `email` and
  `password`; a script that signs in through the page should select
  `[data-qa="login-email"]` and `[data-qa="login-password"]` instead.

### Changed

- **Dialogs look finished.** Every dialog is one of three widths, keeps its title and buttons
  in place while the middle scrolls, and fades in and out (not under *Reduce motion*); on a
  phone it is a sheet from the bottom. Every field in the app has a label, one height and one
  text size, and checkboxes and selects look like the app rather than the operating system.
- **Create channel** chooses public or private from two cards, shows the name with its `#` and
  a counter to the 80-character limit, and turns spaces into hyphens and capitals into lower
  case as you type. Existing names are left alone and the API accepts what it did before.
- **Browse channels** is large, counts what it shows, sorts by name, members or age, has
  *Create channel* in its header, and gives each row one action, *Join* or *Leave*, on hover or
  focus.
- **Confirmations.** Deleting a message shows the message, archiving a channel names it, and
  deleting an integration names it, each in a small dialog where Enter confirms and Esc
  cancels.
- **Profile and Preferences are two dialogs.** *Edit profile* holds your name, status (with
  presets and *Clear after*), bio and photo, saved with one button. *Preferences* lists
  *Notifications*, *Appearance* and *Security* on the left and shows one at a time; each
  setting saves as you change it. The *You* menu has both.

## [3.1.0] — 2026-10-23

### Upgrading from 3.0.0

- Migration 56 follows every existing thread for its root's author and everyone who replied
  in it, read up to the moment of the upgrade, so nothing arrives unread. The realtime service
  subscribes to one more Redis channel, `events:thread`; deploy the backend and realtime images
  together. RUNBOOK → *Upgrade note: followed threads*.

### Added

- **Keyboard shortcuts, as in Slack.** ⌥↑ / ⌥↓ move through the sidebar's channels and
  conversations, ⌥⇧↑ / ⌥⇧↓ through the unread ones; Esc marks the open channel read and ⇧Esc
  marks everything in the workspace read (`POST /workspaces/{id}/read`). ↑ in an empty message
  box edits your last message. Messages are one Tab stop: ↑ / ↓ walk them, and on the focused
  one `E` edits, `T` or Enter opens the thread, `R` reacts, `A` saves for later, `P` pins and Esc
  goes back to the message box. ⌘/ (Ctrl+/) lists every shortcut.
- **Search filters.** The search panel has *From*, *In*, *Has* and *Date* chips, and the same
  filters typed into the box (`from:@ana in:#design has:file before:2026-10-01 after:… on:…`)
  turn into chips as they are recognised. `GET /search` gains `has` (`file`, `image`, `link`),
  `after` and `before`, takes a DM in `channel_id`, and runs on filters alone when there are no
  words.
- **Threads.** A *Threads* entry under *All unreads* lists the threads you follow, newest reply
  first, each with its root, the latest replies, *N new replies* and a reply box in place; the
  entry counts the threads with unread replies. You follow a thread when you start it and
  somebody replies, when you reply, and when you are mentioned in it; the thread panel has
  *Follow* / *Unfollow*. A reply in a followed thread sends the `reply` notification, in-app
  and push. New routes: `GET /workspaces/{id}/threads`, `GET /workspaces/{id}/threads/unread`,
  `POST /threads/{id}/read`, `PUT` / `DELETE /threads/{id}/follow`.

## [3.0.0] — 2026-10-22

### Upgrading from 2.4.0

- **Major release: the saved-message and reminder routes are gone.** Migration 55 moves saved
  messages and reminders into the new *Later* list and drops their old tables; delivered
  reminders arrive as already fired, and nothing else is required. The
  `/workspaces/{id}/saved` and `/workspaces/{id}/reminders` routes are replaced by
  `/workspaces/{id}/later` — anything scripted against them needs the new route. Take a
  backup first: the old tables do not come back on a downgrade. RUNBOOK → *Upgrade note: Later
  replaces saved messages and reminders*.

### Added

- **Later, Slack's to-do list.** Saved messages and reminders are one list with *In progress*,
  *Completed* and *Archived*: tick an item off, archive it, give it a due time (in 20 minutes,
  an hour, three hours, tomorrow, next week or any time), and it comes back as a reminder and
  stays until it is done. *Later* sits under *All unreads* with a count; a message shows when
  it is saved, and *Remind me about this* saves it with a due time in one step. `/remind`
  lands there too.

### Changed

- **Buttons, panels and dialogs look and behave the same everywhere.** One button, icon button,
  spinner, panel header and dialog header replace the dozens of hand-styled copies, so text
  sizes and edges line up (the *Browse channels* footer among them), every dialog closes from
  a ✕ top-right, every icon-only button has a name for screen readers and a target large
  enough for a thumb, and titles are in sentence case.

## [2.4.0] — 2026-10-22

### Upgrading from 2.3.0

- Nothing is required, but migration 52 rewrites old messages: every `[file: …](…)` link that
  pointed at the message's own upload moves out of the text into the message's attachments.
  A message that was only a file keeps no text. Quotes of other people's files in forwards
  stay as links. Take a backup first, as before any upgrade.
- Migration 53 adds image sizes. Uploads of images now use up to 30 MB of memory each while
  they are processed.
- Migration 54 adds indexes on `files` that downloads and attachments were missing; on a large
  instance it takes a moment.

### Changed

- **Files go out with the message, like in Slack.** Picking, pasting or dropping files puts
  them in a tray above the composer with a progress bar each, where they can be removed; Send
  posts the text and up to ten files as one message. A pasted screenshot is never sent unseen.
  Several images show as a grid with *+N*, other files as cards with their type and size.
  Editing can remove a file, forwarding carries the files, a scheduled message can carry them,
  and the composer's size limit is the server's instead of a fixed 25 MB.
- **Images load as thumbnails and the list stops jumping.** Uploaded images get a thumbnail and
  their size, so a message reserves the picture's space before it loads; the original opens in
  the preview. Photos are stored the right way up and **without their location**: EXIF and
  other metadata are removed on upload (the pixels are not re-encoded). Images uploaded before
  this release keep loading in full.
- **File names stay as they were written.** *Izveštaj o radu.pdf* is stored, shown and
  downloaded under that name instead of *Izve_taj_o_radu.pdf*; names with any letters, spaces
  and punctuation survive, and a download carries the name in UTF-8. Files uploaded before this
  release keep the names they were stored with.
- **The image preview is a gallery.** ← / → (or a swipe on a phone) steps through every image in
  the conversation or thread, with who sent it and when, a counter, click to zoom, *Open
  original* and *Download*.
- **Videos and audio play in the message.** MP4, WebM and the like get a player, voice notes
  and music an audio player, and both can seek: downloads now stream from storage and answer
  byte ranges, so a large file no longer costs its own size in server memory per download.
- **A channel's files.** *Files* in the channel header lists everything shared there — images as
  a grid that opens the gallery, everything else by type with who shared it and when — filtered
  by kind, each leading back to its message.

## [2.3.0] — 2026-10-22

### Upgrading from 2.2.0

- Nothing is required. Migrations 49–51 add the prompt opt-outs and allow the Figma and
  Confluence apps, which stay off until a workspace admin sets them up under *Apps*.
- The frontend image's Content-Security-Policy gains `frame-src` for the YouTube
  (`youtube-nocookie.com`), Vimeo and Loom players. A reverse proxy that sets its own CSP
  needs the same three hosts for inline video.
- New optional settings `FIGMA_WEB_URL` and `FIGMA_API_URL` exist only for an egress proxy.

### Added

- **Figma cards.** Designs, prototypes, FigJam boards and Slides show their thumbnail, project
  and last edit, fetched with the poster's Figma account. Setup is a private Figma app; see
  RUNBOOK → *Connected apps*.
- **Confluence cards.** Pages and blog posts show their space, owner and last edit. Confluence
  can reuse the Jira app's credentials, and each person connects it separately, so a Jira
  connection never reads Confluence.
- **Videos play inline.** YouTube, Vimeo and Loom links show the video's thumbnail and play in
  the message on click.
- **Never ask me again.** The *Connect* prompt under a link now offers *Connect*, *Not now* and
  *Never ask me again*; the last turns that app's prompts off for you, and *Apps* turns them
  back on.
- **Apps as a directory.** Every app shows its icon, what it previews and whether you are
  connected; cards and prompts carry the same icon, and app cards show a picture when the
  service has one.

## [2.2.0] — 2026-10-21

### Upgrading from 2.1.0

- Nothing is required. Migration 48 adds the connected-app tables; Jira, GitHub and Google
  Drive stay off until a workspace admin sets them up under *Apps* (RUNBOOK → *Connected
  apps*). Public GitHub links get cards straight away.
- Before setting an app up, check that `PUBLIC_URL` is the address people open the app at:
  the callback URL each service is given is built from it.
- App secrets and everyone's app tokens are encrypted with a key derived from `JWT_SECRET`.
  Changing `JWT_SECRET` after apps are set up means setting them up again and everyone
  reconnecting.
- New optional settings `ATLASSIAN_*_URL`, `GITHUB_*_URL` and `GOOGLE_*_URL` exist only for an
  egress proxy; leave them unset otherwise.

### Added

- **Jira cards.** A workspace admin connects Jira Cloud under *Apps* by following the steps on
  screen; each person connects their own Atlassian account, and their Jira links then show
  the issue's type, status, priority and assignee. Cards are fetched with the poster's
  account, so nobody sees an issue through a card that they could not open themselves.
  Setup is in RUNBOOK → *Connected apps*.
- **GitHub cards** for pull requests (open, draft, merged or closed, author, size, labels),
  issues, commits and repositories. Public repositories need no setup; private ones need a
  read-only GitHub App that an admin sets up under *Apps*, and each person connects their own
  GitHub account.
- **Google Drive cards** for Docs, Sheets, Slides, Forms, Drawings, files and folders: type,
  owner, last modified and by whom. The app can read file metadata only, never contents.

### Fixed

- A link written as `<https://…>` — the way Slack and most tools paste one — shows as a link
  instead of keeping its angle brackets.
- A link to a page behind a login (a Jira ticket, a private document) no longer gets a card
  that says only the site's name; previews need a description or an image to be shown.

## [2.1.0] — 2026-10-21

### Upgrading from 2.0.0

- **On the `s3` profile, MinIO is gone and RustFS takes its place.** After the upgrade starts
  RustFS, copy existing uploads across once with `docker/migrate-minio-to-rustfs.sh`; until
  you do, attachments uploaded before the upgrade do not open. Nothing is deleted — the old
  MinIO volume stays where it was. Steps in RUNBOOK → *Upgrade note: RustFS replaces MinIO*.
  If you set `S3_ENDPOINT=http://minio:9000` yourself, change it to `http://rustfs:9000`.
- Migration 47 adds the sidebar-section tables and a nullable column; nothing to do.
- The worker now makes outbound HTTPS requests for link previews. A workspace that does not
  want that turns previews off in its settings.

### Added

- **Link previews.** Links in a message get a card with the page's title, description, site
  and image, fetched by the worker. The author can remove a message's previews; a workspace
  admin can turn them off in workspace settings.
- **All unreads**: every channel and DM with new messages on one page, muted ones last, each
  with its newest messages and a *Mark as read* button. In the sidebar and on Shift+Alt+A;
  Esc marks the focused channel read.
- **Sidebar sections** of your own: create, rename, reorder and delete them, and move channels
  in by drag and drop or the channel's *Move to…* menu. Your layout, including which sections
  are collapsed, follows you to every device.
- **Mark as unread** from a message's menu, or Alt+click. The channel's badge comes back with
  the right count and stays until you read past that message again.

### Changed

- Reading or marking a channel unread updates its badge on your other tabs and devices
  straight away; before, they caught up on the next reload.
- **RustFS replaces MinIO** for file storage on the `s3` profile, and `rclone` replaces `mc`.
  MinIO's images can no longer be pulled. Existing uploads have to be copied once with
  `docker/migrate-minio-to-rustfs.sh`; see the RustFS upgrade note in RUNBOOK.

## [2.0.0] — 2026-10-21

Everything since 1.0.0: thirteen waves of security, compliance, reliability and product work,
and the first release measured at 500,000 messages.

### Upgrading from 1.0.0

**Take a backup, then read every upgrade note in RUNBOOK from Wave 1 onwards before you
start.** Migrations run forward on startup and migration 45 is not reversible. The ones that
change behaviour you will notice:

- Outstanding invites expire (Wave 1) and outgoing webhooks are deactivated until an admin
  scopes them to channels (Wave 4).
- Direct messages became channels of type `dm` / `group_dm`; the `/conversations/…/messages`
  routes and `conversation.message.*` frames are gone, so deploy api, worker, realtime and
  frontend together.
- The worker now delivers email and needs the same `SMTP_*` settings as the api.
- Dumps taken before this release do not restore cleanly; take a fresh backup straight after
  upgrading.
- Postgres needs `shm_size: 256mb`, which the compose files now set.

### Added

- **Slack import** from the app or the `chat-import` CLI: channels, private channels, DMs,
  threads, reactions, pins, files and custom emoji, matched to people by email, resumable and
  dry-run first.
- **Threads in DMs**, saved items, channel bookmarks, message forwarding, a status you set
  yourself, reminders and `/remind`, scheduled send.
- **Huddles** with screen sharing, ringing and a TURN relay.
- **Web Push** to a closed app, app-icon unread badges, mention emails for mentions nobody saw.
- **Custom emoji, user groups, bots, slash commands** and incoming webhooks that post as
  themselves.
- **Announcement channels**, guest containment (guests see only the people they share a
  channel with), channel settings and a channel browser.
- **SSO (OIDC), TOTP with recovery codes, SCIM deprovisioning.**
- **Audit log, retention policies, per-user export and erasure.**
- A responsive layout and installable PWA; profile cards on hover; named reactors.
- Published container images and this changelog.

### Changed

- Access control lives in one module and session revocation in one path; membership changes
  reach open sockets immediately.
- Real-time delivery is durable: Redis Streams with replay, an event outbox written in the
  same transaction as the row, and consumer groups for the worker.
- Background work runs in its own `chat-worker` process.
- The message list renders without an editor per message and is virtualized; unread counts
  and presence no longer scan.
- The API contract is generated: OpenAPI for HTTP, a generated union for WebSocket frames.
- Search reaches DMs, folds diacritics and tolerates typos. It ranks the newest 1,000 exact
  matches, uses fuzzy matching only when exact matching runs short, and plans each query for
  its term: 7–158 ms p95 at 500,000 messages, down from up to 13 s.

### Fixed

- Backups restore completely: the search functions are schema-qualified, and the restore
  procedure stops on the first error and analyzes afterwards.
- Every finding of the 2026 security review: invite lifecycle, attachment access for DMs,
  guest scoping in search, upload size enforcement, write and WebSocket rate limits,
  fail-closed auth limiting, constant-time login, scheduled messages re-authorized at
  delivery, input validation gaps.

### Security

- Dependencies current as of 2026-10-20 with no open `npm audit` or `cargo audit` advisories;
  both gates block CI.

## [1.0.0] — 2026-06-05

First public release.
