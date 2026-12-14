import 'dart:ui' as ui;

import 'package:flutter/material.dart';

import '../api.dart';
import '../push.dart';
import '../theme.dart';
import 'recordings.dart';

String _day(DateTime d) =>
    '${d.year}-${d.month.toString().padLeft(2, '0')}-${d.day.toString().padLeft(2, '0')}';

/// People the Pi saw, newest first, one day at a time, plus the state of
/// phone alerts.
class AlertsView extends StatefulWidget {
  const AlertsView({super.key, required this.api, required this.cameras});
  final Api api;
  final List<Camera> cameras;

  @override
  State<AlertsView> createState() => AlertsViewState();
}

class AlertsViewState extends State<AlertsView> {
  DateTime _date = DateTime.now();
  List<Sighting> _list = [];
  Map<String, dynamic>? _push;
  String? _pushProblem;
  String? _message = 'Loading…';
  bool _turningOn = false;

  @override
  void initState() {
    super.initState();
    reload();
    _turnOnAlerts(quiet: true);
  }

  bool get _isToday => _day(_date) == _day(DateTime.now());

  Future<void> reload() async {
    try {
      final list = await widget.api.people(_day(_date));
      Map<String, dynamic>? push;
      try {
        push = await widget.api.pushInfo();
      } catch (_) {}
      if (!mounted) return;
      setState(() {
        _list = list;
        _push = push ?? _push;
        _message = list.isEmpty
            ? (_isToday ? 'Nobody seen today.' : 'Nobody seen on this day.')
            : null;
      });
    } catch (e) {
      if (mounted) setState(() => _message = '$e');
    }
  }

