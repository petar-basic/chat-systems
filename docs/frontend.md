# Frontend

A React + Vite single-page app. State is split between **TanStack Query** (server state)
and **Zustand** (UI state); WebSocket events flow through a typed **global event bus** that
reconciles them into the Query cache.

## Layout

Every file under `frontend/src/` is in one of these places. `npm run lint` refuses a file
anywhere else (`eslint-rules/feature-structure.js`).

| Folder | What lives there |
|---|---|
| `features/<feature>/` | Everything one part of the product needs: its components, its query and mutation hooks in `hooks/`, and its helpers. Tests sit beside the file they test. The features are `channel`, `huddle`, `instance` (sign-in, setup, instance admin), `later`, `lists`, `messaging`, `navigation`, `notifications`, `polls`, `profile`, `search`, `setup`, `threads`, `unreads`, `workflows` and `workspace` |
| `features/<feature>/index.ts` | What other features may use. A feature imports another only as `@/features/<name>`, or as `@/features/<name>/data` or `/context` for hooks and helpers that do not load that feature's components; a file outside `pages/` that needs only those takes them from there. The entry files never import their own index, and `test/featureGraph.test.ts` keeps the import cycles from growing. The lint rule refuses `@/features/<name>/hooks/...` or a relative path into another feature, except in tests, which may mock a module directly |
| `shared/` | What several features use and none owns: the controls in `shared/components` (Button, Modal, Form, Popover, Avatar, PresenceDot, ErrorBoundary…), `shared/hooks`, `shared/constants` (query keys, routes, labels) and `shared/models` |
| `pages/` | One component per route, composing features |
| `lib/` | Infrastructure with no UI: the API client, the WebSocket, the instance manager, the event bus and the cache reducer, plus pure helpers (markdown, emoji, mentions, dates) |
| `stores/` | Zustand stores for UI and session state |
| `api/` | Generated from the backend: `schema.d.ts` from the OpenAPI document and `serverFrames.ts` from the gateway's frames |
| `test/`, `types/` | Vitest setup and mocks; ambient type declarations |

Choose the folder by what the code is about, not by its kind. A query hook for pins lives
in `features/channel/hooks`, not in a shared hooks folder. A component that only messaging
renders lives in `features/messaging`, even when it is small and general-looking.

## Architecture & Rationale

### Why this stack

