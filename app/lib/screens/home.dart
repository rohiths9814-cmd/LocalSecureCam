import 'dart:async';

import 'package:flutter/material.dart';

import '../api.dart';
import 'health.dart';
import 'live.dart';
import 'login.dart';
import 'recordings.dart';

const statusText = {
  'RECORDING': 'Recording',
  'STARTING': 'Connecting',
  'RECONNECTING': 'Reconnecting',
  'STOPPED': 'Stopped',
  'NO_STORAGE': 'Drive not ready',
};

Color statusColor(String status) => switch (status) {
      'RECORDING' => Colors.green,
      'STARTING' || 'RECONNECTING' => Colors.amber,
      'NO_STORAGE' => Colors.red,
      _ => Colors.grey,
    };

class HomeScreen extends StatefulWidget {
  const HomeScreen({super.key, required this.api});
  final Api api;

  @override
  State<HomeScreen> createState() => _HomeScreenState();
}

class _HomeScreenState extends State<HomeScreen> {
  int _tab = 0;
  List<Camera> _cameras = [];
  Map<String, dynamic>? _health;
  String? _error;
  Timer? _timer;

  @override
  void initState() {
    super.initState();
    _refresh();
    _timer = Timer.periodic(const Duration(seconds: 15), (_) => _refresh());
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  Future<void> _refresh() async {
    try {
      final cams = await widget.api.cameras();
      final health = await widget.api.health();
      if (!mounted) return;
      setState(() {
        _cameras = cams;
        _health = health;
        _error = null;
      });
    } on ApiException catch (e) {
      if (e.status == 401) {
        _toLogin();
        return;
      }
      if (mounted) setState(() => _error = e.message);
    } catch (_) {
      if (mounted) setState(() => _error = "Can't reach the recorder right now.");
    }
  }

  void _toLogin() {
    if (!mounted) return;
    Navigator.of(context).pushReplacement(
      MaterialPageRoute(builder: (_) => const LoginScreen()),
    );
  }

  bool get _armed => (_health?['alerts']?['armed'] as bool?) ?? true;
  bool get _alertsUsable {
    final a = _health?['alerts'];
    return a != null && a['enabled'] == true && (a['services'] as List).isNotEmpty;
  }

  Future<void> _toggleArmed() async {
    try {
      final warning = await widget.api.setArmed(!_armed);
      if (warning != null && mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('Changed until the recorder restarts: $warning')),
        );
      }
    } catch (e) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text('$e')));
      }
    }
    _refresh();
  }

  Future<void> _toggleRecording(Camera c) async {
    if (c.enabled) {
      final ok = await showDialog<bool>(
        context: context,
        builder: (ctx) => AlertDialog(
          title: Text('Stop recording ${c.name}?'),
          content: const Text('Nothing will be recorded until you start it again.'),
          actions: [
            TextButton(onPressed: () => Navigator.pop(ctx, false), child: const Text('Cancel')),
            FilledButton(onPressed: () => Navigator.pop(ctx, true), child: const Text('Stop')),
          ],
        ),
      );
      if (ok != true) return;
    }
    try {
      await widget.api.setRecording(c.id, !c.enabled);
    } catch (e) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text('$e')));
      }
    }
    _refresh();
  }

  Future<void> _toggleAudio(Camera c) async {
    try {
      final warning = await widget.api.setAudio(c.id, !c.audio);
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(SnackBar(
          content: Text(warning != null
              ? 'Changed until the recorder restarts: $warning'
              : 'Sound ${c.audio ? 'off' : 'on'} for ${c.name}. A new clip starts now.'),
        ));
      }
    } catch (e) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text('$e')));
      }
    }
    _refresh();
  }

  Widget _cameraList() {
    if (_cameras.isEmpty) {
      return Center(child: Text(_error ?? 'Loading…'));
    }
    return RefreshIndicator(
      onRefresh: _refresh,
      child: ListView(
        children: [
          if (_error != null)
            ListTile(leading: const Icon(Icons.wifi_off), title: Text(_error!)),
          for (final c in _cameras)
            Card(
              margin: const EdgeInsets.fromLTRB(12, 8, 12, 4),
              child: ListTile(
                leading: Icon(Icons.circle, color: statusColor(c.status), size: 14),
                title: Text(c.name),
                subtitle: Text([
                  statusText[c.status] ?? c.status,
                  if (c.schedule != null) 'records ${c.schedule}',
                  if (c.audio) 'with sound',
                  if (c.lastMotion != null) 'motion ${c.lastMotion!.replaceFirst('T', ' ').substring(0, 16)}',
                ].join(' · ')),
                onTap: () => Navigator.of(context).push(MaterialPageRoute(
                  builder: (_) => LiveScreen(api: widget.api, camera: c),
                )),
                trailing: PopupMenuButton<String>(
                  onSelected: (v) {
                    if (v == 'rec') _toggleRecording(c);
                    if (v == 'audio') _toggleAudio(c);
                    if (v == 'clips') {
                      Navigator.of(context).push(MaterialPageRoute(
                        builder: (_) => RecordingsScreen(api: widget.api, camera: c),
                      ));
                    }
                  },
                  itemBuilder: (_) => [
                    const PopupMenuItem(value: 'clips', child: Text('Recordings')),
                    PopupMenuItem(
                      value: 'audio',
                      child: Text(c.audio ? 'Turn sound off' : 'Turn sound on'),
                    ),
                    PopupMenuItem(
                      value: 'rec',
                      child: Text(c.enabled ? 'Stop recording' : 'Start recording'),
                    ),
                  ],
                ),
              ),
            ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final pages = [
      _cameraList(),
      HealthView(health: _health, error: _error, onRefresh: _refresh),
    ];
    return Scaffold(
      appBar: AppBar(
        title: const Text('LocalSecureCam'),
        actions: [
          if (_alertsUsable)
            IconButton(
              tooltip: _armed ? 'Pause motion alerts' : 'Turn motion alerts back on',
              icon: Icon(_armed ? Icons.notifications_active : Icons.notifications_paused),
              onPressed: _toggleArmed,
            ),
          IconButton(
            tooltip: 'Sign out',
            icon: const Icon(Icons.logout),
            onPressed: () async {
              await widget.api.logout();
              _toLogin();
            },
          ),
        ],
      ),
      body: pages[_tab],
      bottomNavigationBar: NavigationBar(
        selectedIndex: _tab,
        onDestinationSelected: (i) => setState(() => _tab = i),
        destinations: [
          const NavigationDestination(icon: Icon(Icons.videocam), label: 'Cameras'),
          NavigationDestination(
            icon: Icon(
              (_health?['ok'] as bool?) == false ? Icons.warning_amber : Icons.favorite_border,
            ),
            label: 'Health',
          ),
        ],
      ),
    );
  }
}
