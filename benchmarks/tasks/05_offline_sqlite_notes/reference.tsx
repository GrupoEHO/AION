import React, { useEffect, useState } from "react";

interface Note {
  id: string;
  body: string;
}

const STORAGE_KEY = "aion_bench_notes_db";

export default function OfflineNotes() {
  const [notes, setNotes] = useState<Note[]>([]);
  const [draft, setDraft] = useState("");

  useEffect(() => {
    try {
      const raw = localStorage.getItem(STORAGE_KEY);
      if (raw) setNotes(JSON.parse(raw) as Note[]);
    } catch {
      setNotes([]);
    }
  }, []);

  const handleSave = () => {
    if (draft.length === 0) return;
    const next: Note[] = [{ id: `${Date.now()}-${notes.length}`, body: draft }, ...notes];
    setNotes(next);
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
    } catch {
      // ignore
    }
    setDraft("");
  };

  return (
    <div style={{ padding: 16, background: "#F8FAFC", minHeight: "100vh" }}>
      <h1 data-testid="hdr">Notas ({notes.length})</h1>
      <div style={{ display: "flex", flexDirection: "column", gap: 8, padding: 12, background: "#FFFFFF", borderRadius: 10 }}>
        <input
          data-testid="inp-note"
          placeholder="Escribe una nota..."
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
        />
        <button data-testid="btn-add" onClick={handleSave}>
          Guardar nota
        </button>
      </div>
      <ul style={{ listStyle: "none", padding: 0, marginTop: 12 }}>
        {notes.map((n) => (
          <li key={n.id} data-testid="note-row" style={{ padding: 10, background: "#FFFFFF", borderRadius: 8, marginBottom: 8 }}>
            {n.body}
          </li>
        ))}
      </ul>
    </div>
  );
}