- **Vite SPA, not Next.js.** The app is a pure client behind a Rust API — there's no SSR
  need, no SEO surface (it's invite-only and auth-gated), and a long-lived WebSocket drives
  most updates. A Vite SPA keeps the build simple and the runtime a static bundle any nginx
  can serve. (It is *not* a Next.js / Server-Components app; don't read it as one.)
- **TanStack Query for server state, Zustand for UI state.** Server data (messages,
  channels, members) wants caching, dedup, retries, and optimistic updates — Query's job.
  Ephemeral UI state (current selection, open panels, presence, drafts) is plain client
  state — Zustand, no boilerplate. Keeping them separate avoids the "everything in one
  global store" trap.
- **The contract is generated, twice.** `src/api/schema.d.ts` comes from the backend's
  OpenAPI document and every request goes through `apiClient.typed(...)`, so a path, body or
  response the server does not have fails `tsc`. `src/api/serverFrames.ts` is generated from
  the gateway's `ServerFrame` enum; `wsQuerySync` is the single reducer that turns each frame
  into the right cache mutation (upsert/patch/remove), so realtime updates and HTTP responses
  converge on one source of truth.

### Structure

- Smart logic lives in hooks and views stay thin. For example, `useWorkspaceController` holds
  the page's data and handlers, and `WorkspacePage` only renders.
- A component that grew more than one job is split along those jobs. `MessageItem` is the
  row, and `MessageActionsBar`, `MessageBody`, `MessageEditor` and `MessageReactions` are its
  parts. `HuddleWindow` is the frame around `HuddleStage`, `VideoTile` and
  `HuddleControlBar`.

### Cross-cutting decisions

- **Bearer auth, transport varies by origin** — `ApiClient` holds the access token in memory
  and refreshes it (see below). `fetch` always uses `credentials: 'include'` (so same-origin
  cookies ride along), and cross-origin requests additionally send `Authorization: Bearer`.
  The WS upgrade carries the token as the `bearer` subprotocol.
- **Strict TypeScript** — no `any`, `@ts-ignore`, or `eslint-disable`; server events are a
  discriminated union driving a type-safe bus.
- **Query keys go through a single `QUERY_KEYS` factory** (`shared/constants`), so a query and
  its invalidation can never silently drift apart.
- **Message ordering is self-healing** — `messageCache.upsertMessage` inserts into the newest
  page, which every channel and thread cache keeps first (`pages[0]`; older pages are appended
  after it), and re-sorts that page with the supplied comparator (`newestFirst`, by
  `created_at`), so out-of-order or late-confirmed realtime messages still render correctly.
- **Code-split by route** — pages are `React.lazy()`, so login/reset/add-instance don't pull
  in the heavy editor/messaging chunk.
- **Installable PWA** — `public/manifest.webmanifest` + icons make the SPA installable
  (standalone window); unread counts go to the app icon via the Badging API
  (`navigator.setAppBadge`) and to the favicon, and desktop notifications use the
  Notification API. The server decides who is notified: the client rings and shows a desktop
  notification only for a `notification` frame, and only when the person is not already
  looking at that channel or conversation. The app badge is always the total of unread
  Activity across every workspace; a push sends the same total for its instance.
- **Inside the desktop app** (`desktop/`, which injects `window.chatSystemsDesktop`) the
  workspace rail is the app's, not the page's: `useDesktopRail` reports this server's
  workspaces, their icons drawn by the page as small PNGs (the rail has no session to load
  them with), and their unread Activity to the app and opens the workspace, or the create
  dialog, that the app's rail asks for, and `WorkspaceSidebar` draws no rail and no *Add
  instance*. A page with no session for its server, signed out or not restored after a
  reload, reports no workspaces (`useEmptyRailWhenSignedOut`, in `App`), so the app drops
  them from the rail, the menu and the badge. The sign-in page signs in to the server the
  window shows, with no *Server URL* field. `useReportOtherServers` (in `App`) tells the app
  whether this server lets people add others (`reportOtherServers`), and the app hides *Add
  Server…* while any server it holds says no. `showNotification` hands the notification to the
  app, which raises a native one and, on a click, shows this server and runs the click
  handler. Its key starts with an id chosen once per page load, so a click on a banner from
  before a reload finds no handler and only shows the server; the Dock badge is the sum of
  the unread counts every server reported. The theme store reports the theme the page
  shows, at start and on every change, and `useWorkspaceTheme` reports the colours of the
  workspace's own theme (`desktopColours`), or none; the app paints its rail and title bar to
  match the server in front. In a browser nothing changes.

### The read rule

Unread state and Activity follow one rule, so the sidebar badge and the Activity row clear
together:

| Notification about | Clears when | Sidebar badge it pairs with |
|---|---|---|
| A message in a channel or DM | That channel or DM is read (opened, *Mark read*, *Mark all read*) | The channel's or DM's unread / @ count |
| A reply in a thread | That thread is read (opened in the panel or in *Threads*) | *Threads* unread |

- **On screen counts as read, and nothing else does.** A message that arrives in the channel or
  DM open in a focused window is read straight away (`readOnScreen`), and so is a notification
  about it that lands after the message; a reply that arrives in the open thread, or in
  *Threads*, re-reads that thread. Every read asks `windowInUse()` (visible and focused) first:
  the first page's `mark_read` (`marksRead`), the thread panel and *Threads* (`useWindowInUse`).
  A refetch after a reconnect in a hidden or unfocused window leaves the channel unread, and
  coming back (`readOnReturn`, or the hook for threads) reads what was shown.
- **Marked unread stays unread until you leave.** *Mark unread* on a message in the open
  channel or DM holds it (`stores/keptUnread`): `readOnScreen` skips it, and a refetch of its
  messages goes without `mark_read`, so a new message or a reconnect does not read it again.
  Leaving it (the message list unmounts or changes channel) or *Esc* lets go, and the next
  opening reads it as usual. Marked from anywhere else, nothing is held.
- **A thread reply is not a channel message.** It does not move the channel's unread or @
  count unless it was also sent to the channel, and reading the channel leaves its
  notification alone.
- **Every realtime update checks its workspace.** `message.new`, `notification` and
  `channel.read_state` frames for another workspace never touch the open workspace's sets;
  they only refresh that workspace's counts.
- **Cross-tab.** Every read publishes `channel.read_state` or `thread.read_state`; a tab that
  sees one with nothing unread refetches its Activity list and count.

## Authentication Model

Login/refresh return `{ access_token, refresh_token, user, expires_in }` in the JSON body, and
the backend also sets them as `HttpOnly; SameSite=Lax` cookies. The frontend is **bearer-first**:
`ApiClient` keeps the access token in memory, decodes its `exp`, and refreshes proactively (10s
before expiry) or reactively on a 401. How the token reaches the server and how the refresh token
is persisted depends on origin:

| Context | Access token | Refresh token | Sent as |
|---------|-------------|---------------|---------|
| Same-origin web | in memory | server cookie (`/api/v1/auth`) | cookie (`credentials: 'include'`) |
| Cross-origin web | in memory | `localStorage` (`chat_tokens`, per-URL) | `Authorization: Bearer` header + WS `bearer` subprotocol |
| Phone app | in memory | iOS Keychain / Android Keystore, per URL, through the app's `load_session` / `save_session` / `forget_session` | `Authorization: Bearer` header + WS `bearer` subprotocol |

**Consequences for the frontend:**
- Same-origin calls use `credentials: 'include'`; cross-origin calls use `credentials: 'omit'` and `Authorization: Bearer <access>` only, so a server that does not serve the page never sees a cookie from it (it refuses one from its `APP_ORIGINS`)
- `WebSocketClient` resolves a valid token (`api.getValidToken()`) and opens the socket with `['bearer', token]` as the WS subprotocol; if no token is available it connects without one (relying on the cookie)
- On 401, `ApiClient` refreshes once (single-flight) then retries; same-origin refresh is a cookie-only `POST /auth/refresh`, cross-origin sends the stored refresh token as a bearer header. If the server refuses the refresh (401), `onSessionExpired` removes the instance; a refresh that does not reach the server, times out after 15 s or gets another error keeps the session and fails only that request. The socket's token comes through the same refresh (`getValidToken`), so a session revoked while the app was offline ends as soon as the socket can ask.
- The backend requires `CORS_ORIGINS` (comma-separated allowed origins) and validates the WS upgrade `Origin` against it; wildcard `*` is not allowed when credentials are enabled. A page on an app origin (`APP_ORIGINS`, the Tauri ones by default) is allowed without credentials
- A page whose own origin answers no `/instance/info` (the bundled phone app, or a static copy of the build) is no server: the sign-in page asks for the server, empty, offers other servers (`useOtherServersAllowed` is true), and offers an emailed code for the server typed in, which `EmailCodePage` asks and signs in to (`state.server`). In the phone app *Sign in with a passkey*, and *Sign in with SSO* when the typed server has it, run for that server in the sign-in sheet (`addInstanceInBrowser`); elsewhere SSO and passkeys stay with the page's own server, and password reset always does
- Signing out of a cross-origin server (`removeInstance` → `ApiClient.signOut()`) posts `/auth/logout` with the refresh token as the bearer, which is what ends the session there
- **Media links.** A cross-origin server's files, photos and emoji need `?media=<token>`, since an `<img>` sends no header. `ApiClient.keepMediaLinks()` asks `/auth/media-token` when the server is signed in or restored (awaited, so the first token is there before anything renders), keeps it in `useMediaTokenStore` under the instance URL, and renews it five minutes before its hour is up. `mediaUrl()` adds the token to a URL under `/api/v1/files/download/` whose origin has one and leaves every other URL as it is. Components use `useMediaUrl(src)` / `useMediaLinks()` (live, for `<img>` and download links), `useMediaSource(src)` for `<video>`/`<audio>` (the link stays while it plays and is replaced on an error), and `useLinkedCustomEmoji()` for custom emoji. `Avatar`, `WorkspaceIcon` and `CachedImage` do it themselves; a new raw `<img>` of a server file has to go through one of these
- `localStorage` (`chat_instances`) stores only `{ url, wsUrl?, user }` per instance — no tokens for same-origin; cross-origin tokens live in the separate `chat_tokens` map
- `lib/sessionVault.ts` is the one place a cross-origin session is kept: `loadSession(url)` gives the refresh token to restore from, `keepSession` follows `onTokensChanged`, `forgetSession` runs on sign-out, on an expired or revoked session and for a server the page may no longer use. In the phone app (`inPhoneApp`) it keeps only the refresh token, in the Keychain or the Keystore, writes in order and skips a token it already holds, so nothing about the session is in the page's storage; elsewhere it is the `chat_tokens` map. A restore sets the refresh token alone and refreshes, so the access token is only ever in memory

---

## Pages

### `WorkspacePage`
Main app container, kept thin: it calls `useWorkspaceController()` for all data and
handlers and renders the layout (sidebars, conversation, right panels). The logic lives
in the hook, not the view. It is mounted by several routes that all resolve to the same
page: `/app/:workspaceId?`, `/app/:workspaceId/:channelId`,
`/app/:workspaceId/:channelId/:messageId`, `/app/:workspaceId/c/:conversationId` and
`/app/:workspaceId/lists/:listId`, which renders `ListView` in place of the conversation and
leaves the selected channel as it was.
A conversation is a channel of type `dm`/`group_dm`, so with a `conversationId` the page
renders `ConversationView` — a header with the participants over the same `MessageList`,
`MessageInput`, `TypingIndicator` and `ThreadPanel` a channel uses, keyed on the
conversation id as the channel id. An id that is not one of your conversations refetches the
list once, and if it is still not there the page opens the workspace's root and drops it as
the remembered place (`forgetPlace`), so a stale link does not leave a spinner. A participant who left the workspace keeps their name and
photo from the conversation's `departed`; a DM with them says *<name> is no longer in this
workspace* in place of the composer, and a group DM says it above the composer.
*Add people* in the header, offered while somebody else is still there and the group has room
for one more (nine people in all), opens `NewDmModal` with `adding` set to everyone else in
it: they are left out of the list, and *Add* opens the group of all of them through
`handleOpenWith`, as in Slack. The server returns the group these people already have, if there
is one; the conversation you were in stays as it is.
`workspace.members_changed` refetches the conversation list, so a departure or a return shows
at once.
A DM with an app whose Home tab is on (`useAppOfUser` finds the partner among
`useActiveApps`) gets *Home* and *Messages* tabs under the header, and opens on *Home*.
`AppHomeTab` tells the server it was opened (POST `/apps/{id}/home/opened`), reads the
person's Home (GET `/apps/{id}/home`) and draws its blocks with `BlockView`, whose elements
post to `/apps/{id}/home/actions`; until the app publishes one it shows the app's photo, name
and description. On *Home* the message list, typing indicator and composer are not mounted.
`views.home_changed` replaces the Home in place.

- **`features/workspace/hooks/useWorkspaceController`** — composes the page's hooks and
  returns one object the view consumes: `useWorkspaceData` (queries, store hydration,
  socket joins), `useWorkspaceRouting` (URL↔store sync), `useComposer` (send, slash
  commands through `useSlashCommand`, uploads, typing) and `useMessageActions` (save, forward). `noWorkspaces` is
  true once both workspace lists have loaded empty: routing then moves a workspace url to
  `/app`, and the page says *You're not in a workspace yet* instead of waiting on channels
  that will never load. A list no server answered is an error, not an empty list, so an app
  started offline waits with the connection banner instead.
- **`features/workspace/hooks/useRightPanel`** — open-panel state (members / settings /
  thread / search / pins / channel members / notifications), Esc-to-close, reset on
  conversation change.
- **`features/workspace/WorkspaceRightPanels`** — presentational; renders the active panel.

---

### `AddInstancePage`
Login page for connecting a new instance (optional separate WS URL field for split deployments).
When this origin's `/instance/info` says `other_servers_allowed: false`, it shows no *Server URL*
and no *Advanced options* and signs in to this origin only. `useInstanceStore` holds to the same
rule on its own (`lib/instanceInfo.otherServersAllowed`): a sign-in to another origin is refused
with `auth:signIn.otherServersOff`, and `restoreInstances` drops every other saved server and its
tokens before it reconnects any. If `/instance/info` cannot be read, both go on as before.
In the phone apps (`lib/phoneApp.inPhoneApp`: the page is on `tauri://localhost` or
`tauri.localhost`) nothing serves the page, so the page asks for the server at once, never asks
its own origin for instance info, and always allows other servers. Once the server field has
been still for 400 ms it reads that server's instance info, and shows *Sign in with SSO* when it
says `sso_enabled`. A `chat-systems://open` link to a server the app is not signed in to opens
this page with `state.server`, which fills the field.

**Reads:** form input (instance URL, email, password, optional WS URL)
**Writes:** `useInstanceStore.addInstance()` → POST `/auth/login` → stores `{ url, wsUrl?, user }` in `chat_instances`; access token kept in memory, refresh token persisted per the table above

---

### `LoginPage` / `CompleteRegistrationPage` / `ResetPasswordPage`
Standard auth flows. POST to their respective `/auth/*` endpoints.

---

### `InstanceAdminPage`
Instance-admin user management for the active instance (route `/app/admin`). Instance-admin
gated; redirects non-admins to `/app`.
**Reads:** GET `/admin/users?limit=200`, GET `/admin/workspaces?limit=200`, GET `/admin/workspaces/{id}/members`, GET `/admin/audit-log?limit=200`, GET `/admin/settings` (through `features/instance/hooks/useAdmin.ts`)
**Writes:**
- POST `/admin/users/{id}/suspend` / `/admin/users/{id}/activate` — toggle account status
- POST `/admin/workspaces/{id}/owners` `{ user_id }` — the *Workspaces* tab (`features/instance/AdminWorkspaces`): each workspace with its owners, a suspended one marked and "No owner can sign in" when none is active; *Make an owner* picks from its active members who aren't owners
- PATCH `/admin/users/{id}/instance-role` `{ is_instance_admin }` — grant/revoke instance admin
- PATCH `/admin/settings` `{ email_code_sign_in }` — the *Email* tab's `EmailCodeSetting`, disabled while the instance has no SMTP
- PATCH `/admin/settings` `{ other_servers_allowed }` — `features/setup/OtherServersSetting`, under who may create workspaces: a checkbox whose hint says what goes away while it is off
- PATCH `/admin/settings` `{ giphy_api_key }` — `features/gifs/GiphyKeySetting`, under who may create workspaces: saves the key, *Remove* sends `""`, and either refetches every workspace's GIF settings and command list; its hint says that members are given the key and that browsers reach GIPHY directly

(Workspace deletion lives in *Workspace settings → General*, not here.)

---

## Features

### `workspace/WorkspaceSidebar`
Vertical sidebar showing workspaces grouped by instance.

**Reads:** workspaces list, `useInstanceStore`
**Emits:** `onSelectWorkspace()`, `onCreateWorkspace()`, `onAddInstance()`

---

### `channel/ChannelSidebar`
Vertical sidebar showing channels, DMs, and workspace members with presence dots.

**Reads:** channels, workspace members, `usePresenceStore` (online/away/offline), `useUserCache`
**Emits:** `onSelectChannel()`, `onOpenMembers()`, `onOpenSettings()`, `onOpenProfile()`, `onLogout()`

---

### `channel/ChannelHeader`
Top bar with channel name, topic, the huddle and notification controls, and toggles for
members (the people count), pins (with their count), files and search. *Channel details*
sits in the ⋯ menu for everyone in the channel; below `sm` the toggles fold into it. The
*Integration* badge, shown while an outgoing webhook reads the channel, opens it on
*Integrations*.

### `channel/details/ChannelDetailsModal`
A `SectionedModal` with *About* (name, topic, description and archive for a moderator, topic
and description for a member who may post there (`canEditChannelAbout`), the two as text for
everyone else), *Settings* (announcement channel, whether
`@channel`, `@here` and `@everyone` work there, and message retention, moderators only), *Activity* (moderators only:
`GET /channels/:id/analytics`, the messages, the members who posted and viewed in the last 30
days, and the last message's day) and *Integrations*. *Integrations* reads
`GET /channels/:id/integrations`: the incoming webhooks bound to the channel, the outgoing
webhooks and slash commands scoped to it, and the workflows that start from it or post into
it. When the server says `can_add_webhook`, the viewer adds an incoming webhook, makes a new
URL for one or removes it; a URL is shown once, under its webhook, after it is made. A
workflow row opens the workflow in the *Workflows* panel for someone who may build them
(`useRightPanel().openWorkflow`). Archiving closes the modal and leaves the person in the
channel, now read-only.

### `channel/ChannelArchivedBar`
Takes the composer's place, ahead of the preview bar and the announcement notice, while the
current channel has `is_archived`. *Unarchive* is there for a channel moderator
(`useChannelModeration().canModerate`). `lib/channelArchive.applyChannelArchived` patches the
open channel and its `channel` query and refreshes the channel list and *Browse channels*; the
archive and unarchive mutations call it. `applyChannel` does the same with a whole `Channel`:
`useUpdateChannel` calls it with what the save returned and `wsQuerySync` with the channel in
`channel.updated`, so a new name, topic, description, setting or archived state shows at once for
everyone viewing the channel. *Browse channels* lists archived channels with
*Archived* in place of *Joined*; a row opens the channel to read, with no *Join* or *Leave*. The
thread panel of an archived channel says so in place of its composer.

**Reads:** current channel
**Emits:** `onToggleSearch()`, `onTogglePins()`, `onToggleFiles()`, `onToggleChannelMembers()`

---

### `messaging/MessageList`
Infinite-scrolling, virtualized message list; newest messages at the bottom. Scrolling to top triggers `fetchNextPage()`.

Opening a channel with unread messages lands on the first of them under a *New* divider, loading
older pages until the last read message is in the list. The boundary is the `last_read_before`
of the first page fetched after the channel opened, the fetch that marks it read (each first
page carries a `fetch` number, and a page from before the opening does not count); until that
page arrives no line is drawn, and opening the channel again draws none. When the last read
message is gone, deleted or a thread reply, the line goes above the first message newer than
`last_read_before_at`. *Jump to first unread* shows while the divider is above the view and the end of
the channel is not; *New messages* shows when something arrives while the reader is above the
end, and goes to the very end with the virtualizer's `scrollToEnd`, which keeps correcting while
the rows on the way are measured. A message of your own that lands as the last row takes you
down to it instead (`followKey`), as in Slack. An append also disarms the anchor that held the
reader still while an older page landed, so it can't swallow the next new message.

**Reads:** `useMessages(channelId)` — infinite query, cursor-based pagination, 50 messages per page
**Emits:** `onThreadOpen(message)` when user clicks reply icon

---

### `messaging/MessageInput`
Text input with file attachment button and send button.

**Reads:** channel name
**Emits:** `onSend(content)`, `onFileUpload(file)`, `onTyping()` on each keystroke

The editor is built once, so its placeholder reads the current *Message #channel* or
*Message name* through a ref and redraws when that changes: a DM opened before its members load
says *Message Unknown user* only until the name arrives.

Given a `pollTarget` (the channel, DM or thread it writes to), it has a poll button next to the
paperclip and reads `/poll` before sending: `/poll` alone opens `PollDialog`,
`/poll "Q" "A" "B"` creates the poll straight away (`parsePollCommand` in
`features/polls/pollCommand.ts`), and a malformed one is a toast, not a message.

Given `gifs`, which the channel, DM and thread composers and each Threads card set, it reads
GET `/workspaces/{id}/gifs` (`useGifSettings`; a 404 means GIFs are off and draws nothing). With
settings it has a GIF button after the emoji picker, and `/giphy words` opens the picker on
those words instead of sending (`parseGiphyCommand`). A pick from the button sends what was
typed with the GIF; a pick from `/giphy` sends the GIF alone. Closing the picker puts the focus
back in the editor. `onSend(content, gif)` carries it,
and the send paths skip the command branch when a GIF is given. `features/gifs/GifPicker` is an
`AnchoredPopover` that searches GIPHY straight from the browser (`findGifs` in
`features/gifs/giphy.ts`, trending while nothing is typed, 300 ms after typing stops, 24 at a
time with *More GIFs*) at the workspace's rating, and says *Powered by GIPHY*. The grid shows
GIPHY's small WebP; the message gets the original MP4 and still, URLs untouched. ↓ from the
search moves into the grid and the arrows move around it. `GifMessage` plays the MP4 muted and
looping over its still in a box of the size GIPHY gave (at most 360 × 280, the video fitted
inside), only while on screen, and under the system's reduced motion only while
hovered or focused; it is captioned *via GIPHY*.

With `slashCommands` on, which the channel, DM and thread composers and each Threads card all
set, a `/` at the start offers the workspace's commands. `useSlashCommand(channelId,
threadParentId, instanceUrl)` is the command branch they share: it runs the command instead of
sending it, from a thread with that thread's id, and `CommandAnswer` shows the answer above the
composer. Answers live in `useCommandAnswerStore`, one per place (`answerPlace`: the channel or
DM id, or `thread:{root}`), so a second command elsewhere does not replace the first one's
answer. A final answer goes away after ten seconds. A pending one goes when the app opens a
modal with the command's trigger (`response_type: "modal"`), and turns into *No answer from
/x* once the response URL's 30 minutes are up, and on any reconnect, since a `command.response`
frame sent while the socket was down is lost.

Wherever it has a tray, and the browser has `MediaRecorder`, a clapperboard next to the
paperclip records a clip (`features/clips`). `ClipRecorderDialog` is loaded only when it opens:
- **Choosing.** Audio, camera, or screen (where `getDisplayMedia` exists), and for the screen
  the camera in a bubble.
- **Recording.** `ClipSession` opens the screen first, while the click still counts as a user
  gesture, then the microphone, then the camera, through `lib/media.ts`, the helpers the huddle
  uses too. Each refusal says what was refused and lets go of what was already open, and
  nothing is recorded. The bubble is drawn with the screen onto a canvas (`compose.ts`), ticked
  from a worker, whose timers a hidden tab does not slow down to once a second. An audio clip's levels are read every 100 ms
  from an `AnalyserNode`. The dialog shows the time against five minutes, counts down the last
  thirty seconds, and stops at five minutes. A screen share ended from the browser's own bar
  stops it too.
- **Ready.** `finishClip` copies the recording into a seekable file (`remux.ts`, below), takes
  a video clip's poster from half a second in (`poster.ts`), and makes an audio clip's 100
  peaks (`peaksOf`). The clip plays back in the dialog, where it can be recorded again or used.
  A used clip goes into the tray (`addClip`), which uploads it to `/files/clip` with its
  metadata and poster, and it is sent with the text like any file.

The recorder asks for MP4 (H.264 and AAC) first and WebM (VP8 and Opus) after
(`recordingType`). Neither container comes out of `MediaRecorder` with a duration or an index,
so a browser could not seek in one without reading everything before the point.
`makeSeekable` therefore copies the packets into a new file with `mediabunny`, without
re-encoding: an MP4 with its `moov` first, or a WebM with its cues. If that fails, the
recording goes up as it was.

`ClipPlayer` plays an attachment that has `clip`. A video clip plays in a `<video>` over its
poster, in the poster's shape, and its expand button opens it in the conversation's gallery,
where video clips sit with the images (`galleryItems`). An audio clip has a play button and its
waveform, which is a slider: click or use the arrows to seek. Both show the length and step
through 1×, 1.5× and 2×.

---

## Components

### Shared controls (`shared/components`)

Every screen builds its controls from the same few pieces, so sizes, spacing and focus rings
line up everywhere:

- **`Button`** — `variant` `primary` · `secondary` · `ghost` · `danger`, `size` `sm` (28 px) ·
  `md` (36 px), `loading` (spinner, disabled, `aria-busy`), `icon`, `fullWidth`. A link that
  must look like a button uses `buttonStyles()` from the same folder.
- **`IconButton`** — a 28 or 32 px target around a 16 px icon; `label` is required and becomes
  the accessible name and the tooltip; `pressed` for toggles; `tone="inverse"` on dark overlays.
  Lint refuses a `<button>` with an `aria-label` and no `data-tooltip`, so a label is always
  shown on hover too, except on a `HoverCard` trigger, which has a tooltip of its own.
- **Tooltips** — any element with `data-tooltip` gets one from `TooltipLayer`, mounted once in
  `App`: 400 ms on a mouse hover, at once while another is showing or just closed, at once on
  keyboard focus, never on touch; Escape, a press, a scroll or leaving the window hides it.
  `data-tooltip-side` picks the side (`top` by default, `right` on the workspace rail). The
  bubble is `role="tooltip"` and describes its element when the text is not already its
  `aria-label`. Lint refuses `title` on DOM elements, `Button` and `TextInput` (an `iframe`
  keeps its required `title`), and tooltips under a `HoverCard` trigger stay hidden.
- **`Spinner`** — `sm` · `md` · `lg`, in the current text colour.
- **`PanelHeader`** — every right panel's 56 px header: icon, title, optional badge and
  actions, and a close button labelled *Close {title}*.
- **`Modal`** — `size` `sm` (400 px) · `md` (520) · `lg` (720); a fixed header (title,
  `description`, `headerActions`, ✕) and footer (`footerStart`, `dismissLabel`, `actions`)
  around a body that is the only scroll area; `onSubmit` makes the whole dialog a form.
  **`SectionedModal`** builds a dialog of sections on it: a vertical tab list (arrow keys,
  Home/End) beside one section at a time; *Preferences* and *Workspace settings* use it. On a
  phone it is a sheet from the bottom. **`Overlay`** under it holds the portal, focus trap,
  initial focus (`data-autofocus`, then the first field in the body) and the exit fade, which
  runs for the ✕, Escape, the backdrop and the dismiss button.
- **`ConfirmDialog`** — title, `description`, a slot for what is about to go, and a `danger` or
  `primary` action that gets focus, shows busy while it runs and keeps the dialog open with the
  reason if it throws.
- **Form** (`shared/components/Form`) — `TextInput` (`leading`, `trailing`, `counter`),
  `TextArea`, `Select`, `Checkbox` (with `description`) and `RadioCards`, all 36 px (`compact`
  32 px for rows and toolbars), each wired to its label, hint, error and counter by `Field`.
  `Combobox` is a field you type in over a list of our own, for a choice too long for a
  `Select`, whose open list is the system's: typing narrows it (by `filter`, the label and
  detail by default), the arrow keys and Enter pick, and Escape closes the list without
  closing the dialog around it.
  `labelHidden` keeps the label for screen readers only. `FilePicker` is a `<label>` styled
  as the button, around a visually hidden file input: the tap itself opens the picker. A
  `display: none` input opened with `ref.current.click()` is an untrusted click, and an iOS
  home-screen app ignores it.

Titles and labels are sentence case. ESLint enforces the rest outside `shared/components`: a
hand-styled primary button (`hover:bg-purple-500`), a spinner (`rounded-full animate-spin`)
or a raw `<input>`, `<textarea>` or `<select>` (file pickers excepted) fails
`no-restricted-syntax`, as does `ref.current.click()`, and an icon-only `<button>` without `aria-label` fails
`local/icon-button-label` (`eslint-rules/`).

### `MessageItem`
Single message row. The hover toolbar is `MessageActionsBar`. Content, polls, forms and link
previews are in `MessageBody`. `LinkPreviews` draws a page preview, a video, a built-in app's
card, or (`kind: "blocks"`) an app's own preview: its blocks under the app's name and icon. Edit mode is `MessageEditor` and reactions are `MessageReactions`. The
row keeps focus, keys, the sender line and the delete confirmation. It does not
call the API directly — actions go through `useMessageActions`, which wraps the message
mutation hooks (`useEditMessage`, `useDeleteMessage`, `useReactToMessage`,
`useRemoveReaction`, `usePinMessage`).

**Reads:** message, `useCurrentUser`, `useUserCache`, `useWorkspaceStore`
**Endpoints hit (via hooks):**
- PATCH `/messages/{id}` — edit
- DELETE `/messages/{id}` — soft delete
- POST `/messages/{id}/reactions` — add reaction
- DELETE `/messages/{id}/reactions/{emoji}` — remove reaction
- POST `/messages/{id}/pin` (pin) / DELETE `/messages/{id}/pin` (unpin)

A message with `metadata.poll` renders `PollCard` instead of its text and cannot be edited;
digit keys 1–9 on the focused row vote for that option.

On a touch device (`hover: none`) holding a row for 400 ms (`useLongPress`) opens
`MessageActionSheet` in place of the toolbar. The row's text cannot be selected there, as in
Slack, so a hold never also starts the system's selection and its Copy / Look Up menu; *Copy
text* in the sheet puts the message on the clipboard as it reads (`lib/messageText.ts`: marks
dropped, mentions as `@Name`, one line per paragraph or list item). Inputs and the edit box
inside a row stay selectable. A mouse keeps ordinary selection.

---

### `polls/PollCard` and `polls/PollDialog`
`PollCard` draws a poll message: the question, one `aria-pressed` button per option with its
bar, count and your own choice, up to three voter avatars unless the poll is anonymous, and a
footer with the vote count and *closes …* or *Closed*; the creator gets *Close poll*. A vote is
optimistic: `useVote` moves your choice and the counts in every cache that holds the message,
and puts both back if the server refuses. Your own choice is `GET /polls/{id}/vote`, the
avatars `GET /polls/{id}/votes`, refetched when the counts change. `PollDialog` is a CS-059
`Modal`: question, 2–10 options (drag, or Alt + ↑/↓, to reorder), one answer or any number,
anonymous, and an optional closing time.

**API calls:** POST `/channels/{id}/polls`, GET/PUT `/polls/{id}/vote`, GET `/polls/{id}/votes`,
POST `/polls/{id}/close`

---

### `blocks/BlockMessage`
A message whose `metadata` has `blocks` or `legacy_attachments` (`hasBlocks` in
`blocks/layout.ts`) renders `BlockMessage` instead of its text, and cannot be edited by
people: an app edits it. The server has already turned Slack's mrkdwn into the app's markdown,
so a `mrkdwn` text goes through `MessageContent` like any message, and a `plain_text` one is
shown as it is. As in Slack, an app's `text` beside blocks is only their fallback for search and
notifications, so `content` is shown only above attachments without blocks, and never when the
server built it (`metadata.flattened`).
- `BlockView` draws `header`, `section` (text, a grid of `fields`, an accessory on the right),
  `divider`, `image`, `context` and `actions`.
- `BlockElementView` draws the elements. A `button` with a `url` is a link that opens in a new
  tab. The others are live when the message belongs to an app with interactivity on
  (`useActiveApps` lists the apps that are on, with their bot users, command hooks and
  `interactive`;
  `postedByInteractiveApp` matches the author or `metadata.bot.hook_id`) and the element has
  its ids: `LiveElement` draws a button, the shared `Select`, a `Combobox` of members or
  channels, a date `TextInput`, or an overflow menu, and each use goes to
  `POST /messages/{id}/actions` through the `BlockActionsContext` that `useMessageActions`
  provides. A refusal shows under its block, *The app did not respond* for a 503. Otherwise the
  element is drawn with its initial value or placeholder but is `aria-disabled`, with a tooltip
  saying the app has not set up interactivity.
- `LegacyAttachmentView` draws an attachment: its `pretext`, then a bar in its colour with the
  author, title, text, `fields` (short ones two to a row), blocks, image and a footer with its
  time.

`safeLink` keeps only `http` and `https` links and `safeColour` only hex colours, although the
server refuses anything else; images load through `CachedImage` without a referrer.

### `blocks/views/AppViewHost`
An app's modals. `views.changed` replaces the person's stack for that workspace in
`useAppViewsStore` (`stores/appViews.ts`), and `WorkspacePage` mounts `AppViewHost`, which
shows the top view in the shared `Modal`, keyed by the stack's root so a push or an update
changes it in place. `ViewInput` draws each `input` block with the shared form components
(`TextInput`/`TextArea`, `Select`, `Combobox`, `Checkbox`es, `RadioCards`, a date input);
other blocks go through `BlockView`, with a `BlockActionsContext` that posts to
`/views/{id}/actions` with what the inputs hold. What is typed is kept in the store by view id,
so it survives a push, a *Back* and an update, and is dropped with the view. Submitting posts
`/views/{id}/submit`: `errors` shows each message under its input until that input changes,
`closed` and `cleared` drop the view or the stack at once, and `updated` and `pushed` wait
for the `views.changed` that follows. *Back* (header arrow or the close label on a pushed
view) closes the top view; the corner closes them all.

---

### `lists/ListView`, `ListGrid`, `ListBoard`, `ItemPanel`
`ChannelListsMenu` sits first in the channel's bookmark bar: the channel's lists, and *New
list* (`NewListModal`, a title and a template from `templates.ts`) for whoever may post there.
`ListView` is the route view: the title (click to rename), the channel it lives in, the item
count, *N hidden* to show hidden columns again, and *Delete list* for its creator or a channel
moderator. The open item is `?item=` in the url, so it survives a reload, and so is the
open view, `?view=` (the first view without it).

`ViewTabs` is a tablist of the list's saved views (←/→ between them; a menu renames, moves and
deletes the active one; *+* adds a table or a board). `ViewControls` holds a board's *Group by*
and the *Sort* and *Filter* popovers; each change saves the view for everyone at once
(`PATCH /list-views/{id}`, optimistic). A filter row that is still missing its value stays a
draft in the popover and is not sent. `viewModel.ts` does the work in the client:
`usableConfig` drops rules whose column is gone or no longer fits, `applyView` filters (every
rule must hold, `"me"` is the viewer, *this week* is Monday to Sunday in local time) and sorts
(empty cells last in either direction, rank breaks ties). Items created in this session stay
in sight even when the filter would hide them. While a table is sorted or filtered,
`ListGrid` drops its row grips and Alt + ↑/↓, since rank is not what orders it.

`ListBoard` lays a lane per choice of the grouping column, then *No <column>*, each listing 50
cards at a time. A card is a button: Enter opens the item, the arrows walk cards, and Alt +
←/→ or dragging it to another lane writes the new choice through the same optimistic cell
edit the table uses. *New* in a lane creates an item with that choice and opens it.

`ListGrid` is an ARIA grid that keeps focus on itself and points `aria-activedescendant` at the
active cell, so the virtualized rows (`@tanstack/react-virtual`, fixed 36 px rows, the header
as `scrollMargin`) can come and go without losing focus. Arrows, Home/End (with Ctrl, the first
or last row), PageUp/PageDown move; ↑ from the first row reaches the column headers, where Enter
opens the column menu. Enter, F2 or a typed character edits; Tab commits and moves right,
wrapping to the next row, and leaves the grid from the last cell; Escape cancels; Delete
clears; Alt + ↑/↓ moves the row; Shift + Enter opens the item. The active cell and the cell
being edited are kept by item and column id, not index, so a row arriving above from somebody
else never moves an edit to another item. `CellEditor` has an editor per kind: a text field
(text, number, link, a native date picker for dates), a `Select` for a select, a listbox for a
multi-select and a member picker for a person, the last two in an `AnchoredPopover`; a
checkbox toggles without one. `ColumnMenu` edits (`ColumnDialog`: name, kind, choices, and the
count of cells a change clears from `POST /list-columns/{id}/preview` before it confirms),
moves, hides, deletes and adds columns, and marks a date column *Use as due date* (a *Due*
badge in its header). Rows drag by their grip; a row with comments shows their count where the
open button is, a board card under its fields. `ItemPanel` shows every field, hidden ones too,
with an always-open control per kind, and deletes the item. Under the fields `ItemComments`
holds the item's thread, rendered by `RichTextDisplay`, with the message composer
(`MessageInput`, a draft per item, mentions offered from the people who can see the list); the
author edits in place, the author or a channel moderator deletes after confirming.

`useLists.ts` holds the queries and mutations. A cell edit, a delete and a move are optimistic:
the move ranks the item locally with the same midpoint the server uses (`rankBetween`) and the
server's row replaces it. `listSync.ts` applies the `list.*` frames to the cache; an
`item_upserted` older than the cached row is ignored.

A `list` notification ("Ana assigned you to *Fix login*", "Ana mentioned you on *Fix login*")
carries `list_id` and `item_id`: the Activity row and the desktop notification open
`/lists/<list>?item=<item>`, and it rings even while its channel is on screen. A Later row for
an item due tomorrow shows the list's title and opens the item; ticking it off checks the item
on the server.

**API calls:** everything under `/workspaces/{id}/lists`, `/lists/{id}`, `/list-columns/{id}`,
`/list-items/{id}` (and its `/comments`), `/list-views/{id}`, `/list-comments/{id}`

---

### `workflows/WorkflowsPanel`, `WorkflowEditor`
*Workflows* in the workspace menu (not for guests) opens `WorkflowsPanel`, a right panel of
the workflows you built (an admin sees everyone's): name, trigger, on or off, the last run,
and who built it when that is somebody else. *New* opens `NewWorkflowDialog`, a blank
workflow or one of the drafts in `templates.ts` (welcome new members, daily standup reminder,
incident from a reaction, time-off request into a list). A row or the picked draft opens
`WorkflowEditor`, a
full-height `Modal` (`size="full"`): `TriggerCard` (schedule, webhook with its URL once saved
and its variables, a reaction in a channel with the emoji from `EmojiPicker`, someone
joining a channel, or a shortcut in a channel), then a `StepCard` per step (send a message to
a channel, a DM, or a form, to a person or, for a reaction, join or shortcut, to the person who
set it off), each movable and removable, with *Insert variable* putting `{{webhook.name}}`,
`{{trigger.user}}` or an earlier form's `{{form.name}}` at the caret. `FormStepEditor` edits a
form: its title and up to 10 questions, each a label, an answer kind, choices for a *Choice*,
and *Required*; a question's variable name follows its label until it is renamed. A message
step after a form can tick *Add the form answers below the message*. `ListStepEditor` edits
*Add an item to a list* (a list from `useWorkspaceLists`, then a field per column of
`useListDetail`) and *Update the item a step added* (the earlier step, then only its person,
select and checkbox columns): a select of choices, people or *Checked*/*Unchecked*, or a text
input, each offering only the variables that fit the column (`fits`), and *Fill from the form
answers* matches columns to questions by name. `StepTree` lays the steps out as a tree: a
*Branch on a condition* step (`BranchEditor`: what it checks, from the trigger, a form, the
person's profile fields or an earlier list item's columns, a condition that fits that value,
and what to compare with) is followed by two indented lanes, *If it matches* and *Otherwise*,
each with its own *Add a step*. Branches nest 2 deep, so a step that deep doesn't offer one.
`DelayEditor` waits a while or until a date, time and timezone. *React to the message* and
*Reply in the message’s thread* appear for a reaction trigger. *Create a channel* takes a name
with variables and *Make it private*, and *Add people to a channel*, *Set a channel’s topic*
and *Archive a channel* pick a fixed channel, the trigger's, or the one an earlier step creates
(`ChannelStepEditor`). Step numbers run depth first, as the server counts them (`flatten`), and
a step offers only what came before it on its own path. `addStep`, `moveStep`, `removeStep` and
`replaceStep` renumber every reference to a step (`from_step`, a channel step's `from_step`,
`{{step.N.…}}`) so it keeps pointing at the same step, and a removed step's references fail
validation instead of moving to another step. The step menu lists the steps of each app that
can run them (`useWorkflowStepApps`) under the app's name. `AppStepEditor` takes a value per
input: text with *Insert variable*, a person, channel or yes/no from a select of fixed values
and the earlier variables of that kind (`typedVariables`), a number or date typed in or taken
from a variable, and it names the outputs later steps can use. A step whose app was removed,
turned off or no longer offers it shows `appStepProblem` as a warning. *Create workflow* saves a
new one and it runs at once; *Save changes* keeps it on or off as it was; *Turn off* and *Turn
on* switch it. There are no drafts. *Run history* swaps the form for `RunHistory`, refetched
every 10 seconds: each step with its label from the version the run used, the path a branch
took, a failed step's error, what an app step was given and handed back, and where a waiting
run waits and until when. Someone else's workflow,
or yours when only admins may build, opens read-only. `workflowModel.ts` holds the pure
helpers (schedule presets, insertion, reordering, who may build).

*Workspace settings → General* also has *GIFs* and, while they are on, *GIF rating*
(`GIF_RATINGS`, `gifsEnabled` and `gifRatingOf` in `features/gifs/settings.ts`); saving either
refetches the workspace's GIF settings and command list.

*Workspace settings → General* has a *Permissions* group: who can build workflows, use
`@channel`, `@here` and `@everyone`, create public or private channels, invite people and edit
custom responses (every member or admins only each). `lib/workspaceRules.ts` reads a rule from the settings; `lib/channelPermissions.ts`
mirrors the server's checks so the composer leaves the broadcasts out of its suggestions for
someone who would be refused, and *Create channel* offers only the kinds the person may make
(no *+* at all when neither). In a channel of more than 25 people the composer asks *This
notifies N people. Send anyway?* before a broadcast. A send the server refuses says why. A message whose
`metadata.bot.workflow_id` is set is tagged *Workflow* instead of *Bot*.

A message with `metadata.form` renders `FormCard` instead of its text: the title, and for its
recipient a *Fill in* button opening `FormDialog`, a `Modal` of shared fields (a text input,
text area, select of the choices or of the workspace's people, or a date input); everyone else
reads who it waits for, and once answered or expired it says so. A channel's composer shows
`ShortcutMenu`, a ⚡ button listing the channel's shortcuts and the apps' global shortcuts
(`useGlobalShortcuts`, from `useActiveApps`), when there are any; picking a workflow starts
it, and picking an app's runs it with the channel (POST `/app-shortcuts/{id}/run`). The quick
switcher lists the global shortcuts that match what is typed, between channels and people, and
runs one with no channel. An app's message shortcuts (`useMessageShortcuts`, the channel
context's `message_shortcuts`, or GET `/channels/{id}/message-shortcuts` after a change) are
listed at the end of a message's *More actions* and its mobile action sheet, under
*Shortcuts*. `/workflow <name>` goes to the server like any other command.

**API calls:** `/workspaces/{id}/workflows`, `/workflows/{id}` (with `/enable`, `/disable`,
`/runs`, `/start`), `/channels/{id}/workflow-shortcuts`, `/workflow-runs/{id}/forms/{position}`

---

### `ThreadPanel`
Side panel showing thread replies for a parent message.

**Reads:** `useThreadMessages(parentId)`, `useUserCache`
**API calls:** GET `/messages/{id}/thread`, POST `/messages/{id}/thread`

The root is read live (`useLiveMessage`) from the channel's message cache, and a
`message.deleted` for it marks the copy the panel opened with, since a root with no replies is
dropped from the cache rather than marked. A deleted root with no replies left takes none: the
composer gives way to *This thread was deleted* (`isClosedThread`). The channel comes from the
sidebar or the open channel, and otherwise from `GET /channels/{id}`, so the thread of an
archived channel opened from *Threads* says so in place of the composer. Scheduling a reply
clears *Also send to* through `MessageInput`'s `onScheduled`, as sending does.

A card in *Threads* replies as the panel does, with *Also send to* and scheduling. It is placed
by the summary's `channel`, not by the sidebar's channels, which carry neither archived
channels nor public ones you left: the card names its channel and its name opens it as
*Browse channels* would, and an archived channel's card has no composer.

---

### `SearchPanel`
Debounced search with **Messages | Files** tabs over one query and filter bar. On *Files*
the *Has* chip gives way to *Type* (`type:pdf` typed in the box does the same and switches to
*Files*). A file result (`features/search/FileHit`) shows the thumbnail or kind icon, the name
with the typed fragment marked, size, uploader, place (the hit's `channel_name`, or *Direct message*) and date, and for a match inside the file the server's snippet under the name, its matched words in `<mark>` (the snippet arrives as `{ text, hit }` parts and is rendered as text, never as HTML); an image opens the gallery,
anything else its message, and download is a hover action. The channel files panel's *Filter
by name* box asks the same route with `channel_id`.

While the box is empty and no filter is set, the panel lists the person's recent searches
under *Recent* (`features/search/RecentSearches`, fed by `useRecentSearches`): each with its
words and its filters and tab as chips, a remove button, and *Clear* at the end. Picking one
fills the box, the filters and the tab and runs it. ↓ from the box moves into the list, ↑/↓
move through it, ↑ from the first goes back to the box, and Enter picks. A search is kept
(`useRecentSearchActions().record`) when Enter submits it, when one of its results is opened,
and when it is picked from the list, which moves it to the top; typing alone keeps nothing.
Removing and clearing update the list at once and ask the server after; the list is fetched
again whenever the panel opens, so another device's changes show there.

**API calls:** GET `/search?q=...&limit=20`, GET `/search/files?q=...&limit=20`, GET/POST/DELETE
`/workspaces/{ws_id}/searches/recent`, DELETE `/workspaces/{ws_id}/searches/recent/{id}`

`lib/fileKinds.ts` holds the icon and tone per server `kind` (`FILE_KINDS`) and `kindOf()`, the
same rules as the database's `file_kind_of()` for files that have no server kind yet (the
composer tray, message attachments). Both are tested against `fileKindCases.json`.

---

### `PinnedMessagesPanel`
Lists all pinned messages in the current channel.

**Reads:** `useChannelPins(channelId)`
**API calls:** GET `/channels/{id}/pins`

---

### `ChannelMembersPanel`
Shows members of the current channel with add/remove actions.

**Reads:** `useChannelMembers(channelId)`
**API calls:** POST `/channels/{id}/members`, DELETE `/channels/{id}/members/{userId}`

---

### `workspace/settings/WorkspaceSettingsModal`
Everything about the workspace in one `SectionedModal`, opened from the workspace menu's
*Workspace settings* (or *Invite people*, which opens *Members* with the invite form). An admin
sees *General*, *Members*, *User groups*, *Profile fields*, *Custom emoji*, *Custom responses*,
*Apps*, *Integrations*, *Analytics*, *Exports*, *Slack import* and *Audit log*; a member sees the
five they can use and a guest four, without *Custom responses* (`sections.ts`). *Slack import*
lists the last runs with their counts (guests, people who left Slack and archived channels
among them) and *Start again* under a failed run whose export is still stored
(`retryable`), which calls `POST /workspaces/{id}/slack-imports/{run}/retry`. *Discard* beside
it asks first (`ConfirmDialog`) and calls `DELETE …/slack-imports/{run}/archive`; a failed run
whose `archive_deleted_at` is set says when the export was deleted and that it has to be
uploaded again. Each section is
the former right panel's content (`MembersSection`, `IntegrationsSection`, …). `?settings=<section>`
in the address opens it at that section and is then removed (`useSettingsDialog`).

*Custom responses* (`CustomResponsesSection`, hooks in `features/custom-responses`) reads GET
`/workspaces/{id}/custom-responses`: the bot that answers, with its avatar, name and *App*
badge, then each response's phrases and first answer. `can_edit` decides whether *Add
response*, the pencil and the bin show; without it the section says only admins can edit.
`CustomResponseDialog` holds a list of phrase inputs and a list of answer text areas, 20 each,
with *Save* off until one of each is filled (`responseDraft.ts` trims and drops blanks). An
admin (`can_rename`) sees *Rename*, which opens `BotNameDialog`. Every change refetches the
list and the workspace's members, so a bot made by the first response gets its name in the
message list.

*Analytics* (`AnalyticsSection`) reads GET `/workspaces/{id}/analytics` and
`/analytics/members` for the last 7, 30 or 90 days, with or without guests. Four totals sit
above two charts drawn as plain SVG by `analytics/DayChart` (active members per day against
the member count, then messages per day stacked by public, private and direct), with active
members per week between them; an empty window says so instead of drawing. `MemberTable`
sorts by any column, with `aria-sort` on the header, and takes names from the members the
modal already holds. *Export CSV* above each table writes it with `lib/csv`, which quotes
commas, quotes and line breaks and keeps a cell that starts like a formula as text. Tabs split
it into *Overview* (the above), *Channels* and *Quiet channels*. *Channels* reads
`/analytics/channels` for the same period into `ChannelTable`, which like `MemberTable` is an
`analytics/SortableTable` (the first column stays put while it scrolls sideways); its *Guests*
column is there only while guests are counted. *Quiet channels* (`QuietChannels`) lists the channels with no
message in 30, 60, 90 or 180 days, each with a checkbox and *Archive*; one `ConfirmDialog`
asks for one channel or for the selection, lists the selection, and keeps a refusal on screen.
`useArchiveQuietChannels` posts the ids and runs `applyChannelArchived` for each one archived.

*General* saves as you change it, like *Preferences*: a name or description when the field is
left, the icon on upload (`POST /workspaces/{id}/icon`, which stores and sets it), the switches at once, each PATCH carrying only that field; a status
line says *Saving…*, *Saved* or why not. Deleting the workspace stays a danger zone at the
bottom. *Members* shows the invite form to admins only, since inviting is admin-only. After an
invite it shows the invite's link with a copy button, and says whether the email went, was not
sent because email is not set up, or could not be sent (`inviteMessage`). Above the members, `PendingInvites` lists the email invites still waiting to
be used, each with *Copy invite link* (GET `/workspaces/{id}/invites/{invite_id}/link`, then the clipboard) and
*Revoke* behind a confirmation. An owner sees what they can do with the role above the list:
the only owner is told to make someone else an owner first, and one of several gets *Step down*
on their own row, which asks first and makes them an admin. The invite page (`/invite/:token`) offers *Continue with SSO*
when the instance has it, starting `/api/v1/auth/oidc/start?invite=<token>`, and so does the
sign-in page when it was reached from an invite.

An integration that stopped with its creator says why on its page in *Apps* and in
*Integrations*. Turning a webhook back on (*Reinstall* in `HookControls`, *Turn on* in
*Integrations*) shows the new URL or signing secret the server minted, once, since the old one
no longer works. A stopped app has *Turn on* in place of *Rotate token* (`BotAppControls`),
which shows its new token once in `TokenReveal`. An app's page has a *Home tab* checkbox
beside its events (`BotAppEvents`), and `BotAppShortcuts` edits its shortcuts: where each
goes (*Global* or *On a message*), its callback ID, name and description, saved together
with PUT `/bot-apps/{id}/shortcuts`. `BotAppUnfurlDomains` edits the domains whose links the
app previews, up to five, saved with PUT `/bot-apps/{id}/unfurl-domains`; it says so, and adds
none, until the app has `links:read` and `links:write`. `BotAppWorkflowSteps` edits the
workflow steps the app offers, up to 20, each a callback ID, title, description and its typed
inputs and outputs, saved with PUT `/bot-apps/{id}/workflow-steps`; it says what's missing
while the app lacks `workflow.steps:execute` or `function_executed`.

**API calls:** PATCH `/workspaces/{id}`, DELETE `/workspaces/{id}` (optionally `?hard=true`),
POST `/workspaces/{id}/invites` `{ email, role }`, and each section's own.

---

### `profile/EditProfileModal` and `profile/PreferencesModal`
*Edit profile* is the person in the current workspace: display name, title, pronouns, status
(presets and *Clear after*), bio and photo, saved with one button; the status is sent only when it
changed, so an untouched one keeps its expiry. An empty field shows the account's, as its
placeholder, and *Use account photo* drops the workspace's. *Preferences* is a vertical tab
list — *Notifications*, *Appearance*, *Messages & media*, *Language & region*, *Mark as read*,
*Account*, *Security*, *Calendar*, *Advanced* — over panels
that save as they change, except *Account*, the account's name, title, pronouns, bio and photo, which has its own save button.
`?preferences=<section>` on a workspace URL opens it at that section (`preferencesSectionOf`),
and the parameter is dropped at once.
*Calendar* (`CalendarPanel`, `useCalendars`, `useUpdateCalendar`) lists Google Calendar and
Outlook Calendar: *Ask a workspace admin* where the app is not set up, **Connect** where it is
(the app connect flow, returning to `?preferences=calendar`), and for a connected one the
account, **Disconnect**, the status, reminder and morning agenda switches, the agenda time
(saved on blur) and when it last synced or why it could not. Switches update the cache at once
and roll back on an error; disconnecting refetches the apps query, which the calendars key
sits under.
*Security* holds two-factor (`TwoFactorPanel`) and `PasskeysPanel`: the account's passkeys with
when each was added and last used, renamed in place, and added or removed after the password or
a TOTP code. `lib/webauthn.ts` turns the server's base64url options into what
`navigator.credentials` takes and the answer back. The sign-in page offers *Sign in with a
passkey* on its own server in a browser that has `PublicKeyCredential`, and *Use a passkey
instead* where the server's 409 says a passkey would do. In the desktop app the button calls
`startPasskey`, and the system browser opens `/passkey/desktop?nonce=` (`DesktopSsoPage`, step
`passkey`), which signs in through `/auth/passkeys/sign-in/desktop` and goes on to the SSO
handoff with the code it gets.
*Email me a sign-in code* on the sign-in page, shown where `/instance/info` says
`email_code_sign_in`, opens `EmailCodePage` (`/sign-in/code`) with the email typed so far. It asks
`/auth/email-code`, takes six digits, and signs in through `addInstanceWithEmailCode`; a 409 asks
for the TOTP code, or offers a passkey that goes to `/auth/passkeys/second-factor/start` with the
emailed code in place of the password.
A photo picked under *Account* is uploaded to `POST /users/me/avatar` and set on the account at
once, so every workspace shows it; *Edit profile*'s photo stays a file of its workspace.
The *You* row reads the person from the users cache, so it shows the workspace profile. *Notifications* opens with `NotifyDefaultPanel`, the
workspace default level (*All new messages*, *Mentions*, *Nothing*), and ends with this device's
push, *Desktop notifications while the app is open* (`DesktopNotificationsPanel`, the
`notificationPrefs.desktopEnabled` switch, asking the browser first) and the workspace's
mention emails. An in-tab desktop notification is tagged with its channel, as the push is, so
one replaces the other instead of showing twice. It carries the instance whose socket sent it,
and a click locates the message through that instance's API, so a notification from a second
server opens its message there. The phone apps' web views have no `Notification`;
`tauri-plugin-notification` puts one in the page, so the switch asks the phone, and
`showNotification` sends through the plugin with a number for an id and runs the click handler
when `onAction` reports that id tapped (on iOS; the plugin's Android side reports a tap without
the id, so there the tap only brings the app forward). There the panel is *Notifications
while the app is open*. A page counts as away when it is hidden as well as when it has no
focus, since a phone app in the background keeps its focus. Both open from the *You* menu; the
sidebar avatar opens *Edit profile*.

With the app closed a phone hears through the push relay. `PhonePush` (mounted in `App`, a
no-op outside the phone apps) registers every signed-in server with `lib/phonePush`: once
notifications are allowed (at start, when the app comes back to the front, and right after the
first grant through `whenNotificationsAllowed`) it asks the `push` plugin for the phone's
token and this server's key and posts them to `POST /push/devices`; a server without a relay
answers `relay: false` and the phone is never pushed. While the app is in the background and
its server pushes to it (`pushedInstead`), `NotificationStream` shows nothing and plays
nothing: the push is the notification, so one message never makes two banners. Removing a server signs the phone out of
its push first (`leavePhonePush`, which forgets the key and calls `DELETE /push/devices`). A
tap on a push, or *Answer* on a ring, reaches the page through the plugin's pending `opened`,
taken at start and on its `opened` event, so a tap that launched the closed app is not lost:
it switches to that server and opens the push's `path`, and for a ring it joins the huddle
directly, with no ringing dialog.

The account's preferences live on the server (`usePreferences`, `useUpdatePreferences`).
`usePreferencesSync`, called by `WorkspacePage`, copies them where they are read:
light, dark or system into the theme store, and the rest into `stores/display`, which every
message row, the composer and the message list read without a query of their own. A browser whose account has no colour
mode yet sends the one it has, once. *Messages & media* sets the layout: *Clean* groups a run of
messages under one name and photo, *Compact* puts the time and the sender on every message's
line. With previews collapsed, `CollapsedPreview` shows a button in place of a message's images
or link previews until it is opened.

*Advanced* chooses what Enter does in the composer, the thread composer and the edit box.
`enterOutcome` decides each press: an open mention, emoji or command picker keeps Enter, and so
do a list and a code block; otherwise ⌘Enter or Ctrl+Enter always sends, and Enter sends or puts
in the line break Shift+Enter does. The send button's title and *Keyboard shortcuts* name the
keys that send (`sendKeys`, `newLineKeys`). An emoticon becomes its emoji once a space or tab
follows it (`EMOTICON_RULE`), never a newline: TipTap runs input rules on Enter as a typed `\n`,
and a rule that matched it would take the keypress. One that ends the message when it is sent
is converted by `convertTrailingEmoticon`, so `thanks :)` and Enter sends `thanks 🙂`; neither
touches code. The emoji picker holds Enter only while it shows emoji
(`editor.storage.emojiSuggestion.open`), not for every `:` followed by text.
A composer's unsent text is kept per place and per signed-in person (`stores/drafts.ts` keys it
`<user id>:<place>`, the place being `draftKeyOf`: the channel id, or `<channel id>/<root id>`
for a thread), so someone else who signs in on the same browser sees none of it. A composer
given a `draftPlace` also follows its author to their other devices (`features/drafts`):
`useDraftSync`, mounted by `WorkspacePage`, watches the store and puts a changed place to
`PUT /workspaces/{ws_id}/drafts` 1.2 seconds after the last keystroke, one request per place at a
time, then takes what the server kept unless more was typed meanwhile. A `draft.updated` frame
is taken when it is newer than what this device has, and the composer shows it only while it
is not focused (`REMOTE_DRAFT_EVENT`), so it never moves text under someone's cursor. On mount,
on `sync.complete`, on `sync.refetch_required` and on going back online it sends what waited and
then lists the server's drafts, dropping synced ones the server no longer has, never one it has
yet to hear about. A save the server refuses (a place left meanwhile) stays on this device. A clear is a save of
nothing, so the store keeps a pending blank entry until the server has it. A list comment's
draft stays local. A row in the sidebar with a draft and not open shows a pencil
(`hasDraftIn`). *Drafts & sent* in the You menu opens `DraftsPanel` (the `drafts` panel of
`useRightPanel`, in the URL as `?panel=drafts`), with three tabs: *Drafts* (`DraftsList`, from
the store, newest first; opening one goes to its place or thread, the bin discards it on every
device), *Scheduled* (`ScheduledList`) and *Sent* (`SentList`, `GET /workspaces/{ws_id}/sent-messages`
thirty at a time, refetched when a message of yours arrives; a row opens the message, or its
thread).

*Mark as read* chooses where a channel opens:
where you left off, under the unread line, or at the newest message, with no line; opening a
channel marks it read either way.

*Language & region* holds the language (`LanguagePicker`), the time zone and the clock. The
time zone is the account's (`PATCH /users/me`), picked in a `Combobox` from the browser's IANA
names (`timezoneChoices`), less the `Etc/` zones, each shown by its city, region, offset and
local time, ordered west to east, and found by city, region or offset (`matchesTimezone`, so
*GMT+1* finds every zone an hour ahead). `TimezonePrompt`, mounted by `WorkspacePage`,
gives an account with none the browser's zone without asking, and when the two differ asks
once per browser zone (remembered in `localStorage`). The clock, 24-hour or 12-hour, is a
preference in `stores/display`; every time on screen goes through `lib/datetime`
(`formatClock`, `formatTime`, `formatDateTime`), which reads it. Members carry their
`timezone`, so the hover card shows their local time (`LocalTimeLine`) and a DM's composer
says when it is before 08:00 or from 21:00 for the other person (`OffHoursNote`).
They also carry a `title` and `pronouns`: the hover card shows the title under the name and the
pronouns beside it, and every people search (quick switcher, *New message*, the @mention picker)
goes through `matchesPerson` or `matchesMention`, which match the title as well as the name.

*Appearance* has the colour mode (`ThemePicker`, light, dark or system, the same everywhere)
and, under it, `WorkspaceThemePicker`: the theme of the current workspace, *Default* or one of
`THEME_PRESETS` in `workspaceThemes.ts`. A theme is four colours (sidebar, selected item,
presence dot, badge) saved with `PUT /workspaces/{ws_id}/profile/theme` and read for every
workspace at once from `GET /users/me/themes`. `WorkspacePage` puts `themeStyle(theme)` on the
element that holds the rail and the channel sidebar; it redefines the colour tokens for that
part of the page only, deriving every text colour from the sidebar colour and moving it toward
full strength until it reaches AA contrast. Messages, threads and dialogs keep the colour mode.
A dropdown drawn inside the sidebar, such as the workspace and *You* menus, carries the
`unthemed` class, which restores the colour mode's tokens. The sidebar's own tokens
(`--sidebar`, `--sidebar-selected`, `--presence`, `--badge`) default to the colours it had
before themes.

*Custom* opens `CustomThemeEditor`, seeded with the saved theme: a `ColourInput` (a colour
picker beside a hex field, which keeps a half-typed value out of the theme) for each of the
four colours, a warning when the text on one of them cannot reach AA, *Share this theme* (the
four colours as one line, `shareTheme`), *Import a theme* (`parseTheme`: that line, or a
theme copied from Slack, whose eight or ten colours give the sidebar, active item, presence
and mention badge) and *Surprise me* (`surpriseTheme`, four colours that pass the contrast
rule). While it is open the draft goes to `useThemePreview`, which `useWorkspaceTheme` shows
over the saved theme, so the sidebar behind the dialog changes with every edit; *Save theme*
saves it like a preset, and closing the editor drops the preview.

Under the themes, `TextPicker` sets the text size (90, 100, 112 or 125 %) and the typeface
(System, Inter, Atkinson Hyperlegible, OpenDyslexic), kept in `stores/text` and saved as
`text_size` and `typeface`. The size is the root font size, so every `rem` follows; the few
sizes below Tailwind's scale are the `text-2xs`, `text-3xs` and `text-4xs` tokens in
`index.css`, never pixels. A typeface sets `data-typeface` on `<html>`, which swaps
`--font-sans`, and loads its `@fontsource` files then and only then; code keeps its monospace.
The last values are kept in `localStorage` and applied by `public/boot.js` before the app
starts, so the page does not change size once the preferences arrive.

### `notifications/NotificationLevelMenu`
`NotificationLevelButton` is the bell in the channel header, in a DM's header and on a sidebar
row's hover. Its menu sets the caller's level for that channel — *Default (…)*, *All new
messages*, *Mentions*, *Nothing* — and, for a channel, *Mute channel*. It is a keyboard menu
(`menuitemradio`, arrows, Home/End). The bell shows the effective level: `BellRing` for all,
`BellOff` for nothing or muted; a sidebar row on nothing or muted carries a small `BellOff`.
On a phone the header's overflow menu opens the same menu.

### `notifications/ScheduleEditor` and `PauseMenuItems`
*Notification schedule* in *Preferences → Notifications*: a switch, day chips (with
*Weekdays* and *Every day*), and *From*/*To* selects in 30-minute steps, saved as they change;
*To* never offers the start time, and moving *From* onto the end pushes the end 30 minutes on.
The hours are in the profile's timezone, which the editor names. `PauseMenuItems` is the pause
section of the *You* menu and the Activity panel's moon: presets while notifications are on,
and "Paused by your schedule until 9:00" or "Paused until 14:30" with *Resume* while they are
not (`lib/pause.ts` decides which); it names the workspace it pauses (*Pause notifications in
Acme*, *Resume notifications in Acme*). The pause, the schedule and the email switch are the
current workspace's; *Preferences → Notifications* says which workspace that is. The profile
hover card shows a member's pause in that workspace from `notifications_paused_until` in the
member list. `usePause` gives the pause in force and renders again when it runs out; the bell
beside the *You* menu uses it to turn into `BellOff`, accented, titled *Notifications paused
until 14:30* (or *paused by your schedule*), and back.

### `notifications/KeywordsPanel`
*My keywords* in *Preferences → Notifications*: a field that adds a chip on Enter or a comma,
and a remove button per chip; every change saves the whole list. `lib/keywords.ts` refuses
what the server would (length, a leading `@` or `#`, a duplicate after folding, the limit of
50) before it is sent. The list is held in `useKeywordStore`, populated by
`useWorkspaceData`, so `MessageContent` marks a keyword with `<mark class="keyword-match">`
(the self-mention background, no pill) without a query per message. Matching folds case,
diacritics and character width (`lib/fold.ts`, NFKD) and needs a non-letter on both sides, as
the server does; a character of a script written without spaces (`UNSPACED`: Japanese, Chinese,
Thai and the like) counts as a boundary, and on a side where the keyword ends in one no
boundary is asked for. Search results mark each word of the query the same way, in the message
and in a file's name, down to a single character of such a script.

