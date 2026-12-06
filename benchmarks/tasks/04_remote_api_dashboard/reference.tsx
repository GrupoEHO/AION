import React, { useEffect, useState } from "react";

interface MetricsResponse {
  active_users: number;
  revenue: number;
}

export default function RemoteApiDashboard() {
  const [token, setToken] = useState("");
  const [region, setRegion] = useState<string>(() => {
    try {
      return localStorage.getItem("aion_bench_region") || "mx";
    } catch {
      return "mx";
    }
  });
  const [activeUsers, setActiveUsers] = useState(0);
  const [revenue, setRevenue] = useState(0);
  const [status, setStatus] = useState("");

  useEffect(() => {
    try {
      localStorage.setItem("aion_bench_region", region);
    } catch {
      // ignore storage errors
    }
  }, [region]);

  const hasToken = token.length > 0;

  const handleSync = async () => {
    if (!hasToken) return;
    setStatus("Consultando...");
    try {
      const resp = await fetch("https://api.example.com/v1/metrics", {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${token}`,
        },
        body: JSON.stringify({ region }),
      });
      if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
      const data = (await resp.json()) as MetricsResponse;
      setActiveUsers(data.active_users);
      setRevenue(data.revenue);
      setStatus("");
    } catch {
      setStatus("Error al sincronizar");
    }
  };

  return (
    <div style={{ padding: 16, background: "#F8FAFC", minHeight: "100vh" }}>
      <h1>Cloud Dashboard</h1>
      <div style={{ display: "flex", flexDirection: "column", gap: 10, padding: 12, background: "#FFFFFF", borderRadius: 10 }}>
        <input
          data-testid="inp-tok"
          type="password"
          placeholder="Bearer token..."
          value={token}
          onChange={(e) => setToken(e.target.value)}
        />
        <select
          data-testid="sel-reg"
          value={region}
          onChange={(e) => setRegion(e.target.value)}
        >
          <option value="mx">Mexico</option>
          <option value="us">United States</option>
          <option value="eu">Europe</option>
        </select>
        <button data-testid="btn-sync" onClick={handleSync} disabled={!hasToken}>
          Sincronizar
        </button>
        {status && <div data-testid="status">{status}</div>}
      </div>
      <div style={{ display: "flex", justifyContent: "space-between", padding: 12, background: "#FFFFFF", borderRadius: 10, marginTop: 12 }}>
        <span data-testid="kpi-u">Activos: {activeUsers}</span>
        <span data-testid="kpi-r">Ingresos: ${revenue.toFixed(2)}</span>
      </div>
    </div>
  );
}
