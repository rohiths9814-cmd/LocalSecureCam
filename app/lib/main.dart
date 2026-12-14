import 'package:flutter/material.dart';

import 'api.dart';
import 'screens/home.dart';
import 'screens/login.dart';

void main() => runApp(const LocalSecureCamApp());

class LocalSecureCamApp extends StatelessWidget {
  const LocalSecureCamApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'LocalSecureCam',
      theme: ThemeData(
        colorSchemeSeed: const Color(0xFF4F8CFF),
        brightness: Brightness.dark,
        useMaterial3: true,
      ),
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
        builder: (_) => api == null ? const LoginScreen() : HomeScreen(api: api),
      ));
    });
  }

  @override
  Widget build(BuildContext context) =>
      const Scaffold(body: Center(child: CircularProgressIndicator()));
}
