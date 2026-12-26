---
name: aion-language
description: >-
  Complete language specification, syntax reference, CLI, and MCP workflow for AION
  (AI-Oriented Native Full-Stack Language). Trigger automatically whenever the user
  mentions AION, `.aion` files, `aion_check`, `aion_create`, `aion_layout_tree`, or
  asks to build, scaffold, edit, check, or run an AION application.
---

# AION Language Reference & Agent Workflow

**AION** is a flat-graph, full-stack programming language compiled by a Rust toolchain (`aion` CLI + `aion` MCP server) installed globally on this machine.

## 1. Core Architectural Rules
0. **Mandatory AI-First Guidelines:** Always respect `DESIGN_GUIDELINES.md` and `ARCHITECTURE.md`. Always use explicit canonical `key:value` UI props (`w:`, `h:`, `r:`, `bg:`, `pad:`, `pad_x:`, `pad_y:`, `gap:`, `dir:col|row`, `justify:start|center|end|space_between|space_around`, `align:start|center|end|stretch`, `bind:`, `open:`, `initial:`), semantic IDs (`#M_User`, `#API_save`, `#S_total`, `#C_pct`, `#ACT_reset`, `#N_root` — never `#M0`, `#S0`, `#N0`), `#C` computed signals, `#ACT` named actions, atomic guard blocks, and `#CMP` flat components. Legacy positional UI arguments are deprecated (`W_POSITIONAL_UI_ARGS` with deterministic `UPSERT` `suggested_patch`; auto-rewritten by `aion fmt --write`).
1. **Zero Nesting (Flat Graph):** Never nest widget trees or top-level declarations. Every declaration is a top-level flat node identified by `#PREFIX_id` (`#CFG`, `#EXT`, `#USE`, `#SRV_main`, `#MW_auth`, `#M_Name`, `#API_id`, `#FN_id`, `#JOB_id`, `#TASK_id`, `#S_id`, `#C_id`, `#ACT_id`, `#CMP_Name`, `#N_id`).
2. **Single Contract (`#M`):** Data models generate Protobuf + typed backend/frontend contracts simultaneously.
3. **External Modules (`#EXT`):** Databases and third-party services are NEVER hardcoded in the language. Always call MCP tool `aion_inspect_ext` first to inspect exact available `#EXT` functions, argument types, and error codes.
4. **Mandatory `@err` Handler:** Every UI node (`#N`) that invokes `CALL(#API..., ...)` or an async `#EXT` function (directly, inside a block, or via `RUN(#ACT_...)`) MUST also declare `@err->...` (e.g. `@err->TOAST("Error")`), otherwise `aion_check` rejects it with `E_MISSING_ERR_HANDLER` (including a ready-to-apply `suggested_patch`). Calling server-only `#EXT` functions from UI emits `E_EXT_SERVER_ONLY`, and calling client-only `#EXT` functions from `#API`/`#MW`/`#FN` emits `E_EXT_CLIENT_ONLY`.
5. **Layout Safety & Strict Types:** Every UI tree is statically laid out with Taffy for `mobile` (`390x844`) and `desktop` (`1440x900`). Any child exceeding its non-scrollable container emits `E_UI_OVERFLOW` with `suggested_patch`. `MODAL`, `SW`, `visible`, and `if` guards require strict `bool` (never `0`/`1`), and `CANVAS` commands are statically schema-checked (`E_CANVAS_*`).
6. **Direct Client Networking (NEVER Create a Proxy Backend):** When building a Frontend, Web, Desktop, or Mobile app that talks to an existing external REST API, **ALWAYS** declare `#SRV_api:REMOTE[url:"...", auth:#S_token]` and call it directly from the client — **NEVER** create a local `#SRV_main:HTTP` server just to forward/proxy requests with `aion/http`. For local/compute-only Desktop apps (SQLite, filesystem, math, native dialogs), omit `#SRV` completely. Only declare `#SRV_main:HTTP` when the user explicitly needs a custom backend server.

## 2. Installed CLI & MCP Tools
> For full CLI flags (Android/iOS/Web/Windows builds, `aion dev android`, `aion ext install/sync`, `aion.toml` versioning, and Docker ARM64 deployment), read `references/deploy_and_cli.md`.

- **Core CLI (`aion`):** `aion create <name>`, `aion import <openapi|sql|proto> <input> [--out <file.aion>] [--url <base_url>]` (deterministically generates `#SRV_api:REMOTE`, `#E_*`, `#M_*` with exact `@tag(N)` for `.proto`, and `#API_*` from OpenAPI 3.x JSON, SQL DDL, or Proto3 `.proto` files/dirs), `aion migrate <file.aion> [--dialect sqlite|postgres] [--from <old.aion>] [--out <file.sql>]` (deterministically emits SQL DDL and additive `ALTER TABLE` migrations from `#M_*`), `aion check <file.aion> [--fix]`, `aion test <file.aion>` (executes `#TEST_*:UI` and `#TEST_*:API` blocks headlessly), `aion preview <file.aion> [--platform web|android|ios] [--mode render|capture|devices|command] [--viewport mobile|tablet|desktop|ipad] [--screen #N_scr] [--seed '{...}'] [--steps '[...]']`, `aion lsp` (stdio LSP server with diagnostics, go-to-definition, and hover), `aion fmt <file.aion> --write`, `aion patch <file.aion> <patch.json> --write`, `aion web <file.aion>`, `aion run <file.aion> [--prod|--debug] [--web-dir <dir>|--no-web]`, `aion conformance` (13-scenario cross-platform parity suite + interpreter/AOT backend parity), `aion build <web|android|ios|ipa|windows|desktop|macos|linux|server>`.
- **MCP Tools (`aion` server — 21 tools):**
  - `aion_create` (`{ name, dir? }`), `aion_inspect_ext` (`{ module_id?, version? }`), `aion_ext` (`{ action: "catalog" | "install" | "sync" | "checkout" | "build" | "new" | "unlink" | "export_repo", module?, template?, dir?, project_dir?, global?, install? }`) — Browse `ext-registry.json`, install external `#EXT` repos by short ID or GitHub URL, check out an external plugin repo in `go.work`-style editable mode (`checkout` -> edit source -> `build` hot-sync -> `unlink`), or scaffold new standalone `#EXT` repos (`new`). `aion_spec` (single-source-of-truth grammar & 16 primitives).
  - `aion_check` (`{ file_path? | source?, auto_fix?, write? }`) — Full compiler check returning structured JSON diagnostics + `suggested_patch`; `auto_fix: true` iteratively applies deterministic non-destructive fixes.
  - `aion_patch` (`{ file_path? | source?, patches, write?, write_path?, include_source?, include_ast? }`) — Lossless surgical transactional patching (preserves `//` comments and automatically routes `#ID` edits across `#USE` files) supporting `UPSERT`, `SET_PROP`, `APPEND_EVENT`, `REPLACE_EVENTS`, `RENAME_ID`, `DEL` (or AST `PatchOp`). Returns a compact token-saving payload (`touched_nodes`, `written_files`, `check_report`) when `write: true`.
  - `aion_layout_tree` (`{ file_path? | source?, viewport?: "mobile" | "desktop" }`) — Taffy layout boxes & overflow detection.
  - `aion_query` (`{ file_path? | source?, mode: "summary" | "refs" | "subtree" | "orphans", target?, root?, prefix?, file? }`) — Query large multi-file graphs without reading the full file.
  - `aion_sim` (`{ file_path? | source?, seed?, screen?, steps: [...], assert?: {...} }`) — Deterministic headless UI/SQLite state & event simulator.
  - `aion_preview` (`{ file_path? | source?, platform?: "web" | "android" | "ios", mode?: "render" | "capture" | "devices" | "command", viewport?: "mobile" | "tablet" | "desktop" | "ipad", theme?: "light" | "dark", screen?, seed?, steps?, output_path?, target_url?, device?, command? }`) — Preload state/screen, navigate steps, visualize changes as a deterministic SVG (all 16 primitives + Taffy layout + overflow overlay + device frames), capture live PNG screenshots (Chrome / `adb screencap` / `xcrun simctl`), or send live preload/nav/tap/change/reload commands to running `aion web` / `aion dev android` servers.
  - Platform builds: `aion_build_web`, `aion_build_android`, `aion_build_ios`, `aion_build_windows`, `aion_build_desktop` (Windows/macOS/Linux standalone `AIONBIN1` or `--codegen-rust`), `aion_build_server` (zero-Rust standalone `AIONBIN1` backend executable), `aion_build_esp32` (ESP-IDF C IoT/RT firmware for ESP32/C3/C6/S3), `aion_build_rt` (hardware-agnostic zero-heap C99 Hard Real-Time controller for `linux-rt` PREEMPT_RT/POSIX or `zephyr` RTOS), `aion_build_embedded` (bare-GPU `wgpu` + `taffy` + `Signals` UI executable without WebView).

