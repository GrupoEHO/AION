enum OrderStatus { open, inProgress, done }

extension OrderStatusLabel on OrderStatus {
  String get wireName {
    switch (this) {
      case OrderStatus.open:
        return 'Open';
      case OrderStatus.inProgress:
        return 'InProgress';
      case OrderStatus.done:
        return 'Done';
    }
  }
}

class WorkOrder {
  const WorkOrder({
    required this.id,
    required this.title,
    required this.customer,
    required this.status,
    required this.technicianId,
    required this.scheduledAt,
    required this.amount,
  });

  final String id;
  final String title;
  final String customer;
  final OrderStatus status;
  final String technicianId;
  final String scheduledAt;
  final double amount;
}

class Technician {
  const Technician({
    required this.id,
    required this.name,
    required this.active,
  });

  final String id;
  final String name;
  final bool active;
}

const List<Technician> kInitialTechnicians = [
  Technician(id: 't1', name: 'Ana Morales', active: true),
  Technician(id: 't2', name: 'Carlos Ruiz', active: true),
  Technician(id: 't3', name: 'Elena Vega', active: false),
  Technician(id: 't4', name: 'Mateo Silva', active: true),
];

const List<WorkOrder> kInitialOrders = [
  WorkOrder(
    id: 'o1',
    title: 'HVAC Calibration',
    customer: 'North Hospital',
    status: OrderStatus.open,
    technicianId: 't1',
    scheduledAt: '2026-12-29',
    amount: 450.0,
  ),
  WorkOrder(
    id: 'o2',
    title: 'Pump Seal Replacement',
    customer: 'River Plant',
    status: OrderStatus.inProgress,
    technicianId: 't2',
    scheduledAt: '2026-12-30',
    amount: 820.5,
  ),
  WorkOrder(
    id: 'o3',
    title: 'Panel Breaker Swap',
    customer: 'Metro Plaza',
    status: OrderStatus.done,
    technicianId: 't1',
    scheduledAt: '2026-12-28',
    amount: 310.0,
  ),
  WorkOrder(
    id: 'o4',
    title: 'Chiller Inspection',
    customer: 'Civic Arena',
    status: OrderStatus.done,
    technicianId: 't4',
    scheduledAt: '2027-01-04',
    amount: 640.0,
  ),
  WorkOrder(
    id: 'o5',
    title: 'Generator Load Test',
    customer: 'Port Authority',
    status: OrderStatus.open,
    technicianId: 't2',
    scheduledAt: '2027-01-05',
    amount: 1200.0,
  ),
  WorkOrder(
    id: 'o6',
    title: 'Sensor Rewire',
    customer: 'Oak Clinic',
    status: OrderStatus.done,
    technicianId: 't3',
    scheduledAt: '2026-12-22',
    amount: 195.0,
  ),
];
