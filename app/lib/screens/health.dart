import 'package:flutter/material.dart';

import '../theme.dart';
import 'home.dart' show statusColor, statusText;
import 'recordings.dart' show fmtSize;

/// "5 min ago", "2 h 10 min ago", or the date and time for older ones.
String ago(String? iso) {
  if (iso == null) return 'never';
  final t = DateTime.tryParse(iso);
  if (t == null) return iso;
  final m = DateTime.now().difference(t).inMinutes;
  if (m < 1) return 'just now';
  if (m < 60) return '$m min ago';
  if (m < 24 * 60) return '${m ~/ 60} h ${m % 60} min ago';
  return shortTime(iso);
}

/// "14:32" for today, "Dec 13, 14:32" for other days.
String shortTime(String iso) {
  final t = DateTime.tryParse(iso);
  if (t == null) return iso;
  final hm =
      '${t.hour.toString().padLeft(2, '0')}:${t.minute.toString().padLeft(2, '0')}';
  final now = DateTime.now();
  if (t.year == now.year && t.month == now.month && t.day == now.day) return hm;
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
  return '${months[t.month - 1]} ${t.day}, $hm';
}

class HealthView extends StatelessWidget {
  const HealthView(
      {super.key,
      required this.health,
      required this.error,
      required this.onRefresh});
  final Map<String, dynamic>? health;
  final String? error;
  final Future<void> Function() onRefresh;

  @override
  Widget build(BuildContext context) {
    final h = health;
    if (h == null) {
      return Center(
        child: error == null ? const CircularProgressIndicator() : Text(error!),
      );
    }
    final s = h['storage'] as Map<String, dynamic>;
    final a = h['alerts'] as Map<String, dynamic>;
    final b = h['backup'] as Map<String, dynamic>?;
    final ok = h['ok'] == true;
    final t = Theme.of(context).textTheme;
    final freePct = (s['freePercent'] as num?)?.toDouble();
    final driveOk = s['ready'] == true && s['low'] != true;

    return RefreshIndicator(
      onRefresh: onRefresh,
      child: ListView(
        padding: const EdgeInsets.fromLTRB(16, 4, 16, 24),
        children: [
          _Tile(
            icon:
                ok ? Icons.verified_user_rounded : Icons.warning_amber_rounded,
            color: ok ? AppColors.green : AppColors.red,
            title: ok ? 'All good' : 'Needs attention',
            subtitle: 'Recorder version ${h['version']}',
          ),
          const SizedBox(height: 20),
          Text('Cameras', style: t.titleLarge),
          const SizedBox(height: 10),
          for (final c
              in (h['cameras'] as List).cast<Map<String, dynamic>>()) ...[
            _Tile(
              icon: Icons.videocam_rounded,
              color: statusColor(c['status'] as String),
              title: c['name'] as String,
              trailing: Pill(
                label: statusText[c['status']] ?? '${c['status']}',
                color: statusColor(c['status'] as String),
              ),
              subtitle: [
                (c['note'] as String?) ??
                    (c['wanted'] != true
                        ? 'Stopped on purpose'
                        : (c['problem'] as String?)),
                'Last video ${ago(c['lastWrite'] as String?)}',
                '${c['clipsToday']} clips today, ${fmtSize((c['bytesToday'] as num).toInt())}',
              ].whereType<String>().join('\n'),
            ),
            const SizedBox(height: 10),
          ],
          const SizedBox(height: 10),
          Text('System', style: t.titleLarge),
          const SizedBox(height: 10),
          _Tile(
            icon: Icons.sd_storage_rounded,
            color: driveOk ? AppColors.green : AppColors.red,
            title: 'Recording drive',
            subtitle: s['ready'] != true
                ? 'Not ready: not mounted, or not encrypted when that is required'
                : '${s['freePercent']}% free · ${s['encrypted'] == true ? 'encrypted' : 'not encrypted'}',
            footer: s['ready'] == true && freePct != null
                ? ClipRRect(
                    borderRadius: BorderRadius.circular(99),
                    child: LinearProgressIndicator(
                      value: (100 - freePct) / 100,
                      minHeight: 8,
                      color: driveOk ? AppColors.accent : AppColors.red,
                    ),
                  )
                : null,
          ),
          const SizedBox(height: 10),
          if (b != null && b['enabled'] == true) ...[
            _Tile(
              icon: b['lastError'] != null
                  ? Icons.cloud_off_rounded
                  : Icons.cloud_done_rounded,
              color: b['lastError'] != null ? AppColors.red : AppColors.green,
              title: 'Backup',
              subtitle: [
                if ((b['remote'] as String?)?.isNotEmpty == true)
                  'To ${b['remote']}',
                '${b['uploaded']} uploaded since the recorder started',
                'Last upload ${ago(b['lastUpload'] as String?)}',
                if ((b['queued'] as num? ?? 0) > 0)
                  '${b['queued']} waiting to upload',
              ].join('\n'),
              footer: b['lastError'] != null
                  ? Text('Last error: ${b['lastError']}',
                      style: const TextStyle(color: AppColors.red))
                  : null,
            ),
            const SizedBox(height: 10),
          ],
          _Tile(
            icon: a['armed'] == true
                ? Icons.notifications_active_rounded
                : Icons.notifications_paused_rounded,
            color: a['enabled'] == true && a['armed'] == true
                ? AppColors.accent
                : AppColors.muted,
            title: 'Alerts',
            subtitle: a['enabled'] != true
                ? 'Off'
                : '${a['armed'] != true ? 'Motion alerts paused' : a['home'] == true ? 'Paused while you\'re home' : 'Motion alerts on'} · last sent ${ago(a['lastSent'] as String?)}',
          ),
        ],
      ),
    );
  }
}

class _Tile extends StatelessWidget {
  const _Tile({
    required this.icon,
    required this.color,
    required this.title,
    required this.subtitle,
    this.trailing,
    this.footer,
  });
  final IconData icon;
  final Color color;
  final String title;
  final String subtitle;
  final Widget? trailing;
  final Widget? footer;

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    return Card(
      child: Padding(
        padding: const EdgeInsets.all(14),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                IconBubble(icon: icon, color: color),
                const SizedBox(width: 12),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(title, style: t.titleMedium),
                      const SizedBox(height: 2),
                      Text(subtitle,
                          style: t.bodyMedium
                              ?.copyWith(color: AppColors.muted, height: 1.4)),
                    ],
                  ),
                ),
                if (trailing != null) trailing!,
              ],
            ),
            if (footer != null) ...[const SizedBox(height: 12), footer!],
          ],
        ),
      ),
    );
  }
}
