<<<<<<< HEAD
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
4. **Mandatory `@err` Handler:** Every UI node (`#N`) that invokes `CALL(#API..., ...)` (directly, inside a block, or via `RUN(#ACT_...)`) MUST also declare `@err->...` (e.g. `@err->TOAST("Error")`), otherwise `aion_check` rejects it with `E_MISSING_ERR_HANDLER` (including a ready-to-apply `suggested_patch`).
5. **Layout Safety & Strict Types:** Every UI tree is statically laid out with Taffy for `mobile` (`390x844`) and `desktop` (`1440x900`). Any child exceeding its non-scrollable container emits `E_UI_OVERFLOW` with `suggested_patch`. `MODAL`, `SW`, `visible`, and `if` guards require strict `bool` (never `0`/`1`), and `CANVAS` commands are statically schema-checked (`E_CANVAS_*`).

## 2. Installed CLI & MCP Tools
> For full CLI flags (Android/iOS/Web/Windows builds, `aion dev android`, `aion ext install/sync`, `aion.toml` versioning, and Docker ARM64 deployment), read `references/deploy_and_cli.md`.

- **Core CLI (`aion`):** `aion create <name>`, `aion check <file.aion> [--fix]`, `aion fmt <file.aion> --write`, `aion patch <file.aion> <patch.json> --write`, `aion web <file.aion>`, `aion run <file.aion> [--prod|--debug]`, `aion conformance` (13-scenario cross-platform parity suite), `aion build <web|android|ios|ipa|windows>`.
- **MCP Tools (`aion` server — 12 tools):**
  - `aion_create` (`{ name, dir? }`), `aion_inspect_ext` (`{ module_id?, version? }`), `aion_spec` (single-source-of-truth grammar & 16 primitives).
  - `aion_check` (`{ file_path? | source?, auto_fix?, write? }`) — Full compiler check returning structured JSON diagnostics + `suggested_patch`; `auto_fix: true` iteratively applies deterministic non-destructive fixes.
  - `aion_patch` (`{ file_path? | source?, patches, write?, write_path? }`) — Transactional `UPSERT`, `SET_PROP`, `APPEND_EVENT`, `REPLACE_EVENTS`, `DEL` (or AST `PatchOp`).
  - `aion_layout_tree` (`{ file_path? | source?, viewport?: "mobile" | "desktop" }`) — Taffy layout boxes & overflow detection.
  - `aion_query` (`{ file_path? | source?, mode: "summary" | "refs" | "subtree" | "orphans", target?, root?, prefix?, file? }`) — Query large multi-file graphs without reading the full file.
  - `aion_sim` (`{ file_path? | source?, steps: [...], assert?: {...} }`) — Deterministic headless UI/SQLite state & event simulator.
  - Platform builds: `aion_build_web`, `aion_build_android`, `aion_build_ios`, `aion_build_windows`.

## 3. Primitive & Composite Types
- Primitives: `i32`, `f64`, `str`, `bool`, `bytes`, `ts`, `void`, `any`
- Composites: `list<T>`, `map<K,V>`
- Model reference: `#M_User`, `#M_Budget`, ...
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
#SRV_api:REMOTE[url:"https://api.example.com", auth:#S_token]
```
- `HTTP` mode: `debug` (default — prints Gin-style HTTP access logs with date, time, status, latency, client IP, method, and path) or `prod` (disables per-request terminal logs). Can be overridden at runtime with `AION_MODE=prod` / `AION_MODE=debug` or CLI flags `--prod` / `--debug`.
- `REMOTE` mode: Declares an external cloud REST API consumed directly from the client (Web / Windows `.exe` / mobile) with **zero local backend or open localhost ports**. `auth` is optional and accepts either a signal reference (`auth:#S_token`, sent as `Authorization: Bearer <token>`) or an interpolated header string (`auth:"Bearer {#S_token}"`). `#API` endpoints targeting a `REMOTE` server omit the `{ ... }` body (e.g. `#API_dash:#SRV_api.GET["/v1/dashboard"] OUT{#M_Dash}`).

