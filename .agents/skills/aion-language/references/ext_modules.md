# AION External Modules (`#EXT`), ABI v1 & Plugin Registry (`references/ext_modules.md`)

Read this reference whenever declaring, inspecting, installing, editing, mocking, or creating `#EXT` modules, or when debugging `E_EXT_SERVER_ONLY`, `E_EXT_CLIENT_ONLY`, or `aion.lock`.

## 1. Golden Rule
- Never hardcode provider SDKs, databases, or OS integrations in `aion-core`.
- **Always call MCP `aion_inspect_ext` first** (`{ module_id?, version? }`) to verify exact function signatures, argument types, `@ExtType` structs, `scope`, and error codes before writing `#EXT` calls.
- Syntax: `#EXT:alias = "org/pkg@ver"` (e.g. `#EXT:db = "aion/sqlite@1.0"`, `#EXT:auth = "aion/firebase-auth@2.1"`).

## 2. Built-in SDK Primitives (4 Core Local Modules)
Shipped inside the `aion` binary (zero download):
- `aion/http@1.0` — HTTP client (SSRF-protected against loopback/private/metadata IPs; `AION_HTTP_ALLOW_PRIVATE_NET=1` to opt out).
- `aion/fs@1.0` — Local file & CSV I/O (jailed by default on servers to `AION_FS_ROOT` or cwd; `AION_FS_ALLOW_UNJAILED=1` to opt out; see `references/desktop.md`).
- `aion/crypto@1.0` — Server-only (`scope: ["server"]`) hashing, HMAC-SHA256 (`hex`/`b64`), PBKDF2-SHA256, AES-256-GCM (Go stdlib compatible), and OS CSPRNG random bytes (full parity in both runtime and AOT `aion build server --codegen-rust`).
- `aion/sqlite@1.0` — Embedded local SQLite `.db` with WAL + pagination (overridable per-project with Turso/libSQL WASM via `aion ext install aion/sqlite`; see `references/backend_and_server.md`).

## 3. Official External Catalog (`ext-registry.json`)
All external `#EXT` modules live in standalone GitHub repositories (`schema: 1`):

| Module | Targets | Summary |
| :--- | :--- | :--- |
| `aion/dotenv` (`1.0.0`) | `wasm` | Load `.env` files into runtime env and `#CFG` |
| `aion/mongo` (`1.3.0`) | `wasm` | MongoDB driver with ExtJSON v2 BSON types, `find_many_opts`, `count`, `find_one_and_update`, `bulk_write`, `aggregate`, `ensure_index`, and ACID transactions (`tx_begin`/`tx_commit`/`tx_rollback`) |
| `aion/postgres` (`1.0.0`) | `rust` | PostgreSQL pooled SQL driver, pagination, transactions |
| `aion/redis` (`1.0.0`) | `rust` | Redis cache, counters, pub/sub, job queues |
| `aion/s3` (`1.0.0`) | `rust` | S3-compatible object storage (AWS, R2, MinIO) & presigned URLs |
| `aion/firebase-auth` (`2.1.0`) | `wasm`, `web`, `android`, `ios` | RS256 verification + client sign-in/sign-up |
| `aion/firebase-analytics` (`1.0.0`) | `web`, `android`, `ios` | Firebase Analytics / GA4 event tracking, `screen_view`, user IDs/properties, `AD_ID` flag (`[ext.firebase_analytics]`), and GA4 Measurement Protocol web/desktop fallback (safe no-op when unconfigured and deterministic no-op in `aion_sim`) |
| `aion/firestore` (`1.0.0`) | `wasm`, `web`, `android`, `ios` | Cloud Firestore CRUD across backend & clients |
| `aion/firebase-storage` (`1.0.0`) | `wasm` | Firebase Storage upload, download, signed URLs |
| `aion/fcm` (`1.0.0`) | `wasm` | Firebase Cloud Messaging push notifications |
| `aion/sqlite` (`1.0.0`) | `wasm` | Optional Turso/libSQL WASM override for built-in SQLite |
| `aion/pdf` (`1.2.0`) | `wasm`, `web`, `desktop`, `android`, `ios` | Structured corporate PDF rendering (`render_document`: native vector `qr` & fiscal `qr_panel` for CFDI 4.0, PNG/alpha & JPEG logo via `bytes`/`data`/base64/data-URI/`url`, `radius`/`r` Bézier rounded corners) & client `save_or_download`/`print_or_preview` |
| `aion/sat` (`1.0.0`) | `wasm` | SAT CFDI 4.0 XML signing, CSD/FIEL, PAC utilities |
| `aion/camera` (`1.0.0`) | `android`, `ios` | CameraX / AVFoundation preview & capture widget |
| `aion/barcode` (`1.0.0`) | `android`, `ios` | ML Kit / VisionKit barcode & QR scanner widget |
| `aion/device` (`1.0.0`) | `web`, `android`, `ios` | GPS, encrypted storage, Share Sheet, haptics |
| `aion/ble` (`1.0.0`) | `web`, `android`, `ios` | Bluetooth Low Energy scan, connect, GATT R/W |
| `aion/biometrics` (`1.0.0`) | `android`, `ios` | BiometricPrompt / Face ID / Touch ID |
| `aion/billing` (`1.0.0`) | `web`, `android`, `ios` | Google Play Billing / StoreKit 2 via RevenueCat |
| `aion/charts` (`1.0.0`) | `web`, `desktop`, `android`, `ios` | 10 native chart widgets |
| `aion/updater` (`1.0.0`) | `rust`, `desktop` | Signed desktop auto-updater |
| `aion/can` (`1.0.0`) | `c` | SocketCAN / CANopen C99 driver for `#JOB:RT` |
| `aion/mavlink` (`1.0.0`) | `c` | MAVLink v2 UDP/serial C99 driver for `#JOB:RT` |
| `aion/ros2` (`1.0.0`) | `c` | ROS 2 / micro-ROS C99 bridge for `#JOB:RT` |

