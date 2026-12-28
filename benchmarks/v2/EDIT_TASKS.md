# Benchmark v2 — Edit / Maintenance Tasks (PROPOSAL)

AION's core claim is **atomic, verifiable patching** of existing programs. Greenfield apps of
25–50 lines cannot measure that. These tasks start from an existing, non-trivial base app.

## Base app (to be built first)

**"FieldOps"** — field-service work orders. One base app per stack, idiomatic, with the same
behaviour and the same neutral contract tests (see `README.md`).

- Target size: **800–1,500 lines** in React/Flutter (AION will be smaller; that is fine).
- Screens: Work orders list (search, filter by status, sort), Order detail, New order form,
  Technicians list, Settings.
- Data: `WorkOrder {id, title, customer, status(Open|InProgress|Done), technician_id,
  scheduled_at, amount}`, `Technician {id, name, active}`; local persistence; one remote
  endpoint (`GET /v1/orders`) with loading/error states.
- **20–30 contract tests** that must keep passing after every edit (regression suite).
- The three base apps should be written by different people / sessions and reviewed for
  equivalent quality before any run.

## Tasks

Each task gives the solver the base app + a short change request in product language.
Scoring uses the regression suite + **hidden** task-specific tests.

| ID | Change request (product language) | What it stresses |
| :--- | :--- | :--- |
| `E1_priority_field` | "Orders need a priority (Low, Normal, Urgent; default Normal). Show it as a colored badge in the list and detail, let users pick it in the form, filter by it, and sort Urgent first. Existing saved orders must load as Normal." | Cross-layer change: model, form, list, filter, sort, persistence migration |
| `E2_rename_concept` | "The business now calls technicians **crew members**. Every user-visible text must change. Saved data must still load." | Wide but shallow edit; risk of missed spots and broken persistence keys |
| `E3_bug_report` | Bug report: "The *Done this week* counter includes orders scheduled for next Monday." (planted off-by-one in week boundary) | Locating a bug from symptoms; minimal fix |
| `E4_detail_actions` | "From the order detail, add *Reassign* (pick an active crew member) and *Mark done*. After either action go back to the list, which must reflect the change." | New UI + navigation + state mutation reusing existing pieces |
| `E5_error_retry` | "When loading orders from the server fails, show the error with a *Retry* button; retry up to 3 times automatically with 1s, 2s, 4s waits before showing it." | Cross-cutting async behaviour |

## Extra metrics for edit tasks

| Metric | Definition |
| :--- | :--- |
| `regressions` | Regression-suite tests broken by the edit (must be 0 to count as green) |
| `hidden_pass` | Task-specific hidden tests passed |
| `diff_lines` | Lines added + removed vs base (smaller is not automatically better; report alongside `hidden_pass`) |
| `read_tokens` | Tokens the agent spent reading the codebase (file reads, `aion_query`, grep…) |
| `patch_ops` | Number of edit operations / tool calls to reach green |
| `untouched_ok` | Files/nodes unrelated to the task left byte-identical |

`read_tokens` is where `aion_query` (`refs`, `subtree`) should show an advantage if the thesis
holds; it is also where an unfamiliar syntax could cost more. Measure it, don't assume it.