### Middleware (`#MW`)
Must terminate with `-> NEXT` or `-> ERR(status, msg)`. Short-circuit fallible calls with `? ERR(status, msg)`.
Built-in `ctx` methods: `ctx.hdr(name) -> str`, `ctx.get(key) -> any`, `ctx.set(key, val) -> void`, `ctx.param(name) -> str`, `ctx.query(name) -> str`, `ctx.raw_body() -> bytes`, `ctx.raw_body_str() -> str`, `ctx.is_cancelled() -> bool`.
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
- **Backend `aion/std` helpers:** `TRIM`, `LOWER`, `UPPER`, `REPLACE`, `SPLIT`, `JOIN`, `CONTAINS`, `LEN`, `LIST_PUSH`, `ROUND`, `JSON_PARSE`, `JSON_STRINGIFY`, `REGEX_MATCH(text, pattern) -> bool`, `REGEX_REPLACE(text, pattern, repl) -> str`, `REGEX_FIND(text, pattern) -> list<str>`, `SLEEP(ms) -> void` (cancellation-aware: aborts early if `ctx.is_cancelled()` becomes `true`), `LOG(msg, level?) -> void` (writes `[AION][INFO|WARN|ERROR|DEBUG] <msg>` to `stderr` so `stdout` JSON stays clean), `UID`, `NOW`.
- **Scheduled jobs:** `#JOB_sync:CRON[schedule:"30 12 */2 * *", overlap:skip, cancels:#JOB_inv] { ... }` or `#JOB_inv:EVERY[interval:"12h", overlap:cancel_prev] { ... }` (check `ctx.is_cancelled()` inside loops for cooperative cancellation; optional `cancels:#JOB_other` or `cancels:"#JOB_a,#JOB_b"` cancels other running `#JOB`s when this job starts).
- **CLI tasks:** `#TASK_manual:CLI[flag:"--manual-sync", desc:"..."] { ... }` invoked via `aion run app.aion --manual-sync`.

### Data Models (`#M`)
```aion
#M_User:User{id:str, uid:str, pts:i32}
#M_Budget:Budget{id:str, category:str, limit:f64, spent:f64, tags:list<str>}
```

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
- `#ACT_*` actions are invoked with `RUN(#ACT_reset)`.
- Atomic guard blocks run multiple actions under a single guard check: `@tick if #S_running && #S_left == 0 -> { BEEP(); NOTIFY("Done", "0s"); #S_running=false }`.
- `#CMP_*` components support optional default parameter values (`bg:str = #2563EB`), `#SLOT` for forwarding instance children `{#N_a, #N_b}` or `SEL` options `{"val|Label", ...}`, and automatic `@change` forwarding to single inner `INP`/`SEL`/`SW` widgets. They are instantiated flat (`#N_b1:CMP_StatBadge[label:"Left", value:"{#S_left}s", accent:#22C55E]`) and expanded deterministically without ID collisions; color/style props accept both `color:accent` / `color:{accent}` inside `#CMP` and reactive signals (`bg:#S_badge_bg`, `color:#C_status_color`).
- **Built-in Standard UI library (`#USE "aion/ui"`):** Opt-in, zero-download frontend component kit shipped inside the `aion` binary (100% pure AION `#CMP_*` over the 16 frozen base primitives, portable across Web/Android/iOS; omitted in backend-only/CLI projects):
  - Buttons: `UiBtn`, `UiBtnTonal`, `UiBtnOutlined`, `UiIconBtn`, `UiFab`
  - Inputs & Selectors: `UiTextField`, `UiDropdown` (options via `{...}`), `UiSearchSelect` (searchable dynamic `options:#S_list`), `UiSwitchTile`
  - Chips & Badges: `UiChip`, `UiIconChip`, `UiBadge`
  - Surfaces, Layout & Dialogs: `UiAppBar`, `UiPage` (fluid `w:100%, max_w:960, scroll:true`), `UiResponsiveRow` (`dir_mobile:col, dir_desktop:row, w:100%`), `UiCard` (`pad`, `gap`, `justify`, `align`), `UiStatCard`, `UiListTile`, `UiDialog` (`justify`, `align`), `UiSpacer`