## 3. Primitive & Composite Types
- Primitives: `i32`, `i64`, `u64`, `f64`, `str`, `bool`, `bytes`, `ts`, `void`, `any`
- Composites: `list<T>`, `map<K,V>`, `opt<T>` (unwrap safely with `expr ?? fallback`)
- Model & Enum references: `#M_User`, `#M_Budget`, `#E_Status` (`#E_Status:ENUM{Idle, Loading, Done, Error}`, variants referenced as `#E_Status.Idle`)
- External ABI struct: `@AuthUser`, `@MongoDoc` (defined in `#EXT` manifest `types`)

## 4. Node Syntax Reference

### Configuration & External Modules
```aion
#CFG:ENV{MONGO_URI, FB_PROJ_ID}
#EXT:db = "aion/mongo@1.2"
#EXT:auth = "aion/firebase-auth@2.0"
```
Access env vars in `#MW`/`#API` via `CFG.MONGO_URI`, `CFG.FB_PROJ_ID`.

### HTTP Server (`#SRV`) & Remote Cloud APIs (`#SRV:REMOTE`)
```aion
#SRV_main:HTTP[port:8080, proto:on, mode:debug]
#SRV_api:REMOTE[url:"https://api.example.com", auth:#S_token, headers:{"X-Company-ID": #S_cid, "X-Device-UUID": #S_uuid}, proto:on, on_401:#ACT_refresh_token]
#API_handshake:#SRV_api.POST["/pos/device/handshake", accept_status:[200, 403]] IN{...} OUT{#M_HandshakeRes}
#API_upload:#SRV_api.POST["/v1/files", multipart:true] IN{file:map<str, any>} OUT{ok:bool}
#API_pdf:#SRV_api.GET["/v1/cfdi/:id/pdf", response:"blob"] IN{id:str} OUT{bytes}
```
- `HTTP` mode: `debug` (default — prints Gin-style HTTP access logs with date, time, status, latency, client IP, method, and path) or `prod` (disables per-request terminal logs). Can be overridden at runtime with `AION_MODE=prod` / `AION_MODE=debug` or CLI flags `--prod` / `--debug`. Built-in endpoints: `/__aion/schema.proto`, `/healthz`, `/readyz`, `/metrics` (Prometheus), plus automatic `x-trace-id` / `traceparent` propagation (`ctx.get("trace_id")`) and SSE streaming (`stream:true` on `#API`). Supports built-in security props `max_body:<bytes>` (default `2MB`), `timeout_ms:<ms>` (default `30000`), `cors:"https://a.com,https://*.b.com"` (comma-separated origins & wildcard subdomains), `cors_env:"CORS_ORIGINS"` (or `AION_CORS_ORIGINS` env override), `cors_credentials:true`, `cors_headers:"..."`, `rate_limit:<max_reqs>`, and `rate_window_ms:<ms>` (default `60000`), plus default security headers (`X-Content-Type-Options`, `X-Frame-Options`, `Referrer-Policy`). `aion-checker` statically rejects dynamic SQL (`E_DYNAMIC_SQL`) and warns on secret `CFG.*` exposure (`W_CFG_EXPOSURE`); `aion/http` blocks SSRF to loopback/private/cloud-metadata IPs by default (`AION_HTTP_ALLOW_PRIVATE_NET=1` to opt out); `aion/fs` supports strict root jailing via `AION_FS_ROOT`; `aion ext install`/`sync` pins SHA-256 hashes in `aion.lock`.
- `REMOTE` mode: Declares an external cloud REST API consumed directly from the client (Web / Windows `.exe` / mobile) with **zero local backend or open localhost ports**. `auth` is optional and accepts either a signal reference (`auth:#S_token`, sent as `Authorization: Bearer <token>`) or an interpolated header string (`auth:"Bearer {#S_token}"`). `#API` endpoints targeting a `REMOTE` server omit the `{ ... }` body (e.g. `#API_dash:#SRV_api.GET["/v1/dashboard"] OUT{#M_Dash}`).

### Middleware (`#MW`)
Must terminate with `-> NEXT` or `-> ERR(status, msg)`. Short-circuit fallible calls with `? ERR(status, msg)`.
Built-in `ctx` methods: `ctx.hdr(name) -> str`, `ctx.get(key) -> any`, `ctx.set(key, val) -> void`, `ctx.param(name) -> str`, `ctx.query(name) -> str`, `ctx.raw_body() -> bytes`, `ctx.raw_body_str() -> str`, `ctx.form_field(name) -> str`, `ctx.file_bytes(name) -> bytes`, `ctx.file_name(name) -> str`, `ctx.file_content_type(name) -> str`, `ctx.has_file(name) -> bool`, `ctx.is_cancelled() -> bool`.
Built-in SDK `#EXT` modules (4 core local primitives): `aion/http@1.0`, `aion/fs@1.0`, `aion/crypto@1.0`, `aion/sqlite@1.0` (local `.db` files; optionally overridable per-project with Turso/libSQL WASM via `aion ext install github.com/GrupoEHO/aion-ext-sqlite`). All other `#EXT` modules (e.g. `aion/dotenv@1.0` via `aion ext install github.com/GrupoEHO/aion-ext-dotenv`, `aion/mongo@1.2`, `aion/firebase-auth@2.0`) are external WebAssembly plugins installed into `./.aion/ext/` or `~/.aion/ext/` (always call `aion_inspect_ext` to inspect exact signatures).
```aion
#MW_auth:PIPE(ctx) {
  let tok = ctx.hdr("Authorization")
  let usr = auth.verify(tok, CFG.FB_PROJ_ID) ? ERR(401, "invalid_token")
  ctx.set("uid", usr.uid) -> NEXT
}
```

