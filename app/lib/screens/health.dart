import 'dart:math' as math;

import 'package:flutter/material.dart';

import '../api.dart';
import '../format.dart';
import '../theme.dart';

export '../format.dart' show ago, shortTime;

/// System: how the recorder, its drive, backup and alerts are doing, and
/// this phone's sign-in.
class HealthView extends StatelessWidget {
  const HealthView({
    super.key,
    required this.api,
    required this.health,
    required this.error,
    required this.onRefresh,
    required this.onSignOut,
  });
  final Api api;
  final Map<String, dynamic>? health;
  final String? error;
  final Future<void> Function() onRefresh;
  final VoidCallback onSignOut;

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    final h = health;
    final children = <Widget>[
      Padding(
        padding: const EdgeInsets.symmetric(horizontal: 4),
        child: Text('System', style: t.headlineMedium),
      ),
      const SizedBox(height: 14),
    ];

    if (h == null) {
      children.add(error == null
          ? const Column(children: [
              Skeleton(height: 70, radius: 22),
              SizedBox(height: 12),
              Skeleton(height: 150, radius: 22),
            ])
          : EmptyState(
              icon: Icons.wifi_off_rounded,
              title: "Can't reach the recorder",
              hint: error));
    } else {
      final s = h['storage'] as Map<String, dynamic>;
      final a = h['alerts'] as Map<String, dynamic>;
      final b = h['backup'] as Map<String, dynamic>?;
      final ok = h['ok'] == true;
      final up = (h['uptimeSeconds'] as num?)?.toInt() ?? 0;
      final uptime = up >= 86400
          ? '${up ~/ 86400} d ${(up % 86400) ~/ 3600} h'
          : '${up ~/ 3600} h ${(up % 3600) ~/ 60} min';
      children.addAll([
        FadeIn(
          child: Container(
            padding: const EdgeInsets.all(16),
            decoration: BoxDecoration(
              color: (ok ? AppColors.green : AppColors.amber)
                  .withValues(alpha: 0.1),
              borderRadius: BorderRadius.circular(22),
            ),
            child: Row(
              children: [
                Icon(
                    ok
                        ? Icons.verified_user_rounded
                        : Icons.warning_amber_rounded,
                    color: ok ? AppColors.green : AppColors.amber,
                    size: 30),
                const SizedBox(width: 14),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(ok ? 'Everything is working' : 'Needs attention',
                          style: t.titleMedium),
                      Text('Version ${h['version']} · running $uptime',
                          style: t.bodySmall),
                    ],
                  ),
                ),
              ],
            ),
          ),
        ),
        const SizedBox(height: 14),
        FadeIn(index: 1, child: _StorageCard(s: s)),
        const SizedBox(height: 14),
        if (b != null && b['enabled'] == true) ...[
          FadeIn(index: 2, child: _BackupCard(b: b)),
          const SizedBox(height: 14),
        ],
        FadeIn(index: 3, child: _AlertsCard(a: a)),
        if (a['enabled'] == true && a.containsKey('summaryTime')) ...[
          const SizedBox(height: 10),
          FadeIn(
            index: 3,
            child: _SummaryCard(
                api: api,
                time: a['summaryTime'] as String? ?? '',
                onChanged: onRefresh),
          ),
        ],
        const SizedBox(height: 26),
        const SectionTitle('Cameras'),
        for (final (i, c)
            in (h['cameras'] as List).cast<Map<String, dynamic>>().indexed) ...[
          FadeIn(index: i + 4, child: _CameraHealth(c: c)),
          const SizedBox(height: 10),
        ],
      ]);
    }

    children.addAll([
      const SizedBox(height: 18),
      const SectionTitle('This phone'),
      SoftCard(
        padding: const EdgeInsets.fromLTRB(16, 6, 8, 6),
        child: Column(
          children: [
            ListTile(
              contentPadding: EdgeInsets.zero,
              leading: const IconBubble(
                  icon: Icons.router_rounded, color: AppColors.accent),
              title: const Text('Recorder',
                  style: TextStyle(fontWeight: FontWeight.w700)),
              subtitle: Text(api.baseUrl),
            ),
            const Divider(),
            ListTile(
              contentPadding: EdgeInsets.zero,
              leading: const IconBubble(
                  icon: Icons.logout_rounded, color: AppColors.red),
              title: const Text('Sign out',
                  style: TextStyle(
                      fontWeight: FontWeight.w700, color: AppColors.red)),
              subtitle: const Text('Alerts stop coming to this phone'),
              onTap: onSignOut,
            ),
          ],
        ),
      ),
    ]);

    return SafeArea(
      bottom: false,
      child: RefreshIndicator(
        onRefresh: onRefresh,
        child: ListView(
          padding: const EdgeInsets.fromLTRB(16, 14, 16, 28),
          children: children,
        ),
      ),
    );
  }
}

