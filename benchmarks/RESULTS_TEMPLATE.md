# Benchmark Results Log

> Copy this template for each model evaluated (e.g. `benchmarks/results/claude-sonnet.md`, `benchmarks/results/gemini-pro.md`).

- **Model:** `<model-name>`
- **Date:** `YYYY-MM-DD`
- **AION SDK Version:** `aion --version`
- **Context Overhead:** `SKILL.md` (~`5,886` est. tokens; build/deploy flags in `references/deploy_and_cli.md` loaded on demand) for AION; minimal stack instruction (~`150` tokens) for React / Flutter.

## Summary Comparison

| Stack | First-Shot Compile | First-Shot Sim/Test Pass | Auto-Fix Pass (0 LLM turns) | Avg Iterations to Green | Avg Output Tokens | Avg Total Tokens |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **AION** | `0/6` | `0/6` | `0/6` | `-` | `-` | `-` |
| **React + TS** | `0/6` | `0/6` | `N/A` | `-` | `-` | `-` |
| **Flutter** | `0/6` | `0/6` | `N/A` | `-` | `-` | `-` |

## Per-Task Breakdown

| Task | AION (1st / Iters / Out Tok) | React (1st / Iters / Out Tok) | Flutter (1st / Iters / Out Tok) | Notes |
| :--- | :--- | :--- | :--- | :--- |
| `01_expense_tracker` | | | | |
| `02_pomodoro_timer` | | | | |
| `03_multi_screen_crm` | | | | |
| `04_remote_api_dashboard` | | | | |
| `05_offline_sqlite_notes` | | | | |
| `06_canvas_pixel_sketch` | | | | |
