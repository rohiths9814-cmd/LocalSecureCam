import 'dart:async';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../api.dart';
import '../format.dart';
import '../push.dart';
import '../theme.dart';
import 'alerts.dart';
import 'health.dart';
import 'live.dart';
import 'login.dart';
import 'recordings.dart';
import 'zones.dart';

/// The app after sign-in: four tabs, kept alive so switching is instant.
class HomeScreen extends StatefulWidget {
  const HomeScreen({super.key, required this.api});
  final Api api;

  @override
  State<HomeScreen> createState() => _HomeScreenState();
}

class _HomeScreenState extends State<HomeScreen> {
  int _tab = 0;
  List<Camera> _cameras = [];
  bool _loaded = false;
  final Map<String, Clip?> _latest = {};
  List<Sighting> _today = [];
  Map<String, dynamic>? _health;
  String? _error;
  Timer? _timer;

  final _alertsKey = GlobalKey<AlertsViewState>();
  final _recordingsKey = GlobalKey<RecordingsTabState>();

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

  /// A tapped alert notification opens the Activity tab.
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
      List<Sighting>? today;
      try {
        today = await widget.api.people(isoDay(DateTime.now()));
      } catch (_) {}
      if (!mounted) return;
      setState(() {
        for (var i = 0; i < cams.length; i++) {
          _latest[cams[i].id] = latest[i];
        }
        _cameras = cams;
        _health = health;
        _today = today ?? _today;
        _loaded = true;
        _error = null;
      });
    } on ApiException catch (e) {
      if (e.status == 401) {
        _toLogin();
        return;
      }
      if (mounted) setState(() => _error = e.message);
    } on HandshakeException {
      if (mounted) {
        setState(() => _error =
            "This isn't the recorder this phone knows: its security code has changed. If you set it up again, sign out and in to check the new code.");
      }
    } catch (_) {
      if (mounted) {
        setState(() => _error =
            "Can't reach the recorder. Check that this phone is on the home Wi-Fi.");
      }
    }
  }

  void _toLogin() {
    if (!mounted) return;
    Navigator.of(context).pushReplacement(
      MaterialPageRoute(builder: (_) => const LoginScreen()),
    );
  }

  Future<void> _signOut() async {
    final sure = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        icon: const Icon(Icons.logout_rounded),
        title: const Text('Sign out of this phone?'),
        content: const Text(
            'Alerts stop coming to this phone until you sign in again.'),
        actions: [
          TextButton(
              onPressed: () => Navigator.pop(ctx, false),
              child: const Text('Cancel')),
          FilledButton(
              onPressed: () => Navigator.pop(ctx, true),
              child: const Text('Sign out')),
        ],
      ),
    );
    if (sure != true) return;
    await Push.disableFor(widget.api);
    await widget.api.logout();
    _toLogin();
  }

  Map<String, dynamic>? get _alerts =>
      _health?['alerts'] as Map<String, dynamic>?;
  bool get _armed => (_alerts?['armed'] as bool?) ?? true;
  bool get _alertsUsable {
    final a = _alerts;
    return a != null &&
        a['enabled'] == true &&
        (a['services'] as List).isNotEmpty;
  }

  Future<void> _setArmed(bool on) async {
    HapticFeedback.mediumImpact();
    try {
      final warning = await widget.api.setArmed(on);
      if (!mounted) return;
      toast(
          context,
          warning != null
              ? 'Changed until the recorder restarts: $warning'
              : on
                  ? 'Alerts are on.'
                  : 'Alerts paused. Recording carries on.');
    } catch (e) {
      if (mounted) toast(context, '$e');
    }
    _refresh();
  }

  Future<void> _setRecording(Camera c, bool on) async {
    if (!on) {
      final ok = await showDialog<bool>(
        context: context,
        builder: (ctx) => AlertDialog(
          icon: const Icon(Icons.stop_circle_rounded, color: AppColors.red),
          title: Text('Stop recording ${c.name}?'),
          content: const Text('Nothing is recorded until you start it again.'),
          actions: [
            TextButton(
                onPressed: () => Navigator.pop(ctx, false),
                child: const Text('Keep recording')),
            FilledButton(
                style: FilledButton.styleFrom(backgroundColor: AppColors.red),
                onPressed: () => Navigator.pop(ctx, true),
                child: const Text('Stop')),
          ],
        ),
      );
      if (ok != true) return;
    }
    try {
      await widget.api.setRecording(c.id, on);
      if (mounted) {
        toast(context, on ? '${c.name} is recording.' : '${c.name} stopped.');
      }
    } catch (e) {
      if (mounted) toast(context, '$e');
    }
    _refresh();
  }

  Future<void> _setAudio(Camera c, bool on) async {
    try {
      final warning = await widget.api.setAudio(c.id, on);
      if (mounted) {
        toast(
            context,
            warning != null
                ? 'Changed until the recorder restarts: $warning'
                : 'Sound ${on ? 'on' : 'off'} for ${c.name}. A new clip starts now.');
      }
    } catch (e) {
      if (mounted) toast(context, '$e');
    }
    _refresh();
  }

  void _openLive(Camera c) => Navigator.of(context).push(MaterialPageRoute(
        builder: (_) => LiveScreen(
          api: widget.api,
          cameras: _cameras,
          initial: _cameras.indexWhere((x) => x.id == c.id),
          thumbs: {
            for (final cam in _cameras)
              if (_latest[cam.id] != null)
                cam.id: widget.api.thumbUri(cam.id, _latest[cam.id]!.file)
          },
          onClips: _openClips,
        ),
      ));

  void _openClips(Camera c) {
    Navigator.of(context).popUntil((r) => r.isFirst);
    setState(() => _tab = 2);
    _recordingsKey.currentState?.show(c.id);
  }

  void _cameraSheet(Camera c) {
    showModalBottomSheet<void>(
      context: context,
      builder: (ctx) => _CameraSheet(
        camera: c,
        onLive: () {
          Navigator.pop(ctx);
          _openLive(c);
        },
        onClips: () {
          Navigator.pop(ctx);
          _openClips(c);
        },
        onAudio: (v) {
          Navigator.pop(ctx);
          _setAudio(c, v);
        },
        onRecording: (v) {
          Navigator.pop(ctx);
          _setRecording(c, v);
        },
        onZones: () {
          Navigator.pop(ctx);
          _openZones(c);
        },
      ),
    );
  }

  Future<void> _openZones(Camera c) async {
    final clip = _latest[c.id];
    final saved = await Navigator.of(context).push<bool>(MaterialPageRoute(
      builder: (_) => ZonesScreen(
        api: widget.api,
        camera: c,
        picture: clip != null && clip.thumbnail
            ? widget.api.thumbUri(c.id, clip.file)
            : null,
      ),
    ));
    if (saved == true) _refresh();
  }

  @override
  Widget build(BuildContext context) {
    final problem = (_health?['ok'] as bool?) == false;
    final pages = [
      _Dashboard(
        api: widget.api,
        cameras: _cameras,
        loaded: _loaded,
        latest: _latest,
        today: _today,
        health: _health,
        error: _error,
        alertsUsable: _alertsUsable,
        armed: _armed,
        onRefresh: _refresh,
        onArm: _setArmed,
        onLive: _openLive,
        onClips: _openClips,
        onMore: _cameraSheet,
        onTab: (i) => setState(() => _tab = i),
      ),
      AlertsView(key: _alertsKey, api: widget.api, cameras: _cameras),
      RecordingsTab(key: _recordingsKey, api: widget.api, cameras: _cameras),
      HealthView(
        api: widget.api,
        health: _health,
        error: _error,
        onRefresh: _refresh,
        onSignOut: _signOut,
      ),
    ];
    return AnnotatedRegion<SystemUiOverlayStyle>(
      value: SystemUiOverlayStyle.dark,
      child: Scaffold(
        body: IndexedStack(index: _tab, children: pages),
        bottomNavigationBar: DecoratedBox(
          decoration: const BoxDecoration(
            border: Border(top: BorderSide(color: AppColors.line)),
          ),
          child: NavigationBar(
            selectedIndex: _tab,
            onDestinationSelected: (i) {
              HapticFeedback.selectionClick();
              setState(() => _tab = i);
            },
            destinations: [
              const NavigationDestination(
                icon: Icon(Icons.home_outlined),
                selectedIcon: Icon(Icons.home_rounded),
                label: 'Home',
              ),
              NavigationDestination(
                icon: Badge(
                  isLabelVisible: _today.isNotEmpty,
                  label: Text('${_today.length}'),
                  child: const Icon(Icons.person_search_outlined),
                ),
                selectedIcon: const Icon(Icons.person_search_rounded),
                label: 'Activity',
              ),
              const NavigationDestination(
                icon: Icon(Icons.video_library_outlined),
                selectedIcon: Icon(Icons.video_library_rounded),
                label: 'Recordings',
              ),
              NavigationDestination(
                icon: Badge(
                  isLabelVisible: problem,
                  smallSize: 9,
                  child: const Icon(Icons.monitor_heart_outlined),
                ),
                selectedIcon: const Icon(Icons.monitor_heart_rounded),
                label: 'System',
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _Dashboard extends StatelessWidget {
  const _Dashboard({
    required this.api,
    required this.cameras,
    required this.loaded,
    required this.latest,
    required this.today,
    required this.health,
    required this.error,
    required this.alertsUsable,
    required this.armed,
    required this.onRefresh,
    required this.onArm,
    required this.onLive,
    required this.onClips,
    required this.onMore,
    required this.onTab,
  });
  final Api api;
  final List<Camera> cameras;
  final bool loaded;
  final Map<String, Clip?> latest;
  final List<Sighting> today;
  final Map<String, dynamic>? health;
  final String? error;
  final bool alertsUsable;
  final bool armed;
  final Future<void> Function() onRefresh;
  final ValueChanged<bool> onArm;
  final ValueChanged<Camera> onLive;
  final ValueChanged<Camera> onClips;
  final ValueChanged<Camera> onMore;
  final ValueChanged<int> onTab;

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    final top = MediaQuery.of(context).padding.top;
    return RefreshIndicator(
      onRefresh: onRefresh,
      edgeOffset: top,
      child: ListView(
        padding: EdgeInsets.fromLTRB(16, top + 14, 16, 28),
        children: [
          Row(
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(longDate().toUpperCase(), style: t.labelSmall),
                    const SizedBox(height: 2),
                    Text(greeting(), style: t.headlineMedium),
                  ],
                ),
              ),
              Press(
                onTap: () => onTab(3),
                child: Container(
                  width: 46,
                  height: 46,
                  decoration: BoxDecoration(
                    gradient: AppColors.heroGradient,
                    borderRadius: BorderRadius.circular(16),
                    boxShadow: [
                      BoxShadow(
                        color: AppColors.accent.withValues(alpha: 0.3),
                        blurRadius: 14,
                        offset: const Offset(0, 6),
                      ),
                    ],
                  ),
                  child: const Icon(Icons.shield_rounded, color: Colors.white),
                ),
              ),
            ],
          ),
          const SizedBox(height: 18),
          AnimatedSize(
            duration: const Duration(milliseconds: 250),
            child: error == null
                ? const SizedBox(width: double.infinity)
                : Padding(
                    padding: const EdgeInsets.only(bottom: 14),
                    child: _Banner(text: error!),
                  ),
          ),
          FadeIn(
            child: _ControlCard(
              cameras: cameras,
              health: health,
              alertsUsable: alertsUsable,
              armed: armed,
              onArm: onArm,
              onTab: onTab,
            ),
          ),
          if (today.isNotEmpty) ...[
            const SizedBox(height: 14),
            FadeIn(
              index: 1,
              child: _LastPerson(
                api: api,
                sighting: today.last,
                count: today.length,
                onTap: () => onTab(1),
              ),
            ),
          ],
          const SizedBox(height: 26),
          SectionTitle(
            'Cameras',
            trailing: cameras.isEmpty
                ? null
                : Text(
                    '${cameras.where((c) => c.status == 'RECORDING').length} of ${cameras.length} recording',
                    style: t.bodySmall),
          ),
          if (!loaded)
            for (var i = 0; i < 2; i++) ...[
              const AspectRatio(
                  aspectRatio: 16 / 10, child: Skeleton(radius: 24)),
              const SizedBox(height: 16),
            ]
          else if (cameras.isEmpty)
            const EmptyState(
              icon: Icons.videocam_off_rounded,
              title: 'No cameras yet',
              hint: 'Add cameras to config.toml on the Pi.',
            )
          else
            for (final (i, c) in cameras.indexed) ...[
              FadeIn(
                index: i + 2,
                child: CameraTile(
                  api: api,
                  camera: c,
                  latest: latest[c.id],
                  onLive: () => onLive(c),
                  onClips: () => onClips(c),
                  onMore: () => onMore(c),
                ),
              ),
              const SizedBox(height: 16),
            ],
        ],
      ),
    );
  }
}

/// The dark card at the top: is the house protected, with the one switch
/// people reach for most.
class _ControlCard extends StatelessWidget {
  const _ControlCard({
    required this.cameras,
    required this.health,
    required this.alertsUsable,
    required this.armed,
    required this.onArm,
    required this.onTab,
  });
  final List<Camera> cameras;
  final Map<String, dynamic>? health;
  final bool alertsUsable;
  final bool armed;
  final ValueChanged<bool> onArm;
  final ValueChanged<int> onTab;

  @override
  Widget build(BuildContext context) {
    final h = health;
    final a = h?['alerts'] as Map<String, dynamic>?;
    final s = h?['storage'] as Map<String, dynamic>?;
    final b = h?['backup'] as Map<String, dynamic>?;
    final recording = cameras.where((c) => c.status == 'RECORDING').length;
    final home = a?['home'] == true;

    final ({String title, String sub, Color color, IconData icon}) state;
    if (h == null) {
      state = (
        title: 'Checking…',
        sub: 'Talking to the recorder',
        color: AppColors.faint,
        icon: Icons.shield_outlined
      );
    } else if (h['ok'] != true) {
      state = (
        title: 'Needs attention',
        sub: 'Tap System to see what is wrong',
        color: AppColors.amber,
        icon: Icons.gpp_maybe_rounded
      );
    } else if (!alertsUsable) {
      state = (
        title: 'Recording',
        sub: 'Alerts are not set up on the recorder',
        color: AppColors.green,
        icon: Icons.shield_rounded
      );
    } else if (!armed) {
      state = (
        title: 'Alerts paused',
        sub: 'Recording carries on',
        color: AppColors.faint,
        icon: Icons.notifications_paused_rounded
      );
    } else if (home) {
      state = (
        title: 'Welcome home',
        sub: 'Alerts rest while your phone is here',
        color: const Color(0xFFB69CFF),
        icon: Icons.home_rounded
      );
    } else {
      state = (
        title: 'Protected',
        sub: 'You get an alert when someone is seen',
        color: const Color(0xFF34D399),
        icon: Icons.verified_user_rounded
      );
    }

    final backupError = b?['lastError'] != null;
    return Container(
      padding: const EdgeInsets.all(18),
      decoration: BoxDecoration(
        gradient: AppColors.inkGradient,
        borderRadius: BorderRadius.circular(28),
        boxShadow: [
          BoxShadow(
            color: AppColors.ink.withValues(alpha: 0.28),
            blurRadius: 26,
            offset: const Offset(0, 12),
          ),
        ],
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              AnimatedContainer(
                duration: const Duration(milliseconds: 300),
                width: 50,
                height: 50,
                decoration: BoxDecoration(
                  color: state.color.withValues(alpha: 0.16),
                  borderRadius: BorderRadius.circular(17),
                  boxShadow: [
                    BoxShadow(
                        color: state.color.withValues(alpha: 0.3),
                        blurRadius: 18),
                  ],
                ),
                child: Icon(state.icon, color: state.color, size: 27),
              ),
              const SizedBox(width: 14),
              Expanded(
                child: AnimatedSwitcher(
                  duration: const Duration(milliseconds: 250),
                  layoutBuilder: (cur, prev) => Stack(
                      alignment: Alignment.centerLeft,
                      children: [...prev, if (cur != null) cur]),
                  child: Column(
                    key: ValueKey(state.title),
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(state.title,
                          style: const TextStyle(
                              color: Colors.white,
                              fontSize: 22,
                              fontWeight: FontWeight.w800,
                              letterSpacing: -0.5)),
                      const SizedBox(height: 2),
                      Text(state.sub,
                          style: TextStyle(
                              color: Colors.white.withValues(alpha: 0.66),
                              fontSize: 13)),
                    ],
                  ),
                ),
              ),
              if (alertsUsable)
                Switch(
                  value: armed,
                  activeTrackColor: AppColors.green,
                  thumbColor: const WidgetStatePropertyAll(Colors.white),
                  inactiveTrackColor: Colors.white.withValues(alpha: 0.16),
                  trackOutlineColor:
                      const WidgetStatePropertyAll(Colors.transparent),
                  onChanged: onArm,
                ),
            ],
          ),
          const SizedBox(height: 18),
          Row(
            children: [
              _Stat(
                icon: Icons.videocam_rounded,
                value: cameras.isEmpty ? '–' : '$recording/${cameras.length}',
                label: 'recording',
                warn: cameras.isNotEmpty && recording < cameras.length,
                onTap: () => onTab(3),
              ),
              const SizedBox(width: 8),
              _Stat(
                icon: Icons.sd_storage_rounded,
                value: s == null
                    ? '–'
                    : s['ready'] != true
                        ? 'Not ready'
                        : '${s['freePercent']}%',
                label: 'drive free',
                warn: s != null && (s['ready'] != true || s['low'] == true),
                onTap: () => onTab(3),
              ),
              const SizedBox(width: 8),
              _Stat(
                icon: backupError
                    ? Icons.cloud_off_rounded
                    : Icons.cloud_done_rounded,
                value: b == null || b['enabled'] != true
                    ? 'Off'
                    : backupError
                        ? 'Check'
                        : ago(b['lastUpload'] as String?)
                            .replaceAll(' ago', ''),
                label: 'backup',
                warn: backupError,
                onTap: () => onTab(3),
              ),
            ],
          ),
        ],
      ),
    );
  }
}

