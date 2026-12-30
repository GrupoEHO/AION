---
name: aion-language
description: >-
  Complete language specification, syntax reference, CLI, and MCP workflow for AION
  (AI-Oriented Native Full-Stack Language). Trigger automatically whenever the user
  mentions AION, `.aion` files, `aion_check`, `aion_create`, `aion_layout_tree`, or
  asks to build, scaffold, edit, check, or run an AION application.
---

# AION Language Reference & Agent Router

**AION** is a flat-graph, full-stack programming language compiled by a Rust toolchain (`aion` CLI + `aion` MCP server) installed globally on this machine.

> **Progressive Disclosure:** Read only the submodule reference you need for the current task.

| Task Area | Reference File |
| :--- | :--- |
| **UI, State, `#CMP`, `#THEME`, `aion/ui`, `CANVAS`, `LIST`, `ROUTER`, `#TEST:UI`** | [references/ui_and_state.md](./references/ui_and_state.md) |
| **Backend (`#SRV:HTTP`/`REMOTE`), `#MW`, `#M`, `#API`, `#FN`, `#JOB`, `#TASK`, `aion/sqlite`, `#TEST:API`** | [references/backend_and_server.md](./references/backend_and_server.md) |
| **Desktop (`aion/desktop`, `aion/fs`, `aion/updater`, `aion/ws`, `@key`, `@context`)** | [references/desktop.md](./references/desktop.md) |
| **External Modules (`#EXT`, ABI v1, `ext-registry.json`, `aion_ext`, `scope`, `ext_mocks`)** | [references/ext_modules.md](./references/ext_modules.md) |
| **Robotics & Hard Real-Time (`#JOB:RT`, `aion/robotics`, `linux-rt`/`zephyr`, ESP32, `wgpu` embedded)** | [references/robotics_and_rt.md](./references/robotics_and_rt.md) |
| **CLI Flags, Multi-Platform Builds, `aion.toml`, Android/iOS/Web/Server/Docker** | [references/deploy_and_cli.md](./references/deploy_and_cli.md) |

## 1. Core Architectural Rules
0. **Mandatory AI-First Guidelines:** Always respect `DESIGN_GUIDELINES.md` and `ARCHITECTURE.md`. Use explicit canonical `key:value` UI props (`w:`, `h:`, `r:`, `bg:`, `pad:`, `pad_x:`, `pad_y:`, `gap:`, `dir:col|row`, `justify:start|center|end|space_between|space_around`, `align:start|center|end|stretch`, `bind:`, `open:`, `initial:`) and semantic IDs (`#M_User`, `#API_save`, `#S_total`, `#C_pct`, `#ACT_reset`, `#N_root`). Legacy positional UI arguments emit `W_POSITIONAL_UI_ARGS`.
1. **Zero Nesting (Flat Graph):** Never nest widget trees or top-level declarations. Every declaration is a top-level flat node (`#CFG`, `#EXT`, `#USE`, `#USE_DEFERRED`, `#SRV`, `#MW`, `#E`, `#M`, `#API`, `#FN`, `#JOB`, `#TASK`, `#THEME`, `#TEST`, `#S`, `#C`, `#ACT`, `#CMP`, `#N`).
2. **Single Contract (`#M`):** Data models generate Protobuf + typed backend/frontend contracts simultaneously.
3. **External Modules (`#EXT`):** Never hardcode databases, providers, or hardware SDKs. Always call `aion_inspect_ext` first (see [references/ext_modules.md](./references/ext_modules.md)).
4. **Mandatory `@err` Handler:** Every UI node (`#N`) invoking `CALL(#API..., ...)`, `LOAD_MODULE(...)`, `NAV(<deferred_entry>)`, or an async `#EXT` function (directly, in a block, or via `RUN(#ACT_...)`) MUST declare `@err->...` (`E_MISSING_ERR_HANDLER`). Respect `#EXT` `scope` (`E_EXT_SERVER_ONLY`, `E_EXT_CLIENT_ONLY`) and `#USE_DEFERRED` module boundaries (`E_DEFERRED_BOUNDARY_VIOLATION`, `E_UNDECLARED_MODULE_DEP`, `E_MODULE_CYCLE`).
5. **Layout Safety & Strict Types:** Every UI tree is statically laid out with Taffy for `mobile` (`390x844`) and `desktop` (`1440x900`); overflows emit `E_UI_OVERFLOW`. `MODAL`, `SW`, `visible`, and `if` require strict `bool` (never `0`/`1`). `CANVAS` commands are statically schema-checked (`E_CANVAS_*`).
6. **Direct Client Networking:** When consuming an existing external REST API from Web, Desktop, or Mobile, **always** declare `#SRV_api:REMOTE[url:"...", auth:#S_token]` — never create a local `#SRV_main:HTTP` proxy. For local/compute-only apps, omit `#SRV`.

