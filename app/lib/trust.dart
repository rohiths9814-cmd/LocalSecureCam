// Which recorder this phone trusts.
//
// The recorder makes its own certificate, so no authority vouches for it.
// Instead, the first sign-in shows a short security code to compare with the
// one on the Pi. After that the app talks only to that exact certificate, so
// nobody else on the network can pose as the recorder or read along.

import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';

class Trust {
  static const _storage = FlutterSecureStorage();
  static const _key = 'certificate';

  /// SHA-256 of the recorder's certificate, as hex. Null before the first
  /// sign-in, when no certificate is accepted.
  static String? _pin;
  static String? get pin => _pin;

  /// Loads the saved certificate and makes every connection in this isolate
  /// check for it. Call before any request, also in the background handler.
  static Future<void> load() async {
    HttpOverrides.global = _PinnedOverrides();
    _pin = await _storage.read(key: _key);
  }

  static Future<void> accept(String hash) async {
    _pin = hash;
    await _storage.write(key: _key, value: hash);
  }

  static String hashOf(X509Certificate cert) =>
      sha256.convert(cert.der).toString();

  /// The code to compare by eye, like "3F2A 91C3 0B7E D4A1 55C0". The Pi
  /// prints the same one.
  static String code(String hash) {
    final h = hash.substring(0, 20).toUpperCase();
    return [for (var i = 0; i < 20; i += 4) h.substring(i, i + 4)].join(' ');
  }

  /// Asks a recorder for its certificate, without sending it anything.
  /// Returns null if a known authority vouches for it (a proxy with a real
  /// certificate), so there is nothing to compare.
  static Future<String?> certificateOf(Uri base) async {
    String? hash;
    final socket = await SecureSocket.connect(
      base.host,
      base.port,
      timeout: const Duration(seconds: 10),
      onBadCertificate: (cert) {
        hash = hashOf(cert);
        return true;
      },
    );
    socket.destroy();
    return hash;
  }

  static bool _accepts(X509Certificate cert) =>
      _pin != null && hashOf(cert) == _pin;
}

class _PinnedOverrides extends HttpOverrides {
  @override
  HttpClient createHttpClient(SecurityContext? context) =>
      super.createHttpClient(context)
        ..badCertificateCallback = (cert, host, port) => Trust._accepts(cert);
}
