# AION Benchmark v2 — Neutral Protocol (DRAFT)

> Status: **draft**. Prompts and contracts are ready; the per-stack adapters and the
> `aion_sim` text/visibility assertions listed under *Prerequisites* are not implemented yet.
> v1 (`benchmarks/tasks/`) is kept untouched so published results stay reproducible.

## Why v2

v1 prompts leaked AION implementation details (`#S_total`, `#C_pct`, `#ACT_reset`, `RING`,
`MODAL`, `SUM_WHERE`, `FMT_TIME`, `BEEP()` …). The AION solver received a near skeleton while
React/Flutter solvers had to translate AION concepts. v1 also asserted **internal state** for
AION (`#C_total == 150.5`) but **rendered text** for React/Flutter (`"150.50"`), so the checks
were not equivalent.

## Rules

1. **Product language only.** `prompt.md` describes what the user sees and does. It never names
   a primitive, helper, hook, widget, signal type or library of any stack.
2. **One neutral contract per task** (`contract.json`). It lists element IDs, the user steps and
   the expected *observable* results. Adapters translate it mechanically:

   | Contract element id `foo_bar` | AION | React | Flutter |
   | :--- | :--- | :--- | :--- |
   | Element handle | `#N_foo_bar` | `data-testid="foo_bar"` | `Key('foo_bar')` |

   The solver sees `prompt.md` + the **element table only** (ids and what each one shows).
   Steps and expected values are **hidden tests**.
3. **Equivalent assertions.** Every stack is checked on the same observable output
   (`text_contains`, `value`, `visible`, `enabled`, `count`). No stack is checked on internal state.
4. **Honest cost accounting.** Report per task:
   `context_tokens + output_tokens + tool_feedback_tokens`, counted with the **real tokenizer**
   of the model under test (no `bytes/4`). Do not amortize `SKILL.md` across tasks unless prompt
   caching is enabled and stated.
5. **Statistics.** ≥ 2 models from different vendors, `k = 5` runs per task/stack/model,
   temperature fixed and recorded. Report pass@1 as mean ± sd, plus pass@5.
6. **Closed loop.** Max 5 turns; feedback is only the structured compiler/test output of each
   stack. Record `iterations_to_green`.
7. **Independence.** Prompts should be written or at least reviewed by someone outside the AION
   team. Record model id, date, temperature, `aion --version`, Node/Flutter versions.
8. **Edit tasks are mandatory.** Greenfield apps of 25–50 lines do not test the core thesis
   (atomic patching). See [EDIT_TASKS.md](./EDIT_TASKS.md).

## Contract format

```jsonc
{
  "elements": {            // shown to the solver
    "title_input": "Text field for the expense title"
  },
  "steps": [               // hidden
    { "input": "title_input", "value": "Tacos" },
    { "click": "add_button" },
    { "click": "canvas", "x": 40, "y": 60 },
    { "drag": "canvas", "x": 80, "y": 90 },
    { "select": "category_select", "value": "food" },
    { "advance_seconds": 3 }
  ],
  "expect": [              // hidden
    { "element": "total_label", "text_contains": "150.50" },
    { "element": "region_select", "value": "us" },
    { "element": "completion_dialog", "visible": false },
    { "element": "refresh_button", "enabled": true },
    { "element": "expense_row", "count": 2 },
    { "storage_not_contains": "secret-jwt" }
  ]
}
```

App start is implicit: adapters emit `{ "event": "init" }` for AION, `render(...)` for React and
`pumpWidget(...)` for Flutter.

## Prerequisites

- [x] `aion_sim`: assertion keys `text:#N_id` (rendered, interpolated text), `text_contains:#N_id`,
      `value:#N_id`, `visible:#N_id`, `enabled:#N_id` and `count:#N_id` (rendered `LIST` rows).
- [x] `aion_sim`: `storage_not_contains` equivalent (checks every persisted, non-`@sensitive`
      signal value).
- [x] Adapters `contract.json → sim.json / *.test.tsx / *_test.dart` (plus solver prompts with
      element table) via [`gen_adapters.py`](./gen_adapters.py) → `benchmarks/v2/generated/`.
- [x] Evaluator: [`run_v2.py`](./run_v2.py) never reports `sim_ok: true` or `layout_ok: true`
      when `compile_ok: false` (and reports the tokenizer method used: `tiktoken:<enc>` or
      `bytes_div_4_estimate`).
- [ ] Real tokenizer installed in CI/eval env (`pip install tiktoken` or vendor API usage count).