A keyword notification does **not** move the sidebar's mention badge or unread count: those
counters are written with the message, and matching every member's keywords there would put a
regex scan on the send path. It shows up in Activity, as a push and as a desktop
notification. This is intended.

**API calls:** GET / PATCH `/workspaces/{id}/profile`, PUT / DELETE `/workspaces/{id}/profile/status`, GET / PATCH `/users/me` (*Account*), POST `/users/me/avatar` (account photo), POST `/files/upload/{workspaceId}` (workspace photo)

---

### `TypingIndicator`
Shows "X is typing..." text. Listens for `typing.indicator` (`{ channel_id, user_id, is_typing }`) on the global event bus and expires each entry after ~5s. No outbound data. (The local input sends `typing.start` / `typing.stop` over the WS; the server fans those out as `typing.indicator`.)

---

### `PresenceDot`
Small colored dot. Reads `usePresenceStore` for the given user ID. No outbound data. Online is
`bg-presence`, so it takes the workspace theme's presence colour in the sidebar.

---

## Zustand Stores

### `useWorkspaceStore`
UI-only state for the active workspace session. **No server data lives here** — messages, channels, and members are owned by React Query.

| State | Type | Description |
|-------|------|-------------|
| `currentWorkspace` | `Workspace \| null` | Selected workspace |
| `currentChannel` | `Channel \| null` | Selected channel |
| `currentUserRole` | `WorkspaceRole \| null` | User's role in the workspace |
| `currentUserId` | `string \| null` | Active user ID (for self-message checks) |
| `currentDmPartnerId` | `string \| null` | Active DM partner |
| `unreadChannels` | `Set<string>` | Channel IDs with unread messages |
| `mentionChannels` | `Set<string>` | Channel IDs with unread mentions |
| `mutedChannels` | `Set<string>` | Muted channel IDs (suppress unread/notify) |
| `unreadDmPartners` | `Set<string>` | DM partner IDs with unread messages |
| `activeHuddleChannels` | `Map<string, {...}>` | Channels with a live huddle |

