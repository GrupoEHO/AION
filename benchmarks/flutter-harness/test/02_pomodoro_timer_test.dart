import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:aion_flutter_benchmark/02_pomodoro_timer.dart';

void main() {
  testWidgets('02_pomodoro_timer decrements on ticks and updates percentage', (tester) async {
    await tester.pumpWidget(const PomodoroTimerApp());

    await tester.tap(find.byKey(const Key('btn-start')));
    await tester.pump(const Duration(seconds: 3));

    expect(find.text('00:07'), findsOneWidget);
    expect(find.text('70%'), findsOneWidget);
    expect(find.byKey(const Key('modal')), findsNothing);

    await tester.tap(find.byKey(const Key('btn-reset')));
    await tester.pump();
  });
}
