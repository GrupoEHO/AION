# AION Benchmark Results — AION vs React+TS vs Flutter

This report records real, reproducible benchmark runs executed with [`benchmarks/run_compare.ps1`](./run_compare.ps1) across 6 interactive full-stack/UI applications.

- **Date:** `2026-12-06`
- **Stacks Compared:**
  - **AION** (`aion check` + `aion_layout_tree` mobile `390x844` & desktop `1440x900` + `aion_sim` headless simulator with in-memory SQLite)
  - **React 19 + TypeScript 5.8** (`tsc --noEmit --strict` + `vitest` + `@testing-library/react` + `jsdom`, Node `v26.14.0`)
  - **Flutter / Dart** (`flutter analyze --no-pub --no-fatal-infos --no-fatal-warnings` + `flutter test`)
- **Context Overhead:**
  - **AION:** `SKILL.md` (~`5,971` est. tokens; build/deploy flags separated into `references/deploy_and_cli.md` via progressive disclosure)
  - **React+TS / Flutter:** ~`150` est. tokens (minimal stack instruction)

---

## 1. Blind First-Shot 3-Way Benchmark (Same Model, 0 Validation Calls)

Three isolated blind solver agents (one per stack) received **only** the neutral `prompt.md` and required test IDs/assertions — **zero access** to `reference.*` files and **zero compiler/test feedback** before submitting.

| Task | AION (`ok`) | React+TS (`ok`) | Flutter (`ok`) | AION Tokens (Lines) | React+TS Tokens (Lines) | Flutter Tokens (Lines) | Savings vs React | Savings vs Flutter |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `01_expense_tracker` | ✅ | ✅ | ✅ | 669 (42 L) | 1,965 (293 L) | 2,140 (241 L) | **66.0%** | **68.7%** |
| `02_pomodoro_timer` | ✅ | ✅ | ✅ | 551 (40 L) | 1,799 (289 L) | 2,154 (266 L) | **69.4%** | **74.4%** |
| `03_multi_screen_crm` | ✅ | ✅ | ✅ | 888 (53 L) | 2,152 (300 L) | 2,059 (273 L) | **58.7%** | **56.9%** |
| `04_remote_api_dashboard` | ✅ | ✅ | ✅ | 474 (30 L) | 1,445 (216 L) | 2,259 (254 L) | **67.2%** | **79.0%** |
| `05_offline_sqlite_notes` | ✅ | ✅ | ✅ | 343 (24 L) | 1,148 (187 L) | 1,183 (166 L) | **70.1%** | **71.0%** |
| `06_canvas_pixel_sketch` | ✅ | ✅ | ✅ | 339 (23 L) | 1,220 (193 L) | 1,681 (205 L) | **72.2%** | **79.8%** |
| **Average / Score** | **6/6** | **6/6** | **6/6** | **544.0 (35 L)** | **1,621.5 (246 L)** | **1,912.7 (234 L)** | **66.5% fewer** | **71.6% fewer** |

### Key Takeaways
1. **100% First-Shot Accuracy Without Pretraining:** Even with zero pretraining on AION, the blind agent achieved **6/6 compile + mobile/desktop layout + headless simulation** (0 errors, 0 warnings) — matching React and Flutter.
2. **3.0×–3.5× Fewer Output Tokens:** AION averaged **544 output tokens** (35 lines) vs **1,621.5** in React+TS (246 lines) and **1,912.7** in Flutter (234 lines).
3. **Context Break-Even:** Even *without* prompt caching, across these 6 apps AION saved **6,465 output tokens vs React** and **8,212 output tokens vs Flutter**, already offsetting the ~5,971 input tokens of `SKILL.md` (and output tokens cost 3×–5× more than input tokens). With prompt caching, `SKILL.md` is cached once.
4. **Built-In Static Guarantees & Verification Speed:** AION verified types, `@err`, `@sensitive`, mobile+desktop layout overflows (Taffy), and SQLite/UI simulation across all 6 apps in **~4 seconds**, compared to ~1.5 minutes for `tsc`+`vitest` and `flutter analyze`+`flutter test` (neither of which statically detects responsive layout overflows).

### Reproduce This Exact Blind Run
```powershell
powershell -ExecutionPolicy Bypass -File benchmarks/run_compare.ps1 `
  -AionSubmissionsDir benchmarks/runs/blind-3way-aion `
  -ReactSubmissionsDir benchmarks/runs/blind-3way-react `
  -FlutterSubmissionsDir benchmarks/runs/blind-3way-flutter
```

---

## 2. Iterative Insight: `blind-shot-1` (Before vs After `CANVAS` Schema & `auto_fix`)

In an earlier blind AION run (`benchmarks/runs/blind-shot-1/`) conducted *before* documenting `CANVAS` op schemas in `SKILL.md`:
- **First-shot compile:** `4/6` (`02_pomodoro_timer` had a `324px > 300px` modal text overflow caught by Taffy `E_UI_OVERFLOW`, and `06_canvas_pixel_sketch` used `type:"circle", x, y` instead of `op:"circle", cx, cy`, caught by `E_CANVAS_INVALID_OP`).
- **Auto-fix (`aion check --fix`, 0 extra LLM turns):** repaired **both** automatically → **`auto_fix_ok: 6/6 (100%)`**.
- Adding the 1-line `CANVAS` op schema to `SKILL.md` immediately raised blind first-shot compile from `4/6` to **`6/6`**.

---

## 3. Verified Reference Baselines (Minimal Idiomatic Code)

```powershell
powershell -ExecutionPolicy Bypass -File benchmarks/run_compare.ps1
```

| Stack | Score | Avg Lines | Avg Output Tokens | AION Output Savings |
| :--- | :---: | :---: | :---: | :---: |
| **AION** (`reference.aion`) | **6/6** | **30** | **430.5** | — |
| **React + TS** (`reference.tsx`) | **6/6** | 77 | 596.0 | **27.8% fewer** |
| **Flutter** (`reference.dart`) | **6/6** | 118 | 958.2 | **55.1% fewer** |
