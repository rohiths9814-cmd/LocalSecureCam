import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:gal/gal.dart';
import 'package:path_provider/path_provider.dart';

import '../api.dart';
import '../format.dart';
import '../theme.dart';
import 'live.dart';

export '../format.dart' show fmtSize, hhmm;

/// The Recordings tab: pick a camera, a day, and play or save its clips.
class RecordingsTab extends StatefulWidget {
  const RecordingsTab({super.key, required this.api, required this.cameras});
  final Api api;
  final List<Camera> cameras;

  @override
  State<RecordingsTab> createState() => RecordingsTabState();
}

class RecordingsTabState extends State<RecordingsTab> {
  String? _camera;

  /// Switches to this camera's recordings.
  void show(String cameraId) => setState(() => _camera = cameraId);

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    final cams = widget.cameras;
    final cam =
        cams.where((c) => c.id == _camera).firstOrNull ?? cams.firstOrNull;
    return SafeArea(
      bottom: false,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsets.fromLTRB(20, 14, 20, 12),
            child: Text('Recordings', style: t.headlineMedium),
          ),
          if (cams.length > 1)
            ChipRow<Camera>(
              items: cams,
              selected: cam!,
              label: (c) => c.name,
              icon: (_) => Icons.videocam_rounded,
              onSelected: (c) => setState(() => _camera = c.id),
            ),
          Expanded(
            child: cam == null
                ? const Center(child: CircularProgressIndicator())
                : RecordingsBody(
                    key: ValueKey(cam.id), api: widget.api, camera: cam),
          ),
        ],
      ),
    );
  }
}

/// One camera's recordings as a page of its own, e.g. from an alert.
class RecordingsScreen extends StatelessWidget {
  const RecordingsScreen(
      {super.key,
      required this.api,
      required this.camera,
      this.date,
      this.peopleOnly = false});
  final Api api;
  final Camera camera;
  final String? date;
  final bool peopleOnly;

  @override
  Widget build(BuildContext context) => Scaffold(
        appBar: AppBar(
          title: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(camera.name),
              Text('Recordings', style: Theme.of(context).textTheme.bodySmall),
            ],
          ),
        ),
        body: RecordingsBody(
            api: api, camera: camera, date: date, peopleOnly: peopleOnly),
      );
}

enum _Filter { all, people, motion, backedUp }

class RecordingsBody extends StatefulWidget {
  const RecordingsBody(
      {super.key,
      required this.api,
      required this.camera,
      this.date,
      this.peopleOnly = false});
  final Api api;
  final Camera camera;

  /// Open on this day (YYYY-MM-DD) instead of the newest.
  final String? date;

  /// Start with only the clips where a person was seen.
  final bool peopleOnly;

  @override
  State<RecordingsBody> createState() => _RecordingsBodyState();
}

class _RecordingsBodyState extends State<RecordingsBody> {
  List<String> _dates = [];
  String? _date;
  List<Clip> _clips = [];
  Clip? _playing;
  bool _loading = true;
  String? _message;

  /// Clips being saved to the phone, with progress from 0 to 1.
  final Map<String, double> _saving = {};
  late _Filter _filter = widget.peopleOnly ? _Filter.people : _Filter.all;

  @override
  void initState() {
    super.initState();
    _loadDates();
  }

  Future<void> _loadDates() async {
    try {
      final d = await widget.api.dates(widget.camera.id);
      if (!mounted) return;
      setState(() {
        _dates = d;
        _date = d.contains(widget.date)
            ? widget.date
            : (d.isEmpty ? null : d.first);
        _loading = _date != null;
        _message = d.isEmpty ? 'No recordings for this camera yet.' : null;
      });
      if (_date != null) await _loadDay();
    } catch (e) {
      if (mounted) {
        setState(() {
          _loading = false;
          _message = '$e';
        });
      }
    }
  }

  Future<void> _loadDay() async {
    final date = _date;
    if (date == null) return;
    try {
      final clips = await widget.api.clips(widget.camera.id, date);
      if (!mounted || date != _date) return;
      setState(() {
        _clips = clips.reversed.toList();
        _loading = false;
        _message = null;
      });
    } catch (e) {
      if (mounted) {
        setState(() {
          _loading = false;
          _message = '$e';
        });
      }
    }
  }

  void _pickDay(String d) {
    if (d == _date) return;
    setState(() {
      _date = d;
      _loading = true;
      _clips = [];
      _playing = null;
    });
    _loadDay();
  }

