import { useEffect, useState } from "react";

type Region = "mx" | "us" | "eu";

interface MetricsResponse {
  active_users: number;
  revenue: number;
}

const REGION_STORAGE_KEY = "aion_dashboard_region";
const API_URL = "https://api.example.com/v1/metrics";

function loadRegion(): Region {
  try {
    const saved = localStorage.getItem(REGION_STORAGE_KEY);
    if (saved === "mx" || saved === "us" || saved === "eu") {
      return saved;
    }
  } catch {
    // Ignore storage errors
  }
  return "mx";
}

export default function RemoteApiDashboard() {
  // Sensitive token kept strictly in memory; never persisted to localStorage
  const [token, setToken] = useState<string>("");
  const [region, setRegion] = useState<Region>(() => loadRegion());
  const [activeUsers, setActiveUsers] = useState<number>(0);
  const [revenue, setRevenue] = useState<number>(0);
  const [loading, setLoading] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    try {
      localStorage.setItem(REGION_STORAGE_KEY, region);
    } catch {
      // Ignore storage errors
    }
  }, [region]);

  const handleSync = async () => {
    if (!token.trim()) {
      setError("Bearer token is required.");
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const response = await fetch(API_URL, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${token}`,
        },
        body: JSON.stringify({ region }),
      });
      if (!response.ok) {
        throw new Error(`Request failed with status ${response.status}`);
      }
      const data = (await response.json()) as Partial<MetricsResponse>;
      if (
        typeof data.active_users !== "number" ||
        typeof data.revenue !== "number"
      ) {
        throw new Error("Invalid metrics payload");
      }
      setActiveUsers(data.active_users);
      setRevenue(data.revenue);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to load metrics");
    } finally {
      setLoading(false);
    }
  };

  return (
    <main
      style={{
        boxSizing: "border-box",
        width: "100%",
        maxWidth: 720,
        margin: "0 auto",
        padding: 16,
        fontFamily: "system-ui, -apple-system, sans-serif",
        color: "#0F172A",
      }}
    >
      <h1 style={{ margin: "0 0 16px", fontSize: 22, fontWeight: 700 }}>
        Cloud Metrics Dashboard
      </h1>

      <div
        style={{
          display: "flex",
          flexWrap: "wrap",
          gap: 10,
          marginBottom: 16,
        }}
      >
        <input
          data-testid="inp-tok"
          type="password"
          autoComplete="off"
          placeholder="Bearer token"
          value={token}
          onChange={(e) => setToken(e.target.value)}
          style={{
            flex: "1 1 200px",
            minWidth: 0,
            padding: "8px 10px",
            borderRadius: 6,
            border: "1px solid #CBD5E1",
            boxSizing: "border-box",
          }}
        />
        <select
          data-testid="sel-reg"
          value={region}
          onChange={(e) => setRegion(e.target.value as Region)}
          style={{
            flex: "0 1 110px",
            minWidth: 0,
            padding: "8px 10px",
            borderRadius: 6,
            border: "1px solid #CBD5E1",
            boxSizing: "border-box",
          }}
        >
          <option value="mx">mx</option>
          <option value="us">us</option>
          <option value="eu">eu</option>
        </select>
        <button
          data-testid="btn-sync"
          type="button"
          disabled={loading || token.trim().length === 0}
          onClick={() => {
            void handleSync();
          }}
          style={{
            padding: "8px 16px",
            borderRadius: 6,
            border: "none",
            background: "#2563EB",
            color: "#FFFFFF",
            fontWeight: 600,
            cursor: loading || token.trim().length === 0 ? "not-allowed" : "pointer",
            opacity: loading || token.trim().length === 0 ? 0.6 : 1,
          }}
        >
          {loading ? "Loading..." : "Refresh"}
        </button>
      </div>

      {error && (
        <div
          data-testid="err-msg"
          role="alert"
          style={{
            marginBottom: 16,
            padding: 12,
            borderRadius: 8,
            background: "#FEF2F2",
            border: "1px solid #FCA5A5",
            color: "#B91C1C",
          }}
        >
          {error}
        </div>
      )}

      <section
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(160px, 1fr))",
          gap: 12,
        }}
      >
        <div
          style={{
            padding: 14,
            borderRadius: 10,
            background: "#F1F5F9",
            border: "1px solid #E2E8F0",
          }}
        >
          <div style={{ fontSize: 12, color: "#475569" }}>Active Users</div>
          <div
            data-testid="metric-users"
            style={{ fontSize: 22, fontWeight: 700, marginTop: 4 }}
          >
            {activeUsers}
          </div>
        </div>
        <div
          style={{
            padding: 14,
            borderRadius: 10,
            background: "#ECFDF5",
            border: "1px solid #A7F3D0",
          }}
        >
          <div style={{ fontSize: 12, color: "#047857" }}>Revenue</div>
          <div
            data-testid="metric-revenue"
            style={{ fontSize: 22, fontWeight: 700, marginTop: 4 }}
          >
            ${revenue.toFixed(2)}
          </div>
        </div>
      </section>
    </main>
  );
}