### Reusable Backend Functions (`#FN`), Control Flow, Scheduled Jobs (`#JOB`), and CLI Tasks (`#TASK`)
- **Flat functions:** `#FN_transform(raw:map<str,any>, rate:f64) -> #M_Prod { ... -> RET }` (invoked directly as `#FN_transform(item, 1.16)`).
- **Control flow in `#FN`/`#API`/`#MW`/`#JOB`/`#TASK`:** `let` / `let mut`, variable reassignment (`x = expr`), `if <bool> { ... } else { ... }`, `for item in list { ... }` (or `for item, idx in list`), `break`, `continue`, unary `!expr`.
- **Backend `aion/std` helpers:** `TRIM`, `LOWER`, `UPPER`, `REPLACE`, `SPLIT`, `JOIN`, `CONTAINS`, `STARTS_WITH`, `ENDS_WITH`, `SUBSTR`, `PAD_LEFT`, `PAD_RIGHT`, `URL_ENCODE`, `URL_DECODE`, `BASE64_ENCODE`, `BASE64_DECODE`, `CSV_PARSE`, `CSV_STRINGIFY`, `LEN`, `LIST_PUSH`, `SLICE`, `REVERSE`, `UNIQUE`, `PLUCK`, `GROUP_BY`, `KEYS`, `MERGE`, `DATE_PARSE`, `DATE_ADD`, `DATE_DIFF`, `DATE_PARTS`, `ROUND`, `ABS`, `FLOOR`, `CEIL`, `MIN`, `MAX`, `CLAMP`, `SQRT`, `POW`, `HYPOT`, `SIN`, `COS`, `TAN`, `ASIN`, `ACOS`, `ATAN`, `ATAN2`, `LN`, `LOG10`, `EXP`, `LERP`, `SIGN`, `RAD`, `DEG`, `PI`, `AVG`, `RAND`, `RAND_INT`, `JSON_PARSE`, `JSON_STRINGIFY`, `REGEX_MATCH(text, pattern) -> bool`, `REGEX_REPLACE(text, pattern, repl) -> str`, `REGEX_FIND(text, pattern) -> list<str>`, `SLEEP(ms) -> void` (cancellation-aware: aborts early if `ctx.is_cancelled()` becomes `true`), `LOG(msg, level?) -> void` (writes `[AION][INFO|WARN|ERROR|DEBUG] <msg>` to `stderr` so `stdout` JSON stays clean), `UID`, `NOW`.
- **Standard Libraries (`#USE "aion/math"`, `#USE "aion/validate"`, & `#USE "aion/robotics"`):** Built-in pure-AION libraries (zero `#EXT`). `aion/math` provides `#M_Vec2`, `#M_Vec3`, `#FN_remap`, `#FN_smoothstep`, `#FN_vec2*`, and `#FN_vec3*`. `aion/validate` provides `#FN_is_email`, `#FN_is_url`, `#FN_is_uuid`, `#FN_is_phone`, `#FN_is_not_empty`, `#FN_is_positive`, and `#FN_in_range`. `aion/robotics` (100% zero-heap & RT-safe for `#JOB:RT`) provides `#M_Pose3D`, `#M_Pose2D`, `#M_Quat`, `#M_PidState`, `#M_ScaraJoints`, `#M_PumaJoints`, `#M_QuadMixer`, `#M_WheelVel`, `#M_MecanumVel`, `#M_Kalman1D`, `#FN_pid_step`, `#FN_slew_limit`, `#FN_comp_filter`, `#FN_kalman_1d_step`, `#FN_wrap_angle`, `#FN_joint_limit_clamp`, `#FN_traj_cubic`, `#FN_traj_quintic`, `#FN_traj_trapezoid`, `#FN_euler_to_quat`, `#FN_quat_norm`, `#FN_quat_mul`, `#FN_quat_slerp`, `#FN_quat_to_euler`, `#FN_scara_fk`/`#FN_scara_ik`, `#FN_puma_fk`/`#FN_puma_ik`, `#FN_diff_drive_ik`/`#FN_diff_drive_fk`, `#FN_mecanum_ik`, `#FN_quad_mix_x`, and `#FN_in_geofence`.
- **Scheduled & Hard Real-Time jobs:** `#JOB_sync:CRON[schedule:"30 12 */2 * *", overlap:skip, cancels:#JOB_inv] { ... }`, `#JOB_inv:EVERY[interval:"12h", overlap:cancel_prev] { ... }` (check `ctx.is_cancelled()` inside loops for cooperative cancellation; optional `cancels:#JOB_other` or `cancels:"#JOB_a,#JOB_b"` cancels other running `#JOB`s when this job starts), or hard real-time control loops `#JOB_ctrl:RT[hz:1000, deadline_us:500, watchdog_ms:5, core:1, priority:20, max_misses:3, on_fault:#FN_estop] { ... }` (statically verified by `aion-checker` for zero heap allocations `E_RT_HEAP_ALLOC`, zero blocking/non-`rt_safe` calls `E_RT_BLOCKING_CALL`, bounded execution `E_RT_UNBOUNDED_LOOP`, and mandatory `on_fault` E-STOP handler `E_RT_MISSING_FAULT_HANDLER`; supports persistent zero-heap `#S_*` state reads/mutations (`i32`/`i64`/`u64`/`f64`/`bool`/`#E_*`/fixed `#M_*`) and RT cycle clock `ctx.tick()`/`ctx.dt_s()`/`ctx.overruns()`; compiled to zero-warning C99 with per-job SPSC lock-free Seqlock shared memory (`aion_rt_shm.h`: `AionRtTelem` + `AionRtCmd`) + single-owner `/dev/watchdog` Magic Close `'V'` in `aion_build_rt` (`linux-rt` PREEMPT_RT/POSIX & `zephyr` RTOS) or pinned FreeRTOS tasks with `vTaskDelayUntil` + `esp_task_wdt` in `aion_build_esp32`; benchmarked natively with `aion rt bench` (separate `exec_*` and real OS wakeup `jitter_*` percentiles), inspected live over SHM with `aion rt monitor`, and deterministically stepped in `aion_sim` via `{ "rt_step": "#JOB_ctrl", "ticks": N, "inject_elapsed_us": [...] }` asserting `rt_ticks`/`rt_faults`/`rt_overruns`/`rt_time_us`).
- **CLI tasks:** `#TASK_manual:CLI[flag:"--manual-sync", desc:"..."] { ... }` invoked via `aion run app.aion --manual-sync`.

### Nominal Enums (`#E`) & Data Models (`#M`) with Constraints/Defaults
```aion
#E_Role:ENUM{Admin, Member, Guest}
#M_User:User{id:str, uid:str, name:str[min_len:2, max_len:80], pts:i32[min:0, default:0], role:#E_Role[default:#E_Role.Member], bio:opt<str>[default:null]}
#M_Budget:Budget{id:str, category:str, limit:f64[min:0], spent:f64[min:0, default:0.0], tags:list<str>}
```
- `#E_*` enums are strictly nominal (`#E_Role.Admin`); comparing or assigning a raw string emits `E_TYPE_MISMATCH`, and referencing an invalid variant emits `E_UNKNOWN_ENUM_VARIANT`.
- `#M` and `#API` `IN{...}` fields support declarative constraints `[min, max, min_len, max_len, pattern, default, tag]` and explicit Protobuf field tags via `@tag(N)` or `[tag:N]` (e.g. `users_count:i32 @tag(24)`, falling back to `i + 1` when omitted), plus full Protobuf binary encoding/decoding for `map<K,V>` (`repeated MapEntry { key = 1; value = 2; }`) and 64-bit `i64`/`u64` varints. Constraints are statically verified by `aion-checker` (including `E_DUPLICATE_PROTO_TAG` / `E_INVALID_PROTO_TAG`) and enforced at runtime with `400 Bad Request` + automatic defaults on `#API` inputs. Fields with `opt<T>` or `default:` are optional when constructing `#M` objects or calling `#API`.