Key methods:

| Method | What it does |
|--------|--------------|
| `selectWorkspace(ws)` | Sets current workspace, WS `subscribe` to workspace, sets active instance |
| `selectChannel(ch)` | Sets current channel + WS `channel.join` |
| `selectDmPartner(id)` | Sets current DM partner (clears current channel) |
| `setCurrentUserRole(role)` | Updates role in store |
| `markChannelRead(chId)` | Removes channel from unread/mention sets |
| `setChannelMuted` / `hydrate*` | Mute toggling and bulk hydration of unread/muted/DM state |

---

### `useInstanceStore`
Manages all connected instances and the active one. `{ url, wsUrl?, user }` per instance is
persisted to `localStorage` (`chat_instances`). For cross-origin instances, tokens are kept by
`lib/sessionVault.ts` (the `chat_tokens` map, or the Keychain / Keystore in the phone app);
same-origin uses cookies
storage (see Authentication Model).

| State | Description |
|-------|-------------|
| `instances` | Array of `{ url, wsUrl?, user }` |
| `activeInstanceUrl` | Currently active instance |
| `hydrated` | Whether `restoreInstances` has finished (gates routing) |

Key methods:

| Method | Description |
|--------|-------------|
| `addInstance(url, email, pass, wsUrl?)` | POST `/auth/login`, wires `ApiClient`/WS, persists tokens per origin, saves `{ url, wsUrl?, user }`, connects WS |
| `addInstanceInBrowser(url, way, invite?)` | Phone app: SSO or a passkey for `url` in the sign-in sheet. `lib/browserSignIn` opens `/auth/oidc/start?client=desktop` or `/passkey/desktop` with a nonce through `tauri-plugin-auth-session`, takes the code from the `chat-systems://sso` hand-back only for that nonce, and the store trades it at POST `/auth/oidc/exchange` and signs in as `addInstance` does. Closing the sheet is a cancel and shows no error |
| `addValidatedInstance(config)` | Adds an already-authenticated instance (used after complete-registration) |
| `removeInstance(url)` | POST `/auth/logout`, disconnect WS, clear stored tokens, remove from store + localStorage |
| `setActiveInstance(url)` | Switch active instance |
| `updateInstanceUser(url, user)` | Replace the cached user for an instance |
| `refreshInstanceUser(url)` | Refresh the session (sharing a refresh already in flight, since refresh tokens rotate) and replace the cached user with the one it returns, or with `GET /users/me` |
| `restoreInstances()` | Re-hydrate instances; refresh the session (same-origin GET `/users/me`, cross-origin token refresh). A server that refuses it (401) is removed with its stored token; one that cannot be reached is kept with the user it had, and when its socket first connects the client refetches every query, starts the media links and reloads that user. Then reconnect WS |

