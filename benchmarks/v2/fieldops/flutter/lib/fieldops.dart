import 'package:flutter/material.dart';
import 'date_utils.dart';
import 'models.dart';

enum _Screen { orders, detail, newOrder, technicians, settings }

const String kApiBaseUrl = 'https://api.fieldops.example.com';

class FieldOpsApp extends StatefulWidget {
  const FieldOpsApp({super.key, this.onFetchOrders});

  /// Optional remote loader injected by tests or production wiring.
  final Future<List<WorkOrder>> Function(String token)? onFetchOrders;

  @override
  State<FieldOpsApp> createState() => _FieldOpsAppState();
}

class _FieldOpsAppState extends State<FieldOpsApp> {
  List<WorkOrder> _orders = List<WorkOrder>.from(kInitialOrders);
  final List<Technician> _technicians = List<Technician>.from(kInitialTechnicians);
  bool _dark = false;
  // Sensitive token: kept in memory only, never persisted.
  String _token = '';

  _Screen _screen = _Screen.orders;
  String _selectedId = 'o1';

  String _query = '';
  String _statusFilter = 'All';
  String _sortBy = 'scheduled_at';

  bool _syncLoading = false;
  String _syncError = '';
  String _settingsMsg = '';

  final _titleCtrl = TextEditingController();
  final _customerCtrl = TextEditingController();
  final _dateCtrl = TextEditingController(text: '2026-12-30');
  final _amountCtrl = TextEditingController();
  OrderStatus _formStatus = OrderStatus.open;
  String _formTechId = 't1';
  String _formError = '';

  @override
  void dispose() {
    _titleCtrl.dispose();
    _customerCtrl.dispose();
    _dateCtrl.dispose();
    _amountCtrl.dispose();
    super.dispose();
  }

  List<Technician> get _activeTechnicians =>
      _technicians.where((t) => t.active).toList();

  String _techName(String id) {
    for (final t in _technicians) {
      if (t.id == id) return t.name;
    }
    return 'Unassigned';
  }

  int get _openCount =>
      _orders.where((o) => o.status == OrderStatus.open).length;

  int get _doneThisWeek => _orders
      .where((o) => o.status == OrderStatus.done && isInCurrentWeek(o.scheduledAt))
      .length;

  double get _totalAmount => _orders.fold<double>(0.0, (a, o) => a + o.amount);

  List<WorkOrder> get _visibleOrders {
    final q = _query.trim().toLowerCase();
    final filtered = _orders.where((o) {
      if (_statusFilter != 'All' && o.status.wireName != _statusFilter) {
        return false;
      }
      if (q.isEmpty) return true;
      return o.title.toLowerCase().contains(q) ||
          o.customer.toLowerCase().contains(q);
    }).toList();
    filtered.sort((a, b) {
      if (_sortBy == 'amount') return b.amount.compareTo(a.amount);
      return a.scheduledAt.compareTo(b.scheduledAt);
    });
    return filtered;
  }

  WorkOrder? get _selectedOrder {
    for (final o in _orders) {
      if (o.id == _selectedId) return o;
    }
    return _orders.isNotEmpty ? _orders.first : null;
  }

  Future<void> _handleSync() async {
    setState(() {
      _syncLoading = true;
      _syncError = '';
    });
    try {
      final loader = widget.onFetchOrders;
      if (loader == null) {
        throw Exception('Remote loader not configured');
      }
      final fetched = await loader(_token);
      if (!mounted) return;
      setState(() {
        _orders = fetched;
        _syncLoading = false;
      });
    } catch (_) {
      if (!mounted) return;
      setState(() {
        _syncLoading = false;
        _syncError = 'Could not load orders from server';
      });
    }
  }