class _Stat extends StatelessWidget {
  const _Stat(
      {required this.icon,
      required this.value,
      required this.label,
      required this.onTap,
      this.warn = false});
  final IconData icon;
  final String value;
  final String label;
  final bool warn;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => Expanded(
        child: Press(
          onTap: onTap,
          child: Container(
            padding: const EdgeInsets.fromLTRB(12, 11, 10, 11),
            decoration: BoxDecoration(
              color: Colors.white.withValues(alpha: 0.07),
              borderRadius: BorderRadius.circular(18),
              border: Border.all(color: Colors.white.withValues(alpha: 0.08)),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Icon(icon,
                    color: warn
                        ? AppColors.amber
                        : Colors.white.withValues(alpha: 0.8),
                    size: 18),
                const SizedBox(height: 10),
                Text(value,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(
                        color: warn ? AppColors.amber : Colors.white,
                        fontWeight: FontWeight.w800,
                        fontSize: 16)),
                Text(label,
                    style: TextStyle(
                        color: Colors.white.withValues(alpha: 0.55),
                        fontSize: 12)),
              ],
            ),
          ),
        ),
      );
}

/// "Last person seen" with the picture, which opens Activity.
class _LastPerson extends StatelessWidget {
  const _LastPerson(
      {required this.api,
      required this.sighting,
      required this.count,
      required this.onTap});
  final Api api;
  final Sighting sighting;
  final int count;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    final s = sighting;
    return SoftCard(
      padding: const EdgeInsets.all(10),
      onTap: onTap,
      child: Row(
        children: [
          ClipRRect(
            borderRadius: BorderRadius.circular(16),
            child: SizedBox(
              width: 92,
              height: 66,
              child: Image(
                image: api
                    .image(api.personPictureUri(s.camera, s.date, s.picture)),
                fit: BoxFit.cover,
                errorBuilder: (_, __, ___) => const ColoredBox(
                    color: AppColors.blueSoft,
                    child: Icon(Icons.person_rounded, color: AppColors.accent)),
              ),
            ),
          ),
          const SizedBox(width: 14),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                const Text('LAST PERSON SEEN',
                    style: TextStyle(
                        color: AppColors.red,
                        fontSize: 11,
                        fontWeight: FontWeight.w800,
                        letterSpacing: 0.9)),
                const SizedBox(height: 3),
                Text('${s.cameraName} at ${hhmm(s.at)}', style: t.titleMedium),
                Text(
                    count == 1
                        ? 'The only sighting today'
                        : '$count sightings today',
                    style: t.bodySmall),
              ],
            ),
          ),
          const Icon(Icons.chevron_right_rounded, color: AppColors.faint),
        ],
      ),
    );
  }
}

