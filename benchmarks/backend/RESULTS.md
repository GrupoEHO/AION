# AION Backend Benchmark Results — AION vs Go vs Node.js vs Rust

Reproducible 4-way backend benchmark executed on Windows 11 (`x86_64`) comparing:
- **AION `0.1.0`** (`aion run <file.aion> --prod`, Rust/Axum/Tokio runtime in `--release`)
- **Go `1.27.4`** (compiled native binary, stdlib `net/http` Go 1.22+ routing)
- **Node.js `v26.14.0`** (ESM `node:http` + `node:crypto` + `node:fs`, zero npm deps)
- **Rust `1.100.1`** (`axum 0.8` + `tokio 1` + `serde`, compiled `--release`)

Date: `2026-12-06`

---

## 1. Contract Correctness & Code / Token Efficiency (`run_backend_bench.ps1`)

All 4 stacks were tested against the exact same live HTTP contract suites (`tests.json`) across 4 REST API tasks:

| Task | AION | Go (`net/http`) | Node.js (`v26`) | Rust (`axum`) | AION Savings vs Go / Node / Rust |
| :--- | :---: | :---: | :---: | :---: | :---: |
| `01_quote_api` | ✅ 212 tok (24 L) | ✅ 442 tok (70 L) | ✅ 411 tok (48 L) | ✅ 365 tok (55 L) | **52.0% / 48.4% / 41.9%** |
| `02_hmac_auth_gateway` | ✅ 249 tok (33 L) | ✅ 553 tok (75 L) | ✅ 491 tok (60 L) | ✅ 709 tok (101 L) | **55.0% / 49.3% / 64.9%** |
| `03_audit_log_store` | ✅ 353 tok (46 L) | ✅ 668 tok (90 L) | ✅ 541 tok (62 L) | ✅ 746 tok (94 L) | **47.2% / 34.8% / 52.7%** |
| `04_order_pipeline` | ✅ 303 tok (36 L) | ✅ 556 tok (89 L) | ✅ 498 tok (60 L) | ✅ 534 tok (80 L) | **45.5% / 39.2% / 43.3%** |
| **Average / Score** | **4/4 — 279.2 tok (35 L)** | **4/4 — 554.8 tok (81 L)** | **4/4 — 485.2 tok (58 L)** | **4/4 — 588.5 tok (83 L)** | **49.7% / 42.5% / 52.6% fewer** |

- **Static check speed:** `aion check` averaged **~28 ms/file** (with full type, contract, and `#EXT` ABI verification), vs `~500–1800 ms` for `go build`, `~300–630 ms` incremental `cargo build --release`, and `~70–106 ms` for `node --check` (syntax-only).

---

## 2. HTTP Runtime Performance (`run_perf_bench.ps1`)

Measured with `benchmarks/backend/loadgen/loadgen.exe` (keep-alive HTTP/1.1, **concurrency = 32**, **duration = 3s**, **warmup = 500ms**, **`0` errors across all 12 runs**):

### Profile A — `POST /v1/quote` (JSON parse + validation + math)
| Stack | Throughput (`req/s`) | `p50` (ms) | `p95` (ms) | `p99` (ms) | RAM (`RSS MB`) | Errors |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **Rust (`axum`, hand-written)** | **40,398.6** | 0.626 | 2.237 | 3.392 | **7.9** | 0 |
| **Go (`net/http`)** | **38,668.9** | 0.657 | 2.074 | 2.977 | 18.9 | 0 |
| **AION-run (`aion run --prod`)** | **36,478.7** | 0.816 | 2.299 | 3.341 | 11.2 | 0 |
| **AION-AOT (`aion build server`)** | **33,885.3** | 0.761 | 2.797 | 4.381 | **9.6** | 0 |
| **Node.js (`v26`)** | 19,365.4 | 1.656 | 2.508 | 2.998 | 59.3 | 0 |

