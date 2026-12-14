import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:gal/gal.dart';
import 'package:path_provider/path_provider.dart';

import '../api.dart';
import '../theme.dart';
import 'live.dart';

String fmtSize(int bytes) {
  if (bytes >= 1e9) return '${(bytes / 1e9).toStringAsFixed(1)} GB';
  if (bytes >= 1e6) return '${(bytes / 1e6).round()} MB';
  return '${(bytes / 1e3).round()} KB';
}

String hhmm(String iso) {
  final t = iso.split('T').last;
  return t.length >= 5 ? t.substring(0, 5) : t;
}

class RecordingsScreen extends StatefulWidget {
  const RecordingsScreen(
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
  State<RecordingsScreen> createState() => _RecordingsScreenState();
}

class _RecordingsScreenState extends State<RecordingsScreen> {
  List<String> _dates = [];
  String? _date;
  List<Clip> _clips = [];
  Clip? _playing;

  /// Clips being saved to the phone, with progress from 0 to 1.
  final Map<String, double> _saving = {};
  late _Filter _filter = widget.peopleOnly ? _Filter.people : _Filter.all;
  String? _message = 'Loading…';

  @override
  void initState() {
    super.initState();
    _loadDates();
  }

  Future<void> _loadDates() async {
    try {
      final d = await widget.api.dates(widget.camera.id);
      setState(() {
        _dates = d;
        _date = d.contains(widget.date)
            ? widget.date
            : (d.isEmpty ? null : d.first);
        _message = d.isEmpty ? 'No recordings for this camera yet.' : null;
      });
      if (_date != null) await _loadDay();
    } catch (e) {
      setState(() => _message = '$e');
    }
  }

  Future<void> _loadDay() async {
    final date = _date;
    if (date == null) return;
    try {
      final clips = await widget.api.clips(widget.camera.id, date);
      setState(() {
        _clips = clips.reversed.toList();
        _message = clips.isEmpty ? 'No recordings on this day.' : null;
      });
    } catch (e) {
      setState(() => _message = '$e');
    }
  }

