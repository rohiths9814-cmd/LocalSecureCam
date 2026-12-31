import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../api.dart';
import '../format.dart';
import '../push.dart';
import '../theme.dart';
import 'recordings.dart';

/// Activity: people the Pi saw, as a timeline for one day at a time, plus
/// whether alerts reach this phone.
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
  String? _error;
  bool _loading = true;
  bool _turningOn = false;
  String? _camera;

  @override
  void initState() {
    super.initState();
    reload();
    _turnOnAlerts(quiet: true);
  }

  bool get _isToday => sameDay(_date, DateTime.now());

  Future<void> reload() async {
    try {
      final list = await widget.api.people(isoDay(_date));
      Map<String, dynamic>? push;
      try {
        push = await widget.api.pushInfo();
      } catch (_) {}
      if (!mounted) return;
      setState(() {
        _list = list.reversed.toList();
        _push = push ?? _push;
        _loading = false;
        _error = null;
      });
    } catch (e) {
      if (mounted) {
        setState(() {
          _loading = false;
          _error = '$e';
        });
      }
    }
  }

  Future<void> _turnOnAlerts({bool quiet = false}) async {
    if (!Push.available) {
      setState(() => _pushProblem =
          "This copy of the app was built without Firebase, so it can't get alerts.");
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
      toast(context, 'Alerts will come to this phone.');
    }
    reload();
  }

  void _move(int days) {
    final next = _date.add(Duration(days: days));
    if (next.isAfter(DateTime.now())) return;
    HapticFeedback.selectionClick();
    setState(() {
      _date = next;
      _loading = true;
      _list = [];
    });
    reload();
  }

  void _openPicture(Sighting s) => Navigator.of(context).push(MaterialPageRoute(
      builder: (_) => _PictureScreen(
          api: widget.api, sighting: s, onClips: () => _openClips(s))));

  void _openClips(Sighting s) {
    final cam = widget.cameras.where((c) => c.id == s.camera).firstOrNull;
    if (cam == null) return;
    Navigator.of(context).push(MaterialPageRoute(
      builder: (_) => RecordingsScreen(
          api: widget.api, camera: cam, date: s.date, peopleOnly: true),
    ));
  }

  /// One line on whether alerts reach this phone; a card only when not.
  Widget _status(BuildContext context) {
    final p = _push;
    String? problem;
    var canRetry = false;
    if (_pushProblem != null) {
      problem = _pushProblem;
      canRetry = Push.available;
    } else if (p != null && p['appAlerts'] != true) {
      problem = "The recorder isn't set up to send app alerts yet.";
    } else if (p != null && p['alertsOn'] != true) {
      problem = 'Alerts are switched off on the recorder.';
    }
    if (problem == null) {
      final text = p == null
          ? 'Checking phone alerts…'
          : p['personDetection'] == true
              ? 'Alerts come to this phone when a person is seen'
              : 'Motion alerts come to this phone';
      return Row(
        children: [
          if (p != null)
            const PulseDot(color: AppColors.green, size: 8)
          else
            const SizedBox(width: 8),
          const SizedBox(width: 10),
          Expanded(
              child: Text(text, style: Theme.of(context).textTheme.bodySmall)),
        ],
      );
    }
    return Container(
      padding: const EdgeInsets.all(14),
      decoration: BoxDecoration(
        color: AppColors.amber.withValues(alpha: 0.12),
        borderRadius: BorderRadius.circular(18),
      ),
      child: Row(
        children: [
          const Icon(Icons.notifications_off_rounded, color: AppColors.amber),
          const SizedBox(width: 12),
          Expanded(child: Text(problem)),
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

  Widget _dayPicker(BuildContext context) {
    final label = dayLabel(isoDay(_date));
    return Container(
      decoration: BoxDecoration(
        color: AppColors.card,
        borderRadius: BorderRadius.circular(18),
        boxShadow: AppColors.softShadow,
      ),
      child: Row(
        children: [
          IconButton(
              tooltip: 'Day before',
              onPressed: () => _move(-1),
              icon: const Icon(Icons.chevron_left_rounded)),
          Expanded(
            child: AnimatedSwitcher(
              duration: const Duration(milliseconds: 200),
              child: Column(
                key: ValueKey(label),
                children: [
                  Text(label, style: Theme.of(context).textTheme.titleMedium),
                  Text(
                      _loading
                          ? 'Loading…'
                          : _list.isEmpty
                              ? 'Nobody seen'
                              : _list.length == 1
                                  ? '1 sighting'
                                  : '${_list.length} sightings',
                      style: Theme.of(context).textTheme.bodySmall),
                ],
              ),
            ),
          ),
          IconButton(
              tooltip: 'Next day',
              onPressed: _isToday ? null : () => _move(1),
              icon: const Icon(Icons.chevron_right_rounded)),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    final cams = widget.cameras;
    final shown = _camera == null
        ? _list
        : _list.where((s) => s.camera == _camera).toList();
    return SafeArea(
      bottom: false,
      child: RefreshIndicator(
        onRefresh: reload,
        child: ListView(
          padding: const EdgeInsets.fromLTRB(0, 14, 0, 28),
          children: [
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 20),
              child: Text('Activity', style: t.headlineMedium),
            ),
            const SizedBox(height: 6),
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 20),
              child: _status(context),
            ),
            const SizedBox(height: 16),
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 16),
              child: _dayPicker(context),
            ),
            if (cams.length > 1) ...[
              const SizedBox(height: 12),
              ChipRow<String?>(
                items: [null, ...cams.map((c) => c.id)],
                selected: _camera,
                label: (id) => id == null
                    ? 'All cameras'
                    : cams.firstWhere((c) => c.id == id).name,
                onSelected: (id) => setState(() => _camera = id),
              ),
            ],
            const SizedBox(height: 8),
            if (_loading)
              for (var i = 0; i < 2; i++)
                const Padding(
                  padding: EdgeInsets.fromLTRB(76, 16, 16, 0),
                  child: AspectRatio(
                      aspectRatio: 16 / 11, child: Skeleton(radius: 22)),
                )
            else if (_error != null)
              EmptyState(
                  icon: Icons.wifi_off_rounded,
                  title: "Couldn't load activity",
                  hint: _error)
            else if (shown.isEmpty)
              EmptyState(
                icon: Icons.nights_stay_outlined,
                title: _isToday ? 'All quiet today' : 'All quiet on this day',
                hint: 'People the cameras see show up here with a picture.',
              )
            else
              for (final (i, s) in shown.indexed)
                FadeIn(
                  index: i,
                  child: _TimelineEntry(
                    api: widget.api,
                    sighting: s,
                    first: i == 0,
                    last: i == shown.length - 1,
                    onPicture: () => _openPicture(s),
                    onClips: () => _openClips(s),
                  ),
                ),
          ],
        ),
      ),
    );
  }
}

