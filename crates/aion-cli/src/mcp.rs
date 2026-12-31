use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use aion_ast::{
    apply_patches_to_source, format_node, DiagnosticReport, NodeId, NodeKind, PatchDelta, PatchOp,
    PatchReport, Program, UiArg,
};
use aion_checker::check_program;
use aion_ext::{manifest_to_wit, ExtRegistry};
use aion_parser::{
    parse_file_with_includes, parse_file_with_includes_overlay, parse_program,
    parse_program_with_stdlib, resolve_program_includes, resolve_std_lib,
};
use aion_runtime_ui::{compute_layout, SignalStore, Viewport};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: String,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i32,
    message: String,
}

/// Runs the AION Model Context Protocol (MCP) JSON-RPC 2.0 server over `reader` / `writer` (typically `stdio`).
pub fn serve_mcp_stdio<R: BufRead, W: Write>(
    reader: R,
    mut writer: W,
    registry: &ExtRegistry,
) -> std::io::Result<()> {
    for line in reader.lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: JsonRpcRequest = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(err) => {
                let resp = JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32700,
                        message: format!("parse error: {err}"),
                    }),
                };
                let serialized = serde_json::to_string(&resp)
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
                writeln!(writer, "{serialized}")?;
                writer.flush()?;
                continue;
            }
        };

        if let Some(resp) = handle_mcp_request(req, registry) {
            let serialized = serde_json::to_string(&resp)
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
                writeln!(writer, "{serialized}")?;
            writer.flush()?;
        }
    }
    Ok(())
}

