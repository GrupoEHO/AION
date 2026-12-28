import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:fieldops_benchmark/fieldops.dart';

Finder _byKeyPrefix(String prefix) => find.byWidgetPredicate(
      (w) => w.key is ValueKey<String> && (w.key! as ValueKey<String>).value.startsWith(prefix),
    );

void main() {
  testWidgets('FieldOps regression suite (with planted E3 bug)', (tester) async {
    await tester.pumpWidget(const FieldOpsApp());

    expect(tester.widget<Text>(find.byKey(const Key('kpi_total'))).data, '6');
    expect(tester.widget<Text>(find.byKey(const Key('kpi_open'))).data, '2');
    // Planted E3 bug: includes next Monday (2027-01-04), so reports 2 instead of 1.
    expect(tester.widget<Text>(find.byKey(const Key('kpi_done_week'))).data, '2');

    await tester.enterText(find.byKey(const Key('search_input')), 'HVAC');
    await tester.pump();
    expect(_byKeyPrefix('order_row_'), findsOneWidget);

    await tester.enterText(find.byKey(const Key('search_input')), '');
    await tester.pump();
    expect(_byKeyPrefix('order_row_'), findsNWidgets(6));

    // Create order validation + save
    await tester.tap(find.byKey(const Key('nav_new')));
    await tester.pumpAndSettle();

    await tester.enterText(find.byKey(const Key('form_title')), 'x');
    await tester.tap(find.byKey(const Key('form_save_btn')));
    await tester.pump();
    expect(find.byKey(const Key('form_error')), findsOneWidget);

    await tester.enterText(find.byKey(const Key('form_title')), 'Valve Check');
    await tester.enterText(find.byKey(const Key('form_customer')), 'West Lab');
    await tester.enterText(find.byKey(const Key('form_amount')), '275');
    await tester.tap(find.byKey(const Key('form_save_btn')));
    await tester.pumpAndSettle();

    expect(tester.widget<Text>(find.byKey(const Key('kpi_total'))).data, '7');
    expect(tester.widget<Text>(find.byKey(const Key('kpi_open'))).data, '3');

    await tester.tap(find.byKey(const Key('nav_techs')));
    await tester.pumpAndSettle();
    expect(_byKeyPrefix('tech_row_'), findsNWidgets(4));
  });
}
