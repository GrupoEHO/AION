import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:aion_flutter_benchmark/06_canvas_pixel_sketch.dart';

void main() {
  testWidgets('06_canvas_pixel_sketch records strokes and changes brush color', (tester) async {
    await tester.pumpWidget(const CanvasSketchpadApp());

    final canvasCenter = tester.getCenter(find.byKey(const Key('canvas')));
    await tester.tapAt(canvasCenter);
    await tester.pump();

    await tester.tap(find.byKey(const Key('btn-red')));
    await tester.pump();

    await tester.tapAt(canvasCenter + const Offset(20, 20));
    await tester.pump();

    expect(find.text('Lienzo (2 trazos)'), findsOneWidget);
    expect(find.text('#EF4444'), findsOneWidget);
  });
}
