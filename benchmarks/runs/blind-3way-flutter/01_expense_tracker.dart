import 'package:flutter/material.dart';

void main() {
  runApp(const ExpenseTrackerApp());
}

class Expense {
  final String id;
  final String title;
  final String category;
  final double amount;

  const Expense({
    required this.id,
    required this.title,
    required this.category,
    required this.amount,
  });
}

class ExpenseTrackerApp extends StatelessWidget {
  const ExpenseTrackerApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Expense Tracker',
      debugShowCheckedModeBanner: false,
      theme: ThemeData(
        colorScheme: ColorScheme.fromSeed(seedColor: const Color(0xFF2563EB)),
        useMaterial3: true,
      ),
      home: const _ExpenseTrackerHome(),
    );
  }
}

class _ExpenseTrackerHome extends StatefulWidget {
  const _ExpenseTrackerHome();

  @override
  State<_ExpenseTrackerHome> createState() => _ExpenseTrackerHomeState();
}

class _ExpenseTrackerHomeState extends State<_ExpenseTrackerHome> {
  static const Map<String, String> _categoryLabels = {
    'food': 'Comida',
    'transport': 'Transporte',
    'other': 'Otros',
  };

  final List<Expense> _expenses = [];
  final TextEditingController _titleController = TextEditingController();
  final TextEditingController _amountController = TextEditingController();
  String _selectedCategory = 'food';
  int _nextId = 1;

  double get _total =>
      _expenses.fold(0.0, (sum, item) => sum + item.amount);

  double get _foodTotal => _expenses
      .where((item) => item.category == 'food')
      .fold(0.0, (sum, item) => sum + item.amount);

  @override
  void dispose() {
    _titleController.dispose();
    _amountController.dispose();
    super.dispose();
  }

  void _addExpense() {
    final title = _titleController.text.trim();
    final amount = double.tryParse(_amountController.text.trim());
    if (title.isEmpty || amount == null || amount <= 0) {
      return;
    }
    setState(() {
      _expenses.add(
        Expense(
          id: 'exp_${_nextId++}',
          title: title,
          category: _selectedCategory,
          amount: amount,
        ),
      );
      _titleController.clear();
      _amountController.clear();
    });
  }

  void _deleteExpense(String id) {
    setState(() {
      _expenses.removeWhere((item) => item.id == id);
    });
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('Personal Expense Tracker'),
      ),
      body: SafeArea(
        child: Center(
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 720),
            child: Padding(
              padding: const EdgeInsets.all(16),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Wrap(
                    spacing: 12,
                    runSpacing: 8,
                    children: [
                      Chip(
                        label: Text('Total: \$${_total.toStringAsFixed(2)}'),
                      ),
                      Chip(
                        label: Text('Comida: \$${_foodTotal.toStringAsFixed(2)}'),
                      ),
                    ],
                  ),
                  const SizedBox(height: 12),
                  Card(
                    child: Padding(
                      padding: const EdgeInsets.all(12),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          TextField(
                            key: const Key('inp-title'),
                            controller: _titleController,
                            decoration: const InputDecoration(
                              labelText: 'Title',
                              border: OutlineInputBorder(),
                              isDense: true,
                            ),
                          ),
                          const SizedBox(height: 10),
                          Row(
                            children: [
                              Expanded(
                                child: TextField(
                                  key: const Key('inp-amount'),
                                  controller: _amountController,
                                  keyboardType:
                                      const TextInputType.numberWithOptions(
                                    decimal: true,
                                  ),
                                  decoration: const InputDecoration(
                                    labelText: 'Amount',
                                    border: OutlineInputBorder(),
                                    isDense: true,
                                  ),
                                ),
                              ),
                              const SizedBox(width: 10),
                              DropdownButton<String>(
                                key: const Key('sel-cat'),
                                value: _selectedCategory,
                                items: _categoryLabels.entries
                                    .map(
                                      (entry) => DropdownMenuItem<String>(
                                        value: entry.key,
                                        child: Text(entry.value),
                                      ),
                                    )
                                    .toList(),
                                onChanged: (val) {
                                  if (val != null) {
                                    setState(() => _selectedCategory = val);
                                  }
                                },
                              ),
                              const SizedBox(width: 10),
                              ElevatedButton(
                                key: const Key('btn-add'),
                                onPressed: _addExpense,
                                child: const Text('Add'),
                              ),
                            ],
                          ),
                        ],
                      ),
                    ),
                  ),
                  const SizedBox(height: 12),
                  Text(
                    'Gastos (${_expenses.length})',
                    style: Theme.of(context).textTheme.titleMedium,
                  ),
                  const SizedBox(height: 8),
                  Expanded(
                    child: _expenses.isEmpty
                        ? const Center(
                            child: Text('No expenses yet.'),
                          )
                        : ListView.builder(
                            itemCount: _expenses.length,
                            itemBuilder: (context, index) {
                              final item = _expenses[index];
                              final catLabel =
                                  _categoryLabels[item.category] ?? item.category;
                              return Card(
                                key: Key('exp-row-$index'),
                                child: ListTile(
                                  title: Text(item.title),
                                  subtitle: Text(catLabel),
                                  trailing: Row(
                                    mainAxisSize: MainAxisSize.min,
                                    children: [
                                      Text(
                                        '\$${item.amount.toStringAsFixed(2)}',
                                        style: const TextStyle(
                                          fontWeight: FontWeight.w600,
                                        ),
                                      ),
                                      IconButton(
                                        key: Key('btn-del-${item.id}'),
                                        icon: const Icon(Icons.delete_outline),
                                        onPressed: () => _deleteExpense(item.id),
                                      ),
                                    ],
                                  ),
                                ),
                              );
                            },
                          ),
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
