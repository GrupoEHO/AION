import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:aion_flutter_benchmark/03_multi_screen_crm.dart';

void main() {
  testWidgets('03_multi_screen_crm navigates, adds lead, and filters', (tester) async {
    await tester.pumpWidget(const MultiScreenCrmApp());

    await tester.tap(find.byKey(const Key('tab-add')));
    await tester.pump();
    await tester.enterText(find.byKey(const Key('inp-name')), 'Acme Corp');
    await tester.enterText(find.byKey(const Key('inp-val')), '5000');
    await tester.tap(find.byKey(const Key('btn-save')));
    await tester.pump();

    await tester.enterText(find.byKey(const Key('inp-query')), 'Acme');
    await tester.pump();

    expect(find.text('Total: 3'), findsOneWidget);
    expect(find.text('Ganados: 1'), findsOneWidget);
    expect(find.byKey(const Key('lead-row-0')), findsOneWidget);
    expect(find.byKey(const Key('lead-row-1')), findsNothing);
  });
}