class _TimelineEntry extends StatelessWidget {
  const _TimelineEntry({
    required this.api,
    required this.sighting,
    required this.first,
    required this.last,
    required this.onPicture,
    required this.onClips,
  });
  final Api api;
  final Sighting sighting;
  final bool first;
  final bool last;
  final VoidCallback onPicture;
  final VoidCallback onClips;

  @override
  Widget build(BuildContext context) {
    final s = sighting;
    final t = Theme.of(context).textTheme;
    final who = s.count == 1 ? '1 person' : '${s.count} people';
    return IntrinsicHeight(
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          SizedBox(
            width: 64,
            child: Column(
              children: [
                Container(
                  width: 2,
                  height: 22,
                  color: first ? Colors.transparent : AppColors.line,
                ),
                Text(hhmm(s.at),
                    style: t.labelLarge?.copyWith(
                        fontWeight: FontWeight.w800,
                        fontFeatures: const [FontFeature.tabularFigures()])),
                const SizedBox(height: 6),
                Container(
                  width: 10,
                  height: 10,
                  decoration: BoxDecoration(
                    color: AppColors.red,
                    shape: BoxShape.circle,
                    border: Border.all(color: Colors.white, width: 2),
                    boxShadow: [
                      BoxShadow(
                          color: AppColors.red.withValues(alpha: 0.4),
                          blurRadius: 6),
                    ],
                  ),
                ),
                Expanded(
                  child: Container(
                    width: 2,
                    color: last ? Colors.transparent : AppColors.line,
                  ),
                ),
              ],
            ),
          ),
          Expanded(
            child: Padding(
              padding: const EdgeInsets.fromLTRB(4, 16, 16, 0),
              child: SoftCard(
                padding: const EdgeInsets.all(6),
                onTap: onPicture,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    ClipRRect(
                      borderRadius: BorderRadius.circular(17),
                      child: AspectRatio(
                        aspectRatio: 16 / 10,
                        child: Stack(
                          fit: StackFit.expand,
                          children: [
                            Hero(
                              tag: 'sight-${s.camera}-${s.date}-${s.picture}',
                              child: Image(
                                image: api.image(api.personPictureUri(
                                    s.camera, s.date, s.picture)),
                                fit: BoxFit.cover,
                                errorBuilder: (_, __, ___) => const ColoredBox(
                                  color: AppColors.blueSoft,
                                  child: Center(
                                      child: Icon(
                                          Icons.image_not_supported_outlined,
                                          color: AppColors.muted)),
                                ),
                              ),
                            ),
                            Positioned(
                              left: 10,
                              top: 10,
                              child: Pill(
                                  label: who,
                                  color: AppColors.red,
                                  icon: Icons.person_rounded,
                                  solid: true),
                            ),
                            Positioned(
                              right: 10,
                              top: 10,
                              child: Pill(
                                  label: '${(s.score * 100).round()}% sure',
                                  color: Colors.black54,
                                  solid: true),
                            ),
                          ],
                        ),
                      ),
                    ),
                    Padding(
                      padding: const EdgeInsets.fromLTRB(10, 8, 0, 2),
                      child: Row(
                        children: [
                          const Icon(Icons.videocam_rounded,
                              size: 18, color: AppColors.muted),
                          const SizedBox(width: 6),
                          Expanded(
                              child: Text(s.cameraName, style: t.titleMedium)),
                          TextButton.icon(
                            onPressed: onClips,
                            icon: const Icon(Icons.play_circle_fill_rounded),
                            label: const Text('Watch'),
                          ),
                        ],
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }
}

class _PictureScreen extends StatelessWidget {
  const _PictureScreen(
      {required this.api, required this.sighting, required this.onClips});
  final Api api;
  final Sighting sighting;
  final VoidCallback onClips;

  @override
  Widget build(BuildContext context) {
    final s = sighting;
    final who = s.count == 1 ? '1 person' : '${s.count} people';
    return AnnotatedRegion<SystemUiOverlayStyle>(
      value: SystemUiOverlayStyle.light,
      child: Scaffold(
        backgroundColor: Colors.black,
        appBar: AppBar(
          backgroundColor: Colors.black,
          foregroundColor: Colors.white,
          systemOverlayStyle: SystemUiOverlayStyle.light,
          title: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(s.cameraName,
                  style: const TextStyle(
                      color: Colors.white, fontWeight: FontWeight.w800)),
              Text('${dayLabel(s.date)} at ${hhmm(s.at)}',
                  style: const TextStyle(color: Colors.white60, fontSize: 13)),
            ],
          ),
        ),
        body: Column(
          children: [
            Expanded(
              child: Center(
                child: InteractiveViewer(
                  maxScale: 6,
                  child: Hero(
                    tag: 'sight-${s.camera}-${s.date}-${s.picture}',
                    child: Image(
                      image: api.image(
                          api.personPictureUri(s.camera, s.date, s.picture)),
                      errorBuilder: (_, __, ___) => const Text(
                          'Picture not available',
                          style: TextStyle(color: Colors.white70)),
                    ),
                  ),
                ),
              ),
            ),
            SafeArea(
              top: false,
              child: Padding(
                padding: const EdgeInsets.fromLTRB(16, 8, 16, 12),
                child: Row(
                  children: [
                    Expanded(
                      child: Text(
                          '$who, ${(s.score * 100).round()}% sure. Pinch to zoom.',
                          style: const TextStyle(color: Colors.white70)),
                    ),
                    FilledButton.icon(
                      onPressed: () {
                        Navigator.pop(context);
                        onClips();
                      },
                      icon: const Icon(Icons.play_arrow_rounded),
                      label: const Text('Watch clip'),
                    ),
                  ],
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}
