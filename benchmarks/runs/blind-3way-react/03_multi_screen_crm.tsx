import { useMemo, useState, type FormEvent } from "react";

type Screen = "list" | "add";
type LeadStatus = "new" | "qualified" | "won" | "lost";

interface Lead {
  id: string;
  name: string;
  status: LeadStatus;
  value: number;
}

const INITIAL_LEADS: Lead[] = [
  { id: "lead-1", name: "Globex Industries", status: "won", value: 12000 },
  { id: "lead-2", name: "Initech Systems", status: "qualified", value: 8500 },
];

export default function MultiScreenCrm() {
  const [screen, setScreen] = useState<Screen>("list");
  const [leads, setLeads] = useState<Lead[]>(INITIAL_LEADS);
  const [query, setQuery] = useState<string>("");
  const [name, setName] = useState<string>("");
  const [value, setValue] = useState<string>("");
  const [status, setStatus] = useState<LeadStatus>("new");

  const wonCount = useMemo(
    () => leads.filter((lead) => lead.status === "won").length,
    [leads]
  );

  const filteredLeads = useMemo(() => {
    const q = query.trim().toLowerCase();
    return leads
      .filter((lead) => (q ? lead.name.toLowerCase().includes(q) : true))
      .slice()
      .sort((a, b) => b.value - a.value);
  }, [leads, query]);

  const handleSave = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const trimmed = name.trim();
    const numericVal = Number.parseFloat(value);
    if (!trimmed || !Number.isFinite(numericVal) || numericVal < 0) {
      return;
    }
    const newLead: Lead = {
      id: `lead-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
      name: trimmed,
      status,
      value: numericVal,
    };
    setLeads((prev) => [...prev, newLead]);
    setName("");
    setValue("");
    setStatus("new");
    setScreen("list");
  };

  return (
    <main
      style={{
        boxSizing: "border-box",
        width: "100%",
        maxWidth: 760,
        margin: "0 auto",
        padding: 16,
        fontFamily: "system-ui, -apple-system, sans-serif",
        color: "#0F172A",
      }}
    >
      <nav
        style={{
          display: "flex",
          flexWrap: "wrap",
          gap: 8,
          marginBottom: 16,
          paddingBottom: 12,
          borderBottom: "1px solid #E2E8F0",
        }}
      >
        <button
          data-testid="tab-list"
          type="button"
          onClick={() => setScreen("list")}
          style={{
            padding: "8px 14px",
            borderRadius: 6,
            border: "1px solid #CBD5E1",
            background: screen === "list" ? "#2563EB" : "#FFFFFF",
            color: screen === "list" ? "#FFFFFF" : "#0F172A",
            fontWeight: 600,
            cursor: "pointer",
          }}
        >
          Leads
        </button>
        <button
          data-testid="tab-add"
          type="button"
          onClick={() => setScreen("add")}
          style={{
            padding: "8px 14px",
            borderRadius: 6,
            border: "1px solid #CBD5E1",
            background: screen === "add" ? "#2563EB" : "#FFFFFF",
            color: screen === "add" ? "#FFFFFF" : "#0F172A",
            fontWeight: 600,
            cursor: "pointer",
          }}
        >
          Add Lead
        </button>
      </nav>

      {screen === "list" ? (
        <section>
          <div
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(auto-fit, minmax(140px, 1fr))",
              gap: 12,
              marginBottom: 16,
            }}
          >
            <div
              style={{
                padding: 12,
                borderRadius: 8,
                background: "#F1F5F9",
                border: "1px solid #E2E8F0",
              }}
            >
              <div style={{ fontSize: 12, color: "#475569" }}>Total Leads</div>
              <div
                data-testid="kpi-total"
                style={{ fontSize: 20, fontWeight: 700 }}
              >
                {leads.length}
              </div>
            </div>
            <div
              style={{
                padding: 12,
                borderRadius: 8,
                background: "#ECFDF5",
                border: "1px solid #A7F3D0",
              }}
            >
              <div style={{ fontSize: 12, color: "#047857" }}>Won Leads</div>
              <div
                data-testid="kpi-won"
                style={{ fontSize: 20, fontWeight: 700 }}
              >
                {wonCount}
              </div>
            </div>
          </div>

          <input
            data-testid="inp-query"
            type="text"
            placeholder="Search leads..."
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            style={{
              width: "100%",
              boxSizing: "border-box",
              padding: "8px 12px",
              borderRadius: 6,
              border: "1px solid #CBD5E1",
              marginBottom: 14,
            }}
          />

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
            {filteredLeads.map((lead) => (
              <li
                key={lead.id}
                data-testid="lead-row"
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  alignItems: "center",
                  gap: 12,
                  padding: "10px 12px",
                  borderRadius: 8,
                  border: "1px solid #E2E8F0",
                  background: "#FFFFFF",
                }}
              >
                <div style={{ minWidth: 0, flex: 1 }}>
                  <div
                    style={{
                      fontWeight: 600,
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }}
                  >
                    {lead.name}
                  </div>
                  <div style={{ fontSize: 12, color: "#64748B" }}>
                    {lead.status}
                  </div>
                </div>
                <div style={{ fontWeight: 700, whiteSpace: "nowrap" }}>
                  ${lead.value.toFixed(2)}
                </div>
              </li>
            ))}
          </ul>
        </section>
      ) : (
        <form
          onSubmit={handleSave}
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 12,
            maxWidth: 420,
          }}
        >
          <h2 style={{ margin: 0, fontSize: 18 }}>New Lead</h2>
          <input
            data-testid="inp-name"
            type="text"
            placeholder="Company or lead name"
            value={name}
            onChange={(e) => setName(e.target.value)}
            style={{
              width: "100%",
              boxSizing: "border-box",
              padding: "8px 10px",
              borderRadius: 6,
              border: "1px solid #CBD5E1",
            }}
          />
          <input
            data-testid="inp-val"
            type="number"
            min="0"
            step="0.01"
            placeholder="Deal value"
            value={value}
            onChange={(e) => setValue(e.target.value)}
            style={{
              width: "100%",
              boxSizing: "border-box",
              padding: "8px 10px",
              borderRadius: 6,
              border: "1px solid #CBD5E1",
            }}
          />
          <select
            data-testid="sel-status"
            value={status}
            onChange={(e) => setStatus(e.target.value as LeadStatus)}
            style={{
              width: "100%",
              boxSizing: "border-box",
              padding: "8px 10px",
              borderRadius: 6,
              border: "1px solid #CBD5E1",
            }}
          >
            <option value="new">new</option>
            <option value="qualified">qualified</option>
            <option value="won">won</option>
            <option value="lost">lost</option>
          </select>
          <button
            data-testid="btn-save"
            type="submit"
            style={{
              padding: "10px 16px",
              borderRadius: 6,
              border: "none",
              background: "#2563EB",
              color: "#FFFFFF",
              fontWeight: 600,
              cursor: "pointer",
            }}
          >
            Save Lead
          </button>
        </form>
      )}
    </main>
  );
}