/// A camera's picture, status and the two things people do with it.
class CameraTile extends StatelessWidget {
  const CameraTile({
    super.key,
    required this.api,
    required this.camera,
    required this.latest,
    required this.onLive,
    required this.onClips,
    required this.onMore,
  });
  final Api api;
  final Camera camera;
  final Clip? latest;
  final VoidCallback onLive;
  final VoidCallback onClips;
  final VoidCallback onMore;

  @override
  Widget build(BuildContext context) {
    final c = camera;
    final color = statusColor(c.status);
    final recording = c.status == 'RECORDING';
    return Container(
      decoration: BoxDecoration(
        color: AppColors.card,
        borderRadius: BorderRadius.circular(26),
        boxShadow: AppColors.softShadow,
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Press(
            onTap: onLive,
            onLongPress: onMore,
            child: Padding(
              padding: const EdgeInsets.all(6),
              child: ClipRRect(
                borderRadius: BorderRadius.circular(21),
                child: AspectRatio(
                  aspectRatio: 16 / 10,
                  child: Stack(
                    fit: StackFit.expand,
                    children: [
                      Hero(
                        tag: 'cam-${c.id}',
                        child: CameraPicture(
                          api: api,
                          uri: latest == null
                              ? null
                              : api.thumbUri(c.id, latest!.file),
                        ),
                      ),
                      const DecoratedBox(
                        decoration: BoxDecoration(
                          gradient: LinearGradient(
                            begin: Alignment.topCenter,
                            end: Alignment.bottomCenter,
                            colors: [
                              Color(0x55000000),
                              Colors.transparent,
                              Color(0xCC000000)
                            ],
                            stops: [0, 0.4, 1],
                          ),
                        ),
                      ),
                      Positioned(
                        top: 12,
                        left: 12,
                        child: Pill(
                          label: recording
                              ? 'REC'
                              : (statusText[c.status] ?? c.status),
                          color: recording ? AppColors.red : color,
                          solid: true,
                          pulse: recording,
                        ),
                      ),
                      Positioned(
                        top: 2,
                        right: 2,
                        child: Row(
                          children: [
                            if (c.audio)
                              const Icon(Icons.mic_rounded,
                                  color: Colors.white, size: 18),
                            IconButton(
                              tooltip: 'More',
                              onPressed: onMore,
                              icon: const Icon(Icons.more_horiz_rounded,
                                  color: Colors.white),
                            ),
                          ],
                        ),
                      ),
                      Center(
                        child: Container(
                          width: 58,
                          height: 58,
                          decoration: BoxDecoration(
                            color: Colors.white.withValues(alpha: 0.18),
                            shape: BoxShape.circle,
                            border: Border.all(
                                color: Colors.white.withValues(alpha: 0.35)),
                          ),
                          child: const Icon(Icons.play_arrow_rounded,
                              color: Colors.white, size: 36),
                        ),
                      ),
                      Positioned(
                        left: 16,
                        right: 16,
                        bottom: 14,
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(c.name,
                                style: const TextStyle(
                                    color: Colors.white,
                                    fontSize: 20,
                                    fontWeight: FontWeight.w800,
                                    letterSpacing: -0.4)),
                            const SizedBox(height: 2),
                            Text(
                              [
                                if (c.lastMotion != null)
                                  'Motion ${shortTime(c.lastMotion!)}'
                                else
                                  'No motion yet',
                                if (c.schedule != null) 'records ${c.schedule}',
                              ].join(' · '),
                              style: TextStyle(
                                  color: Colors.white.withValues(alpha: 0.8),
                                  fontSize: 13),
                            ),
                          ],
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ),
          Padding(
            padding: const EdgeInsets.fromLTRB(10, 4, 10, 10),
            child: Row(
              children: [
                Expanded(
                  child: FilledButton.icon(
                    onPressed: onLive,
                    icon: const Icon(Icons.sensors_rounded, size: 20),
                    label: const Text('Watch live'),
                  ),
                ),
                const SizedBox(width: 8),
                Expanded(
                  child: OutlinedButton.icon(
                    onPressed: onClips,
                    icon: const Icon(Icons.history_rounded, size: 20),
                    label: const Text('Recordings'),
                  ),
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

/// The newest picture from a camera, or a calm dark placeholder.
class CameraPicture extends StatelessWidget {
  const CameraPicture({super.key, required this.api, required this.uri});
  final Api api;
  final Uri? uri;

  @override
  Widget build(BuildContext context) {
    const empty = _NoPicture();
    if (uri == null) return empty;
    return Image(
      image: api.image(uri!),
      fit: BoxFit.cover,
      gaplessPlayback: true,
      errorBuilder: (_, __, ___) => empty,
      frameBuilder: (_, child, frame, sync) => sync
          ? child
          : AnimatedOpacity(
              opacity: frame == null ? 0 : 1,
              duration: const Duration(milliseconds: 300),
              child: frame == null ? empty : child,
            ),
    );
  }
}

class _NoPicture extends StatelessWidget {
  const _NoPicture();

  @override
  Widget build(BuildContext context) => Container(
        decoration: const BoxDecoration(gradient: AppColors.inkGradient),
        child: const Center(
            child:
                Icon(Icons.videocam_rounded, color: Colors.white24, size: 44)),
      );
}

class _Banner extends StatelessWidget {
  const _Banner({required this.text});
  final String text;

  @override
  Widget build(BuildContext context) => Container(
        padding: const EdgeInsets.all(14),
        decoration: BoxDecoration(
          color: AppColors.amber.withValues(alpha: 0.12),
          borderRadius: BorderRadius.circular(18),
        ),
        child: Row(
          children: [
            const Icon(Icons.wifi_off_rounded, color: AppColors.amber),
            const SizedBox(width: 12),
            Expanded(child: Text(text)),
          ],
        ),
      );
}

/// Everything you can do with one camera, in one sheet.
class _CameraSheet extends StatelessWidget {
  const _CameraSheet({
    required this.camera,
    required this.onLive,
    required this.onClips,
    required this.onAudio,
    required this.onRecording,
    required this.onZones,
  });
  final Camera camera;
  final VoidCallback onLive;
  final VoidCallback onClips;
  final ValueChanged<bool> onAudio;
  final ValueChanged<bool> onRecording;
  final VoidCallback onZones;

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    final c = camera;
    return SafeArea(
      child: Padding(
        padding: const EdgeInsets.fromLTRB(20, 0, 20, 12),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                Expanded(child: Text(c.name, style: t.headlineSmall)),
                Pill(
                  label: statusText[c.status] ?? c.status,
                  color: statusColor(c.status),
                  pulse: c.status == 'RECORDING',
                ),
              ],
            ),
            const SizedBox(height: 16),
            Row(
              children: [
                Expanded(
                  child: _SheetButton(
                      icon: Icons.sensors_rounded,
                      label: 'Watch live',
                      onTap: onLive),
                ),
                const SizedBox(width: 10),
                Expanded(
                  child: _SheetButton(
                      icon: Icons.history_rounded,
                      label: 'Recordings',
                      onTap: onClips),
                ),
              ],
            ),
            const SizedBox(height: 10),
            SwitchListTile(
              contentPadding: EdgeInsets.zero,
              secondary: const IconBubble(
                  icon: Icons.fiber_manual_record_rounded,
                  color: AppColors.red),
              title: const Text('Recording',
                  style: TextStyle(fontWeight: FontWeight.w700)),
              subtitle: const Text('Keeps clips on the Pi'),
              value: c.enabled,
              activeTrackColor: AppColors.green,
              onChanged: onRecording,
            ),
            SwitchListTile(
              contentPadding: EdgeInsets.zero,
              secondary: const IconBubble(
                  icon: Icons.mic_rounded, color: AppColors.accent),
              title: const Text('Sound',
                  style: TextStyle(fontWeight: FontWeight.w700)),
              subtitle: const Text('Record what the camera hears'),
              value: c.audio,
              activeTrackColor: AppColors.green,
              onChanged: onAudio,
            ),
            ListTile(
              contentPadding: EdgeInsets.zero,
              leading: const IconBubble(
                  icon: Icons.crop_free_rounded, color: AppColors.violet),
              title: const Text('Watch zones',
                  style: TextStyle(fontWeight: FontWeight.w700)),
              subtitle: Text(c.zones.isEmpty
                  ? 'People anywhere in the picture'
                  : 'People inside ${c.zones.length == 1 ? '1 zone' : '${c.zones.length} zones'}'),
              trailing: const Icon(Icons.chevron_right_rounded),
              onTap: onZones,
            ),
          ],
        ),
      ),
    );
  }
}

class _SheetButton extends StatelessWidget {
  const _SheetButton(
      {required this.icon, required this.label, required this.onTap});
  final IconData icon;
  final String label;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => Press(
        onTap: onTap,
        child: Container(
          padding: const EdgeInsets.symmetric(vertical: 16),
          decoration: BoxDecoration(
            color: AppColors.blueSoft,
            borderRadius: BorderRadius.circular(18),
          ),
          child: Column(
            children: [
              Icon(icon, color: AppColors.accent),
              const SizedBox(height: 6),
              Text(label,
                  style: const TextStyle(
                      fontWeight: FontWeight.w700,
                      color: AppColors.accentDeep)),
            ],
          ),
        ),
      );
}
