export type OrderStatus = "Open" | "InProgress" | "Done";

export type Screen = "orders" | "detail" | "new" | "technicians" | "settings";

export type SortField = "scheduled_at" | "amount";

export interface WorkOrder {
  id: string;
  title: string;
  customer: string;
  status: OrderStatus;
  technician_id: string;
  scheduled_at: string;
  amount: number;
}

export interface Technician {
  id: string;
  name: string;
  active: boolean;
}

export interface FieldOpsState {
  orders: WorkOrder[];
  technicians: Technician[];
  dark: boolean;
}

export const INITIAL_TECHNICIANS: Technician[] = [
  { id: "t1", name: "Ana Morales", active: true },
  { id: "t2", name: "Carlos Ruiz", active: true },
  { id: "t3", name: "Elena Vega", active: false },
  { id: "t4", name: "Mateo Silva", active: true },
];

export const INITIAL_ORDERS: WorkOrder[] = [
  {
    id: "o1",
    title: "HVAC Calibration",
    customer: "North Hospital",
    status: "Open",
    technician_id: "t1",
    scheduled_at: "2026-12-29",
    amount: 450.0,
  },
  {
    id: "o2",
    title: "Pump Seal Replacement",
    customer: "River Plant",
    status: "InProgress",
    technician_id: "t2",
    scheduled_at: "2026-12-30",
    amount: 820.5,
  },
  {
    id: "o3",
    title: "Panel Breaker Swap",
    customer: "Metro Plaza",
    status: "Done",
    technician_id: "t1",
    scheduled_at: "2026-12-28",
    amount: 310.0,
  },
  {
    id: "o4",
    title: "Chiller Inspection",
    customer: "Civic Arena",
    status: "Done",
    technician_id: "t4",
    scheduled_at: "2027-01-04",
    amount: 640.0,
  },
  {
    id: "o5",
    title: "Generator Load Test",
    customer: "Port Authority",
    status: "Open",
    technician_id: "t2",
    scheduled_at: "2027-01-05",
    amount: 1200.0,
  },
  {
    id: "o6",
    title: "Sensor Rewire",
    customer: "Oak Clinic",
    status: "Done",
    technician_id: "t3",
    scheduled_at: "2026-12-22",
    amount: 195.0,
  },
];
