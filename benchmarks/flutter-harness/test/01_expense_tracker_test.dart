import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:aion_flutter_benchmark/01_expense_tracker.dart';

void main() {
  testWidgets('01_expense_tracker adds expenses and computes totals', (tester) async {
    await tester.pumpWidget(const ExpenseTrackerApp());

    await tester.enterText(find.byKey(const Key('inp-title')), 'Tacos');
    await tester.enterText(find.byKey(const Key('inp-amount')), '120.5');
    await tester.tap(find.byKey(const Key('btn-add')));
    await tester.pump();

    await tester.tap(find.byKey(const Key('sel-cat')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Transporte').last);
    await tester.pumpAndSettle();

    await tester.enterText(find.byKey(const Key('inp-title')), 'Metro');
    await tester.enterText(find.byKey(const Key('inp-amount')), '30');
    await tester.tap(find.byKey(const Key('btn-add')));
    await tester.pump();

    expect(find.text('Gastos (2)'), findsOneWidget);
    expect(find.text('Total: \$150.50'), findsOneWidget);
    expect(find.text('Comida: \$120.50'), findsOneWidget);
  });
}
