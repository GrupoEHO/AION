import {
  INITIAL_ORDERS,
  INITIAL_TECHNICIANS,
  type Technician,
  type WorkOrder,
} from "./types";

const ORDERS_KEY = "fieldops.orders.v1";
const TECHNICIANS_KEY = "fieldops.technicians.v1";
const DARK_KEY = "fieldops.dark.v1";

export function loadOrders(): WorkOrder[] {
  try {
    const raw = localStorage.getItem(ORDERS_KEY);
    if (!raw) return INITIAL_ORDERS;
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? (parsed as WorkOrder[]) : INITIAL_ORDERS;
  } catch {
    return INITIAL_ORDERS;
  }
}

export function saveOrders(orders: WorkOrder[]): void {
  localStorage.setItem(ORDERS_KEY, JSON.stringify(orders));
}

export function loadTechnicians(): Technician[] {
  try {
    const raw = localStorage.getItem(TECHNICIANS_KEY);
    if (!raw) return INITIAL_TECHNICIANS;
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? (parsed as Technician[]) : INITIAL_TECHNICIANS;
  } catch {
    return INITIAL_TECHNICIANS;
  }
}

export function saveTechnicians(technicians: Technician[]): void {
  localStorage.setItem(TECHNICIANS_KEY, JSON.stringify(technicians));
}

export function loadDarkMode(): boolean {
  return localStorage.getItem(DARK_KEY) === "true";
}

export function saveDarkMode(dark: boolean): void {
  localStorage.setItem(DARK_KEY, String(dark));
}

export function clearStoredOrders(): void {
  saveOrders([]);
}