- `FLEX` supports named container styling (`dir`, `dir_mobile`, `dir_desktop`, `justify`, `align`, `gap`, `pad`, `pad_x`, `pad_y`, `bg`, `r`, `border`, `shadow:none|sm|md|lg`, `w`, `h`, `w_mobile`, `w_desktop`, `wrap`, `max_w`, `grow`, `scroll`) — never use `ROOT` as a card/dialog container.
- `BTN` supports `border` and `shadow:none|sm|md|lg` as well as reactive colors (`bg:#C_tab_bg`).
- **Computed signals (`#C_*`) & UI `aion/std` helpers:** ternary `cond ? a : b`, `SUM(#S_list, "field"?)`, `SUM_WHERE(#S_list, "sum_field", "where_field", val)`, `COUNT(#S_list)`, `COUNT_WHERE(#S_list, "where_field", val)`, `FILTER(#S_list, "where_field", val)`, `FILTER_CONTAINS(#S_list, "field", query)`, `SORT_BY(#S_list, "field", "asc"|"desc")`, `MIN(a, b)`, `MAX(a, b)`, `CLAMP(val, lo, hi)`, `ABS(n)`, `FLOOR(n)`, `CEIL(n)`, `ROUND(n, dec?)`, `TO_INT(v)`, `TO_FLOAT(v)`, `TO_STR(v)`, `TRIM(s)`, `LOWER(s)`, `UPPER(s)`, `LEN(v)`, `CONTAINS(h, n)`, `MAP_GET(map, key, default?)`, `FMT_TIME(secs)`, `FMT_MONEY(amt, sym?)`, `FMT_DATE(iso_or_ts, fmt?)`, `CLIPBOARD(text)`.
- `TXT` supports `wrap:true` (multiline), `ellipsis:true` (single-line truncation), `w`, `max_w`, `w_mobile`, `w_desktop`, and dotted signal interpolations (`{#S_dash.total_active_modules}`).

### UI Nodes (`#N`) — 16 Frozen Base Primitives + External Libraries
Any widget outside these 16 direct primitives **must** come from an external library:
- **Pure-AION UI library:** `#USE "libs/my_components.aion"` (flat-graph include, resolved recursively by `aion`).
- **Native `#EXT` UI widget:** `#EXT:maps = "aion/maps@1.0"` then `#N_map:maps.MapView[320,240,19.43,-99.13]{}` (verified against the `#EXT` manifest `widgets` section).

The 16 frozen base primitives (zero nesting, canonical `key:value` syntax — legacy positional tuples emit `W_POSITIONAL_UI_ARGS`):
- `ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_main}` — Top-level root container (`100%, 100%`; also supports `pad:16`). Never nest `ROOT` inside `MODAL` or cards.
- `FLEX[dir:col|row, justify:start|center|end|space_between|space_around, align:start|center|end|stretch, gap:12, scroll:true?]{#N_a, #N_b}` — Flexbox container with optional card & responsive props (`pad`, `pad_x`, `pad_y`, `bg`, `r`, `border`, `shadow:none|sm|md|lg`, `w`, `h`, `w_mobile`, `w_desktop`, `dir_mobile`, `dir_desktop`, `wrap`, `max_w`, `grow`).
- `NAV[w:100%, h:56, bg:#0F172A, pad_x:16?]{#N_tab1, #N_tab2}` — Horizontal navigation bar.
- `ROUTER[initial:#N_screen1]{#N_screen1, #N_screen2, ...}` — Multi-screen container (shows ONLY the active screen; switches live via `@tap->NAV(#N_screen2)` without restarting or creating extra servers).
- `LIST[dir:col|row, gap:8, bind:#S_list?, noscroll:true?]{#N_row}` — Scrollable list container. When bound to a `list<#M>` signal `#S_list`, dynamically repeats `#N_row` for every element exposing `{item.field}` and `index`.
- `TXT[size:16, weight:600, color:#0F172A]{"Text with {#S_val}, {#C_pct}, or {item.field}"}` — Reactive text label.
- `INP[w:240, h:44, r:8, bg:#FFFFFF, bind:#S_bound]{"Placeholder..."}` — Text input bound to mutable signal `#S_bound` (value coerced to `i32`/`f64`/`str`). Supports `type:password|email|number`, `multiline:true` (`<textarea>`), `color:`, `placeholder_color:`, `border:`, and `visible:#S_bool`.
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
**NEVER** create multiple `#SRV` servers or multiple `.aion` apps for separate screens. Always use **ONE `#SRV_main`** and **ONE `#N_router:ROUTER[initial:#N_scr_budget]{#N_scr_budget, #N_scr_cards}`** switched from `NAV` buttons via `@tap->NAV(#N_scr_cards)`:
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
- Conditional rendering on any UI node via `visible:#S_bool` (or `visible:#C_bool`, strict `bool`).
- Sequential `CALL(...)`: if `CALL` fails, `@err` runs and remaining chained actions in the same event (`NAV`, `TOAST`) are aborted.
- Apps can be 100% local (no `#SRV`/`#API`): use `SEL`, `INP`, `#S_x=expr`, `#C_y=expr`, `#ACT_z`, `PUSH`, `REMOVE`, `TOAST`, `NAV`.
- Note: non-interactive containers (`FLEX`/`ROOT`/`NAV`) never intercept taps, so a `BTN` with `FLEX`/`TXT` children is always clickable.
- **Local SQLite on Android, iOS, Backend & `aion_sim` (`#EXT:db = "aion/sqlite@1.0"`):** UI events (`@init`, `@tap`, `#ACT_*`) can call `db.open("app.db")`, `db.exec("CREATE TABLE IF NOT EXISTS ...", [])`, `db.exec("INSERT INTO ... VALUES (?, ?)", [#S_a, #S_b])`, `#S_rows = db.query("SELECT ...", [])` / `db.query_one(...)`, and `db.tx_begin()`/`db.tx_commit()`/`db.tx_rollback()`. Compiles 100% natively to Android `SQLiteDatabase`, iOS `SQLite3`, and executes in-memory inside `aion_sim`.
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
- Dynamic list mutations (`PUSH` / `SETAT` / `REMOVE` / `UPDATE_WHERE` / `REMOVE_WHERE`) & `aion/std` built-in functions (`UID()`, `NOW()`, `FMT_TIME(secs)`, `FMT_MONEY(amt, "$")`, `FMT_DATE(iso, "DD/MM/YYYY HH:mm")`, `CLIPBOARD(text)`, `SUM(#S_list, "field")`, `COUNT(#S_list)`, `ROUND(n, 2)`):
  `@tap->PUSH(#S_presets, {id:UID(), name:#S_name, secs:300})`
  `@tap->SETAT(#S_presets, index, {id:item.id, name:#S_name, secs:#S_secs})`
  `@tap->REMOVE(#S_presets, index)`
  `@tap->UPDATE_WHERE(#S_tasks, "id", item.id, {done:true})`
  `@tap->REMOVE_WHERE(#S_tasks, "done", true)`
  `@tap->#S_total_fmt = FMT_MONEY(SUM(#S_gastos, "monto"), "$")`