### API Endpoints (`#API`)
Supports `GET`, `POST`, `PUT`, `PATCH`, `DELETE`, Gin-style `:id` or `{id}` route params, optional middlewares, `IN{...}`, and `OUT{#M_User}` (or `OUT{field:type}` / `OUT{list<#M_Budget>}`). Return with `-> RET`. Access input fields via `in.<field>`. MongoDB `$`-prefixed keys like `$inc`, `$set` are valid object keys.
```aion
#API_add_pts:#SRV_main.POST["/v1/pts", #MW_auth] IN{delta:i32} OUT{#M_User} {
  db.connect(CFG.MONGO_URI)
  db.upd("users", {uid:ctx.get("uid")}, {$inc:{pts:in.delta}}) -> RET
}

#API_get_budget:#SRV_main.GET["/v1/budgets/:id", #MW_auth] OUT{#M_Budget} {
  db.connect(CFG.MONGO_URI)
  db.find_one("budgets", {id:ctx.param("id"), uid:ctx.get("uid")}) -> RET
}
```

### Reactive State (`#S`), Computed Signals (`#C`), Named Actions (`#ACT`), and Flat Components (`#CMP`)
```aion
#S_total:i32 = 10
#S_left:i32 = 10
#S_running:bool = false
#C_pct:f64 = #S_left * 100 / #S_total

#ACT_reset {
  #S_running = false;
  #S_left = #S_total
}

#CMP_StatBadge(label:str, value:str) {
  #N_box:FLEX[dir:col, justify:center, align:center, gap:4, pad:10, bg:#FFFFFF, r:10, w:150, h:64]{#N_lbl, #N_val}
  #N_lbl:TXT[size:12, weight:600, color:#64748B]{"{label}"}
  #N_val:TXT[size:18, weight:700, color:#0F172A]{"{value}"}
}
```
- `#C_*` computed signals are read-only and auto-recomputed on source changes; assigning to them emits `E_READONLY_SIGNAL`.
- `#ACT_*` actions support optional typed parameters (`#ACT_select(id:str, tab:#E_Tab) { #S_sel = id; #S_tab = tab }`) invoked by reference via `RUN(#ACT_reset)` or `RUN(#ACT_select, item.id, #E_Tab.Detail)` (never AST-inlined into bundle call sites), plus local variables (`let` / `let mut` / local reassignment), `if`/`else`, and `for item [, idx] in <list_expr> { ... }` loops without intermediate re-renders or JS↔WASM crossings. Writing `"{#S_var}"` inside non-template action strings emits `W_UNINTERPOLATED_STRING` suggesting `TO_STR(...)` + `+`.
- `opt<T>` values cannot be assigned directly to `T`; unwrap with the null-coalescing operator `??` (`#C_name:str = #S_nick ?? "Anon"`).
- **Design tokens (`#THEME`):** Declare light/dark tokens once (`#THEME[mode:#S_dark]{primary:#2563EB | #60A5FA, surface:#FFFFFF | #1E293B, text:#0F172A | #F8FAFC}`) and reference them anywhere as `theme.primary`, `theme.surface`, `theme.text` (statically checked via `E_UNKNOWN_THEME_TOKEN` and lowered reactively across Web, Android, iOS, Desktop, Embedded, and `aion_sim`).
- **Native tests (`#TEST`):** Embed deterministic `#TEST_flow:UI { tap #N_btn; change #N_inp = "Ana"; assert #S_ok }` and in-memory `#TEST_api:API { call POST "/v1/users" { name: "Ana" } => status 200 }` blocks directly in `.aion` files and run them with `aion test <file.aion>`.
- Atomic guard blocks run multiple actions under a single guard check: `@tick if #S_running && #S_left == 0 -> { BEEP(); NOTIFY("Done", "0s"); #S_running=false }`.
- `#CMP_*` components support optional default parameter values (`bg:str = #2563EB`), `#SLOT` for forwarding instance children `{#N_a, #N_b}` or `SEL` options `{"val|Label", ...}`, optional named `#SLOT_<param>` slots bound via `NodeRef` props (e.g. `footer:#N_footer`, omitted when defaulted to `""`), and automatic `@change` forwarding to single inner `INP`/`SEL`/`SW` widgets. They are instantiated flat (`#N_b1:CMP_StatBadge[label:"Left", value:"{#S_left}s", accent:#22C55E]`) and expanded deterministically without ID collisions; color/style props accept both `color:accent` / `color:{accent}` inside `#CMP` and reactive signals (`bg:#S_badge_bg`, `color:#C_status_color`).
- **Built-in Standard UI library (`#USE "aion/ui"`):** Opt-in, zero-download frontend component kit shipped inside the `aion` binary (100% pure AION `#CMP_*` over the 16 frozen base primitives, portable across Web/Android/iOS; omitted in backend-only/CLI projects):
  - Buttons: `UiBtn`, `UiBtnTonal`, `UiBtnOutlined`, `UiBtnGhost`, `UiBtnDanger`, `UiBtnGradient`, `UiIconBtn`, `UiFab` (all support `hover_bg`, `disabled`, custom `bg`/`color`/`r`/`w`/`h`)
  - Inputs & Selectors: `UiTextField`, `UiOutlinedField` (Flutter/Material floating `label` + `focus_border`), `UiDateField` (`INP[type:date]`), `UiSliderField` (`INP[type:range, min, max, step]`), `UiDropdown` (options via `{...}`), `UiSearchSelect` (searchable dynamic `options:#S_list`), `UiSwitchTile`
  - Chips, Badges & Feedback: `UiChip`, `UiIconChip`, `UiBadge`, `UiAlert`, `UiAvatar`
  - Surfaces, Layout & Dialogs: `UiAppBar`, `UiBottomNav`, `UiPage` (fluid `w:100%, max_w:960, center:true, pad_mobile:16, pad_desktop:24, scroll:true`), `UiCenteredView` (centered login/empty layouts with mobile padding), `UiSectionCard` (header title + subtitle + `actions` slot + body), `UiFormRow` (2-col desktop / 1-col mobile aligned form row), `UiModalForm` (dialog with scrollable body and right-aligned `footer` slot), `UiResponsiveRow` (`dir_mobile:col, dir_desktop:row, w:100%`), `UiKpiGrid` (`cols_mobile:2, cols_desktop:4`), `UiCardGrid` (virtualized `LIST` grid bound to `#S_list`), `UiCard` (`pad`, `gap`, `justify`, `align`, `title_color`, `shadow`), `UiStatCard`, `UiListTile`, `UiAccordion`, `UiEmptyState`, `UiDialog`, `UiBottomSheet` (`MODAL[sheet:bottom, anim:fade]`), `UiDrawer` (`MODAL[sheet:right, anim:fade]`), `UiDivider`, `UiSpacer`
  - Desktop Workspace: `UiSidebar` (`title`, optional `logo:#N_logo`, optional `footer:#N_footer`, `justify:start|space_between`, `w_desktop:240, w_mobile:100%, scroll:true`), `UiToolbar` (`wrap:true`), `UiTabs` (`wrap:true`), `UiDataTable` (elevated scrollable table surface with header bar + optional `scroll_x:true` + `#SLOT` for columns and `LIST` rows)
