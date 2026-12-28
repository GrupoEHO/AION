// Auto-generated from benchmarks/v2/tasks/05_offline_sqlite_notes/contract.json — do not edit by hand.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:aion_flutter_benchmark/05_offline_sqlite_notes.dart';

String _elementText(WidgetTester tester, String id) {
  final target = find.byKey(Key(id));
  final widget = tester.widget(target);
  if (widget is Text) return widget.data ?? widget.textSpan?.toPlainText() ?? '';
  final texts = tester.widgetList<Text>(find.descendant(of: target, matching: find.byType(Text)));
  return texts.map((t) => t.data ?? t.textSpan?.toPlainText() ?? '').join(' ');
}

String _elementValue(WidgetTester tester, String id) {
  final target = find.byKey(Key(id));
  final widget = tester.widget(target);
  if (widget is EditableText) return widget.controller.text;
  if (widget is TextField) return widget.controller?.text ?? '';
  if (widget is TextFormField) return widget.controller?.text ?? '';
  if (widget is DropdownButton) return widget.value?.toString() ?? '';
  if (widget is DropdownButtonFormField) return widget.initialValue?.toString() ?? '';
  final editable = find.descendant(of: target, matching: find.byType(EditableText));
  if (editable.evaluate().isNotEmpty) {
    return tester.widget<EditableText>(editable.first).controller.text;
  }
  return '';
}

void main() {
  testWidgets('05_offline_sqlite_notes satisfies neutral v2 contract', (tester) async {
    await tester.pumpWidget(const OfflineNotesApp());

    await tester.enterText(find.byKey(const Key('note_input')), 'Comprar leche');
    await tester.pump();
    await tester.tap(find.byKey(const Key('add_button')));
    await tester.pump();
    await tester.tap(find.byKey(const Key('add_button')));
    await tester.pump();
    await tester.enterText(find.byKey(const Key('note_input')), 'Revisar PR');
    await tester.pump();
    await tester.tap(find.byKey(const Key('add_button')));
    await tester.pump();

    expect(_elementText(tester, 'count_label'), contains('2'));
    expect(find.byKey(const Key('note_row')), findsNWidgets(2));
    expect(_elementValue(tester, 'note_input'), equals(''));
  });
}