class _StorageCard extends StatelessWidget {
  const _StorageCard({required this.s});
  final Map<String, dynamic> s;

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    final ready = s['ready'] == true;
    final free = (s['freePercent'] as num?)?.toDouble();
    final low = s['low'] == true;
    final color = !ready || low ? AppColors.red : AppColors.accent;
    final total = (s['totalBytes'] as num?)?.toInt();
    final freeBytes = (s['freeBytes'] as num?)?.toInt();
    return SoftCard(
      child: Row(
        children: [
          SizedBox(
            width: 92,
            height: 92,
            child: TweenAnimationBuilder<double>(
              tween: Tween(
                  begin: 0,
                  end: ready && free != null ? (100 - free) / 100 : 0),
              duration: const Duration(milliseconds: 900),
              curve: Curves.easeOutCubic,
              builder: (_, v, __) => CustomPaint(
                painter: _Ring(value: v, color: color),
                child: Center(
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Text(ready && free != null ? '${free.round()}%' : '–',
                          style: t.titleLarge),
                      Text('free', style: t.bodySmall?.copyWith(fontSize: 11)),
                    ],
                  ),
                ),
              ),
            ),
          ),
          const SizedBox(width: 18),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text('Recording drive', style: t.titleMedium),
                const SizedBox(height: 4),
                Text(
                  !ready
                      ? 'Not ready: not mounted, or not encrypted when that is required.'
                      : [
                          if (freeBytes != null && total != null)
                            '${fmtSize(freeBytes)} free of ${fmtSize(total)}',
                          if (low) 'Running low, old clips are removed first',
                        ].join('\n'),
                  style: t.bodySmall?.copyWith(height: 1.4),
                ),
                const SizedBox(height: 8),
                if (ready)
                  Pill(
                    label:
                        s['encrypted'] == true ? 'Encrypted' : 'Not encrypted',
                    color: s['encrypted'] == true
                        ? AppColors.green
                        : AppColors.faint,
                    icon: s['encrypted'] == true
                        ? Icons.lock_rounded
                        : Icons.lock_open_rounded,
                  ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

class _Ring extends CustomPainter {
  _Ring({required this.value, required this.color});
  final double value;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final r = Rect.fromLTWH(5, 5, size.width - 10, size.height - 10);
    final bg = Paint()
      ..color = AppColors.line
      ..style = PaintingStyle.stroke
      ..strokeWidth = 9;
    final fg = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeCap = StrokeCap.round
      ..strokeWidth = 9;
    canvas.drawArc(r, 0, 2 * math.pi, false, bg);
    if (value > 0) {
      canvas.drawArc(
          r, -math.pi / 2, 2 * math.pi * value.clamp(0, 1), false, fg);
    }
  }

  @override
  bool shouldRepaint(_Ring old) => old.value != value || old.color != color;
}

class _BackupCard extends StatelessWidget {
  const _BackupCard({required this.b});
  final Map<String, dynamic> b;

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    final err = b['lastError'] as String?;
    final queued = (b['queued'] as num? ?? 0).toInt();
    return SoftCard(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              IconBubble(
                icon: err != null
                    ? Icons.cloud_off_rounded
                    : Icons.cloud_done_rounded,
                color: err != null ? AppColors.red : AppColors.green,
              ),
              const SizedBox(width: 12),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('Backup', style: t.titleMedium),
                    if ((b['remote'] as String?)?.isNotEmpty == true)
                      Text('To ${b['remote']}', style: t.bodySmall),
                  ],
                ),
              ),
            ],
          ),
          const SizedBox(height: 14),
          Row(
            children: [
              _Figure(
                  value: ago(b['lastUpload'] as String?).replaceAll(' ago', ''),
                  label: 'last upload'),
              _Figure(value: '${b['uploaded']}', label: 'uploaded'),
              _Figure(value: '$queued', label: 'waiting'),
            ],
          ),
          if (err != null) ...[
            const SizedBox(height: 12),
            Container(
              width: double.infinity,
              padding: const EdgeInsets.all(12),
              decoration: BoxDecoration(
                color: AppColors.red.withValues(alpha: 0.08),
                borderRadius: BorderRadius.circular(14),
              ),
              child: Text(
                  'Last problem${b['lastErrorAt'] != null ? ' ${ago(b['lastErrorAt'] as String?)}' : ''}: $err',
                  style: const TextStyle(color: AppColors.red)),
            ),
          ],
        ],
      ),
    );
  }
}

