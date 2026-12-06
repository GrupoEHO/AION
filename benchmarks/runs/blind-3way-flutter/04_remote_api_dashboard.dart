import 'dart:convert';
import 'dart:io';
import 'package:flutter/material.dart';

void main() {
  runApp(const RemoteApiDashboardApp());
}

class RemoteApiDashboardApp extends StatelessWidget {
  const RemoteApiDashboardApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Cloud Dashboard',
      debugShowCheckedModeBanner: false,
      theme: ThemeData(
        colorScheme: ColorScheme.fromSeed(seedColor: const Color(0xFF1D4ED8)),
        useMaterial3: true,
      ),
      home: const _DashboardHome(),
    );
  }
}

class _DashboardHome extends StatefulWidget {
  const _DashboardHome();

  @override
  State<_DashboardHome> createState() => _DashboardHomeState();
}

class _DashboardHomeState extends State<_DashboardHome> {
  static const Map<String, String> _regions = {
    'mx': 'Mexico',
    'us': 'United States',
    'eu': 'Europe',
  };

  final TextEditingController _tokenController = TextEditingController();

  // Sensitive bearer token kept strictly in ephemeral memory, never persisted.
  String _token = '';
  String _region = 'mx';
  int _activeUsers = 0;
  double _revenue = 0.0;
  bool _loading = false;
  String? _errorMessage;

  @override
  void dispose() {
    _token = '';
    _tokenController.dispose();
    super.dispose();
  }

  Future<void> _fetchMetrics() async {
    if (_token.trim().isEmpty || _loading) return;
    setState(() {
      _loading = true;
      _errorMessage = null;
    });

    final client = HttpClient();
    try {
      final uri = Uri.parse('https://api.example.com/v1/metrics');
      final request = await client.postUrl(uri);
      request.headers.set(HttpHeaders.authorizationHeader, 'Bearer $_token');
      request.headers.set(HttpHeaders.contentTypeHeader, 'application/json');
      request.write(jsonEncode({'region': _region}));

      final response = await request.close();
      final body = await response.transform(utf8.decoder).join();

      if (response.statusCode >= 200 && response.statusCode < 300) {
        final decoded = jsonDecode(body) as Map<String, dynamic>;
        if (!mounted) return;
        setState(() {
          _activeUsers = (decoded['active_users'] as num?)?.toInt() ?? 0;
          _revenue = (decoded['revenue'] as num?)?.toDouble() ?? 0.0;
        });
      } else {
        if (!mounted) return;
        setState(() {
          _errorMessage = 'API error (${response.statusCode})';
        });
      }
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _errorMessage = 'Network error: $e';
      });
    } finally {
      client.close();
      if (mounted) {
        setState(() {
          _loading = false;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final canSync = _token.trim().isNotEmpty && !_loading;

    return Scaffold(
      appBar: AppBar(
        title: const Text('Cloud Metrics Dashboard'),
      ),
      body: SafeArea(
        child: Center(
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(16),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 640),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Card(
                    child: Padding(
                      padding: const EdgeInsets.all(16),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          TextField(
                            key: const Key('inp-tok'),
                            controller: _tokenController,
                            obscureText: true,
                            enableSuggestions: false,
                            autocorrect: false,
                            onChanged: (val) => setState(() => _token = val),
                            decoration: const InputDecoration(
                              labelText: 'Bearer Token',
                              border: OutlineInputBorder(),
                              isDense: true,
                            ),
                          ),
                          const SizedBox(height: 12),
                          Row(
                            children: [
                              Expanded(
                                child: DropdownButton<String>(
                                  key: const Key('sel-reg'),
                                  value: _region,
                                  isExpanded: true,
                                  items: _regions.entries
                                      .map(
                                        (entry) => DropdownMenuItem<String>(
                                          value: entry.key,
                                          child: Text(entry.value),
                                        ),
                                      )
                                      .toList(),
                                  onChanged: (val) {
                                    if (val != null) {
                                      setState(() => _region = val);
                                    }
                                  },
                                ),
                              ),
                              const SizedBox(width: 12),
                              ElevatedButton.icon(
                                key: const Key('btn-sync'),
                                onPressed: canSync ? _fetchMetrics : null,
                                icon: _loading
                                    ? const SizedBox(
                                        width: 16,
                                        height: 16,
                                        child: CircularProgressIndicator(
                                          strokeWidth: 2,
                                        ),
                                      )
                                    : const Icon(Icons.sync),
                                label: const Text('Refresh'),
                              ),
                            ],
                          ),
                        ],
                      ),
                    ),
                  ),
                  if (_errorMessage != null) ...[
                    const SizedBox(height: 12),
                    Card(
                      color: const Color(0xFFFEE2E2),
                      child: Padding(
                        padding: const EdgeInsets.all(12),
                        child: Text(
                          _errorMessage!,
                          style: const TextStyle(color: Color(0xFF991B1B)),
                        ),
                      ),
                    ),
                  ],
                  const SizedBox(height: 16),
                  Wrap(
                    spacing: 12,
                    runSpacing: 12,
                    children: [
                      SizedBox(
                        width: 280,
                        child: Card(
                          child: Padding(
                            padding: const EdgeInsets.all(16),
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                const Text('Active Users'),
                                const SizedBox(height: 8),
                                Text(
                                  '$_activeUsers',
                                  style: Theme.of(context)
                                      .textTheme
                                      .headlineMedium,
                                ),
                              ],
                            ),
                          ),
                        ),
                      ),
                      SizedBox(
                        width: 280,
                        child: Card(
                          child: Padding(
                            padding: const EdgeInsets.all(16),
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                const Text('Revenue'),
                                const SizedBox(height: 8),
                                Text(
                                  '\$${_revenue.toStringAsFixed(2)}',
                                  style: Theme.of(context)
                                      .textTheme
                                      .headlineMedium,
                                ),
                              ],
                            ),
                          ),
                        ),
                      ),
                    ],
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}
