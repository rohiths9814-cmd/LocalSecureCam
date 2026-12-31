// Talks to the LocalSecureCam server's JSON API with the same session
// cookie and CSRF token the web dashboard uses.

import 'dart:convert';
import 'dart:io';

import 'package:flutter/widgets.dart' show ImageProvider, NetworkImage;
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:http/http.dart' as http;
import 'package:shared_preferences/shared_preferences.dart';

import 'trust.dart';
import 'video_proxy.dart';

class ApiException implements Exception {
  ApiException(this.status, this.message);
  final int status;
  final String message;
  @override
  String toString() => message;
}

class Camera {
  Camera.fromJson(Map<String, dynamic> j)
      : id = j['id'] as String,
        name = j['name'] as String,
        status = j['status'] as String,
        enabled = j['enabled'] as bool,
        live = j['live'] as bool,
        lastMotion = j['lastMotion'] as String?,
        schedule = j['schedule'] as String?,
        audio = (j['audio'] as bool?) ?? false,
        zones = ((j['zones'] as List?) ?? const [])
            .map((z) => Zone.fromJson(z as Map<String, dynamic>))
            .toList();
  final String id;
  final String name;
  final String status;
  final bool enabled;
  final bool live;
  final String? lastMotion;
  final String? schedule;
  final bool audio;

  /// Where on the picture a person counts. Empty means the whole picture.
  final List<Zone> zones;
}

/// A watch zone, as fractions (0 to 1) of the camera's picture.
class Zone {
  const Zone(this.x, this.y, this.w, this.h);
  Zone.fromJson(Map<String, dynamic> j)
      : x = (j['x'] as num).toDouble(),
        y = (j['y'] as num).toDouble(),
        w = (j['w'] as num).toDouble(),
        h = (j['h'] as num).toDouble();
  final double x;
  final double y;
  final double w;
  final double h;
  Map<String, dynamic> toJson() => {'x': x, 'y': y, 'w': w, 'h': h};
}

class Clip {
  Clip.fromJson(Map<String, dynamic> j)
      : file = j['file'] as String,
        start = j['start'] as String,
        end = j['end'] as String,
        sizeBytes = (j['sizeBytes'] as num).toInt(),
        motion = j['motion'] as bool,
        thumbnail = (j['thumbnail'] as bool?) ?? false,
        backup = j['backup'] as String?,
        person = (j['person'] as bool?) ?? false;
  final String file;
  final String start;
  final String end;
  final int sizeBytes;
  final bool motion;
  final bool thumbnail;

  /// 'done', 'waiting', 'failed', or null when it isn't being backed up.
  final String? backup;

  /// Person detection saw someone during this clip.
  final bool person;
}

/// A person seen by the Pi's person detection.
class Sighting {
  Sighting.fromJson(Map<String, dynamic> j)
      : camera = j['camera'] as String,
        cameraName = j['cameraName'] as String,
        date = j['date'] as String,
        at = j['at'] as String,
        score = (j['score'] as num).toDouble(),
        count = (j['count'] as num).toInt(),
        picture = j['picture'] as String;
  final String camera;
  final String cameraName;
  final String date;

  /// Local time, e.g. 2026-12-14T22:15:03
  final String at;
  final double score;
  final int count;
  final String picture;
}

class Api {
  Api._(this.baseUrl, this._cookie, this._csrf);

  static const _storage = FlutterSecureStorage();

  /// e.g. https://192.168.31.10:8080
  final String baseUrl;
  String? _cookie;
  String? _csrf;
  final http.Client _client = http.Client();

  bool get signedIn => _cookie != null && _csrf != null;

  /// Headers for video and images, which load outside this class.
  Map<String, String> get mediaHeaders =>
      {if (_cookie != null) 'Cookie': _cookie!};

  Uri uri(String path) => Uri.parse('$baseUrl$path');

  /// A picture from the recorder, loaded with the session cookie.
  ImageProvider image(Uri uri) =>
      NetworkImage(uri.toString(), headers: mediaHeaders);

  /// The recorder's address as typed, tidied up. It's always https, also when
  /// the address was typed or saved with http by an older version.
  static String normalise(String server) {
    var s = server.trim();
    if (s.startsWith('http://')) s = s.substring('http://'.length);
    if (!s.startsWith('https://')) s = 'https://$s';
    while (s.endsWith('/')) {
      s = s.substring(0, s.length - 1);
    }
    return s;
  }

  /// The last server and a saved session, if the session still works.
  static Future<Api?> restore() async {
    final prefs = await SharedPreferences.getInstance();
    final server = prefs.getString('server');
    final cookie = await _storage.read(key: 'cookie');
    if (server == null || cookie == null) return null;
    // Saved by a version that didn't encrypt: sign in again, which checks
    // the recorder's security code first.
    if (!server.startsWith('https://')) {
      await _storage.delete(key: 'cookie');
      return null;
    }
    final api = Api._(server, cookie, null);
    try {
      final s = await api._get('/api/session') as Map<String, dynamic>;
      api._csrf = s['csrfToken'] as String;
      return api;
    } catch (_) {
      return null;
    }
  }