Additional local manifests in `manifests/`: `aion/desktop@1.0`, `aion/pdf@1.2` (`manifests/aion-pdf-1.2.0.json`), `aion/ws@1.0`, `aion/network@1.0`, `aion/offline@1.0` (`manifests/aion-offline-1.0.0.json`, built-in multiplatform `cid`-isolated cache, connectivity check `is_online`, and FIFO mutation queue `queue_push`/`queue_list`/`queue_count`/`queue_remove`/`queue_fail`/`queue_clear`/`queue_drain` across Web `localStorage`+`IndexedDB`, Desktop atomic JSON IPC via `src/desktop_ipc.rs` + `extPlugins[alias]` (`builtin: true`) + `aion_runtime.js`, Android `SharedPreferences`+`ConnectivityManager`, iOS `UserDefaults`+`URLSession`, and `aion_sim`), `aion/maps@1.0`, `aion/icons-brand@1.0`, `aion/esp32-adc@1.0`, `aion/esp32-gpio@1.0`, `aion/esp32-i2c@1.0`, `aion/esp32-mqtt@1.0`, `aion/esp32-wifi@1.0`.

### `aion/pdf@1.2` `render_document(spec)` QR Blocks
- `qr`: `{ type: "qr", data: str, size?: 72.0, ecc?: "L"|"M"|"Q"|"H", quiet_zone?: 4, align?: "left"|"center"|"right", caption?: str, radius?: f64, border?: bool, bg?: str }` — 100% vector PDF rectangles (`re f`); empty `data` returns `bad_request`.
- `qr_panel`: `{ type: "qr_panel", data: str, size?: 78.0, ecc?: "M", quiet_zone?: 4, title?: str, radius?: 6.0, bg?: str, border?: true, items: list<{ label: str, value: str, mono?: bool }> }` — QR left + wrapped metadata right (Courier `/F3` when `mono: true` for >300-char SAT seals / `Cadena Original`), with automatic page break if it does not fit.

