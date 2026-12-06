import 'dart:convert';
import 'dart:io';
import 'package:flutter/material.dart';

class RemoteApiDashboardApp extends StatefulWidget {
  const RemoteApiDashboardApp({super.key});

  @override
  State<RemoteApiDashboardApp> createState() => _RemoteApiDashboardAppState();
}

class _RemoteApiDashboardAppState extends State<RemoteApiDashboardApp> {
  final TextEditingController _tokenCtrl = TextEditingController();
  String _token = '';
  String _region = 'mx';
  int _activeUsers = 0;
  double _revenue = 0.0;
  String _status = '';

  bool get _hasToken => _token.isNotEmpty;

  Future<void> _sync() async {
    if (!_hasToken) return;
    setState(() => _status = 'Consultando...');
    final client = HttpClient();
    try {
      final req = await client.postUrl(Uri.parse('https://api.example.com/v1/metrics'));
      req.headers.set(HttpHeaders.contentTypeHeader, 'application/json');
      req.headers.set(HttpHeaders.authorizationHeader, 'Bearer $_token');
      req.write(jsonEncode({'region': _region}));
      final resp = await req.close();
      if (resp.statusCode < 200 || resp.statusCode >= 300) {
        throw HttpException('HTTP ${resp.statusCode}');
      }
      final body = await resp.transform(utf8.decoder).join();
      final map = jsonDecode(body) as Map<String, dynamic>;
      setState(() {
        _activeUsers = (map['active_users'] as num).toInt();
        _revenue = (map['revenue'] as num).toDouble();
        _status = '';
      });
    } catch (_) {
      setState(() => _status = 'Error al sincronizar');
    } finally {
      client.close();
    }
  }

  @override
  void dispose() {
    _tokenCtrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      home: Scaffold(
        backgroundColor: const Color(0xFFF8FAFC),
        body: SafeArea(
          child: Padding(
            padding: const EdgeInsets.all(16),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                const Text('Cloud Dashboard', style: TextStyle(fontSize: 22, fontWeight: FontWeight.bold)),
                const SizedBox(height: 12),
                TextField(
                  key: const Key('inp-tok'),
                  controller: _tokenCtrl,
                  obscureText: true,
                  decoration: const InputDecoration(hintText: 'Bearer token...'),
                  onChanged: (v) => setState(() => _token = v),
                ),
                const SizedBox(height: 8),
                DropdownButton<String>(
                  key: const Key('sel-reg'),
                  value: _region,
                  items: const [
                    DropdownMenuItem(value: 'mx', child: Text('Mexico')),
                    DropdownMenuItem(value: 'us', child: Text('United States')),
                    DropdownMenuItem(value: 'eu', child: Text('Europe')),
                  ],
                  onChanged: (v) {
                    if (v != null) setState(() => _region = v);
                  },
                ),
                const SizedBox(height: 8),
                ElevatedButton(
                  key: const Key('btn-sync'),
                  onPressed: _hasToken ? _sync : null,
                  child: const Text('Sincronizar'),
                ),
                if (_status.isNotEmpty) Text(_status, key: const Key('status')),
                const SizedBox(height: 16),
                Row(
                  mainAxisAlignment: MainAxisAlignment.spaceBetween,
                  children: [
                    Text('Activos: $_activeUsers', key: const Key('kpi-u')),
                    Text('Ingresos: \$${_revenue.toStringAsFixed(2)}', key: const Key('kpi-r')),
                  ],
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
