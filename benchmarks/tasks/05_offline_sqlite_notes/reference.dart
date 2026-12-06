import 'package:flutter/material.dart';

class NoteItem {
  final String id;
  final String body;

  NoteItem({required this.id, required this.body});
}

class OfflineNotesApp extends StatefulWidget {
  const OfflineNotesApp({super.key});

  @override
  State<OfflineNotesApp> createState() => _OfflineNotesAppState();
}

class _OfflineNotesAppState extends State<OfflineNotesApp> {
  final List<NoteItem> _notes = [];
  final TextEditingController _draftCtrl = TextEditingController();

  void _saveNote() {
    if (_draftCtrl.text.isEmpty) return;
    setState(() {
      _notes.insert(
        0,
        NoteItem(
          id: '${DateTime.now().microsecondsSinceEpoch}',
          body: _draftCtrl.text,
        ),
      );
      _draftCtrl.clear();
    });
  }

  @override
  void dispose() {
    _draftCtrl.dispose();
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
                Text(
                  'Notas (${_notes.length})',
                  key: const Key('hdr'),
                  style: const TextStyle(fontSize: 22, fontWeight: FontWeight.bold),
                ),
                const SizedBox(height: 12),
                TextField(
                  key: const Key('inp-note'),
                  controller: _draftCtrl,
                  decoration: const InputDecoration(hintText: 'Escribe una nota...'),
                ),
                const SizedBox(height: 8),
                ElevatedButton(
                  key: const Key('btn-add'),
                  onPressed: _saveNote,
                  child: const Text('Guardar nota'),
                ),
                const SizedBox(height: 12),
                Expanded(
                  child: ListView.builder(
                    itemCount: _notes.length,
                    itemBuilder: (_, i) => ListTile(
                      key: Key('note-row-$i'),
                      title: Text(_notes[i].body),
                    ),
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