fn handle_mcp_request(req: JsonRpcRequest, registry: &ExtRegistry) -> Option<JsonRpcResponse> {
    // Notifications have no `id` and expect no reply.
    let id = req.id?;

    let resp = match req.method.as_str() {
        "initialize" => JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: Some(json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {
                    "tools": {}
                },
                "serverInfo": {
                    "name": "aion-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                }
            })),
            error: None,
        },
        "ping" => JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: Some(json!({})),
            error: None,
        },
        "tools/list" => JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: Some(json!({ "tools": tool_definitions() })),
            error: None,
        },
        "tools/call" => {
            let name = req.params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = req
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match call_tool(name, &args, registry) {
                Ok((payload, is_error)) => JsonRpcResponse {
                    jsonrpc: "2.0",
                    id,
                    result: Some(json!({
                        "content": [{
                            "type": "text",
                            "text": serde_json::to_string_pretty(&payload).unwrap_or_default()
                        }],
                        "isError": is_error
                    })),
                    error: None,
                },
                Err(msg) => JsonRpcResponse {
                    jsonrpc: "2.0",
                    id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: msg,
                    }),
                },
            }
        }
        other => JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code: -32601,
                message: format!("method not found: `{other}`"),
            }),
        },
    };

    Some(resp)
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "aion_check",
            "description": "Parse and validate an AION program (types, circular refs, #EXT ABI contracts, @err handlers, CANVAS ops, strict booleans, and UI layout overflow). Accepts `file_path` (preferred, resolves #USE) or inline `source`. Set `auto_fix: true` to automatically apply deterministic `suggested_patch` fixes (and `write: true` to save to `file_path`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .aion file on disk (preferred; resolves #USE includes)." },
                    "source": { "type": "string", "description": "Inline AION source code (alternative to file_path)." },
                    "auto_fix": { "type": "boolean", "default": false, "description": "Automatically apply deterministic non-destructive `suggested_patch` fixes (up to 5 passes) and re-check." },
                    "write": { "type": "boolean", "default": false, "description": "When `auto_fix` is true and `file_path` is provided, overwrite `file_path` with canonical `formatted_source`." }
                }
            }
        },
        {
            "name": "aion_patch",
            "description": "Transactionally apply lossless surgical AI-First patches (preserving `//` comments and automatically routing `#ID` edits across `#USE` files). Supports UPSERT/SET_PROP/APPEND_EVENT/REPLACE_EVENTS/RENAME_ID/DEL in AION syntax or AST PatchOp. Accepts `file_path` (preferred) or inline `source`. When `write: true`, returns a compact token-saving response (`touched_nodes`, `written_files`, `check_report`) unless `include_source`/`include_ast` are enabled.",
            "inputSchema": {
                "type": "object",
                "required": ["patches"],
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .aion file on disk (preferred; routes edits automatically across `#USE` files)." },
                    "source": { "type": "string", "description": "Inline AION source code (alternative to file_path)." },
                    "patches": {
                        "description": "A single patch object or array of patch objects. High-level ops: {op:'UPSERT', code:'#N_...'}, {op:'SET_PROP', id:'#N_...', prop:'bg', value:'#2563EB'}, {op:'APPEND_EVENT', id:'#N_...', code:'@err->TOAST(\"Error\")'}, {op:'REPLACE_EVENTS', id:'#N_...', event:'tap', code:'@tap->...'}, {op:'RENAME_ID', from:'#S_old', to:'#S_new'}, {op:'DEL', id:'#N_...'}, or low-level AST PatchOp."
                    },
                    "write": {
                        "type": "boolean",
                        "default": false,
                        "description": "When `file_path` is provided and validation succeeds, surgically write modified file(s) back to disk preserving comments."
                    },
                    "write_path": {
                        "type": "string",
                        "description": "Optional path to write patched source if validation succeeds."
                    },
                    "include_source": {
                        "type": "boolean",
                        "description": "Include full `formatted_source` in the response (defaults to `false` when `write: true` or `write_path` is set to save tokens; `true` otherwise)."
                    },
                    "include_ast": {
                        "type": "boolean",
                        "default": false,
                        "description": "Include serialized AST `program` in the response (defaults to `false` to save tokens)."
                    }
                }
            }
        },
        {
            "name": "aion_inspect_ext",
            "description": "Inspect registered #EXT ABI manifests (functions, types, widgets, icons, errors, WIT interface, and active editable source_dir if checked out).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "module_id": { "type": "string", "description": "Optional module id (e.g. aion/mongo)." },
                    "version": { "type": "string", "description": "Optional version constraint (e.g. 1.2)." }
                }
            }
        },
        {
            "name": "aion_ext",
            "description": "Manage external #EXT repositories: browse `ext-registry.json` (`catalog`), install from catalog/GitHub (`install`/`sync`), open a plugin repo locally in `go.work`-style editable mode (`checkout`), rebuild & hot-sync after editing (`build`), scaffold a new standalone GitHub plugin repo (`new`), remove an editable override (`unlink`), or extract an in-repo plugin into a standalone repo (`export_repo`).",
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["catalog", "install", "sync", "checkout", "build", "new", "unlink", "export_repo"],
                        "description": "External #EXT lifecycle operation to perform."
                    },
                    "module": {
                        "type": "string",
                        "description": "Module ID (e.g. `aion/sat`), GitHub spec (`github.com/owner/repo@v1.0.0`), or local directory path."
                    },
                    "query": {
                        "type": "string",
                        "description": "Optional search filter for `catalog`."
                    },
                    "template": {
                        "type": "string",
                        "enum": ["wasm", "hybrid", "c-rt"],
                        "default": "wasm",
                        "description": "Template for `new`."
                    },
                    "dir": {
                        "type": "string",
                        "description": "Optional target directory for `checkout`, `new`, or `export_repo`."
                    },
                    "project_dir": {
                        "type": "string",
                        "description": "Optional AION app project directory (defaults to current working directory)."
                    },
                    "global": {
                        "type": "boolean",
                        "default": false,
                        "description": "Install into `~/.aion/ext` instead of project-local `./.aion/ext`."
                    },
                    "install": {
                        "type": "boolean",
                        "default": true,
                        "description": "For `build`: hot-sync the compiled plugin into `.aion/ext` immediately."
                    }
                }
            }
        },
        {
            "name": "aion_layout_tree",
            "description": "Compute the Taffy Flexbox layout boxes and detect UI overflows for mobile (390x844) or desktop (1440x900). Accepts `file_path` or `source`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .aion file on disk (preferred; resolves #USE includes)." },
                    "source": { "type": "string", "description": "Inline AION source code (alternative to file_path)." },
                    "viewport": {
                        "type": "string",
                        "enum": ["mobile", "desktop"],
                        "default": "mobile"
                    }
                }
            }
        },
        {
            "name": "aion_query",
            "description": "Query an AION program graph without reading the entire file. Modes: `summary`, `refs` (readers/writers/parents/callers of `target`), `subtree` (descendants + snippet of `root`), `slice` (full surgical `.aion` code of one screen subtree + all referenced `#S`/`#C`/`#ACT`/`#API`/`#M`/`#E`/`#THEME` dependencies), and `orphans` (unused nodes).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .aion file on disk (preferred; resolves #USE includes)." },
                    "source": { "type": "string", "description": "Inline AION source code." },
                    "mode": {
                        "type": "string",
                        "enum": ["summary", "refs", "subtree", "slice", "orphans"],
                        "default": "summary"
                    },
                    "target": { "type": "string", "description": "Target node ID for `refs` mode (e.g. #S_total)." },
                    "root": { "type": "string", "description": "Root UI node ID for `subtree` or `slice` mode (e.g. #N_screen_quotes)." },
                    "prefix": { "type": "string", "description": "Optional module/ID prefix filter for `summary` and `orphans` (e.g. \"billing_\")." },
                    "file": { "type": "string", "description": "Optional source file filter for `summary` and `orphans` (e.g. \"modules/billing.aion\")." }
                }
            }
        },
        {
            "name": "aion_sim",
            "description": "Run a deterministic headless simulation of UI events (`init`, `tap`, `drag`, `change`, `tick`, `run`, `set`, `nav`) on an AION program and verify `assert` expectations on `#S`/`#C` signals, routes, toasts, beeps, and notifications.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .aion file on disk (preferred; resolves #USE includes)." },
                    "source": { "type": "string", "description": "Inline AION source code." },
                    "seed": {
                        "type": "object",
                        "description": "Optional initial `#S_*` signal overrides to preload before executing steps."
                    },
                    "now": {
                        "description": "Optional deterministic clock timestamp for `NOW()` as unix milliseconds (number) or UTC ISO-8601 string (e.g. \"2026-12-28T14:00:00Z\"). Defaults to current UTC system time."
                    },
                    "screen": {
                        "type": "string",
                        "description": "Optional initial active `#N_*` screen inside a `ROUTER` to preload before executing steps."
                    },
                    "steps": {
                        "type": "array",
                        "items": { "type": "object" },
                        "description": "Ordered simulation steps: {event:'init'}, {tap:'#N_btn'}, {context:'#N_row'}, {key:'Ctrl+S', node?:'#N_inp'}, {change:'#N_inp', value:'hi'}, {tick:3}, {run:'#ACT_reset'}, {set:'#S_x', value:10}, {nav:'#N_scr2'}."
                    },
                    "desktop_mocks": {
                        "type": "object",
                        "description": "Optional deterministic mock replies for `aion/desktop` dialogs (`open_file`, `open_files`, `save_file`, `pick_dir`, `confirm`)."
                    },
                    "fs_mocks": {
                        "type": "object",
                        "description": "Optional in-memory virtual files (`{ \"path.txt\": \"contents\" }`) for headless `aion/fs` simulation."
                    },
                    "ext_mocks": {
                        "type": "object",
                        "description": "Optional deterministic mock replies or `{\"$err\": \"code\"}` errors keyed by `<alias>.<method>` or `<module_id>.<method>` (e.g. `auth.sign_in_email`) for client `#EXT` simulation."
                    },
                    "assert": {
                        "type": "object",
                        "description": "Expected final values keyed by signal ID (#S_*, #C_*), `fs:<path>`, `desktop_title`/`desktop_width`/`desktop_height`/`desktop_minimized`/`desktop_maximized`/`desktop_fullscreen`/`desktop_always_on_top`/`desktop_quit`, or active_route / beeps / toasts_count / notifications_count. Rendered-view assertions keyed `<kind>:#N_id` observe what the user would see: `text` (interpolated text, exact), `text_contains` (substring), `value` (bound value of INP/SEL/SW), `visible` (mounted under ROOT, `visible:` true, active ROUTER branch, open MODAL), `enabled` (not `disabled:`), `count` (LIST rows, or rows of a LIST where a row-template node is visible). Nodes inside a LIST row template accept a row suffix, e.g. `text:#N_row_title[2]` (default row 0). `storage_not_contains` takes a string or array of strings and asserts none appear in any persisted (`@persist` non-`@sensitive`) signal value."
                    }
                }
            }
        },
        {
            "name": "aion_preview",
            "description": "Preload state/screen, navigate UI steps, visualize changes as a deterministic SVG (zero deps, all 16 primitives + Taffy layout + overflow overlay + theme tokens + device frame) or capture live PNG screenshots and send live commands across Web, Android, and iOS.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .aion file on disk." },
                    "source": { "type": "string", "description": "Inline AION source code." },
                    "platform": { "type": "string", "enum": ["web", "android", "ios"], "default": "web", "description": "Target UI platform frame/runtime." },
                    "mode": { "type": "string", "enum": ["render", "capture", "devices", "command"], "default": "render", "description": "`render`: deterministic SVG preview; `capture`: live PNG screenshot via Chrome/adb/simctl; `devices`: list available targets; `command`: send preload/nav/tap/change/reload command to running dev server or adb." },
                    "viewport": { "type": "string", "enum": ["mobile", "tablet", "desktop", "ipad"], "description": "Target viewport preset (defaults to mobile)." },
                    "theme": { "type": "string", "enum": ["light", "dark"], "description": "Optional #THEME mode override." },
                    "screen": { "type": "string", "description": "Optional initial `#N_*` screen inside a ROUTER to preload." },
                    "seed": { "type": "object", "description": "Optional `#S_*` initial values to preload before rendering." },
                    "now": { "description": "Optional deterministic clock timestamp for `NOW()` as unix milliseconds (number) or UTC ISO-8601 string. Defaults to current UTC system time." },
                    "steps": { "type": "array", "items": { "type": "object" }, "description": "Optional navigation/interaction steps (same format as `aion_sim`) to replay before rendering." },
                    "assert": { "type": "object", "description": "Optional assertions checked after replay." },
                    "ext_mocks": { "type": "object", "description": "Optional `#EXT` mock replies for headless replay." },
                    "output_path": { "type": "string", "description": "Optional output file path (.svg or .png)." },
                    "target_url": { "type": "string", "description": "Live dev server URL for `mode:'capture'` (web) or `mode:'command'` (default http://127.0.0.1:8080)." },
                    "device": { "type": "string", "description": "Optional Android serial/AVD or iOS simulator UDID (defaults to active/booted)." },
                    "command": { "type": "object", "description": "Live command payload for `mode:'command'` (e.g. `{type:'preload', screen:'#N_home', seed:{...}}`, `{type:'nav', screen:'#N_cards'}`, `{type:'tap', node:'#N_btn'}`, `{type:'change', node:'#N_inp', value:'hi'}`, `{type:'reload'}`)." }
                }
            }
        },
        {
            "name": "aion_test",
            "description": "Execute all native `#TEST_*:UI`, `#TEST_*:API`, and `#TEST_*:PROP` property-based blocks headlessly in milliseconds with incremental content-addressed `#ID` subgraph caching and return structured pass/fail JSON.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .aion file on disk." },
                    "source": { "type": "string", "description": "Inline AION source code." }
                }
            }
        },
        {
            "name": "aion_autofix",
            "description": "Automatically apply all deterministic `suggested_patch` fixes from `aion_check` (and canonicalize syntax) in a single atomic call until convergence. When `file_path` is given and `write` is true (default), writes the repaired source back to disk.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .aion file on disk." },
                    "source": { "type": "string", "description": "Inline AION source code." },
                    "write": { "type": "boolean", "default": true, "description": "Write repaired source back to `file_path` when fixes were applied." }
                }
            }
        },
        {
            "name": "aion_create",
            "description": "Scaffold a canonical minimal AION project (aion.toml, app.aion, AGENTS.md) ready for AI development.",
            "inputSchema": {
                "type": "object",
                "required": ["name"],
                "properties": {
                    "name": { "type": "string", "description": "Project directory name (e.g. xion)." },
                    "dir": { "type": "string", "description": "Optional parent directory path (defaults to current working directory)." }
                }
            }
        },
        {
            "name": "aion_spec",
            "description": "Return the single-source-of-truth AION language specification: all 16 frozen UI primitives, named props, CANVAS ops, #S/#C/#ACT/#CMP nodes, events, std functions, and MCP tools.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "aion_build_android",
            "description": "Validate an AION program and compile it into an Android App Bundle (.aab) via Gradle. Accepts `file_path` or `source`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .aion file on disk." },
                    "source": { "type": "string", "description": "Inline AION source code." },
                    "app_id": { "type": "string", "default": "com.aion.app" },
                    "app_name": { "type": "string", "default": "AION App" },
                    "version_code": { "type": "integer", "default": 1 },
                    "version_name": { "type": "string", "default": "0.1.0" },
                    "api_base_url": { "type": "string" },
                    "out_dir": { "type": "string", "default": "build/android" },
                    "debug": { "type": "boolean", "default": false },
                    "generate_only": { "type": "boolean", "default": false }
                }
            }
        },
        {
            "name": "aion_build_web",
            "description": "Validate an AION program and compile a standalone static Web bundle (index.html, aion_bundle.json, schema.proto, manifest.webmanifest, sw.js) ready for hosting. Accepts `file_path` or `source`. Reads branding/version defaults (`name`, `version`, `icon`, `short_name`, `theme_color`, `background_color`, `lang`, `routing`) from `aion.toml` next to `file_path` (or CWD), and copies static files from `web/`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .aion file on disk." },
                    "source": { "type": "string", "description": "Inline AION source code." },
                    "app_name": { "type": "string", "description": "Optional override for app name (defaults to `aion.toml` `name`, else `AION App`)." },
                    "version_name": { "type": "string", "description": "Optional override for version name (defaults to `aion.toml` `version`, else `0.1.0`)." },
                    "build_number": { "type": "integer", "description": "Optional override for build number (defaults to `aion.toml` `+build`, else `1`)." },
                    "api_base_url": { "type": "string" },
                    "out_dir": { "type": "string", "default": "build/web" },
                    "release": { "type": "boolean", "default": true },
                    "wasm": { "type": "boolean", "default": false, "description": "Compile Rust taffy + Signals runtime to WebAssembly (.wasm)." }
                }
            }
        },
        {
            "name": "aion_build_ios",
            "description": "Validate an AION program, generate a native SwiftUI Xcode project, and compile an iOS .app (Simulator/Device) or .ipa archive via xcodebuild. Accepts `file_path` or `source`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .aion file on disk." },
                    "source": { "type": "string", "description": "Inline AION source code." },
                    "bundle_id": { "type": "string", "default": "com.aion.app" },
                    "app_name": { "type": "string", "default": "AION App" },
                    "version_name": { "type": "string", "default": "0.1.0" },
                    "build_number": { "type": "integer", "default": 1 },
                    "icon": { "type": "string", "description": "Optional path to .icns, .png, or .ico app icon (overrides aion.toml icon)." },
                    "api_base_url": { "type": "string" },
                    "out_dir": { "type": "string", "default": "build/ios" },
                    "debug": { "type": "boolean", "default": false },
                    "simulator": { "type": "boolean", "default": false },
                    "ipa": { "type": "boolean", "default": false },
                    "no_codesign": { "type": "boolean", "default": true },
                    "team_id": { "type": "string" },
                    "generate_only": { "type": "boolean", "default": false }
                }
            }
        },
        {
            "name": "aion_build_windows",
            "description": "Validate an AION program, generate a self-contained Rust + WebView2 (tao + wry) desktop project, and compile a single native Windows .exe. Accepts `file_path` or `source`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .aion file on disk." },
                    "source": { "type": "string", "description": "Inline AION source code." },
                    "app_name": { "type": "string", "default": "AION App" },
                    "version_name": { "type": "string", "default": "0.1.0" },
                    "build_number": { "type": "integer", "default": 1 },
                    "icon": { "type": "string", "description": "Optional path to .icns, .png, or .ico app icon (overrides aion.toml icon)." },
                    "width": { "type": "integer", "default": 1280 },
                    "height": { "type": "integer", "default": 820 },
                    "api_base_url": { "type": "string" },
                    "embed_backend": { "type": "boolean", "default": true, "description": "Embed local #SRV/#API backend (including aion/sqlite & aion/fs) inside the desktop binary when api_base_url is not set." },
                    "out_dir": { "type": "string", "default": "build/windows" },
                    "debug": { "type": "boolean", "default": false },
                    "generate_only": { "type": "boolean", "default": false }
                }
            }
        },
        {
            "name": "aion_build_desktop",
            "description": "Validate an AION program, generate a self-contained cross-platform native desktop project (Windows, macOS, Linux) via Rust + tao + wry, automatically embedding local #SRV/#API backends (with SQLite/FS) for local-first desktop execution, and optionally compile it. Accepts `file_path` or `source`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .aion file on disk." },
                    "source": { "type": "string", "description": "Inline AION source code." },
                    "platform": { "type": "string", "enum": ["auto", "windows", "macos", "linux"], "default": "auto" },
                    "target": { "type": "string", "description": "Optional Cargo target triple for cross-compilation." },
                    "app_name": { "type": "string", "default": "AION App" },
                    "version_name": { "type": "string", "default": "0.1.0" },
                    "build_number": { "type": "integer", "default": 1 },
                    "icon": { "type": "string", "description": "Optional path to .icns, .png, or .ico app icon (overrides aion.toml icon)." },
                    "width": { "type": "integer", "default": 1280 },
                    "height": { "type": "integer", "default": 820 },
                    "min_width": { "type": "integer", "default": 420 },
                    "min_height": { "type": "integer", "default": 520 },
                    "resizable": { "type": "boolean", "default": true },
                    "api_base_url": { "type": "string" },
                    "embed_backend": { "type": "boolean", "default": true },
                    "out_dir": { "type": "string", "default": "build/desktop" },
                    "debug": { "type": "boolean", "default": false },
                    "offline": { "type": "boolean", "default": false },
                    "stub_path": { "type": "string", "description": "Optional path to a prebuilt aion-desktop-stub binary." },
                    "codegen_rust": { "type": "boolean", "default": false, "description": "Opt-in: use legacy Rust/Cargo codegen instead of standalone AIONBIN1 bundling." },
                    "generate_only": { "type": "boolean", "default": false }
                }
            }
        },
        {
            "name": "aion_build_server",
            "description": "Validate and compile an AION backend (#SRV:HTTP, #M, #MW, #API, #FN, #JOB, #TASK, #EXT WASM) into a standalone native executable via AIONBIN1 without requiring rustc or cargo (opt-in --embed-web / --codegen-rust). Accepts `file_path` or `source`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .aion file on disk." },
                    "source": { "type": "string", "description": "Inline AION source code." },
                    "app_name": { "type": "string", "default": "aion_server" },
                    "app_version": { "type": "string", "default": "0.1.0+1" },
                    "out_dir": { "type": "string", "default": "dist/server" },
                    "target": { "type": "string", "description": "Optional target triple (e.g. x86_64-unknown-linux-musl, aarch64-apple-darwin)." },
                    "stub_path": { "type": "string", "description": "Optional path to a prebuilt aion-server-stub binary." },
                    "embed_web": { "type": "boolean", "default": false, "description": "Opt-in: embed static Web UI assets inside the single binary." },
                    "codegen_rust": { "type": "boolean", "default": false, "description": "Opt-in: use legacy Rust/Axum Cargo codegen instead of standalone AIONBIN1 bundling." },
                    "debug": { "type": "boolean", "default": false },
                    "offline": { "type": "boolean", "default": false },
                    "generate_only": { "type": "boolean", "default": false }
                }
            }
        },
        {
            "name": "aion_build_esp32",
            "description": "Validate and generate an ESP-IDF C IoT firmware project for ESP32/C3/C6/S3 (#JOB:EVERY FreeRTOS tasks, #SRV:REMOTE esp_http_client, #EXT esp32-wifi/gpio/adc/i2c/mqtt). Accepts `file_path` or `source`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .aion file on disk." },
                    "source": { "type": "string", "description": "Inline AION source code." },
                    "app_name": { "type": "string", "default": "aion_esp32_iot" },
                    "chip": { "type": "string", "enum": ["esp32", "esp32c3", "esp32c6", "esp32s3"], "default": "esp32" },
                    "out_dir": { "type": "string", "default": "build/esp32" },
                    "generate_only": { "type": "boolean", "default": true },
                    "flash": { "type": "boolean", "default": false },
                    "port": { "type": "string" }
                }
            }
        },
        {
            "name": "aion_build_rt",
            "description": "Validate and generate a hardware-agnostic zero-heap C99 Hard Real-Time project from `#JOB_*:RT[...]` nodes targeting `linux-rt` (PREEMPT_RT/POSIX: mlockall, SCHED_FIFO, clock_nanosleep, CPU affinity for Jetson/RPi/industrial PCs) or `zephyr` (Zephyr RTOS for STM32H7/RP2040/NXP/Pixhawk-class controllers). Accepts `file_path` or `source`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .aion file on disk." },
                    "source": { "type": "string", "description": "Inline AION source code." },
                    "app_name": { "type": "string", "default": "aion_rt_controller" },
                    "target": { "type": "string", "enum": ["linux-rt", "zephyr"], "default": "linux-rt" },
                    "out_dir": { "type": "string", "default": "build/rt" },
                    "generate_only": { "type": "boolean", "default": true }
                }
            }
        },
        {
            "name": "aion_build_embedded",
            "description": "Validate and package an AION UI app directly into a bare-GPU standalone executable (wgpu + taffy + Signals, zero WebView, zero Rust/Cargo on build host) via AIONBIN1. Accepts `file_path` or `source`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .aion file on disk." },
                    "source": { "type": "string", "description": "Inline AION source code." },
                    "app_name": { "type": "string", "default": "aion_embedded" },
                    "width": { "type": "integer", "default": 800 },
                    "height": { "type": "integer", "default": 480 },
                    "fullscreen": { "type": "boolean", "default": false },
                    "target": { "type": "string" },
                    "stub_path": { "type": "string" },
                    "out_dir": { "type": "string", "default": "dist/embedded" },
                    "offline": { "type": "boolean", "default": false }
                }
            }
        }
    ])
}

