// Small helpers that turn the recorder's data into words people read.

import 'package:flutter/material.dart';

import 'theme.dart';

const statusText = {
  'RECORDING': 'Recording',
  'STARTING': 'Connecting',
  'RECONNECTING': 'Reconnecting',
  'STOPPED': 'Stopped',
  'NO_STORAGE': 'Drive not ready',
};

Color statusColor(String status) => switch (status) {
      'RECORDING' => AppColors.green,
      'STARTING' || 'RECONNECTING' => AppColors.amber,
      'NO_STORAGE' => AppColors.red,
      _ => AppColors.faint,
    };

const _months = [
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
const _weekdays = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];

String fmtSize(int bytes) {
  if (bytes >= 1e9) return '${(bytes / 1e9).toStringAsFixed(1)} GB';
  if (bytes >= 1e6) return '${(bytes / 1e6).round()} MB';
  return '${(bytes / 1e3).round()} KB';
}

/// "21:05" from "2026-12-14T21:05:33".
String hhmm(String iso) {
  final t = iso.split('T').last;
  return t.length >= 5 ? t.substring(0, 5) : t;
}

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
  if (sameDay(t, DateTime.now())) return hm;
  return '${_months[t.month - 1]} ${t.day}, $hm';
}

bool sameDay(DateTime a, DateTime b) =>
    a.year == b.year && a.month == b.month && a.day == b.day;

/// "2026-12-14" for a day.
String isoDay(DateTime d) =>
    '${d.year}-${d.month.toString().padLeft(2, '0')}-${d.day.toString().padLeft(2, '0')}';

/// "Today", "Yesterday", or "Mon, Dec 14".
String dayLabel(String isoDate) {
  final t = DateTime.tryParse(isoDate);
  if (t == null) return isoDate;
  final now = DateTime.now();
  final diff = DateTime(now.year, now.month, now.day)
      .difference(DateTime(t.year, t.month, t.day))
      .inDays;
  if (diff == 0) return 'Today';
  if (diff == 1) return 'Yesterday';
  return '${_weekdays[t.weekday - 1]}, ${_months[t.month - 1]} ${t.day}';
}

/// "Mon" and "14" for the day strip.
({String weekday, String day, String month}) dayParts(String isoDate) {
  final t = DateTime.tryParse(isoDate) ?? DateTime.now();
  return (
    weekday: _weekdays[t.weekday - 1],
    day: '${t.day}',
    month: _months[t.month - 1],
  );
}

/// "Good morning" and so on, by the phone's clock.
String greeting([DateTime? now]) {
  final h = (now ?? DateTime.now()).hour;
  if (h < 5) return 'Good night';
  if (h < 12) return 'Good morning';
  if (h < 17) return 'Good afternoon';
  return 'Good evening';
}

/// "Wednesday, Dec 23".
String longDate([DateTime? now]) {
  final t = now ?? DateTime.now();
  const days = [
    'Monday',
    'Tuesday',
    'Wednesday',
    'Thursday',
    'Friday',
    'Saturday',
    'Sunday'
  ];
  return '${days[t.weekday - 1]}, ${_months[t.month - 1]} ${t.day}';
}

/// Length of a clip, "5 min" or "45 s".
String clipLength(String start, String end) {
  final a = DateTime.tryParse(start);
  final b = DateTime.tryParse(end);
  if (a == null || b == null) return '';
  final s = b.difference(a).inSeconds;
  if (s <= 0) return '';
  if (s < 60) return '$s s';
  return '${(s / 60).round()} min';
}