- Periodic timers (`@tick` = 1000ms, `@tick500` = 500ms), strict `bool` event guards (`@event if <bool_expr> -> <action>`), and atomic blocks:
  `@tick if #S_running && #S_left > 0 -> #S_left = #S_left - 1`
  `@tick if #S_running && #S_left == 0 -> { BEEP(); NOTIFY("Temporizador", "Tiempo terminado"); #S_running = false }`
- Direct signal mutation (always use semantic IDs like `#N_home`, `#S_pts`, `#C_pct`, `#ACT_reset`, `#M_Gasto`, `#API_save`):
  `@tap->#S_pts = 0`

## 5. Complete Valid Example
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

## 6. Mandatory Agent Workflow
1. If starting a new project, call `aion_create` (or `aion create <name>`).
2. Call `aion_inspect_ext` before writing any `#EXT` calls.
3. Write or patch `.aion` files in canonical `key:value` syntax and **always** run `aion_check` until `ok: true` with `0` errors and `0` `W_POSITIONAL_UI_ARGS` warnings (or run `aion fmt --write` to auto-canonicalize).
4. Run `aion_layout_tree` for both `mobile` and `desktop` viewports to confirm zero overflows.
5. To preview live in a browser, run `aion web <file.aion>`.
=======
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
4. **Mandatory `@err` Handler:** Every UI node (`#N`) that invokes `CALL(#API..., ...)` (directly, inside a block, or via `RUN(#ACT_...)`) MUST also declare `@err->...` (e.g. `@err->TOAST("Error")`), otherwise `aion_check` rejects it with `E_MISSING_ERR_HANDLER` (including a ready-to-apply `suggested_patch`).
5. **Layout Safety & Strict Types:** Every UI tree is statically laid out with Taffy for `mobile` (`390x844`) and `desktop` (`1440x900`). Any child exceeding its non-scrollable container emits `E_UI_OVERFLOW` with `suggested_patch`. `MODAL`, `SW`, `visible`, and `if` guards require strict `bool` (never `0`/`1`), and `CANVAS` commands are statically schema-checked (`E_CANVAS_*`).

## 2. Installed CLI & MCP Tools
> For full CLI flags (Android/iOS/Web/Windows builds, `aion dev android`, `aion ext install/sync`, `aion.toml` versioning, and Docker ARM64 deployment), read `references/deploy_and_cli.md`.