fn load_program_from_args(args: &Value) -> Result<Result<Program, Vec<aion_ast::Diagnostic>>, String> {
    if let Some(fp) = args
        .get("file_path")
        .or_else(|| args.get("path"))
        .and_then(Value::as_str)
    {
        return Ok(parse_file_with_includes(Path::new(fp)));
    }
    if let Some(source) = args.get("source").and_then(Value::as_str) {
        return Ok(parse_program_with_stdlib(source));
    }
    Err("missing required string argument `file_path` or `source`".to_string())
}

fn to_json_val<T: Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| format!("serialization error: {e}"))
}

fn call_tool(
    name: &str,
    args: &Value,
    registry: &ExtRegistry,
) -> Result<(Value, bool), String> {
    match name {
        "aion_check" => {
            let auto_fix = args
                .get("auto_fix")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !auto_fix {
                match load_program_from_args(args)? {
                    Ok(prog) => {
                        let (report, meta) = crate::cache::check_program_cached(&prog, registry);
                        let is_err = !report.ok;
                        let mut val = to_json_val(report)?;
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert(
                                "cache".to_string(),
                                json!({
                                    "hit": meta.hit,
                                    "changed_nodes": meta.changed_nodes,
                                    "total_nodes": meta.total_nodes,
                                    "program_hash": meta.program_hash
                                }),
                            );
                        }
                        Ok((val, is_err))
                    }
                    Err(diags) => {
                        let report = DiagnosticReport::from_diagnostics(diags);
                        Ok((to_json_val(report)?, true))
                    }
                }
            } else {
                let file_path_opt = args
                    .get("file_path")
                    .or_else(|| args.get("path"))
                    .and_then(Value::as_str)
                    .map(PathBuf::from);
                let source_str = match &file_path_opt {
                    Some(fp) => std::fs::read_to_string(fp)
                        .map_err(|e| format!("failed to read `{}`: {e}", fp.display()))?,
                    None => args
                        .get("source")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            "missing required string argument `file_path` or `source`".to_string()
                        })?
                        .to_string(),
                };
                let base_dir = file_path_opt.as_deref().and_then(|fp| fp.parent());
                let res = auto_fix_source(&source_str, base_dir, registry);
                let write = args.get("write").and_then(Value::as_bool).unwrap_or(false);
                let mut wrote_file: Option<String> = None;
                if write && res.applied_fixes > 0 {
                    if let (Some(fp), Some(formatted)) = (&file_path_opt, &res.formatted_source) {
                        std::fs::write(fp, formatted)
                            .map_err(|e| format!("failed to write `{}`: {e}", fp.display()))?;
                        wrote_file = Some(fp.display().to_string());
                    }
                }
                let is_err = !res.report.ok;
                let mut val = to_json_val(&res.report)?;
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("applied_fixes".to_string(), json!(res.applied_fixes));
                    if let Some(formatted) = res.formatted_source {
                        obj.insert("formatted_source".to_string(), json!(formatted));
                    }
                    if let Some(wf) = wrote_file {
                        obj.insert("wrote_file".to_string(), json!(wf));
                    }
                }
                Ok((val, is_err))
            }
        }
        "aion_patch" => {
            let file_path_opt = args
                .get("file_path")
                .or_else(|| args.get("path"))
                .and_then(Value::as_str)
                .map(PathBuf::from);
            let patches_val = args
                .get("patches")
                .ok_or_else(|| "missing required argument `patches`".to_string())?;
            let ops = parse_patch_ops_value(patches_val)?;
            let write_flag = args.get("write").and_then(Value::as_bool).unwrap_or(false);
            let write_path_opt = args
                .get("write_path")
                .and_then(Value::as_str)
                .map(PathBuf::from);
            let will_write = write_flag || write_path_opt.is_some();
            let include_source = args
                .get("include_source")
                .and_then(Value::as_bool)
                .unwrap_or(!will_write);
            let include_ast = args
                .get("include_ast")
                .and_then(Value::as_bool)
                .unwrap_or(false);

            if let Some(entry_path) = file_path_opt {
                let entry_canon =
                    std::fs::canonicalize(&entry_path).unwrap_or_else(|_| entry_path.clone());
                let full_prog = match parse_file_with_includes(&entry_path) {
                    Ok(p) => p,
                    Err(diags) => {
                        let report = DiagnosticReport::from_diagnostics(diags);
                        return Ok((to_json_val(report)?, true));
                    }
                };

                let mut node_to_file: std::collections::HashMap<NodeId, PathBuf> =
                    std::collections::HashMap::new();
                let mut readonly_std_nodes: std::collections::HashSet<NodeId> =
                    std::collections::HashSet::new();
                let mut project_files: Vec<(PathBuf, PathBuf)> =
                    vec![(entry_canon.clone(), entry_path.clone())];
                let mut seen_project_files: std::collections::HashSet<PathBuf> =
                    [entry_canon.clone()].into_iter().collect();
                for n in &full_prog.nodes {
                    if let Some(ref sf) = n.source_file {
                        if resolve_std_lib(sf).is_some() {
                            readonly_std_nodes.insert(n.id.clone());
                        } else {
                            let pb = PathBuf::from(sf);
                            let cp = std::fs::canonicalize(&pb).unwrap_or_else(|_| pb.clone());
                            if seen_project_files.insert(cp.clone()) {
                                project_files.push((cp, pb.clone()));
                            }
                            node_to_file.insert(n.id.clone(), pb);
                        }
                    }
                }

                // Route each PatchOp to the file(s) that own its target/anchor node.
                let mut file_order: Vec<PathBuf> = Vec::new();
                let mut file_display: std::collections::HashMap<PathBuf, PathBuf> =
                    std::collections::HashMap::new();
                let mut grouped_ops: std::collections::HashMap<PathBuf, Vec<PatchOp>> =
                    std::collections::HashMap::new();

                for op in ops {
                    if let PatchOp::RenameId { ref from, ref to } = op {
                        if readonly_std_nodes.contains(from) {
                            return Ok((
                                json!({
                                    "ok": false,
                                    "patch_error": format!(
                                        "cannot rename read-only embedded stdlib node `{from}`"
                                    )
                                }),
                                true,
                            ));
                        }
                        if from != to {
                            if from.prefix() != to.prefix() {
                                return Ok((
                                    json!({
                                        "ok": false,
                                        "patch_error": format!(
                                            "cannot rename `{from}` to `{to}` across different node prefixes"
                                        )
                                    }),
                                    true,
                                ));
                            }
                            if !node_to_file.contains_key(from) {
                                return Ok((
                                    json!({
                                        "ok": false,
                                        "patch_error": format!("node `{from}` not found")
                                    }),
                                    true,
                                ));
                            }
                            if node_to_file.contains_key(to) || readonly_std_nodes.contains(to) {
                                return Ok((
                                    json!({
                                        "ok": false,
                                        "patch_error": format!("target node `{to}` already exists")
                                    }),
                                    true,
                                ));
                            }
                            if let Some(owner) = node_to_file.remove(from) {
                                node_to_file.insert(to.clone(), owner);
                            }
                        }
                        // Fan out RENAME_ID across all project files (untouched files are skipped on write).
                        for (cp, dp) in &project_files {
                            if !grouped_ops.contains_key(cp) {
                                file_order.push(cp.clone());
                                file_display.insert(cp.clone(), dp.clone());
                            }
                            grouped_ops.entry(cp.clone()).or_default().push(op.clone());
                        }
                        continue;
                    }

                    let target_id_for_ro_check: Option<&NodeId> = match &op {
                        PatchOp::Patch { id, .. } | PatchOp::Del { id } => Some(id),
                        PatchOp::Upsert { node, .. } => Some(&node.id),
                        PatchOp::Add { .. } | PatchOp::RenameId { .. } => None,
                    };
                    if let Some(tid) = target_id_for_ro_check {
                        if readonly_std_nodes.contains(tid) {
                            return Ok((
                                json!({
                                    "ok": false,
                                    "patch_error": format!(
                                        "cannot patch read-only embedded stdlib node `{tid}`"
                                    )
                                }),
                                true,
                            ));
                        }
                    }

                    let target_path = match &op {
                        PatchOp::Patch { id, .. } | PatchOp::Del { id } => node_to_file
                            .get(id)
                            .cloned()
                            .unwrap_or_else(|| entry_path.clone()),
                        PatchOp::Upsert { node, after } => node_to_file
                            .get(&node.id)
                            .cloned()
                            .or_else(|| {
                                after
                                    .as_ref()
                                    .and_then(|a| node_to_file.get(a).cloned())
                            })
                            .unwrap_or_else(|| entry_path.clone()),
                        PatchOp::Add { after, .. } => after
                            .as_ref()
                            .and_then(|a| node_to_file.get(a).cloned())
                            .unwrap_or_else(|| entry_path.clone()),
                        PatchOp::RenameId { .. } => entry_path.clone(),
                    };

                    if let PatchOp::Add { node, .. } | PatchOp::Upsert { node, .. } = &op {
                        node_to_file.insert(node.id.clone(), target_path.clone());
                    }

                    let canon =
                        std::fs::canonicalize(&target_path).unwrap_or_else(|_| target_path.clone());
                    if !grouped_ops.contains_key(&canon) {
                        file_order.push(canon.clone());
                        file_display.insert(canon.clone(), target_path);
                    }
                    grouped_ops.entry(canon).or_default().push(op);
                }

                let mut overlays: std::collections::HashMap<PathBuf, String> =
                    std::collections::HashMap::new();
                let mut touched_nodes: Vec<Value> = Vec::new();
                let mut total_applied = 0usize;
                let mut primary_patched_prog: Option<Program> = None;

                for canon in &file_order {
                    let display_path = &file_display[canon];
                    let file_src = std::fs::read_to_string(display_path).map_err(|e| {
                        format!("failed to read `{}`: {e}", display_path.display())
                    })?;
                    let file_prog = match parse_program(&file_src) {
                        Ok(p) => p,
                        Err(diags) => {
                            let report = DiagnosticReport::from_diagnostics(diags);
                            return Ok((to_json_val(report)?, true));
                        }
                    };
                    let file_ops = &grouped_ops[canon];
                    match apply_patches_to_source(&file_src, &file_prog, file_ops) {
                        Ok((patched_src, patched_prog, rep, touched_ids)) => {
                            if touched_ids.is_empty() && patched_src == file_src {
                                continue;
                            }
                            total_applied += rep.applied;
                            let file_label = display_path.to_string_lossy().replace('\\', "/");
                            for tid in touched_ids {
                                if let Some(node) = patched_prog.get(&tid) {
                                    touched_nodes.push(json!({
                                        "id": tid.as_str(),
                                        "file": file_label,
                                        "code": format_node(node)
                                    }));
                                } else {
                                    touched_nodes.push(json!({
                                        "id": tid.as_str(),
                                        "file": file_label,
                                        "deleted": true
                                    }));
                                }
                            }
                            if canon == &entry_canon {
                                primary_patched_prog = Some(patched_prog);
                            }
                            overlays.insert(canon.clone(), patched_src);
                        }
                        Err(patch_err) => {
                            return Ok((
                                json!({
                                    "ok": false,
                                    "patch_error": patch_err.to_string()
                                }),
                                true,
                            ));
                        }
                    }
                }

                let program_to_check = match parse_file_with_includes_overlay(&entry_path, &overlays)
                {
                    Ok(expanded) => expanded,
                    Err(diags) => {
                        let report = DiagnosticReport::from_diagnostics(diags);
                        return Ok((to_json_val(report)?, true));
                    }
                };
                let check_report = check_program(&program_to_check, registry);
                let is_err = !check_report.ok;
                let patch_report = PatchReport {
                    applied: total_applied,
                    total_nodes: program_to_check.nodes.len(),
                };

                let mut written_files: Vec<String> = Vec::new();
                if check_report.ok {
                    if let Some(wp) = write_path_opt {
                        let content = overlays
                            .get(&entry_canon)
                            .or_else(|| file_order.first().and_then(|c| overlays.get(c)));
                        if let Some(src_to_write) = content {
                            std::fs::write(&wp, src_to_write).map_err(|e| {
                                format!("failed writing to `{}`: {e}", wp.display())
                            })?;
                            written_files.push(wp.display().to_string());
                        }
                    } else if write_flag {
                        for canon in &file_order {
                            let target = &file_display[canon];
                            if let Some(src_to_write) = overlays.get(canon) {
                                std::fs::write(target, src_to_write).map_err(|e| {
                                    format!("failed writing to `{}`: {e}", target.display())
                                })?;
                                written_files.push(target.display().to_string());
                            }
                        }
                    }
                }
                let written_to = written_files.first().cloned();

                let mut resp = json!({
                    "ok": check_report.ok,
                    "patch_report": patch_report,
                    "check_report": check_report,
                    "touched_nodes": touched_nodes,
                    "written_to": written_to,
                    "written_files": written_files
                });
                if let Some(obj) = resp.as_object_mut() {
                    if include_source {
                        if let Some(src_out) = overlays
                            .get(&entry_canon)
                            .or_else(|| file_order.first().and_then(|c| overlays.get(c)))
                        {
                            obj.insert("formatted_source".to_string(), json!(src_out));
                        }
                    }
                    if include_ast {
                        if let Some(prog) = primary_patched_prog {
                            obj.insert("program".to_string(), to_json_val(prog)?);
                        } else {
                            obj.insert(
                                "program".to_string(),
                                to_json_val(&program_to_check)?,
                            );
                        }
                    }
                }
                Ok((resp, is_err))
            } else {
                let source_str = args
                    .get("source")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        "missing required string argument `file_path` or `source`".to_string()
                    })?
                    .to_string();
                let prog = match parse_program(&source_str) {
                    Ok(p) => p,
                    Err(diags) => {
                        let report = DiagnosticReport::from_diagnostics(diags);
                        return Ok((to_json_val(report)?, true));
                    }
                };
                match apply_patches_to_source(&source_str, &prog, &ops) {
                    Ok((patched_src, patched_prog, patch_report, touched_ids)) => {
                        let program_to_check = match resolve_program_includes(&patched_prog, None) {
                            Ok(expanded) => expanded,
                            Err(diags) => {
                                let report = DiagnosticReport::from_diagnostics(diags);
                                return Ok((to_json_val(report)?, true));
                            }
                        };
                        let check_report = check_program(&program_to_check, registry);
                        let is_err = !check_report.ok;
                        let touched_nodes: Vec<Value> = touched_ids
                            .into_iter()
                            .map(|tid| {
                                if let Some(node) = patched_prog.get(&tid) {
                                    json!({
                                        "id": tid.as_str(),
                                        "code": format_node(node)
                                    })
                                } else {
                                    json!({
                                        "id": tid.as_str(),
                                        "deleted": true
                                    })
                                }
                            })
                            .collect();
                        let mut written_files: Vec<String> = Vec::new();
                        if check_report.ok {
                            if let Some(wp) = write_path_opt {
                                std::fs::write(&wp, &patched_src).map_err(|e| {
                                    format!("failed writing to `{}`: {e}", wp.display())
                                })?;
                                written_files.push(wp.display().to_string());
                            }
                        }
                        let written_to = written_files.first().cloned();
                        let mut resp = json!({
                            "ok": check_report.ok,
                            "patch_report": patch_report,
                            "check_report": check_report,
                            "touched_nodes": touched_nodes,
                            "written_to": written_to,
                            "written_files": written_files
                        });
                        if let Some(obj) = resp.as_object_mut() {
                            if include_source {
                                obj.insert("formatted_source".to_string(), json!(patched_src));
                            }
                            if include_ast {
                                obj.insert(
                                    "program".to_string(),
                                    to_json_val(patched_prog)?,
                                );
                            }
                        }
                        Ok((resp, is_err))
                    }
                    Err(patch_err) => Ok((
                        json!({
                            "ok": false,
                            "patch_error": patch_err.to_string()
                        }),
                        true,
                    )),
                }
            }
        }
        "aion_inspect_ext" => {
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let overrides = crate::ext_pkg::read_ext_overrides(&cwd);
            if let Some(module_id) = args.get("module_id").and_then(Value::as_str) {
                let version = args
                    .get("version")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| {
                        registry
                            .list_modules()
                            .into_iter()
                            .find(|(id, _)| *id == module_id)
                            .map(|(_, v)| v)
                            .unwrap_or("")
                    });
                if let Some(manifest) = registry.resolve(module_id, version) {
                    let wit = manifest_to_wit(manifest);
                    let ov = overrides.get(module_id);
                    Ok((
                        json!({
                            "ok": true,
                            "manifest": manifest,
                            "wit": wit,
                            "editable": ov.is_some(),
                            "source_dir": ov.map(|o| o.source_dir.as_str())
                        }),
                        false,
                    ))
                } else {
                    let catalog = crate::ext_pkg::load_ext_catalog(Some(&cwd));
                    let catalog_match = catalog.modules.get(module_id);
                    Ok((
                        json!({
                            "ok": false,
                            "error": format!("module `{module_id}` not found"),
                            "available": registry.list_modules(),
                            "in_catalog": catalog_match
                        }),
                        true,
                    ))
                }
            } else {
                let modules: Vec<Value> = registry
                    .list_modules_detailed()
                    .into_iter()
                    .map(|(id, ver, backend, caps)| {
                        let ov = overrides.get(id);
                        json!({
                            "id": id,
                            "ver": ver,
                            "backend": backend,
                            "caps": caps,
                            "editable": ov.is_some(),
                            "source_dir": ov.map(|o| o.source_dir.as_str())
                        })
                    })
                    .collect();
                let catalog = crate::ext_pkg::cmd_ext_catalog(registry, None, &cwd);
                Ok((
                    json!({
                        "ok": true,
                        "modules": modules,
                        "catalog": catalog["modules"]
                    }),
                    false,
                ))
            }
        }
        "aion_ext" => {
            let action = args
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("catalog");
            let project_root = args
                .get("project_dir")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            let is_global = args.get("global").and_then(Value::as_bool).unwrap_or(false);
            let target_root = if is_global {
                crate::global_ext_dir().unwrap_or_else(|| project_root.join(".aion").join("ext"))
            } else {
                project_root.join(".aion").join("ext")
            };

            let res: Result<Value, String> = match action {
                "catalog" => {
                    let q = args.get("query").and_then(Value::as_str);
                    Ok(crate::ext_pkg::cmd_ext_catalog(registry, q, &project_root))
                }
                "install" => {
                    let module = args
                        .get("module")
                        .and_then(Value::as_str)
                        .ok_or_else(|| "missing required `module` for action `install`".to_string())?;
                    let toml_path = project_root.join("aion.toml");
                    let project_toml = if !is_global && toml_path.is_file() {
                        Some(toml_path.as_path())
                    } else {
                        None
                    };
                    crate::ext_pkg::install_ext_smart(module, &target_root, project_toml, &project_root)
                }
                "sync" => {
                    let toml_path = project_root.join("aion.toml");
                    crate::ext_pkg::sync_ext_from_toml(&toml_path, &target_root)
                }
                "checkout" => {
                    let module = args
                        .get("module")
                        .and_then(Value::as_str)
                        .ok_or_else(|| "missing required `module` for action `checkout`".to_string())?;
                    let custom_dir = args.get("dir").and_then(Value::as_str).map(PathBuf::from);
                    crate::ext_pkg::cmd_ext_checkout(module, custom_dir.as_deref(), &project_root)
                }
                "build" => {
                    let module = args
                        .get("module")
                        .and_then(Value::as_str)
                        .ok_or_else(|| "missing required `module` for action `build`".to_string())?;
                    let install = args.get("install").and_then(Value::as_bool).unwrap_or(true);
                    crate::ext_pkg::cmd_ext_build(module, &project_root, &target_root, install)
                }
                "new" => {
                    let module = args
                        .get("module")
                        .and_then(Value::as_str)
                        .ok_or_else(|| "missing required `module` for action `new`".to_string())?;
                    let template = args
                        .get("template")
                        .and_then(Value::as_str)
                        .unwrap_or("wasm");
                    let default_name = module
                        .split_once('/')
                        .map(|(_, pkg)| format!("aion-ext-{pkg}"))
                        .unwrap_or_else(|| "aion-ext-plugin".to_string());
                    let out_dir = args
                        .get("dir")
                        .and_then(Value::as_str)
                        .map(PathBuf::from)
                        .unwrap_or_else(|| project_root.join(&default_name));
                    crate::ext_pkg::cmd_ext_new(module, template, &out_dir, Some(&project_root))
                }
                "unlink" => {
                    let module = args
                        .get("module")
                        .and_then(Value::as_str)
                        .ok_or_else(|| "missing required `module` for action `unlink`".to_string())?;
                    crate::ext_pkg::cmd_ext_unlink(module, &project_root)
                }
                "export_repo" => {
                    let module = args
                        .get("module")
                        .and_then(Value::as_str)
                        .ok_or_else(|| "missing required `module` for action `export_repo`".to_string())?;
                    let default_name = module
                        .split_once('/')
                        .map(|(_, pkg)| format!("aion-ext-{pkg}"))
                        .unwrap_or_else(|| "aion-ext-export".to_string());
                    let out_dir = args
                        .get("dir")
                        .and_then(Value::as_str)
                        .map(PathBuf::from)
                        .unwrap_or_else(|| project_root.join("exports").join(&default_name));
                    crate::ext_pkg::cmd_ext_export_repo(module, &project_root, &out_dir)
                }
                other => Err(format!("unknown `aion_ext` action `{other}`")),
            };

            match res {
                Ok(val) => Ok((val, false)),
                Err(err) => Ok((json!({ "ok": false, "error": err }), true)),
            }
        }
        "aion_layout_tree" => {
            let viewport = match args.get("viewport").and_then(Value::as_str) {
                Some("desktop") => Viewport::DESKTOP,
                _ => Viewport::MOBILE,
            };
            let raw_prog = match load_program_from_args(args)? {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    return Ok((to_json_val(report)?, true));
                }
            };
            let prog = match aion_ast::expand_components(&raw_prog) {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    return Ok((to_json_val(report)?, true));
                }
            };
            let signals = SignalStore::from_program(&prog);
            match compute_layout(&prog, viewport, Some(&signals)) {
                Ok(tree) => {
                    let overflows = tree.detect_overflows();
                    let has_overflow = !overflows.is_empty();
                    Ok((
                        json!({
                            "ok": !has_overflow,
                            "layout": tree,
                            "overflows": overflows
                        }),
                        has_overflow,
                    ))
                }
                Err(e) => Ok((json!({ "ok": false, "error": e.to_string() }), true)),
            }
        }
        "aion_query" => {
            let prog = match load_program_from_args(args)? {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    return Ok((to_json_val(report)?, true));
                }
            };
            let res = crate::query::run_query(&prog, args)?;
            let is_err = !res.get("ok").and_then(Value::as_bool).unwrap_or(false);
            Ok((res, is_err))
        }
        "aion_sim" => {
            let prog = match load_program_from_args(args)? {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    return Ok((to_json_val(report)?, true));
                }
            };
            let (payload, is_err, _hit) = crate::cache::run_sim_cached(&prog, args)?;
            Ok((payload, is_err))
        }
        "aion_preview" => {
            let mode = args
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("render")
                .trim()
                .to_ascii_lowercase();
            let file_path = args
                .get("file_path")
                .and_then(Value::as_str)
                .map(std::path::PathBuf::from);
            let prog = if mode == "render" {
                match load_program_from_args(args)? {
                    Ok(p) => Some(p),
                    Err(diags) => {
                        let report = DiagnosticReport::from_diagnostics(diags);
                        return Ok((to_json_val(report)?, true));
                    }
                }
            } else {
                None
            };
            crate::preview::run_preview(prog.as_ref(), file_path.as_deref(), args)
        }
        "aion_test" => {
            let prog = match load_program_from_args(args)? {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    return Ok((to_json_val(report)?, true));
                }
            };
            let (check_rep, _) = crate::cache::check_program_cached(&prog, registry);
            if !check_rep.ok {
                return Ok((to_json_val(check_rep)?, true));
            }
            let reg = std::sync::Arc::new(
                crate::build_registry_with_ext_dir(None, None).unwrap_or_default(),
            );
            let (test_rep, ok) = crate::cache::run_tests_cached(
                &prog,
                reg,
                aion_runtime_net::RuntimeConfig::default(),
            );
            Ok((test_rep, !ok))
        }
        "aion_autofix" => {
            let file_path = args.get("file_path").and_then(Value::as_str);
            let raw_src = if let Some(fp) = file_path {
                std::fs::read_to_string(fp)
                    .map_err(|e| format!("failed to read `{fp}`: {e}"))?
            } else if let Some(s) = args.get("source").and_then(Value::as_str) {
                s.to_string()
            } else {
                return Err("aion_autofix requires `file_path` or `source`".to_string());
            };
            let base_path = file_path.map(std::path::Path::new);
            let res = auto_fix_source(&raw_src, base_path, registry);
            let should_write = args.get("write").and_then(Value::as_bool).unwrap_or(true);
            let mut wrote = false;
            if let Some(fp) = file_path {
                if should_write && res.applied_fixes > 0 {
                    if let Some(ref fmt_src) = res.formatted_source {
                        std::fs::write(fp, fmt_src)
                            .map_err(|e| format!("failed to write `{fp}`: {e}"))?;
                        wrote = true;
                    }
                }
            }
            let payload = json!({
                "ok": res.report.ok,
                "applied_fixes": res.applied_fixes,
                "wrote": wrote,
                "error_count": res.report.error_count,
                "warning_count": res.report.warning_count,
                "diagnostics": res.report.diagnostics,
                "source": if file_path.is_some() { Value::Null } else { res.formatted_source.map(Value::String).unwrap_or(Value::Null) }
            });
            Ok((payload, !res.report.ok))
        }
        "aion_create" => {
            let project_name = args
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing required string argument `name`".to_string())?;
            let base_dir = args
                .get("dir")
                .and_then(Value::as_str)
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")));
            match crate::cmd_create(project_name, &base_dir) {
                Ok(payload) => Ok((payload, false)),
                Err(err) => Ok((json!({ "ok": false, "error": err }), true)),
            }
        }
        "aion_spec" => Ok((aion_ast::build_spec_json(env!("CARGO_PKG_VERSION")), false)),
        "aion_build_android" => {
            let prog = match load_program_from_args(args)? {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    return Ok((to_json_val(report)?, true));
                }
            };
            let report = check_program(&prog, registry);
            if !report.ok {
                return Ok((to_json_val(report)?, true));
            }
            let mut opts = crate::android::AndroidBuildOptions::default();
            if let Some(v) = args.get("app_id").and_then(Value::as_str) {
                opts.app_id = v.to_string();
            }
            if let Some(v) = args.get("app_name").and_then(Value::as_str) {
                opts.app_name = v.to_string();
            }
            if let Some(v) = args.get("version_code").and_then(Value::as_u64) {
                opts.version_code = v as u32;
            }
            if let Some(v) = args.get("version_name").and_then(Value::as_str) {
                opts.version_name = v.to_string();
            }
            if let Some(v) = args.get("api_base_url").and_then(Value::as_str) {
                opts.api_base_url = Some(v.to_string());
            }
            if let Some(v) = args.get("out_dir").and_then(Value::as_str) {
                opts.out_dir = std::path::PathBuf::from(v);
            }
            opts.debug = args.get("debug").and_then(Value::as_bool).unwrap_or(false);
            opts.generate_only = args
                .get("generate_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if let Some(fp) = args.get("file_path").and_then(Value::as_str) {
                if let Some(parent) = std::path::Path::new(fp)
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                {
                    opts.project_dir = Some(parent.to_path_buf());
                }
            }
            match crate::android::build_android_aab(&prog, &opts) {
                Ok(res) => Ok((to_json_val(res)?, false)),
                Err(err) => Ok((json!({ "ok": false, "error": err }), true)),
            }
        }
        "aion_build_web" => {
            let prog = match load_program_from_args(args)? {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    return Ok((to_json_val(report)?, true));
                }
            };
            let report = check_program(&prog, registry);
            if !report.ok {
                return Ok((to_json_val(report)?, true));
            }
            let mut opts = crate::web_build::WebBuildOptions::default();
            if let Some(fp) = args.get("file_path").and_then(Value::as_str) {
                let project_dir = std::path::Path::new(fp)
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| std::path::Path::new("."));
                opts.project_dir = Some(project_dir.to_path_buf());
                let meta = crate::web_build::ProjectMeta::load_from_dir(project_dir);
                if let Some(name) = meta.name {
                    opts.app_name = name;
                }
                if let Some(ver) = meta.version {
                    opts.version_name = ver;
                }
                if let Some(bn) = meta.build_number {
                    opts.build_number = bn;
                }
                if let Some(aion_v) = meta.aion_version {
                    opts.aion_version = aion_v;
                }
            }
            if let Some(v) = args.get("app_name").and_then(Value::as_str) {
                opts.app_name = v.to_string();
            }
            if let Some(v) = args.get("version_name").and_then(Value::as_str) {
                opts.version_name = v.to_string();
            }
            if let Some(v) = args.get("build_number").and_then(Value::as_u64) {
                opts.build_number = v as u32;
            }
            if let Some(v) = args.get("api_base_url").and_then(Value::as_str) {
                opts.api_base_url = Some(v.to_string());
            }
            if let Some(v) = args.get("out_dir").and_then(Value::as_str) {
                opts.out_dir = std::path::PathBuf::from(v);
            }
            opts.release = args.get("release").and_then(Value::as_bool).unwrap_or(true);
            opts.wasm = args.get("wasm").and_then(Value::as_bool).unwrap_or(false);
            match crate::web_build::build_web_bundle(&prog, &opts) {
                Ok(res) => Ok((to_json_val(res)?, false)),
                Err(err) => Ok((json!({ "ok": false, "error": err }), true)),
            }
        }
        "aion_build_ios" => {
            let prog = match load_program_from_args(args)? {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    return Ok((to_json_val(report)?, true));
                }
            };
            let report = check_program(&prog, registry);
            if !report.ok {
                return Ok((to_json_val(report)?, true));
            }
            let mut opts = crate::ios::IosBuildOptions::default();
            if let Some(v) = args.get("bundle_id").and_then(Value::as_str) {
                opts.bundle_id = v.to_string();
            }
            if let Some(v) = args.get("app_name").and_then(Value::as_str) {
                opts.app_name = v.to_string();
            }
            if let Some(v) = args.get("version_name").and_then(Value::as_str) {
                opts.version_name = v.to_string();
            }
            if let Some(v) = args.get("build_number").and_then(Value::as_u64) {
                opts.build_number = v as u32;
            }
            if let Some(v) = args.get("api_base_url").and_then(Value::as_str) {
                opts.api_base_url = Some(v.to_string());
            }
            if let Some(v) = args.get("out_dir").and_then(Value::as_str) {
                opts.out_dir = std::path::PathBuf::from(v);
            }
            if let Some(v) = args.get("team_id").and_then(Value::as_str) {
                opts.team_id = Some(v.to_string());
            }
            opts.debug = args.get("debug").and_then(Value::as_bool).unwrap_or(false);
            opts.simulator = args.get("simulator").and_then(Value::as_bool).unwrap_or(false);
            opts.ipa = args.get("ipa").and_then(Value::as_bool).unwrap_or(false);
            opts.no_codesign = args
                .get("no_codesign")
                .and_then(Value::as_bool)
                .unwrap_or(opts.team_id.is_none());
            opts.generate_only = args
                .get("generate_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if let Some(fp) = args.get("file_path").and_then(Value::as_str) {
                if let Some(parent) = std::path::Path::new(fp)
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                {
                    opts.project_dir = Some(parent.to_path_buf());
                }
            }
            match crate::ios::build_ios_app(&prog, &opts) {
                Ok(res) => Ok((to_json_val(res)?, false)),
                Err(err) => Ok((json!({ "ok": false, "error": err }), true)),
            }
        }
        "aion_build_windows" => {
            let prog = match load_program_from_args(args)? {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    return Ok((to_json_val(report)?, true));
                }
            };
            let report = check_program(&prog, registry);
            if !report.ok {
                return Ok((to_json_val(report)?, true));
            }
            let mut opts = crate::windows::WindowsBuildOptions::default();
            if let Some(v) = args.get("app_name").and_then(Value::as_str) {
                opts.app_name = v.to_string();
            }
            if let Some(v) = args.get("version_name").and_then(Value::as_str) {
                opts.version_name = v.to_string();
            }
            if let Some(v) = args.get("build_number").and_then(Value::as_u64) {
                opts.build_number = v as u32;
            }
            if let Some(v) = args.get("width").and_then(Value::as_u64) {
                opts.width = v as u32;
            }
            if let Some(v) = args.get("height").and_then(Value::as_u64) {
                opts.height = v as u32;
            }
            if let Some(v) = args.get("api_base_url").and_then(Value::as_str) {
                opts.api_base_url = Some(v.to_string());
            }
            if let Some(v) = args.get("embed_backend").and_then(Value::as_bool) {
                opts.embed_backend = v;
            }
            if let Some(v) = args.get("out_dir").and_then(Value::as_str) {
                opts.out_dir = std::path::PathBuf::from(v);
            }
            opts.debug = args.get("debug").and_then(Value::as_bool).unwrap_or(false);
            opts.generate_only = args
                .get("generate_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match crate::windows::build_windows_exe(&prog, &opts) {
                Ok(res) => Ok((to_json_val(res)?, false)),
                Err(err) => Ok((json!({ "ok": false, "error": err }), true)),
            }
        }
        "aion_build_desktop" => {
            let prog = match load_program_from_args(args)? {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    return Ok((to_json_val(report)?, true));
                }
            };
            let report = check_program(&prog, registry);
            if !report.ok {
                return Ok((to_json_val(report)?, true));
            }
            let mut opts = crate::desktop::DesktopBuildOptions::default();
            if let Some(fp) = args.get("file_path").and_then(Value::as_str) {
                if let Some(parent) = std::path::Path::new(fp).parent() {
                    let meta = crate::web_build::ProjectMeta::load_from_dir(parent);
                    if let Some(name) = meta.name {
                        opts.app_name = name;
                    }
                    if let Some(ver) = meta.version {
                        opts.version_name = ver;
                    }
                    if let Some(bn) = meta.build_number {
                        opts.build_number = bn;
                    }
                    if let Some(icon) = meta.icon {
                        let p = std::path::PathBuf::from(&icon);
                        opts.icon = Some(if p.is_absolute() { p } else { parent.join(p) });
                    }
                }
            }
            if let Some(v) = args.get("icon").and_then(Value::as_str) {
                opts.icon = Some(std::path::PathBuf::from(v));
            }
            if let Some(v) = args.get("platform").and_then(Value::as_str) {
                opts.platform = crate::desktop::DesktopPlatform::parse(v)?;
            }
            if let Some(v) = args.get("target").and_then(Value::as_str) {
                opts.target = Some(v.to_string());
            }
            if let Some(v) = args.get("app_name").and_then(Value::as_str) {
                opts.app_name = v.to_string();
            }
            if let Some(v) = args.get("version_name").and_then(Value::as_str) {
                opts.version_name = v.to_string();
            }
            if let Some(v) = args.get("build_number").and_then(Value::as_u64) {
                opts.build_number = v as u32;
            }
            if let Some(v) = args.get("width").and_then(Value::as_u64) {
                opts.width = v as u32;
            }
            if let Some(v) = args.get("height").and_then(Value::as_u64) {
                opts.height = v as u32;
            }
            if let Some(v) = args.get("min_width").and_then(Value::as_u64) {
                opts.min_width = Some(v as u32);
            }
            if let Some(v) = args.get("min_height").and_then(Value::as_u64) {
                opts.min_height = Some(v as u32);
            }
            if let Some(v) = args.get("resizable").and_then(Value::as_bool) {
                opts.resizable = v;
            }
            if let Some(v) = args.get("api_base_url").and_then(Value::as_str) {
                opts.api_base_url = Some(v.to_string());
            }
            if let Some(v) = args.get("embed_backend").and_then(Value::as_bool) {
                opts.embed_backend = v;
            }
            if let Some(v) = args.get("out_dir").and_then(Value::as_str) {
                opts.out_dir = std::path::PathBuf::from(v);
            }
            opts.debug = args.get("debug").and_then(Value::as_bool).unwrap_or(false);
            opts.offline = args.get("offline").and_then(Value::as_bool).unwrap_or(false);
            if let Some(v) = args.get("stub_path").and_then(Value::as_str) {
                opts.stub_path = Some(std::path::PathBuf::from(v));
            }
            opts.codegen_rust = args
                .get("codegen_rust")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            opts.generate_only = args
                .get("generate_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match crate::desktop::build_desktop_app(&prog, &opts) {
                Ok(res) => Ok((to_json_val(res)?, false)),
                Err(err) => Ok((json!({ "ok": false, "error": err }), true)),
            }
        }
        "aion_build_server" => {
            let prog = match load_program_from_args(args)? {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    return Ok((to_json_val(report)?, true));
                }
            };
            let report = check_program(&prog, registry);
            if !report.ok {
                return Ok((to_json_val(report)?, true));
            }
            let mut opts = crate::server_build::ServerBuildOptions::default();
            if let Some(v) = args.get("app_name").and_then(Value::as_str) {
                opts.app_name = v.to_string();
            }
            if let Some(v) = args.get("app_version").and_then(Value::as_str) {
                opts.app_version = v.to_string();
            }
            if let Some(v) = args.get("out_dir").and_then(Value::as_str) {
                opts.out_dir = std::path::PathBuf::from(v);
            }
            if let Some(v) = args.get("target").and_then(Value::as_str) {
                opts.target = Some(v.to_string());
            }
            if let Some(v) = args.get("stub_path").and_then(Value::as_str) {
                opts.stub_path = Some(std::path::PathBuf::from(v));
            }
            opts.embed_web = args
                .get("embed_web")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            opts.codegen_rust = args
                .get("codegen_rust")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            opts.debug = args.get("debug").and_then(Value::as_bool).unwrap_or(false);
            opts.offline = args.get("offline").and_then(Value::as_bool).unwrap_or(false);
            if let Some(v) = args.get("stub_path").and_then(Value::as_str) {
                opts.stub_path = Some(std::path::PathBuf::from(v));
            }
            opts.codegen_rust = args
                .get("codegen_rust")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            opts.generate_only = args
                .get("generate_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match crate::server_build::build_server(&prog, &opts) {
                Ok(res) => Ok((to_json_val(res)?, false)),
                Err(err) => Ok((json!({ "ok": false, "error": err }), true)),
            }
        }
        "aion_build_esp32" => {
            let prog = match load_program_from_args(args)? {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    return Ok((to_json_val(report)?, true));
                }
            };
            let report = check_program(&prog, registry);
            if !report.ok {
                return Ok((to_json_val(report)?, true));
            }
            let mut opts = crate::esp32::Esp32BuildOptions::default();
            if let Some(v) = args.get("app_name").and_then(Value::as_str) {
                opts.app_name = v.to_string();
            }
            if let Some(v) = args.get("chip").and_then(Value::as_str) {
                opts.chip = crate::esp32::Esp32Chip::parse(v)?;
            }
            if let Some(v) = args.get("out_dir").and_then(Value::as_str) {
                opts.out_dir = std::path::PathBuf::from(v);
            }
            if let Some(v) = args.get("port").and_then(Value::as_str) {
                opts.port = Some(v.to_string());
            }
            opts.generate_only = args
                .get("generate_only")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            opts.flash = args.get("flash").and_then(Value::as_bool).unwrap_or(false);
            match crate::esp32::generate_esp32_project(&prog, &opts) {
                Ok(res) => Ok((to_json_val(res)?, false)),
                Err(err) => Ok((json!({ "ok": false, "error": err }), true)),
            }
        }
        "aion_build_rt" => {
            let prog = match load_program_from_args(args)? {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    return Ok((to_json_val(report)?, true));
                }
            };
            let report = check_program(&prog, registry);
            if !report.ok {
                return Ok((to_json_val(report)?, true));
            }
            let mut opts = crate::rt_build::RtBuildOptions::default();
            if let Some(v) = args.get("app_name").and_then(Value::as_str) {
                opts.app_name = v.to_string();
            }
            if let Some(v) = args.get("target").and_then(Value::as_str) {
                opts.target = crate::rt_build::RtTarget::parse(v)?;
            }
            if let Some(v) = args.get("out_dir").and_then(Value::as_str) {
                opts.out_dir = std::path::PathBuf::from(v);
            }
            opts.generate_only = args
                .get("generate_only")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            match crate::rt_build::generate_rt_project(&prog, &opts) {
                Ok(res) => Ok((to_json_val(res)?, false)),
                Err(err) => Ok((json!({ "ok": false, "error": err }), true)),
            }
        }
        "aion_build_embedded" => {
            let prog = match load_program_from_args(args)? {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    return Ok((to_json_val(report)?, true));
                }
            };
            let report = check_program(&prog, registry);
            if !report.ok {
                return Ok((to_json_val(report)?, true));
            }
            let mut opts = crate::embedded::EmbeddedBuildOptions::default();
            if let Some(v) = args.get("app_name").and_then(Value::as_str) {
                opts.app_name = v.to_string();
            }
            if let Some(v) = args.get("width").and_then(Value::as_u64) {
                opts.width = v as u32;
            }
            if let Some(v) = args.get("height").and_then(Value::as_u64) {
                opts.height = v as u32;
            }
            if let Some(v) = args.get("target").and_then(Value::as_str) {
                opts.target = Some(v.to_string());
            }
            if let Some(v) = args.get("stub_path").and_then(Value::as_str) {
                opts.stub_path = Some(std::path::PathBuf::from(v));
            }
            if let Some(v) = args.get("out_dir").and_then(Value::as_str) {
                opts.out_dir = std::path::PathBuf::from(v);
            }
            opts.fullscreen = args
                .get("fullscreen")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            opts.offline = args.get("offline").and_then(Value::as_bool).unwrap_or(false);
            match crate::embedded::build_embedded_standalone(&prog, &opts) {
                Ok(res) => Ok((to_json_val(res)?, false)),
                Err(err) => Ok((json!({ "ok": false, "error": err }), true)),
            }
        }
        other => Err(format!("unknown tool `{other}`")),
    }
}

