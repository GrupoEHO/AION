# `aion-ext-mongo` (WebAssembly `#EXT` Plugin for AION)

Portable MongoDB plugin compiled to WebAssembly (`AION WASM Plugin ABI v1`) communicating over the **MongoDB Data API / REST HTTP JSON** protocol (`/action/findOne`, `/action/find`, `/action/insertOne`, `/action/updateOne`, `/action/deleteMany`).

## Install from GitHub (Go-style)

```bash
aion ext install github.com/GrupoEHO/aion-ext-mongo
# Or globally:
aion ext install github.com/GrupoEHO/aion-ext-mongo --global
```

## Configuration (env vars)
- `MONGO_DATA_API_URL` (optional fallback if `db.connect(url)` isn't called)
- `MONGO_API_KEY` (sent as `api-key` header) or `MONGO_AUTH_TOKEN` (`Authorization: Bearer ...`)
- `MONGO_DATA_SOURCE` (default `"Cluster0"`)
- `MONGO_DATABASE` (default `"aion"`)

## Usage in `.aion`

```aion
#CFG:ENV{MONGO_DATA_API_URL}
#EXT:db = "aion/mongo@1.2"

#API_pts:#SRV0.POST["/v1/pts"] IN{uid:str, delta:i32} OUT{matched:i32, modified:i32} {
  db.connect(CFG.MONGO_DATA_API_URL)
  db.upd("users", {uid: in.uid}, {$inc: {pts: in.delta}}) -> RET
}
```