  /// The last recorder's address, the way people type it.
  static Future<String?> lastServer() async =>
      (await SharedPreferences.getInstance())
          .getString('server')
          ?.replaceFirst(RegExp('^https?://'), '');

  static Future<String?> lastUser() async =>
      (await SharedPreferences.getInstance()).getString('username');

  /// Signs in. The password isn't stored; only the session cookie is,
  /// in the phone's secure storage. Check the recorder's certificate with
  /// [Trust] first: this fails for one that hasn't been accepted.
  static Future<Api> login(
      String server, String username, String password) async {
    final base = normalise(server);
    final res = await http
        .post(
          Uri.parse('$base/api/login'),
          headers: {'Content-Type': 'application/json'},
          body: jsonEncode({'username': username, 'password': password}),
        )
        .timeout(const Duration(seconds: 15));
    if (res.statusCode != 200) throw ApiException(res.statusCode, _error(res));
    final setCookie = res.headers['set-cookie'];
    final cookie = setCookie?.split(';').first;
    if (cookie == null || !cookie.contains('=')) {
      throw ApiException(500, 'The server did not start a session.');
    }
    final body = jsonDecode(res.body) as Map<String, dynamic>;
    final prefs = await SharedPreferences.getInstance();
    await prefs.setString('server', base);
    await prefs.setString('username', username);
    await _storage.write(key: 'cookie', value: cookie);
    return Api._(base, cookie, body['csrfToken'] as String);
  }

  Future<void> logout() async {
    try {
      await _post('/logout');
    } catch (_) {}
    _cookie = null;
    _csrf = null;
    await VideoProxy.stop();
    await _storage.delete(key: 'cookie');
  }

  /// Where the phone's video player can play [uri] from.
  Future<Uri> playable(Uri uri) => VideoProxy.local(uri, mediaHeaders);

  static String _error(http.Response res) {
    try {
      final j = jsonDecode(res.body);
      if (j is Map && j['error'] is String) return j['error'] as String;
    } catch (_) {}
    return 'The server answered ${res.statusCode}.';
  }

  Future<dynamic> _check(http.Response res) async {
    if (res.statusCode == 401) {
      _cookie = null;
      await _storage.delete(key: 'cookie');
      throw ApiException(401, 'Please sign in again.');
    }
    if (res.statusCode >= 400) throw ApiException(res.statusCode, _error(res));
    if (res.statusCode == 204 || res.body.isEmpty) return null;
    return jsonDecode(res.body);
  }

  Future<dynamic> _get(String path) async {
    final res = await _client
        .get(uri(path), headers: mediaHeaders)
        .timeout(const Duration(seconds: 20));
    return _check(res);
  }

  Future<dynamic> _post(String path, [Object? body]) async {
    final res = await _client
        .post(
          uri(path),
          headers: {
            ...mediaHeaders,
            'X-CSRF-Token': _csrf ?? '',
            if (body != null) 'Content-Type': 'application/json',
          },
          body: body == null ? null : jsonEncode(body),
        )
        .timeout(const Duration(seconds: 30));
    return _check(res);
  }

  Future<dynamic> _delete(String path) async {
    final res = await _client.delete(uri(path), headers: {
      ...mediaHeaders,
      'X-CSRF-Token': _csrf ?? ''
    }).timeout(const Duration(seconds: 30));
    return _check(res);
  }

  String _cam(String id) => '/api/cameras/${Uri.encodeComponent(id)}';

  Future<List<Camera>> cameras() async => ((await _get('/api/cameras')) as List)
      .map((j) => Camera.fromJson(j as Map<String, dynamic>))
      .toList();

  Future<void> setRecording(String id, bool on) =>
      _post('${_cam(id)}/${on ? 'start' : 'stop'}');

  Future<List<String>> dates(String id) async =>
      ((await _get('${_cam(id)}/dates')) as List).cast<String>();

  Future<List<Clip>> clips(String id, String date) async =>
      ((await _get('${_cam(id)}/recordings?date=${Uri.encodeComponent(date)}'))
              as List)
          .map((j) => Clip.fromJson(j as Map<String, dynamic>))
          .toList();

  /// The newest clip today that has a thumbnail, for a camera's preview.
  Future<Clip?> latestClip(String id) async {
    final now = DateTime.now();
    final today =
        '${now.year}-${now.month.toString().padLeft(2, '0')}-${now.day.toString().padLeft(2, '0')}';
    final list = await clips(id, today);
    for (final c in list.reversed) {
      if (c.thumbnail) return c;
    }
    return null;
  }

  /// Deletes one finished clip and its thumbnail for good.
  Future<void> deleteClip(String id, String file) =>
      _delete('${_cam(id)}/recordings/${Uri.encodeComponent(file)}');