pub struct AutoFixResult {
    pub report: DiagnosticReport,
    pub applied_fixes: usize,
    pub formatted_source: Option<String>,
}

/// Iteratively applies deterministic, non-destructive `suggested_patch`es emitted by `aion-checker`
/// (skipping `DEL` patches and applying at most one `UPSERT` per node per pass) up to 5 passes,
/// then returns the final [`DiagnosticReport`] and canonically formatted source.
pub fn auto_fix_source(
    source: &str,
    base_dir: Option<&Path>,
    registry: &ExtRegistry,
) -> AutoFixResult {
    const MAX_PASSES: usize = 5;
    let mut current_source = source.to_string();
    let mut prog = match parse_program(&current_source) {
        Ok(p) => p,
        Err(diags) => {
            return AutoFixResult {
                report: DiagnosticReport::from_diagnostics(diags),
                applied_fixes: 0,
                formatted_source: None,
            };
        }
    };

    let mut applied_fixes = 0usize;

    for _ in 0..MAX_PASSES {
        let expanded = match resolve_program_includes(&prog, base_dir) {
            Ok(p) => p,
            Err(diags) => {
                return AutoFixResult {
                    report: DiagnosticReport::from_diagnostics(diags),
                    applied_fixes,
                    formatted_source: Some(current_source),
                };
            }
        };
        let report = check_program(&expanded, registry);
        let mut seen_upsert_targets: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        let mut seen_patches: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut pass_ops: Vec<PatchOp> = Vec::new();
        let mut pass_applied = 0usize;

        for diag in &report.diagnostics {
            let Some(patch_val) = &diag.suggested_patch else {
                continue;
            };
            let op_name = patch_val
                .get("op")
                .and_then(Value::as_str)
                .unwrap_or("");
            if op_name.eq_ignore_ascii_case("DEL") {
                continue;
            }
            if op_name.eq_ignore_ascii_case("UPSERT") {
                if let Some(code) = patch_val.get("code").and_then(Value::as_str) {
                    let target_id: String = code
                        .trim_start()
                        .chars()
                        .take_while(|c| *c == '#' || c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    if !target_id.is_empty() && !seen_upsert_targets.insert(target_id) {
                        continue;
                    }
                }
            }
            let patch_key = patch_val.to_string();
            if !seen_patches.insert(patch_key) {
                continue;
            }
            if let Ok(ops) = parse_patch_ops_value(patch_val) {
                let mut probe = prog.clone();
                if probe.apply_patches(&ops).is_ok() {
                    pass_ops.extend(ops);
                    pass_applied += 1;
                }
            }
        }

        if pass_applied == 0 {
            return AutoFixResult {
                report,
                applied_fixes,
                formatted_source: Some(current_source),
            };
        }

        if let Ok((patched_src, patched_prog, _, _)) =
            apply_patches_to_source(&current_source, &prog, &pass_ops)
        {
            current_source = patched_src;
            prog = parse_program(&current_source).unwrap_or(patched_prog);
            applied_fixes += pass_applied;
        } else {
            return AutoFixResult {
                report,
                applied_fixes,
                formatted_source: Some(current_source),
            };
        }
    }

    let final_report = match resolve_program_includes(&prog, base_dir) {
        Ok(expanded) => check_program(&expanded, registry),
        Err(diags) => DiagnosticReport::from_diagnostics(diags),
    };
    AutoFixResult {
        report: final_report,
        applied_fixes,
        formatted_source: Some(current_source),
    }
}

pub fn parse_patch_ops_value(val: &Value) -> Result<Vec<PatchOp>, String> {
    let items: Vec<&Value> = if let Some(arr) = val.as_array() {
        arr.iter().collect()
    } else {
        vec![val]
    };

    let mut out = Vec::new();
    for item in items {
        let op_name = item
            .get("op")
            .and_then(Value::as_str)
            .map(|s| s.to_ascii_uppercase())
            .unwrap_or_default();

        match op_name.as_str() {
            "UPSERT" if item.get("code").is_some() => {
                let code = item
                    .get("code")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "UPSERT `code` must be a string".to_string())?;
                let parsed = parse_program(code).map_err(|diags| {
                    let msg = diags
                        .first()
                        .map(|d| d.message.clone())
                        .unwrap_or_else(|| "syntax error".to_string());
                    format!("invalid AION code in UPSERT patch: {msg}")
                })?;
                if parsed.nodes.is_empty() {
                    return Err("UPSERT `code` produced 0 AION nodes".to_string());
                }
                let mut prev_after = item
                    .get("after")
                    .and_then(Value::as_str)
                    .map(NodeId::new);
                for node in parsed.nodes {
                    let next_after = Some(node.id.clone());
                    out.push(PatchOp::Upsert {
                        node,
                        after: prev_after,
                    });
                    prev_after = next_after;
                }
            }
            "SET_PROP" => {
                let id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "SET_PROP requires string `id`".to_string())?;
                let prop = item
                    .get("prop")
                    .or_else(|| item.get("key"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "SET_PROP requires string `prop`".to_string())?;
                let val_json = item
                    .get("value")
                    .ok_or_else(|| "SET_PROP requires `value`".to_string())?;
                let ui_arg = json_to_ui_arg(val_json)?;
                out.push(PatchOp::Patch {
                    id: NodeId::new(id),
                    delta: PatchDelta::SetUiProp {
                        key: prop.to_string(),
                        value: ui_arg,
                    },
                });
            }
            "APPEND_EVENT" => {
                let id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "APPEND_EVENT requires string `id`".to_string())?;
                let code = item
                    .get("code")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "APPEND_EVENT requires string `code`".to_string())?;
                let handlers = parse_event_handlers_snippet(code)?;
                for handler in handlers {
                    out.push(PatchOp::Patch {
                        id: NodeId::new(id),
                        delta: PatchDelta::AppendUiEvent { handler },
                    });
                }
            }
            "REPLACE_EVENTS" => {
                let id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "REPLACE_EVENTS requires string `id`".to_string())?;
                let event = item
                    .get("event")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "REPLACE_EVENTS requires string `event`".to_string())?;
                let code = item
                    .get("code")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "REPLACE_EVENTS requires string `code`".to_string())?;
                let handlers = parse_event_handlers_snippet(code)?;
                out.push(PatchOp::Patch {
                    id: NodeId::new(id),
                    delta: PatchDelta::ReplaceUiEvents {
                        event: event.trim_start_matches('@').to_string(),
                        handlers,
                    },
                });
            }
            "RENAME_ID" => {
                let from = item
                    .get("from")
                    .or_else(|| item.get("id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "RENAME_ID requires string `from`".to_string())?;
                let to = item
                    .get("to")
                    .or_else(|| item.get("new_id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "RENAME_ID requires string `to`".to_string())?;
                out.push(PatchOp::RenameId {
                    from: NodeId::new(from),
                    to: NodeId::new(to),
                });
            }
            _ => {
                let op: PatchOp = serde_json::from_value(item.clone())
                    .map_err(|e| format!("invalid PatchOp object: {e}"))?;
                out.push(op);
            }
        }
    }
    Ok(out)
}

fn parse_event_handlers_snippet(code: &str) -> Result<Vec<aion_ast::EventHandler>, String> {
    let wrapped = format!("#N__tmp:BTN[1,1,0,#000000]{{}} {code}");
    let parsed = parse_program(&wrapped).map_err(|diags| {
        let msg = diags
            .first()
            .map(|d| d.message.clone())
            .unwrap_or_else(|| "syntax error".to_string());
        format!("invalid event handler snippet `{code}`: {msg}")
    })?;
    if let Some(node) = parsed.nodes.into_iter().next() {
        if let NodeKind::Ui(ui) = node.kind {
            if !ui.events.is_empty() {
                return Ok(ui.events);
            }
        }
    }
    Err(format!("snippet `{code}` produced 0 event handlers"))
}

fn json_to_ui_arg(val: &Value) -> Result<UiArg, String> {
    match val {
        Value::Bool(b) => Ok(UiArg::Bool(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(UiArg::Int(i))
            } else if let Some(f) = n.as_f64() {
                Ok(UiArg::Float(f))
            } else {
                Err(format!("unsupported number `{n}` in SET_PROP"))
            }
        }
        Value::String(s) => {
            let trimmed = s.trim();
            if let Some(pct) = trimmed.strip_suffix('%') {
                if let Ok(p) = pct.parse::<f64>() {
                    return Ok(UiArg::Percent(p));
                }
            }
            if let Some(hex) = trimmed.strip_prefix('#') {
                if (hex.len() == 3 || hex.len() == 6 || hex.len() == 8)
                    && hex.chars().all(|c| c.is_ascii_hexdigit())
                {
                    return Ok(UiArg::HexColor(trimmed.to_string()));
                }
                if !hex.is_empty() && hex.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    return Ok(UiArg::NodeRef(NodeId::new(trimmed)));
                }
            }
            if !trimmed.is_empty()
                && trimmed
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
                && trimmed
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_alphabetic() || c == '_')
                    .unwrap_or(false)
            {
                Ok(UiArg::Ident(trimmed.to_string()))
            } else {
                Ok(UiArg::Str(s.clone()))
            }
        }
        other => Err(format!("unsupported SET_PROP value `{other}`")),
    }
}