---

### `usePresenceStore`
Maps `userId → 'online' \| 'away' \| 'offline'`. Updated by incoming WebSocket `presence.changed` / `presence.batch` events, which include the signed-in person's own status. *You → Set yourself away / active* (`useSetAway`, `PUT /users/me/presence`) sets it at once and puts it back if the request fails.

---

### `useUserCache`
In-memory map of `userId → UserInfo` (name, photo, profile fields). `useWorkspaceData` fills it from `knownPeople(members, formerMembers)`: the workspace members, plus everyone from `GET /former-members` who is not a member, marked `left: true` with the name and photo they had there. Every author name, DM title and avatar reads it, so a message from someone who left keeps their name; `UserHoverCard` shows *No longer in this workspace* for a `left` entry and no *Message* or *Huddle*. `workspace.members_changed` refetches both lists.

---

## React Query Hooks

All hooks accept an optional `instanceUrl` to target a specific connected instance.

### Auth (`features/instance/hooks/useAuth.ts`)
| Hook | Call | Description |
|------|------|-------------|
| `useCurrentUser()` | — | Returns the active instance's user from `useInstanceStore` (no API call) |
| `useAddInstance()` | POST `/auth/login` | Login mutation; response `{ user, expires_in, access_token, refresh_token }`; tokens persisted per origin |
| `useCompleteRegistration()` | POST `/auth/complete-registration` | Same flow as login; adds a validated instance |
| `useLogout(instanceUrl?)` | POST `/auth/logout` | Removes the instance (or all), clears query cache |

