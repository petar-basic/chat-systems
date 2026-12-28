# Your own phone apps

The iOS and Android apps are in this repository, and whoever runs a server builds, signs and
publishes their own. Apple and Google tie an app and its push notifications to one account, so
these are yours to create; the project publishes no app and holds no keys for you. Everything
else is done: you fork the repository, fill in the settings below and run one workflow.

You can start with one platform. A platform whose settings are missing is skipped.

| You need | For | Cost |
|---|---|---|
| A fork of this repository on GitHub | building both apps, with no Mac of your own | free |
| [Apple Developer Program](https://developer.apple.com/programs/) | iOS: signing, TestFlight, the App Store, push | $99 a year |
| [Google Play Console](https://play.google.com/console/) | Android through Play; not needed to hand out the APK yourself | $25 once |
| [Firebase](https://console.firebase.google.com/) project | Android push | free |

Your server must run 5.0.0 or later, over HTTPS. It needs no setting for the apps themselves,
only for push (step 4).

Settings go in your fork under *Settings → Secrets and variables → Actions*. **Variables** and
**secrets** are separate tabs there. Never commit a key.

## 1. Name the app

| Variable | Value |
|---|---|
| `PHONE_APP_ID` | The id of your app on both stores, such as `com.example.chat`. It can never change after the first release. Use only lowercase letters, digits and dots: iOS takes no `_` and Android takes no `-`. |
| `PHONE_APP_NAME` | The name under the icon. `Chat Systems` when unset. |

For your own icon, commit it to the fork. From one square 1024 × 1024 PNG with no
transparency:

```bash
cd desktop && npm ci
npx tauri icon path/to/icon.png
git checkout src-tauri/icons
```

The last line keeps the desktop icons; leave it out to change those too.

Two more places hold the logo shown while the app starts and on the sign-in page:

- `frontend/public/favicon.svg`, the logo inside the app and on your server's web page.
- The same picture as PNGs, for the launch screens. From `desktop/`:

  ```bash
  npx tauri icon ../frontend/public/favicon.svg -p 80 -p 160 -p 240 -p 320 -o launch
  ```

  The first three replace `LaunchLogo.png`, `LaunchLogo@2x.png` and `LaunchLogo@3x.png` in
  `src-tauri/gen/apple/Assets.xcassets/LaunchLogo.imageset`, and `320x320.png` replaces
  `src-tauri/gen/android/app/src/main/res/drawable-xxxhdpi/launch_logo.png`.

## 2. iOS

1. In [Certificates, Identifiers & Profiles](https://developer.apple.com/account/resources/identifiers/list),
   register two App IDs: your `PHONE_APP_ID` with the *Push Notifications* capability, and the
   same id followed by `.PushService`, which opens the encrypted pushes.
2. In [App Store Connect](https://appstoreconnect.apple.com/), create the app (*Apps → + → New
   App*) with your `PHONE_APP_ID`.
3. In *Users and Access → Integrations → App Store Connect API*, make a team key with the
   **Admin** role. A lesser role is refused when Apple signs the build. The `.p8` file downloads
   once.

| | Name | Value |
|---|---|---|
| Variable | `APPLE_TEAM_ID` | Team ID, on the Membership page of the developer account |
| Variable | `APPLE_API_KEY_ID` | The key's Key ID |
| Variable | `APPLE_API_ISSUER` | The Issuer ID above the list of keys |
| Secret | `APPLE_API_KEY_P8` | The whole text of the `.p8` file |

There is no certificate or profile to make: Apple signs in the cloud with that key.

## 3. Android

Make an upload key and keep the file and its password somewhere safe:

```bash
keytool -genkeypair -v -keystore upload.jks -alias upload -keyalg RSA -keysize 2048 -validity 10000
```

| | Name | Value |
|---|---|---|
| Variable | `ANDROID_KEY_ALIAS` | `upload` |
| Secret | `ANDROID_KEYSTORE` | The file in base64: `base64 < upload.jks` |
| Secret | `ANDROID_KEYSTORE_PASSWORD` | Its password |
| Secret | `ANDROID_KEY_PASSWORD` | Only if the key's password differs |

For push, add an Android app with your `PHONE_APP_ID` to a Firebase project and download its
`google-services.json`. Copy four values out of it:

| Variable | In `google-services.json` |
|---|---|
| `FIREBASE_APP_ID` | `client[].client_info.mobilesdk_app_id` |
| `FIREBASE_API_KEY` | `client[].api_key[].current_key` |
| `FIREBASE_PROJECT_ID` | `project_info.project_id` |
| `FIREBASE_SENDER_ID` | `project_info.project_number` |

Without them the app works and notifies only while it is open.

**Through Play.** Create the app in Play Console and upload the first `.aab` there by hand:
Play takes uploads from outside only after that. Then, to have the workflow send each build to
the internal track, make a service account in Google Cloud with the *Google Play Android
Developer API* on, invite its address in Play Console with permission to release to testing
tracks, and store its JSON key as the secret `PLAY_SERVICE_ACCOUNT`.

**Without Play.** Hand out the APK yourself or through your device management. Google is
bringing in [developer verification](https://developer.android.com/developer-verification) for
apps from outside Play too: since September 2026 in Brazil, Indonesia, Singapore and Thailand,
and everywhere from 2027. Register your app there so that phones keep installing it.

## 4. Push

A push goes from your server to a small relay, which you run too, and from there to Apple and
Google. The relay sees a device token and an encrypted payload, never a message.

1. For iOS, make an APNs key: *Certificates, Identifiers & Profiles → Keys → +*, with *Apple
   Push Notifications service* on. This is not the key from step 2.
2. For Android, in Firebase: *Project settings → Service accounts → Generate new private key*.
3. Put both files on the server in `relay-credentials/` next to `docker-compose.yml`, readable
   by uid 10001, which the container runs as.
4. In `.env`:

   ```
   RELAY_SECRET=<openssl rand -hex 32>
   APNS_KEY_FILE=/credentials/AuthKey_XXXXXXXXXX.p8
   APNS_KEY_ID=XXXXXXXXXX
   APNS_TEAM_ID=<your Team ID>
   APNS_TOPIC=<your PHONE_APP_ID>
   FCM_SERVICE_ACCOUNT_FILE=/credentials/firebase.json
   ```

   Leave out the lines of a platform you do not have.
5. Print a key for your server:

   ```bash
   docker compose --profile relay run --rm push-relay issue-key
   ```

6. Add it to `.env`, with the relay's address on the compose network:

   ```
   PUSH_RELAY_URL=http://push-relay:3100
   PUSH_RELAY_KEY=<the key it printed>
   ```

7. Start the relay and restart the two services that use it. Name the same `-f` files and
   profiles you normally start the server with:

   ```bash
   docker compose --profile relay up -d push-relay api worker
   ```

`docker-compose.coolify.yml` has no relay in it. There, run the backend image as a service of
its own with `SERVICE=chat-push-relay`, `PORT=3100` and the settings above, and point
`PUSH_RELAY_URL` at it. The [RUNBOOK](./RUNBOOK.md#phone-push-the-relay) has the rest: several
servers on one relay, limits, revoking a key, what to watch.

## 5. Build

GitHub turns Actions off in a new fork: open its *Actions* tab once and turn them on.

Then, in your fork: *Actions → Phone release → Run workflow*, with the version of Chat Systems the
fork is on, such as `5.0.0`. The version matters: a server refuses an app older than it
supports. It also runs by itself after each `vX.Y.Z` tag that the *Release* workflow finishes.

- **iOS** goes to TestFlight and shows up there once Apple has processed it. Apple asks about
  encryption on the first build: the app uses HTTPS, WebRTC and the standard Web Push
  encryption (RFC 8291). The answer is yours to give.
- **Android** is on the run's page as an APK and an AAB, and on Play's internal track if you set
  that up.

Listing the app in the App Store or on Play is done by hand in their consoles. Both ask for a
privacy policy, and Apple's reviewers need a demo account on a server they can reach.

To update, bring your fork up to the new release and run the workflow again.

## Building on your own machine

[desktop/README.md](../desktop/README.md#phones) lists the tools. The workflow writes these
files, which git ignores; by hand, write them yourself:

`desktop/src-tauri/gen/apple/own.xcconfig`:

```
PHONE_APP_ID = com.example.chat
PHONE_APP_NAME = Example Chat
PHONE_APP_VERSION = 5.0.0
DEVELOPMENT_TEAM = ABCDE12345
```

`desktop/src-tauri/own.conf.json`, for the iOS build:

```json
{
  "identifier": "com.example.chat",
  "productName": "Example Chat",
  "version": "5.0.0",
  "bundle": { "iOS": { "developmentTeam": "ABCDE12345", "bundleVersion": "1" } }
}
```

`desktop/src-tauri/gen/android/own.properties`:

```
applicationId=com.example.chat
appName=Example Chat
firebaseAppId=
firebaseApiKey=
firebaseProjectId=
firebaseSenderId=
```

`desktop/src-tauri/gen/android/keystore.properties`:

```
storeFile=/absolute/path/upload.jks
storePassword=
keyAlias=upload
keyPassword=
```

Then, from `desktop/`, signed in to your team in Xcode:

```bash
APP_VERSION=5.0.0 npx tauri ios build --export-method app-store-connect --config src-tauri/own.conf.json
```

```bash
APP_VERSION=5.0.0 npx tauri android build --aab --apk --config '{"version":"5.0.0"}'
```

Do not change the `identifier` of an Android build: it names the Kotlin package. The id on
the phone comes from `own.properties`. The iOS build writes your id, name and team into the
Xcode project, which git tracks; `git checkout desktop/src-tauri/gen/apple` takes them out.
