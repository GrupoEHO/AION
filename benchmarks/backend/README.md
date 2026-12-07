# AION Backend Benchmark Suite — AION vs Go vs Node.js vs Rust

This suite benchmarks **AION Backend** against **Go (`net/http`)**, **Node.js (`node:http`)**, and **Rust (`axum` + `tokio`)** across **two independent dimensions**:

1. **AI Generation & Contract Benchmark (`run_backend_bench.ps1`):**
   - Evaluates static compile/check + live HTTP contract tests (`tests.json`) + output token/line efficiency across 4 real REST API tasks.
   - Supports blind LLM submissions via `-AionDir`, `-GoDir`, `-NodeDir`, `-RustDir` (or defaults to minimal idiomatic `reference.*` baselines).

2. **HTTP Runtime Performance Benchmark (`run_perf_bench.ps1`):**
   - Measures real HTTP throughput (`req/s`), latency (`p50`, `p95`, `p99`), memory footprint (`RSS MB`), and `cold_start_ms` in production/release mode across 3 workload profiles using `loadgen.exe` (keep-alive concurrent HTTP/1.1 load generator).

---

## Tasks

| Task | Port | Capabilities Tested |
| :--- | :---: | :--- |
| `01_quote_api` | `18081` | `GET /v1/health`, `POST /v1/quote`, JSON input/output, validation (`400`), `#FN` helper, rounding |
| `02_hmac_auth_gateway` | `18082` | `#CFG:ENV`, `#MW_auth` middleware, `aion/crypto` HMAC-SHA256 verification (`401` / `200`), `ctx.set`/`ctx.get` |
| `03_audit_log_store` | `18083` | `aion/fs` persistent append/read, query param filtering (`?level=error`), validation |
| `04_order_pipeline` | `18084` | Batch JSON array processing, `for` loops, `REGEX_MATCH`, string normalization, aggregation & tax calculation |

---

## Usage

```powershell
# 1. Run 4-way contract + token benchmark (reference baselines)
powershell -ExecutionPolicy Bypass -File benchmarks/backend/run_backend_bench.ps1

# 2. Run 4-way HTTP runtime performance benchmark (c=32, d=3s)
powershell -ExecutionPolicy Bypass -File benchmarks/backend/run_perf_bench.ps1
```