Token refresh is **not** a hook — `ApiClient` refreshes automatically on 401 / near-expiry via `POST /auth/refresh` (cookie same-origin, bearer cross-origin).

### Workspaces
| Hook | Call | Description |
|------|------|-------------|
| `useWorkspaces()` | GET `/workspaces` (all instances, parallel) | All workspaces across all instances; a server that cannot be reached is left out, and the query fails only when none answered |
| `useWorkspace(wsId)` | GET `/workspaces/{id}` | Single workspace |
| `useWorkspaceMembers(wsId, instanceUrl)` | GET `/workspaces/{id}/members` | Workspace members |
| `useFormerMembers(wsId, instanceUrl)` | GET `/workspaces/{id}/former-members` | People who left, with the name and photo they had; only feeds `useUserCache` |
| `useWorkspaceChannels(wsId, instanceUrl)` | GET `/workspaces/{id}/channels` | Channels list |
| `useDeletedWorkspaces()` | GET `/workspaces/deleted` | Soft-deleted workspaces |
| `useRestoreWorkspace()` | POST `/workspaces/{id}/restore` | Restore mutation |
| `useCreateWorkspace()` | POST `/workspaces` | Create workspace mutation |
| `useLeaveWorkspace()` | DELETE `/workspaces/{id}/members/{userId}` with your own id | *Leave workspace…* in the workspace menu; the only owner is told to make someone else an owner first, one of several can leave |
| `useCreateChannel()` | POST `/workspaces/{id}/channels` | Create channel mutation |

### Messages
| Hook | Call | Description |
|------|------|-------------|
| `useMessages(channelId)` | GET `/channels/{id}/messages?limit=50&cursor=...` | Infinite query; `select` reverses each page to newest-last |
| `useSendMessage(channelId, userId)` | POST `/channels/{id}/messages` `{ content, client_message_id }` | Optimistic insert, idempotent retry; confirmed by WS `message.new` |
| `useEditMessage()` | PATCH `/messages/{id}` | Optimistic edit, rollback on error |
| `useDeleteMessage()` | DELETE `/messages/{id}` | Soft-delete on success (`deleted_at`) |
| `useReactToMessage()` | POST `/messages/{id}/reactions` | Optimistic add reaction |
| `useRemoveReaction()` | DELETE `/messages/{id}/reactions/{emoji}` | Optimistic remove reaction |
| `usePinMessage()` | POST/DELETE `/messages/{id}/pin` | Optimistic pin/unpin; invalidates pins on settle |

### Threads
| Hook | Call | Description |
|------|------|-------------|
| `useThreadMessages(parentId)` | GET `/messages/{id}/thread` | Thread replies |
| `useSendThreadReply(parentId, chId)` | POST `/messages/{id}/thread` | Reply mutation |

### Channels (`features/channel/hooks/useChannels.ts`)
| Hook | Call | Description |
|------|------|-------------|
| `useChannelMembers(channelId)` | GET `/channels/{id}/members` | Channel members |
| `useChannelPins(channelId)` | GET `/channels/{id}/pins` | Pinned messages |
| `useUnreadChannels(wsId, instanceUrl?)` | GET `/workspaces/{id}/channels/unread` | Unread and mention counts per channel, conversations included |
| `useBrowsableChannels` / `useJoinChannel` / `useLeaveChannel` | GET `/workspaces/{id}/channels/browse`, POST `/channels/{id}/join`, DELETE `/channels/{id}/members/{userId}` | Channel browser |
| `useSetChannelMuted(wsId, instanceUrl?)` | PATCH `/channels/{id}/notifications` `{ muted }` | Mute/unmute (optimistic) |

