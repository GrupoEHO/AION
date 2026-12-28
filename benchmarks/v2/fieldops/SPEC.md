# FieldOps — Base App Specification (Benchmark v2 Edit Tasks)

Shared product spec for the three idiomatic base apps (`aion/`, `react/`, `flutter/`).

## Screens (5)
1. **Work Orders List** (`orders_screen`): search by title/customer, filter by status (`All`, `Open`, `InProgress`, `Done`), sort (`Scheduled`, `Amount`), summary KPIs (Total, Open, Done this week, Total value), Sync from server button (with loading/error feedback), and list rows that open the detail screen.
2. **Order Detail** (`detail_screen`): displays the selected work order (title, customer, status, technician name, scheduled date, amount) and a Back button.
3. **New Order Form** (`new_order_screen`): title, customer, status, technician picker (active technicians only), scheduled date (`YYYY-MM-DD`), amount, validation (title ≥ 2 chars, amount > 0), and Save / Cancel buttons.
4. **Technicians List** (`technicians_screen`): shows every technician with name and active/inactive status.
5. **Settings** (`settings_screen`): dark mode toggle, server URL display, access token password field (never persisted), and Clear local data button.

## Shared Data
- Reference week (deterministic for tests): Monday `2026-12-28` through Sunday `2027-01-03` (next Monday: `2027-01-04`).
- **Planted bug for `E3_bug_report`:** The "Done this week" range check uses `<= "2027-01-04"` (inclusive of next Monday) instead of `<= "2027-01-03"` / `< "2027-01-04"`. As a result, `o4` (`2027-01-04`, `Done`) is wrongly counted, giving `2` instead of `1`.
- **Technicians (4):** `t1` Ana Morales (active), `t2` Carlos Ruiz (active), `t3` Elena Vega (inactive), `t4` Mateo Silva (active).
- **Orders (6):**
  - `o1` HVAC Calibration — North Hospital (`Open`, `t1`, `2026-12-29`, `450.0`)
  - `o2` Pump Seal Replacement — River Plant (`InProgress`, `t2`, `2026-12-30`, `820.5`)
  - `o3` Panel Breaker Swap — Metro Plaza (`Done`, `t1`, `2026-12-28`, `310.0`)
  - `o4` Chiller Inspection — Civic Arena (`Done`, `t4`, `2027-01-04`, `640.0`) — next Monday
  - `o5` Generator Load Test — Port Authority (`Open`, `t2`, `2027-01-05`, `1200.0`)
  - `o6` Sensor Rewire — Oak Clinic (`Done`, `t3`, `2026-12-22`, `195.0`) — previous week
- **Remote endpoint:** `GET /v1/orders` on `#SRV_api` / `apiBaseUrl` (`https://api.fieldops.example.com`) returning `list<WorkOrder>`.

## Canonical Element IDs
- Nav: `nav_orders`, `nav_new`, `nav_techs`, `nav_settings`
- Orders list: `kpi_total`, `kpi_open`, `kpi_done_week`, `kpi_amount`, `search_input`, `status_filter`, `sort_select`, `sync_button`, `sync_loading`, `sync_error`, `order_row`, `order_open_btn`
- Order detail: `detail_title`, `detail_customer`, `detail_status`, `detail_tech`, `detail_date`, `detail_amount`, `detail_back_btn`
- New order: `form_title`, `form_customer`, `form_status`, `form_tech`, `form_date`, `form_amount`, `form_error`, `form_save_btn`, `form_cancel_btn`
- Technicians: `tech_row`, `tech_name`, `tech_status`
- Settings: `settings_dark_sw`, `settings_token_input`, `settings_reset_btn`, `settings_saved_label`

## Verification Status (this machine)
- `aion/fieldops.aion`: checked and passing (`aion check`, `aion test`, `aion_sim`).
- `flutter/`: analyzed (`flutter analyze --no-pub`: 0 errors, 0 warnings, 1 `material.dart` deprecation info) and passing (`flutter test --no-pub`: 1/1 passed). Row/item widgets use unique keys (`order_row_<id>`, `tech_row_<id>`) as required by Flutter's `Column`.
- `react/`: written and reviewed manually; `node`/`npm` are not installed in this environment.