- `FLEX` supports named container styling (`dir`, `dir_mobile`, `dir_tablet`, `dir_desktop`, `cols`, `cols_mobile`, `cols_tablet`, `cols_desktop`, `stack:true`, `top`/`right`/`bottom`/`left`/`z`, `justify`, `align`, `gap`, `pad`, `pad_x`, `pad_y`, `pad_mobile`, `pad_tablet`, `pad_desktop`, `center:true`, `scroll_x:true`, `min_w`, `bg`, `bg_end`, `grad_dir:row|col|diag`, `r`, `border`, `border_w`, `shadow:none|sm|md|lg`, `opacity`, `blur`, `anim:none|fade|slide_up|slide_left|scale`, `anim_ms`, `skeleton:#S_bool`, `w`, `h`, `w_mobile`, `w_tablet`, `w_desktop`, `wrap`, `max_w`, `grow`, `scroll`) — never use `ROOT` as a card/dialog container. Aesthetic layout lints (`W_UI_FLUSH_TO_EDGE`, `W_UI_UNCENTERED_MAX_W`, `W_UI_ROW_UNALIGNED`, `W_UI_ZERO_GAP_CONTROLS`) emit warnings with deterministic `suggested_patch` fixes for `aion_autofix`. Tablet breakpoint applies between `600px` and `1100px`.
- **Client media, files & canvas export (`aion/std`):** `PICK_FILE(accept?) -> map<str,any>` and `PICK_FILES(accept?) -> list<map<str,any>>` open the native file picker across Web, Desktop, Android, and iOS returning `{ name, mime, bytes }`; `CANVAS_TO_PNG(#N_canvas) -> bytes` exports a `CANVAS` (e.g. signature pad) to PNG bytes; `DOWNLOAD(data, filename?, mime?)` saves/downloads binary blobs (`application/pdf`, `application/xml`, `application/zip`, `text/csv`, PNGs). `ROUTER` automatically syncs with Web URL hash/history (`window.history.pushState` / `popstate` / `hashchange`) and maps hash query params (`#/<slug>?param=val`) to `#S_*` signals. Web builds auto-generate `manifest.webmanifest` + offline-first `sw.js`, spill large `@persist` signals (>256 KB) to `IndexedDB`, and emit ARIA semantics (`role="dialog"` + focus trap on `MODAL`, `role="navigation"` on `NAV`, `role="switch"` on `SW`, `role="listbox"` + arrow/Enter keys on `LIST`).
- `BTN` supports `border`, `border_w`, `focus_border`, `shadow:none|sm|md|lg`, `hover_bg`, `active_bg`, `bg_end`, `grad_dir:row|col|diag`, `disabled:#S_bool`, `opacity`, `pad_x`, `pad_y`, and reactive colors (`bg:#C_tab_bg`, `bg:theme.primary`).
- **Computed signals (`#C_*`) & UI `aion/std` helpers:** ternary `cond ? a : b`, `SUM(#S_list, "field"?)`, `SUM_WHERE(#S_list, "sum_field", "where_field", val)`, `COUNT(#S_list)`, `COUNT_WHERE(#S_list, "where_field", val)`, `FILTER(#S_list, "where_field", val)`, `FILTER_CONTAINS(#S_list, "field", query)`, `SORT_BY(#S_list, "field", "asc"|"desc")`, `MIN(a, b)`, `MAX(a, b)`, `CLAMP(val, lo, hi)`, `ABS(n)`, `FLOOR(n)`, `CEIL(n)`, `ROUND(n, dec?)`, `TO_INT(v)`, `TO_FLOAT(v)`, `TO_STR(v)`, `TRIM(s)`, `LOWER(s)`, `UPPER(s)`, `LEN(v)`, `CONTAINS(h, n)`, `MAP_GET(map, key, default?)`, `FMT_TIME(secs)`, `FMT_MONEY(amt, sym?)`, `FMT_DATE(iso_or_ts, fmt?)`, `CLIPBOARD(text)`.
- `TXT` supports `wrap:true` (multiline), `ellipsis:true` (single-line truncation, including inside dynamic `LIST` rows), `align:left|center|right`, `letter_spacing`, `line_height`, `italic:true`, `underline:true`, `strike:true`, `opacity`, `w`, `max_w`, `w_mobile`, `w_desktop`, dotted signal interpolations (`{#S_dash.total_active_modules}`), Proto3 missing-field safety (`{item.campo}` -> `""` or `{item.campo ?? 0}`), and inline pure formatters (`{FMT_MONEY(item.total ?? 0.0, "$")}`, `{ROUND(item.pct ?? 0.0, 1)}%`).

### UI Nodes (`#N`) — 16 Frozen Base Primitives + External Libraries
Any widget outside these 16 direct primitives **must** come from an external library:
- **Pure-AION UI library & Scoped Flat Modules:** `#USE "libs/my_components.aion"` (unscoped flat-graph include) or `#USE:<ns> "screens/pos.aion"` (scoped flat module: deterministically prefixes all internal IDs `#N_*`/`#S_*`/`#C_*`/`#ACT_*`/`#M_*`/`#E_*`/`#API_*`/`#FN_*`/`#TEST_*` with `<ns>_` while leaving shared global references untouched, enabling collision-free parallel multi-agent screens and multi-instance file reuse).
- **Native `#EXT` UI widget:** `#EXT:charts = "aion/charts@1.0"` (10 chart types with configurable `TXT` labels across Web, Desktop, Android, and iOS) or `#EXT:maps = "aion/maps@1.0"` then `#N_map:maps.MapView[320,240,19.43,-99.13]{}` (verified against the `#EXT` manifest `widgets` section).

