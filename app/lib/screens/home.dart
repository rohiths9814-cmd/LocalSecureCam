import 'dart:async';

import 'dart:ui' as ui;

import 'package:flutter/material.dart';

import '../api.dart';
import '../push.dart';
import 'alerts.dart';
import 'health.dart';
import 'live.dart';
import 'login.dart';
import 'recordings.dart';
import '../theme.dart';

const statusText = {
  'RECORDING': 'Recording',
  'STARTING': 'Connecting',
  'RECONNECTING': 'Reconnecting',
  'STOPPED': 'Stopped',
  'NO_STORAGE': 'Drive not ready',
};

Color statusColor(String status) => switch (status) {
      'RECORDING' => AppColors.green,
      'STARTING' || 'RECONNECTING' => AppColors.amber,
      'NO_STORAGE' => AppColors.red,
      _ => AppColors.muted,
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
  final Map<String, Clip?> _latest = {};
  Map<String, dynamic>? _health;
  String? _error;
  Timer? _timer;

  final _alertsKey = GlobalKey<AlertsViewState>();

  @override
  void initState() {
    super.initState();
    _refresh();
    _timer = Timer.periodic(const Duration(seconds: 15), (_) => _refresh());
    Push.opened.addListener(_showAlerts);
    if (Push.opened.value > 0) _tab = 1;
  }

  @override
  void dispose() {
    _timer?.cancel();
    Push.opened.removeListener(_showAlerts);
    super.dispose();
  }

  /// A tapped alert notification opens the Alerts tab.
  void _showAlerts() {
    if (!mounted) return;
    setState(() => _tab = 1);
    _alertsKey.currentState?.reload();
  }

  Future<void> _refresh() async {
    try {
      final cams = await widget.api.cameras();
      final health = await widget.api.health();
      final latest = await Future.wait(
        cams.map((c) => widget.api.latestClip(c.id).catchError((_) => null)),
      );
      if (!mounted) return;
      setState(() {
        for (var i = 0; i < cams.length; i++) {
          _latest[cams[i].id] = latest[i];
        }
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
      if (mounted) {
        setState(() => _error = "Can't reach the recorder right now.");
      }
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
    return a != null &&
        a['enabled'] == true &&
        (a['services'] as List).isNotEmpty;
  }

  Future<void> _toggleArmed() async {
    try {
      final warning = await widget.api.setArmed(!_armed);
      if (warning != null && mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
              content: Text('Changed until the recorder restarts: $warning')),
        );
      }
    } catch (e) {
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text('$e')));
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
          content:
              const Text('Nothing will be recorded until you start it again.'),
          actions: [
            TextButton(
                onPressed: () => Navigator.pop(ctx, false),
                child: const Text('Cancel')),
            FilledButton(
                onPressed: () => Navigator.pop(ctx, true),
                child: const Text('Stop')),
          ],
        ),
      );
      if (ok != true) return;
    }
    try {
      await widget.api.setRecording(c.id, !c.enabled);
    } catch (e) {
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text('$e')));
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
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text('$e')));
      }
    }
    _refresh();
  }

  void _openLive(Camera c) => Navigator.of(context).push(MaterialPageRoute(
        builder: (_) => LiveScreen(api: widget.api, camera: c),
      ));

  void _openClips(Camera c) => Navigator.of(context).push(MaterialPageRoute(
        builder: (_) => RecordingsScreen(api: widget.api, camera: c),
      ));

  Widget _summary() {
    final h = _health;
    final recording = _cameras.where((c) => c.status == 'RECORDING').length;
    final s = h?['storage'] as Map<String, dynamic>?;
    final b = h?['backup'] as Map<String, dynamic>?;
    final a = h?['alerts'] as Map<String, dynamic>?;
    final allGood = h?['ok'] == true;
    final t = Theme.of(context).textTheme;
    Widget stat(IconData icon, String label, String value) => Expanded(
          child: Container(
            padding: const EdgeInsets.all(12),
            decoration: BoxDecoration(
              color: Colors.white.withValues(alpha: 0.16),
              borderRadius: BorderRadius.circular(16),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Icon(icon, color: Colors.white, size: 20),
                const SizedBox(height: 8),
                Text(value,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(
                        color: Colors.white,
                        fontWeight: FontWeight.w800,
                        fontSize: 15)),
                Text(label,
                    style: TextStyle(
                        color: Colors.white.withValues(alpha: 0.8),
                        fontSize: 12)),
              ],
            ),
          ),
        );
    return Container(
      padding: const EdgeInsets.all(18),
      decoration: BoxDecoration(
        gradient: AppColors.heroGradient,
        borderRadius: BorderRadius.circular(24),
        boxShadow: [
          BoxShadow(
            color: AppColors.accent.withValues(alpha: 0.25),
            blurRadius: 24,
            offset: const Offset(0, 10),
          ),
        ],
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Icon(
                  allGood
                      ? Icons.verified_user_rounded
                      : Icons.warning_amber_rounded,
                  color: Colors.white),
              const SizedBox(width: 8),
              Text(
                  h == null
                      ? 'Checking…'
                      : (allGood ? 'All good' : 'Needs attention'),
                  style: const TextStyle(
                      color: Colors.white, fontWeight: FontWeight.w700)),
            ],
          ),
          const SizedBox(height: 10),
          Text(
            _cameras.isEmpty
                ? 'No cameras yet'
                : '$recording of ${_cameras.length} ${_cameras.length == 1 ? 'camera' : 'cameras'} recording',
            style: t.headlineSmall
                ?.copyWith(color: Colors.white, fontWeight: FontWeight.w800),
          ),
          const SizedBox(height: 16),
          Row(
            children: [
              stat(
                  Icons.sd_storage_rounded,
                  'free on drive',
                  s == null || s['ready'] != true
                      ? 'Not ready'
                      : '${s['freePercent']}%'),
              const SizedBox(width: 8),
              stat(
                  Icons.cloud_done_rounded,
                  'backup',
                  b == null || b['enabled'] != true
                      ? 'Off'
                      : ago(b['lastUpload'] as String?)),
              const SizedBox(width: 8),
              stat(
                  Icons.notifications_active_rounded,
                  'alerts',
                  a == null || a['enabled'] != true
                      ? 'Off'
                      : a['armed'] != true
                          ? 'Paused'
                          : (a['home'] == true ? 'Home' : 'On')),
            ],
          ),
        ],
      ),
    );
  }

  Widget _cameraCard(Camera c) {
    final latest = _latest[c.id];
    final color = statusColor(c.status);
    return Card(
      clipBehavior: ui.Clip.antiAlias,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          InkWell(
            onTap: () => _openLive(c),
            child: AspectRatio(
              aspectRatio: 16 / 9,
              child: Stack(
                fit: StackFit.expand,
                children: [
                  const _NoPreview(),
                  if (latest != null)
                    Image.network(
                      widget.api.thumbUri(c.id, latest.file).toString(),
                      headers: widget.api.mediaHeaders,
                      fit: BoxFit.cover,
                      gaplessPlayback: true,
                      errorBuilder: (_, __, ___) => const _NoPreview(),
                    ),
                  const DecoratedBox(
                    decoration: BoxDecoration(
                      gradient: LinearGradient(
                        begin: Alignment.topCenter,
                        end: Alignment.bottomCenter,
                        colors: [
                          Color(0x33000000),
                          Colors.transparent,
                          Color(0xB3000000)
                        ],
                        stops: [0, 0.45, 1],
                      ),
                    ),
                  ),
                  Positioned(
                    top: 12,
                    left: 12,
                    child: Pill(
                        label: statusText[c.status] ?? c.status,
                        color: color,
                        solid: true),
                  ),
                  if (c.audio)
                    const Positioned(
                      top: 12,
                      right: 12,
                      child: Pill(
                          label: 'Sound',
                          color: Colors.black54,
                          icon: Icons.mic_rounded,
                          solid: true),
                    ),
                  const Center(
                    child: CircleAvatar(
                      radius: 26,
                      backgroundColor: Colors.white24,
                      child: Icon(Icons.play_arrow_rounded,
                          color: Colors.white, size: 34),
                    ),
                  ),
                  Positioned(
                    left: 14,
                    right: 14,
                    bottom: 12,
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(c.name,
                            style: const TextStyle(
                                color: Colors.white,
                                fontSize: 18,
                                fontWeight: FontWeight.w800)),
                        Text(
                          [
                            if (latest != null) 'Preview ${hhmm(latest.start)}',
                            if (c.lastMotion != null)
                              'motion ${shortTime(c.lastMotion!)}',
                            if (c.schedule != null) 'records ${c.schedule}',
                          ].join(' · '),
                          style: TextStyle(
                              color: Colors.white.withValues(alpha: 0.85),
                              fontSize: 12),
                        ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
          ),
          Padding(
            padding: const EdgeInsets.fromLTRB(12, 10, 6, 10),
            child: Row(
              children: [
                Expanded(
                  child: FilledButton.tonalIcon(
                    onPressed: () => _openLive(c),
                    icon: const Icon(Icons.sensors_rounded),
                    label: const Text('Live'),
                  ),
                ),
                const SizedBox(width: 8),
                Expanded(
                  child: OutlinedButton.icon(
                    onPressed: () => _openClips(c),
                    icon: const Icon(Icons.video_library_rounded),
                    label: const Text('Recordings'),
                  ),
                ),
                PopupMenuButton<String>(
                  icon: const Icon(Icons.more_vert_rounded),
                  onSelected: (v) {
                    if (v == 'rec') _toggleRecording(c);
                    if (v == 'audio') _toggleAudio(c);
                  },
                  itemBuilder: (_) => [
                    PopupMenuItem(
                      value: 'audio',
                      child: ListTile(
                        contentPadding: EdgeInsets.zero,
                        leading: Icon(c.audio
                            ? Icons.mic_off_rounded
                            : Icons.mic_rounded),
                        title:
                            Text(c.audio ? 'Turn sound off' : 'Turn sound on'),
                      ),
                    ),
                    PopupMenuItem(
                      value: 'rec',
                      child: ListTile(
                        contentPadding: EdgeInsets.zero,
                        leading: Icon(
                            c.enabled
                                ? Icons.stop_circle_rounded
                                : Icons.fiber_manual_record_rounded,
                            color: c.enabled ? AppColors.red : AppColors.green),
                        title: Text(
                            c.enabled ? 'Stop recording' : 'Start recording'),
                      ),
                    ),
                  ],
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }

  Widget _cameraList() {
    return RefreshIndicator(
      onRefresh: _refresh,
      child: ListView(
        padding: const EdgeInsets.fromLTRB(16, 4, 16, 24),
        children: [
          if (_error != null)
            Container(
              margin: const EdgeInsets.only(bottom: 12),
              padding: const EdgeInsets.all(12),
              decoration: BoxDecoration(
                color: AppColors.amber.withValues(alpha: 0.12),
                borderRadius: BorderRadius.circular(14),
              ),
              child: Row(
                children: [
                  const Icon(Icons.wifi_off_rounded, color: AppColors.amber),
                  const SizedBox(width: 10),
                  Expanded(child: Text(_error!)),
                ],
              ),
            ),
          _summary(),
          const SizedBox(height: 22),
          Text('Cameras', style: Theme.of(context).textTheme.titleLarge),
          const SizedBox(height: 12),
          if (_cameras.isEmpty)
            const Padding(
              padding: EdgeInsets.all(32),
              child: Center(child: CircularProgressIndicator()),
            ),
          for (final c in _cameras) ...[
            _cameraCard(c),
            const SizedBox(height: 16),
          ],
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final pages = [
      _cameraList(),
      AlertsView(key: _alertsKey, api: widget.api, cameras: _cameras),
      HealthView(health: _health, error: _error, onRefresh: _refresh),
    ];
    return Scaffold(
      appBar: AppBar(
        toolbarHeight: 68,
        title: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(const ['Home', 'Alerts', 'Health'][_tab],
                style: Theme.of(context).textTheme.headlineMedium),
            Text('LocalSecureCam',
                style: Theme.of(context).textTheme.bodySmall),
          ],
        ),
        actions: [
          if (_alertsUsable)
            IconButton.filledTonal(
              tooltip:
                  _armed ? 'Pause motion alerts' : 'Turn motion alerts back on',
              icon: Icon(_armed
                  ? Icons.notifications_active_rounded
                  : Icons.notifications_paused_rounded),
              onPressed: _toggleArmed,
            ),
          IconButton(
            tooltip: 'Sign out',
            icon: const Icon(Icons.logout_rounded),
            onPressed: () async {
              await Push.disableFor(widget.api);
              await widget.api.logout();
              _toLogin();
            },
          ),
          const SizedBox(width: 8),
        ],
      ),
      body: pages[_tab],
      bottomNavigationBar: NavigationBar(
        selectedIndex: _tab,
        onDestinationSelected: (i) => setState(() => _tab = i),
        destinations: [
          const NavigationDestination(
            icon: Icon(Icons.videocam_outlined),
            selectedIcon: Icon(Icons.videocam_rounded),
            label: 'Cameras',
          ),
          const NavigationDestination(
            icon: Icon(Icons.person_search_outlined),
            selectedIcon: Icon(Icons.person_search_rounded),
            label: 'Alerts',
          ),
          NavigationDestination(
            icon: Icon(
              (_health?['ok'] as bool?) == false
                  ? Icons.warning_amber_rounded
                  : Icons.monitor_heart_outlined,
              color: (_health?['ok'] as bool?) == false ? AppColors.red : null,
            ),
            selectedIcon: const Icon(Icons.monitor_heart_rounded),
            label: 'Health',
          ),
        ],
      ),
    );
  }
}

class _NoPreview extends StatelessWidget {
  const _NoPreview();

  @override
  Widget build(BuildContext context) => Container(
        decoration: const BoxDecoration(
          gradient: LinearGradient(
            colors: [Color(0xFF2B3150), Color(0xFF151A2E)],
            begin: Alignment.topLeft,
            end: Alignment.bottomRight,
          ),
        ),
        child: const Center(
            child:
                Icon(Icons.videocam_rounded, color: Colors.white24, size: 48)),
      );
}
