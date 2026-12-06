import 'package:flutter/material.dart';

class Lead {
  final String id;
  final String name;
  final String status;
  final double value;

  Lead({required this.id, required this.name, required this.status, required this.value});
}

class MultiScreenCrmApp extends StatefulWidget {
  const MultiScreenCrmApp({super.key});

  @override
  State<MultiScreenCrmApp> createState() => _MultiScreenCrmAppState();
}

class _MultiScreenCrmAppState extends State<MultiScreenCrmApp> {
  String _screen = 'list';
  final List<Lead> _leads = [
    Lead(id: '1', name: 'Globex', status: 'won', value: 1200),
    Lead(id: '2', name: 'Initech', status: 'open', value: 800),
  ];
  final TextEditingController _queryCtrl = TextEditingController();
  final TextEditingController _nameCtrl = TextEditingController();
  final TextEditingController _valCtrl = TextEditingController();
  String _query = '';

  int get _wonCount => _leads.where((l) => l.status == 'won').length;

  List<Lead> get _filteredSorted {
    final q = _query.trim().toLowerCase();
    final list = _leads
        .where((l) => q.isEmpty || l.name.toLowerCase().contains(q))
        .toList();
    list.sort((a, b) => b.value.compareTo(a.value));
    return list;
  }

  void _saveLead() {
    final val = double.tryParse(_valCtrl.text) ?? 0.0;
    setState(() {
      _leads.add(Lead(
        id: '${DateTime.now().microsecondsSinceEpoch}',
        name: _nameCtrl.text,
        status: 'open',
        value: val,
      ));
      _nameCtrl.clear();
      _valCtrl.clear();
      _screen = 'list';
    });
  }

  @override
  void dispose() {
    _queryCtrl.dispose();
    _nameCtrl.dispose();
    _valCtrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final visible = _filteredSorted;
    return MaterialApp(
      home: Scaffold(
        backgroundColor: const Color(0xFFF8FAFC),
        appBar: AppBar(
          backgroundColor: const Color(0xFF0F172A),
          title: Row(
            children: [
              TextButton(
                key: const Key('tab-list'),
                onPressed: () => setState(() => _screen = 'list'),
                child: const Text('Leads', style: TextStyle(color: Colors.white)),
              ),
              TextButton(
                key: const Key('tab-add'),
                onPressed: () => setState(() => _screen = 'add'),
                child: const Text('Nuevo', style: TextStyle(color: Colors.white)),
              ),
            ],
          ),
        ),
        body: _screen == 'list'
            ? Padding(
                padding: const EdgeInsets.all(16),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Row(
                      mainAxisAlignment: MainAxisAlignment.spaceBetween,
                      children: [
                        Text('Total: ${_leads.length}', key: const Key('kpi-total')),
                        Text('Ganados: $_wonCount', key: const Key('kpi-won')),
                      ],
                    ),
                    const SizedBox(height: 12),
                    TextField(
                      key: const Key('inp-query'),
                      controller: _queryCtrl,
                      decoration: const InputDecoration(hintText: 'Buscar lead...'),
                      onChanged: (v) => setState(() => _query = v),
                    ),
                    const SizedBox(height: 12),
                    Expanded(
                      child: ListView.builder(
                        itemCount: visible.length,
                        itemBuilder: (_, i) => ListTile(
                          key: Key('lead-row-$i'),
                          title: Text('${visible[i].name} (${visible[i].status})'),
                          trailing: Text('\$${visible[i].value}'),
                        ),
                      ),
                    ),
                  ],
                ),
              )
            : Padding(
                padding: const EdgeInsets.all(16),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    const Text('Agregar Lead', style: TextStyle(fontSize: 18, fontWeight: FontWeight.bold)),
                    TextField(key: const Key('inp-name'), controller: _nameCtrl, decoration: const InputDecoration(hintText: 'Empresa...')),
                    TextField(key: const Key('inp-val'), controller: _valCtrl, keyboardType: TextInputType.number, decoration: const InputDecoration(hintText: 'Valor...')),
                    const SizedBox(height: 12),
                    ElevatedButton(key: const Key('btn-save'), onPressed: _saveLead, child: const Text('Guardar')),
                  ],
                ),
              ),
      ),
    );
  }
}
