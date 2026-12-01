# `aion-ext-sqlite` (WebAssembly `#EXT` Plugin for AION)

Portable SQLite / libSQL / Turso plugin compiled to WebAssembly (`AION WASM Plugin ABI v1`) using the standard **Hrana v2 HTTP API** (`/v2/pipeline`). Works identically against local `turso dev` / `sqld` (`http://127.0.0.1:8080`) and Turso Cloud (`libsql://...`).

## Install from GitHub (Go-style)

```bash
aion ext install github.com/GrupoEHO/aion-ext-sqlite
# Or globally:
aion ext install github.com/GrupoEHO/aion-ext-sqlite --global
```

## Configuration (optional env vars)
- `TURSO_DATABASE_URL` or `LIBSQL_URL` (optional fallback if `db.open(url)` isn't called)
- `TURSO_AUTH_TOKEN` or `LIBSQL_AUTH_TOKEN` (sent as `Authorization: Bearer <token>`)

## Usage in `.aion`

```aion
#CFG:ENV{TURSO_DATABASE_URL}
#EXT:db = "aion/sqlite@1.0"

#TASK_list:CLI[flag:"--list", desc:"Query SQLite/libSQL via WASM"] {
  db.open(CFG.TURSO_DATABASE_URL)
  let rows = db.query("SELECT id, sku FROM orders", [])
  {count: LEN(rows), rows: rows} -> RET
}
```
