import 'package:flutter/material.dart';

import 'api.dart';
import 'push.dart';
import 'screens/home.dart';
import 'screens/login.dart';
import 'theme.dart';
import 'trust.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  await Trust.load();
  await Push.init();
  runApp(const LocalSecureCamApp());
}

class LocalSecureCamApp extends StatelessWidget {
  const LocalSecureCamApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'LocalSecureCam',
      debugShowCheckedModeBanner: false,
      theme: buildTheme(),
      themeMode: ThemeMode.light,
      home: const StartScreen(),
    );
  }
}

/// Uses a saved session if it still works, otherwise shows the sign-in.
class StartScreen extends StatefulWidget {
  const StartScreen({super.key});

  @override
  State<StartScreen> createState() => _StartScreenState();
}

class _StartScreenState extends State<StartScreen> {
  @override
  void initState() {
    super.initState();
    Api.restore().then((api) {
      if (!mounted) return;
      Navigator.of(context).pushReplacement(MaterialPageRoute(
        builder: (_) =>
            api == null ? const LoginScreen() : HomeScreen(api: api),
      ));
    });
  }

  @override
  Widget build(BuildContext context) => Scaffold(
        body: Container(
          decoration: const BoxDecoration(gradient: AppColors.inkGradient),
          child: Center(
            child: Container(
              width: 72,
              height: 72,
              decoration: BoxDecoration(
                gradient: AppColors.heroGradient,
                borderRadius: BorderRadius.circular(24),
              ),
              child: const Icon(Icons.shield_rounded,
                  color: Colors.white, size: 38),
            ),
          ),
        ),
      );
}