The 16 frozen base primitives (zero nesting, canonical `key:value` syntax — legacy positional tuples emit `W_POSITIONAL_UI_ARGS`):
- `ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_main}` — Top-level root container (`100%, 100%`; also supports `pad:16`). Never nest `ROOT` inside `MODAL` or cards.
- `FLEX[dir:col|row, justify:start|center|end|space_between|space_around, align:start|center|end|stretch, gap:12, scroll:true?]{#N_a, #N_b}` — Flexbox container with optional card & responsive props (`pad`, `pad_x`, `pad_y`, `bg`, `r`, `border`, `shadow:none|sm|md|lg`, `w`, `h`, `w_mobile`, `w_desktop`, `dir_mobile`, `dir_desktop`, `wrap`, `max_w`, `grow`).
- `NAV[w:100%, h:56, bg:#0F172A, pad_x:16?]{#N_tab1, #N_tab2}` — Horizontal navigation bar.
- `ROUTER[initial:#N_screen1, grow:1?, w?, h?]{#N_screen1, #N_screen2, ...}` — Multi-screen container (shows ONLY the active screen; switches live via `@tap->NAV(#N_screen2)` without restarting or creating extra servers). Can be nested inside `FLEX[dir:row]` (e.g. persistent sidebar + `ROUTER[grow:1]`) and sizes child screens to its parent's remaining width/height.
- `LIST[dir:col|row, gap:8, bind:#S_list?, noscroll:true?]{#N_row}` — Scrollable list container. When bound to a `list<#M>` signal `#S_list`, dynamically repeats `#N_row` for every element exposing `{item.field}` and `index`. Optional `swipe_start:#N_actions` (swipe right reveals leading actions) and `swipe_end:#N_actions` (swipe left reveals trailing actions) on dynamic vertical lists: `#N_actions` is a `FLEX` of `BTN`/`ICON`/`TXT` rendered per row, sharing `item`/`index`, so `@tap` handlers on its buttons act on that row (e.g. `@tap->REMOVE(#S_list, index)`). Works on web, Android and iOS.
- `TXT[size:16, weight:600, color:#0F172A]{"Text with {#S_val}, {#C_pct}, or {item.field}"}` — Reactive text label.
- `INP[w:240, h:44, r:8, bg:#FFFFFF, bind:#S_bound]{"Placeholder..."}` — Text input bound to mutable signal `#S_bound` (value coerced to `i32`/`f64`/`str`). Supports `type:password|email|number`, `multiline:true` (`<textarea>`), `color:`, `placeholder_color:`, `border:`, `focus_border:#HEX` (border/label color on focus), `label:"..."` (opt-in Flutter/Material floating label), `debounce_ms:150` (opt-in input debounce for live search/filtering over large lists), and `visible:#S_bool`.
- `SEL[w:240, h:44, r:8, bg:#FFFFFF, bind:#S_bound, options:#S_list?, value_field:"id"?, label_field:"name"?, searchable:true?]{"MXN|Peso MXN", "USD|Dolar USD"}` — Native dropdown or searchable combobox (`searchable:true`, handles hundreds/thousands of items via Web popover, Android `AlertDialog`+`ListView`, iOS `.sheet`+`List`). Supports static options or dynamic `list<T>` signals (`options:#S_list`, `value_field`, `label_field`), `placeholder:`, `color:`, `border:`, and `visible:#S_bool`. Selecting writes `value` into `#S_bound` and fires `@change` (and `@tap`) handlers. **Use `SEL` instead of faking dropdowns with BTN + ROUTER.**
- `SW[w:52, h:30, off:#CBD5E1, on:#2563EB, bind:#S_enabled] @change->...` — Native boolean toggle switch (`#S_enabled:bool`).
- `IMG[w:120, h:120, r:12, fit:cover|contain]{"https://..." | "{#S_url}"}` — Image widget with rounded corners and fit mode.
- `ICON[size:24, color:#0F172A]{"home" | "pack:name" | "{#S_icon}"}` — Vector icon widget (24×24 stroke SVG rendered natively on Web/WASM, Android `Path`, and SwiftUI `Shape`). Includes ~65 built-in `aion/std` icons (`home`, `menu`, `back`, `add`, `edit`, `trash`, `search`, `settings`, `play`, `pause`, `stop`, `clock`, `timer`, `user`, `bell`, `star`, `heart`, `wallet`, `chart`, etc.) plus custom/third-party icon packs via `#EXT` manifests (`"icons": { ... }`) referenced as `"alias:name"`.
- `CANVAS[w:350, h:360, bg:#0F172A, bind:#S_cmds] @tap->... @drag->... @hover->...` — Hardware-accelerated vector & pixel-by-pixel drawing canvas (Web `<canvas>` HiDPI, Android `Canvas`, iOS SwiftUI `Canvas`/Metal). Bound to `#S_cmds:list<map<str,any>>`; `@tap`/`@drag`/`@hover` expose local coordinates `item.x` and `item.y`. Valid command schemas (always use `op:`): `{op:"rect", x, y, w, h, r?, fill?, stroke?, sw?}`, `{op:"circle", cx, cy, r, fill?, stroke?, sw?}`, `{op:"arc", cx, cy, r, start, sweep, fill?, stroke?, sw?}`, `{op:"line", x1, y1, x2, y2, stroke?, sw?}`, `{op:"path", pts, closed?, fill?, stroke?, sw?}`, `{op:"text", x, y, text, size?, color?, weight?}`, `{op:"pixel", x, y, color, size?}`, `{op:"pixels", pts, size?, color?}`.
- `PROG[w:240, h:10, r:5, track:#E2E8F0, fill:#2563EB, bind:#C_pct]` — Linear progress bar (`0..100`).
- `RING[size:160, thickness:14, track:#E2E8F0, fill:#2563EB, bind:#C_pct]` — Circular progress ring (`0..100`, animated on Web/Android/iOS).
- `MODAL[open:#S_open]{#N_dialog}` — Full-screen modal overlay shown while `#S_open` (`bool`) is `true`. Style `#N_dialog` as a `FLEX[dir:col, pad:20, bg:#FFFFFF, r:12, w:300, h:170]{...}` card.
- `BTN[w:140, h:44, r:8, bg:#2563EB]{#N_label} @tap->... @err->...` — Interactive button.

### Multi-Screen Navigation Rule (IMPORTANT)
**NEVER** create multiple `#SRV` servers or multiple `.aion` apps for separate screens. Use **ONE `#N_router:ROUTER[initial:#N_scr_budget]{#N_scr_budget, #N_scr_cards}`** switched from `NAV` buttons via `@tap->NAV(#N_scr_cards)` (omit `#SRV` for local/compute apps, use `#SRV_api:REMOTE` for external REST APIs, or a single `#SRV_main:HTTP` only when implementing a custom backend):
```aion
#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:#F8FAFC]{#N_shell}
#N_shell:FLEX[dir:col, justify:start, align:stretch, gap:0]{#N_nav, #N_router}
#N_nav:NAV[w:100%, h:56, bg:#0F172A]{#N_tab_budget, #N_tab_cards}
#N_router:ROUTER[initial:#N_scr_budget]{#N_scr_budget, #N_scr_cards}
#N_tab_budget:BTN[w:120, h:36, r:6, bg:#2563EB]{#N_lbl_budget} @tap->NAV(#N_scr_budget)
#N_tab_cards:BTN[w:120, h:36, r:6, bg:#334155]{#N_lbl_cards} @tap->NAV(#N_scr_cards)
#N_lbl_budget:TXT[size:14, weight:600, color:#FFFFFF]{"Presupuesto"}
#N_lbl_cards:TXT[size:14, weight:600, color:#FFFFFF]{"Tarjetas"}
#N_scr_budget:FLEX[dir:col, justify:start, align:center, gap:16, pad:16]{#N_title_budget}
#N_title_budget:TXT[size:20, weight:700, color:#0F172A]{"Pantalla Presupuesto"}
#N_scr_cards:FLEX[dir:col, justify:start, align:center, gap:16, pad:16]{#N_title_cards}
#N_title_cards:TXT[size:20, weight:700, color:#0F172A]{"Pantalla Tarjetas"}
```

### UI Event Handlers, Opt-in Persistence & Sensitive Data
- **Persistence is strictly opt-in (`@persist`)** across Web (`localStorage`), Android (`SharedPreferences`), and iOS (`UserDefaults`): only `#S_*` signals marked `@persist` are stored on-device (`aion web` Hot Restart clears them). Unmarked `#S_*` signals stay in-memory only.
- **Sensitive signals (`@sensitive`):** Mark credentials, tokens, passwords, PINs, or secrets with `@sensitive` (`#S_token:str = "" @sensitive`). Combining `@sensitive` with `@persist` is a compiler error (`E_SENSITIVE_PERSIST`); unmarked password/auth/secret signals emit `W_UNMARKED_SENSITIVE_SIGNAL`; interpolating `@sensitive` in `TOAST`/`NOTIFY` emits `W_SENSITIVE_EXPOSURE`. Live debug tools (`aion web`) mask `@sensitive` values (`••••••••`).
- **Multiple handlers per event are all executed in order**, so a node may chain several actions:
  `@tap->#S_tasa=0.055 @tap->#S_total=#S_monto*#S_tasa @tap->TOAST("Listo")`
