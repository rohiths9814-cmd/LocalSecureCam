import 'package:flutter/material.dart';

import '../api.dart';
import '../theme.dart';

/// Lets the user draw where on a camera's picture a person counts.
class ZonesScreen extends StatefulWidget {
  const ZonesScreen(
      {super.key, required this.api, required this.camera, this.picture});
  final Api api;
  final Camera camera;

  /// A recent picture from the camera to draw on, if there is one.
  final Uri? picture;

  @override
  State<ZonesScreen> createState() => _ZonesScreenState();
}

class _ZonesScreenState extends State<ZonesScreen> {
  static const maxZones = 8;
  late final List<Zone> _zones = [...widget.camera.zones];
  Offset? _start;
  Rect? _drawing;
  int? _selected;
  bool _saving = false;
  bool _changed = false;

  static const _colors = [
    AppColors.accent,
    AppColors.green,
    AppColors.amber,
    AppColors.violet,
    AppColors.red,
  ];

  Color _color(int i) => _colors[i % _colors.length];

  Offset _frac(Offset p, Size s) => Offset(
      (p.dx / s.width).clamp(0.0, 1.0), (p.dy / s.height).clamp(0.0, 1.0));

  void _down(Offset p, Size s) {
    final f = _frac(p, s);
    // Tapping inside a zone picks it; otherwise start a new one.
    for (var i = _zones.length - 1; i >= 0; i--) {
      final z = _zones[i];
      if (Rect.fromLTWH(z.x, z.y, z.w, z.h).contains(f)) {
        setState(() => _selected = i);
        _start = null;
        return;
      }
    }
    if (_zones.length >= maxZones) {
      toast(context, 'A camera can have $maxZones zones at most');
      _start = null;
      return;
    }
    setState(() {
      _selected = null;
      _start = f;
      _drawing = Rect.fromPoints(f, f);
    });
  }

  void _move(Offset p, Size s) {
    final start = _start;
    if (start == null) return;
    setState(() => _drawing = Rect.fromPoints(start, _frac(p, s)));
  }

  void _up() {
    final r = _drawing;
    _start = null;
    if (r == null) return;
    setState(() {
      _drawing = null;
      // Ignore taps and slips; a zone needs some size.
      if (r.width >= 0.04 && r.height >= 0.04) {
        _zones.add(Zone(r.left, r.top, r.width, r.height));
        _selected = _zones.length - 1;
        _changed = true;
      }
    });
  }

  void _remove(int i) => setState(() {
        _zones.removeAt(i);
        _selected = null;
        _changed = true;
      });