(`useChannel` lives in this module's barrel as needed; the channel object itself is also carried in the workspace channels list.)

### Conversations (`features/messaging/hooks/useConversations.ts`)
| Hook | Call | Description |
|------|------|-------------|
| `useConversations(wsId, instanceUrl?)` | GET `/workspaces/{id}/conversations` | Direct and group conversations, newest message first, with participants and the caller's `unread_count`, which alone decides whether a conversation shows as unread |
| `useOpenConversation(wsId, instanceUrl?)` | POST `/workspaces/{id}/conversations` `{ participant_ids }` | Finds or creates one; the result's id is a channel id |
| `useMarkConversationRead(wsId, instanceUrl?)` | POST `/channels/{id}/read` | Reads the conversation up to its newest loaded message, as a channel |

Messages, threads, reactions, edits, pins, saved items and scheduled sends in a conversation
use the channel hooks above with the conversation id as `channelId`.

### Notifications (`features/notifications/hooks/useNotifications.ts`)
A notification arrives without a title. `notificationText(t, kind, data, body)` writes the
title and body from `notifications:activity` (and `messages:scheduled.reasons` for a scheduled
message that was not sent): the Activity row from its `notification_type` and `data`, the
desktop banner from the frame's `kind` and `data`, so both follow the app's language and change
with it. A string the language does not have yet reads in English.

| Hook | Call | Description |
|------|------|-------------|
| `useNotifications(wsId)` | GET `/workspaces/{id}/notifications?limit=50` | Notifications list (normalized) |
| `useUnreadNotificationCount(wsId)` | GET `/workspaces/{id}/notifications/unread-count` | Unread count |
| `useWorkspaceUnreadCounts(workspaces)` | GET `/workspaces/{id}/notifications/unread-count` (parallel) | Per-workspace counts for the sidebar |
| `useMarkNotificationsRead(wsId)` | POST `/notifications/read` `{ notification_ids }` | Mark specific read (optimistic) |
| `useMarkChannelNotificationsRead(wsId)` | POST `/workspaces/{id}/channels/{channelId}/notifications/read` | Mark a channel's notifications read |
| `useMarkAllNotificationsRead(wsId)` | POST `/workspaces/{id}/notifications/read-all` | Mark all read |
| `useDndStatus()` / `useSetDnd()` | GET/PATCH `/workspaces/{id}/notifications/dnd` (current workspace) | `{ dnd_until, schedule_paused_until }`; setting `null` resumes, including during a scheduled pause |
| `useNotifyDefault(wsId)` / `useSetNotifyDefault(wsId)` | GET/PUT `/workspaces/{id}/notify-default` | The caller's default level (optimistic); a change refetches channels and conversations |
| `useSetNotifyLevel(wsId)` | PUT `/channels/{id}/notify-level` `{ level }` | One channel's or DM's level; the answer is merged into the channels and conversations caches |
| `useNotificationSchedule()` / `useSetNotificationSchedule()` | GET/PUT `/workspaces/{id}/notifications/schedule` (current workspace) | The caller's schedule (optimistic); a change refetches the DND status |
| `useNotificationKeywords(wsId)` / `useSetNotificationKeywords(wsId)` | GET/PUT `/workspaces/{id}/notification-keywords` | The caller's keywords; a change is optimistic and rolls back on error |

### Huddles (`features/huddle/hooks/useHuddle.ts`)
`useActiveHuddles(wsId, instanceUrl?)` backfills currently-active huddles for the workspace.
`useCallsEnabled(instanceUrl)` (`hooks/useCallsEnabled.ts`) is true only once that server's
`/instance/info` says `calls_enabled`. The channel header's `HuddleBar`, the DM header's
`HuddleStartButton`, the profile card's huddle button and *Join* on a `huddle_started` message ask
it, so a server without LiveKit shows none of them and nothing flashes while the answer is on
its way. A ring is not gated: the server sends none while calls are off. A huddle that could not
be started shows a toast.
`useHuddleThread(huddleId, instanceUrl?, enabled)` reads `GET /huddles/{id}/thread` once per
huddle: the `huddle_started` message and whether the reader can see its channel. The window
enables it once the join has gone out, and it retries with backoff, since an invitee from
outside the channel is refused until the worker has recorded the join.

The huddle's thread opens from the *Thread* button of `HuddleControlBar`, beside the stage (in
place of it on a phone), for a huddle in the open workspace. It is the ordinary `ThreadPanel` with
`variant="huddle"`. With `inChannel={false}`, for an invitee from outside the channel, the panel
asks nothing of the channel (no preview, no channel members), has no *Also send to* box, no slash
commands, scheduling, polls, server drafts or pinning, and says the thread is theirs only while
they are in the huddle. While the panel is closed the button counts unread replies from the
thread's cached `ThreadState` (`useKnownThreadState`, which never fetches, since fetching it marks
the thread read). `HuddleSystemMessage` takes the message itself: once `metadata.ended_at` is set
it says how long the huddle lasted and who was in it, or *Nobody joined* when
`metadata.participant_ids` is an empty list, and it links the replies like any message.

The media of a huddle goes through LiveKit. `SfuTransport` (`features/huddle/lib`) joins the
huddle's room with a token from `POST /huddles/{id}/sfu-token`, through the ICE servers from
`GET /ice-servers`, publishes the microphone, camera and screen tracks and hands the others'
tracks to the store. `openSfu` imports it only when a huddle is joined, so `livekit-client`
stays out of the main bundle. Who is speaking comes from LiveKit. Who is in the huddle, mute,
camera and screen share state, raised hands, reactions and drawing go over the gateway.

`HuddleController` takes these steps to join, whether the person started the huddle, answered a
ring or pressed *Join*:

1. `GET /ice-servers`, then the microphone. A failure of either leaves the huddle with a toast.
   Nobody has heard of the person yet, so there is no `huddle.leave` to send: see *A huddle the
   person started and could not get into* below.
2. Send `huddle.join`, then the person's own mute, camera, screen share and hand, off included,
   so nobody keeps what another window of theirs last said. Someone who joins later is sent
   only what is on.
3. `openSfu`: the token, the import and the connection.
4. Apply the mute, publish the microphone and set `useHuddleStore.connected`. Until then the
   window says *Connecting…* and the camera and share buttons are disabled. A camera, screen
   or microphone that the browser grants after its huddle has ended is stopped and goes into
   no later one.

`huddle.join` goes before LiveKit on purpose: a huddle ends when its last member leaves, so a
person who cannot reach LiveKit sends `huddle.leave` on the way out and does not leave an empty
huddle open.

**A huddle the person started and could not get into.** The three places that start a huddle
(`HuddleBar`, `HuddleStartButton` and the profile card) set `ActiveHuddle.startedHere`; answering
a ring or pressing *Join* does not. When such a huddle is left before `huddle.join` went out,
because the ICE servers or the microphone failed, or the person pressed *Leave* while the
browser was still asking for the microphone, the controller calls
`POST /workspaces/{ws}/huddles/{id}/cancel`, which ends the huddle if nobody is in it, so the
other person's ring stops and the channel's banner goes at once. It does not cancel a huddle
that `huddle.ended` already closed, one somebody else started, or one it got into: there
`huddle.leave` does the same. A cancel that fails is logged and nothing is shown, and a tab
that is closed sends none; the worker ends a huddle nobody joined two minutes after it was
started.

A token that is refused or a LiveKit that cannot be reached takes the person out with a toast,
and so does `huddle.full`, which names the limit; a connection still opening is closed when it
arrives. `livekit-client` retries a dropped connection by itself. When it gives up, the person is
told and is out of the huddle, and has to join again; the app does not reconnect for them. The
same person joining from a second window or device ends the huddle in the first, which says so.
A huddle that could not be started shows a toast. After a 404 the client reads `/instance/info`
again first: if that says calls are off, the toast says so and the call buttons go away; a 404
for anything else, such as a channel that is gone, gets the ordinary toast.
A reconnect of the gateway socket sends `huddle.join` again and re-announces the local state,
and does not touch the LiveKit connection. `WebSocketClient` keeps the `connection_id` from
each socket's `hello`, and every `huddle.join` and `huddle.leave` (`joinHuddle` and `leaveHuddle`)
carries the one of the socket before the current one as `replaces_connection_id`
(`replacedConnectionId()`). The old socket may have died without
the gateway noticing, after a network change for example, and the gateway would count it for up
to two minutes; named like this it stops counting at once, so leaving right after a reconnect
takes the person out. The gateway keeps the person in the huddle for 15
seconds after their socket closed, so when they are back in that time the others get only
`huddle.member_joined`: a join for somebody who is still in the huddle, as for their second
window, asks LiveKit for nothing, so sound that is playing is not restarted, and each of them
answers with what they have on. When the person is back later than that, the others got
`huddle.member_left` first: they dropped the streams they held and, on the join, ask their own
LiveKit connection for that person's tracks again (`SfuTransport.announceTracks`), because
LiveKit, which was never interrupted, sends no new track event. The person's own raised hand
stays up through the reconnect.

**A leave the gateway may not have got.** A person can leave while the gateway socket is down:
they press *Leave* during an outage, or `livekit-client` gives up on a network that changed and
the controller takes them out. `send` drops a frame when the socket is not open, and a socket
that still looks open to the browser may already be dead, so either way the frame goes nowhere
and the gateway keeps the person in the huddle through the dead socket. `leaveHuddle` therefore
keeps each leave as in doubt until the socket it went out on delivers a frame, which shows that
the socket was alive after the leave was written to it. To find out soon, it sends the `ping`
that waking up sends: a socket that looks open and answers nothing within 2 seconds is replaced.
When a socket opens while a leave is in doubt, the leave is sent on it, before the reconnect
listeners run, and names the socket that one replaces: the gateway takes the dead socket out
and the person with it. A leave that had arrived after all changes nothing when it is sent
again. `joinHuddle` forgets the leave of the huddle it joins, so a person who went back into the
huddle before the socket was back is not taken out of it, and `disconnect()` forgets them all.
A leave older than 135 seconds (`DEAD_SOCKET_HOLDS_PERSON_MS`: the gateway's 30-second
heartbeat, its 90-second pong timeout and the 15 seconds it holds a leave) is dropped, because
by then the gateway has closed the dead socket and taken the person out by itself. An app or a
tab that is closed before it has a socket again sends nothing: that person stays listed until
the gateway closes the dead socket and the 15 seconds after it have passed.

`huddle.ended` for the huddle the person is in takes them out with *This huddle has ended.*
and sends no `huddle.leave`. The gateway sends it in answer to a `huddle.join` for a huddle
that is over, which is what a person gets who comes back after everybody, themselves
included, was taken out. `huddle.ended` for a huddle that is ringing removes its ring
(`IncomingCallRing`), so a call the caller gave up on stops ringing. `huddle.ended` is sent live
and is not replayed, so a client that was offline for it would ring for good: a ring also takes
itself down after `RING_GIVES_UP_AFTER_MS`, one minute, which is also how old a ring may be
before the worker drops it instead of announcing it (`RING_MAX_AGE`). That neither declines nor
ends the huddle: a channel's huddle can still be joined from its banner, and a DM's cannot,
as after *Decline*.

A locked phone keeps the huddle. In the Android app `useHuddleInBackground` (in
`HuddleController`) starts the app's `huddle` plugin while the microphone is open: a foreground
service of the microphone type, shown as an ongoing *In a huddle* notification, without which
Android stops the microphone once the screen locks. The iOS app has the `audio` background mode
for the same. The Android web view still freezes a page hidden for about five minutes with
nothing playing, and a frozen page cannot reconnect when its sign-in token runs out, so a locked
Android phone can drop out of a silent huddle. If the connection to LiveKit goes too, the person
has to join again. Where the screen cannot be shared (`lib/media.canShareScreen`: no
`getDisplayMedia`, as in the Android web view) the control bar has no *Share screen*. On a
narrow screen the bar wraps onto a second row instead of pushing its ends out of reach.

**Drawing on a shared screen.** A remote screen tile has a pen (`data-qa="huddle-pen"`) while its
sharer lets people draw. With the pen up, `DrawLayer`, a canvas over the tile's video, turns the
pointer into strokes:
- `lib/drawing.ts` maps between the tile and the video. `contentRect` finds where an
  `object-contain` video sits inside its tile, letterbox included, and `toVideo` / `toBox` convert
  a point to 0–1 on each axis of the video and back. A stroke therefore lands on the same spot at
  every tile size.
- `StrokeBatcher` sends `huddle.draw` every 50 ms, or at once at 64 points, and ends a stroke with
  `done: true`.
- `drawBoard` keeps every sharer's strokes outside React. Echoes of your own frames are ignored,
  because your strokes go on the board as you draw them. A stroke starts to fade three seconds
  after it ends, or ten seconds after its last point if its end never came. It is gone half a
  second later.
- Each stroke is in the drawer's avatar colour (`strokeColorFor`, from `avatarIndexFor`), with
  their name at its start.
- Esc or the pen button puts the pen down. So does the sharer turning drawing off or stopping the
  share.

The sharer's own screen tile shows the strokes too, and the control bar's pencil
(`data-qa="huddle-drawing-toggle"`, shown only while sharing) sends `huddle.drawing`.
`announceLocalState` re-sends that switch when it is off, so a late joiner gets no pen. In the
desktop app a whole-screen share (`displaySurface: "monitor"`) also opens the shell's drawing
overlay over that display. `lib/drawOverlay.ts` hands it each stroke of the sharer's board
(`window.chatSystemsDesktop.openDrawOverlay` / `drawOnOverlay` / `closeDrawOverlay`).

---

## Infrastructure (`src/lib/`)

