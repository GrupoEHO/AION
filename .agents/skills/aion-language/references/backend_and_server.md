# AION Backend, Server, Models, Jobs & SQLite (`references/backend_and_server.md`)

Read this reference when building or modifying `#CFG:ENV`, `#SRV:HTTP`, `#SRV:REMOTE`, `#MW`, `#E`, `#M`, `#API`, `#FN`, `#JOB:CRON`/`EVERY`, `#TASK:CLI`, `#TEST:API`, Protobuf contracts, backend security, or `aion/sqlite@1.0`.

## 1. Configuration (`#CFG:ENV`) & Networking Mode (`#SRV`)
```aion
#CFG:ENV{MONGO_URI, FB_PROJ_ID}
#SRV_main:HTTP[port:8080, proto:on, mode:debug]
#SRV_api:REMOTE[url:"https://api.example.com", auth:#S_token, headers:{"X-Company-ID": #S_cid, "X-Device-UUID": #S_uuid}, proto:on, on_401:#ACT_refresh_token]
```
Access env vars in `#MW`/`#API`/`#FN`/`#JOB`/`#TASK` via `CFG.MONGO_URI`, `CFG.FB_PROJ_ID`.

### `REMOTE` Mode (Direct Client REST — Zero Local Backend)
- Use whenever a Web, Desktop, or Mobile app calls an existing external REST API. **Never** create a local `#SRV_main:HTTP` proxy server.
- `auth` accepts either a signal (`auth:#S_token` -> `Authorization: Bearer <token>`) or interpolated string (`auth:"Bearer {#S_token}"`).
- `#API` targeting a `REMOTE` server omits the `{ ... }` body:
  ```aion
  #API_list_users:#SRV_api.GET["/v1/users"] OUT{list<#M_User>}
  #API_handshake:#SRV_api.POST["/pos/device/handshake", accept_status:[200, 403]] IN{...} OUT{#M_HandshakeRes}
  #API_upload:#SRV_api.POST["/v1/files", multipart:true] IN{file:map<str, any>} OUT{ok:bool}
  #API_pdf:#SRV_api.GET["/v1/cfdi/:id/pdf", response:"blob"] IN{id:str} OUT{bytes}
  ```

### `HTTP` Mode (Custom Backend Server)
- `mode`: `debug` (default, Gin-style HTTP access logs) or `prod` (silent). Overridable via `AION_MODE=prod|debug` or `--prod`/`--debug`.
- **Built-in endpoints:** `/__aion/schema.proto`, `/healthz`, `/readyz`, `/metrics` (Prometheus), automatic `x-trace-id`/`traceparent` propagation (`ctx.get("trace_id")`), SSE streaming (`stream:true` on `#API`).
- **Security props:** `max_body:<bytes>` (default `2MB`), `timeout_ms:<ms>` (default `30000`), `cors:"https://a.com,https://*.b.com"`, `cors_env:"CORS_ORIGINS"` (or `AION_CORS_ORIGINS`), `cors_credentials:true`, `cors_headers:"..."`, `rate_limit:<max_reqs>`, `rate_window_ms:<ms>` (default `60000`), default headers (`X-Content-Type-Options`, `X-Frame-Options`, `Referrer-Policy`).
- **Static & runtime hardening:** `E_DYNAMIC_SQL` rejects dynamic SQL; `W_CFG_EXPOSURE` warns on secret `CFG.*` leaks; `aion/http` blocks SSRF to loopback/private/metadata IPs (`AION_HTTP_ALLOW_PRIVATE_NET=1` to opt out); `aion/fs` enforces root jailing by default to `AION_FS_ROOT` or current working directory (`AION_FS_ALLOW_UNJAILED=1` to opt out); `ERR(...)` / `? ERR(...)` inside `#FN` propagates cleanly as `AionResult` HTTP errors without panicking.

