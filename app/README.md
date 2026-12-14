# LocalSecureCam phone app

A small Flutter app for your LocalSecureCam recorder: live view, recordings with thumbnails, the health summary, starting and stopping cameras, and pausing motion alerts. It signs in with the dashboard's username and password; the password isn't stored, only the session, in the phone's secure storage.

The app talks to the recorder over your home network, so the phone needs to be on the home Wi-Fi (or on a VPN into it, such as Tailscale or WireGuard). Don't forward the recorder's port to the internet.

## Build it

You need the [Flutter SDK](https://docs.flutter.dev/get-started/install) (3.22 or newer) and, for Android, Android Studio or the Android command-line tools.

1. Generate the platform folders (this keeps `lib/` and `pubspec.yaml` as they are):

   ```
   cd app
   flutter create . --platforms android --project-name localsecurecam --org com.localsecurecam
   rm test/widget_test.dart     # the sample test made by flutter create doesn't apply here
   flutter pub get
   ```

2. Let the app reach the recorder over plain HTTP on your network. In `android/app/src/main/AndroidManifest.xml`, add above `<application`:

   ```xml
   <uses-permission android:name="android.permission.INTERNET"/>
   ```

   and add this attribute to the `<application ...>` tag:

   ```xml
   android:usesCleartextTraffic="true"
   ```

   (If you serve the dashboard over HTTPS, skip the cleartext line.)

3. Run it on a phone plugged in by USB (with USB debugging on), or build an APK to install:

   ```
   flutter run
   flutter build apk --release      # app-release.apk is in build/app/outputs/flutter-apk/
   ```

4. Open the app and enter the recorder's address, such as `192.168.31.10:8080`, with your dashboard username and password.

For an iPhone, run `flutter create . --platforms ios` instead, and add `NSAppTransportSecurity` with `NSAllowsLocalNetworking` set to true in `ios/Runner/Info.plist`. Building for iPhone needs a Mac with Xcode.

## What it uses on the recorder

`POST /api/login` to sign in, then the same `/api` routes as the dashboard with the session cookie, and the `X-CSRF-Token` header on changes. See the main README's API table.
