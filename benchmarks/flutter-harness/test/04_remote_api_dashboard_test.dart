import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:aion_flutter_benchmark/04_remote_api_dashboard.dart';

void main() {
  testWidgets('04_remote_api_dashboard enables sync when token entered and switches region', (tester) async {
    await tester.pumpWidget(const RemoteApiDashboardApp());

    final btnBefore = tester.widget<ElevatedButton>(find.byKey(const Key('btn-sync')));
    expect(btnBefore.onPressed, isNull);

    await tester.enterText(find.byKey(const Key('inp-tok')), 'secret-jwt');
    await tester.pump();

    await tester.tap(find.byKey(const Key('sel-reg')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('United States').last);
    await tester.pumpAndSettle();

    final btnAfter = tester.widget<ElevatedButton>(find.byKey(const Key('btn-sync')));
    expect(btnAfter.onPressed, isNotNull);
    expect(find.text('United States'), findsOneWidget);
  });
}