### Profile B — `GET /v1/me` (HMAC-SHA256 Auth Middleware)
| Stack | Throughput (`req/s`) | `p50` (ms) | `p95` (ms) | `p99` (ms) | RAM (`RSS MB`) | Errors |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **Rust (`axum`, hand-written)** | **41,796.9** | 0.624 | 2.147 | 3.057 | **8.4** | 0 |
| **AION-AOT (`aion build server`)** | **36,766.9** | 0.689 | 2.467 | 3.697 | **9.4** | 0 |
| **AION-run (`aion run --prod`)** | **36,327.7** | 0.772 | 2.348 | 3.331 | 11.5 | 0 |
| **Go (`net/http`)** | 35,788.6 | 0.679 | 2.311 | 3.268 | 18.5 | 0 |
| **Node.js (`v26`)** | 19,722.6 | 1.694 | 2.509 | 2.998 | 61.4 | 0 |

### Profile C — `POST /v1/orders/process` (20-item Loop + Regex + JSON Aggregation)
| Stack | Throughput (`req/s`) | `p50` (ms) | `p95` (ms) | `p99` (ms) | RAM (`RSS MB`) | Errors |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **Rust (`axum`, hand-written)** | **37,332.9** | 0.767 | 2.312 | 3.347 | **8.8** | 0 |
| **AION-AOT (`aion build server`)** | **32,297.1** | **0.999** | **2.728** | **4.131** | **11.4** | 0 |
| **Go (`net/http`)** | 23,315.6 | 1.013 | 3.812 | 5.902 | 19.3 | 0 |
| **AION-run (`aion run --prod`)** | **22,528.0** | 1.008 | 3.290 | 5.000 | **12.6** | 0 |
| **Node.js (`v26`)** | 16,554.5 | 1.999 | 2.999 | 3.611 | 60.1 | 0 |
| *AION-run (initial unoptimized baseline)* | *5,633.7* | *5.467* | *10.411* | *15.131* | *16.5* | *0* |

---

## 3. Key Engineering Takeaways

1. **Half the Code/Tokens vs Go & Rust:** AION required **49.7% fewer tokens than Go**, **42.5% fewer than Node.js**, and **52.6% fewer than Rust** across identical REST APIs, while verifying schemas, middlewares, and `#EXT` calls in ~28 ms.
2. **AION-AOT (`aion build server`) Beats Go on Auth & CPU Pipelines:** Compiling `.aion` AOT to standalone Rust/Axum (`aion build server`) delivered **32.3k–36.8k req/s** and **~9.4–11.4 MB RAM** — beating **Go by +38.5%** on the 20-item regex pipeline (`32,297` vs `23,316 req/s`, `41%` less RAM) and **Node.js by +95%** (`5.3×` less RAM), reaching **86%–88% of hand-written Rust** with **52.6% fewer tokens**.
3. **4× Speedup in `aion run` Interpreter Too (`5,634 → 22,528 req/s`):** Applying zero-clone member/locals access, in-place `LIST_PUSH`, and lock-free `thread_local!` regex caching in `crates/aion-runtime-net/src/eval.rs` brought even the zero-compile `aion run` interpreter right up to Go's speed on Profile C (`22.5k` vs `23.3k req/s`) and ahead of Go on Profile B (`36.3k` vs `35.8k req/s`).
4. **Mixed Numeric Comparisons Fixed:** `eval_binary` in `crates/aion-runtime-net/src/eval.rs` now supports mixed `I32`/`F64` for `<=` and `>=` (matching `<` and `>`), covered by unit tests and `cargo test --workspace` (0 failed).

---

## Reproduce

```powershell
powershell -ExecutionPolicy Bypass -File benchmarks/backend/run_backend_bench.ps1
powershell -ExecutionPolicy Bypass -File benchmarks/backend/run_perf_bench.ps1 -Concurrency 32 -Duration 3s -Warmup 500ms
```