- Local expressions run on the client without a backend: `+ - * /`, comparisons, ternary (`cond ? a : b` with strict `bool` condition), string concatenation (`"Total " + #S_total`).
- Conditional rendering on any UI node via `visible:#S_bool`, `visible:#C_bool`, or boolean expressions (including per-row `item` expressions inside `LIST`, e.g. `visible:item.uid != #S_uid && LOWER(item.email) != #S_email_norm`). When `visible` evaluates to `false`, Taffy applies `Display::None` to collapse height dynamically.
- Sequential `CALL(...)`: if `CALL` fails, `@err` runs and remaining chained actions in the same event (`NAV`, `TOAST`) are aborted.
- Apps can be 100% local (no `#SRV`/`#API`): use `SEL`, `INP`, `#S_x=expr`, `#C_y=expr`, `#ACT_z`, `PUSH`, `REMOVE`, `TOAST`, `NAV`.
- Note: non-interactive containers (`FLEX`/`ROOT`/`NAV`) never intercept taps, so a `BTN` with `FLEX`/`TXT` children is always clickable.
- **Local SQLite on Desktop, Android, iOS, Backend & `aion_sim` (`#EXT:db = "aion/sqlite@1.0"`):** UI events (`@init`, `@tap`, `#ACT_*`) can call `db.open("app.db")` (auto-enables WAL mode + `synchronous=NORMAL` + 16MB cache), `db.exec("CREATE TABLE IF NOT EXISTS ...", [])`, `db.exec("INSERT INTO ... VALUES (?, ?)", [#S_a, #S_b])`, `#S_rows = db.query("SELECT ...", [])` / `db.query_one(...)`, `#S_page = db.query_page("SELECT ...", [], page, page_size)` (returns `{ rows, total, page, page_size, total_pages, has_more }`), and `db.tx_begin()`/`db.tx_commit()`/`db.tx_rollback()`. Compiles 100% natively to Desktop (`rusqlite` over concurrent native IPC), Android `SQLiteDatabase`, iOS `SQLite3`, and executes in-memory inside `aion_sim`.
- **Native Desktop OS Bridge (`#EXT:desk = "aion/desktop@1.0"` + `#EXT:fs = "aion/fs@1.0"` + `#EXT:upd = "aion/updater@1.0"`):** In desktop apps (`aion build desktop [--installer] [--sign-identity <id>] [--bundle-id <id>]` / `aion_build_desktop`), UI events and `#ACT_*` blocks can invoke `desk.open_file(title, exts?) -> str`, `desk.open_files(title, exts?) -> list<str>`, `desk.save_file(title, default_name?, exts?) -> str`, `desk.pick_dir(title) -> str`, `desk.confirm(title, msg) -> bool`, `desk.alert(title, msg)`, `desk.set_title(title)`, `desk.set_size(w, h)`, `desk.minimize()`, `desk.maximize(enabled?)`, `desk.set_fullscreen(enabled)`, `desk.set_always_on_top(enabled)`, `desk.window_info()`, `desk.open_external(url_or_path) -> bool`, `desk.secret_set(service, account, value) -> bool`, `desk.secret_get(service, account) -> str`, `desk.secret_del(service, account) -> bool` (OS Keychain / Secret Service / DPAPI), `desk.list_printers() -> list<str>`, `desk.print_pdf(path, printer?) -> bool`, `desk.open_window(title, route, w?, h?) -> bool`, and `desk.quit()`, paired with client-side `fs.read_text`/`fs.write_text`/`fs.read_csv`/`fs.write_csv` on user-selected or drag-and-dropped paths (`aion:file-drop`), and `aion/updater@1.0` (`upd.check`, `upd.download_and_verify`, `upd.install_and_restart`, simulable via `ext_mocks`). All desktop methods are simulable headlessly in `aion_sim` via `desktop_mocks` and `fs_mocks`.
- **Direct Client WebSockets (`#EXT:ws = "aion/ws@1.0"`, `scope: "client"`):** Web and Desktop apps can open direct `ws://`/`wss://` connections with zero local backend via `ws.connect(url) -> str` (async, requires `@err`), `ws.send(conn_id, message) -> bool`, `ws.poll(conn_id) -> list<str>` (drain incoming messages on `@tick`), `ws.is_open(conn_id) -> bool`, and `ws.close(conn_id) -> void`. Simulable headlessly in `aion_sim` via `ext_mocks`.
- **Client/Server Scoped `#EXT` & `ext_mocks` in `aion_sim`:** `#EXT` functions declare optional `scope` (`client`, `server`, `web`, `android`, `ios`, `desktop`) in `manifest.json` alongside optional `web` (`entry`, `sources`, `client_wasm` Web Worker runner), `android` (`dependencies`, `gradle_plugins`, `config_files`, `service_classes`), `ios` (`spm_packages`, `frameworks`, `info_plist`, `sources`, `resources`, `service_classes`), and `rust` platform specs (e.g. `aion/biometrics@1.0` for Android `BiometricPrompt` + iOS `LocalAuthentication` Face ID / Touch ID). Public client app config (such as Firebase `FIREBASE_PROJECT_ID`) can be placed under `[client_env]` in `aion.toml` (exposed to client `#EXT` runtimes as `clientEnv` in `aion_bundle.json`). In `aion_sim`, pass `ext_mocks: { "auth.sign_in_email": { "uid": "u1", ... } }` (or `{"$err": "invalid_credentials"}` to verify `@err` fallback paths) to test client `#EXT` flows headlessly.
- Opt-in local persistence across Web (`localStorage`), Android (`SharedPreferences`), and iOS (`UserDefaults`):
  `#S_gastos:list<#M_Gasto> = [] @persist`
- Sensitive in-memory-only credentials:
  `#S_token:str = "" @sensitive`
- Lifecycle initial load (on `ROOT` or `ROUTER` screens):
  `@init->CALL(#API_list, {})=>#S_gastos=res @err->TOAST("Error")`
- API Call with signal binding (requires `@err` on the same node!):
  `@tap->CALL(#API_add_pts, {delta:10})=>#S_pts=res.pts @err->TOAST("Error")`
- Optional loading handler:
  `@loading->TOAST("Cargando...")`
- Navigation:
  `@tap->NAV(#N_screen)`
- Dynamic list mutations (`PUSH` / `SETAT` / `REMOVE` / `UPDATE_WHERE` / `REMOVE_WHERE`), lookups (`FIND(#S_list, "field", val)`, `AT(#S_list, idx)`), network events (`@online` / `@offline`, `#EXT:net = "aion/network@1.0"`), & `aion/std` built-in functions (`UID()`, `NOW()`, `FMT_TIME(secs)`, `FMT_MONEY(amt, "$")`, `FMT_DATE(iso, "DD/MM/YYYY HH:mm")`, `CLIPBOARD(text)`, `SUM(#S_list, "field")`, `COUNT(#S_list)`, `ROUND(n, 2)`):
  `@tap->PUSH(#S_presets, {id:UID(), name:#S_name, secs:300})`
  `@tap->SETAT(#S_presets, index, {id:item.id, name:#S_name, secs:#S_secs})`
  `@tap->REMOVE(#S_presets, index)`
  `@tap->UPDATE_WHERE(#S_tasks, "id", item.id, {done:true, qty:cur.qty + 1})` (exposes `cur` for matched element)
  `@err->#S_err_code = err.status` (exposes `err.status`, `err.body`, `err.message`)
  `@tap->REMOVE_WHERE(#S_tasks, "done", true)`
  `@tap->#S_total_fmt = FMT_MONEY(SUM(#S_gastos, "monto"), "$")`
