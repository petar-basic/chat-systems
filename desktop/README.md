# Chat Systems desktop

A Tauri 2 app for macOS and Windows that opens any Chat Systems server. It does not bundle
the web client: each server is a webview in one window, showing that server's own web app,
so the app always matches the version of the server it talks to. Why it is built this way is
in [docs/native-apps-plan.md](../docs/native-apps-plan.md).

The same project builds the phone apps for iOS and Android, which work the other way: they
carry a copy of the web client. See [Phones](#phones).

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
| `src-tauri/src/desktop/mod.rs` | The window, its webviews, the menu and the commands the app's pages call |
| `src-tauri/src/desktop/servers.rs` | Normalising an address, checking it is a Chat Systems server, and the saved list |
| `src-tauri/src/desktop/navigation.rs` | Which links stay in the app, and where downloads go |
| `src-tauri/src/desktop/bridge.js` | `window.chatSystemsDesktop`, injected into each server's page: how the page reports its workspaces, its theme and its workspace's colours, raises a notification, starts SSO or a passkey sign-in and hears the rail's and the notifications' clicks |
| `src-tauri/src/desktop/workspaces.rs` | What the app accepts from a page's report: ids, names, unread counts, and an icon only as a small PNG the page drew |
| `src-tauri/src/desktop/updates.rs` | Checking for an update, and asking to restart into it |
| `locales/` | The app's own words, one JSON file per language, read by the menus, the dialogs and the pages in `ui/`. `{{app}}` stands for the app's name, Tauri's `productName` |
| `src-tauri/src/desktop/words.rs` | Which language the app speaks: the first of the system's languages that has a file in `locales/`, else English. A word missing from that file comes in English. A new language is its file plus one line in `TABLES` |
| `src-tauri/tauri.release.conf.json` | What a release build adds: the updater, its endpoint and public key, and signed update bundles |
| `src-tauri/src/desktop/notifications.rs` | What the app accepts from a page's notification: a key it can hand back, a title and a body cut to banner length |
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
PNG. The tray, the update dialog and *Add a server* show the name you set. Keep the
`chat-systems` URL scheme: a server's SSO page opens it to hand the sign-in back to the app.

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
The [phone apps](../docs/phone-apps.md) take their API key from the same three settings and need
one with the *Admin* role, which does for both.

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

## Phones

The iOS and Android apps are targets of this project (Wave 37, CS-144). A store app that
only loads a remote page is likely to be rejected, so a phone app carries its own build of
the web client (`frontend/dist`) instead of a server's page. The client then talks to any
server across origins with tokens and no cookies, as CS-143 made it and the server do: the
app's origin is `tauri://localhost` on iOS and `http://tauri.localhost` on Android, which the
server allows through `APP_ORIGINS`.

| Path | What it is |
|---|---|
| `src-tauri/src/phone.rs` | The phone app: one window with the web client, a link that leaves it opened in the system browser, and on iOS the web view kept below the status bar |
| `src-tauri/src/phone/session.rs` | Each server's refresh token, in the iOS Keychain (the data-protection keychain, readable while the phone is unlocked) or in shared preferences encrypted with an Android Keystore key: `load_session`, `save_session` and `forget_session`, keyed by the server's URL, through `keyring-core` and its Apple and Android stores |
| `src-tauri/capabilities/phone.json` | On a phone, the app's own copy of the client may open a link in the browser, the mail app or the phone app, keep a server's session, open the sign-in sheet, hear the app's links, show a notification and hear it tapped, register for push and hear a push opened, and on Android hold a huddle in the background; it calls nothing else |
| `src-tauri/plugins/push` | `tauri-plugin-push`, the app's own: `register` makes a P-256 key for a server (in the Keychain on iOS, in shared preferences under an Android Keystore key) and returns it with the APNs token (and the PushKit VoIP token) or, on Android, the Firebase Installation ID that `FirebaseMessaging.register()` hands `onRegistered`; `forget` drops a server's key; `take_opened` and the `opened` event hand the page a tapped push or an answered ring. A push is opened on the phone: on iOS by the `PushService` Notification Service Extension, which reads the key from the shared keychain group, on Android by its `FirebaseMessagingService`. A ring shows through CallKit on iOS and a self-managed `ConnectionService` with a full-screen call notification on Android |
| `src-tauri/gen/apple/PushService` | The Notification Service Extension: opens the sealed push with the key `register` left in the keychain group `PushKeychainGroup` names, and shows its title, body, badge and thread |
| `src-tauri/plugins/huddle` | `tauri-plugin-huddle`, the app's own: on Android, `begin` starts a foreground service of the microphone type with an ongoing *In a huddle* notification and `end` stops it, so the microphone stays open with the screen locked |
| `src-tauri/tauri.ios.conf.json`, `tauri.android.conf.json` | What a phone build changes: the identifier `com.chatsystems.mobile`, the web client as the frontend, built first, and a content security policy that lets it reach any server |
| `src-tauri/Info.ios.plist` | Merged into the iOS app's `Info.plist`: why it asks for the camera and the microphone, the `audio` background mode that keeps a huddle going with the screen locked, the `voip` mode a ring arrives through, and `PushKeychainGroup`, the keychain group the app and its extension share |
| `src-tauri/gen/apple`, `src-tauri/gen/android` | The Xcode and Android Studio projects, generated by `tauri ios init` and `tauri android init` and committed with the changes below |
| `src-tauri/gen/android/.../MainActivity.kt` | Keeps the web view clear of the status bar, the navigation bar and the keyboard: Android 15 and later draw an app under them |
| `src-tauri/icons/phone.json` | What the phone icons are made from: `phone.svg`, a full square that iOS rounds itself, and for Android `phone-logo.svg` on `phone-background.svg`, with room around the logo for the launcher's mask. `npx tauri icon src-tauri/icons/phone.json` writes them into both projects (then restore `icons/`, which holds the desktop icons) |
| `src-tauri/gen/apple/LaunchScreen.storyboard`, `src-tauri/gen/android/app/src/main/res/drawable/launch_screen.xml` | What a phone shows until the page is drawn: the logo on the page's own background, light or dark. `frontend/index.html` draws the same logo in the same place, so it does not move while the app loads |

*Sign in with SSO* and *Sign in with a passkey* take the desktop app's way back, through a
sign-in sheet over the app instead of the system browser: `ASWebAuthenticationSession` on iOS
and a Custom Tab on Android, through `tauri-plugin-auth-session`. The sheet opens the same
`/auth/oidc/start?client=desktop` or `/passkey/desktop` page with a nonce and closes when the
server's `/sso/desktop` page opens `chat-systems://sso?code=…&nonce=…`. The client checks the
nonce and trades the code at `/auth/oidc/exchange` for the session. On Android that link goes
to the plugin's `AuthSessionActivity` through the manifest's `.SsoCallback` alias, which holds
the filter for the host `sso`. The deep-link plugin's build script copies its own filter into
every `<activity>…</activity>` in the manifest, so `AuthSessionActivity` is declared there
without a body, which the script skips, and the alias carries its filter.

`chat-systems://open?url=<a link to a server>` opens the app at that link: a server, a channel
or a message on a server it is signed in to, or *Add a server* with that server filled in. The
deep-link plugin registers the scheme for the host `open` (`plugins.deep-link.mobile` in
`tauri.conf.json`), so on Android neither link asks which app should open it. A link that
launches the closed app is asked for at start.

A message that notifies, while the app is open or in the background, goes through
`tauri-plugin-notification`, which asks the phone the first time. Tapping it opens the message
on iOS; on Android it only brings the app forward, because the plugin's Android side drops the
notification's data and the tap arrives without its id (tauri-apps/plugins-workspace#3550).
With the app closed a push comes through the relay (CS-145, below). The Android manifest
declares the microphone, the camera and the audio settings, which the web view asks for when a
huddle or a clip starts; the web view cannot share the screen, so a huddle there has no
*Share screen*.

A huddle keeps its microphone with the screen locked: the `audio` background mode on iOS, the
huddle plugin's foreground service on Android. The Android web view still freezes a page that
has been hidden for about five minutes with nothing playing, so in a huddle where nobody makes
a sound, the page cannot reconnect when its sign-in token runs out. The phone then drops out of
the huddle. When the screen comes on the person joins again, unless the connection to LiveKit
survived the freeze.

With the app closed, a server that has a push relay (`PUSH_RELAY_URL`, see the RUNBOOK) pushes
through it. The push is sealed for the phone with RFC 8291, the encryption of Web Push, so the
relay forwards ciphertext; the phone opens it and shows it, and a tap opens the message. A
huddle ring arrives as a VoIP push that iOS shows as a call (CallKit) and as a high-priority
data message that Android shows as a full-screen call (`ConnectionService`); *Answer* opens the
app in the huddle.

Push needs the publisher's accounts. iOS needs the `aps-environment` entitlement, which only a
paid Apple Developer team can sign: a release build carries it, and a debug build for a device
signs with `personal.entitlements`, without push, so a free Apple ID can still sign it. Android
needs a Firebase project, whose values go in `src-tauri/gen/android/own.properties`, and the
build writes them as the resources Firebase reads. Without them Firebase stays off and the app
registers nothing.

Needs, on a Mac, Xcode with an iOS simulator, the Android SDK with an NDK and JDK 17, and
Rust with the targets `aarch64-apple-ios`, `aarch64-apple-ios-sim` and
`aarch64-linux-android`. Each build builds the web client first.

```bash
npx tauri ios build --debug --target aarch64-sim
xcrun simctl install booted "src-tauri/gen/apple/build/arm64-sim/Chat Systems.app"
xcrun simctl launch booted com.chatsystems.mobile
```

```bash
npx tauri android build --debug --target aarch64 --apk
adb install -r src-tauri/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk
adb shell am start -n com.chatsystems.mobile/.MainActivity
```

On an iPhone, a free Apple ID signs the app for seven days. Set `APPLE_DEVELOPMENT_TEAM` to
the team ID Xcode shows for it and build with `--target aarch64`. The first time, run
`xcodebuild -project src-tauri/gen/apple/chat-systems-desktop.xcodeproj -scheme
chat-systems-desktop_iOS -destination id=<the phone's UDID> -allowProvisioningUpdates
DEVELOPMENT_TEAM=<team id>` once: `tauri ios build` builds for a generic device, so without it
the phone is never registered with the team.

Signed builds under your own name, id and accounts, from
[`phone-release.yml`](../.github/workflows/phone-release.yml) or by hand, are in
[docs/phone-apps.md](../docs/phone-apps.md). `App.xcconfig` gives the push extension the app's
id, name and version, which Tauri writes only into the app itself.