## 4. ABI v1 Manifest Structure (`manifest.json`)
- Top-level fields: `abi: 1`, `id`, `ver`, `caps`, `types` (`@ExtType` structs), `errs`, `fns`.
- Function fields: `args` (`{ n, t, opt? }`), `ret`, `async` (if `true`, UI callers require `@err` -> `E_MISSING_ERR_HANDLER`), `scope`, `errs`, `rt_safe` (for `#JOB:RT` calls).
- **Scoping:** `scope` accepts `client`, `server`, `web`, `android`, `ios`, `desktop`.
  - Calling a server-only `#EXT` function from UI emits `E_EXT_SERVER_ONLY`.
  - Calling a client-only `#EXT` function from `#API`/`#MW`/`#FN` emits `E_EXT_CLIENT_ONLY`.
- **Platform sections (optional):**
  - `web`: `entry`, `sources`, `client_wasm` (Web Worker runner).
  - `android`: `dependencies`, `gradle_plugins`, `config_files`, `service_classes`.
  - `ios`: `spm_packages`, `frameworks`, `info_plist`, `sources`, `resources`, `service_classes`.
  - `rust`: native crate binding spec.
  - `c`: C99 headers/sources for `aion_build_rt` / `aion_build_esp32`.
  - `widgets`: native UI widgets (`#N_map:maps.MapView[320,240,19.43,-99.13]{}`).
  - `icons`: external SVG icon packs referenced as `ICON{"alias:name"}`.

## 5. Managing Plugins via CLI & MCP `aion_ext`
MCP `aion_ext` actions: `"catalog" | "install" | "sync" | "checkout" | "build" | "new" | "unlink" | "export_repo"`.
- **Browse:** `aion ext catalog [--query <q>]`
- **Install & lock:** `aion ext install <org/pkg[@ver] | github.com/owner/repo[@tag] | local-dir> [--global]` and `aion ext sync`. Pins SHA-256 hashes in `aion.lock` and records dependencies in `aion.toml`.
- **Editable mode (`go.work`-style):**
  1. `aion ext checkout <org/pkg | repo | local-dir> [--dir <path>]` -> writes `.aion/ext-overrides.json`, returns `source_dir`.
  2. Edit `manifest.json` and plugin sources directly.
  3. `aion ext build <org/pkg | local-dir> [--no-install]` -> validates ABI v1, builds `wasm32-unknown-unknown` if `Cargo.toml` exists, hot-syncs into `./.aion/ext/`.
  4. `aion ext unlink <org/pkg>` -> removes override and returns to locked releases.
- **Scaffold / Export:** `aion ext new <org/pkg> [--template wasm|hybrid|c-rt] [--dir <path>]`, `aion ext export-repo <org/pkg> [--out <dir>]`.
- **Inspect / List / Remove:** `aion ext <list|remove|inspect>`.

## 6. Client Config (`[client_env]` / `[ext.<name>]`) & Headless Mocking (`ext_mocks`)
- Put public client config (e.g. `FIREBASE_PROJECT_ID`) under `[client_env]` in `aion.toml`; exposed as `clientEnv` in `aion_bundle.json`.
- Put per-plugin config under `[ext.<name>]` in `aion.toml` (e.g. `[ext.firebase_analytics]` with `google_services_json`, `google_service_info_plist`, `collect_ad_id = true|false`, `measurement_id`, `api_secret`, `debug_mode`). Exposed as `extConfig` and merged into `clientEnv` as `<NAME>_<KEY>` without overriding explicit `[client_env]` entries.
- Android builds automatically resolve `platform(...)` / `bom:...` Gradle dependencies, deduplicate `gradle_plugins` (incl. `com.google.gms.google-services`), copy `config_files` from `[ext.<name>]` or project root into `:app`, and strip `AD_ID` via `tools:node="remove"` when `collect_ad_id = false`.
- iOS builds resolve `resources` (e.g. `GoogleService-Info.plist`) from `[ext.<name>]` or project root.
- In `aion_sim`, mock any `#EXT` function (including error paths):
  ```json
  {
    "ext_mocks": {
      "auth.sign_in_email": { "uid": "u1", "email": "ana@example.com" },
      "upd.check": { "$err": "network_error" }
    }
  }
  ```
