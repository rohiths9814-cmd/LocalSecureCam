# LocalSecureCam phone app

A small Flutter app for your LocalSecureCam recorder: live view, recordings with thumbnails, people the recorder has seen with phone alerts, the health summary, starting and stopping cameras, and pausing motion alerts. It signs in with the dashboard's username and password; the password isn't stored, only the session, in the phone's secure storage.

The app talks to the recorder over your home network, so the phone needs to be on the home Wi-Fi (or on a VPN into it, such as Tailscale or WireGuard). Don't forward the recorder's port to the internet.

The connection is encrypted. The first time you sign in, the app shows the recorder's security code; check that it's the one the Pi prints (`sudo localsecurecam security-code`). The app then trusts only that recorder. It needs a recorder that serves HTTPS, so update the Pi first.

## Build it

You need the [Flutter SDK](https://docs.flutter.dev/get-started/install) (a recent version; it was checked with 3.50) and, for Android, Android Studio or the Android command-line tools.

The Android project is already set up in `android/` (with internet access; plain HTTP is only allowed inside the phone itself, between the video player and the app).

1. Get the packages:

   ```
   cd app
   flutter pub get
   ```

2. Run it on a phone plugged in by USB (with USB debugging on), or build an APK to install:

   ```
   flutter run
   flutter build apk --release      # app-release.apk is in build/app/outputs/flutter-apk/
   ```

   The release APK is signed with Flutter's debug key, which is fine for installing on your own phone but not for the Play Store.

   For alerts on the phone, first put your Firebase `google-services.json` in `android/app/` (see *Alerts in the phone app* in the main README). Without it the app still builds and works, just without alerts.

3. Open the app and enter the recorder's address, such as `192.168.31.10:8080`, with your dashboard username and password.

For an iPhone, run `flutter create . --platforms ios` instead, and add `NSAppTransportSecurity` with `NSAllowsLocalNetworking` set to true in `ios/Runner/Info.plist` (the video player reaches the recorder through the app at 127.0.0.1). Building for iPhone needs a Mac with Xcode.

## What it uses on the recorder

`POST /api/login` to sign in, then the same `/api` routes as the dashboard with the session cookie, and the `X-CSRF-Token` header on changes. See the main README's API table.
