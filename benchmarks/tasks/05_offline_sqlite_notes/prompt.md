# Task 05: Offline SQLite Notes

Build an offline-first notes app backed by local SQLite (`aion/sqlite@1.0`) with:
1. `@init` lifecycle hook opening `"notes.db"`, creating table `notes (id TEXT PRIMARY KEY, body TEXT)` if not exists, and querying existing rows into `#S_notes`.
2. Text input for a new note and an "Add" button that inserts into SQLite, reloads `#S_notes` via `db.query(...)`, and clears the input.
3. Computed note counter (`#C_note_count`) and a list showing every note.
4. Zero layout overflow on `390x844` and `1440x900`.
