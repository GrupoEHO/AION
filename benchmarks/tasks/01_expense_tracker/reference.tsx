import React, { useEffect, useMemo, useState } from "react";

interface Expense {
  id: string;
  title: string;
  category: "food" | "transport" | "other";
  amount: number;
}

const STORAGE_KEY = "aion_bench_expenses";

export default function ExpenseTracker() {
  const [expenses, setExpenses] = useState<Expense[]>(() => {
    try {
      const raw = localStorage.getItem(STORAGE_KEY);
      return raw ? (JSON.parse(raw) as Expense[]) : [];
    } catch {
      return [];
    }
  });
  const [title, setTitle] = useState("");
  const [amount, setAmount] = useState("");
  const [category, setCategory] = useState<Expense["category"]>("food");

  useEffect(() => {
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(expenses));
    } catch {
      // ignore storage errors
    }
  }, [expenses]);

  const total = useMemo(
    () => expenses.reduce((sum, e) => sum + e.amount, 0),
    [expenses]
  );
  const foodTotal = useMemo(
    () =>
      expenses
        .filter((e) => e.category === "food")
        .reduce((sum, e) => sum + e.amount, 0),
    [expenses]
  );

  const handleAdd = () => {
    const parsed = parseFloat(amount);
    if (!Number.isFinite(parsed) || parsed <= 0) return;
    setExpenses((prev) => [
      ...prev,
      { id: `${Date.now()}-${prev.length}`, title, category, amount: parsed },
    ]);
    setTitle("");
    setAmount("");
  };

  const handleRemove = (index: number) => {
    setExpenses((prev) => prev.filter((_, idx) => idx !== index));
  };

  return (
    <div style={{ padding: 16, background: "#F8FAFC", minHeight: "100vh" }}>
      <h1 data-testid="hdr">Gastos ({expenses.length})</h1>
      <div style={{ display: "flex", justifyContent: "space-between", padding: 12, background: "#FFFFFF", borderRadius: 10 }}>
        <span data-testid="total">Total: ${total.toFixed(2)}</span>
        <span data-testid="food-total">Comida: ${foodTotal.toFixed(2)}</span>
      </div>
      <div style={{ display: "flex", flexDirection: "column", gap: 8, padding: 12, background: "#FFFFFF", borderRadius: 10, marginTop: 12 }}>
        <input
          data-testid="inp-title"
          placeholder="Concepto..."
          value={title}
          onChange={(e) => setTitle(e.target.value)}
        />
        <input
          data-testid="inp-amount"
          type="number"
          placeholder="Monto..."
          value={amount}
          onChange={(e) => setAmount(e.target.value)}
        />
        <select
          data-testid="sel-cat"
          value={category}
          onChange={(e) => setCategory(e.target.value as Expense["category"])}
        >
          <option value="food">Comida</option>
          <option value="transport">Transporte</option>
          <option value="other">Otros</option>
        </select>
        <button data-testid="btn-add" onClick={handleAdd}>
          Agregar gasto
        </button>
      </div>
      <ul style={{ listStyle: "none", padding: 0, marginTop: 12 }}>
        {expenses.map((item, idx) => (
          <li key={item.id} style={{ display: "flex", justifyContent: "space-between", padding: 10, background: "#FFFFFF", borderRadius: 8, marginBottom: 8 }}>
            <span>{item.title} ({item.category}) - ${item.amount}</span>
            <button data-testid={`btn-del-${idx}`} onClick={() => handleRemove(idx)}>
              Borrar
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