- **Core CLI (`aion`):** `aion create <name>`, `aion check <file.aion> [--fix]`, `aion fmt <file.aion> --write`, `aion patch <file.aion> <patch.json> --write`, `aion web <file.aion>`, `aion run <file.aion> [--prod|--debug]`, `aion conformance` (12-scenario cross-platform parity suite), `aion build <web|android|ios|ipa|windows>`.
- **MCP Tools (`aion` server — 12 tools):**
  - `aion_create` (`{ name, dir? }`), `aion_inspect_ext` (`{ module_id?, version? }`), `aion_spec` (single-source-of-truth grammar & 16 primitives).
  - `aion_check` (`{ file_path? | source?, auto_fix?, write? }`) — Full compiler check returning structured JSON diagnostics + `suggested_patch`; `auto_fix: true` iteratively applies deterministic non-destructive fixes.
  - `aion_patch` (`{ file_path? | source?, patches, write?, write_path? }`) — Transactional `UPSERT`, `SET_PROP`, `APPEND_EVENT`, `REPLACE_EVENTS`, `DEL` (or AST `PatchOp`).
  - `aion_layout_tree` (`{ file_path? | source?, viewport?: "mobile" | "desktop" }`) — Taffy layout boxes & overflow detection.
  - `aion_query` (`{ file_path? | source?, mode: "summary" | "refs" | "subtree" | "orphans", target?, root?, prefix?, file? }`) — Query large multi-file graphs without reading the full file.
  - `aion_sim` (`{ file_path? | source?, steps: [...], assert?: {...} }`) — Deterministic headless UI/SQLite state & event simulator.
  - Platform builds: `aion_build_web`, `aion_build_android`, `aion_build_ios`, `aion_build_windows`.

## 3. Primitive & Composite Types
- Primitives: `i32`, `f64`, `str`, `bool`, `bytes`, `ts`, `void`, `any`
- Composites: `list<T>`, `map<K,V>`
- Model reference: `#M_User`, `#M_Budget`, ...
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
#SRV_api:REMOTE[url:"https://api.example.com", auth:#S_token]
```
- `HTTP` mode: `debug` (default — prints Gin-style HTTP access logs with date, time, status, latency, client IP, method, and path) or `prod` (disables per-request terminal logs). Can be overridden at runtime with `AION_MODE=prod` / `AION_MODE=debug` or CLI flags `--prod` / `--debug`.
- `REMOTE` mode: Declares an external cloud REST API consumed directly from the client (Web / Windows `.exe` / mobile) with **zero local backend or open localhost ports**. `auth` is optional and accepts either a signal reference (`auth:#S_token`, sent as `Authorization: Bearer <token>`) or an interpolated header string (`auth:"Bearer {#S_token}"`). `#API` endpoints targeting a `REMOTE` server omit the `{ ... }` body (e.g. `#API_dash:#SRV_api.GET["/v1/dashboard"] OUT{#M_Dash}`).

### Middleware (`#MW`)
Must terminate with `-> NEXT` or `-> ERR(status, msg)`. Short-circuit fallible calls with `? ERR(status, msg)`.
Built-in `ctx` methods: `ctx.hdr(name) -> str`, `ctx.get(key) -> any`, `ctx.set(key, val) -> void`, `ctx.param(name) -> str`, `ctx.query(name) -> str`, `ctx.raw_body() -> bytes`, `ctx.raw_body_str() -> str`, `ctx.is_cancelled() -> bool`.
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
- **Backend `aion/std` helpers:** `TRIM`, `LOWER`, `UPPER`, `REPLACE`, `SPLIT`, `JOIN`, `CONTAINS`, `LEN`, `LIST_PUSH`, `ROUND`, `JSON_PARSE`, `JSON_STRINGIFY`, `REGEX_MATCH(text, pattern) -> bool`, `REGEX_REPLACE(text, pattern, repl) -> str`, `REGEX_FIND(text, pattern) -> list<str>`, `SLEEP(ms) -> void` (cancellation-aware: aborts early if `ctx.is_cancelled()` becomes `true`), `LOG(msg, level?) -> void` (writes `[AION][INFO|WARN|ERROR|DEBUG] <msg>` to `stderr` so `stdout` JSON stays clean), `UID`, `NOW`.
- **Scheduled jobs:** `#JOB_sync:CRON[schedule:"30 12 */2 * *", overlap:skip, cancels:#JOB_inv] { ... }` or `#JOB_inv:EVERY[interval:"12h", overlap:cancel_prev] { ... }` (check `ctx.is_cancelled()` inside loops for cooperative cancellation; optional `cancels:#JOB_other` or `cancels:"#JOB_a,#JOB_b"` cancels other running `#JOB`s when this job starts).
- **CLI tasks:** `#TASK_manual:CLI[flag:"--manual-sync", desc:"..."] { ... }` invoked via `aion run app.aion --manual-sync`.

