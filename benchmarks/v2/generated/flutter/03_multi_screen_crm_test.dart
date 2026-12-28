// Auto-generated from benchmarks/v2/tasks/03_multi_screen_crm/contract.json — do not edit by hand.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:aion_flutter_benchmark/03_multi_screen_crm.dart';

String _elementText(WidgetTester tester, String id) {
  final target = find.byKey(Key(id));
  final widget = tester.widget(target);
  if (widget is Text) return widget.data ?? widget.textSpan?.toPlainText() ?? '';
  final texts = tester.widgetList<Text>(find.descendant(of: target, matching: find.byType(Text)));
  return texts.map((t) => t.data ?? t.textSpan?.toPlainText() ?? '').join(' ');
}

void main() {
  testWidgets('03_multi_screen_crm satisfies neutral v2 contract', (tester) async {
    await tester.pumpWidget(const MultiScreenCrmApp());

    await tester.tap(find.byKey(const Key('tab_add')));
    await tester.pump();
    await tester.enterText(find.byKey(const Key('name_input')), 'Acme Corp');
    await tester.pump();
    await tester.enterText(find.byKey(const Key('value_input')), '5000');
    await tester.pump();
    await tester.tap(find.byKey(const Key('save_button')));
    await tester.pump();
    await tester.enterText(find.byKey(const Key('search_input')), 'acme');
    await tester.pump();

    expect(_elementText(tester, 'total_label'), contains('3'));
    expect(_elementText(tester, 'won_label'), contains('1'));
    expect(find.byKey(const Key('lead_row')), findsNWidgets(1));
    expect(find.byKey(const Key('search_input')), findsOneWidget);
  });
}
