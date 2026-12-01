# `aion-ext-dotenv` (WebAssembly `#EXT` Plugin for AION)

`godotenv`-compatible `.env` loader & parser compiled to portable WebAssembly (`AION WASM Plugin ABI v1`).

## Files in this package
- `manifest.json` — AION External Module ABI v1 contract (`aion/dotenv@1.0.0`, `caps: ["fs_read", "env"]`)
- `plugin.wasm` — Portable WebAssembly binary (runs on Windows, macOS, Linux x64/ARM64 without recompiling `aion`)

## Install from GitHub (Go-style, no central registry)
Publish `manifest.json` and `plugin.wasm` to a GitHub repo (either at the repo root or attached to a GitHub Release tag `v1.0.0`), then install from any project:

```bash
aion ext install github.com/GrupoEHO/aion-ext-dotenv@v1.0.0
# Or globally for all projects:
aion ext install github.com/GrupoEHO/aion-ext-dotenv@v1.0.0 --global
```

## Install locally (for testing)
```bash
aion ext install ./dist/aion-ext-dotenv
```

## Usage in `.aion`
```aion
#CFG:ENV{API_KEY}
#EXT:dotenv = "aion/dotenv@1.0"

#TASK_sync:CLI[flag:"--sync", desc:"Load .env and read vars"] {
  dotenv.load(".env")
  let key = CFG.API_KEY
  let mode = dotenv.get("APP_ENV", "dev")
  {key_loaded: LEN(key) > 0, mode: mode} -> RET
}
```
