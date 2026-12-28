// Auto-generated from benchmarks/v2/tasks/02_pomodoro_timer/contract.json — do not edit by hand.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:aion_flutter_benchmark/02_pomodoro_timer.dart';

String _elementText(WidgetTester tester, String id) {
  final target = find.byKey(Key(id));
  final widget = tester.widget(target);
  if (widget is Text) return widget.data ?? widget.textSpan?.toPlainText() ?? '';
  final texts = tester.widgetList<Text>(find.descendant(of: target, matching: find.byType(Text)));
  return texts.map((t) => t.data ?? t.textSpan?.toPlainText() ?? '').join(' ');
}

void main() {
  testWidgets('02_pomodoro_timer satisfies neutral v2 contract', (tester) async {
    await tester.pumpWidget(const PomodoroTimerApp());

    await tester.tap(find.byKey(const Key('start_button')));
    await tester.pump();
    await tester.pump(const Duration(seconds: 3));

    expect(_elementText(tester, 'clock_label'), contains('00:07'));
    expect(_elementText(tester, 'percent_label'), contains('70%'));
    expect(find.byKey(const Key('completion_dialog')), findsNothing);
  });
}
