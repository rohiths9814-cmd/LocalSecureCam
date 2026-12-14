// Alerts from the Pi, delivered through Firebase Cloud Messaging.
//
// The Pi sends a small data message; this file turns it into a phone
// notification with the picture. When the phone can reach the Pi (home
// Wi-Fi), it shows the full picture; otherwise the small preview that came
// inside the message.
//
// Firebase only works in a build that has android/app/google-services.json.
// Without it, everything here quietly does nothing and the app works as before.

import 'dart:async';
import 'dart:convert';
import 'dart:ui' show Color;

import 'package:firebase_core/firebase_core.dart';
import 'package:firebase_messaging/firebase_messaging.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter_local_notifications/flutter_local_notifications.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'api.dart';

const _channel = AndroidNotificationChannel(
  'lsc_alerts',
  'Camera alerts',
  description: 'People seen at night, cameras offline, drive problems',
  importance: Importance.high,
);

final _notes = FlutterLocalNotificationsPlugin();

/// Runs in the background when a message arrives while the app is closed.
@pragma('vm:entry-point')
Future<void> firebaseBackgroundHandler(RemoteMessage message) async {
  await Firebase.initializeApp();
  await _initNotes();
  await showAlert(message.data);
}

Future<void> _initNotes() async {
  await _notes.initialize(
    settings: const InitializationSettings(
      android: AndroidInitializationSettings('@drawable/ic_stat_alert'),
    ),
    onDidReceiveNotificationResponse: (r) => Push.opened.value++,
  );
  await _notes
      .resolvePlatformSpecificImplementation<
          AndroidFlutterLocalNotificationsPlugin>()
      ?.createNotificationChannel(_channel);
}

/// Shows one alert from the Pi as a phone notification.
Future<void> showAlert(Map<String, dynamic> data) async {
  final title = (data['title'] as String?) ?? 'LocalSecureCam';
  final body = (data['body'] as String?) ?? '';
  final camera = data['camera'] as String?;
  final date = data['date'] as String?;
  final picture = data['picture'] as String?;

  Uint8List? image;
  if (camera != null && date != null && picture != null) {
    final full = await Api.fetchPersonPicture(camera, date, picture);
    if (full != null) image = Uint8List.fromList(full);
  }
  final preview = data['preview'] as String?;
  if (image == null && preview != null) {
    try {
      image = base64Decode(preview);
    } catch (_) {}
  }

  final urgent = data['urgent'] != 'false';
  final android = AndroidNotificationDetails(
    _channel.id,
    _channel.name,
    channelDescription: _channel.description,
    icon: '@drawable/ic_stat_alert',
    importance: urgent ? Importance.high : Importance.low,
    priority: urgent ? Priority.high : Priority.low,
    color: const Color(0xFF3D5AFE),
    largeIcon: image == null ? null : ByteArrayAndroidBitmap(image),
    styleInformation: image == null
        ? BigTextStyleInformation(body)
        : BigPictureStyleInformation(
            ByteArrayAndroidBitmap(image),
            contentTitle: title,
            summaryText: body,
            hideExpandedLargeIcon: true,
          ),
  );
  // One notification per sighting; others replace by title.
  final id = (picture != null ? '$camera/$date/$picture' : title).hashCode &
      0x7fffffff;
  await _notes.show(
    id: id,
    title: title,
    body: body,
    notificationDetails: NotificationDetails(android: android),
    payload: 'alerts',
  );
}

class Push {
  static bool _ready = false;
  static StreamSubscription<String>? _refresh;

  /// Goes up each time an alert notification is tapped, so the home screen
  /// can open the Alerts tab.
  static final opened = ValueNotifier<int>(0);

  /// True when this build has Firebase (google-services.json was present).
  static bool get available => _ready;

  /// Call once at start-up.
  static Future<void> init() async {
    try {
      await Firebase.initializeApp();
    } catch (e) {
      debugPrint('No Firebase in this build, so no app alerts: $e');
      return;
    }
    _ready = true;
    FirebaseMessaging.onBackgroundMessage(firebaseBackgroundHandler);
    await _initNotes();
    FirebaseMessaging.onMessage.listen((m) => showAlert(m.data));
    final launch = await _notes.getNotificationAppLaunchDetails();
    if (launch?.didNotificationLaunchApp ?? false) opened.value++;
  }

  /// Asks for permission and tells the Pi where to send alerts. Returns a
  /// short message if something stops it, or null when alerts are on.
  static Future<String?> enableFor(Api api) async {
    if (!_ready) return 'This copy of the app was built without Firebase.';
    final fm = FirebaseMessaging.instance;
    final perm = await fm.requestPermission();
    if (perm.authorizationStatus == AuthorizationStatus.denied) {
      return 'Notifications are off for this app in the phone settings.';
    }
    // The newer register()/onRegistered gives an installation ID meant for a
    // different send method; the Pi sends to the classic token, which
    // getToken still returns.
    // ignore: deprecated_member_use
    final token = await fm.getToken();
    if (token == null) return 'Firebase gave no phone token.';
    await api.registerPush(token);
    final prefs = await SharedPreferences.getInstance();
    await prefs.setString('pushToken', token);
    await _refresh?.cancel();
    // ignore: deprecated_member_use
    _refresh = fm.onTokenRefresh.listen((t) async {
      try {
        await api.registerPush(t);
        await prefs.setString('pushToken', t);
      } catch (_) {}
    });
    return null;
  }

  /// Stops alerts to this phone (on sign-out).
  static Future<void> disableFor(Api api) async {
    await _refresh?.cancel();
    _refresh = null;
    final prefs = await SharedPreferences.getInstance();
    final token = prefs.getString('pushToken');
    if (token == null) return;
    try {
      await api.unregisterPush(token);
    } catch (_) {}
    await prefs.remove('pushToken');
  }
}