class _Figure extends StatelessWidget {
  const _Figure({required this.value, required this.label});
  final String value;
  final String label;

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    return Expanded(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(value,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: t.titleLarge),
          Text(label, style: t.bodySmall),
        ],
      ),
    );
  }
}

class _AlertsCard extends StatelessWidget {
  const _AlertsCard({required this.a});
  final Map<String, dynamic> a;

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    final on = a['enabled'] == true;
    final armed = a['armed'] == true;
    final home = a['home'] == true;
    final services = (a['services'] as List? ?? [])
        .map((x) => switch (x) {
              'app' => 'this app',
              'telegram' => 'Telegram',
              'ntfy' => 'ntfy',
              _ => '$x',
            })
        .join(', ');
    final state = !on
        ? 'Off on the recorder'
        : !armed
            ? 'Paused'
            : home
                ? 'Resting while you are home'
                : 'On';
    return SoftCard(
      child: Row(
        children: [
          IconBubble(
            icon: on && armed && !home
                ? Icons.notifications_active_rounded
                : Icons.notifications_paused_rounded,
            color: on && armed && !home ? AppColors.accent : AppColors.faint,
          ),
          const SizedBox(width: 12),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text('Alerts: $state', style: t.titleMedium),
                Text(
                    [
                      if (services.isNotEmpty) 'Through $services',
                      'Last sent ${ago(a['lastSent'] as String?)}',
                    ].join(' · '),
                    style: t.bodySmall),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

class _CameraHealth extends StatelessWidget {
  const _CameraHealth({required this.c});
  final Map<String, dynamic> c;

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    final status = c['status'] as String;
    final color = statusColor(status);
    final note = (c['note'] as String?) ??
        (c['wanted'] != true
            ? 'Stopped on purpose'
            : (c['problem'] as String?));
    return SoftCard(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              IconBubble(icon: Icons.videocam_rounded, color: color, size: 38),
              const SizedBox(width: 12),
              Expanded(child: Text(c['name'] as String, style: t.titleMedium)),
              Pill(
                label: statusText[status] ?? status,
                color: color,
                pulse: status == 'RECORDING',
              ),
            ],
          ),
          const SizedBox(height: 12),
          Row(
            children: [
              _Figure(value: '${c['clipsToday']}', label: 'clips today'),
              _Figure(
                  value: fmtSize((c['bytesToday'] as num).toInt()),
                  label: 'recorded today'),
              _Figure(
                  value: ago(c['lastWrite'] as String?).replaceAll(' ago', ''),
                  label: 'last video'),
            ],
          ),
          if (note != null) ...[
            const SizedBox(height: 10),
            Text(note, style: t.bodySmall?.copyWith(color: AppColors.amber)),
          ],
        ],
      ),
    );
  }
}

