import 'package:flutter/material.dart';

void main() {
  runApp(const MultiScreenCrmApp());
}

class Lead {
  final String id;
  final String name;
  final String status;
  final double value;

  const Lead({
    required this.id,
    required this.name,
    required this.status,
    required this.value,
  });
}

class MultiScreenCrmApp extends StatelessWidget {
  const MultiScreenCrmApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Leads CRM',
      debugShowCheckedModeBanner: false,
      theme: ThemeData(
        colorScheme: ColorScheme.fromSeed(seedColor: const Color(0xFF0F766E)),
        useMaterial3: true,
      ),
      home: const _CrmShell(),
    );
  }
}

class _CrmShell extends StatefulWidget {
  const _CrmShell();

  @override
  State<_CrmShell> createState() => _CrmShellState();
}

class _CrmShellState extends State<_CrmShell> {
  final List<Lead> _leads = [
    const Lead(id: '1', name: 'Norte SA', status: 'won', value: 12000),
    const Lead(id: '2', name: 'Beta Labs', status: 'open', value: 4500),
  ];

  int _screenIndex = 0;
  int _nextId = 3;
  String _query = '';
  bool _sortDesc = true;

  final TextEditingController _queryController = TextEditingController();
  final TextEditingController _nameController = TextEditingController();
  final TextEditingController _valueController = TextEditingController();
  String _newStatus = 'open';

  int get _wonCount => _leads.where((lead) => lead.status == 'won').length;

  List<Lead> get _filteredLeads {
    final q = _query.trim().toLowerCase();
    final filtered = _leads
        .where((lead) => q.isEmpty || lead.name.toLowerCase().contains(q))
        .toList();
    filtered.sort(
      (a, b) =>
          _sortDesc ? b.value.compareTo(a.value) : a.value.compareTo(b.value),
    );
    return filtered;
  }

  @override
  void dispose() {
    _queryController.dispose();
    _nameController.dispose();
    _valueController.dispose();
    super.dispose();
  }

  void _saveLead() {
    final name = _nameController.text.trim();
    final value = double.tryParse(_valueController.text.trim());
    if (name.isEmpty || value == null || value < 0) {
      return;
    }
    setState(() {
      _leads.add(
        Lead(
          id: '${_nextId++}',
          name: name,
          status: _newStatus,
          value: value,
        ),
      );
      _nameController.clear();
      _valueController.clear();
      _newStatus = 'open';
      _screenIndex = 0;
    });
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('Leads CRM'),
        bottom: PreferredSize(
          preferredSize: const Size.fromHeight(48),
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 6),
            child: Row(
              children: [
                Expanded(
                  child: FilledButton.tonal(
                    key: const Key('tab-list'),
                    onPressed: () => setState(() => _screenIndex = 0),
                    child: const Text('Leads'),
                  ),
                ),
                const SizedBox(width: 8),
                Expanded(
                  child: FilledButton.tonal(
                    key: const Key('tab-add'),
                    onPressed: () => setState(() => _screenIndex = 1),
                    child: const Text('Add Lead'),
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
      body: SafeArea(
        child: Center(
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 760),
            child: _screenIndex == 0 ? _buildListScreen() : _buildAddScreen(),
          ),
        ),
      ),
    );
  }

  Widget _buildListScreen() {
    final visible = _filteredLeads;
    return Padding(
      padding: const EdgeInsets.all(16),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Wrap(
            spacing: 10,
            runSpacing: 8,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              Chip(label: Text('Total: ${_leads.length}')),
              Chip(label: Text('Ganados: $_wonCount')),
              TextButton.icon(
                onPressed: () => setState(() => _sortDesc = !_sortDesc),
                icon: Icon(
                  _sortDesc ? Icons.arrow_downward : Icons.arrow_upward,
                  size: 16,
                ),
                label: Text(_sortDesc ? 'Value Desc' : 'Value Asc'),
              ),
            ],
          ),
          const SizedBox(height: 10),
          TextField(
            key: const Key('inp-query'),
            controller: _queryController,
            onChanged: (val) => setState(() => _query = val),
            decoration: const InputDecoration(
              labelText: 'Search leads',
              prefixIcon: Icon(Icons.search),
              border: OutlineInputBorder(),
              isDense: true,
            ),
          ),
          const SizedBox(height: 12),
          Expanded(
            child: visible.isEmpty
                ? const Center(child: Text('No matching leads.'))
                : ListView.builder(
                    itemCount: visible.length,
                    itemBuilder: (context, index) {
                      final lead = visible[index];
                      return Card(
                        key: Key('lead-row-$index'),
                        child: ListTile(
                          title: Text(lead.name),
                          subtitle: Text('Status: ${lead.status}'),
                          trailing: Text(
                            '\$${lead.value.toStringAsFixed(2)}',
                            style: const TextStyle(fontWeight: FontWeight.w600),
                          ),
                        ),
                      );
                    },
                  ),
          ),
        ],
      ),
    );
  }

  Widget _buildAddScreen() {
    return SingleChildScrollView(
      padding: const EdgeInsets.all(16),
      child: Card(
        child: Padding(
          padding: const EdgeInsets.all(16),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            mainAxisSize: MainAxisSize.min,
            children: [
              Text(
                'New Lead',
                style: Theme.of(context).textTheme.titleLarge,
              ),
              const SizedBox(height: 12),
              TextField(
                key: const Key('inp-name'),
                controller: _nameController,
                decoration: const InputDecoration(
                  labelText: 'Lead Name',
                  border: OutlineInputBorder(),
                ),
              ),
              const SizedBox(height: 12),
              TextField(
                key: const Key('inp-val'),
                controller: _valueController,
                keyboardType:
                    const TextInputType.numberWithOptions(decimal: true),
                decoration: const InputDecoration(
                  labelText: 'Deal Value',
                  border: OutlineInputBorder(),
                ),
              ),
              const SizedBox(height: 12),
              DropdownButton<String>(
                key: const Key('sel-status'),
                value: _newStatus,
                isExpanded: true,
                items: const [
                  DropdownMenuItem(value: 'open', child: Text('Open')),
                  DropdownMenuItem(value: 'won', child: Text('Won')),
                  DropdownMenuItem(value: 'lost', child: Text('Lost')),
                ],
                onChanged: (val) {
                  if (val != null) {
                    setState(() => _newStatus = val);
                  }
                },
              ),
              const SizedBox(height: 16),
              ElevatedButton(
                key: const Key('btn-save'),
                onPressed: _saveLead,
                child: const Text('Save Lead'),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
