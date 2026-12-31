import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../api.dart';
import '../theme.dart';
import '../trust.dart';
import 'home.dart';

class LoginScreen extends StatefulWidget {
  const LoginScreen({super.key});

  @override
  State<LoginScreen> createState() => _LoginScreenState();
}

class _LoginScreenState extends State<LoginScreen> {
  final _server = TextEditingController();
  final _user = TextEditingController(text: 'admin');
  final _pass = TextEditingController();
  bool _busy = false;
  bool _showPass = false;
  String? _error;

  @override
  void initState() {
    super.initState();
    Api.lastServer().then((s) {
      if (s != null && mounted) setState(() => _server.text = s);
    });
    Api.lastUser().then((u) {
      if (u != null && mounted) setState(() => _user.text = u);
    });
  }

  @override
  void dispose() {
    _server.dispose();
    _user.dispose();
    _pass.dispose();
    super.dispose();
  }

  Future<void> _signIn() async {
    FocusScope.of(context).unfocus();
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      if (!await _checkRecorder()) return;
      final api = await Api.login(_server.text, _user.text.trim(), _pass.text);
      if (!mounted) return;
      HapticFeedback.lightImpact();
      Navigator.of(context).pushReplacement(
        MaterialPageRoute(builder: (_) => HomeScreen(api: api)),
      );
    } catch (e) {
      if (!mounted) return;
      HapticFeedback.heavyImpact();
      setState(() => _error = switch (e) {
            ApiException() => e.message,
            HandshakeException() =>
              "This recorder doesn't use an encrypted connection yet. Update it on the Pi, then try again.",
            FormatException() =>
              "That address doesn't look right. It should be like 192.168.31.83:8080.",
            _ =>
              "Couldn't reach the recorder. Check the address and that this phone is on the home Wi-Fi.",
          });
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  /// Makes sure it's the right recorder before the password is sent. Asks
  /// once, and again only if the recorder's certificate changes.
  Future<bool> _checkRecorder() async {
    final base = Uri.parse(Api.normalise(_server.text));
    if (base.host.isEmpty) throw const FormatException();
    final hash = await Trust.certificateOf(base);
    if (hash == null || hash == Trust.pin) return true;
    if (!mounted) return false;
    final ok = await showDialog<bool>(
      context: context,
      barrierDismissible: false,
      builder: (_) => SecurityCodeDialog(
          code: Trust.code(hash), changed: Trust.pin != null),
    );
    if (ok != true) return false;
    await Trust.accept(hash);
    return true;
  }

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    final top = MediaQuery.of(context).padding.top;
    return AnnotatedRegion<SystemUiOverlayStyle>(
      value: SystemUiOverlayStyle.light,
      child: Scaffold(
        backgroundColor: AppColors.background,
        body: ListView(
          padding: EdgeInsets.zero,
          children: [
            Container(
              decoration: const BoxDecoration(
                gradient: AppColors.inkGradient,
                borderRadius:
                    BorderRadius.vertical(bottom: Radius.circular(36)),
              ),
              padding: EdgeInsets.fromLTRB(24, top + 56, 24, 72),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  const _GlowingShield(),
                  const SizedBox(height: 26),
                  Text('LocalSecureCam',
                      style: t.headlineMedium?.copyWith(color: Colors.white)),
                  const SizedBox(height: 6),
                  Text('Your cameras, recorded at home.',
                      style: t.bodyLarge?.copyWith(
                          color: Colors.white.withValues(alpha: 0.7))),
                ],
              ),
            ),
            Transform.translate(
              offset: const Offset(0, -40),
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 16),
                child: SoftCard(
                  padding: const EdgeInsets.all(20),
                  radius: 28,
                  child: AutofillGroup(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        Text('Sign in', style: t.titleLarge),
                        const SizedBox(height: 4),
                        Text('Use the address and password from your Pi.',
                            style: t.bodySmall),
                        const SizedBox(height: 18),
                        TextField(
                          controller: _server,
                          decoration: const InputDecoration(
                            labelText: 'Recorder address',
                            hintText: '192.168.31.83:8080',
                            prefixIcon: Icon(Icons.router_rounded),
                          ),
                          keyboardType: TextInputType.url,
                          textInputAction: TextInputAction.next,
                          autocorrect: false,
                        ),
                        const SizedBox(height: 12),
                        TextField(
                          controller: _user,
                          decoration: const InputDecoration(
                            labelText: 'Username',
                            prefixIcon: Icon(Icons.person_rounded),
                          ),
                          autofillHints: const [AutofillHints.username],
                          textInputAction: TextInputAction.next,
                          autocorrect: false,
                        ),
                        const SizedBox(height: 12),
                        TextField(
                          controller: _pass,
                          decoration: InputDecoration(
                            labelText: 'Password',
                            prefixIcon: const Icon(Icons.lock_rounded),
                            suffixIcon: IconButton(
                              tooltip:
                                  _showPass ? 'Hide password' : 'Show password',
                              icon: Icon(_showPass
                                  ? Icons.visibility_off_rounded
                                  : Icons.visibility_rounded),
                              onPressed: () =>
                                  setState(() => _showPass = !_showPass),
                            ),
                          ),
                          autofillHints: const [AutofillHints.password],
                          obscureText: !_showPass,
                          textInputAction: TextInputAction.go,
                          onSubmitted: (_) => _signIn(),
                        ),
                        AnimatedSize(
                          duration: const Duration(milliseconds: 220),
                          child: _error == null
                              ? const SizedBox(width: double.infinity)
                              : Container(
                                  margin: const EdgeInsets.only(top: 14),
                                  padding: const EdgeInsets.all(12),
                                  decoration: BoxDecoration(
                                    color:
                                        AppColors.red.withValues(alpha: 0.08),
                                    borderRadius: BorderRadius.circular(14),
                                  ),
                                  child: Row(
                                    crossAxisAlignment:
                                        CrossAxisAlignment.start,
                                    children: [
                                      const Icon(Icons.error_outline_rounded,
                                          color: AppColors.red, size: 20),
                                      const SizedBox(width: 8),
                                      Expanded(
                                        child: Text(_error!,
                                            style: const TextStyle(
                                                color: AppColors.red)),
                                      ),
                                    ],
                                  ),
                                ),
                        ),
                        const SizedBox(height: 20),
                        SizedBox(
                          height: 54,
                          child: FilledButton(
                            onPressed: _busy ? null : _signIn,
                            child: AnimatedSwitcher(
                              duration: const Duration(milliseconds: 200),
                              child: _busy
                                  ? const SizedBox(
                                      height: 22,
                                      width: 22,
                                      child: CircularProgressIndicator(
                                          strokeWidth: 2.6,
                                          color: Colors.white),
                                    )
                                  : const Text('Sign in'),
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(32, 0, 32, 24),
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  const Icon(Icons.home_rounded,
                      size: 18, color: AppColors.muted),
                  const SizedBox(width: 8),
                  Expanded(
                    child: Text(
                      'Works on your home Wi-Fi. Footage stays in your house unless you turn on backup.',
                      style: t.bodySmall,
                    ),
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// Shows the recorder's security code, to compare with the one on the Pi.
/// Pops true when it matches.
class SecurityCodeDialog extends StatelessWidget {
  const SecurityCodeDialog(
      {super.key, required this.code, required this.changed});
  final String code;

  /// This phone knew the recorder by another code before.
  final bool changed;

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    return AlertDialog(
      icon: Icon(
        changed ? Icons.gpp_maybe_rounded : Icons.verified_user_rounded,
        color: changed ? AppColors.red : AppColors.accent,
      ),
      title: Text(
          changed ? 'The security code has changed' : 'Check the security code',
          textAlign: TextAlign.center),
      content: SingleChildScrollView(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(
              changed
                  ? "That's normal if you set up the recorder again. If you didn't, another device may be posing as it, so don't go on."
                  : 'This makes sure the phone is talking to your recorder and nothing else. It only asks once.',
              textAlign: TextAlign.center,
            ),
            const SizedBox(height: 16),
            Container(
              width: double.infinity,
              padding: const EdgeInsets.symmetric(vertical: 14, horizontal: 8),
              decoration: BoxDecoration(
                color: AppColors.background,
                borderRadius: BorderRadius.circular(16),
              ),
              child: Text(
                code,
                textAlign: TextAlign.center,
                style: t.titleLarge
                    ?.copyWith(fontFamily: 'monospace', letterSpacing: 1.2),
              ),
            ),
            const SizedBox(height: 16),
            Text(
              'The Pi shows its code at the end of install.sh. To see it again, run this on the Pi:',
              textAlign: TextAlign.center,
              style: t.bodySmall,
            ),
            const SizedBox(height: 6),
            Text(
              'sudo localsecurecam security-code',
              textAlign: TextAlign.center,
              style: t.bodySmall?.copyWith(
                  fontFamily: 'monospace', fontWeight: FontWeight.w600),
            ),
          ],
        ),
      ),
      actions: [
        TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: const Text('Cancel')),
        FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('It matches')),
      ],
    );
  }
}

/// The app's shield, glowing slowly.
class _GlowingShield extends StatefulWidget {
  const _GlowingShield();

  @override
  State<_GlowingShield> createState() => _GlowingShieldState();
}

class _GlowingShieldState extends State<_GlowingShield>
    with SingleTickerProviderStateMixin {
  late final _c = AnimationController(
      vsync: this, duration: const Duration(milliseconds: 2400))
    ..repeat(reverse: true);

  @override
  void dispose() {
    _c.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AnimatedBuilder(
        animation: _c,
        builder: (_, child) => Container(
          width: 64,
          height: 64,
          decoration: BoxDecoration(
            gradient: AppColors.heroGradient,
            borderRadius: BorderRadius.circular(22),
            boxShadow: [
              BoxShadow(
                color:
                    AppColors.accent.withValues(alpha: 0.35 + 0.3 * _c.value),
                blurRadius: 18 + 16 * _c.value,
              ),
            ],
          ),
          child: child,
        ),
        child: const Icon(Icons.shield_rounded, color: Colors.white, size: 34),
      );
}