### Data Models (`#M`)
```aion
#M_User:User{id:str, uid:str, pts:i32}
#M_Budget:Budget{id:str, category:str, limit:f64, spent:f64, tags:list<str>}
```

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
- `#ACT_*` actions are invoked with `RUN(#ACT_reset)`.
- Atomic guard blocks run multiple actions under a single guard check: `@tick if #S_running && #S_left == 0 -> { BEEP(); NOTIFY("Done", "0s"); #S_running=false }`.
- `#CMP_*` components support optional default parameter values (`bg:str = #2563EB`), `#SLOT` for forwarding instance children `{#N_a, #N_b}` or `SEL` options `{"val|Label", ...}`, and automatic `@change` forwarding to single inner `INP`/`SEL`/`SW` widgets. They are instantiated flat (`#N_b1:CMP_StatBadge[label:"Left", value:"{#S_left}s", accent:#22C55E]`) and expanded deterministically without ID collisions; color/style props accept both `color:accent` / `color:{accent}` inside `#CMP` and reactive signals (`bg:#S_badge_bg`, `color:#C_status_color`).
- **Built-in Standard UI library (`#USE "aion/ui"`):** Opt-in, zero-download frontend component kit shipped inside the `aion` binary (100% pure AION `#CMP_*` over the 16 frozen base primitives, portable across Web/Android/iOS; omitted in backend-only/CLI projects):
  - Buttons: `UiBtn`, `UiBtnTonal`, `UiBtnOutlined`, `UiIconBtn`, `UiFab`
  - Inputs & Selectors: `UiTextField`, `UiDropdown` (options via `{...}`), `UiSwitchTile`
  - Chips & Badges: `UiChip`, `UiIconChip`, `UiBadge`
  - Surfaces, Layout & Dialogs: `UiAppBar`, `UiPage` (fluid `w:100%, max_w:960, scroll:true`), `UiResponsiveRow` (`dir_mobile:col, dir_desktop:row, w:100%`), `UiCard` (`pad`, `gap`, `justify`, `align`), `UiStatCard`, `UiListTile`, `UiDialog` (`justify`, `align`), `UiSpacer`
- `FLEX` supports named container styling (`dir`, `dir_mobile`, `dir_desktop`, `justify`, `align`, `gap`, `pad`, `pad_x`, `pad_y`, `bg`, `r`, `border`, `shadow:none|sm|md|lg`, `w`, `h`, `w_mobile`, `w_desktop`, `wrap`, `max_w`, `grow`, `scroll`) — never use `ROOT` as a card/dialog container.
- `BTN` supports `border` and `shadow:none|sm|md|lg` as well as reactive colors (`bg:#C_tab_bg`).
- **Computed signals (`#C_*`) & UI `aion/std` helpers:** ternary `cond ? a : b`, `SUM(#S_list, "field"?)`, `SUM_WHERE(#S_list, "sum_field", "where_field", val)`, `COUNT(#S_list)`, `COUNT_WHERE(#S_list, "where_field", val)`, `FILTER(#S_list, "where_field", val)`, `FILTER_CONTAINS(#S_list, "field", query)`, `SORT_BY(#S_list, "field", "asc"|"desc")`, `MIN(a, b)`, `MAX(a, b)`, `CLAMP(val, lo, hi)`, `ABS(n)`, `FLOOR(n)`, `CEIL(n)`, `ROUND(n, dec?)`, `TO_INT(v)`, `TO_FLOAT(v)`, `TO_STR(v)`, `TRIM(s)`, `LOWER(s)`, `UPPER(s)`, `LEN(v)`, `CONTAINS(h, n)`, `MAP_GET(map, key, default?)`, `FMT_TIME(secs)`, `FMT_MONEY(amt, sym?)`, `FMT_DATE(iso_or_ts, fmt?)`, `CLIPBOARD(text)`.
- `TXT` supports `wrap:true` (multiline), `ellipsis:true` (single-line truncation), `w`, `max_w`, `w_mobile`, `w_desktop`, and dotted signal interpolations (`{#S_dash.total_active_modules}`).

### UI Nodes (`#N`) — 16 Frozen Base Primitives + External Libraries
Any widget outside these 16 direct primitives **must** come from an external library:
- **Pure-AION UI library:** `#USE "libs/my_components.aion"` (flat-graph include, resolved recursively by `aion`).
- **Native `#EXT` UI widget:** `#EXT:maps = "aion/maps@1.0"` then `#N_map:maps.MapView[320,240,19.43,-99.13]{}` (verified against the `#EXT` manifest `widgets` section).