  Future<void> _turnOnAlerts({bool quiet = false}) async {
    if (!Push.available) {
      setState(() => _pushProblem =
          'This copy of the app was built without Firebase, so it can\'t get alerts.');
      return;
    }
    setState(() => _turningOn = true);
    String? problem;
    try {
      problem = await Push.enableFor(widget.api);
    } catch (e) {
      problem = '$e';
    }
    if (!mounted) return;
    setState(() {
      _turningOn = false;
      _pushProblem = problem;
    });
    if (!quiet && problem == null) {
      ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(content: Text('Alerts will come to this phone.')));
    }
    reload();
  }

  void _move(int days) {
    final next = _date.add(Duration(days: days));
    if (next.isAfter(DateTime.now())) return;
    setState(() {
      _date = next;
      _message = 'Loading…';
      _list = [];
    });
    reload();
  }

  void _openPicture(Sighting s) => Navigator.of(context).push(MaterialPageRoute(
      builder: (_) => _PictureScreen(api: widget.api, sighting: s)));

  void _openClips(Sighting s) {
    final cam = widget.cameras.where((c) => c.id == s.camera).firstOrNull;
    if (cam == null) return;
    Navigator.of(context).push(MaterialPageRoute(
      builder: (_) => RecordingsScreen(
          api: widget.api, camera: cam, date: s.date, peopleOnly: true),
    ));
  }

  Widget _status(BuildContext context) {
    final t = Theme.of(context).textTheme;
    final p = _push;
    final String text;
    final Color color;
    IconData icon = Icons.notifications_active_rounded;
    var canRetry = false;
    if (_pushProblem != null) {
      text = _pushProblem!;
      color = AppColors.amber;
      icon = Icons.notifications_off_rounded;
      canRetry = Push.available;
    } else if (p == null) {
      text = 'Checking phone alerts…';
      color = AppColors.muted;
    } else if (p['appAlerts'] != true) {
      text = 'The recorder isn\'t set up to send app alerts yet.';
      color = AppColors.amber;
      icon = Icons.notifications_off_rounded;
    } else if (p['alertsOn'] != true) {
      text = 'Alerts are switched off on the recorder.';
      color = AppColors.amber;
      icon = Icons.notifications_off_rounded;
    } else {
      text = p['personDetection'] == true
          ? 'Alerts come to this phone when a person is seen.'
          : 'Alerts come to this phone. Person detection is off, so motion alerts are sent.';
      color = AppColors.green;
    }
    return Container(
      padding: const EdgeInsets.all(14),
      decoration: BoxDecoration(
        color: AppColors.card,
        borderRadius: BorderRadius.circular(18),
        border: Border.all(color: AppColors.line),
      ),
      child: Row(
        children: [
          IconBubble(icon: icon, color: color, size: 38),
          const SizedBox(width: 12),
          Expanded(child: Text(text, style: t.bodyMedium)),
          if (canRetry)
            _turningOn
                ? const SizedBox(
                    width: 20,
                    height: 20,
                    child: CircularProgressIndicator(strokeWidth: 2))
                : TextButton(
                    onPressed: () => _turnOnAlerts(),
                    child: const Text('Try again')),
        ],
      ),
    );
  }

  Widget _card(BuildContext context, Sighting s) {
    final t = Theme.of(context).textTheme;
    final who = s.count == 1 ? '1 person' : '${s.count} people';
    return Card(
      margin: const EdgeInsets.only(bottom: 12),
      clipBehavior: ui.Clip.antiAlias,
      child: InkWell(
        onTap: () => _openPicture(s),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            AspectRatio(
              aspectRatio: 16 / 9,
              child: Image.network(
                widget.api
                    .personPictureUri(s.camera, s.date, s.picture)
                    .toString(),
                headers: widget.api.mediaHeaders,
                fit: BoxFit.cover,
                errorBuilder: (_, __, ___) => const ColoredBox(
                  color: AppColors.blueSoft,
                  child: Center(
                      child: Icon(Icons.image_not_supported_outlined,
                          color: AppColors.muted)),
                ),
              ),
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(14, 10, 6, 10),
              child: Row(
                children: [
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text('${s.cameraName}, ${hhmm(s.at)}',
                            style: t.titleMedium),
                        const SizedBox(height: 4),
                        Pill(
                            label: '$who, ${(s.score * 100).round()}% sure',
                            color: AppColors.red,
                            icon: Icons.person_rounded),
                      ],
                    ),
                  ),
                  TextButton.icon(
                    onPressed: () => _openClips(s),
                    icon: const Icon(Icons.play_circle_outline_rounded),
                    label: const Text('Clips'),
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    final label = _isToday
        ? 'Today'
        : _day(_date) == _day(DateTime.now().subtract(const Duration(days: 1)))
            ? 'Yesterday'
            : _day(_date);
    return RefreshIndicator(
      onRefresh: reload,
      child: ListView(
        padding: const EdgeInsets.fromLTRB(16, 4, 16, 24),
        children: [
          _status(context),
          const SizedBox(height: 12),
          Row(
            children: [
              IconButton(
                  tooltip: 'Day before',
                  onPressed: () => _move(-1),
                  icon: const Icon(Icons.chevron_left_rounded)),
              Expanded(
                child: Text(label,
                    textAlign: TextAlign.center, style: t.titleMedium),
              ),
              IconButton(
                  tooltip: 'Next day',
                  onPressed: _isToday ? null : () => _move(1),
                  icon: const Icon(Icons.chevron_right_rounded)),
            ],
          ),
          const SizedBox(height: 8),
          if (_message != null)
            Padding(
              padding: const EdgeInsets.all(40),
              child: Center(
                child: Text(_message!,
                    style: t.bodyLarge?.copyWith(color: AppColors.muted)),
              ),
            )
          else
            for (final s in _list) _card(context, s),
        ],
      ),
    );
  }
}

class _PictureScreen extends StatelessWidget {
  const _PictureScreen({required this.api, required this.sighting});
  final Api api;
  final Sighting sighting;

  @override
  Widget build(BuildContext context) {
    final s = sighting;
    return Scaffold(
      backgroundColor: Colors.black,
      appBar: AppBar(
        backgroundColor: Colors.black,
        foregroundColor: Colors.white,
        title: Text('${s.cameraName}, ${hhmm(s.at)}'),
      ),
      body: Center(
        child: InteractiveViewer(
          maxScale: 6,
          child: Image.network(
            api.personPictureUri(s.camera, s.date, s.picture).toString(),
            headers: api.mediaHeaders,
            errorBuilder: (_, __, ___) => const Text('Picture not available',
                style: TextStyle(color: Colors.white70)),
          ),
        ),
      ),
    );
  }
}
