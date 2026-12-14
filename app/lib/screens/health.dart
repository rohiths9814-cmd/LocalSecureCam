import 'package:flutter/material.dart';

import 'home.dart' show statusColor, statusText;
import 'recordings.dart' show fmtSize;

class HealthView extends StatelessWidget {
  const HealthView({super.key, required this.health, required this.error, required this.onRefresh});
  final Map<String, dynamic>? health;
  final String? error;
  final Future<void> Function() onRefresh;

  String _ago(String? iso) {
    if (iso == null) return 'never';
    final t = DateTime.tryParse(iso);
    if (t == null) return iso;
    final m = DateTime.now().difference(t).inMinutes;
    if (m < 1) return 'just now';
    if (m < 60) return '$m min ago';
    if (m < 24 * 60) return '${m ~/ 60} h ${m % 60} min ago';
    return iso.replaceFirst('T', ' ').substring(0, 16);
  }

  @override
  Widget build(BuildContext context) {
    final h = health;
    if (h == null) return Center(child: Text(error ?? 'Loading…'));
    final s = h['storage'] as Map<String, dynamic>;
    final a = h['alerts'] as Map<String, dynamic>;
    final b = h['backup'] as Map<String, dynamic>?;
    final bad = TextStyle(color: Theme.of(context).colorScheme.error);
    return RefreshIndicator(
      onRefresh: onRefresh,
      child: ListView(
        padding: const EdgeInsets.all(12),
        children: [
          ListTile(
            leading: Icon(h['ok'] == true ? Icons.check_circle : Icons.warning_amber,
                color: h['ok'] == true ? Colors.green : Colors.red),
            title: Text(h['ok'] == true ? 'All good' : 'Needs attention'),
            subtitle: Text('Version ${h['version']}'),
          ),
          const Divider(),
          for (final c in (h['cameras'] as List).cast<Map<String, dynamic>>())
            ListTile(
              leading: Icon(Icons.circle, size: 14, color: statusColor(c['status'] as String)),
              title: Text(c['name'] as String),
              subtitle: Text([
                (c['note'] as String?) ??
                    (c['wanted'] != true
                        ? 'Stopped on purpose'
                        : (c['problem'] as String?) ?? statusText[c['status']] ?? '${c['status']}'),
                'last video ${_ago(c['lastWrite'] as String?)}',
                '${c['clipsToday']} clips today (${fmtSize((c['bytesToday'] as num).toInt())})',
              ].join('\n')),
              isThreeLine: true,
            ),
          ListTile(
            leading: Icon(Icons.sd_storage,
                color: s['ready'] == true && s['low'] != true ? Colors.green : Colors.red),
            title: const Text('Drive'),
            subtitle: Text(s['ready'] != true
                ? 'Not ready (not mounted, or not encrypted when that is required)'
                : '${s['freePercent']}% free · ${s['encrypted'] == true ? 'encrypted' : 'not encrypted'}'),
          ),
          ListTile(
            leading: Icon(a['armed'] == true ? Icons.notifications_active : Icons.notifications_paused),
            title: const Text('Alerts'),
            subtitle: Text(a['enabled'] != true
                ? 'Off'
                : '${a['armed'] == true ? 'Motion alerts on' : 'Motion alerts paused'} · last sent ${_ago(a['lastSent'] as String?)}'),
          ),
          if (b != null && b['enabled'] == true)
            ListTile(
              leading: const Icon(Icons.cloud_upload),
              title: const Text('Backup'),
              subtitle: Text(
                '${b['uploaded']} uploaded since start · last ${_ago(b['lastUpload'] as String?)}'
                '${b['lastError'] != null ? '\nLast error: ${b['lastError']}' : ''}',
                style: b['lastError'] != null ? bad : null,
              ),
            ),
        ],
      ),
    );
  }
}
