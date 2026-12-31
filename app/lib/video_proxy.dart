// Lets the phone's video player play from the recorder.
//
// The player is part of Android and doesn't know the recorder's certificate,
// so it would refuse the connection. The app opens a small server that only
// this phone can reach, and passes the player's requests on over the app's
// own encrypted, checked connection. A random key in every address keeps
// other apps on the phone out.

import 'dart:async';
import 'dart:io';
import 'dart:math';

class VideoProxy {
  VideoProxy._(this._server, this._base, this._headers) {
    _server.listen(_handle, onError: (_) {}, onDone: () {
      if (_current == this) _current = null;
    });
  }

  static VideoProxy? _current;

  final HttpServer _server;
  final Uri _base;
  final Map<String, String> _headers;
  final HttpClient _client = HttpClient()
    ..autoUncompress = false
    ..connectionTimeout = const Duration(seconds: 10);
  final String _key = [
    for (final b in List.generate(24, (_) => Random.secure().nextInt(256)))
      b.toRadixString(16).padLeft(2, '0')
  ].join();

  /// The address to give the video player for [uri] on the recorder.
  /// [headers] carry the sign-in; the player never sees them.
  static Future<Uri> local(Uri uri, Map<String, String> headers) async {
    var p = _current;
    if (p == null ||
        p._base.authority != uri.authority ||
        p._headers['Cookie'] != headers['Cookie']) {
      await stop();
      final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
      p = _current = VideoProxy._(server, Uri.parse(uri.origin), {...headers});
    }
    return Uri(
      scheme: 'http',
      host: '127.0.0.1',
      port: p._server.port,
      path: '/${p._key}${uri.path}',
      query: uri.hasQuery ? uri.query : null,
    );
  }

  /// Closes the server, for example on sign-out.
  static Future<void> stop() async {
    final p = _current;
    _current = null;
    if (p == null) return;
    p._client.close(force: true);
    await p._server.close(force: true);
  }

  /// Request headers worth passing on, for jumping around in a clip.
  static const _ask = ['range', 'if-range', 'if-none-match', 'accept'];
  static const _answer = [
    'content-type',
    'content-range',
    'accept-ranges',
    'etag',
    'last-modified',
    'cache-control',
  ];

  Future<void> _handle(HttpRequest req) async {
    final res = req.response;
    try {
      final prefix = '/$_key/';
      final path = req.uri.path;
      if (!path.startsWith(prefix) ||
          (req.method != 'GET' && req.method != 'HEAD')) {
        res.statusCode = HttpStatus.notFound;
        await res.close();
        return;
      }
      final target = _base.replace(
        path: path.substring(prefix.length - 1),
        query: req.uri.hasQuery ? req.uri.query : null,
      );
      final up = await _client.openUrl(req.method, target);
      up.followRedirects = false;
      _headers.forEach(up.headers.set);
      for (final h in _ask) {
        final v = req.headers.value(h);
        if (v != null) up.headers.set(h, v);
      }
      final got = await up.close();
      res.statusCode = got.statusCode;
      for (final h in _answer) {
        final v = got.headers.value(h);
        if (v != null) res.headers.set(h, v);
      }
      res.contentLength = got.contentLength;
      if (req.method == 'HEAD') {
        await got.drain<void>();
      } else {
        await res.addStream(got);
      }
      await res.close();
    } catch (_) {
      // The player went away, or the recorder did. If nothing has been sent
      // yet, say so; otherwise the cut connection says it.
      try {
        res.statusCode = HttpStatus.badGateway;
        res.contentLength = 0;
      } catch (_) {}
      try {
        await res.close();
      } catch (_) {}
    }
  }
}
