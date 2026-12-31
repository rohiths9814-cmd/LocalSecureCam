// A recorder that answers from memory, for widget tests.
import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:localsecurecam/api.dart';
import 'package:localsecurecam/format.dart';

/// A 1x1 transparent PNG.
final blankPng = Uint8List.fromList(const [
  0x89,
  0x50,
  0x4E,
  0x47,
  0x0D,
  0x0A,
  0x1A,
  0x0A,
  0x00,
  0x00,
  0x00,
  0x0D,
  0x49,
  0x48,
  0x44,
  0x52,
  0x00,
  0x00,
  0x00,
  0x01,
  0x00,
  0x00,
  0x00,
  0x01,
  0x08,
  0x06,
  0x00,
  0x00,
  0x00,
  0x1F,
  0x15,
  0xC4,
  0x89,
  0x00,
  0x00,
  0x00,
  0x0A,
  0x49,
  0x44,
  0x41,
  0x54,
  0x78,
  0x9C,
  0x63,
  0x00,
  0x01,
  0x00,
  0x00,
  0x05,
  0x00,
  0x01,
  0x0D,
  0x0A,
  0x2D,
  0xB4,
  0x00,
  0x00,
  0x00,
  0x00,
  0x49,
  0x45,
  0x4E,
  0x44,
  0xAE,
  0x42,
  0x60,
  0x82,
]);

String _at(int h, int m) =>
    '${isoDay(DateTime.now())}T${h.toString().padLeft(2, '0')}:${m.toString().padLeft(2, '0')}:00';

class FakeApi implements Api {
  @override
  String get baseUrl => 'https://192.168.31.83:8080';
  @override
  Map<String, String> get mediaHeaders => const {};
  @override
  Uri uri(String path) => Uri.parse('$baseUrl$path');
  @override
  Uri thumbUri(String id, String file) => uri('/fx/$id.jpg');
  @override
  Uri personPictureUri(String camera, String date, String picture) =>
      uri('/fx/$picture');
  @override
  Uri liveUri(String id) => uri('/live/$id');
  @override
  Uri clipUri(String id, String file) => uri('/clip/$id/$file');

  /// Pictures by file name; any other picture is a blank pixel.
  static final Map<String, Uint8List> cache = {};
  @override
  ImageProvider image(Uri u) {
    final name = u.pathSegments.last;
    final file = name.startsWith('camera1')
        ? 'cam1.jpg'
        : name.startsWith('camera2')
            ? 'cam2.jpg'
            : name;
    return MemoryImage(cache[file] ?? blankPng);
  }

  final cams = [
    Camera.fromJson({
      'id': 'camera1',
      'name': 'Front gate',
      'status': 'RECORDING',
      'enabled': true,
      'live': true,
      'lastMotion': _at(16, 42),
      'schedule': null,
      'audio': true,
    }),
    Camera.fromJson({
      'id': 'camera2',
      'name': 'Backyard',
      'status': 'RECONNECTING',
      'enabled': true,
      'live': false,
      'lastMotion': null,
      'schedule': null,
      'audio': false,
    }),
  ];

  @override
  Future<List<Camera>> cameras() async => cams;

  /// Zones the app last saved, by camera.
  final Map<String, List<Zone>> savedZones = {};
  @override
  Future<String?> setZones(String id, List<Zone> zones) async {
    savedZones[id] = zones;
    return null;
  }

  @override
  Future<Map<String, dynamic>> health() async => {
        'ok': true,
        'version': '0.1.0',
        'uptimeSeconds': 93000,
        'storage': {
          'ready': true,
          'freePercent': 64,
          'freeBytes': 42000000000,
          'totalBytes': 66500000000,
          'low': false,
          'encrypted': false,
        },
        'cameras': [
          {
            'name': 'Front gate',
            'status': 'RECORDING',
            'wanted': true,
            'lastWrite': _at(16, 50),
            'clipsToday': 201,
            'bytesToday': 12400000000,
          },
          {
            'name': 'Backyard',
            'status': 'RECONNECTING',
            'wanted': true,
            'problem': "Can't reach the camera (no route to host).",
            'lastWrite': _at(9, 12),
            'clipsToday': 110,
            'bytesToday': 6100000000,
          },
        ],
        'alerts': {
          'enabled': true,
          'services': ['app'],
          'motionHours': '18:00-06:00',
          'onMotion': true,
          'armed': true,
          'home': false,
          'summaryTime': '07:00',
          'lastSent': _at(16, 42),
        },
        'backup': {
          'enabled': true,
          'remote': 'gdrive:LocalSecureCam',
          'uploaded': 596,
          'queued': 3,
          'lastUpload': _at(16, 45),
          'lastError': null,
        },
      };

  @override
  Future<Clip?> latestClip(String id) async => Clip.fromJson({
        'file': '$id.mp4',
        'start': _at(16, 45),
        'end': _at(16, 50),
        'sizeBytes': 61000000,
        'motion': true,
      });

  @override
  Future<List<Sighting>> people(String date) async => [
        Sighting.fromJson({
          'camera': 'camera1',
          'cameraName': 'Front gate',
          'date': date,
          'at': '${date}T07:12:40',
          'score': 0.81,
          'count': 1,
          'picture': 'person2.jpg',
        }),
        Sighting.fromJson({
          'camera': 'camera1',
          'cameraName': 'Front gate',
          'date': date,
          'at': '${date}T16:42:03',
          'score': 0.76,
          'count': 2,
          'picture': 'person1.jpg',
        }),
      ];

  @override
  Future<Map<String, dynamic>> pushInfo() async =>
      {'appAlerts': true, 'alertsOn': true, 'personDetection': true};

  @override
  Future<List<String>> dates(String id) async => [
        for (var i = 0; i < 6; i++)
          isoDay(DateTime.now().subtract(Duration(days: i)))
      ];

  @override
  Future<List<Clip>> clips(String id, String date) async => [
        for (var i = 0; i < 9; i++)
          Clip.fromJson({
            'file': 'camera1_$i.mp4',
            'start':
                '${date}T${(14 + i ~/ 4).toString().padLeft(2, '0')}:${(i % 4 * 15).toString().padLeft(2, '0')}:00',
            'end':
                '${date}T${(14 + i ~/ 4).toString().padLeft(2, '0')}:${(i % 4 * 15 + 5).toString().padLeft(2, '0')}:00',
            'sizeBytes': 60000000 + i * 1000000,
            'motion': i % 3 == 0,
            'thumbnail': true,
            'backup': i < 5 ? 'done' : (i == 7 ? 'failed' : 'waiting'),
            'person': i == 3 || i == 6,
          }),
      ];

  @override
  dynamic noSuchMethod(Invocation i) => super.noSuchMethod(i);
}
