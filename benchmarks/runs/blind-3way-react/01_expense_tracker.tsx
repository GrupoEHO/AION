import { useEffect, useMemo, useState, type FormEvent } from "react";

type ExpenseCategory = "food" | "transport" | "other";

interface Expense {
  id: string;
  title: string;
  category: ExpenseCategory;
  amount: number;
}

const STORAGE_KEY = "aion_expense_tracker_items";

function loadExpenses(): Expense[] {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((item): item is Expense => {
      if (typeof item !== "object" || item === null) return false;
      const rec = item as Record<string, unknown>;
      return (
        typeof rec.id === "string" &&
        typeof rec.title === "string" &&
        (rec.category === "food" ||
          rec.category === "transport" ||
          rec.category === "other") &&
        typeof rec.amount === "number" &&
        Number.isFinite(rec.amount)
      );
    });
  } catch {
    return [];
  }
}

function formatCurrency(value: number): string {
  return `$${value.toFixed(2)}`;
}

export default function ExpenseTracker() {
  const [expenses, setExpenses] = useState<Expense[]>(() => loadExpenses());
  const [title, setTitle] = useState<string>("");
  const [amount, setAmount] = useState<string>("");
  const [category, setCategory] = useState<ExpenseCategory>("food");

  useEffect(() => {
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(expenses));
    } catch {
      // Ignore storage quota errors
    }
  }, [expenses]);

  const total = useMemo(
    () => expenses.reduce((sum, item) => sum + item.amount, 0),
    [expenses]
  );

  const foodTotal = useMemo(
    () =>
      expenses
        .filter((item) => item.category === "food")
        .reduce((sum, item) => sum + item.amount, 0),
    [expenses]
  );

  const handleAdd = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const trimmed = title.trim();
    const parsedAmount = Number.parseFloat(amount);
    if (!trimmed || !Number.isFinite(parsedAmount) || parsedAmount <= 0) {
      return;
    }
    const next: Expense = {
      id: `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
      title: trimmed,
      category,
      amount: parsedAmount,
    };
    setExpenses((prev) => [...prev, next]);
    setTitle("");
    setAmount("");
    setCategory("food");
  };

  const handleDelete = (id: string) => {
    setExpenses((prev) => prev.filter((item) => item.id !== id));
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
      <header style={{ marginBottom: 16 }}>
        <h1
          data-testid="hdr"
          style={{ margin: 0, fontSize: 22, fontWeight: 700 }}
        >
          Expense Tracker ({expenses.length})
        </h1>
      </header>

      <section
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(150px, 1fr))",
          gap: 12,
          marginBottom: 20,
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
          <div style={{ fontSize: 12, color: "#475569" }}>Total Expenses</div>
          <div
            data-testid="total"
            style={{ fontSize: 20, fontWeight: 700, marginTop: 4 }}
          >
            {formatCurrency(total)}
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
          <div style={{ fontSize: 12, color: "#047857" }}>Food Subtotal</div>
          <div
            data-testid="food-total"
            style={{ fontSize: 20, fontWeight: 700, marginTop: 4 }}
          >
            {formatCurrency(foodTotal)}
          </div>
        </div>
      </section>

      <form
        onSubmit={handleAdd}
        style={{
          display: "flex",
          flexWrap: "wrap",
          gap: 10,
          marginBottom: 20,
        }}
      >
        <input
          data-testid="inp-title"
          type="text"
          placeholder="Expense title"
          value={title}
          onChange={(e) => setTitle(e.target.value)}
          style={{
            flex: "1 1 160px",
            minWidth: 0,
            padding: "8px 10px",
            borderRadius: 6,
            border: "1px solid #CBD5E1",
            boxSizing: "border-box",
          }}
        />
        <input
          data-testid="inp-amount"
          type="number"
          step="0.01"
          min="0"
          placeholder="Amount"
          value={amount}
          onChange={(e) => setAmount(e.target.value)}
          style={{
            flex: "1 1 100px",
            minWidth: 0,
            padding: "8px 10px",
            borderRadius: 6,
            border: "1px solid #CBD5E1",
            boxSizing: "border-box",
          }}
        />
        <select
          data-testid="sel-cat"
          value={category}
          onChange={(e) => setCategory(e.target.value as ExpenseCategory)}
          style={{
            flex: "1 1 110px",
            minWidth: 0,
            padding: "8px 10px",
            borderRadius: 6,
            border: "1px solid #CBD5E1",
            boxSizing: "border-box",
          }}
        >
          <option value="food">food</option>
          <option value="transport">transport</option>
          <option value="other">other</option>
        </select>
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
        {expenses.map((item) => (
          <li
            key={item.id}
            data-testid="expense-row"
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
            <div style={{ minWidth: 0, flex: 1 }}>
              <div
                style={{
                  fontWeight: 600,
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                  whiteSpace: "nowrap",
                }}
              >
                {item.title}
              </div>
              <div style={{ fontSize: 12, color: "#64748B" }}>
                {item.category}
              </div>
            </div>
            <div style={{ fontWeight: 700, whiteSpace: "nowrap" }}>
              {formatCurrency(item.amount)}
            </div>
            <button
              type="button"
              onClick={() => handleDelete(item.id)}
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
