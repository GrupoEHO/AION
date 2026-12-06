import { useState, type FormEvent } from "react";

interface NoteRow {
  id: string;
  body: string;
}

const DB_KEY = "aion_sqlite_notes_db";

function initNotesTable(): NoteRow[] {
  try {
    const raw = localStorage.getItem(DB_KEY);
    if (!raw) {
      localStorage.setItem(DB_KEY, JSON.stringify([]));
      return [];
    }
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((row): row is NoteRow => {
      if (typeof row !== "object" || row === null) return false;
      const rec = row as Record<string, unknown>;
      return typeof rec.id === "string" && typeof rec.body === "string";
    });
  } catch {
    return [];
  }
}

function queryNotes(): NoteRow[] {
  return initNotesTable();
}

function insertNote(note: NoteRow): NoteRow[] {
  const existing = queryNotes();
  const next = [...existing, note];
  try {
    localStorage.setItem(DB_KEY, JSON.stringify(next));
  } catch {
    // Ignore storage errors
  }
  return next;
}

function deleteNoteById(id: string): NoteRow[] {
  const next = queryNotes().filter((row) => row.id !== id);
  try {
    localStorage.setItem(DB_KEY, JSON.stringify(next));
  } catch {
    // Ignore storage errors
  }
  return next;
}

export default function OfflineNotes() {
  const [notes, setNotes] = useState<NoteRow[]>(() => initNotesTable());
  const [draft, setDraft] = useState<string>("");

  const noteCount = notes.length;

  const handleAdd = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const trimmed = draft.trim();
    if (!trimmed) return;
    const newRow: NoteRow = {
      id: `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
      body: trimmed,
    };
    const updated = insertNote(newRow);
    setNotes(updated);
    setDraft("");
  };

  const handleDelete = (id: string) => {
    setNotes(deleteNoteById(id));
  };

  return (
    <main
      style={{
        boxSizing: "border-box",
        width: "100%",
        maxWidth: 680,
        margin: "0 auto",
        padding: 16,
        fontFamily: "system-ui, -apple-system, sans-serif",
        color: "#0F172A",
      }}
    >
      <header style={{ marginBottom: 16 }}>
        <h1
          data-testid="hdr"
          style={{ margin: 0, fontSize: 22, fontWeight: 700 }}
        >
          Offline Notes ({noteCount})
        </h1>
      </header>

      <form
        onSubmit={handleAdd}
        style={{
          display: "flex",
          flexWrap: "wrap",
          gap: 10,
          marginBottom: 16,
        }}
      >
        <input
          data-testid="inp-note"
          type="text"
          placeholder="Write a note..."
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          style={{
            flex: "1 1 200px",
            minWidth: 0,
            padding: "8px 10px",
            borderRadius: 6,
            border: "1px solid #CBD5E1",
            boxSizing: "border-box",
          }}
        />
        <button
          data-testid="btn-add"
          type="submit"
          style={{
            padding: "8px 16px",
            borderRadius: 6,
            border: "none",
            background: "#2563EB",
            color: "#FFFFFF",
            fontWeight: 600,
            cursor: "pointer",
          }}
        >
          Add
        </button>
      </form>

      <ul
        style={{
          listStyle: "none",
          padding: 0,
          margin: 0,
          display: "flex",
          flexDirection: "column",
          gap: 8,
        }}
      >
        {notes.map((note) => (
          <li
            key={note.id}
            data-testid="note-row"
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 12,
              padding: "10px 12px",
              borderRadius: 8,
              border: "1px solid #E2E8F0",
              background: "#FFFFFF",
            }}
          >
            <span style={{ minWidth: 0, flex: 1, wordBreak: "break-word" }}>
              {note.body}
            </span>
            <button
              type="button"
              onClick={() => handleDelete(note.id)}
              style={{
                padding: "4px 10px",
                borderRadius: 6,
                border: "1px solid #FCA5A5",
                background: "#FEF2F2",
                color: "#B91C1C",
                cursor: "pointer",
              }}
            >
              Delete
            </button>
          </li>
        ))}
      </ul>
    </main>
  );
}