  /// Takes the clip off the list at once and deletes it a few seconds later,
  /// unless Undo is pressed.
  void _deleteClip(Clip c) {
    HapticFeedback.mediumImpact();
    final index = _clips.indexWhere((x) => x.file == c.file);
    if (index < 0) return;
    setState(() {
      if (_playing?.file == c.file) _playing = null;
      _clips.removeAt(index);
    });
    final when = '${hhmm(c.start)}–${hhmm(c.end)}';
    final messenger = ScaffoldMessenger.of(context);
    messenger.hideCurrentSnackBar();
    var undone = false;
    messenger
        .showSnackBar(SnackBar(
          content: Text('Deleted the $when clip.'),
          duration: const Duration(seconds: 4),
          action: SnackBarAction(
            label: 'Undo',
            onPressed: () {
              undone = true;
              if (mounted) {
                setState(() => _clips.insert(index.clamp(0, _clips.length), c));
              }
            },
          ),
        ))
        .closed
        .then((_) async {
      if (undone) return;
      try {
        await widget.api.deleteClip(widget.camera.id, c.file);
      } catch (e) {
        if (mounted) {
          setState(() => _clips.insert(index.clamp(0, _clips.length), c));
        }
        messenger.showSnackBar(
            SnackBar(content: Text("Couldn't delete the clip: $e")));
      }
    });
  }

  Future<void> _saveClip(Clip c) async {
    if (_saving.containsKey(c.file)) return;
    final messenger = ScaffoldMessenger.of(context);
    final when = '${hhmm(c.start)}–${hhmm(c.end)}';
    if (!await Gal.hasPermission(toAlbum: true) &&
        !await Gal.requestPermission(toAlbum: true)) {
      messenger.showSnackBar(const SnackBar(
          content: Text(
              'Allow the app to save to your gallery in your phone settings.')));
      return;
    }
    setState(() => _saving[c.file] = 0);
    final tmp = File('${(await getTemporaryDirectory()).path}/'
        '${widget.camera.id}_${c.file}');
    try {
      await widget.api.downloadClip(widget.camera.id, c.file, tmp,
          onProgress: (p) {
        if (mounted) setState(() => _saving[c.file] = p);
      });
      await Gal.putVideo(tmp.path, album: 'LocalSecureCam');
      HapticFeedback.lightImpact();
      messenger.showSnackBar(SnackBar(
        content: Text('Saved the $when clip to your gallery.'),
        action: const SnackBarAction(label: 'Open', onPressed: Gal.open),
      ));
    } on GalException catch (e) {
      messenger.showSnackBar(SnackBar(
          content: Text(e.type == GalExceptionType.notEnoughSpace
              ? 'Your phone is out of space.'
              : "Couldn't save the clip to your gallery.")));
    } catch (e) {
      messenger
          .showSnackBar(SnackBar(content: Text("Couldn't download it: $e")));
    } finally {
      if (await tmp.exists()) await tmp.delete();
      if (mounted) setState(() => _saving.remove(c.file));
    }
  }

