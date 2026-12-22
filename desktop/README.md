# Chat Systems desktop

A Tauri 2 app for macOS and Windows that opens any Chat Systems server. It does not bundle
the web client: each server is a webview in one window, showing that server's own web app,
so the app always matches the version of the server it talks to. Why it is built this way is
in [docs/native-apps-plan.md](../docs/native-apps-plan.md).

## Download

Every [release](https://github.com/petar-basic/chat-systems/releases/latest) carries the app:
a `.dmg` for macOS (one universal build for Apple silicon and Intel) and a `-setup.exe`
installer for Windows. Once installed, it updates itself: it checks the latest release at
start and every six hours, downloads a newer version in the background, and asks to restart.
An update is installed only when it is signed with the project's update key and the version
it announces is the version that was signed.

The project's own download is not signed with an Apple Developer ID or a Windows certificate,
so each system warns the first time you open it. [Your own build](#your-own-build) can be
signed with your accounts.

- **macOS:** open the app once and dismiss the warning, then *System Settings → Privacy &
  Security → Open Anyway*. Or clear the quarantine flag:
  `xattr -dr com.apple.quarantine "/Applications/Chat Systems.app"`.
- **Windows:** SmartScreen shows *Windows protected your PC*; choose *More info → Run anyway*.

## Layout

| Path | What it is |
|---|---|
| `ui/` | The app's own pages: the workspace rail (`rail.html`) and *Add a server* (`index.html`) |
| `src-tauri/src/lib.rs` | The window, its webviews, the menu and the commands the app's pages call |
| `src-tauri/src/servers.rs` | Normalising an address, checking it is a Chat Systems server, and the saved list |
| `src-tauri/src/navigation.rs` | Which links stay in the app, and where downloads go |
| `src-tauri/src/bridge.js` | `window.chatSystemsDesktop`, injected into each server's page: how the page reports its workspaces, its theme and its workspace's colours, raises a notification, starts SSO or a passkey sign-in and hears the rail's and the notifications' clicks |
| `src-tauri/src/workspaces.rs` | What the app accepts from a page's report: ids, names, unread counts, and an icon only as a small PNG the page drew |
| `src-tauri/src/updates.rs` | Checking for an update, and asking to restart into it |
| `locales/` | The app's own words, one JSON file per language, read by the menus, the dialogs and the pages in `ui/` |
| `src-tauri/src/words.rs` | Which language the app speaks: the first of the system's languages that has a file in `locales/`, else English. A word missing from that file comes in English. A new language is its file plus one line in `TABLES` |
| `src-tauri/tauri.release.conf.json` | What a release build adds: the updater, its endpoint and public key, and signed update bundles |
| `src-tauri/src/notifications.rs` | What the app accepts from a page's notification: a key it can hand back, a title and a body cut to banner length |
| `src-tauri/capabilities/` | Which pages may call the app: the rail and *Add a server*; a server's page gets only `report_workspaces`, `report_theme`, `report_colours`, `report_creation`, `report_other_servers`, `open_link`, `notify`, `start_sso` and `start_passkey`, granted at run time for its own origin |

## Run and build

Needs Rust 1.98 and Node 24.

```bash
npm install
npm run dev
npm run build
```

`npm run build` writes the app to `src-tauri/target/release/bundle/`. Start the built app
from Finder or with `open`: macOS asks for the camera and microphone on behalf of whatever
launched the app, and refuses at once when that is a terminal. Notifications need the built
app as well: macOS shows them only for a signed bundle, so `npm run dev` raises none. The
build is signed ad hoc (`signingIdentity: "-"`), which turns on the hardened runtime, and
`src-tauri/Entitlements.plist` gives the camera and microphone back to huddles.

A build from source does not update itself: the updater is configured only in
`tauri.release.conf.json`, which the release adds with `--config`. CI builds the app for
macOS and Windows on every PR that touches `desktop/`, and
[`desktop-release.yml`](../.github/workflows/desktop-release.yml) builds and attaches both
after each release, signing the update bundles with the `TAURI_SIGNING_PRIVATE_KEY` and
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` repository secrets.

### Your own build

You can publish the app from a fork under your own name, id, updater and signing accounts,
with no code to edit. Fill in the settings below in the fork, under *Settings → Secrets and
variables → Actions*, where **variables** and **secrets** are separate tabs. Every setting is
optional, and each part works without the others. Never commit a key.

**Name and id.**

| | Name | Value |
|---|---|---|
| Variable | `DESKTOP_APP_NAME` | The app's name. `Chat Systems` when unset. |
| Variable | `DESKTOP_APP_ID` | The app's id, such as `com.example.chat`: lowercase letters, digits, dots and hyphens, not ending in `.app`. Do not change it after the first release: the list of servers is kept under it. `com.chatsystems.desktop` when unset. |

For your own icon, commit it to the fork: `npx tauri icon path/to/icon.png`, from one square
PNG. The app's own words (*Quit Chat Systems* in the tray, the update dialog, *Add a server*)
come from `locales/` and `ui/`, and macOS's camera and microphone questions from
`src-tauri/Info.plist`. The settings do not change those. Keep the `chat-systems` URL scheme:
a server's SSO page opens it to hand the sign-in back to the app.

**Updates.** Without these a fork's app does not update itself. Make a key, and keep the file
and its password somewhere safe: installed apps take updates signed with that key only.

```bash
npx tauri signer generate -w ~/.tauri/your-app.key
```

| | Name | Value |
|---|---|---|
| Variable | `DESKTOP_UPDATER_PUBKEY` | The whole text of `your-app.key.pub` |
| Variable | `DESKTOP_UPDATER_ENDPOINT` | Only if the app should look somewhere else than your fork's latest release: the `https` address of a `latest.json`. A private repository needs it, because its releases cannot be downloaded without signing in to GitHub. |
| Secret | `TAURI_SIGNING_PRIVATE_KEY` | The whole text of `your-app.key` |
| Secret | `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | Its password |

**macOS signing.** Needs the [Apple Developer Program](https://developer.apple.com/programs/)
($99 a year). Without it the app is signed ad hoc and macOS warns on first open.

1. In [Certificates, Identifiers & Profiles](https://developer.apple.com/account/resources/certificates/list),
   make a *Developer ID Application* certificate; only the Account Holder can. Install it on a
   Mac, then export it with its private key from *Keychain Access → My Certificates* as a
   `.p12` with a password.
2. In [App Store Connect](https://appstoreconnect.apple.com/), under *Users and Access →
   Integrations → App Store Connect API*, make a team key with the *Developer* role for
   notarisation. The `.p8` file downloads once.

| | Name | Value |
|---|---|---|
| Secret | `APPLE_CERTIFICATE` | The `.p12` in base64: `base64 < certificate.p12` |
| Secret | `APPLE_CERTIFICATE_PASSWORD` | The password you exported it with |
| Variable | `APPLE_API_KEY_ID` | The API key's Key ID |
| Variable | `APPLE_API_ISSUER` | The Issuer ID above the list of keys |
| Secret | `APPLE_API_KEY_P8` | The whole text of the `.p8` file |

With the certificate and no API key, the app is signed but not notarised, and macOS still warns.

**Windows signing.** Without it SmartScreen warns on install. Azure Artifact Signing (formerly
Trusted Signing) needs an Azure subscription and an identity Microsoft has validated:

1. In the [Azure portal](https://portal.azure.com/), create an Artifact Signing account and a
   *Public Trust* certificate profile
   ([quickstart](https://learn.microsoft.com/en-us/azure/trusted-signing/quickstart)).
2. In *Microsoft Entra ID → App registrations*, register an app and give it a client secret.
3. On the signing account, under *Access control (IAM)*, give that app the *Artifact
   Signing Certificate Profile Signer* role.

| | Name | Value |
|---|---|---|
| Variable | `WINDOWS_SIGN_COMMAND` | `artifact-signing-cli -e https://weu.codesigning.azure.net -a <account> -c <profile> %1`, with your account's endpoint. Tauri puts the file in place of `%1` and splits the rest on spaces. |
| Variable | `AZURE_TENANT_ID` | *Directory (tenant) ID* of the app registration |
| Variable | `AZURE_CLIENT_ID` | Its *Application (client) ID* |
| Secret | `AZURE_CLIENT_SECRET` | The client secret's *Value* |

The workflow installs `artifact-signing-cli` for that command. Any other signing command works
too if its program is already on GitHub's Windows runner. SmartScreen may go on warning until
the certificate has built up a reputation.

**Build.** GitHub turns Actions off in a new fork: open its *Actions* tab once and turn them on.
The app is attached to a release of your fork, so the fork needs one with a tag such as
`v5.0.0`: push the tag and let the *Release* workflow make it, or create the release by hand.
Then *Desktop release* runs by itself after *Release*, or from *Actions → Desktop release → Run
workflow* with the tag. It builds the code at that tag, so commit your icon before you tag.

On your own machine, pass the name and id to the build:

```bash
npx tauri build --config '{"productName":"Example Chat","identifier":"com.example.chat"}'
```

Every server's page is loaded at start and keeps running while it is hidden
(`background_throttling` is off), so a server you are not looking at still raises
notifications and keeps its unread count on the rail and the Dock.

Sharing a whole screen in a huddle opens a see-through window over that display
(`ui/overlay.html`), and the others' strokes are drawn on it, so you see them on the real
screen as well as in the huddle window:
- The window ignores the mouse (`set_ignore_cursor_events`), so clicks go through to whatever
  is under it. Tauri does this on macOS and on Windows alike, so neither falls back to the
  huddle window alone.
- It stays on top and on every Space, and it is kept out of screen captures
  (`content_protected`), so the viewers do not get each stroke a second time inside the video.
- The display is the monitor whose size in pixels matches the shared video, or else the one the
  app's window is on.
- Only the server page that opened the window may draw on it or close it. It takes `#rrggbb`
  colours and points from 0 to 1, nothing else.
- It closes when the share ends or that page is reloaded or left.

A shared window or tab shows the strokes only in the huddle window.

Closing the window hides it and the app keeps running, so notifications still arrive; the
tray menu opens it again, turns *Open at Login* on or off, and quits. Opened at login, the
app starts with its window hidden.

The rail and the title bar follow the theme of the server in front, which its page reports
whenever it changes; until a page has reported one, and on *Add a server*, they follow the
system. When the workspace in front has a theme of its own, the page reports its colours too
(`report_colours`), and the rail and the title bar take them: the rail's background, lines,
text and badges, and the title bar in the rail's colour (on macOS a transparent title bar over
the window's background, on Windows 11 the caption colour). The app takes `#rrggbb` colours
and nothing else, and goes back to the colour mode when the page reports none.

The rail lists workspaces, not servers: every workspace you are in on every server, with
the server's name in its tooltip. A server shows as a tile of its own only while it has no
workspace on the rail, such as before you sign in. A workspace with an icon shows it on the
theme's surface; one without shows its initials on a colour of its own. *+* at the bottom creates a workspace on
one of your servers or adds a server. ⌘1 to ⌘9 (Ctrl on Windows) open the first nine entries on
the rail, which the *Workspaces* menu lists too.

Right-clicking the rail hides a workspace from it, shows the hidden ones again, leaves a
workspace, creates a workspace on that server, or removes the server after asking. A hidden workspace stays hidden in `servers.json`;
it no longer counts toward the Dock badge or raises notifications, and you stay a member of it.
*Leave Workspace…* opens the workspace and asks there, in the page, which knows whether you are
allowed to leave and is the one signed in to do it.

*Sign in with SSO* opens the system browser, since providers such as Google refuse to sign in
inside an embedded web view. The app starts the sign-in with a random nonce; the server's
callback hands the browser a code that lives a minute, and its `/sso/desktop` page opens
`chat-systems://sso?code=…&nonce=…`. The app accepts that link only for a nonce it issued in
the last ten minutes, once, and loads `/sso/complete` in that server's window, which trades the
code for the session cookies there.

*Sign in with a passkey* takes the same way back. A webview is not trusted with an arbitrary
server's passkeys, so the app opens `/passkey/desktop?nonce=…` in the system browser; that page
runs the passkey, gets the same one-minute code from the server and hands it to the app through
`/sso/desktop`.

The servers you add are kept in `servers.json` in the app's config directory
(`~/Library/Application Support/com.chatsystems.desktop` on macOS, or under your own id).
