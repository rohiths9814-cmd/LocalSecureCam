import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:localsecurecam/screens/home.dart';
import 'package:localsecurecam/screens/live.dart';
import 'package:localsecurecam/screens/login.dart';
import 'package:localsecurecam/screens/zones.dart';
import 'package:localsecurecam/theme.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'fake_api.dart';

Widget app(Widget home) => MaterialApp(theme: buildTheme(), home: home);

Future<void> settle(WidgetTester tester) async {
  for (var i = 0; i < 10; i++) {
    await tester.pump(const Duration(milliseconds: 100));
  }
}

void main() {
  setUpAll(() => SharedPreferences.setMockInitialValues({}));

  testWidgets('every tab shows its content', (tester) async {
    tester.view.physicalSize = const Size(1080, 2340);
    tester.view.devicePixelRatio = 2.75;
    addTearDown(tester.view.reset);
    final api = FakeApi();

    await tester.pumpWidget(app(HomeScreen(api: api)));
    await settle(tester);
    expect(find.text('Protected'), findsOneWidget);
    expect(find.text('Front gate'), findsWidgets);
    expect(find.text('LAST PERSON SEEN'), findsOneWidget);

    await tester.tap(find.text('Activity'));
    await settle(tester);
    expect(find.text('2 sightings'), findsOneWidget);

    await tester.tap(find.text('Recordings').last);
    await settle(tester);
    expect(find.textContaining('9 clips'), findsOneWidget);

    await tester.tap(find.text('System'));
    await settle(tester);
    expect(find.text('Everything is working'), findsOneWidget);
    expect(find.text('Morning summary'), findsOneWidget);
    await tester.scrollUntilVisible(find.text('Sign out'), 300,
        scrollable: find.byType(Scrollable).last);
    expect(find.text('Sign out'), findsOneWidget);

    await tester.tap(find.text('Home'));
    await settle(tester);
    await tester.tap(find.byTooltip('More').first);
    await settle(tester);
    expect(find.text('Sound'), findsOneWidget);

    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 20));
  });

  testWidgets('live view lists every camera', (tester) async {
    tester.view.physicalSize = const Size(1080, 2340);
    tester.view.devicePixelRatio = 2.75;
    addTearDown(tester.view.reset);
    final api = FakeApi();
    await tester.pumpWidget(app(
        LiveScreen(api: api, cameras: api.cams, initial: 1, onClips: (_) {})));
    await settle(tester);
    expect(find.text('ALL CAMERAS'), findsOneWidget);
    expect(find.text('Backyard'), findsWidgets);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('drawing a watch zone saves it', (tester) async {
    tester.view.physicalSize = const Size(1080, 2340);
    tester.view.devicePixelRatio = 2.75;
    addTearDown(tester.view.reset);
    final api = FakeApi();
    await tester.pumpWidget(app(ZonesScreen(
        api: api,
        camera: api.cams.first,
        picture: api.thumbUri('camera1', 'x'))));
    await settle(tester);
    expect(find.text('Whole picture is watched'), findsOneWidget);
    final pic = tester.getRect(find.byKey(const Key('zone-picture')));
    await tester.dragFrom(
        pic.topLeft + Offset(pic.width * 0.1, pic.height * 0.5),
        Offset(pic.width * 0.5, pic.height * 0.4));
    await settle(tester);
    expect(find.text('Zone 1'), findsOneWidget);
    await tester.tap(find.text('Save'));
    await settle(tester);
    final z = api.savedZones['camera1']!.single;
    expect(z.x, closeTo(0.1, 0.03));
    expect(z.y, closeTo(0.5, 0.03));
    expect(z.w, closeTo(0.5, 0.05));
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('sign-in screen', (tester) async {
    await tester.pumpWidget(app(const LoginScreen()));
    await settle(tester);
    expect(find.text('Sign in'), findsWidgets);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('the security code is shown once, and louder if it changed',
      (tester) async {
    tester.view.physicalSize = const Size(1080, 2340);
    tester.view.devicePixelRatio = 2.75;
    addTearDown(tester.view.reset);
    bool? answer;
    Future<void> open({required bool changed}) async {
      await tester.pumpWidget(app(Builder(
        builder: (context) => TextButton(
          onPressed: () async => answer = await showDialog<bool>(
            context: context,
            builder: (_) => SecurityCodeDialog(
                code: '3F2A 91C3 0B7E D4A1 55C0', changed: changed),
          ),
          child: const Text('open'),
        ),
      )));
      await tester.tap(find.text('open'));
      await settle(tester);
    }

    await open(changed: false);
    expect(find.text('3F2A 91C3 0B7E D4A1 55C0'), findsOneWidget);
    expect(find.text('Check the security code'), findsOneWidget);
    await tester.tap(find.text('It matches'));
    await settle(tester);
    expect(answer, isTrue);

    await open(changed: true);
    expect(find.text('The security code has changed'), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await settle(tester);
    expect(answer, isFalse);
  });
}