  Future<void> _deleteClip(Clip c) async {
    final when = '${hhmm(c.start)}–${hhmm(c.end)}';
    final sure = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('Delete this clip?'),
        content: Text(
            'The $when clip (${fmtSize(c.sizeBytes)}) will be deleted for good.'),
        actions: [
          TextButton(
              onPressed: () => Navigator.pop(ctx, false),
              child: const Text('Cancel')),
          TextButton(
            onPressed: () => Navigator.pop(ctx, true),
            style: TextButton.styleFrom(
                foregroundColor: Theme.of(ctx).colorScheme.error),
            child: const Text('Delete'),
          ),
        ],
      ),
    );
    if (sure != true || !mounted) return;
    final messenger = ScaffoldMessenger.of(context);
    try {
      await widget.api.deleteClip(widget.camera.id, c.file);
      setState(() {
        if (_playing?.file == c.file) _playing = null;
        _clips.removeWhere((x) => x.file == c.file);
        if (_clips.isEmpty) _message = 'No recordings on this day.';
      });
      messenger
          .showSnackBar(SnackBar(content: Text('Deleted the $when clip.')));
    } catch (e) {
      messenger.showSnackBar(
          SnackBar(content: Text("Couldn't delete the clip: $e")));
    }
  }

  Future<void> _saveClip(Clip c) async {
    if (_saving.containsKey(c.file)) return;
    final messenger = ScaffoldMessenger.of(context);
    final when = '${hhmm(c.start)} – ${hhmm(c.end)}';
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

  String _dateLabel(String d) {
    final t = DateTime.tryParse(d);
    if (t == null) return d;
    final now = DateTime.now();
    final today = DateTime(now.year, now.month, now.day);
    final diff = today.difference(DateTime(t.year, t.month, t.day)).inDays;
    if (diff == 0) return 'Today';
    if (diff == 1) return 'Yesterday';
    const months = [
      'Jan',
      'Feb',
      'Mar',
      'Apr',
      'May',
      'Jun',
      'Jul',
      'Aug',
      'Sep',
      'Oct',
      'Nov',
      'Dec'
    ];
    return '${months[t.month - 1]} ${t.day}';
  }

  Widget _clipCard(Clip c) {
    final selected = _playing?.file == c.file;
    final look = backupLook(c.backup);
    final t = Theme.of(context).textTheme;
    return Card(
      clipBehavior: ui.Clip.antiAlias,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(18),
        side: BorderSide(
            color: selected ? AppColors.accent : AppColors.line,
            width: selected ? 2 : 1),
      ),
      child: InkWell(
        onTap: () => setState(() => _playing = c),
        child: Padding(
          padding: const EdgeInsets.all(10),
          child: Row(
            children: [
              ClipRRect(
                borderRadius: BorderRadius.circular(12),
                child: SizedBox(
                  width: 112,
                  height: 63,
                  child: Stack(
                    fit: StackFit.expand,
                    children: [
                      const _Placeholder(),
                      if (c.thumbnail)
                        Image.network(
                          widget.api
                              .thumbUri(widget.camera.id, c.file)
                              .toString(),
                          headers: widget.api.mediaHeaders,
                          fit: BoxFit.cover,
                          errorBuilder: (_, __, ___) => const _Placeholder(),
                        ),
                      if (selected)
                        Container(
                          color: Colors.black38,
                          child: const Icon(Icons.equalizer_rounded,
                              color: Colors.white),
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
                        style: t.titleMedium?.copyWith(fontFeatures: const [
                          FontFeature.tabularFigures()
                        ])),
                    const SizedBox(height: 2),
                    Text(fmtSize(c.sizeBytes), style: t.bodySmall),
                    const SizedBox(height: 6),
                    Wrap(
                      spacing: 6,
                      runSpacing: 4,
                      children: [
                        if (c.person)
                          const Pill(
                              label: 'Person',
                              color: AppColors.red,
                              icon: Icons.person_rounded),
                        if (c.motion)
                          const Pill(
                              label: 'Motion',
                              color: AppColors.amber,
                              icon: Icons.directions_run_rounded),
                        if (look != null)
                          Pill(
                              label: look.label,
                              color: look.color,
                              icon: look.icon),
                      ],
                    ),
                  ],
                ),
              ),
              if (_saving.containsKey(c.file))
                SizedBox(
                  width: 48,
                  height: 48,
                  child: Center(
                    child: SizedBox(
                      width: 22,
                      height: 22,
                      child: CircularProgressIndicator(
                        strokeWidth: 2.5,
                        value: _saving[c.file]! > 0 ? _saving[c.file] : null,
                      ),
                    ),
                  ),
                )
              else
                IconButton(
                  icon: const Icon(Icons.download_rounded,
                      color: AppColors.accent),
                  tooltip: 'Save to phone',
                  onPressed: () => _saveClip(c),
                ),
              IconButton(
                icon: const Icon(Icons.delete_outline_rounded,
                    color: AppColors.muted),
                tooltip: 'Delete clip',
                onPressed: () => _deleteClip(c),
              ),
            ],
          ),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final shown = _clips
        .where((c) => switch (_filter) {
              _Filter.motion => c.motion,
              _Filter.people => c.person,
              _Filter.backedUp => c.backup == 'done',
              _Filter.all => true,
            })
        .toList();
    final backedUp = _clips.where((c) => c.backup == 'done').length;
    final total = _clips.fold<int>(0, (n, c) => n + c.sizeBytes);
    final t = Theme.of(context).textTheme;
    return Scaffold(
      appBar: AppBar(
        title: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(widget.camera.name),
            Text('Recordings', style: t.bodySmall),
          ],
        ),
      ),
      body: Column(
        children: [
          if (_playing != null)
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 0, 16, 8),
              child: VideoView(
                key: ValueKey(_playing!.file),
                api: widget.api,
                uri: widget.api.clipUri(widget.camera.id, _playing!.file),
                caption: '${hhmm(_playing!.start)} – ${hhmm(_playing!.end)}',
                onClose: () => setState(() => _playing = null),
              ),
            ),
          if (_dates.isNotEmpty)
            SizedBox(
              height: 48,
              child: ListView.separated(
                padding: const EdgeInsets.symmetric(horizontal: 16),
                scrollDirection: Axis.horizontal,
                itemCount: _dates.length,
                separatorBuilder: (_, __) => const SizedBox(width: 8),
                itemBuilder: (_, i) {
                  final d = _dates[i];
                  return ChoiceChip(
                    label: Text(_dateLabel(d)),
                    selected: d == _date,
                    showCheckmark: false,
                    onSelected: (_) {
                      setState(() => _date = d);
                      _loadDay();
                    },
                  );
                },
              ),
            ),
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 8, 16, 4),
            child: SegmentedButton<_Filter>(
              showSelectedIcon: false,
              segments: const [
                ButtonSegment(value: _Filter.all, label: Text('All')),
                ButtonSegment(value: _Filter.motion, label: Text('Motion')),
                ButtonSegment(value: _Filter.people, label: Text('People')),
                ButtonSegment(
                    value: _Filter.backedUp, label: Text('Backed up')),
              ],
              selected: {_filter},
              onSelectionChanged: (v) => setState(() => _filter = v.first),
            ),
          ),
          if (_message == null)
            Padding(
              padding: const EdgeInsets.fromLTRB(20, 6, 20, 6),
              child: Row(
                children: [
                  Text('${_clips.length} clips · ${fmtSize(total)}',
                      style: t.bodySmall),
                  const Spacer(),
                  const Icon(Icons.cloud_done_rounded,
                      size: 15, color: AppColors.green),
                  const SizedBox(width: 4),
                  Text('$backedUp backed up', style: t.bodySmall),
                ],
              ),
            ),
          Expanded(
            child: _message != null
                ? Center(
                    child: Text(_message!,
                        style: t.bodyLarge?.copyWith(color: AppColors.muted)))
                : RefreshIndicator(
                    onRefresh: _loadDay,
                    child: shown.isEmpty
                        ? ListView(children: [
                            Padding(
                              padding: const EdgeInsets.all(40),
                              child: Center(
                                child: Text(
                                  switch (_filter) {
                                    _Filter.motion => 'No motion on this day.',
                                    _Filter.people =>
                                      'No people seen on this day.',
                                    _ => 'Nothing backed up on this day yet.',
                                  },
                                  style: t.bodyLarge
                                      ?.copyWith(color: AppColors.muted),
                                ),
                              ),
                            ),
                          ])
                        : ListView.separated(
                            padding: const EdgeInsets.fromLTRB(16, 4, 16, 24),
                            itemCount: shown.length,
                            separatorBuilder: (_, __) =>
                                const SizedBox(height: 10),
                            itemBuilder: (_, i) => _clipCard(shown[i]),
                          ),
                  ),
          ),
        ],
      ),
    );
  }
}

enum _Filter { all, motion, people, backedUp }

class _Placeholder extends StatelessWidget {
  const _Placeholder();

  @override
  Widget build(BuildContext context) => Container(
        color: const Color(0xFF1C2238),
        child: const Icon(Icons.movie_rounded, color: Colors.white38),
      );
}
