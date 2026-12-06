import 'package:flutter/material.dart';

void main() {
  runApp(const OfflineNotesApp());
}

class NoteRecord {
  final String id;
  final String body;

  const NoteRecord({required this.id, required this.body});
}

class _LocalNotesStore {
  final List<NoteRecord> _rows = [];
  bool _initialized = false;

  void open(String dbName) {
    if (_initialized) return;
    _initialized = true;
  }

  void insert(NoteRecord note) {
    _rows.add(note);
  }

  void deleteById(String id) {
    _rows.removeWhere((row) => row.id == id);
  }

  List<NoteRecord> queryAll() => List<NoteRecord>.unmodifiable(_rows);
}

class OfflineNotesApp extends StatelessWidget {
  const OfflineNotesApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Offline SQLite Notes',
      debugShowCheckedModeBanner: false,
      theme: ThemeData(
        colorScheme: ColorScheme.fromSeed(seedColor: const Color(0xFF4F46E5)),
        useMaterial3: true,
      ),
      home: const _OfflineNotesHome(),
    );
  }
}

class _OfflineNotesHome extends StatefulWidget {
  const _OfflineNotesHome();

  @override
  State<_OfflineNotesHome> createState() => _OfflineNotesHomeState();
}

class _OfflineNotesHomeState extends State<_OfflineNotesHome> {
  final _LocalNotesStore _db = _LocalNotesStore();
  final TextEditingController _noteController = TextEditingController();
  List<NoteRecord> _notes = const [];
  int _nextId = 1;

  @override
  void initState() {
    super.initState();
    _db.open('notes.db');
    _notes = _db.queryAll();
  }

  @override
  void dispose() {
    _noteController.dispose();
    super.dispose();
  }

  void _addNote() {
    final body = _noteController.text.trim();
    if (body.isEmpty) return;
    _db.insert(NoteRecord(id: 'note_${_nextId++}', body: body));
    setState(() {
      _notes = _db.queryAll();
      _noteController.clear();
    });
  }

  void _deleteNote(String id) {
    _db.deleteById(id);
    setState(() {
      _notes = _db.queryAll();
    });
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('Offline SQLite Notes'),
      ),
      body: SafeArea(
        child: Center(
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 680),
            child: Padding(
              padding: const EdgeInsets.all(16),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Row(
                    children: [
                      Expanded(
                        child: TextField(
                          key: const Key('inp-note'),
                          controller: _noteController,
                          decoration: const InputDecoration(
                            labelText: 'New note',
                            border: OutlineInputBorder(),
                            isDense: true,
                          ),
                          onSubmitted: (_) => _addNote(),
                        ),
                      ),
                      const SizedBox(width: 10),
                      ElevatedButton(
                        key: const Key('btn-add'),
                        onPressed: _addNote,
                        child: const Text('Add'),
                      ),
                    ],
                  ),
                  const SizedBox(height: 14),
                  Text(
                    'Notas (${_notes.length})',
                    style: Theme.of(context).textTheme.titleMedium,
                  ),
                  const SizedBox(height: 8),
                  Expanded(
                    child: _notes.isEmpty
                        ? const Center(child: Text('No notes saved yet.'))
                        : ListView.builder(
                            itemCount: _notes.length,
                            itemBuilder: (context, index) {
                              final note = _notes[index];
                              return Card(
                                key: Key('note-row-$index'),
                                child: ListTile(
                                  title: Text(note.body),
                                  trailing: IconButton(
                                    icon: const Icon(Icons.delete_outline),
                                    onPressed: () => _deleteNote(note.id),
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