  void _handleSaveOrder() {
    final cleanTitle = _titleCtrl.text.trim();
    final cleanCustomer = _customerCtrl.text.trim();
    final parsedAmount = double.tryParse(_amountCtrl.text.trim()) ?? 0.0;

    if (cleanTitle.length < 2) {
      setState(() => _formError = 'Title must be at least 2 characters');
      return;
    }
    if (parsedAmount <= 0) {
      setState(() => _formError = 'Amount must be greater than 0');
      return;
    }

    setState(() {
      _orders.add(
        WorkOrder(
          id: 'o-${DateTime.now().microsecondsSinceEpoch}',
          title: cleanTitle,
          customer: cleanCustomer.isEmpty ? 'General' : cleanCustomer,
          status: _formStatus,
          technicianId: _formTechId,
          scheduledAt:
              _dateCtrl.text.trim().isEmpty ? '2026-12-30' : _dateCtrl.text.trim(),
          amount: parsedAmount,
        ),
      );
      _titleCtrl.clear();
      _customerCtrl.clear();
      _amountCtrl.clear();
      _formStatus = OrderStatus.open;
      _formError = '';
      _screen = _Screen.orders;
    });
  }

  @override
  Widget build(BuildContext context) {
    final bg = _dark ? const Color(0xFF0F172A) : const Color(0xFFF8FAFC);
    final surface = _dark ? const Color(0xFF1E293B) : Colors.white;
    final primary = _dark ? const Color(0xFF60A5FA) : const Color(0xFF2563EB);
    final navBg = _dark ? const Color(0xFF020617) : const Color(0xFF0F172A);

    return MaterialApp(
      theme: ThemeData(
        brightness: _dark ? Brightness.dark : Brightness.light,
        scaffoldBackgroundColor: bg,
      ),
      home: Scaffold(
        body: SafeArea(
          child: Column(
            children: [
              Container(
                color: navBg,
                padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
                child: Wrap(
                  spacing: 8,
                  runSpacing: 6,
                  children: [
                    _navBtn('nav_orders', 'Orders', _Screen.orders, primary),
                    _navBtn('nav_new', 'New', _Screen.newOrder, primary),
                    _navBtn('nav_techs', 'Technicians', _Screen.technicians, primary),
                    _navBtn('nav_settings', 'Settings', _Screen.settings, primary),
                  ],
                ),
              ),
              Expanded(
                child: SingleChildScrollView(
                  padding: const EdgeInsets.all(16),
                  child: _buildBody(surface, primary),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _navBtn(String key, String label, _Screen target, Color primary) {
    return ElevatedButton(
      key: Key(key),
      style: ElevatedButton.styleFrom(
        backgroundColor: _screen == target ? primary : const Color(0xFF334155),
        foregroundColor: Colors.white,
      ),
      onPressed: () => setState(() => _screen = target),
      child: Text(label),
    );
  }

  Widget _buildBody(Color surface, Color primary) {
    switch (_screen) {
      case _Screen.orders:
        return _buildOrders(surface, primary);
      case _Screen.detail:
        return _buildDetail(surface);
      case _Screen.newOrder:
        return _buildNewOrder(surface, primary);
      case _Screen.technicians:
        return _buildTechnicians(surface);
      case _Screen.settings:
        return _buildSettings(surface);
    }
  }

  Widget _buildOrders(Color surface, Color primary) {
    final visible = _visibleOrders;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          mainAxisAlignment: MainAxisAlignment.spaceBetween,
          children: [
            const Text('Work Orders', style: TextStyle(fontSize: 20, fontWeight: FontWeight.bold)),
            Text('Showing ${visible.length}'),
          ],
        ),
        const SizedBox(height: 12),
        Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            _kpi('kpi_total', 'Total Orders', '${_orders.length}', surface),
            _kpi('kpi_open', 'Open', '$_openCount', surface),
            _kpi('kpi_done_week', 'Done this week', '$_doneThisWeek', surface),
            _kpi('kpi_amount', 'Total Value', formatMoney(_totalAmount), surface),
          ],
        ),
        const SizedBox(height: 12),
        TextField(
          key: const Key('search_input'),
          decoration: const InputDecoration(hintText: 'Search orders...'),
          onChanged: (v) => setState(() => _query = v),
        ),
        const SizedBox(height: 8),
        Wrap(
          spacing: 8,
          children: [
            DropdownButton<String>(
              key: const Key('status_filter'),
              value: _statusFilter,
              items: const [
                DropdownMenuItem(value: 'All', child: Text('All')),
                DropdownMenuItem(value: 'Open', child: Text('Open')),
                DropdownMenuItem(value: 'InProgress', child: Text('In Progress')),
                DropdownMenuItem(value: 'Done', child: Text('Done')),
              ],
              onChanged: (v) => setState(() => _statusFilter = v ?? 'All'),
            ),
            DropdownButton<String>(
              key: const Key('sort_select'),
              value: _sortBy,
              items: const [
                DropdownMenuItem(value: 'scheduled_at', child: Text('Scheduled')),
                DropdownMenuItem(value: 'amount', child: Text('Amount')),
              ],
              onChanged: (v) => setState(() => _sortBy = v ?? 'scheduled_at'),
            ),
          ],
        ),
        const SizedBox(height: 8),
        Wrap(
          spacing: 10,
          crossAxisAlignment: WrapCrossAlignment.center,
          children: [
            ElevatedButton(
              key: const Key('sync_button'),
              style: ElevatedButton.styleFrom(backgroundColor: primary, foregroundColor: Colors.white),
              onPressed: _handleSync,
              child: const Text('Sync Orders'),
            ),
            if (_syncLoading)
              const Text('Loading...', key: Key('sync_loading')),
            if (_syncError.isNotEmpty)
              Text(_syncError, key: const Key('sync_error'), style: const TextStyle(color: Colors.red)),
          ],
        ),
        const SizedBox(height: 12),
        for (final order in visible)
          Card(
            key: Key('order_row_${order.id}'),
            color: surface,
            child: Padding(
              padding: const EdgeInsets.all(12),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Text(order.title, style: const TextStyle(fontWeight: FontWeight.bold)),
                  Text('${order.customer} · ${order.status.wireName} · ${order.scheduledAt}'),
                  const SizedBox(height: 6),
                  Row(
                    mainAxisAlignment: MainAxisAlignment.spaceBetween,
                    children: [
                      Text(formatMoney(order.amount), style: TextStyle(color: primary, fontWeight: FontWeight.bold)),
                      OutlinedButton(
                        key: Key('order_open_btn_${order.id}'),
                        onPressed: () => setState(() {
                          _selectedId = order.id;
                          _screen = _Screen.detail;
                        }),
                        child: const Text('Open'),
                      ),
                    ],
                  ),
                ],
              ),
            ),
          ),
      ],
    );
  }

  Widget _kpi(String key, String label, String value, Color surface) {
    return Container(
      width: 155,
      padding: const EdgeInsets.all(10),
      decoration: BoxDecoration(
        color: surface,
        borderRadius: BorderRadius.circular(10),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(label, style: const TextStyle(fontSize: 11)),
          Text(value, key: Key(key), style: const TextStyle(fontSize: 18, fontWeight: FontWeight.bold)),
        ],
      ),
    );
  }

