import React, { useEffect, useMemo, useState } from "react";
import { API_BASE_URL, fetchOrders } from "./api";
import { formatMoney, isInCurrentWeek } from "./dateUtils";
import {
  clearStoredOrders,
  loadDarkMode,
  loadOrders,
  loadTechnicians,
  saveDarkMode,
  saveOrders,
  saveTechnicians,
} from "./storage";
import type { OrderStatus, Screen, SortField, Technician, WorkOrder } from "./types";

export default function FieldOps() {
  const [orders, setOrders] = useState<WorkOrder[]>(() => loadOrders());
  const [technicians] = useState<Technician[]>(() => loadTechnicians());
  const [dark, setDark] = useState<boolean>(() => loadDarkMode());
  // Sensitive token: memory only, never persisted to localStorage.
  const [token, setToken] = useState<string>("");

  const [screen, setScreen] = useState<Screen>("orders");
  const [selectedId, setSelectedId] = useState<string>("o1");

  const [query, setQuery] = useState<string>("");
  const [statusFilter, setStatusFilter] = useState<"All" | OrderStatus>("All");
  const [sortBy, setSortBy] = useState<SortField>("scheduled_at");

  const [syncLoading, setSyncLoading] = useState<boolean>(false);
  const [syncError, setSyncError] = useState<string>("");
  const [settingsMsg, setSettingsMsg] = useState<string>("");

  // New order draft
  const [formTitle, setFormTitle] = useState<string>("");
  const [formCustomer, setFormCustomer] = useState<string>("");
  const [formStatus, setFormStatus] = useState<OrderStatus>("Open");
  const [formTechId, setFormTechId] = useState<string>("t1");
  const [formDate, setFormDate] = useState<string>("2026-12-30");
  const [formAmount, setFormAmount] = useState<string>("");
  const [formError, setFormError] = useState<string>("");

  useEffect(() => {
    saveOrders(orders);
  }, [orders]);

  useEffect(() => {
    saveTechnicians(technicians);
  }, [technicians]);

  useEffect(() => {
    saveDarkMode(dark);
  }, [dark]);

  const activeTechnicians = useMemo(
    () => technicians.filter((t) => t.active),
    [technicians]
  );

  const techNameById = useMemo(() => {
    const map = new Map<string, string>();
    for (const t of technicians) {
      map.set(t.id, t.name);
    }
    return map;
  }, [technicians]);

  const totalOrders = orders.length;
  const openOrders = useMemo(
    () => orders.filter((o) => o.status === "Open").length,
    [orders]
  );
  const doneThisWeek = useMemo(
    () =>
      orders.filter(
        (o) => o.status === "Done" && isInCurrentWeek(o.scheduled_at)
      ).length,
    [orders]
  );
  const totalAmount = useMemo(
    () => orders.reduce((acc, o) => acc + o.amount, 0),
    [orders]
  );

  const visibleOrders = useMemo(() => {
    const q = query.trim().toLowerCase();
    const filtered = orders.filter((o) => {
      if (statusFilter !== "All" && o.status !== statusFilter) return false;
      if (!q) return true;
      return (
        o.title.toLowerCase().includes(q) ||
        o.customer.toLowerCase().includes(q)
      );
    });
    return [...filtered].sort((a, b) => {
      if (sortBy === "amount") return b.amount - a.amount;
      return a.scheduled_at.localeCompare(b.scheduled_at);
    });
  }, [orders, query, statusFilter, sortBy]);

  const selectedOrder = useMemo(
    () => orders.find((o) => o.id === selectedId) ?? orders[0] ?? null,
    [orders, selectedId]
  );

  async function handleSync() {
    setSyncLoading(true);
    setSyncError("");
    try {
      const next = await fetchOrders(token);
      setOrders(next);
    } catch {
      setSyncError("Could not load orders from server");
    } finally {
      setSyncLoading(false);
    }
  }

  function handleOpenDetail(id: string) {
    setSelectedId(id);
    setScreen("detail");
  }

  function handleSaveOrder(e: React.FormEvent) {
    e.preventDefault();
    const cleanTitle = formTitle.trim();
    const cleanCustomer = formCustomer.trim();
    const parsedAmount = Number(formAmount);

    if (cleanTitle.length < 2) {
      setFormError("Title must be at least 2 characters");
      return;
    }
    if (!Number.isFinite(parsedAmount) || parsedAmount <= 0) {
      setFormError("Amount must be greater than 0");
      return;
    }

    const nextOrder: WorkOrder = {
      id: `o-${Date.now()}`,
      title: cleanTitle,
      customer: cleanCustomer || "General",
      status: formStatus,
      technician_id: formTechId,
      scheduled_at: formDate || "2026-12-30",
      amount: parsedAmount,
    };

    setOrders((prev) => [...prev, nextOrder]);
    setFormTitle("");
    setFormCustomer("");
    setFormStatus("Open");
    setFormAmount("");
    setFormError("");
    setScreen("orders");
  }

  function handleResetOrders() {
    clearStoredOrders();
    setOrders([]);
    setSettingsMsg("Local orders cleared");
  }

  const theme = {
    bg: dark ? "#0F172A" : "#F8FAFC",
    surface: dark ? "#1E293B" : "#FFFFFF",
    navBg: dark ? "#020617" : "#0F172A",
    primary: dark ? "#60A5FA" : "#2563EB",
    text: dark ? "#F8FAFC" : "#0F172A",
    muted: dark ? "#94A3B8" : "#64748B",
    border: dark ? "#334155" : "#E2E8F0",
    danger: dark ? "#F87171" : "#DC2626",
    success: dark ? "#4ADE80" : "#16A34A",
    warning: dark ? "#FBBF24" : "#D97706",
  };

  return (
    <div
      style={{
        minHeight: "100vh",
        background: theme.bg,
        color: theme.text,
        fontFamily: "system-ui, -apple-system, sans-serif",
      }}
    >
      <nav
        style={{
          display: "flex",
          flexWrap: "wrap",
          gap: 8,
          padding: "10px 12px",
          background: theme.navBg,
        }}
      >
        <button
          data-testid="nav_orders"
          onClick={() => setScreen("orders")}
          style={{
            padding: "8px 14px",
            borderRadius: 6,
            border: "none",
            background: screen === "orders" ? theme.primary : "#334155",
            color: "#FFFFFF",
            fontWeight: 600,
          }}
        >
          Orders
        </button>
        <button
          data-testid="nav_new"
          onClick={() => setScreen("new")}
          style={{
            padding: "8px 14px",
            borderRadius: 6,
            border: "none",
            background: screen === "new" ? theme.primary : "#334155",
            color: "#FFFFFF",
            fontWeight: 600,
          }}
        >
          New
        </button>
        <button
          data-testid="nav_techs"
          onClick={() => setScreen("technicians")}
          style={{
            padding: "8px 14px",
            borderRadius: 6,
            border: "none",
            background: screen === "technicians" ? theme.primary : "#334155",
            color: "#FFFFFF",
            fontWeight: 600,
          }}
        >
          Technicians
        </button>
        <button
          data-testid="nav_settings"
          onClick={() => setScreen("settings")}
          style={{
            padding: "8px 14px",
            borderRadius: 6,
            border: "none",
            background: screen === "settings" ? theme.primary : "#334155",
            color: "#FFFFFF",
            fontWeight: 600,
          }}
        >
          Settings
        </button>
      </nav>

      <main style={{ maxWidth: 960, margin: "0 auto", padding: 16 }}>
        {screen === "orders" && (
          <section style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <header style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
              <h1 style={{ margin: 0, fontSize: 20 }}>Work Orders</h1>
              <span style={{ color: theme.muted, fontSize: 12 }}>
                Showing {visibleOrders.length}
              </span>
            </header>

            <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
              <KpiCard testId="kpi_total" label="Total Orders" value={String(totalOrders)} color={theme.text} theme={theme} />
              <KpiCard testId="kpi_open" label="Open" value={String(openOrders)} color={theme.warning} theme={theme} />
              <KpiCard testId="kpi_done_week" label="Done this week" value={String(doneThisWeek)} color={theme.success} theme={theme} />
              <KpiCard testId="kpi_amount" label="Total Value" value={formatMoney(totalAmount)} color={theme.primary} theme={theme} />
            </div>

            <div
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 8,
                padding: 12,
                background: theme.surface,
                border: `1px solid ${theme.border}`,
                borderRadius: 10,
              }}
            >
              <input
                data-testid="search_input"
                type="text"
                placeholder="Search orders..."
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                style={{
                  padding: 8,
                  borderRadius: 8,
                  border: `1px solid ${theme.border}`,
                  background: theme.bg,
                  color: theme.text,
                }}
              />
              <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
                <select
                  data-testid="status_filter"
                  value={statusFilter}
                  onChange={(e) => setStatusFilter(e.target.value as "All" | OrderStatus)}
                  style={{
                    padding: 8,
                    borderRadius: 8,
                    border: `1px solid ${theme.border}`,
                    background: theme.bg,
                    color: theme.text,
                  }}
                >
                  <option value="All">All</option>
                  <option value="Open">Open</option>
                  <option value="InProgress">In Progress</option>
                  <option value="Done">Done</option>
                </select>
                <select
                  data-testid="sort_select"
                  value={sortBy}
                  onChange={(e) => setSortBy(e.target.value as SortField)}
                  style={{
                    padding: 8,
                    borderRadius: 8,
                    border: `1px solid ${theme.border}`,
                    background: theme.bg,
                    color: theme.text,
                  }}
                >
                  <option value="scheduled_at">Scheduled</option>
                  <option value="amount">Amount</option>
                </select>
              </div>
            </div>

            <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
              <button
                data-testid="sync_button"
                onClick={handleSync}
                style={{
                  padding: "8px 14px",
                  borderRadius: 8,
                  border: "none",
                  background: theme.primary,
                  color: "#FFFFFF",
                  fontWeight: 600,
                }}
              >
                Sync Orders
              </button>
              {syncLoading && (
                <span data-testid="sync_loading" style={{ color: theme.primary, fontSize: 12 }}>
                  Loading...
                </span>
              )}
              {syncError && (
                <span data-testid="sync_error" style={{ color: theme.danger, fontSize: 12 }}>
                  {syncError}
                </span>
              )}
            </div>

            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              {visibleOrders.map((order) => (
                <article
                  key={order.id}
                  data-testid="order_row"
                  style={{
                    display: "flex",
                    flexDirection: "column",
                    gap: 6,
                    padding: 12,
                    background: theme.surface,
                    border: `1px solid ${theme.border}`,
                    borderRadius: 10,
                  }}
                >
                  <div>
                    <div style={{ fontWeight: 700, fontSize: 14 }}>{order.title}</div>
                    <div style={{ color: theme.muted, fontSize: 12 }}>
                      {order.customer} · {order.status} · {order.scheduled_at}
                    </div>
                  </div>
                  <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                    <span style={{ color: theme.primary, fontWeight: 700, fontSize: 13 }}>
                      {formatMoney(order.amount)}
                    </span>
                    <button
                      data-testid="order_open_btn"
                      onClick={() => handleOpenDetail(order.id)}
                      style={{
                        padding: "6px 12px",
                        borderRadius: 6,
                        border: `1px solid ${theme.border}`,
                        background: theme.bg,
                        color: theme.text,
                        fontWeight: 600,
                        fontSize: 12,
                      }}
                    >
                      Open
                    </button>
                  </div>
                </article>
              ))}
            </div>
          </section>
        )}

        {screen === "detail" && selectedOrder && (
          <section
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 10,
              padding: 16,
              background: theme.surface,
              border: `1px solid ${theme.border}`,
              borderRadius: 12,
            }}
          >
            <h2 data-testid="detail_title" style={{ margin: 0 }}>
              {selectedOrder.title}
            </h2>
            <div data-testid="detail_customer" style={{ color: theme.muted }}>
              Customer: {selectedOrder.customer}
            </div>
            <div data-testid="detail_status" style={{ color: theme.primary, fontWeight: 600 }}>
              Status: {selectedOrder.status}
            </div>
            <div data-testid="detail_tech">
              Technician: {techNameById.get(selectedOrder.technician_id) ?? "Unassigned"}
            </div>
            <div data-testid="detail_date">Scheduled: {selectedOrder.scheduled_at}</div>
            <div data-testid="detail_amount" style={{ color: theme.success, fontWeight: 700 }}>
              Amount: {formatMoney(selectedOrder.amount)}
            </div>
            <div>
              <button
                data-testid="detail_back_btn"
                onClick={() => setScreen("orders")}
                style={{
                  padding: "8px 14px",
                  borderRadius: 8,
                  border: `1px solid ${theme.border}`,
                  background: theme.bg,
                  color: theme.text,
                  fontWeight: 600,
                }}
              >
                Back
              </button>
            </div>
          </section>
        )}

        {screen === "new" && (
          <form
            onSubmit={handleSaveOrder}
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 10,
              padding: 16,
              background: theme.surface,
              border: `1px solid ${theme.border}`,
              borderRadius: 12,
            }}
          >
            <h2 style={{ margin: 0 }}>New Work Order</h2>
            <input
              data-testid="form_title"
              type="text"
              placeholder="Order title"
              value={formTitle}
              onChange={(e) => setFormTitle(e.target.value)}
            />
            <input
              data-testid="form_customer"
              type="text"
              placeholder="Customer"
              value={formCustomer}
              onChange={(e) => setFormCustomer(e.target.value)}
            />
            <select
              data-testid="form_status"
              value={formStatus}
              onChange={(e) => setFormStatus(e.target.value as OrderStatus)}
            >
              <option value="Open">Open</option>
              <option value="InProgress">In Progress</option>
              <option value="Done">Done</option>
            </select>
            <select
              data-testid="form_tech"
              value={formTechId}
              onChange={(e) => setFormTechId(e.target.value)}
            >
              {activeTechnicians.map((t) => (
                <option key={t.id} value={t.id}>
                  {t.name}
                </option>
              ))}
            </select>
            <input
              data-testid="form_date"
              type="text"
              placeholder="YYYY-MM-DD"
              value={formDate}
              onChange={(e) => setFormDate(e.target.value)}
            />
            <input
              data-testid="form_amount"
              type="number"
              step="0.01"
              placeholder="Amount"
              value={formAmount}
              onChange={(e) => setFormAmount(e.target.value)}
            />
            {formError && (
              <div data-testid="form_error" style={{ color: theme.danger, fontSize: 12 }}>
                {formError}
              </div>
            )}
            <div style={{ display: "flex", gap: 8 }}>
              <button
                data-testid="form_save_btn"
                type="submit"
                style={{
                  padding: "8px 14px",
                  borderRadius: 8,
                  border: "none",
                  background: theme.primary,
                  color: "#FFFFFF",
                  fontWeight: 600,
                }}
              >
                Save Order
              </button>
              <button
                data-testid="form_cancel_btn"
                type="button"
                onClick={() => setScreen("orders")}
                style={{
                  padding: "8px 14px",
                  borderRadius: 8,
                  border: `1px solid ${theme.border}`,
                  background: theme.bg,
                  color: theme.text,
                  fontWeight: 600,
                }}
              >
                Cancel
              </button>
            </div>
          </form>
        )}

        {screen === "technicians" && (
          <section style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <h2 style={{ margin: 0 }}>Technicians ({technicians.length})</h2>
            {technicians.map((tech) => (
              <div
                key={tech.id}
                data-testid="tech_row"
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  padding: 12,
                  background: theme.surface,
                  border: `1px solid ${theme.border}`,
                  borderRadius: 10,
                }}
              >
                <span data-testid="tech_name" style={{ fontWeight: 600 }}>
                  {tech.name}
                </span>
                <span data-testid="tech_status" style={{ color: theme.muted, fontSize: 12 }}>
                  Active: {String(tech.active)}
                </span>
              </div>
            ))}
          </section>
        )}

        {screen === "settings" && (
          <section
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 12,
              padding: 16,
              background: theme.surface,
              border: `1px solid ${theme.border}`,
              borderRadius: 12,
            }}
          >
            <h2 style={{ margin: 0 }}>Settings</h2>
            <label style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
              <span>Dark mode</span>
              <input
                data-testid="settings_dark_sw"
                type="checkbox"
                checked={dark}
                onChange={(e) => setDark(e.target.checked)}
              />
            </label>
            <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span style={{ color: theme.muted, fontSize: 12 }}>
                API Access Token (memory only)
              </span>
              <input
                data-testid="settings_token_input"
                type="password"
                placeholder="Bearer token"
                value={token}
                onChange={(e) => setToken(e.target.value)}
              />
            </label>
            <div style={{ color: theme.muted, fontSize: 12 }}>
              Server: {API_BASE_URL}
            </div>
            <div>
              <button
                data-testid="settings_reset_btn"
                onClick={handleResetOrders}
                style={{
                  padding: "8px 14px",
                  borderRadius: 8,
                  border: "none",
                  background: theme.danger,
                  color: "#FFFFFF",
                  fontWeight: 600,
                }}
              >
                Clear Orders
              </button>
            </div>
            <div data-testid="settings_saved_label" style={{ color: theme.success, fontSize: 12 }}>
              {settingsMsg}
            </div>
          </section>
        )}
      </main>
    </div>
  );
}

function KpiCard({
  testId,
  label,
  value,
  color,
  theme,
}: {
  testId: string;
  label: string;
  value: string;
  color: string;
  theme: { surface: string; border: string; muted: string };
}) {
  return (
    <div
      style={{
        minWidth: 150,
        flex: "1 1 150px",
        padding: 10,
        background: theme.surface,
        border: `1px solid ${theme.border}`,
        borderRadius: 10,
      }}
    >
      <div style={{ color: theme.muted, fontSize: 11, fontWeight: 600 }}>{label}</div>
      <div data-testid={testId} style={{ color, fontSize: 18, fontWeight: 700 }}>
        {value}
      </div>
    </div>
  );
}
