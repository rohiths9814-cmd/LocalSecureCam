// The encrypted connection, checked against a real HTTPS server on this
// machine with a throwaway certificate.
import 'dart:convert';
import 'dart:io';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:localsecurecam/trust.dart';
import 'package:localsecurecam/video_proxy.dart';

/// A certificate made by openssl, or null when openssl isn't installed.
SecurityContext? _certificate(Directory dir, String name) {
  final pem = '${dir.path}/$name.pem';
  try {
    final r = Process.runSync('openssl', [
      'req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256', //
      '-nodes', '-days', '2', '-subj', '/CN=LocalSecureCam',
      '-keyout', pem, '-out', '$pem.crt',
    ]);
    if (r.exitCode != 0) return null;
  } on ProcessException {
    return null;
  }
  return SecurityContext()
    ..useCertificateChain('$pem.crt')
    ..usePrivateKey(pem);
}

void main() {
  late Directory dir;
  final asked = <String>[];

  Future<HttpServer> recorder(SecurityContext ctx) async {
    final s = await HttpServer.bindSecure(InternetAddress.loopbackIPv4, 0, ctx);
    s.listen((req) async {
      asked.add(
          '${req.method} ${req.uri} ${req.headers.value('cookie')} ${req.headers.value('range')}');
      final range = req.headers.value('range');
      if (range != null) {
        req.response.statusCode = 206;
        req.response.headers.set('content-range', 'bytes 2-4/10');
      }
      req.response.headers.set('content-type', 'video/mp4');
      final body = utf8.encode(range == null ? '0123456789' : '234');
      req.response.contentLength = body.length;
      if (req.method != 'HEAD') req.response.add(body);
      await req.response.close();
    });
    return s;
  }

  setUp(() async {
    dir = Directory.systemTemp.createTempSync('lsc-trust');
    asked.clear();
    FlutterSecureStorage.setMockInitialValues({});
    await Trust.load();
  });
  tearDown(() async {
    await VideoProxy.stop();
    HttpOverrides.global = null;
    dir.deleteSync(recursive: true);
  });

  test('the code is the start of the hash, in groups', () {
    expect(
        Trust.code('3f2a91c30b7ed4a155c0ffffffff'), '3F2A 91C3 0B7E D4A1 55C0');
  });

  test('only the accepted certificate gets any request', () async {
    final mine = _certificate(dir, 'mine'), other = _certificate(dir, 'other');
    if (mine == null || other == null) return markTestSkipped('no openssl');
    final a = await recorder(mine), b = await recorder(other);
    final ua = Uri.parse('https://127.0.0.1:${a.port}');
    final ub = Uri.parse('https://127.0.0.1:${b.port}');

    // Not accepted yet: nothing is sent.
    await expectLater(
        http.get(ua.resolve('/x')), throwsA(isA<HandshakeException>()));
    expect(asked, isEmpty);

    // Asking for the certificate sends nothing either.
    final hash = await Trust.certificateOf(ua);
    expect(hash, hasLength(64));
    expect(asked, isEmpty);

    await Trust.accept(hash!);
    expect((await http.get(ua.resolve('/x'))).body, '0123456789');

    // Another device posing as the recorder gets nothing.
    asked.clear();
    await expectLater(http.get(ub.resolve('/x'), headers: {'Cookie': 'secret'}),
        throwsA(isA<HandshakeException>()));
    expect(asked, isEmpty);

    // Still trusted after the app restarts.
    await Trust.load();
    expect(Trust.pin, hash);
    await a.close(force: true);
    await b.close(force: true);
  });

  test('a recorder without encryption is noticed', () async {
    final s = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    s.listen((r) => r.response.close());
    await expectLater(
        Trust.certificateOf(Uri.parse('https://127.0.0.1:${s.port}')),
        throwsA(isA<HandshakeException>()));
    await s.close(force: true);
  });

  test('the video player reaches the recorder through the app', () async {
    final ctx = _certificate(dir, 'mine');
    if (ctx == null) return markTestSkipped('no openssl');
    final s = await recorder(ctx);
    final base = Uri.parse('https://127.0.0.1:${s.port}');
    await Trust.accept((await Trust.certificateOf(base))!);

    final live = base.resolve('/api/cameras/camera1/live/index.m3u8');
    final local = await VideoProxy.local(live, {'Cookie': 'session=1'});
    expect(local.scheme, 'http');
    expect(local.host, '127.0.0.1');

    // The sign-in is added on the way; the player never has it.
    final r = await http.get(local);
    expect(r.body, '0123456789');
    expect(r.headers['content-type'], 'video/mp4');
    expect(asked.single,
        'GET /api/cameras/camera1/live/index.m3u8 session=1 null');

    // Pieces named inside a playlist, and jumping around in a clip.
    asked.clear();
    final part = await http.get(local.resolve('seg_00001.ts?x=1'),
        headers: {'Range': 'bytes=2-4'});
    expect(part.statusCode, 206);
    expect(part.body, '234');
    expect(part.headers['content-range'], 'bytes 2-4/10');
    expect(asked.single,
        'GET /api/cameras/camera1/live/seg_00001.ts?x=1 session=1 bytes=2-4');
    expect((await http.head(local)).headers['content-length'], '10');

    // Another app on the phone doesn't know the key.
    asked.clear();
    final guess = local.replace(path: '/api/cameras/camera1/live/index.m3u8');
    expect((await http.get(guess)).statusCode, 404);
    expect((await http.post(local)).statusCode, 404);
    expect(asked, isEmpty);

    // A new sign-in gets a new key, and the old address stops working.
    final next = await VideoProxy.local(live, {'Cookie': 'session=2'});
    expect(next.path, isNot(local.path));
    await expectLater(http.get(local), throwsA(anything));
    await s.close(force: true);
  });
}