  Widget _buildDetail(Color surface) {
    final order = _selectedOrder;
    if (order == null) {
      return const Text('No order selected');
    }
    return Card(
      color: surface,
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(order.title, key: const Key('detail_title'), style: const TextStyle(fontSize: 20, fontWeight: FontWeight.bold)),
            const SizedBox(height: 6),
            Text('Customer: ${order.customer}', key: const Key('detail_customer')),
            Text('Status: ${order.status.wireName}', key: const Key('detail_status')),
            Text('Technician: ${_techName(order.technicianId)}', key: const Key('detail_tech')),
            Text('Scheduled: ${order.scheduledAt}', key: const Key('detail_date')),
            Text('Amount: ${formatMoney(order.amount)}', key: const Key('detail_amount')),
            const SizedBox(height: 12),
            OutlinedButton(
              key: const Key('detail_back_btn'),
              onPressed: () => setState(() => _screen = _Screen.orders),
              child: const Text('Back'),
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildNewOrder(Color surface, Color primary) {
    final active = _activeTechnicians;
    return Card(
      color: surface,
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            const Text('New Work Order', style: TextStyle(fontSize: 18, fontWeight: FontWeight.bold)),
            TextField(key: const Key('form_title'), controller: _titleCtrl, decoration: const InputDecoration(hintText: 'Order title')),
            TextField(key: const Key('form_customer'), controller: _customerCtrl, decoration: const InputDecoration(hintText: 'Customer')),
            DropdownButton<OrderStatus>(
              key: const Key('form_status'),
              value: _formStatus,
              items: const [
                DropdownMenuItem(value: OrderStatus.open, child: Text('Open')),
                DropdownMenuItem(value: OrderStatus.inProgress, child: Text('In Progress')),
                DropdownMenuItem(value: OrderStatus.done, child: Text('Done')),
              ],
              onChanged: (v) => setState(() => _formStatus = v ?? OrderStatus.open),
            ),
            DropdownButton<String>(
              key: const Key('form_tech'),
              value: _formTechId,
              items: [
                for (final t in active)
                  DropdownMenuItem(value: t.id, child: Text(t.name)),
              ],
              onChanged: (v) => setState(() => _formTechId = v ?? _formTechId),
            ),
            TextField(key: const Key('form_date'), controller: _dateCtrl, decoration: const InputDecoration(hintText: 'YYYY-MM-DD')),
            TextField(key: const Key('form_amount'), controller: _amountCtrl, keyboardType: TextInputType.number, decoration: const InputDecoration(hintText: 'Amount')),
            if (_formError.isNotEmpty)
              Text(_formError, key: const Key('form_error'), style: const TextStyle(color: Colors.red)),
            const SizedBox(height: 10),
            Row(
              children: [
                ElevatedButton(
                  key: const Key('form_save_btn'),
                  style: ElevatedButton.styleFrom(backgroundColor: primary, foregroundColor: Colors.white),
                  onPressed: _handleSaveOrder,
                  child: const Text('Save Order'),
                ),
                const SizedBox(width: 8),
                OutlinedButton(
                  key: const Key('form_cancel_btn'),
                  onPressed: () => setState(() => _screen = _Screen.orders),
                  child: const Text('Cancel'),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildTechnicians(Color surface) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text('Technicians (${_technicians.length})', style: const TextStyle(fontSize: 20, fontWeight: FontWeight.bold)),
        const SizedBox(height: 12),
        for (final tech in _technicians)
          Card(
            key: Key('tech_row_${tech.id}'),
            color: surface,
            child: Padding(
              padding: const EdgeInsets.all(12),
              child: Row(
                mainAxisAlignment: MainAxisAlignment.spaceBetween,
                children: [
                  Text(tech.name, key: Key('tech_name_${tech.id}'), style: const TextStyle(fontWeight: FontWeight.w600)),
                  Text('Active: ${tech.active}', key: Key('tech_status_${tech.id}')),
                ],
              ),
            ),
          ),
      ],
    );
  }

  Widget _buildSettings(Color surface) {
    return Card(
      color: surface,
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const Text('Settings', style: TextStyle(fontSize: 18, fontWeight: FontWeight.bold)),
            SwitchListTile(
              key: const Key('settings_dark_sw'),
              title: const Text('Dark mode'),
              value: _dark,
              onChanged: (v) => setState(() => _dark = v),
            ),
            TextField(
              key: const Key('settings_token_input'),
              obscureText: true,
              decoration: const InputDecoration(labelText: 'API Access Token (memory only)'),
              onChanged: (v) => _token = v,
            ),
            const SizedBox(height: 8),
            const Text('Server: $kApiBaseUrl'),
            const SizedBox(height: 12),
            ElevatedButton(
              key: const Key('settings_reset_btn'),
              style: ElevatedButton.styleFrom(backgroundColor: Colors.red, foregroundColor: Colors.white),
              onPressed: () => setState(() {
                _orders = [];
                _settingsMsg = 'Local orders cleared';
              }),
              child: const Text('Clear Orders'),
            ),
            const SizedBox(height: 6),
            Text(_settingsMsg, key: const Key('settings_saved_label')),
          ],
        ),
      ),
    );
  }
}
