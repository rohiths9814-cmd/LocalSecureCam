import 'package:flutter/material.dart';

import '../api.dart';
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
  const RecordingsScreen({super.key, required this.api, required this.camera});
  final Api api;
  final Camera camera;

  @override
  State<RecordingsScreen> createState() => _RecordingsScreenState();
}

class _RecordingsScreenState extends State<RecordingsScreen> {
  List<String> _dates = [];
  String? _date;
  List<Clip> _clips = [];
  Clip? _playing;
  bool _motionOnly = false;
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
        _date = d.isEmpty ? null : d.first;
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
        content: Text('The $when clip (${fmtSize(c.sizeBytes)}) will be deleted for good.'),
        actions: [
          TextButton(onPressed: () => Navigator.pop(ctx, false), child: const Text('Cancel')),
          TextButton(
            onPressed: () => Navigator.pop(ctx, true),
            style: TextButton.styleFrom(foregroundColor: Theme.of(ctx).colorScheme.error),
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
      messenger.showSnackBar(SnackBar(content: Text('Deleted the $when clip.')));
    } catch (e) {
      messenger.showSnackBar(SnackBar(content: Text("Couldn't delete the clip: $e")));
    }
  }

  @override
  Widget build(BuildContext context) {
    final shown = _clips.where((c) => !_motionOnly || c.motion).toList();
    return Scaffold(
      appBar: AppBar(title: Text('${widget.camera.name}: recordings')),
      body: Column(
        children: [
          if (_playing != null)
            VideoView(
              key: ValueKey(_playing!.file),
              api: widget.api,
              uri: widget.api.clipUri(widget.camera.id, _playing!.file),
            ),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 12),
            child: Row(
              children: [
                DropdownButton<String>(
                  value: _date,
                  items: [
                    for (final d in _dates) DropdownMenuItem(value: d, child: Text(d)),
                  ],
                  onChanged: (d) {
                    setState(() => _date = d);
                    _loadDay();
                  },
                ),
                const Spacer(),
                const Text('Motion only'),
                Switch(value: _motionOnly, onChanged: (v) => setState(() => _motionOnly = v)),
              ],
            ),
          ),
          Expanded(
            child: _message != null
                ? Center(child: Text(_message!))
                : RefreshIndicator(
                    onRefresh: _loadDay,
                    child: ListView.builder(
                      itemCount: shown.length,
                      itemBuilder: (_, i) {
                        final c = shown[i];
                        return ListTile(
                          selected: _playing?.file == c.file,
                          leading: SizedBox(
                            width: 96,
                            height: 54,
                            child: c.thumbnail
                                ? ClipRRect(
                                    borderRadius: BorderRadius.circular(6),
                                    child: Image.network(
                                      widget.api.thumbUri(widget.camera.id, c.file).toString(),
                                      headers: widget.api.mediaHeaders,
                                      fit: BoxFit.cover,
                                      errorBuilder: (_, __, ___) => const Icon(Icons.movie),
                                    ),
                                  )
                                : const Icon(Icons.movie),
                          ),
                          title: Text('${hhmm(c.start)}–${hhmm(c.end)}'),
                          subtitle: Text(fmtSize(c.sizeBytes)),
                          trailing: Row(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              if (c.motion)
                                const Chip(label: Text('Motion'), visualDensity: VisualDensity.compact),
                              IconButton(
                                icon: const Icon(Icons.delete_outline),
                                tooltip: 'Delete clip',
                                onPressed: () => _deleteClip(c),
                              ),
                            ],
                          ),
                          onTap: () => setState(() => _playing = c),
                        );
                      },
                    ),
                  ),
          ),
        ],
      ),
    );
  }
}
