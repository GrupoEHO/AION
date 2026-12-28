// Auto-generated from benchmarks/v2/tasks/04_remote_api_dashboard/contract.json — do not edit by hand.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:aion_flutter_benchmark/04_remote_api_dashboard.dart';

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

bool _elementEnabled(WidgetTester tester, String id) {
  final widget = tester.widget(find.byKey(Key(id)));
  if (widget is ButtonStyleButton) return widget.onPressed != null;
  if (widget is IconButton) return widget.onPressed != null;
  if (widget is TextField) return widget.enabled ?? true;
  return true;
}

void main() {
  testWidgets('04_remote_api_dashboard satisfies neutral v2 contract', (tester) async {
    await tester.pumpWidget(const RemoteApiDashboardApp());

    await tester.enterText(find.byKey(const Key('token_input')), 'secret-jwt');
    await tester.pump();
    await tester.tap(find.byKey(const Key('region_select')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('us').last);
    await tester.pumpAndSettle();

    expect(_elementValue(tester, 'region_select'), equals('us'));
    expect(_elementEnabled(tester, 'refresh_button'), isTrue);
    expect(find.byKey(const Key('loading_indicator')), findsNothing);
    // TODO(v2-runner): verify persistent storage does not contain 'secret-jwt'.
  });
}