  Future<void> _save() async {
    setState(() => _saving = true);
    try {
      final warning = await widget.api.setZones(widget.camera.id, _zones);
      if (!mounted) return;
      toast(
          context,
          warning != null
              ? 'Changed until the recorder restarts: $warning'
              : _zones.isEmpty
                  ? 'Watching the whole picture on ${widget.camera.name}'
                  : 'Watch zones saved for ${widget.camera.name}');
      Navigator.pop(context, true);
    } catch (e) {
      if (mounted) {
        setState(() => _saving = false);
        toast(context, '$e');
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    return Scaffold(
      appBar: AppBar(title: Text('Watch zones · ${widget.camera.name}')),
      // The picture stays out of the scrolling list, so dragging on it
      // draws a zone instead of scrolling the page.
      body: SafeArea(
        child: Padding(
          padding: const EdgeInsets.fromLTRB(16, 8, 16, 16),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Text(
                _zones.isEmpty
                    ? 'Alerts come for people anywhere in the picture. Drag on the picture to mark the part to watch.'
                    : 'Alerts come only for people standing inside a zone. Drag to add another, or remove one below.',
                style: t.bodyMedium?.copyWith(color: AppColors.muted),
              ),
              const SizedBox(height: 14),
              ClipRRect(
                borderRadius: BorderRadius.circular(18),
                child: AspectRatio(
                  aspectRatio: 16 / 9,
                  child: LayoutBuilder(builder: (context, box) {
                    final size = box.biggest;
                    return GestureDetector(
                      key: const Key('zone-picture'),
                      onPanDown: (d) => _down(d.localPosition, size),
                      onPanUpdate: (d) => _move(d.localPosition, size),
                      onPanEnd: (_) => _up(),
                      onPanCancel: _up,
                      child: Stack(
                        fit: StackFit.expand,
                        children: [
                          Container(color: AppColors.ink),
                          if (widget.picture != null)
                            Image(
                              image: widget.api.image(widget.picture!),
                              fit: BoxFit.fill,
                              errorBuilder: (_, __, ___) => const SizedBox(),
                            )
                          else
                            const Center(
                              child: Text('No recent picture yet',
                                  style: TextStyle(color: Colors.white70)),
                            ),
                          CustomPaint(
                            painter: _ZonePainter(
                              zones: _zones,
                              drawing: _drawing,
                              selected: _selected,
                              color: _color,
                            ),
                          ),
                        ],
                      ),
                    );
                  }),
                ),
              ),
              const SizedBox(height: 16),
              Expanded(
                child: ListView(
                  children: [
                    if (_zones.isEmpty)
                      const SoftCard(
                        child: Row(
                          children: [
                            IconBubble(
                                icon: Icons.fullscreen_rounded,
                                color: AppColors.accent),
                            SizedBox(width: 12),
                            Expanded(
                              child: Text('Whole picture is watched',
                                  style:
                                      TextStyle(fontWeight: FontWeight.w700)),
                            ),
                          ],
                        ),
                      )
                    else
                      for (var i = 0; i < _zones.length; i++)
                        Padding(
                          padding: const EdgeInsets.only(bottom: 8),
                          child: SoftCard(
                            padding: const EdgeInsets.symmetric(
                                horizontal: 14, vertical: 8),
                            onTap: () => setState(() => _selected = i),
                            child: Row(
                              children: [
                                Container(
                                  width: 14,
                                  height: 14,
                                  decoration: BoxDecoration(
                                      color: _color(i),
                                      borderRadius: BorderRadius.circular(4)),
                                ),
                                const SizedBox(width: 12),
                                Expanded(
                                  child: Text('Zone ${i + 1}',
                                      style: TextStyle(
                                          fontWeight: _selected == i
                                              ? FontWeight.w800
                                              : FontWeight.w600)),
                                ),
                                TextButton.icon(
                                  onPressed: () => _remove(i),
                                  icon:
                                      const Icon(Icons.delete_outline_rounded),
                                  label: const Text('Remove'),
                                ),
                              ],
                            ),
                          ),
                        ),
                    const SizedBox(height: 8),
                    Text(
                      'A person counts when their feet are inside a zone, so include the ground where people walk. Recording and motion clips are not affected.',
                      style: t.bodySmall?.copyWith(color: AppColors.muted),
                    ),
                  ],
                ),
              ),
              const SizedBox(height: 12),
              Row(
                children: [
                  if (_zones.isNotEmpty)
                    Expanded(
                      child: OutlinedButton(
                        onPressed: _saving
                            ? null
                            : () => setState(() {
                                  _zones.clear();
                                  _selected = null;
                                  _changed = true;
                                }),
                        child: const Text('Clear all'),
                      ),
                    ),
                  if (_zones.isNotEmpty) const SizedBox(width: 12),
                  Expanded(
                    child: FilledButton(
                      onPressed: _saving || !_changed ? null : _save,
                      child: Text(_saving ? 'Saving…' : 'Save'),
                    ),
                  ),
                ],
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _ZonePainter extends CustomPainter {
  _ZonePainter(
      {required this.zones,
      required this.drawing,
      required this.selected,
      required this.color});
  final List<Zone> zones;
  final Rect? drawing;
  final int? selected;
  final Color Function(int) color;

  @override
  void paint(Canvas canvas, Size size) {
    Rect px(Rect f) => Rect.fromLTWH(f.left * size.width, f.top * size.height,
        f.width * size.width, f.height * size.height);
    if (zones.isNotEmpty) {
      // Dim what isn't watched.
      final outside = Path()
        ..fillType = PathFillType.evenOdd
        ..addRect(Offset.zero & size);
      for (final z in zones) {
        outside.addRect(px(Rect.fromLTWH(z.x, z.y, z.w, z.h)));
      }
      canvas.drawPath(outside, Paint()..color = Colors.black45);
    }
    for (var i = 0; i < zones.length; i++) {
      final z = zones[i];
      final r = px(Rect.fromLTWH(z.x, z.y, z.w, z.h));
      final c = color(i);
      canvas.drawRect(r, Paint()..color = c.withValues(alpha: 0.18));
      canvas.drawRect(
          r,
          Paint()
            ..color = c
            ..style = PaintingStyle.stroke
            ..strokeWidth = selected == i ? 3.5 : 2);
      final label = TextPainter(
        text: TextSpan(
            text: '${i + 1}',
            style: const TextStyle(
                color: Colors.white,
                fontWeight: FontWeight.w800,
                fontSize: 13)),
        textDirection: TextDirection.ltr,
      )..layout();
      final tag = Rect.fromLTWH(r.left, r.top, label.width + 12, 20);
      canvas.drawRect(tag, Paint()..color = c);
      label.paint(canvas, Offset(r.left + 6, r.top + 2));
    }
    final d = drawing;
    if (d != null) {
      canvas.drawRect(
          px(d),
          Paint()
            ..color = Colors.white
            ..style = PaintingStyle.stroke
            ..strokeWidth = 2);
    }
  }

  @override
  bool shouldRepaint(_ZonePainter old) => true;
}
