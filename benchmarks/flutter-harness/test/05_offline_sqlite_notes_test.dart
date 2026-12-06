import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:aion_flutter_benchmark/05_offline_sqlite_notes.dart';

void main() {
  testWidgets('05_offline_sqlite_notes saves notes, clears draft, updates count', (tester) async {
    await tester.pumpWidget(const OfflineNotesApp());

    await tester.enterText(find.byKey(const Key('inp-note')), 'Comprar leche');
    await tester.tap(find.byKey(const Key('btn-add')));
    await tester.pump();

    await tester.enterText(find.byKey(const Key('inp-note')), 'Revisar PR');
    await tester.tap(find.byKey(const Key('btn-add')));
    await tester.pump();

    expect(find.text('Notas (2)'), findsOneWidget);
    final field = tester.widget<TextField>(find.byKey(const Key('inp-note')));
    expect(field.controller?.text ?? '', '');
    expect(find.byKey(const Key('note-row-0')), findsOneWidget);
    expect(find.byKey(const Key('note-row-1')), findsOneWidget);
  });
}
