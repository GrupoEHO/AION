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
| **Rust (`axum`)** | **43,818.1** | 0.595 | 2.063 | 2.990 | **7.9** | 0 |
| **Go (`net/http`)** | **38,375.2** | 0.670 | 2.061 | 3.098 | 18.7 | 0 |
| **AION (`--prod`)** | **37,656.5** | 0.732 | 2.288 | 3.290 | **11.6** | 0 |
| **Node.js (`v26`)** | 19,722.8 | 1.591 | 2.507 | 3.001 | 59.4 | 0 |

### Profile B — `GET /v1/me` (HMAC-SHA256 Auth Middleware)
| Stack | Throughput (`req/s`) | `p50` (ms) | `p95` (ms) | `p99` (ms) | RAM (`RSS MB`) | Errors |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **Rust (`axum`)** | **42,504.7** | 0.604 | 2.094 | 3.007 | **8.1** | 0 |
| **AION (`--prod`)** | **38,133.5** | 0.716 | 2.258 | 3.272 | **11.4** | 0 |
| **Go (`net/http`)** | 37,847.0 | 0.642 | 2.215 | 3.094 | 19.1 | 0 |
| **Node.js (`v26`)** | 20,211.4 | 1.587 | 2.504 | 2.671 | 60.9 | 0 |

### Profile C — `POST /v1/orders/process` (20-item Loop + Regex + JSON Aggregation)
| Stack | Throughput (`req/s`) | `p50` (ms) | `p95` (ms) | `p99` (ms) | RAM (`RSS MB`) | Errors |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **Rust (`axum`)** | **38,247.6** | 0.756 | 2.298 | 3.409 | **8.3** | 0 |
| **Go (`net/http`)** | **26,924.6** | 1.002 | 3.213 | 4.642 | 19.5 | 0 |
| **AION (`--prod`, optimized)** | **19,491.2** | **1.007** | **3.433** | **8.006** | **12.6** | 0 |
| **Node.js (`v26`)** | 17,495.9 | 1.999 | 2.643 | 3.008 | 60.2 | 0 |
| *AION (step 1: `RwLock` regex cache)* | *11,037.5* | *2.536* | *6.022* | *9.643* | *12.5* | *0* |
| *AION (baseline, unoptimized)* | *5,633.7* | *5.467* | *10.411* | *15.131* | *16.5* | *0* |

---

## 3. Key Engineering Takeaways

1. **Half the Code/Tokens vs Go & Rust:** AION required **49.7% fewer tokens than Go**, **42.5% fewer than Node.js**, and **52.6% fewer than Rust** across identical REST APIs, while verifying schemas, middlewares, and `#EXT` calls in ~28 ms.
2. **Go-Class Speed & 40% Less RAM on REST & Auth Endpoints:** On Profile A (`POST /v1/quote`) and Profile B (`GET /v1/me` with HMAC-SHA256 middleware), AION achieved **37.7k–38.1k req/s** (98%–101% of Go), beating Node.js by **~90%**, using **~40% less RAM than Go (~11.5 MB vs ~19 MB)** and **~5× less RAM than Node.js (~60 MB)**.
3. **3.46× Speedup in Interpreter Loops (`5,634 → 19,491 req/s`):** Applying 6 zero-clone optimizations in `crates/aion-runtime-net/src/eval.rs` (in-place `LIST_PUSH`, zero-clone `locals` member access, lock-free `thread_local!` regex cache, `Cow<'_, str>` in `aion/std`, key-reusing `set_local`, and `&&`/`||` short-circuiting) pushed AION **past Node.js** on the 20-item regex pipeline while matching Go's `p50` latency (`1.007 ms` vs `1.002 ms`) at `12.6 MB` RAM.
4. **Mixed Numeric Comparisons Fixed:** `eval_binary` in `crates/aion-runtime-net/src/eval.rs` now supports mixed `I32`/`F64` for `<=` and `>=` (matching `<` and `>`), covered by unit tests and `cargo test --workspace` (0 failed).

---

## Reproduce

```powershell
powershell -ExecutionPolicy Bypass -File benchmarks/backend/run_backend_bench.ps1
powershell -ExecutionPolicy Bypass -File benchmarks/backend/run_perf_bench.ps1 -Concurrency 32 -Duration 3s -Warmup 500ms
```