## 2. Nominal Enums (`#E`) & Data Models (`#M`) with Protobuf `@tag(N)`
```aion
#E_Role:ENUM{Admin, Member, Guest}
#M_User:User{id:str, uid:str, name:str[min_len:2, max_len:80], pts:i32[min:0, default:0], role:#E_Role[default:#E_Role.Member], bio:opt<str>[default:null]}
#M_Budget:Budget{id:str, category:str, limit:f64[min:0], spent:f64[min:0, default:0.0], tags:list<str>}
```
- `#E_*` enums are strictly nominal (`#E_Role.Admin`); raw string comparison emits `E_TYPE_MISMATCH`, invalid variants emit `E_UNKNOWN_ENUM_VARIANT`.
- Declarative constraints: `[min, max, min_len, max_len, pattern, default, tag]`. Enforced at runtime with `400 Bad Request` + automatic defaults on `#API` inputs.
- Explicit Protobuf field tags via `@tag(N)` or `[tag:N]` (e.g. `users_count:i32 @tag(24)`, defaults to `i + 1`). Duplicate/invalid tags emit `E_DUPLICATE_PROTO_TAG` / `E_INVALID_PROTO_TAG`. Full Proto3 binary encoding/decoding for `map<K,V>`, `u32`, `i64`/`u64`, and `#E_*` enums.
- **Proto3 zero-value parity (Web, Desktop, WASM, Android, iOS, Server):** Scalar and collection fields omitted on the wire automatically decode to their Proto3 defaults (`0` for `i32`/`u32`/`i64`/`u64`/`f64`, `false` for `bool`, `""` for `str`/`ts`/`#E_*`, `[]` for `bytes`/`list<T>`, `{}` for `map<K,V>`). `opt<T>` fields remain unset (`null`/`undefined`) to preserve `??` coalescing, and absent nested `#M_*` message references remain unset to match Proto3 message presence and prevent infinite recursion on self-referential models.
- Generate models automatically via `aion import <openapi|sql|proto> <input> [--out <file.aion>] [--url <base_url>]` and SQL DDL/migrations via `aion migrate <file.aion> [--dialect sqlite|postgres] [--from <old.aion>] [--out <file.sql>]`.

## 3. Middleware (`#MW`) & Request Context (`ctx`)
Must terminate with `-> NEXT` or `-> ERR(status, msg)`. Short-circuit fallible calls with `? ERR(status, msg)`.
```aion
#MW_auth:PIPE(ctx) {
  let tok = ctx.hdr("Authorization")
  let usr = auth.verify(tok, CFG.FB_PROJ_ID) ? ERR(401, "invalid_token")
  ctx.set("uid", usr.uid) -> NEXT
}
```
Built-in `ctx` methods: `ctx.hdr(name) -> str`, `ctx.get(key) -> any`, `ctx.set(key, val) -> void`, `ctx.param(name) -> str`, `ctx.query(name) -> str`, `ctx.raw_body() -> bytes`, `ctx.raw_body_str() -> str`, `ctx.form_field(name) -> str`, `ctx.file_bytes(name) -> bytes`, `ctx.file_name(name) -> str`, `ctx.file_content_type(name) -> str`, `ctx.has_file(name) -> bool`, `ctx.is_cancelled() -> bool`.

## 4. API Endpoints (`#API`) & Functions (`#FN`)
Supports `GET`, `POST`, `PUT`, `PATCH`, `DELETE`, Gin-style `:id` or `{id}` route params, optional middlewares, `IN{...}`, `OUT{#M_User | field:type | list<#M_Budget>}`, `in.<field>`, `$`-prefixed Mongo keys (`$inc`, `$set`), and `-> RET`.
```aion
#API_add_pts:#SRV_main.POST["/v1/pts", #MW_auth] IN{delta:i32} OUT{#M_User} {
  db.connect(CFG.MONGO_URI)
  db.upd("users", {uid:ctx.get("uid")}, {$inc:{pts:in.delta}}) -> RET
}

#API_get_budget:#SRV_main.GET["/v1/budgets/:id", #MW_auth] OUT{#M_Budget} {
  db.connect(CFG.MONGO_URI)
  db.find_one("budgets", {id:ctx.param("id"), uid:ctx.get("uid")}) -> RET
}

#FN_transform(raw:map<str,any>, rate:f64) -> #M_Prod {
  ... -> RET
}
```
- **Control flow in `#FN`/`#API`/`#MW`/`#JOB`/`#TASK`:** `let` / `let mut`, reassignment (`x = expr`), `if <bool> { ... } else { ... }`, `for item in list { ... }` / `for item, idx in list`, `break`, `continue`, unary `!expr`.