The 16 frozen base primitives (zero nesting, canonical `key:value` syntax — legacy positional tuples emit `W_POSITIONAL_UI_ARGS`):
- `ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_main}` — Top-level root container (`100%, 100%`; also supports `pad:16`). Never nest `ROOT` inside `MODAL` or cards.
- `FLEX[dir:col|row, justify:start|center|end|space_between|space_around, align:start|center|end|stretch, gap:12, scroll:true?]{#N_a, #N_b}` — Flexbox container with optional card & responsive props (`pad`, `pad_x`, `pad_y`, `bg`, `r`, `border`, `shadow:none|sm|md|lg`, `w`, `h`, `w_mobile`, `w_desktop`, `dir_mobile`, `dir_desktop`, `wrap`, `max_w`, `grow`).
- `NAV[w:100%, h:56, bg:#0F172A, pad_x:16?]{#N_tab1, #N_tab2}` — Horizontal navigation bar.
- `ROUTER[initial:#N_screen1]{#N_screen1, #N_screen2, ...}` — Multi-screen container (shows ONLY the active screen; switches live via `@tap->NAV(#N_screen2)` without restarting or creating extra servers).
- `LIST[dir:col|row, gap:8, bind:#S_list?, noscroll:true?]{#N_row}` — Scrollable list container. When bound to a `list<#M>` signal `#S_list`, dynamically repeats `#N_row` for every element exposing `{item.field}` and `index`.
- `TXT[size:16, weight:600, color:#0F172A]{"Text with {#S_val}, {#C_pct}, or {item.field}"}` — Reactive text label.
- `INP[w:240, h:44, r:8, bg:#FFFFFF, bind:#S_bound]{"Placeholder..."}` — Text input bound to mutable signal `#S_bound` (value coerced to `i32`/`f64`/`str`). Supports `type:password|email|number`, `multiline:true` (`<textarea>`), `color:`, `placeholder_color:`, `border:`, and `visible:#S_bool`.
- `SEL[w:240, h:44, r:8, bg:#FFFFFF, bind:#S_bound]{"MXN|Peso MXN", "USD|Dolar USD"}` — Native dropdown (Web `<select>`, Android `Spinner`, iOS `Menu`). Supports `color:`, `border:`, and `visible:#S_bool`. Each option is `"value"` or `"value|label"`; selecting writes `value` into `#S_bound` and fires `@change` (and `@tap`) handlers. **Use `SEL` instead of faking dropdowns with BTN + ROUTER.**
- `SW[w:52, h:30, off:#CBD5E1, on:#2563EB, bind:#S_enabled] @change->...` — Native boolean toggle switch (`#S_enabled:bool`).
- `IMG[w:120, h:120, r:12, fit:cover|contain]{"https://..." | "{#S_url}"}` — Image widget with rounded corners and fit mode.
- `ICON[size:24, color:#0F172A]{"home" | "pack:name" | "{#S_icon}"}` — Vector icon widget (24×24 stroke SVG rendered natively on Web/WASM, Android `Path`, and SwiftUI `Shape`). Includes ~65 built-in `aion/std` icons (`home`, `menu`, `back`, `add`, `edit`, `trash`, `search`, `settings`, `play`, `pause`, `stop`, `clock`, `timer`, `user`, `bell`, `star`, `heart`, `wallet`, `chart`, etc.) plus custom/third-party icon packs via `#EXT` manifests (`"icons": { ... }`) referenced as `"alias:name"`.
- `CANVAS[w:350, h:360, bg:#0F172A, bind:#S_cmds] @tap->... @drag->... @hover->...` — Hardware-accelerated vector & pixel-by-pixel drawing canvas (Web `<canvas>` HiDPI, Android `Canvas`, iOS SwiftUI `Canvas`/Metal). Bound to `#S_cmds:list<map<str,any>>`; `@tap`/`@drag`/`@hover` expose local coordinates `item.x` and `item.y`. Valid command schemas (always use `op:`): `{op:"rect", x, y, w, h, r?, fill?, stroke?, sw?}`, `{op:"circle", cx, cy, r, fill?, stroke?, sw?}`, `{op:"arc", cx, cy, r, start, sweep, fill?, stroke?, sw?}`, `{op:"line", x1, y1, x2, y2, stroke?, sw?}`, `{op:"path", pts, closed?, fill?, stroke?, sw?}`, `{op:"text", x, y, text, size?, color?, weight?}`, `{op:"pixel", x, y, color, size?}`, `{op:"pixels", pts, size?, color?}`.
- `PROG[w:240, h:10, r:5, track:#E2E8F0, fill:#2563EB, bind:#C_pct]` — Linear progress bar (`0..100`).
- `RING[size:160, thickness:14, track:#E2E8F0, fill:#2563EB, bind:#C_pct]` — Circular progress ring (`0..100`, animated on Web/Android/iOS).
- `MODAL[open:#S_open]{#N_dialog}` — Full-screen modal overlay shown while `#S_open` (`bool`) is `true`. Style `#N_dialog` as a `FLEX[dir:col, pad:20, bg:#FFFFFF, r:12, w:300, h:170]{...}` card.
- `BTN[w:140, h:44, r:8, bg:#2563EB]{#N_label} @tap->... @err->...` — Interactive button.