### `api.ts` — `ApiClient`
An `openapi-fetch` client typed by `src/api/schema.d.ts`. All requests include
`credentials: 'include'`. Cross-origin/desktop clients additionally set
`Authorization: Bearer <access>` from the in-memory token; same-origin relies on the cookie.
- Same-origin: routes through `/api/v1` (Vite proxy)
- Cross-origin: routes to `{instanceUrl}/api/v1`
- The version is `API_VERSION` in `lib/apiVersion.ts`; the API base, the socket path, the SSO
  start and the two hand-built `fetch`es read it from there
- `typed((c) => c.GET('/channels/{ch_id}/messages', { params }))` — the only way to call a JSON route; paths, params, bodies and responses come from the schema
- `upload<T>(path, formData)` — the one multipart path (files, avatars, Slack archives)
- Regenerate with `npm run api:types` after `cargo run --bin chat-openapi > src/api/openapi.json`
- On 401: single-flight refresh once, then retry via `POST /auth/refresh`; if the server refuses the refresh (401), fires `onSessionExpired`, and any other failure is thrown as the request's error
- `onTokensChanged` lets the store persist rotated tokens (cross-origin, through `lib/sessionVault.ts`)
- Singleton `api` for default instance; `instanceManager.get(url).api` for others

### `ws.ts` — `WebSocketClient`
Reconnecting WebSocket wrapper. Reconnect uses exponential backoff with jitter (base 1s, factor 2,
cap 30s).
- `connect()` — resolves a valid token via `getToken()` and opens the socket with `['bearer', token]` as the subprotocol (no subprotocol if no token, falling back to the cookie)
- On (re)open it replays state: `subscribe` for the last workspace and `channel.join` for every joined channel, and `activity` when the person is active (a new socket starts idle)
- `lib/activity.ts` decides active: the page is visible and has had input (pointer, key, wheel, touch) in the last two minutes; hiding the tab or leaving the page (`pagehide`) is idle at once. Every client reports each change as `{ type: 'activity', active }`, and the server holds push only while a session is active
- `send(event)` — sends JSON (only when the socket is OPEN)
- `subscribe(wsId)`, `joinChannel(chId)`, `leaveChannel(chId)` — send `subscribe` / `channel.join` / `channel.leave` and remember the desired state for replay
- `addReconnectListener(fn)` — fires after a *reconnect* (used to wire `backfillAfterReconnect`)
- Waking up does not wait for the backoff: `online`, and the tab becoming visible, reconnect at once when the socket is closed. A socket that still looks open is sent a `ping`; if nothing arrives within two seconds (a laptop's half-open socket after sleep) it is replaced. `disconnect()` and a revoked session stop all of this
- `lib/realtimeBackfill.ts` holds no list of its own: whoever handles a frame calls `recoverWith({ openViews, keptByFrames, readOnlyInUse })` next to its handlers (`listSync.ts`, `membershipSync.ts`, `appSync.ts`, `wsQuerySync.ts`) and names the queries those frames maintain. A feature with new live frames registers its own there. After every reconnect `backfillAfterReconnect` refetches the open views (messages, Activity, conversations, active huddles) and leaves counters to the replayed events, since a refetched unread count already includes a message the replay then bumps again. A count fetched while the replay was on its way (coming back to a workspace refetches it) has the message as well, so when `sync.complete` reports `replayed > 0`, `recountAfterReplay` (`lib/readState.ts`) refetches the unread counts and the conversations once the replay is in and hydrates the store from them. On `sync.refetch_required`, `refetchAfterGap` also invalidates the other queries live frames maintain: threads and their state, followed threads, every `['channels', …]` key (pins, unread counts, members), `unreads`, the sidebar, *Later*, every `['workspaces', …]` key (the workspaces with their channels and members), lists, custom emoji, apps and their Home, and *Sent*. It does not cover what live frames keep outside those queries: open app views (`stores/appViews`) and the instance role. Thread state is only marked stale while the window is not in use, because refetching it marks the open thread read. `recountAfterReplay` runs here too: the effect that hydrates the store from the unread counts sees nothing when the server's answer equals the cached one, though the channel was read in between
- Positions are kept per workspace, and every frame says which stream it came from (`stream_id`, `stream_workspace_id`), so an event from one workspace never moves another's position. Live frames that arrive during a replay are held and applied in order once it ends
- `sync.refetch_required` comes from the server when it cannot replay, or from `ws.ts` itself when a frame it has never seen arrives behind its position (two events overtook each other, or a live frame came before the replay). Such a frame is not applied; the client reports the gap once the replay is in, 1 to 5 seconds later (after 10 seconds if the replay never ends), at most once in 30 seconds per server. A second frame of the event just applied, with another type, is applied. A frame seen before is never applied again, whether the replay or the live stream repeats it. If a held live frame was applied before the replay and an older event the client had not seen comes ahead of it, the screen may be left on an older state, so this counts as a gap too. The client remembers the last 2,000 frames
- `on(type, handler)` — subscribe to event type (returns unsub fn)
- All received events are forwarded to `globalEventBus` with the client's instance URL, which a handler gets as its second argument
- Singleton `wsClient` for default; `instanceManager.get(url).ws` for others

Message types the client **sends**: `subscribe`, `channel.join`, `channel.leave`, `typing.start`, `typing.stop`, `activity`.

### New versions — `lib/appVersion.ts`, `lib/chunkReload.ts`
A build writes `version.json` (`{ version }`, from `APP_VERSION` or the build time) and
compiles the same id in as `import.meta.env.VITE_BUILD_ID`. nginx serves `index.html` and
`version.json` with `Cache-Control: no-cache`; the hashed assets stay immutable.
- `watchForNewBuild(running, onNew)` fetches `/version.json` when the tab comes back, when the network does, and every ten minutes; a different version shows `NewVersionBanner` (*A new version is available*, *Reload*) at the top of every signed-in page: `SignedInLayout` in `App` wraps the workspace page, *Instance admin* and the app-connect callback, so the banner and its watch outlive moving between them. A dev build (`dev`) does not watch
- `reloadWhenChunksAreGone()` (in `main.tsx`) reloads once on `vite:preloadError`, the error a lazy page or the emoji picker raises when its chunk is gone; a second failure within a minute is left to surface instead of looping, and so is one where `sessionStorage` cannot remember the reload
- The release image copies the previous release's chunks in beside its own (`PREVIOUS_IMAGE` build argument, the list in `release-assets.txt`), so a tab opened before a deploy keeps loading for one release

### `instances.ts` — `InstanceManager`
Registry of `{ api: ApiClient, ws: WebSocketClient }` per instance URL.
- `get(url)` — get or create client pair
- `remove(url)` — disconnect WS + remove from registry
- Used by all hooks/stores that need instance-aware requests

### Links into the app — `lib/appLinks.ts`, `features/instance/AppLinks`
`AppLinks`, mounted once inside the router, takes a plain left click on any `<a>` whose link is
a page under `/app` on a server the client is signed in to (`placeOf`), switches to that server
and navigates there instead of opening a tab or the browser, as Slack does with a message link.
A click with a modifier key, a `download` link, a click a handler already took, and any other
page of a server (an invite, a file) are left to the browser. In the phone app it also follows
`chat-systems://open?url=<link>` (`linkInside`), the one that started the app (`getCurrent`) and
those that arrive while it runs (`onOpenUrl`): a link on a signed-in server opens there, any
other opens *Add a server* with that server filled in.

### `globalEventBus.ts` — `GlobalEventBus`
Typed pub/sub bus over the `ServerFrame` union generated into `src/api/serverFrames.ts`
(`cargo run --bin chat-ts-events`; `lib/serverEvents.ts` re-exports it). All WebSocket clients
from all instances publish here.
- `on(type, handler)` — subscribe, narrowed to the event variant (returns unsub fn)
- `emit(event)` — broadcast

Event types include: `workspace.created/updated/deleted/restored/joined/members_changed`,
`channel.created/updated/member_added/member_removed`, `message.new/updated/deleted/pinned`,
`reaction.added/removed`, `conversation.created`, `notification`,
`presence.changed`, `presence.batch`, `typing.indicator`, and the `huddle.*` in-call and lifecycle
events.

### `wsQuerySync.ts` — `useWebSocketQuerySync()`
Called once in `App.tsx`. Listens on `globalEventBus` and updates React Query cache. (Presence,
typing, and `notification` events are handled separately — by `usePresenceStore`,
`TypingIndicator`, and `NotificationStream`/DM handlers respectively — not here.)

| Event | Cache action |
|-------|-------------|
| `message.new` | Upsert into message list (confirm optimistic / append); if thread reply, append to thread cache + increment `reply_count` on parent; for a channel, mark unread unless current/muted; for a conversation, reorder the conversation list and mark it unread if incoming and not open; sound and desktop notifications come from the `notification` frame instead |
| `message.updated` | Patch the cached message (content, `updated_at`, `metadata` — a poll's counts) in the channel list and in the thread it belongs to |
| `message.deleted` | Soft-delete: set `deleted_at` on cached message |
| `message.pinned` | Invalidate pins query + patch `is_pinned` on cached message |
| `reaction.added` / `reaction.removed` | Patch reactions array on cached message |
| `channel.created` | Invalidate workspace channels list |
| `channel.updated` | `applyChannel` with the channel it carries: the open channel and its query take it, the channel list and *Browse channels* refetch |
| `channel.member_added` / `channel.member_removed` | Invalidate channel members query |
| `workspace.members_changed` | Someone joined or left: invalidate that workspace's members and every cached channel member list (`membershipSync.ts`) |
| `workspace.created` / `workspace.restored` | Invalidate workspaces list |
| `workspace.joined` | This user was added to a workspace, sent to them wherever they are: invalidate the workspaces list, so other tabs and the desktop rail show it |
| `user.instance_role_changed` | An admin changed this user's instance role: `refreshInstanceUser` for that instance (`instanceRoleSync.ts`), so *Create workspace* and the admin entry appear or go without a reload |
| `workspace.deleted` | Invalidate workspaces + deleted list; unless workspace/instance admin, `forgetWorkspace` it |
| `workspace.access_revoked` | `forgetWorkspace`: drop it from the cached lists, forget its channels and members, clear it from the store. Routing then sees the url's workspace is gone and moves on; nothing here touches the url, which belongs to the router |
| `channel.access_revoked` | Drop the channel from the workspace's cached list and forget its messages and members; routing finds the url's channel unlisted, previews it, and falls back to the workspace |
| `workspace.emoji_changed` | Invalidate that workspace's custom emoji, so `:name:` renders and the picker offers it without a reload |
| `workspace.updated` | Invalidate single workspace + workspaces list |
| `conversation.created` | Invalidate the conversation list and join the new channel on the socket |
| `huddle.started` / `huddle.ended` | Set/clear the channel's active-huddle entry in `useWorkspaceStore` |
| `huddle.draw` / `huddle.drawing` | Put another person's stroke on the sharer's `drawBoard`; take the pen away when the sharer turns drawing off |
| `list.upserted` / `list.deleted` | Patch or refetch the list, refetch the lists menus (`features/lists/listSync.ts`) |
| `list.columns_changed` | Replace the columns; refetch the items when `items_rewritten` |
| `list.views_changed` | Replace the views |
| `views.changed` | Replace the person's stack of app modals for that workspace (`useAppViewsStore`) |
| `views.home_changed` | Put the app's new Home for this person in its query (`appSync.ts`) |
| `workspace.apps_changed` | An app changed, was turned on or off, or was removed: invalidate the workspace's apps, every Home and every channel's message shortcuts (`appSync.ts`), so tabs and shortcuts come and go without a reload |
| `list.item_upserted` / `list.item_deleted` | Place the row by rank, or drop it |
| `list.comment_upserted` / `list.comment_deleted` | Place or drop the comment in an open item's thread |

---

## Event Flow: Sending a Message

```
1. User types → MessageInput.onTyping()
   → wsClient.send({ type: 'typing.start', channel_id })

2. User hits Enter → WorkspacePage.handleSend()
   → useSendMessage.mutate({ content, id })
     → optimistic: add pending message to React Query cache
     → POST /channels/{id}/messages { content, id }

3. API persists to DB → publishes to Redis

4. chat-realtime receives from Redis → pushes WS event

5. WebSocketClient receives { type: 'message.new', message }
   → globalEventBus.emit(event)

6. wsQuerySync hears 'message.new' → confirms optimistic message in React Query cache (sets pending: false)

7. MessageList re-renders with confirmed message (pending flag removed)
```

---

## State Ownership Summary

| State | Tool | Populated by |
|-------|------|-------------|
| Current workspace / channel | Zustand | User click |
| Messages list | React Query | API + WS events |
| Unread / mention markers | Zustand | WS `channel.read_state` and `notification` (`kind: mention`) events |
| User presence | Zustand | WS presence events |
| Workspace list | React Query | API + WS workspace events |
| Workspace members | React Query | API + WS member events |
| Channel members | React Query | API + WS channel events |
| Pinned messages | React Query | API + WS pin events |
| Thread messages | React Query | API |
| Conversations | React Query | API + WS `conversation.created`; their messages are the message list keyed by the conversation id |
| Instance config (url + wsUrl? + user) | Zustand + localStorage (`chat_instances`) | Login response `{ user }` |
| Auth tokens | Access in memory (`ApiClient`); refresh in cookie (same-origin) / `chat_tokens` localStorage (cross-origin) / Keychain or Keystore (phone app) | `/auth/login`, `/auth/refresh` |
| Current user | Zustand (from instance) | Login response |
| User display cache | Zustand | Populated from members list |