## 5. Backend `aion/std` & Pure Libraries (`aion/math`, `aion/validate`)
- **Strings & Encoding:** `TRIM`, `LOWER`, `UPPER`, `REPLACE`, `SPLIT`, `JOIN`, `CONTAINS`, `STARTS_WITH`, `ENDS_WITH`, `SUBSTR`, `PAD_LEFT`, `PAD_RIGHT`, `URL_ENCODE`, `URL_DECODE`, `BASE64_ENCODE(data: bytes|str) -> str`, `BASE64_DECODE(b64: str) -> bytes`, `CSV_PARSE`, `CSV_STRINGIFY`.
- **Collections & JSON:** `LEN`, `LIST_PUSH`, `SLICE`, `REVERSE`, `UNIQUE`, `PLUCK`, `GROUP_BY`, `KEYS`, `MERGE`, `JSON_PARSE(raw: str, #M_Model?) -> any | #M_Model`, `JSON_STRINGIFY(val: any) -> str` (both also available in client expressions `#ACT`/`#C`/UI handlers).
- **Dates & Regex:** `PARSE_DATE(value, fmt?) -> ts` (returns `0` on empty/invalid input), `DATE_PARSE`, `DATE_ADD`, `DATE_DIFF`, `DATE_PARTS`, `REGEX_MATCH(text, pattern) -> bool`, `REGEX_REPLACE(text, pattern, repl) -> str`, `REGEX_FIND(text, pattern) -> list<str>`.
- **Math:** `ROUND`, `ABS`, `FLOOR`, `CEIL`, `MIN`, `MAX`, `CLAMP`, `SQRT`, `POW`, `HYPOT`, `SIN`, `COS`, `TAN`, `ASIN`, `ACOS`, `ATAN`, `ATAN2`, `LN`, `LOG10`, `EXP`, `LERP`, `SIGN`, `RAD`, `DEG`, `PI`, `AVG`, `RAND`, `RAND_INT`.
- **System:** `SLEEP(ms) -> void` (cancellation-aware via `ctx.is_cancelled()`), `LOG(msg, level?) -> void` (writes `[AION][INFO|WARN|ERROR|DEBUG]` to `stderr`), `UID`, `NOW`.
- **`#USE "aion/math"`:** `#M_Vec2`, `#M_Vec3`, `#FN_remap`, `#FN_smoothstep`, `#FN_vec2*`, `#FN_vec3*`.
- **`#USE "aion/validate"`:** `#FN_is_email`, `#FN_is_url`, `#FN_is_uuid`, `#FN_is_phone`, `#FN_is_not_empty`, `#FN_is_positive`, `#FN_in_range`.

## 6. Scheduled Jobs (`#JOB`) & CLI Tasks (`#TASK`)
```aion
#JOB_sync:CRON[schedule:"30 12 */2 * *", overlap:skip, cancels:#JOB_inv] { ... }
#JOB_inv:EVERY[interval:"12h", overlap:cancel_prev] { ... }
#TASK_manual:CLI[flag:"--manual-sync", desc:"Run manual sync"] { ... }
```
- Use `ctx.is_cancelled()` inside loops for cooperative cancellation; `cancels:#JOB_other` or `cancels:"#JOB_a,#JOB_b"` cancels other running jobs on start.
- Invoke CLI tasks with `aion run app.aion --manual-sync`.
- For Hard Real-Time `#JOB:RT`, read `references/robotics_and_rt.md`.

## 7. Built-in Local SQLite (`#EXT:db = "aion/sqlite@1.0"`)
Works across Backend, Desktop (`rusqlite` IPC), Android (`SQLiteDatabase`), iOS (`SQLite3`), and `aion_sim` (in-memory). Optionally overridable with Turso/libSQL WASM via `aion ext install aion/sqlite`.
- `open(path:str) -> void` (auto-enables WAL mode + `synchronous=NORMAL` + 16MB cache)
- `exec(sql:str, params:list<any>) -> i32`
- `query(sql:str, params:list<any>) -> list<any>`
- `query_one(sql:str, params:list<any>) -> any`
- `query_page(sql:str, params:list<any>, page:i32, page_size:i32) -> map<str,any>` (`{ rows, total, page, page_size, total_pages, has_more }`)
- `tx_begin() -> void`, `tx_commit() -> void`, `tx_rollback() -> void`
- Errors: `not_connected`, `open_failed`, `sql_error`, `not_found`.

## 8. Standalone Server Packaging & `#TEST:API`
- `aion build server` (or MCP `aion_build_server`) packages into a zero-Rust `AIONBIN1` executable in `<100ms` (pass `--embed-web` to embed `build/web`, `--codegen-rust` for legacy Cargo codegen).
- Native in-memory API test with declarative `provide` effect handlers:
  ```aion
  #TEST_api:API {
    provide clock "2026-06-15T12:00:00Z"
    provide env "API_KEY" => "test_key"
    provide ext_once "pay.charge" => { "$err": "card_declined" }
    provide ext "pay.charge" => { ok: true, id: "tx_ok" }
    call POST "/v1/charge" { amount: 99.0 } => status 402
    call POST "/v1/charge" { amount: 99.0 } => status 200
  }
  ```
  - `provide ext` / `provide ext_once` overlays deterministic replies on `#EXT` aliases without touching unmocked functions.
  - `provide clock` fixes `NOW()` for that test block; `provide env` overrides `CFG.<KEY>` in-memory.
  - Run with `aion test <file.aion>` (or MCP `aion_test`).
