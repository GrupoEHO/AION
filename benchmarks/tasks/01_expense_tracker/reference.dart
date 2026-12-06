import 'package:flutter/material.dart';

class Expense {
  final String id;
  final String title;
  final String category;
  final double amount;

  Expense({
    required this.id,
    required this.title,
    required this.category,
    required this.amount,
  });
}

class ExpenseTrackerApp extends StatefulWidget {
  const ExpenseTrackerApp({super.key});

  @override
  State<ExpenseTrackerApp> createState() => _ExpenseTrackerAppState();
}

class _ExpenseTrackerAppState extends State<ExpenseTrackerApp> {
  final List<Expense> _expenses = [];
  final TextEditingController _titleCtrl = TextEditingController();
  final TextEditingController _amountCtrl = TextEditingController();
  String _category = 'food';

  double get _total => _expenses.fold(0.0, (s, e) => s + e.amount);
  double get _foodTotal => _expenses
      .where((e) => e.category == 'food')
      .fold(0.0, (s, e) => s + e.amount);

  void _addExpense() {
    final amount = double.tryParse(_amountCtrl.text) ?? 0.0;
    if (amount <= 0) return;
    setState(() {
      _expenses.add(Expense(
        id: '${DateTime.now().microsecondsSinceEpoch}',
        title: _titleCtrl.text,
        category: _category,
        amount: amount,
      ));
      _titleCtrl.clear();
      _amountCtrl.clear();
    });
  }

  @override
  void dispose() {
    _titleCtrl.dispose();
    _amountCtrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      home: Scaffold(
        backgroundColor: const Color(0xFFF8FAFC),
        body: SafeArea(
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(16),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Text(
                  'Gastos (${_expenses.length})',
                  key: const Key('hdr'),
                  style: const TextStyle(fontSize: 22, fontWeight: FontWeight.bold),
                ),
                const SizedBox(height: 12),
                Container(
                  padding: const EdgeInsets.all(12),
                  decoration: BoxDecoration(
                    color: Colors.white,
                    borderRadius: BorderRadius.circular(10),
                  ),
                  child: Row(
                    mainAxisAlignment: MainAxisAlignment.spaceBetween,
                    children: [
                      Text('Total: \$${_total.toStringAsFixed(2)}', key: const Key('total')),
                      Text('Comida: \$${_foodTotal.toStringAsFixed(2)}', key: const Key('food-total')),
                    ],
                  ),
                ),
                const SizedBox(height: 12),
                TextField(
                  key: const Key('inp-title'),
                  controller: _titleCtrl,
                  decoration: const InputDecoration(hintText: 'Concepto...'),
                ),
                const SizedBox(height: 8),
                TextField(
                  key: const Key('inp-amount'),
                  controller: _amountCtrl,
                  keyboardType: TextInputType.number,
                  decoration: const InputDecoration(hintText: 'Monto...'),
                ),
                const SizedBox(height: 8),
                DropdownButton<String>(
                  key: const Key('sel-cat'),
                  value: _category,
                  items: const [
                    DropdownMenuItem(value: 'food', child: Text('Comida')),
                    DropdownMenuItem(value: 'transport', child: Text('Transporte')),
                    DropdownMenuItem(value: 'other', child: Text('Otros')),
                  ],
                  onChanged: (v) {
                    if (v != null) setState(() => _category = v);
                  },
                ),
                const SizedBox(height: 8),
                ElevatedButton(
                  key: const Key('btn-add'),
                  onPressed: _addExpense,
                  child: const Text('Agregar gasto'),
                ),
                const SizedBox(height: 12),
                for (int i = 0; i < _expenses.length; i++)
                  ListTile(
                    title: Text('${_expenses[i].title} (${_expenses[i].category}) - \$${_expenses[i].amount}'),
                    trailing: TextButton(
                      key: Key('btn-del-$i'),
                      onPressed: () => setState(() => _expenses.removeAt(i)),
                      child: const Text('Borrar'),
                    ),
                  ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