  Uri liveUri(String id) => uri('${_cam(id)}/live/index.m3u8');
  Uri clipUri(String id, String file) =>
      uri('${_cam(id)}/recordings/${Uri.encodeComponent(file)}');

  /// Downloads a clip into [dest], reporting progress from 0 to 1.
  Future<void> downloadClip(String id, String file, File dest,
      {void Function(double)? onProgress}) async {
    final req = http.Request('GET', clipUri(id, file))
      ..headers.addAll(mediaHeaders);
    final res = await _client.send(req).timeout(const Duration(seconds: 20));
    if (res.statusCode != 200) {
      await res.stream.drain<void>();
      throw ApiException(res.statusCode,
          res.statusCode == 401 ? 'Please log in again.' : 'Download failed.');
    }
    final total = res.contentLength ?? 0;
    var got = 0;
    final sink = dest.openWrite();
    try {
      await for (final chunk
          in res.stream.timeout(const Duration(seconds: 30))) {
        sink.add(chunk);
        got += chunk.length;
        if (total > 0) onProgress?.call(got / total);
      }
    } finally {
      await sink.close();
    }
    if (total > 0 && got != total) {
      throw ApiException(500, 'The download stopped early.');
    }
  }

  Future<List<Sighting>> people(String date) async =>
      ((await _get('/api/people?date=${Uri.encodeComponent(date)}')) as List)
          .map((j) => Sighting.fromJson(j as Map<String, dynamic>))
          .toList();

  Uri personPictureUri(String camera, String date, String picture) => uri(
      '${_cam(camera)}/people/${Uri.encodeComponent(date)}/${Uri.encodeComponent(picture)}');

  /// Whether the Pi can send app alerts, and whether person detection is on.
  Future<Map<String, dynamic>> pushInfo() async =>
      (await _get('/api/push')) as Map<String, dynamic>;

  Future<void> registerPush(String token) =>
      _post('/api/push/register', {'token': token});

  Future<void> unregisterPush(String token) =>
      _post('/api/push/unregister', {'token': token});

  /// Fetches a person picture using the saved sign-in, for notifications
  /// that arrive while the app is closed. Null if the Pi can't be reached.
  static Future<List<int>?> fetchPersonPicture(
      String camera, String date, String picture) async {
    try {
      final prefs = await SharedPreferences.getInstance();
      final server = prefs.getString('server');
      final cookie = await _storage.read(key: 'cookie');
      if (server == null || cookie == null) return null;
      if (!server.startsWith('https://')) return null;
      // Away from home, another device can sit at the recorder's address.
      // This makes sure the sign-in only ever goes to the recorder itself.
      await Trust.load();
      final api = Api._(server, cookie, null);
      final res = await http.get(api.personPictureUri(camera, date, picture),
          headers: {'Cookie': cookie}).timeout(const Duration(seconds: 6));
      api._client.close();
      if (res.statusCode == 200 && res.bodyBytes.length > 100) {
        return res.bodyBytes;
      }
    } catch (_) {}
    return null;
  }

  Uri thumbUri(String id, String file) =>
      uri('${_cam(id)}/thumbs/${Uri.encodeComponent(file)}');

  Future<Map<String, dynamic>> health() async =>
      (await _get('/api/health')) as Map<String, dynamic>;

  /// Turns sound recording on or off for a camera. Returns a warning if the
  /// server couldn't save the choice.
  Future<String?> setAudio(String id, bool on) async {
    final r =
        await _post('${_cam(id)}/audio', {'on': on}) as Map<String, dynamic>;
    return r['warning'] as String?;
  }

  /// Sets a camera's watch zones. Returns a warning if the server couldn't
  /// save them.
  Future<String?> setZones(String id, List<Zone> zones) async {
    final r = await _post('${_cam(id)}/zones', {
      'zones': zones.map((z) => z.toJson()).toList()
    }) as Map<String, dynamic>;
    return r['warning'] as String?;
  }

  /// Sets when the morning summary goes out ("07:00"), or "" to turn it
  /// off. Returns a warning if the server couldn't save the choice.
  Future<String?> setSummaryTime(String time) async {
    final r = await _post('/api/alerts/summary', {'time': time})
        as Map<String, dynamic>;
    return r['warning'] as String?;
  }

  /// Sends the summary of the last 24 hours now. Returns its title, text,
  /// and whether it went out as an alert.
  Future<({String title, String body, bool sent})> sendSummary() async {
    final r = await _post('/api/alerts/summary/send') as Map<String, dynamic>;
    return (
      title: r['title'] as String,
      body: r['body'] as String,
      sent: r['sent'] == true,
    );
  }

  /// Returns a warning if the server couldn't save the choice.
  Future<String?> setArmed(bool armed) async {
    final r = await _post('/api/alerts/${armed ? 'arm' : 'disarm'}')
        as Map<String, dynamic>;
    return r['warning'] as String?;
  }
}
