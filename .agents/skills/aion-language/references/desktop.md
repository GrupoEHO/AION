# AION Desktop OS Bridge, Filesystem, Updater & WebSockets (`references/desktop.md`)

Read this reference when building or modifying native desktop apps (Windows / macOS / Linux) using `aion/desktop@1.0`, `aion/fs@1.0`, `aion/updater@1.0`, `aion/ws@1.0`, keyboard shortcuts (`@key`), context menus (`@context`), drag & drop, or `aion_build_desktop`.

## 1. Architecture & Packaging
- For local/compute-only desktop apps (SQLite, filesystem, math, native dialogs), **omit `#SRV` completely**.
- For desktop apps calling an external REST API, use `#SRV_api:REMOTE[...]` (see `references/backend_and_server.md`).
- Build command / MCP:
  - `aion build desktop|macos|linux|windows [--release|--debug] [--generate-only] [--codegen-rust] [--installer] [--sign-identity <id>] [--bundle-id <id>] [file.aion]`
  - MCP `aion_build_desktop` produces standalone `AIONBIN1` executables (or `--codegen-rust` for a Rust + WebView project).

## 2. Native Desktop OS Bridge (`#EXT:desk = "aion/desktop@1.0"`)
Verified against `manifests/aion-desktop-1.0.0.json` (`caps: ["ui", "fs_read", "fs_write"]`):
- Types: `@WindowInfo { width:i32, height:i32, maximized:bool, fullscreen:bool, platform:str }`.
- Errors: `cancelled`, `dialog_failed`, `window_error`, `open_failed`, `secret_error`, `print_failed`.

| Function | Signature | Notes |
| :--- | :--- | :--- |
| `open_file` | `(title:str, extensions:str?) -> str` | Native open-file dialog (`rfd`) |
| `open_files` | `(title:str, extensions:str?) -> list<str>` | Multi-file dialog |
| `save_file` | `(title:str, default_name:str?, extensions:str?) -> str` | Native save dialog |
| `pick_dir` | `(title:str) -> str` | Directory picker |
| `confirm` | `(title:str, message:str) -> bool` | Native Yes/No dialog |
| `alert` | `(title:str, message:str) -> void` | Native alert dialog |
| `set_title` | `(title:str) -> void` | Update window title |
| `set_size` | `(width:i32, height:i32) -> void` | Resize window |
| `minimize` | `() -> void` | Minimize window |
| `maximize` | `(enabled:bool?) -> void` | Toggle/set maximize |
| `set_fullscreen` | `(enabled:bool) -> void` | Toggle fullscreen |
| `set_always_on_top` | `(enabled:bool) -> void` | Pin window on top |
| `window_info` | `() -> @WindowInfo` | Query current window state |
| `open_external` | `(url_or_path:str) -> bool` | Open URL/file in OS handler |
| `secret_set` | `(service:str, account:str, value:str) -> bool` | OS Keychain / Secret Service / DPAPI |
| `secret_get` | `(service:str, account:str) -> str` | Retrieve stored secret |
| `secret_del` | `(service:str, account:str) -> bool` | Delete stored secret |
| `list_printers` | `() -> list<str>` | List OS printers |
| `print_pdf` | `(path:str, printer:str?) -> bool` | Send PDF to printer |
| `open_window` | `(title:str, route:str, width:i32?, height:i32?) -> bool` | Secondary native window (`tao` IPC) |
| `quit` | `() -> void` | Exit application |

## 3. Built-in Filesystem (`#EXT:fs = "aion/fs@1.0"`)
Verified against `manifests/aion-fs-1.0.0.json` (`caps: ["fs_read", "fs_write"]`):
- `read_text(path:str) -> str`
- `write_text(path:str, content:str) -> void`
- `append_line(path:str, line:str) -> void`
- `read_csv(path:str) -> list<any>`
- `write_csv(path:str, headers:list<str>, rows:list<any>) -> i32`
- `exists(path:str) -> bool`
- Errors: `not_found`, `path_traversal`, `io_error`, `invalid_csv`.
- Enforces strict root jailing by default on servers (`AION_FS_ROOT` or current working directory; set `AION_FS_ALLOW_UNJAILED=1` to opt out), and supports user-selected / drag-and-dropped paths (`aion:file-drop`) on desktop.

## 4. Signed Desktop Auto-Updater (`#EXT:upd = "aion/updater@1.0"`)
Verified against `manifests/aion-updater-1.0.0.json` (`scope: ["client"]`):
- Type: `@UpdateInfo { available:bool, version:str, url:str, sha256:str, notes:str }`.
- `check(manifest_url:str, current_version:str) -> @UpdateInfo` (async, requires `@err`)
- `download_and_verify(url:str, expected_sha256:str, dest_path:str) -> bool` (async, requires `@err`)
- `install_and_restart(artifact_path:str) -> void`
- Errors: `network_error`, `invalid_manifest`, `checksum_mismatch`, `download_failed`, `install_failed`.

## 5. Direct Client WebSockets (`#EXT:ws = "aion/ws@1.0"`)
Verified against `manifests/aion-ws-1.0.0.json` (`scope: ["client"]`, works on Web & Desktop with zero local backend):
- `connect(url:str) -> str` (async, requires `@err`, returns `conn_id`)
- `send(conn_id:str, message:str) -> bool`
- `poll(conn_id:str) -> list<str>` (drain incoming messages on `@tick`)
- `is_open(conn_id:str) -> bool`
- `close(conn_id:str) -> void`
- Errors: `invalid_url`, `connect_failed`, `not_connected`, `send_failed`.

## 6. Keyboard Shortcuts, Context Menus & Desktop UI
- Keyboard shortcuts (`Ctrl` auto-maps to `⌘` on macOS):
  ```aion
  @key<Ctrl+S>->RUN(#ACT_save)
  @key<Escape> if #S_modal -> #S_modal = false
  ```
- Right-click context menu:
  ```aion
  @context->{ #S_selected = item.id; #S_ctx_open = true }
  ```
- Drag & drop file events: `aion:file-drop`.
- Standard desktop workspace components from `#USE "aion/ui"`: `UiSidebar`, `UiToolbar`, `UiTabs`, `UiDataTable` (see `references/ui_and_state.md`).

## 7. Headless Simulation in `aion_sim`
All desktop, filesystem, updater, and WebSocket calls are simulable without a GUI window:
- `desktop_mocks` — mock `aion/desktop` calls (`open_file`, `confirm`, `secret_get`, etc.).
- `fs_mocks` — mock `aion/fs` reads/writes (`read_text`, `read_csv`, `exists`, etc.).
- `ext_mocks` — mock `aion/updater`, `aion/ws`, and any `#EXT` function (use `{"$err": "code"}` to test `@err` branches).