- Periodic timers (`@tick` = 1000ms, `@tick500` = 500ms), desktop keyboard shortcuts (`@key<Ctrl+S>`, `@key<Ctrl+Shift+P>`, `@key<Escape>`, `@key<Enter>` — `Ctrl` auto-maps to `⌘` on macOS), right-click context menus (`@context`), strict `bool` event guards (`@event if <bool_expr> -> <action>`), and atomic blocks:
  `@key<Ctrl+S>->RUN(#ACT_save)`
  `@key<Escape> if #S_modal -> #S_modal = false`
  `@context->{ #S_selected = item.id; #S_ctx_open = true }`
  `@tick if #S_running && #S_left > 0 -> #S_left = #S_left - 1`
  `@tick if #S_running && #S_left == 0 -> { BEEP(); NOTIFY("Temporizador", "Tiempo terminado"); #S_running = false }`
- Direct signal mutation (always use semantic IDs like `#N_home`, `#S_pts`, `#C_pct`, `#ACT_reset`, `#M_Gasto`, `#API_save`):
  `@tap->#S_pts = 0`

## 5. Complete Valid Examples

### 5.1 Frontend / Desktop Direct REST (`#SRV:REMOTE` — Zero Local Backend)
Use this pattern whenever a Web, Desktop, or Mobile app consumes an external REST API:
```aion
#SRV_api:REMOTE[url:"https://api.example.com", auth:#S_token]

#M_User:User{id:str, name:str}
#API_list_users:#SRV_api.GET["/v1/users"] OUT{list<#M_User>}

#S_token:str = "" @sensitive
#S_users:list<#M_User> = []

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_main} @init->CALL(#API_list_users, {})=>#S_users=res @err->TOAST("Error cargando usuarios")
#N_main:FLEX[dir:col, justify:start, align:stretch, gap:12]{#N_title, #N_list}
#N_title:TXT[size:20, weight:700, color:#0F172A]{"Usuarios"}
#N_list:LIST[dir:col, gap:8, bind:#S_users]{#N_row}
#N_row:TXT[size:14, weight:500, color:#334155]{"{item.name}"}
```

### 5.2 Full-Stack App (Only When Building a Custom Backend)
```aion
#CFG:ENV{MONGO_URI, FB_PROJ_ID}
#EXT:db = "aion/mongo@1.2"
#EXT:auth = "aion/firebase-auth@2.0"

#SRV_main:HTTP[port:8080, proto:on]

#MW_auth:PIPE(ctx) {
  let tok = ctx.hdr("Authorization")
  let usr = auth.verify(tok, CFG.FB_PROJ_ID) ? ERR(401, "invalid_token")
  ctx.set("uid", usr.uid) -> NEXT
}

#M_User:User{id:str, uid:str, pts:i32}

#API_add_pts:#SRV_main.POST["/v1/pts", #MW_auth] IN{delta:i32} OUT{#M_User} {
  db.connect(CFG.MONGO_URI)
  db.upd("users", {uid:ctx.get("uid")}, {$inc:{pts:in.delta}}) -> RET
}

#S_pts:i32 = 0
#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:#F8FAFC]{#N_main}
#N_main:FLEX[dir:col, justify:center, align:center, gap:16]{#N_lbl_pts, #N_btn_add}
#N_lbl_pts:TXT[size:24, weight:700, color:#0F172A]{"Puntos: {#S_pts}"}
#N_btn_add:BTN[w:160, h:48, r:8, bg:#2563EB]{#N_lbl_add} @tap->CALL(#API_add_pts, {delta:10})=>#S_pts=res.pts @err->TOAST("Error")
#N_lbl_add:TXT[size:16, weight:600, color:#FFFFFF]{"Sumar +10"}
```

### 5.3 Modern UI Patterns (Sheets, Native Inputs, Grid, Stack & Skeletons)
See complete runnable examples in `examples/ui_kit_showcase.aion` and `examples/ui_advanced_v02.aion`:
```aion
#USE "aion/ui"
#S_sheet:bool = false
#S_loading:bool = false
#S_date:str = "2026-12-14"
#S_vol:str = "50"

#N_kpis:UiKpiGrid[cols_mobile:2, cols_desktop:4, gap:12]{#N_k1, #N_k2}
#N_grid:UiCardGrid[bind:#S_items, cols_mobile:2, cols_desktop:4, gap:12, h:420]{#N_card_tpl}
#N_feed:LIST[dir:col, gap:8, bind:#S_items, snap:false, wrap:false, w:100%, h:420]{#N_row} @end_reached->RUN(#ACT_load_more)
#N_card:FLEX[stack:true, pad:16, r:14, anim:fade, skeleton:#S_loading, w:100%, h:112]{#N_title, #N_badge}
#N_badge:FLEX[top:12, right:12, z:5, bg:#DCFCE7, r:12, w:72, h:24]{#N_badge_txt}
#N_date:UiDateField[label:"Fecha", bind:#S_date]
#N_vol:UiSliderField[label:"Volumen ({#S_vol}%)", bind:#S_vol, min:0, max:100, step:5]
#N_sheet:UiBottomSheet[open:#S_sheet, title:"Acciones", h:240]{#N_sheet_body}
```

## 6. Mandatory Agent Workflow
1. **NEVER edit generated artifacts under `build/`** (`MainActivity.java`, `ContentView.swift`, `index.html`, generated `main.rs`, etc.). Any change in `build/` is overwritten on the next `aion build`. Always fix the `.aion` source file — or, if you hit a genuine runtime/generator bug, report or fix the AION compiler/generator (`crates/aion-cli/src/{android,ios,web_build,server_build}.rs`).
2. If starting a new project, call `aion_create` (or `aion create <name>`).
3. **Explore before editing:** call `aion_query` (`summary`, `subtree` or `slice`) to map the graph; if unsure about a primitive, prop or `aion/std` function, consult `aion_spec` instead of guessing. Always pass `file_path` (never ask for or rewrite whole files); prefer `aion_patch` (`UPSERT`, `SET_PROP`, `APPEND_EVENT`, `DEL`) in canonical AION syntax, never raw AST JSON. Use `aion_create` only for new files.
4. Call `aion_inspect_ext` before writing any `#EXT` calls.
5. Write or patch `.aion` files in canonical `key:value` syntax and run `aion_autofix` (or `aion_check`) until `ok: true` with `0` errors and `0` `W_POSITIONAL_UI_ARGS` warnings.
6. Run `aion_test` (for `#TEST:UI`/`#TEST:API`) and `aion_layout_tree` for both `mobile` and `desktop` viewports to confirm zero overflows.
7. **Preload, navigate & visualize UI changes:** call `aion_preview` (`mode: "render"`, `platform: "web" | "android" | "ios"`, optional `viewport`, `theme`, `screen`, `seed`, `steps`, `assert`) to generate deterministic SVG previews with all 16 primitives, Taffy layout, `#THEME` tokens, and overflow overlays. Use `mode: "devices"` / `mode: "capture"` for live Chrome/`adb`/`simctl` PNG screenshots, and `mode: "command"` (or `aion web <file.aion>` with `?viewport=&screen=&seed=`) to preload and navigate running preview sessions.
8. **Simulate logic changes:** if you modify `#S`, `#C`, `#ACT` or events, run `aion_sim` with `assert` before finishing. Apply every `suggested_patch` from diagnostics and repeat until 0 errors.
9. **Response Format (TEL — Technical English Language style, localized to user's language):** Always reply in the **user's language**, strictly using **TEL (Technical English Language)** format:
   - Short, direct, unambiguous sentences; active voice; one fact per bullet or line.
   - Zero filler, greetings, hedging, or long prose explanations.
   - Use exact technical identifiers (`#ID`, file paths, CLI/MCP tool names, error codes, verified statuses).
   - Report only verified changes, check/test results, and concrete next actions (if any).
