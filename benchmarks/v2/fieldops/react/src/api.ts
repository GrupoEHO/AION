import type { WorkOrder } from "./types";

export const API_BASE_URL = "https://api.fieldops.example.com";

export async function fetchOrders(token: string): Promise<WorkOrder[]> {
  const headers: Record<string, string> = {
    Accept: "application/json",
  };
  if (token.trim()) {
    headers.Authorization = `Bearer ${token.trim()}`;
  }
  const res = await fetch(`${API_BASE_URL}/v1/orders`, {
    method: "GET",
    headers,
  });
  if (!res.ok) {
    throw new Error(`HTTP ${res.status}`);
  }
  const data = (await res.json()) as WorkOrder[];
  return Array.isArray(data) ? data : [];
}