/// The morning summary's time, with a sheet to change it or send one now.
class _SummaryCard extends StatelessWidget {
  const _SummaryCard(
      {required this.api, required this.time, required this.onChanged});
  final Api api;

  /// Like "07:00", or "" when it's off.
  final String time;
  final Future<void> Function() onChanged;

  TimeOfDay? get _tod {
    final p = time.split(':');
    if (p.length != 2) return null;
    final h = int.tryParse(p[0]);
    final m = int.tryParse(p[1]);
    return h == null || m == null ? null : TimeOfDay(hour: h, minute: m);
  }

  static String _hhmm(TimeOfDay t) =>
      '${t.hour.toString().padLeft(2, '0')}:${t.minute.toString().padLeft(2, '0')}';

  Future<void> _set(BuildContext context, String to) async {
    try {
      final warning = await api.setSummaryTime(to);
      if (!context.mounted) return;
      toast(
          context,
          warning != null
              ? 'Changed until the recorder restarts: $warning'
              : to.isEmpty
                  ? 'Morning summary off'
                  : 'Morning summary at ${MaterialLocalizations.of(context).formatTimeOfDay(_parse(to))}');
    } catch (e) {
      if (context.mounted) toast(context, '$e');
    }
    await onChanged();
  }

  static TimeOfDay _parse(String s) => TimeOfDay(
      hour: int.parse(s.split(':')[0]), minute: int.parse(s.split(':')[1]));

  Future<void> _sendNow(BuildContext context) async {
    try {
      final r = await api.sendSummary();
      if (!context.mounted) return;
      await showDialog<void>(
        context: context,
        builder: (ctx) => AlertDialog(
          title: Text(r.title),
          content: Text(r.sent
              ? '${r.body}\n\nSent to your phone too.'
              : '${r.body}\n\nAlerts are off on the recorder, so it was not sent.'),
          actions: [
            TextButton(
                onPressed: () => Navigator.pop(ctx), child: const Text('OK')),
          ],
        ),
      );
    } catch (e) {
      if (context.mounted) toast(context, '$e');
    }
  }

  void _sheet(BuildContext context) {
    final tod = _tod;
    showModalBottomSheet<void>(
      context: context,
      builder: (ctx) => SafeArea(
        child: Padding(
          padding: const EdgeInsets.fromLTRB(12, 0, 12, 12),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              ListTile(
                leading: const Icon(Icons.schedule_rounded),
                title: Text(tod == null ? 'Turn on' : 'Change the time'),
                onTap: () async {
                  Navigator.pop(ctx);
                  final picked = await showTimePicker(
                    context: context,
                    initialTime: tod ?? const TimeOfDay(hour: 7, minute: 0),
                    helpText: 'Send the morning summary at',
                  );
                  if (picked != null && context.mounted) {
                    await _set(context, _hhmm(picked));
                  }
                },
              ),
              ListTile(
                leading: const Icon(Icons.send_rounded),
                title: const Text('Send one now'),
                subtitle: const Text('The last 24 hours'),
                onTap: () {
                  Navigator.pop(ctx);
                  _sendNow(context);
                },
              ),
              if (tod != null)
                ListTile(
                  leading: const Icon(Icons.notifications_off_rounded),
                  title: const Text('Turn off'),
                  onTap: () {
                    Navigator.pop(ctx);
                    _set(context, '');
                  },
                ),
            ],
          ),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final tod = _tod;
    return SoftCard(
      padding: const EdgeInsets.fromLTRB(16, 6, 8, 6),
      onTap: () => _sheet(context),
      child: ListTile(
        contentPadding: EdgeInsets.zero,
        leading: IconBubble(
          icon: Icons.wb_twilight_rounded,
          color: tod == null ? AppColors.faint : AppColors.amber,
        ),
        title: const Text('Morning summary',
            style: TextStyle(fontWeight: FontWeight.w700)),
        subtitle: Text(tod == null
            ? 'Off'
            : 'Every day at ${MaterialLocalizations.of(context).formatTimeOfDay(tod)}: people seen, cameras, backup'),
        trailing: const Icon(Icons.chevron_right_rounded),
      ),
    );
  }
}
