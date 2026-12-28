// Auto-generated from benchmarks/v2/tasks/06_canvas_pixel_sketch/contract.json — do not edit by hand.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:aion_flutter_benchmark/06_canvas_pixel_sketch.dart';

String _elementText(WidgetTester tester, String id) {
  final target = find.byKey(Key(id));
  final widget = tester.widget(target);
  if (widget is Text) return widget.data ?? widget.textSpan?.toPlainText() ?? '';
  final texts = tester.widgetList<Text>(find.descendant(of: target, matching: find.byType(Text)));
  return texts.map((t) => t.data ?? t.textSpan?.toPlainText() ?? '').join(' ');
}

void main() {
  testWidgets('06_canvas_pixel_sketch satisfies neutral v2 contract', (tester) async {
    await tester.pumpWidget(const CanvasSketchpadApp());

    await tester.tapAt(tester.getTopLeft(find.byKey(const Key('canvas'))) + const Offset(40, 60));
    await tester.pump();
    await tester.tap(find.byKey(const Key('red_button')));
    await tester.pump();
    await tester.tapAt(tester.getTopLeft(find.byKey(const Key('canvas'))) + const Offset(80, 90));
    await tester.pump();
    await tester.tapAt(tester.getTopLeft(find.byKey(const Key('canvas'))) + const Offset(100, 100));
    await tester.pump();
    await tester.tap(find.byKey(const Key('undo_button')));
    await tester.pump();

    expect(_elementText(tester, 'count_label'), contains('2'));
    expect(_elementText(tester, 'brush_label'), contains('#EF4444'));
  });
}
