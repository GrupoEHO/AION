import React, { useMemo, useState } from "react";

interface Lead {
  id: string;
  name: string;
  status: "won" | "open";
  value: number;
}

export default function MultiScreenCrm() {
  const [screen, setScreen] = useState<"list" | "add">("list");
  const [leads, setLeads] = useState<Lead[]>([
    { id: "1", name: "Globex", status: "won", value: 1200 },
    { id: "2", name: "Initech", status: "open", value: 800 },
  ]);
  const [query, setQuery] = useState("");
  const [newName, setNewName] = useState("");
  const [newVal, setNewVal] = useState("");

  const wonCount = useMemo(
    () => leads.filter((l) => l.status === "won").length,
    [leads]
  );

  const filteredSorted = useMemo(() => {
    const q = query.trim().toLowerCase();
    return leads
      .filter((l) => !q || l.name.toLowerCase().includes(q))
      .sort((a, b) => b.value - a.value);
  }, [leads, query]);

  const handleSave = () => {
    const val = parseFloat(newVal) || 0;
    setLeads((prev) => [
      ...prev,
      { id: `${Date.now()}-${prev.length}`, name: newName, status: "open", value: val },
    ]);
    setNewName("");
    setNewVal("");
    setScreen("list");
  };

  return (
    <div style={{ minHeight: "100vh", background: "#F8FAFC" }}>
      <nav style={{ display: "flex", gap: 8, padding: 12, background: "#0F172A" }}>
        <button data-testid="tab-list" onClick={() => setScreen("list")}>Leads</button>
        <button data-testid="tab-add" onClick={() => setScreen("add")}>Nuevo</button>
      </nav>
      {screen === "list" ? (
        <div style={{ padding: 16 }}>
          <div style={{ display: "flex", justifyContent: "space-between", marginBottom: 12 }}>
            <span data-testid="kpi-total">Total: {leads.length}</span>
            <span data-testid="kpi-won">Ganados: {wonCount}</span>
          </div>
          <input
            data-testid="inp-query"
            placeholder="Buscar lead..."
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
          <ul data-testid="lead-list">
            {filteredSorted.map((l) => (
              <li key={l.id} data-testid="lead-row">
                {l.name} ({l.status}) - ${l.value}
              </li>
            ))}
          </ul>
        </div>
      ) : (
        <div style={{ padding: 16, display: "flex", flexDirection: "column", gap: 10 }}>
          <h2>Agregar Lead</h2>
          <input
            data-testid="inp-name"
            placeholder="Empresa..."
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
          />
          <input
            data-testid="inp-val"
            type="number"
            placeholder="Valor..."
            value={newVal}
            onChange={(e) => setNewVal(e.target.value)}
          />
          <button data-testid="btn-save" onClick={handleSave}>Guardar</button>
        </div>
      )}
    </div>
  );
}