### Multi-Screen Navigation Rule (IMPORTANT)
**NEVER** create multiple `#SRV` servers or multiple `.aion` apps for separate screens. Always use **ONE `#SRV_main`** and **ONE `#N_router:ROUTER[initial:#N_scr_budget]{#N_scr_budget, #N_scr_cards}`** switched from `NAV` buttons via `@tap->NAV(#N_scr_cards)`:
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
- Conditional rendering on any UI node via `visible:#S_bool` (or `visible:#C_bool`, strict `bool`).
- Sequential `CALL(...)`: if `CALL` fails, `@err` runs and remaining chained actions in the same event (`NAV`, `TOAST`) are aborted.
- Apps can be 100% local (no `#SRV`/`#API`): use `SEL`, `INP`, `#S_x=expr`, `#C_y=expr`, `#ACT_z`, `PUSH`, `REMOVE`, `TOAST`, `NAV`.
- Note: non-interactive containers (`FLEX`/`ROOT`/`NAV`) never intercept taps, so a `BTN` with `FLEX`/`TXT` children is always clickable.
- **Local SQLite on Android, iOS, Backend & `aion_sim` (`#EXT:db = "aion/sqlite@1.0"`):** UI events (`@init`, `@tap`, `#ACT_*`) can call `db.open("app.db")`, `db.exec("CREATE TABLE IF NOT EXISTS ...", [])`, `db.exec("INSERT INTO ... VALUES (?, ?)", [#S_a, #S_b])`, `#S_rows = db.query("SELECT ...", [])` / `db.query_one(...)`, and `db.tx_begin()`/`db.tx_commit()`/`db.tx_rollback()`. Compiles 100% natively to Android `SQLiteDatabase`, iOS `SQLite3`, and executes in-memory inside `aion_sim`.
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
- Dynamic list mutations (`PUSH` / `SETAT` / `REMOVE` / `UPDATE_WHERE` / `REMOVE_WHERE`) & `aion/std` built-in functions (`UID()`, `NOW()`, `FMT_TIME(secs)`, `FMT_MONEY(amt, "$")`, `FMT_DATE(iso, "DD/MM/YYYY HH:mm")`, `CLIPBOARD(text)`, `SUM(#S_list, "field")`, `COUNT(#S_list)`, `ROUND(n, 2)`):
  `@tap->PUSH(#S_presets, {id:UID(), name:#S_name, secs:300})`
  `@tap->SETAT(#S_presets, index, {id:item.id, name:#S_name, secs:#S_secs})`
  `@tap->REMOVE(#S_presets, index)`
  `@tap->UPDATE_WHERE(#S_tasks, "id", item.id, {done:true})`
  `@tap->REMOVE_WHERE(#S_tasks, "done", true)`
  `@tap->#S_total_fmt = FMT_MONEY(SUM(#S_gastos, "monto"), "$")`
- Periodic timers (`@tick` = 1000ms, `@tick500` = 500ms), strict `bool` event guards (`@event if <bool_expr> -> <action>`), and atomic blocks:
  `@tick if #S_running && #S_left > 0 -> #S_left = #S_left - 1`
  `@tick if #S_running && #S_left == 0 -> { BEEP(); NOTIFY("Temporizador", "Tiempo terminado"); #S_running = false }`
- Direct signal mutation (always use semantic IDs like `#N_home`, `#S_pts`, `#C_pct`, `#ACT_reset`, `#M_Gasto`, `#API_save`):
  `@tap->#S_pts = 0`

## 5. Complete Valid Example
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

## 6. Mandatory Agent Workflow
1. If starting a new project, call `aion_create` (or `aion create <name>`).
2. Call `aion_inspect_ext` before writing any `#EXT` calls.
3. Write or patch `.aion` files in canonical `key:value` syntax and **always** run `aion_check` until `ok: true` with `0` errors and `0` `W_POSITIONAL_UI_ARGS` warnings (or run `aion fmt --write` to auto-canonicalize).
4. Run `aion_layout_tree` for both `mobile` and `desktop` viewports to confirm zero overflows.
5. To preview live in a browser, run `aion web <file.aion>`.
>>>>>>> 5f1bc0f21ce799cb0f8afc52593a55ca128324b2