  void _clipSheet(Clip c) {
    showModalBottomSheet<void>(
      context: context,
      builder: (ctx) => SafeArea(
        child: Padding(
          padding: const EdgeInsets.fromLTRB(12, 0, 12, 12),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Text('${hhmm(c.start)} – ${hhmm(c.end)}',
                  style: Theme.of(ctx).textTheme.titleLarge),
              const SizedBox(height: 8),
              ListTile(
                leading: const IconBubble(
                    icon: Icons.play_arrow_rounded, color: AppColors.accent),
                title: const Text('Play'),
                onTap: () {
                  Navigator.pop(ctx);
                  setState(() => _playing = c);
                },
              ),
              ListTile(
                leading: const IconBubble(
                    icon: Icons.download_rounded, color: AppColors.green),
                title: const Text('Save to phone'),
                subtitle: Text(fmtSize(c.sizeBytes)),
                onTap: () {
                  Navigator.pop(ctx);
                  _saveClip(c);
                },
              ),
              ListTile(
                leading: const IconBubble(
                    icon: Icons.delete_outline_rounded, color: AppColors.red),
                title: const Text('Delete'),
                subtitle: const Text('You can undo it for a few seconds'),
                onTap: () {
                  Navigator.pop(ctx);
                  _deleteClip(c);
                },
              ),
            ],
          ),
        ),
      ),
    );
  }

  bool _matches(Clip c, _Filter f) => switch (f) {
        _Filter.motion => c.motion,
        _Filter.people => c.person,
        _Filter.backedUp => c.backup == 'done',
        _Filter.all => true,
      };

  Widget _dayStrip() => SizedBox(
        height: 74,
        child: ListView.separated(
          padding: const EdgeInsets.symmetric(horizontal: 16),
          scrollDirection: Axis.horizontal,
          itemCount: _dates.length,
          separatorBuilder: (_, __) => const SizedBox(width: 8),
          itemBuilder: (_, i) {
            final d = _dates[i];
            final on = d == _date;
            final p = dayParts(d);
            final label = dayLabel(d);
            return Press(
              onTap: () => _pickDay(d),
              child: AnimatedContainer(
                duration: const Duration(milliseconds: 200),
                width: 58,
                decoration: BoxDecoration(
                  color: on ? AppColors.ink : AppColors.card,
                  borderRadius: BorderRadius.circular(18),
                  border:
                      Border.all(color: on ? AppColors.ink : AppColors.line),
                ),
                child: FittedBox(
                  fit: BoxFit.scaleDown,
                  child: Column(
                    mainAxisAlignment: MainAxisAlignment.center,
                    children: [
                      Text(
                          label == 'Today'
                              ? 'Today'
                              : label == 'Yesterday'
                                  ? 'Yest.'
                                  : p.weekday,
                          style: TextStyle(
                              fontSize: 11,
                              fontWeight: FontWeight.w700,
                              color: on ? Colors.white70 : AppColors.muted)),
                      const SizedBox(height: 2),
                      Text(p.day,
                          style: TextStyle(
                              fontSize: 20,
                              fontWeight: FontWeight.w800,
                              color: on ? Colors.white : AppColors.text)),
                      Text(p.month,
                          style: TextStyle(
                              fontSize: 10,
                              color: on ? Colors.white54 : AppColors.faint)),
                    ],
                  ),
                ),
              ),
            );
          },
        ),
      );

  Widget _clipRow(Clip c) {
    final selected = _playing?.file == c.file;
    final look = backupLook(c.backup);
    final t = Theme.of(context).textTheme;
    final saving = _saving[c.file];
    final row = Press(
      onTap: () => setState(() => _playing = c),
      onLongPress: () => _clipSheet(c),
      child: AnimatedContainer(
        duration: const Duration(milliseconds: 200),
        padding: const EdgeInsets.all(8),
        decoration: BoxDecoration(
          color: selected ? AppColors.blueSoft : AppColors.card,
          borderRadius: BorderRadius.circular(20),
          border: Border.all(
              color: selected ? AppColors.accent : Colors.transparent,
              width: 1.5),
          boxShadow: selected ? null : AppColors.softShadow,
        ),
        child: Row(
          children: [
            ClipRRect(
              borderRadius: BorderRadius.circular(14),
              child: SizedBox(
                width: 118,
                height: 66,
                child: Stack(
                  fit: StackFit.expand,
                  children: [
                    const _Placeholder(),
                    if (c.thumbnail)
                      Image(
                        image: widget.api.image(
                            widget.api.thumbUri(widget.camera.id, c.file)),
                        fit: BoxFit.cover,
                        errorBuilder: (_, __, ___) => const _Placeholder(),
                      ),
                    if (selected)
                      const ColoredBox(
                        color: Colors.black38,
                        child:
                            Icon(Icons.equalizer_rounded, color: Colors.white),
                      ),
                    Positioned(
                      right: 5,
                      bottom: 5,
                      child: Container(
                        padding: const EdgeInsets.symmetric(
                            horizontal: 5, vertical: 1),
                        decoration: BoxDecoration(
                          color: Colors.black54,
                          borderRadius: BorderRadius.circular(6),
                        ),
                        child: Text(clipLength(c.start, c.end),
                            style: const TextStyle(
                                color: Colors.white,
                                fontSize: 10,
                                fontWeight: FontWeight.w700)),
                      ),
                    ),
                  ],
                ),
              ),
            ),
            const SizedBox(width: 12),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text('${hhmm(c.start)} – ${hhmm(c.end)}',
                      style: t.titleMedium?.copyWith(
                          fontFeatures: const [FontFeature.tabularFigures()])),
                  const SizedBox(height: 6),
                  Wrap(
                    spacing: 5,
                    runSpacing: 4,
                    children: [
                      if (c.person)
                        const Pill(
                            label: 'Person',
                            color: AppColors.red,
                            icon: Icons.person_rounded),
                      if (c.motion && !c.person)
                        const Pill(
                            label: 'Motion',
                            color: AppColors.amber,
                            icon: Icons.directions_run_rounded),
                      if (look != null)
                        Pill(
                            label: look.label,
                            color: look.color,
                            icon: look.icon),
                      if (!c.person && !c.motion && look == null)
                        Text(fmtSize(c.sizeBytes), style: t.bodySmall),
                    ],
                  ),
                ],
              ),
            ),
            if (saving != null)
              SizedBox(
                width: 44,
                height: 44,
                child: Center(
                  child: SizedBox(
                    width: 22,
                    height: 22,
                    child: CircularProgressIndicator(
                        strokeWidth: 2.5, value: saving > 0 ? saving : null),
                  ),
                ),
              )
            else
              IconButton(
                icon:
                    const Icon(Icons.download_rounded, color: AppColors.accent),
                tooltip: 'Save to phone',
                onPressed: () => _saveClip(c),
              ),
          ],
        ),
      ),
    );
    return Dismissible(
      key: ValueKey(c.file),
      direction: DismissDirection.endToStart,
      onDismissed: (_) => _deleteClip(c),
      background: Container(
        alignment: Alignment.centerRight,
        padding: const EdgeInsets.only(right: 24),
        decoration: BoxDecoration(
          color: AppColors.red,
          borderRadius: BorderRadius.circular(20),
        ),
        child: const Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Icon(Icons.delete_outline_rounded, color: Colors.white),
            SizedBox(width: 6),
            Text('Delete',
                style: TextStyle(
                    color: Colors.white, fontWeight: FontWeight.w800)),
          ],
        ),
      ),
      child: row,
    );
  }

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    final shown = _clips.where((c) => _matches(c, _filter)).toList();
    final total = _clips.fold<int>(0, (n, c) => n + c.sizeBytes);

    // Group the clips by hour, newest first.
    final groups = <String, List<Clip>>{};
    for (final c in shown) {
      groups
          .putIfAbsent('${hhmm(c.start).substring(0, 2)}:00', () => [])
          .add(c);
    }

    final list = <Widget>[
      if (_dates.isNotEmpty) ...[_dayStrip(), const SizedBox(height: 10)],
      if (_clips.isNotEmpty)
        ChipRow<_Filter>(
          items: _Filter.values,
          selected: _filter,
          label: (f) {
            final n = _clips.where((c) => _matches(c, f)).length;
            return switch (f) {
              _Filter.all => 'All $n',
              _Filter.people => 'People $n',
              _Filter.motion => 'Motion $n',
              _Filter.backedUp => 'Backed up $n',
            };
          },
          icon: (f) => switch (f) {
            _Filter.all => null,
            _Filter.people => Icons.person_rounded,
            _Filter.motion => Icons.directions_run_rounded,
            _Filter.backedUp => Icons.cloud_done_rounded,
          },
          onSelected: (f) => setState(() => _filter = f),
        ),
      if (_clips.isNotEmpty)
        Padding(
          padding: const EdgeInsets.fromLTRB(20, 10, 20, 0),
          child: Text(
              '${_clips.length} clips · ${fmtSize(total)} · swipe left to delete, hold for more',
              style: t.bodySmall),
        ),
      if (_loading)
        for (var i = 0; i < 4; i++)
          const Padding(
            padding: EdgeInsets.fromLTRB(16, 12, 16, 0),
            child: Skeleton(height: 82, radius: 20),
          )
      else if (_message != null)
        EmptyState(icon: Icons.video_library_outlined, title: _message!)
      else if (shown.isEmpty)
        EmptyState(
          icon: switch (_filter) {
            _Filter.people => Icons.person_off_outlined,
            _Filter.motion => Icons.nights_stay_outlined,
            _ => Icons.cloud_queue_rounded,
          },
          title: switch (_filter) {
            _Filter.people => 'Nobody seen on this day',
            _Filter.motion => 'A quiet day, no motion',
            _Filter.backedUp => 'Nothing backed up on this day yet',
            _Filter.all => 'No recordings on this day',
          },
        )
      else
        for (final g in groups.entries) ...[
          Padding(
            padding: const EdgeInsets.fromLTRB(20, 18, 20, 8),
            child: Text(g.key, style: t.labelSmall),
          ),
          for (final (i, c) in g.value.indexed)
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 0, 16, 10),
              child: FadeIn(index: i, child: _clipRow(c)),
            ),
        ],
      const SizedBox(height: 24),
    ];

    return Column(
      children: [
        AnimatedSize(
          duration: const Duration(milliseconds: 280),
          curve: Curves.easeOutCubic,
          child: _playing == null
              ? const SizedBox(width: double.infinity)
              : Padding(
                  padding: const EdgeInsets.fromLTRB(16, 4, 16, 10),
                  child: VideoView(
                    key: ValueKey(_playing!.file),
                    api: widget.api,
                    uri: widget.api.clipUri(widget.camera.id, _playing!.file),
                    caption:
                        '${hhmm(_playing!.start)} – ${hhmm(_playing!.end)}',
                    onClose: () => setState(() => _playing = null),
                  ),
                ),
        ),
        Expanded(
          child: RefreshIndicator(
            onRefresh: _loadDay,
            child: ListView(
              padding: const EdgeInsets.only(top: 4),
              children: list,
            ),
          ),
        ),
      ],
    );
  }
}

class _Placeholder extends StatelessWidget {
  const _Placeholder();

  @override
  Widget build(BuildContext context) => Container(
        decoration: const BoxDecoration(gradient: AppColors.inkGradient),
        child: const Icon(Icons.movie_rounded, color: Colors.white24),
      );
}