## 2. Types
- **Primitives:** `i32`, `i64`, `u64`, `f64`, `str`, `bool`, `bytes`, `ts`, `void`, `any`
- **Composites:** `list<T>`, `map<K,V>`, `opt<T>` (unwrap safely with `expr ?? fallback`)
- **Models & Enums:** `#M_User`, `#E_Status` (`#E_Status:ENUM{Idle, Loading, Done, Error}`, variants `#E_Status.Idle`)
- **External ABI structs:** `@AuthUser`, `@WindowInfo`, `@UpdateInfo`

## 3. The 16 Frozen Base UI Primitives (`aion-ui`)
Any widget outside these 16 primitives **must** come from `#USE` (pure AION `#CMP_*`, e.g. `#USE "aion/ui"`) or `#EXT` (native widget manifest):
- **Structure & Navigation (6):** `ROOT`, `FLEX`, `LIST`, `ROUTER`, `MODAL`, `NAV`
- **Input / Forms (4):** `BTN`, `INP`, `SEL`, `SW`
- **Presentation & Graphics (6):** `TXT`, `IMG`, `ICON`, `PROG`, `RING`, `CANVAS`

For full properties, `aion/ui` kit, `FLEX` responsive props, `CANVAS` schemas, and `ROUTER` multi-screen rules, read [references/ui_and_state.md](./references/ui_and_state.md).

## 4. Minimal Quick-Start Example (Direct REST `#SRV:REMOTE`)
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

## 5. MCP Tools Summary (21 Tools)
- **Scaffold & Spec:** `aion_create`, `aion_spec`, `aion_inspect_ext`, `aion_ext` (`catalog` | `install` | `sync` | `checkout` | `build` | `new` | `unlink` | `export_repo`)
- **Check, Patch & Query:** `aion_check` (`auto_fix`), `aion_autofix`, `aion_patch` (`UPSERT`, `SET_PROP`, `APPEND_EVENT`, `REPLACE_EVENTS`, `RENAME_ID`, `DEL`), `aion_query` (`summary` | `refs` | `subtree` | `orphans`), `aion_layout_tree` (`mobile` | `desktop`)
- **Test, Preview & Simulate:** `aion_test`, `aion_sim` (`ext_mocks`, `desktop_mocks`, `fs_mocks`, `rt_step`), `aion_preview` (`render` | `capture` | `devices` | `command`)
- **Platform Builds:** `aion_build_web`, `aion_build_android`, `aion_build_ios`, `aion_build_windows`, `aion_build_desktop`, `aion_build_server`, `aion_build_esp32`, `aion_build_rt`, `aion_build_embedded`

## 6. Mandatory Agent Workflow
1. **NEVER edit generated artifacts under `build/`** — always edit `.aion` sources (or compiler generators if fixing an AION bug).
2. For new projects, call `aion_create` (or `aion create <name>`).
3. **Explore before editing:** call `aion_query` (`summary`, `subtree`, or `refs`) and `aion_spec` when unsure. Always pass `file_path` and prefer `aion_patch` in canonical AION syntax (never raw AST JSON).
4. Call `aion_inspect_ext` before writing any `#EXT` calls.
5. Read the relevant `references/*.md` file for the submodule you are editing.
6. Run `aion_autofix` / `aion_check` until `ok: true` with `0` errors and `0` `W_POSITIONAL_UI_ARGS` warnings.
7. Run `aion_test` (for `#TEST:UI`/`#TEST:API`) and `aion_layout_tree` for both `mobile` and `desktop` to confirm zero overflows.
8. For UI changes, call `aion_preview` (`mode: "render"` or `"capture"`); for `#S`/`#C`/`#ACT`/event/`#JOB:RT` logic changes, run `aion_sim` with `assert` (signals like `#C_total`, or rendered-view keys `text:#N_id`, `text_contains:#N_id`, `value:#N_id`, `visible:#N_id`, `enabled:#N_id`, `count:#N_id`, `storage_not_contains`; use `[row]` suffix inside `LIST` row templates, e.g. `text:#N_row_txt[1]`).
9. **Response Format (TEL — localized to user's language):** Short, direct sentences; active voice; one fact per bullet; zero filler; exact identifiers (`#ID`, file paths, tool names, error codes, verified statuses).
