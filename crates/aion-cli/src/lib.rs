<<<<<<< HEAD
pub mod android;
pub mod android_dev;
pub mod conformance;
pub mod ext_pkg;
pub mod ios;
pub mod mcp;
pub mod native_args;
pub mod query;
pub mod sim;
pub mod web;
pub mod web_build;
pub mod windows;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aion_ast::{DiagnosticReport, Program};
use aion_checker::check_program;
use aion_ext::{manifest_to_wit, ExtRegistry, WasmExtPlugin};
use aion_ext_crypto::CryptoPlugin;
use aion_ext_fs::FsPlugin;
use aion_ext_http::HttpPlugin;
use aion_ext_sqlite::SqlitePlugin;
use aion_parser::{parse_program, parse_program_with_stdlib, parse_to_json_report};
use serde_json::{json, Value};

use crate::mcp::parse_patch_ops_value;

/// User-global external WASM plugin directory (`~/.aion/ext`).
pub fn global_ext_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|h| PathBuf::from(h).join(".aion").join("ext"))
}

/// Project-local external WASM plugin directory (`./.aion/ext`).
pub fn local_ext_dir() -> PathBuf {
    PathBuf::from(".aion").join("ext")
}

/// Builds an [`ExtRegistry`] preloaded with built-in plugins, any `.json` ABI manifests in
/// `manifests_dir`, and dynamically discovered external `.wasm` plugins from `~/.aion/ext` and
/// `./.aion/ext`.
pub fn build_registry(manifests_dir: Option<&Path>) -> Result<ExtRegistry, String> {
    build_registry_with_ext_dir(manifests_dir, None)
}

/// Same as [`build_registry`], plus an optional extra directory `ext_dir` containing WASM plugins.
pub fn build_registry_with_ext_dir(
    manifests_dir: Option<&Path>,
    ext_dir: Option<&Path>,
) -> Result<ExtRegistry, String> {
    let mut reg = ExtRegistry::new();
    // Core SDK built-ins: the 4 local OS/network/storage primitives (`http`, `fs`, `crypto`, `sqlite`).
    // All other `#EXT` modules (`dotenv`, `mongo`, `firebase-auth`, etc. — or a Turso/libSQL WASM
    // override for `aion/sqlite`) are external WebAssembly plugins installed via
    // `aion ext install github.com/<owner>/<repo>[@tag]`.
    reg.register_plugin(Arc::new(CryptoPlugin::new()))
        .map_err(|e| format!("failed to register crypto plugin: {e}"))?;
    reg.register_plugin(Arc::new(HttpPlugin::new()))
        .map_err(|e| format!("failed to register http plugin: {e}"))?;
    reg.register_plugin(Arc::new(FsPlugin::new()))
        .map_err(|e| format!("failed to register fs plugin: {e}"))?;
    reg.register_plugin(Arc::new(SqlitePlugin::new()))
        .map_err(|e| format!("failed to register sqlite plugin: {e}"))?;

    let fallback_local = Path::new("manifests");
    let fallback_sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../manifests");
    let dirs: Vec<&Path> = match manifests_dir {
        Some(dir) => vec![dir, fallback_sdk.as_path()],
        None => vec![fallback_local, fallback_sdk.as_path()],
    };

    for dir in dirs {
        if dir.is_dir() {
            let entries = fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) == Some("json") {
                    if let Ok(manifest) = aion_ext::ExtManifest::from_file(&p) {
                        if reg.resolve(&manifest.id, &manifest.ver).is_none() {
                            let _ = reg.register_manifest(manifest);
                        }
                    }
                }
            }
        }
    }

    // Auto-discover external WebAssembly plugins (global -> project-local -> explicit --ext-dir).
    if let Some(gdir) = global_ext_dir() {
        let _ = reg.load_wasm_dir(&gdir);
    }
    let ldir = local_ext_dir();
    let _ = reg.load_wasm_dir(&ldir);
    if let Some(extra) = ext_dir {
        reg.load_wasm_dir(extra)?;
    }

    Ok(reg)
}

/// Lists all registered `#EXT` modules (built-in, dynamic `.wasm`, and manifest-only).
pub fn cmd_ext_list(reg: &ExtRegistry) -> Value {
    let modules: Vec<Value> = reg
        .list_modules_detailed()
        .into_iter()
        .map(|(id, ver, backend, caps)| {
            json!({
                "id": id,
                "ver": ver,
                "backend": backend,
                "caps": caps
            })
        })
        .collect();
    json!({
        "ok": true,
        "count": modules.len(),
        "modules": modules
    })
}

/// Validates and installs an external `#EXT` plugin directory (WASM `manifest.json` + `plugin.wasm`
/// or native Android `manifest.json` + `android.sources`) into `<target_root>/<org>/<pkg>/<ver>/`.
pub fn cmd_ext_install(source_dir: &Path, target_root: &Path) -> Result<Value, String> {
    let manifest_src = source_dir.join("manifest.json");
    let wasm_src = source_dir.join("plugin.wasm");
    if !manifest_src.is_file() {
        return Err(format!("missing manifest.json in {}", source_dir.display()));
    }

    let manifest = aion_ext::ExtManifest::from_file(&manifest_src)
        .map_err(|e| format!("invalid manifest.json in {}: {e}", source_dir.display()))?;

    let has_wasm = wasm_src.is_file();
    let has_android = manifest
        .android
        .as_ref()
        .map(|a| !a.sources.is_empty())
        .unwrap_or(false);

    if !has_wasm && !has_android {
        return Err(format!(
            "missing plugin.wasm (and no android.sources declared in manifest.json) in {}",
            source_dir.display()
        ));
    }

    if has_wasm {
        // Validate manifest + compile WASM module + check ABI v1 exports before installing.
        let _ = WasmExtPlugin::from_files(&manifest_src, &wasm_src)?;
    }

    if let Some(android) = &manifest.android {
        for rel in &android.sources {
            let src_file = source_dir.join(rel);
            if !src_file.is_file() {
                return Err(format!(
                    "missing declared android source `{rel}` in {}",
                    source_dir.display()
                ));
            }
        }
    }

    let (org, pkg) = manifest
        .id
        .split_once('/')
        .ok_or_else(|| format!("invalid module id `{}`", manifest.id))?;

    let dest_dir = target_root.join(org).join(pkg).join(&manifest.ver);
    fs::create_dir_all(&dest_dir)
        .map_err(|e| format!("failed to create {}: {e}", dest_dir.display()))?;
    fs::copy(&manifest_src, dest_dir.join("manifest.json"))
        .map_err(|e| format!("failed to copy manifest.json: {e}"))?;

    if has_wasm {
        fs::copy(&wasm_src, dest_dir.join("plugin.wasm"))
            .map_err(|e| format!("failed to copy plugin.wasm: {e}"))?;
    }

    let mut copied_android_sources = Vec::new();
    if let Some(android) = &manifest.android {
        for rel in &android.sources {
            let src_file = source_dir.join(rel);
            let dst_file = dest_dir.join(rel);
            if let Some(parent) = dst_file.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
            }
            fs::copy(&src_file, &dst_file)
                .map_err(|e| format!("failed to copy {rel}: {e}"))?;
            copied_android_sources.push(rel.clone());
        }
    }

    let backend = if has_wasm && has_android {
        "wasm+native-platform"
    } else if has_wasm {
        "wasm"
    } else {
        "native-platform"
    };

    Ok(json!({
        "ok": true,
        "id": manifest.id,
        "ver": manifest.ver,
        "backend": backend,
        "caps": manifest.caps,
        "android_sources": copied_android_sources,
        "installed_path": dest_dir.display().to_string()
    }))
}

/// Removes an installed external WASM `#EXT` plugin (`org/pkg`) from `target_root`.
pub fn cmd_ext_remove(module_id: &str, target_root: &Path) -> Result<Value, String> {
    let Some((org, pkg)) = module_id.split_once('/') else {
        return Err(format!(
            "invalid module id `{module_id}`: expected `org/pkg`"
        ));
    };
    if org.is_empty()
        || pkg.is_empty()
        || org.contains("..")
        || pkg.contains("..")
        || pkg.contains('/')
        || pkg.contains('\\')
    {
        return Err(format!("invalid module id `{module_id}`"));
    }
    let pkg_dir = target_root.join(org).join(pkg);
    if !pkg_dir.exists() {
        return Err(format!(
            "wasm plugin `{module_id}` is not installed in {}",
            target_root.display()
        ));
    }
    fs::remove_dir_all(&pkg_dir)
        .map_err(|e| format!("failed to remove {}: {e}", pkg_dir.display()))?;
    Ok(json!({
        "ok": true,
        "removed": module_id,
        "path": pkg_dir.display().to_string()
    }))
}

/// Inspects a registered `#EXT` module (manifest JSON, backend kind, and generated WIT).
pub fn cmd_ext_inspect(
    reg: &ExtRegistry,
    module_id: &str,
    version_req: Option<&str>,
) -> Result<Value, String> {
    let entry = if let Some(ver) = version_req {
        reg.resolve_entry(module_id, ver)
    } else {
        reg.list_modules()
            .into_iter()
            .filter(|(id, _)| *id == module_id)
            .last()
            .and_then(|(id, ver)| reg.resolve_entry(id, ver))
    }
    .ok_or_else(|| format!("module `{module_id}` not found"))?;

    Ok(json!({
        "ok": true,
        "id": entry.manifest.id,
        "ver": entry.manifest.ver,
        "backend": entry.backend.kind_name(),
        "manifest": entry.manifest,
        "wit": manifest_to_wit(&entry.manifest)
    }))
}

/// Executes `aion create <name> [dir]`: scaffolds a canonical 3-file AION project
/// (`aion.toml`, `app.aion`, `AGENTS.md`) ready for AI-driven development.
pub fn cmd_create(project_name: &str, base_dir: &Path) -> Result<serde_json::Value, String> {
    let trimmed = project_name.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!(
            "invalid project name `{project_name}`: use ASCII letters, digits, `-`, or `_`"
        ));
    }

    let project_dir = base_dir.join(trimmed);
    if project_dir.exists() {
        return Err(format!(
            "directory `{}` already exists",
            project_dir.display()
        ));
    }

    fs::create_dir_all(&project_dir)
        .map_err(|e| format!("failed to create {}: {e}", project_dir.display()))?;

    let safe_pkg: String = trimmed
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let default_app_id = if safe_pkg.is_empty() {
        "com.aion.app".to_string()
    } else {
        format!("com.aion.{safe_pkg}")
    };
    let aion_sdk_ver = env!("CARGO_PKG_VERSION");

    let aion_toml = format!(
        r#"[project]
name = "{trimmed}"
app_id = "{default_app_id}"
version = "0.1.0+1"
aion_version = "{aion_sdk_ver}"
entry = "app.aion"
targets = ["web", "android", "ios"]

[ext]
# External native ABI modules (#EXT):
# db = "aion/mongo@1.2"
# auth = "aion/firebase-auth@2.0"
# maps = "aion/maps@1.0"

[libs]
# External pure-AION UI libraries (imported with #USE "libs/..."):
# ui = "libs/ui_kit.aion"
"#
    );

    let app_aion = format!(
        r#"// {trimmed} — Canonical AION Full-Stack Starter
#SRV0:HTTP[port:8080, proto:on]

#M_StatusRes:StatusRes{{message:str, count:i32}}

#API_ping:#SRV0.POST["/v1/ping"] IN{{current:i32}} OUT{{#M_StatusRes}} {{
  {{message: "ok", count: in.current + 1}} -> RET
}}

#S_count:i32 = 0
#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:#F8FAFC]{{#N_main}}
#N_main:FLEX[dir:col, justify:center, align:center, gap:16]{{#N_title, #N_count, #N_btn_inc}}
#N_title:TXT[size:22, weight:700, color:#0F172A]{{"{trimmed} · AION"}}
#N_count:TXT[size:16, weight:500, color:#334155]{{"Contador: {{#S_count}}"}}
#N_btn_inc:BTN[w:180, h:46, r:8, bg:#2563EB]{{#N_lbl_inc}} @tap->CALL(#API_ping, {{current:#S_count}})=>#S_count=res.count @err->TOAST("Error")
#N_lbl_inc:TXT[size:15, weight:600, color:#FFFFFF]{{"Incrementar (+1)"}}
"#
    );

    let agents_md = format!(
        r#"# {trimmed} — AION Agent Guidelines

1. **Zero Nesting & Canonical Props:** Keep `app.aion` strictly flat with semantic IDs (`#M_Item`, `#API_save`, `#S_count`, `#C_total`, `#ACT_reset`, `#N_root`) and explicit `key:value` UI properties (`w:`, `h:`, `r:`, `bg:`, `dir:col|row`, `justify:`, `align:`).
2. **Verify External Modules First:** Always call MCP tool `aion_inspect_ext` before invoking any `#EXT` method.
3. **Mandatory Validation Loop:** After every edit or `aion_patch`, run:
   - `aion_check` (must return `ok: true` with `0` errors and `0` `W_POSITIONAL_UI_ARGS` warnings).
   - `aion_layout_tree` for both `mobile` (`390x844`) and `desktop` (`1440x900`).
4. **Live Web Preview:** Run `aion web app.aion` to test the UI + `#API` endpoints in the browser.
"#
    );

    let toml_path = project_dir.join("aion.toml");
    let app_path = project_dir.join("app.aion");
    let agents_path = project_dir.join("AGENTS.md");

    fs::write(&toml_path, aion_toml).map_err(|e| format!("write aion.toml: {e}"))?;
    fs::write(&app_path, &app_aion).map_err(|e| format!("write app.aion: {e}"))?;
    fs::write(&agents_path, agents_md).map_err(|e| format!("write AGENTS.md: {e}"))?;

    Ok(json!({
        "ok": true,
        "project": trimmed,
        "path": project_dir.display().to_string(),
        "files": [
            toml_path.display().to_string(),
            app_path.display().to_string(),
            agents_path.display().to_string(),
        ],
        "next_steps": [
            format!("aion check {}/app.aion", project_dir.display()),
            format!("aion web {}/app.aion", project_dir.display()),
        ]
    }))
}

/// Executes `aion parse`: returns pretty JSON of the AST or structured JSON errors.
pub fn cmd_parse(source: &str) -> Result<String, String> {
    let prog = parse_to_json_report(source)?;
    serde_json::to_string_pretty(&prog).map_err(|e| e.to_string())
}

/// Executes `aion check`: parses and runs `aion-checker` (types + `#EXT` + `@err` + layout).
pub fn cmd_check(source: &str, registry: &ExtRegistry) -> (bool, String) {
    let report = match parse_program_with_stdlib(source) {
        Ok(prog) => check_program(&prog, registry),
        Err(diags) => DiagnosticReport::from_diagnostics(diags),
    };
    let ok = report.ok;
    let json = report
        .to_json_pretty()
        .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"{e}\"}}"));
    (ok, json)
}

/// Executes `aion patch`: applies `PatchOp`/`PatchDelta` transactionally and validates with `aion-checker`.
pub fn cmd_patch(
    source: &str,
    patch_json: &str,
    registry: &ExtRegistry,
) -> (bool, String, Option<Program>) {
    let mut prog = match parse_program(source) {
        Ok(p) => p,
        Err(diags) => {
            let report = DiagnosticReport::from_diagnostics(diags);
            return (false, report.to_json_pretty().unwrap(), None);
        }
    };

    let patch_val: Value = match serde_json::from_str(patch_json) {
        Ok(v) => v,
        Err(e) => {
            return (
                false,
                json!({ "ok": false, "error": format!("invalid patch JSON: {e}") }).to_string(),
                None,
            );
        }
    };

    let ops = match parse_patch_ops_value(&patch_val) {
        Ok(ops) => ops,
        Err(e) => {
            return (
                false,
                json!({ "ok": false, "error": e }).to_string(),
                None,
            );
        }
    };

    match prog.apply_patches(&ops) {
        Ok(patch_report) => {
            let check_report = check_program(&prog, registry);
            let ok = check_report.ok;
            let formatted_source = aion_ast::format_program(&prog);
            let out = serde_json::to_string_pretty(&json!({
                "ok": ok,
                "patch_report": patch_report,
                "check_report": check_report,
                "formatted_source": formatted_source,
                "program": prog
            }))
            .unwrap();
            (ok, out, Some(prog))
        }
        Err(err) => (
            false,
            serde_json::to_string_pretty(&json!({
                "ok": false,
                "patch_error": err.to_string()
            }))
            .unwrap(),
            None,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::serve_mcp_stdio;
    use std::io::Cursor;

    const EXAMPLE_AION: &str = r#"
#CFG:ENV{MONGO_URI, FB_PROJ_ID}
#EXT:db = "aion/mongo@1.2"
#EXT:auth = "aion/firebase-auth@2.0"
#SRV0:HTTP[port:8080, proto:on]
#MW0:PIPE(ctx) {
  let tok = ctx.hdr("Authorization")
  let usr = auth.verify(tok, CFG.FB_PROJ_ID) ? ERR(401, "invalid_token")
  ctx.set("uid", usr.uid) -> NEXT
}
#M0:User{id:str, uid:str, pts:i32}
#API0:#SRV0.POST["/v1/pts", #MW0] IN{delta:i32} OUT{#M0} {
  db.connect(CFG.MONGO_URI)
  db.upd("users", {uid:ctx.get("uid")}, {$inc:{pts:in.delta}}) -> RET
}
#S0:i32=0
#N0:ROOT[0,0,100%,100%,#F8FAFC]{#N1}
#N1:FLEX[v,c,c,16]{#N2,#N3}
#N2:TXT[24,700,#0F172A]{"Puntos: {#S0}"}
#N3:BTN[160,48,8,#2563EB]{#N4} @tap->CALL(#API0,{delta:10})=>#S0=res.pts @err->TOAST("Error")
#N4:TXT[16,600,#FFFFFF]{"Sumar +10"}
"#;

    #[test]
    fn cli_parse_check_and_patch_commands_work() {
        let reg = build_registry(None).unwrap();

        let ast_json = cmd_parse(EXAMPLE_AION).expect("parse should succeed");
        assert!(ast_json.contains("#API0"));

        let (ok, check_json) = cmd_check(EXAMPLE_AION, &reg);
        assert!(ok, "expected check ok, got: {check_json}");

        let patch_op = aion_ast::PatchOp::Patch {
            id: aion_ast::NodeId::new("#S0"),
            delta: aion_ast::PatchDelta::SetSignalInit {
                init: aion_ast::Expr {
                    kind: aion_ast::ExprKind::Int(42),
                    span: aion_ast::Span::default(),
                },
            },
        };
        let patch_json = serde_json::to_string(&patch_op).unwrap();
        let (patch_ok, patch_out, patched_prog) = cmd_patch(EXAMPLE_AION, &patch_json, &reg);
        assert!(patch_ok, "expected patch ok, got: {patch_out}");
        assert!(patched_prog.is_some());
    }

    #[test]
    fn mcp_stdio_exposes_and_executes_all_four_tools() {
        let reg = build_registry(None).unwrap();

        let patch_op = aion_ast::PatchOp::Patch {
            id: aion_ast::NodeId::new("#S0"),
            delta: aion_ast::PatchDelta::SetSignalInit {
                init: aion_ast::Expr {
                    kind: aion_ast::ExprKind::Int(99),
                    span: aion_ast::Span::default(),
                },
            },
        };

        let requests = [
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "aion_check",
                    "arguments": { "source": EXAMPLE_AION }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "aion_patch",
                    "arguments": {
                        "source": EXAMPLE_AION,
                        "patches": [patch_op]
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "aion_inspect_ext",
                    "arguments": { "module_id": "aion/mongo", "version": "1.2" }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "aion_layout_tree",
                    "arguments": {
                        "source": "#N0:ROOT[0,0,100%,100%,#F8FAFC]{#N1}\n#N1:FLEX[v,c,c,16]{#N2}\n#N2:BTN[500,48,8,#2563EB]{}",
                        "viewport": "mobile"
                    }
                }
            }),
        ];

        let input = requests
            .iter()
            .map(|r| serde_json::to_string(r).unwrap())
            .collect::<Vec<_>>()
            .join("\n");

        let mut output = Vec::new();
        serve_mcp_stdio(Cursor::new(input.as_bytes()), &mut output, &reg).unwrap();

        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();

        // 6 responses (notification produces no response)
        assert_eq!(lines.len(), 6);
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], "aion-mcp");

        // tools/list returns all 4 required MCP tools
        let tools = lines[1]["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "aion_check",
                "aion_patch",
                "aion_inspect_ext",
                "aion_layout_tree",
                "aion_query",
                "aion_sim",
                "aion_create",
                "aion_spec",
                "aion_build_android",
                "aion_build_web",
                "aion_build_ios",
                "aion_build_windows"
            ]
        );

        // aion_check succeeds on EXAMPLE_AION
        assert_eq!(lines[2]["result"]["isError"], false);

        // aion_patch succeeds transactionally and validates
        assert_eq!(lines[3]["result"]["isError"], false);
        let patch_text = lines[3]["result"]["content"][0]["text"].as_str().unwrap();
        let patch_body: Value = serde_json::from_str(patch_text).unwrap();
        assert_eq!(patch_body["ok"], true);
        assert_eq!(patch_body["patch_report"]["applied"], 1);

        // aion_inspect_ext returns manifest + WIT for aion/mongo
        assert_eq!(lines[4]["result"]["isError"], false);
        let ext_text = lines[4]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(ext_text.contains("aion/mongo"));
        assert!(ext_text.contains("interface mongo"));

        // aion_layout_tree detects 500px overflow on mobile 390px viewport
        assert_eq!(lines[5]["result"]["isError"], true);
        let layout_text = lines[5]["result"]["content"][0]["text"].as_str().unwrap();
        let layout_body: Value = serde_json::from_str(layout_text).unwrap();
        assert_eq!(layout_body["ok"], false);
        assert_eq!(layout_body["overflows"][0]["child_id"], "#N2");
    }

    #[test]
    fn cmd_create_scaffolds_valid_aion_project() {
        let reg = build_registry(None).unwrap();
        let tmp = std::env::temp_dir().join(format!("aion_create_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let res = cmd_create("xion", &tmp).expect("create should succeed");
        assert_eq!(res["ok"], true);
        let app_src = fs::read_to_string(tmp.join("xion/app.aion")).unwrap();
        let (ok, report_json) = cmd_check(&app_src, &reg);
        assert!(ok, "starter app.aion must pass aion check: {report_json}");
        let report_val: Value = serde_json::from_str(&report_json).unwrap();
        assert_eq!(
            report_val["warning_count"], 0,
            "starter app.aion must emit zero deprecation warnings: {report_json}"
        );
        assert!(tmp.join("xion/aion.toml").is_file());
        assert!(tmp.join("xion/AGENTS.md").is_file());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn android_generate_only_scaffolds_valid_gradle_project() {
        let prog = parse_program(EXAMPLE_AION).unwrap();
        let tmp = std::env::temp_dir().join(format!("aion_android_gen_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);

        let mut opts = crate::android::AndroidBuildOptions::default();
        opts.app_id = "com.grupoeho.nidox".to_string();
        opts.app_name = "Nidox".to_string();
        opts.out_dir = tmp.clone();
        opts.generate_only = true;

        let res = crate::android::build_android_aab(&prog, &opts).unwrap();
        assert!(res.ok);
        assert!(tmp.join("settings.gradle.kts").is_file());
        assert!(tmp.join("app/build.gradle.kts").is_file());
        assert!(tmp.join("app/src/main/AndroidManifest.xml").is_file());
        assert!(tmp.join("app/src/main/assets/aion_bundle.json").is_file());
        assert!(tmp
            .join("app/src/main/java/com/grupoeho/nidox/MainActivity.java")
            .is_file());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn web_hot_reload_and_hot_restart_swap_program_and_preserve_on_error() {
        let mut reg = build_registry(None).unwrap();
        reg.register_plugin(Arc::new(aion_ext_sqlite::SqlitePlugin::new()))
            .unwrap();
        let reg = Arc::new(reg);
        let tmp_file = std::env::temp_dir().join(format!("aion_hot_reload_{}.aion", std::process::id()));
        let v1 = r#"
#SRV0:HTTP[port:8080, proto:on]
#S0:i32=0
#N0:ROOT[0,0,100%,100%,#F8FAFC]{#N1}
#N1:TXT[18,600,#0F172A]{"V1: {#S0}"}
"#;
        fs::write(&tmp_file, v1).unwrap();
        let prog1 = parse_program(v1).unwrap();
        let state = crate::web::WebState::new(
            Some(tmp_file.clone()),
            prog1,
            reg,
            aion_runtime_net::RuntimeConfig::new(),
        )
        .unwrap();
        let mut rx = state.events_tx.subscribe();

        // Hot Reload with valid v2 edit
        let v2 = r#"
#SRV0:HTTP[port:8080, proto:on]
#S0:i32=0
#N0:ROOT[0,0,100%,100%,#F8FAFC]{#N1}
#N1:TXT[18,600,#0F172A]{"V2: {#S0}"}
"#;
        fs::write(&tmp_file, v2).unwrap();
        let rev2 = state.reload_from_disk(false).expect("hot reload v2 should succeed");
        assert_eq!(rev2, 2);
        let ev_reload = rx.try_recv().unwrap();
        assert!(ev_reload.contains("\"hot_reload\""));

        // Invalid edit does NOT crash or overwrite revision 2
        fs::write(&tmp_file, "#N0:BTN[500,48,8,#2563EB]{}").unwrap();
        let err_report = state.reload_from_disk(false).unwrap_err();
        assert!(!err_report.ok);
        assert_eq!(state.live.read().unwrap().revision, 2);
        let ev_err = rx.try_recv().unwrap();
        assert!(ev_err.contains("\"check_error\""));

        // Hot Restart after fixing file
        fs::write(&tmp_file, v2).unwrap();
        let rev3 = state.reload_from_disk(true).expect("hot restart should succeed");
        assert_eq!(rev3, 3);
        let ev_restart = rx.try_recv().unwrap();
        assert!(ev_restart.contains("\"hot_restart\""));

        let _ = fs::remove_file(&tmp_file);
    }

    #[test]
    fn web_build_release_emits_static_hosting_bundle() {
        let prog = parse_program(EXAMPLE_AION).unwrap();
        let tmp = std::env::temp_dir().join(format!("aion_web_dist_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);

        let opts = crate::web_build::WebBuildOptions {
            app_name: "Nidox Web".to_string(),
            version_name: "1.2.3".to_string(),
            build_number: 14,
            api_base_url: Some("https://api.nidox.app".to_string()),
            out_dir: tmp.clone(),
            release: true,
            wasm: false,
            ..Default::default()
        };
        let res = crate::web_build::build_web_bundle(&prog, &opts).unwrap();
        assert!(res.ok);
        assert_eq!(res.mode, "release");
        assert!(tmp.join("index.html").is_file());
        assert!(tmp.join("aion_bundle.json").is_file());
        assert!(tmp.join("version.json").is_file());
        assert!(tmp.join("schema.proto").is_file());

        let html = fs::read_to_string(tmp.join("index.html")).unwrap();
        assert!(html.contains("aion_bundle.json?v=1.2.3-14"));
        assert!(html.contains("version.json"));

        let meta = crate::web_build::ProjectMeta::parse_toml_str(
            r#"
[project]
name = "BudgetApp"
app_id = "com.aho.budget"
version = "1.2.3+14"
aion_version = "0.1.0"
entry = "app.aion"
"#,
        );
        assert_eq!(meta.version.as_deref(), Some("1.2.3"));
        assert_eq!(meta.build_number, Some(14));
        assert_eq!(meta.aion_version.as_deref(), Some("0.1.0"));
        assert_eq!(meta.full_version(), "1.2.3+14");

        let bundle_raw = fs::read_to_string(tmp.join("aion_bundle.json")).unwrap();
        assert!(bundle_raw.contains("https://api.nidox.app"));
        assert!(bundle_raw.contains("\"mobile\""));
        assert!(bundle_raw.contains("\"desktop\""));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn mcp_ai_first_features_file_path_patches_query_sim_and_spec_parity() {
        let reg = build_registry(None).unwrap();
        let example_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/countdown_ai_first.aion");
        let tmp_file =
            std::env::temp_dir().join(format!("aion_ai_first_patch_{}.aion", std::process::id()));
        fs::copy(&example_path, &tmp_file).unwrap();

        let requests = [
            // 1. aion_spec single source of truth parity
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "aion_spec", "arguments": {} }
            }),
            // 2. aion_check using file_path
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "aion_check",
                    "arguments": { "file_path": tmp_file.display().to_string() }
                }
            }),
            // 3. aion_query summary, refs, subtree, orphans
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "aion_query",
                    "arguments": { "file_path": tmp_file.display().to_string(), "mode": "summary" }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "aion_query",
                    "arguments": { "file_path": tmp_file.display().to_string(), "mode": "refs", "target": "#S_left" }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "aion_query",
                    "arguments": { "file_path": tmp_file.display().to_string(), "mode": "subtree", "root": "#N_controls" }
                }
            }),
            // 4. aion_sim headless deterministic run with #C_pct, #ACT_reset, atomic guard block & assertions
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "aion_sim",
                    "arguments": {
                        "file_path": tmp_file.display().to_string(),
                        "steps": [
                            { "tap": "#N_btn_start" },
                            { "tick": 5 }
                        ],
                        "assert": {
                            "#S_running": true,
                            "#S_left": 5,
                            "#C_pct": 50.0,
                            "#S_alarm": false,
                            "beeps": 0
                        }
                    }
                }
            }),
            // 5. aion_sim reaching 0 triggers atomic guard block (BEEP + NOTIFY + alarm=true + running=false), then reset restores state
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "aion_sim",
                    "arguments": {
                        "file_path": tmp_file.display().to_string(),
                        "steps": [
                            { "tap": "#N_btn_start" },
                            { "tick": 11 }
                        ],
                        "assert": {
                            "#S_left": 0,
                            "#C_pct": 0.0,
                            "#S_alarm": true,
                            "#S_running": false,
                            "beeps": 1,
                            "notifications_count": 1
                        }
                    }
                }
            }),
            // 6. aion_patch using high-level AION syntax UPSERT + SET_PROP + APPEND_EVENT + write:true
            json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/call",
                "params": {
                    "name": "aion_patch",
                    "arguments": {
                        "file_path": tmp_file.display().to_string(),
                        "write": true,
                        "patches": [
                            { "op": "SET_PROP", "id": "#N_btn_start", "prop": "bg", "value": "#15803D" },
                            { "op": "APPEND_EVENT", "id": "#N_btn_pause", "code": "@tap->TOAST(\"Pausado\")" },
                            { "op": "UPSERT", "code": "#N_title:TXT[size:24, weight:700, color:#0F172A]{\"Temporizador V2\"}" }
                        ]
                    }
                }
            }),
        ];

        let input = requests
            .iter()
            .map(|r| serde_json::to_string(r).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        let mut output = Vec::new();
        serve_mcp_stdio(Cursor::new(input.as_bytes()), &mut output, &reg).unwrap();
        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 8);

        // 1. spec parity: 16 frozen widgets
        let spec: Value = serde_json::from_str(lines[0]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(spec["base_widget_count"], 16);
        assert!(spec["canvas_ops"]["rect"].is_object());

        // 2. check ok via file_path
        assert_eq!(lines[1]["result"]["isError"], false);

        // 3. query summary / refs / subtree
        let summary: Value = serde_json::from_str(lines[2]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(summary["computed"].as_array().unwrap().len(), 1);
        assert_eq!(summary["actions"].as_array().unwrap().len(), 1);
        assert_eq!(summary["components"].as_array().unwrap().len(), 1);

        let refs: Value = serde_json::from_str(lines[3]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert!(refs["readers"].as_array().unwrap().iter().any(|v| v == "#C_pct"));
        assert!(refs["writers"].as_array().unwrap().iter().any(|v| v == "#ACT_reset"));

        let subtree: Value = serde_json::from_str(lines[4]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(subtree["node_count"], 7);
        assert!(subtree["referenced_actions"].as_array().unwrap().iter().any(|v| v == "#ACT_reset"));

        // 4 & 5. sim assertions passed
        assert_eq!(lines[5]["result"]["isError"], false, "sim #1 failed: {}", lines[5]);
        assert_eq!(lines[6]["result"]["isError"], false, "sim #2 failed: {}", lines[6]);

        // 6. high-level AION patch succeeded and wrote back to tmp_file
        assert_eq!(lines[7]["result"]["isError"], false, "patch failed: {}", lines[7]);
        let disk_src = fs::read_to_string(&tmp_file).unwrap();
        assert!(disk_src.contains("#15803D"));
        assert!(disk_src.contains("TOAST(\"Pausado\")"));
        assert!(disk_src.contains("Temporizador V2"));

        let _ = fs::remove_file(&tmp_file);
    }

    #[test]
    fn e2e_mini_ehostore_webhook_hmac_sqlite_fs_fn_and_cli_task() {
        use aion_runtime_net::{
            build_router, run_task_by_flag, EvalOutcome, RuntimeConfig, JSON_MIME,
        };
        use axum::body::Body;
        use axum::http::{header, Request, StatusCode};
        use std::sync::atomic::AtomicBool;
        use tower::ServiceExt;

        let tmp_dir =
            std::env::temp_dir().join(format!("aion_ehostore_e2e_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();
        let log_file = tmp_dir
            .join("webhook_debug.log")
            .to_string_lossy()
            .replace('\\', "/");

        let src = format!(
            r#"
#CFG:ENV{{TN_SECRET, DB_PATH}}
#EXT:crypto = "aion/crypto@1.0"
#EXT:db = "aion/sqlite@1.0"
#EXT:fs = "aion/fs@1.0"

#SRV0:HTTP[port:8080, proto:on]
#M_OrderRes:OrderRes{{ok:bool, saved:i32}}

#MW_hmac:PIPE(ctx) {{
  let sig = ctx.hdr("x-linkedstore-hmac-sha256")
  let valid = crypto.verify_hmac_sha256(ctx.raw_body_str(), CFG.TN_SECRET, sig, "hex")
  if !valid {{
    -> ERR(401, "invalid_hmac")
  }}
  ctx.set("verified", true) -> NEXT
}}

#FN_normalize_sku(raw:str) -> str {{
  UPPER(TRIM(raw)) -> RET
}}

#API_order:#SRV0.POST["/orders/created", #MW_hmac] IN{{order_id:str, sku:str, total:f64}} OUT{{#M_OrderRes}} {{
  let sku = #FN_normalize_sku(in.sku)
  db.exec("INSERT INTO orders (id, sku, total) VALUES (?1, ?2, ?3)", [in.order_id, sku, in.total])
  fs.append_line("{log_file}", "order:" + in.order_id + ":" + sku)
  let rows = db.query("SELECT id FROM orders", [])
  {{ok: true, saved: LEN(rows)}} -> RET
}}

#TASK_migrate:CLI[flag:"--migrate", desc:"Create SQLite tables"] {{
  db.open(CFG.DB_PATH)
  db.exec("CREATE TABLE IF NOT EXISTS orders (id TEXT PRIMARY KEY, sku TEXT, total REAL)", [])
  {{migrated: true}} -> RET
}}
"#
        );

        let mut reg = build_registry(None).unwrap();
        reg.register_plugin(Arc::new(aion_ext_sqlite::SqlitePlugin::new()))
            .unwrap();
        let reg = Arc::new(reg);
        let prog = parse_program(&src).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "mini-ehostore check failed: {:?}", rep.diagnostics);

        let cfg = RuntimeConfig::new()
            .with_env("TN_SECRET", "super-secret-key")
            .with_env("DB_PATH", ":memory:");

        // 1. Run `--migrate` CLI task to open SQLite and create table
        let mig = run_task_by_flag(
            &prog,
            &reg,
            &cfg,
            "--migrate",
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        assert!(matches!(mig, EvalOutcome::Ret(_)));

        // 2. Compute real HMAC-SHA256 over raw JSON payload
        let raw_payload = r#"{"order_id":"ORD-900","sku":"  ds-2cd  ","total":1599.9}"#;
        let sig_val = reg
            .invoke(
                "aion/crypto",
                "1.0",
                "hmac_sha256_hex",
                vec![
                    aion_ext::ExtValue::Str(raw_payload.into()),
                    aion_ext::ExtValue::Str("super-secret-key".into()),
                ],
            )
            .unwrap();
        let aion_ext::ExtValue::Str(valid_sig) = sig_val else {
            panic!("expected hex signature");
        };

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let router = build_router(prog, Arc::clone(&reg), cfg).unwrap();

            // 3. Invalid HMAC -> 401
            let bad_req = Request::builder()
                .method("POST")
                .uri("/orders/created")
                .header(header::CONTENT_TYPE, JSON_MIME)
                .header(header::ACCEPT, JSON_MIME)
                .header("x-linkedstore-hmac-sha256", "deadbeef")
                .body(Body::from(raw_payload))
                .unwrap();
            let bad_resp = router.clone().oneshot(bad_req).await.unwrap();
            assert_eq!(bad_resp.status(), StatusCode::UNAUTHORIZED);

            // 4. Valid HMAC -> 200, stored in SQLite, appended to log file
            let ok_req = Request::builder()
                .method("POST")
                .uri("/orders/created")
                .header(header::CONTENT_TYPE, JSON_MIME)
                .header(header::ACCEPT, JSON_MIME)
                .header("x-linkedstore-hmac-sha256", valid_sig)
                .body(Body::from(raw_payload))
                .unwrap();
            let ok_resp = router.oneshot(ok_req).await.unwrap();
            assert_eq!(ok_resp.status(), StatusCode::OK);
        });

        let log_contents = fs::read_to_string(&log_file).unwrap();
        assert!(log_contents.contains("order:ORD-900:DS-2CD"));
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn e2e_dotenv_ext_loads_env_file_for_cfg_and_get() {
        use aion_runtime_net::{run_task_by_flag, EvalOutcome, RuntimeConfig};
        use std::sync::atomic::AtomicBool;

        let pid = std::process::id();
        let tmp_dir = std::env::temp_dir().join(format!("aion_dotenv_e2e_{pid}"));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();

        let env_file = tmp_dir.join(".env");
        let env_path = env_file.to_string_lossy().replace('\\', "/");
        let var_name = format!("AION_E2E_API_TOKEN_{pid}");
        std::env::remove_var(&var_name);
        fs::write(
            &env_file,
            format!("# local secrets\n{var_name}=\"tok_live_12345\"\n"),
        )
        .unwrap();

        let src = format!(
            r#"
#CFG:ENV{{{var_name}}}
#EXT:dotenv = "aion/dotenv@1.0"

#TASK_check_env:CLI[flag:"--check-env", desc:"Verify dotenv loading"] {{
  let loaded = dotenv.load("{env_path}")
  let via_cfg = CFG.{var_name}
  let via_get = dotenv.get("{var_name}", "missing")
  let via_fallback = dotenv.get("AION_NONEXISTENT_{pid}", "default_ok")
  {{cfg: via_cfg, get: via_get, fallback: via_fallback, map_val: loaded.{var_name}}} -> RET
}}
"#
        );

        let dist_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist");
        let reg = Arc::new(build_registry_with_ext_dir(None, Some(&dist_dir)).unwrap());
        let prog = parse_program(&src).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "dotenv e2e check failed: {:?}", rep.diagnostics);

        let outcome = run_task_by_flag(
            &prog,
            &reg,
            &RuntimeConfig::new(),
            "--check-env",
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();

        let EvalOutcome::Ret(aion_ext::ExtValue::Map(res)) = outcome else {
            panic!("expected Ret(Map), got {outcome:?}");
        };
        assert_eq!(
            res.get("cfg"),
            Some(&aion_ext::ExtValue::Str("tok_live_12345".into()))
        );
        assert_eq!(
            res.get("get"),
            Some(&aion_ext::ExtValue::Str("tok_live_12345".into()))
        );
        assert_eq!(
            res.get("fallback"),
            Some(&aion_ext::ExtValue::Str("default_ok".into()))
        );
        assert_eq!(
            res.get("map_val"),
            Some(&aion_ext::ExtValue::Str("tok_live_12345".into()))
        );

        std::env::remove_var(&var_name);
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn e2e_external_wasm_plugin_install_discover_check_and_run() {
        use aion_runtime_net::{run_task_by_flag, EvalOutcome, RuntimeConfig};
        use std::sync::atomic::AtomicBool;

        let pid = std::process::id();
        let tmp_dir = std::env::temp_dir().join(format!("aion_wasm_ext_e2e_{pid}"));
        let _ = fs::remove_dir_all(&tmp_dir);
        let pkg_src = tmp_dir.join("pkg_src");
        let ext_root = tmp_dir.join("ext_installed");
        fs::create_dir_all(&pkg_src).unwrap();

        let manifest_json = r#"{
          "abi": 1,
          "id": "acme/tax-wasm",
          "ver": "1.0.0",
          "caps": ["clock"],
          "types": {},
          "errs": [],
          "fns": {
            "rate_label": {
              "args": [{ "n": "country", "t": "str" }],
              "ret": "str",
              "async": false,
              "errs": []
            }
          }
        }"#;

        let wat_src = r#"
        (module
          (import "aion_host" "clock_now_ms" (func $clock_now_ms (result i64)))
          (memory (export "memory") 1)
          (global $heap (mut i32) (i32.const 1024))
          (data (i32.const 64) "{\"ok\":\"IVA-16-WASM\"}")

          (func (export "aion_alloc") (param $len i32) (result i32)
            (local $ptr i32)
            (local.set $ptr (global.get $heap))
            (global.set $heap (i32.add (global.get $heap) (local.get $len)))
            (local.get $ptr)
          )

          (func (export "aion_invoke") (param $req_ptr i32) (param $req_len i32) (result i64)
            (drop (call $clock_now_ms))
            ;; ptr=64, len=20
            (i64.or
              (i64.shl (i64.const 64) (i64.const 32))
              (i64.const 20)
            )
          )
        )
        "#;

        let wasm_bytes = wat::parse_str(wat_src).unwrap();
        fs::write(pkg_src.join("manifest.json"), manifest_json).unwrap();
        fs::write(pkg_src.join("plugin.wasm"), wasm_bytes).unwrap();

        // 1. Install external WASM plugin into ext_root
        let installed = cmd_ext_install(&pkg_src, &ext_root).unwrap();
        assert_eq!(installed["ok"], true);
        assert_eq!(installed["backend"], "wasm");

        // 2. Auto-discover via build_registry_with_ext_dir
        let reg = Arc::new(build_registry_with_ext_dir(None, Some(&ext_root)).unwrap());
        let listed = cmd_ext_list(&reg);
        let found = listed["modules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "acme/tax-wasm")
            .expect("wasm plugin should be listed");
        assert_eq!(found["backend"], "wasm");

        // 3. Parse, check, and execute an AION program invoking the external .wasm plugin
        let src = r#"
#EXT:tax = "acme/tax-wasm@1.0"

#TASK_tax:CLI[flag:"--tax", desc:"Invoke external WASM plugin"] {
  let label = tax.rate_label("MX")
  {label: label} -> RET
}
"#;
        let prog = parse_program(src).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "wasm e2e check failed: {:?}", rep.diagnostics);

        let outcome = run_task_by_flag(
            &prog,
            &reg,
            &RuntimeConfig::new(),
            "--tax",
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        let EvalOutcome::Ret(aion_ext::ExtValue::Map(res)) = outcome else {
            panic!("expected Ret(Map), got {outcome:?}");
        };
        assert_eq!(
            res.get("label"),
            Some(&aion_ext::ExtValue::Str("IVA-16-WASM".into()))
        );

        // 4. Uninstall cleanly
        let removed = cmd_ext_remove("acme/tax-wasm", &ext_root).unwrap();
        assert_eq!(removed["ok"], true);
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn e2e_remote_http_install_records_aion_toml_and_ext_sync_restores() {
        use crate::ext_pkg::{install_remote_ext, sync_ext_from_toml};
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let pid = std::process::id();
        let tmp_dir = std::env::temp_dir().join(format!("aion_ext_remote_e2e_{pid}"));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();

        let manifest_bytes = br#"{
          "abi": 1,
          "id": "acme/remote-demo",
          "ver": "1.2.0",
          "caps": [],
          "types": {},
          "errs": [],
          "fns": {
            "ping": {
              "args": [],
              "ret": "str",
              "async": false,
              "errs": []
            }
          }
        }"#
        .to_vec();
        let wasm_bytes = wat::parse_str(
            r#"
        (module
          (memory (export "memory") 1)
          (global $heap (mut i32) (i32.const 1024))
          (data (i32.const 64) "{\"ok\":\"remote-pong\"}")
          (func (export "aion_alloc") (param $len i32) (result i32)
            (local $ptr i32)
            (local.set $ptr (global.get $heap))
            (global.set $heap (i32.add (global.get $heap) (local.get $len)))
            (local.get $ptr)
          )
          (func (export "aion_invoke") (param $req_ptr i32) (param $req_len i32) (result i64)
            (i64.or (i64.shl (i64.const 64) (i64.const 32)) (i64.const 20))
          )
        )
        "#,
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let m_clone = manifest_bytes.clone();
        let w_clone = wasm_bytes.clone();
        // Serve 4 HTTP requests: 2 for install_remote_ext + 2 for sync_ext_from_toml
        let server = std::thread::spawn(move || {
            for _ in 0..4 {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut buf = [0u8; 1024];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let (body, ctype) = if req.contains("GET /manifest.json") {
                        (&m_clone[..], "application/json")
                    } else if req.contains("GET /plugin.wasm") {
                        (&w_clone[..], "application/wasm")
                    } else {
                        (&b"not found"[..], "text/plain")
                    };
                    let status = if req.contains("GET /manifest.json") || req.contains("GET /plugin.wasm") {
                        "200 OK"
                    } else {
                        "404 Not Found"
                    };
                    let header = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(body);
                }
            }
        });

        let toml_path = tmp_dir.join("aion.toml");
        fs::write(&toml_path, "[project]\nname = \"demo\"\n\n[ext]\n").unwrap();
        let ext_root = tmp_dir.join(".aion").join("ext");
        let base_url = format!("http://{addr}");

        // 1. Install remote plugin and verify it records into aion.toml
        let res = install_remote_ext(&base_url, &ext_root, Some(&toml_path)).unwrap();
        assert_eq!(res["ok"], true);
        assert_eq!(res["id"], "acme/remote-demo");
        assert_eq!(res["recorded_in_toml"], true);
        assert!(res["sha256"].as_str().unwrap().starts_with("sha256:"));

        let toml_after = fs::read_to_string(&toml_path).unwrap();
        assert!(toml_after.contains(&format!("remote_demo = \"{base_url}\"")));

        // 2. Wipe .aion/ext and restore with `sync_ext_from_toml`
        fs::remove_dir_all(&ext_root).unwrap();
        let sync_res = sync_ext_from_toml(&toml_path, &ext_root).unwrap();
        assert_eq!(sync_res["ok"], true);
        assert_eq!(sync_res["synced_count"], 1);

        // 3. Verify restored WASM plugin executes cleanly
        let reg = build_registry_with_ext_dir(None, Some(&ext_root)).unwrap();
        let out = reg.invoke("acme/remote-demo", "1.2", "ping", vec![]).unwrap();
        assert_eq!(out, aion_ext::ExtValue::Str("remote-pong".into()));

        let _ = server.join();
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn slim_sdk_bundles_only_crypto_fs_http_and_sqlite() {
        let reg = build_registry(None).unwrap();
        let mut builtins: Vec<&str> = reg
            .list_modules_detailed()
            .into_iter()
            .filter(|(_, _, backend, _)| *backend == "builtin")
            .map(|(id, _, _, _)| id)
            .collect();
        builtins.sort();
        assert_eq!(
            builtins,
            vec!["aion/crypto", "aion/fs", "aion/http", "aion/sqlite"]
        );
    }

    #[test]
    fn e2e_native_android_camera_and_barcode_plugins_install_check_and_generate() {
        let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cam_dist = workspace_root.join("dist/aion-ext-camera");
        let bc_dist = workspace_root.join("dist/aion-ext-barcode");

        let tmp_dir = std::env::temp_dir().join(format!(
            "aion_android_ext_e2e_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ext_root = tmp_dir.join(".aion/ext");
        let out_dir = tmp_dir.join("build/android");

        // 1. Install both external native Android plugins into isolated ext_root
        let cam_res = cmd_ext_install(&cam_dist, &ext_root).unwrap();
        assert_eq!(cam_res["ok"], true);
        assert_eq!(cam_res["id"], "aion/camera");
        assert_eq!(cam_res["backend"], "native-platform");

        let bc_res = cmd_ext_install(&bc_dist, &ext_root).unwrap();
        assert_eq!(bc_res["ok"], true);
        assert_eq!(bc_res["id"], "aion/barcode");
        assert_eq!(bc_res["backend"], "native-platform");

        // 2. Check a full AION program using both CameraView and BarcodeScanner
        let src = r#"
#EXT:cam = "aion/camera@1.0"
#EXT:bc = "aion/barcode@1.0"

#S_facing:str = "back"
#S_torch:bool = false
#S_capture_seq:i32 = 0
#S_photo:str = ""
#S_code:str = ""
#S_fmt:str = ""

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#0F172A]{#N_router}
#N_router:ROUTER[#N_scr_scan]{#N_scr_scan, #N_scr_cam}

#N_scr_scan:FLEX[dir:v, justify:s, align:c, gap:12]{#N_scanner, #N_lbl_code}
#N_scanner:bc.BarcodeScanner[w:340, h:300, formats:"QR,EAN13,CODE128", torch:#S_torch]{}
  @scan->{ #S_code = item.code; #S_fmt = item.format }
  @error->TOAST(item.message)
#N_lbl_code:TXT[size:16, weight:700, color:#38BDF8]{"[{#S_fmt}] {#S_code}"}

#N_scr_cam:FLEX[dir:v, justify:s, align:c, gap:12]{#N_cam, #N_lbl_photo}
#N_cam:cam.CameraView[w:340, h:300, facing:#S_facing, torch:#S_torch, capture:#S_capture_seq]{}
  @capture->#S_photo = item.path
  @error->TOAST(item.message)
#N_lbl_photo:TXT[size:14, weight:500, color:#E2E8F0]{"{#S_photo}"}
"#;

        let reg = build_registry_with_ext_dir(None, Some(&ext_root)).unwrap();
        let prog = parse_program(src).expect("parse camera + barcode app");
        let report = check_program(&prog, &reg);
        assert!(report.ok, "{}", report.to_json_pretty().unwrap());

        // 3. Generate native Android Gradle project and verify permissions, deps, and Java sources
        let mut opts = android::AndroidBuildOptions::default();
        opts.app_id = "com.aion.scannerdemo".to_string();
        opts.app_name = "AION Scanner Demo".to_string();
        opts.out_dir = out_dir.clone();
        opts.generate_only = true;
        opts.ext_dir = Some(ext_root.clone());

        let build_res = android::build_android_aab(&prog, &opts).unwrap();
        assert!(build_res.ok);

        let manifest_xml = fs::read_to_string(out_dir.join("app/src/main/AndroidManifest.xml")).unwrap();
        assert!(manifest_xml.contains("android.permission.CAMERA"));
        assert!(manifest_xml.contains("android.hardware.camera.any"));

        let gradle_kts = fs::read_to_string(out_dir.join("app/build.gradle.kts")).unwrap();
        assert!(gradle_kts.contains("androidx.camera:camera-core:1.4.1"));
        assert!(gradle_kts.contains("com.google.mlkit:barcode-scanning:17.3.0"));

        assert!(out_dir.join("app/src/main/java/dev/aion/ext/AionExtHost.java").is_file());
        assert!(out_dir.join("app/src/main/java/dev/aion/ext/camera/AionCameraView.java").is_file());
        assert!(out_dir.join("app/src/main/java/dev/aion/ext/barcode/AionBarcodeScannerView.java").is_file());

        let bundle_json: Value = serde_json::from_str(
            &fs::read_to_string(out_dir.join("app/src/main/assets/aion_bundle.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            bundle_json["extWidgets"]["cam.CameraView"],
            "dev.aion.ext.camera.AionCameraView"
        );
        assert_eq!(
            bundle_json["extWidgets"]["bc.BarcodeScanner"],
            "dev.aion.ext.barcode.AionBarcodeScannerView"
        );

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn windows_generate_only_scaffolds_valid_webview2_project() {
        let src = r#"
#S_count:i32 = 0
#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:v, justify:c, align:c, gap:12]{#N_title, #N_btn}
#N_title:TXT[size:20, weight:700, color:#0F172A]{"Windows App: {#S_count}"}
#N_btn:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->#S_count=#S_count+1
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Sumar +1"}
"#;
        let prog = parse_program(src).unwrap();
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "unexpected diagnostics: {:?}", rep.diagnostics);

        let out_dir = std::env::temp_dir().join(format!(
            "aion_win_gen_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out_dir);

        let opts = crate::windows::WindowsBuildOptions {
            app_name: "Demo Win".to_string(),
            version_name: "1.2.3".to_string(),
            build_number: 7,
            width: 1024,
            height: 700,
            out_dir: out_dir.clone(),
            generate_only: true,
            ..Default::default()
        };
        let res = crate::windows::build_windows_exe(&prog, &opts).unwrap();
        assert!(res.ok);
        assert!(res.generate_only);
        assert!(out_dir.join("Cargo.toml").is_file());
        assert!(out_dir.join("src/main.rs").is_file());
        assert!(out_dir.join("assets/index.html").is_file());
        assert!(out_dir.join("assets/aion_bundle.json").is_file());

        let cargo_toml = fs::read_to_string(out_dir.join("Cargo.toml")).unwrap();
        assert!(cargo_toml.contains("name = \"demo_win\""));
        assert!(cargo_toml.contains("version = \"1.2.3\""));
        assert!(cargo_toml.contains("wry = \"0.47\""));

        let main_rs = fs::read_to_string(out_dir.join("src/main.rs")).unwrap();
        assert!(main_rs.contains("windows_subsystem = \"windows\""));
        assert!(main_rs.contains("with_title(\"Demo Win\")"));
        assert!(main_rs.contains("http://aion.localhost/index.html"));

        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn p0_scrollable_flex_allows_tall_nested_cards_and_remote_srv_checks() {
        let src = r#"
#SRV_api:REMOTE[url:"https://api.example.com", auth:#S_token]
#M_Dash:Dash{total:i32}
#API_dash:#SRV_api.GET["/v1/dashboard"] OUT{#M_Dash}

#S_token:str = "secret"
#S_total:i32 = 0

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#0F172A]{#N_scroll}
#N_scroll:FLEX[dir:v, justify:s, align:st, gap:16, scroll:true]{#N_c1, #N_c2, #N_c3, #N_c4}
#N_c1:FLEX[dir:v, justify:c, align:c, gap:8, pad:16, bg:#1E293B, r:12, border:#334155, h:300]{#N_t1}
#N_c2:FLEX[dir:v, justify:c, align:c, gap:8, pad:16, bg:#1E293B, r:12, border:#334155, h:300]{#N_t2}
#N_c3:FLEX[dir:v, justify:c, align:c, gap:8, pad:16, bg:#1E293B, r:12, border:#334155, h:300]{#N_t3}
#N_c4:FLEX[dir:v, justify:c, align:c, gap:8, pad:16, bg:#1E293B, r:12, border:#334155, h:300]{#N_btn}
#N_t1:TXT[size:16, weight:600, color:#FFFFFF]{"Card 1 ↓ ↑ — áéíóú"}
#N_t2:TXT[size:16, weight:600, color:#FFFFFF]{"Card 2"}
#N_t3:TXT[size:16, weight:600, color:#FFFFFF]{"Total: {#S_total}"}
#N_btn:BTN[w:180, h:44, r:8, bg:#2563EB, border:#60A5FA]{#N_blbl} @tap->CALL(#API_dash, {})=>#S_total=res.total @err->TOAST("Error")
#N_blbl:TXT[size:14, weight:600, color:#FFFFFF]{"Cargar"}
"#;
        let prog = parse_program(src).unwrap();
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok,
            "expected zero errors for scrollable FLEX + REMOTE #SRV, got: {:?}",
            rep.diagnostics
        );

        let out_dir = std::env::temp_dir().join(format!(
            "aion_p0_web_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out_dir);
        let res = crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: out_dir.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(res.ok);
        let html = fs::read_to_string(out_dir.join("index.html")).unwrap();
        assert!(html.contains("function getUiArg("));
        assert!(html.contains("function hasUiFlag("));
        assert!(html.contains("applyBorderStyle("));
        assert!(html.contains("REMOTE"));
        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn p0_remote_srv_rejects_missing_url_or_unknown_auth_signal() {
        let src = r#"
#SRV_api:REMOTE[auth:#S_missing]
#N0:ROOT[0,0,100%,100%,#FFFFFF]{#N1}
#N1:TXT[16,400,#000000]{"Hi"}
"#;
        let prog = parse_program(src).unwrap();
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(!rep.ok);
        let codes: Vec<&str> = rep.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_MISSING_PROP"), "codes: {codes:?}");
        assert!(codes.contains(&"E_UNKNOWN_NODE"), "codes: {codes:?}");
    }

    #[test]
    fn p1_responsive_flex_wrap_txt_ellipsis_and_cmp_dynamic_colors() {
        let src = r##"
#S_dash:map<str,any> = {}
#S_badge_bg:str = "#16A34A"

#CMP_StatusBadge(label:str, accent:str) {
  #N_box:FLEX[dir:v, justify:c, align:c, gap:4, pad:12, bg:{accent}, r:10, w_mobile:100%, w_desktop:48%, h:72]{#N_lbl}
  #N_lbl:TXT[size:14, weight:700, color:#FFFFFF, ellipsis:true]{"{label}"}
}

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#0F172A]{#N_main}
#N_main:FLEX[dir:v, justify:s, align:st, gap:12, scroll:true]{#N_grid, #N_desc, #N_metric}
#N_grid:FLEX[dir_mobile:v, dir_desktop:h, justify:sb, align:st, gap:12, wrap:true, h:180]{#N_b1, #N_b2}
#N_b1:CMP_StatusBadge[label:"Completado", accent:#16A34A]
#N_b2:CMP_StatusBadge[label:"Dinámico", accent:#S_badge_bg]
#N_desc:TXT[size:14, weight:400, color:#CBD5E1, wrap:true]{"Texto largo multilínea que debe envolverse limpiamente tanto en mobile como en desktop sin disparar overflow."}
#N_metric:TXT[size:18, weight:700, color:#FFFFFF]{"Módulos: {#S_dash.total_active_modules}"}
"##;
        let prog = parse_program(src).unwrap();
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok,
            "expected zero P1 diagnostics, got: {:?}",
            rep.diagnostics
        );

        let out_dir = std::env::temp_dir().join(format!(
            "aion_p1_web_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out_dir);
        let res = crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: out_dir.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(res.ok);
        let html = fs::read_to_string(out_dir.join("index.html")).unwrap();
        assert!(html.contains("function resolveColor("));
        assert!(html.contains("function applyTxtStyle("));
        assert!(html.contains("width: 100vw; height: 100vh;"));
        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn p2_ternary_visible_inp_sel_dark_props_hover_clipboard_and_fmt_date() {
        let src = r##"
#S_has_err:bool = true
#S_pass:str = ""
#S_notes:str = ""
#S_env:str = "prod"
#S_iso:str = "2026-12-04T15:30:00Z"
#S_cmds:list<map<str,any>> = []
#S_hover_x:i32 = 0

#C_badge_color:str = #S_has_err ? "#EF4444" : "#22C55E"
#C_fmt_dt:str = FMT_DATE(#S_iso, "DD/MM/YYYY HH:mm")

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#0F172A]{#N_col}
#N_col:FLEX[dir:v, justify:s, align:st, gap:12, scroll:true]{#N_err_box, #N_pass, #N_notes, #N_env, #N_chart, #N_copy}
#N_err_box:FLEX[dir:h, justify:c, align:c, gap:8, pad:10, bg:#C_badge_color, r:8, h:44, visible:#S_has_err]{#N_err_txt}
#N_err_txt:TXT[size:14, weight:600, color:#FFFFFF]{"Fecha: {#C_fmt_dt}"}
#N_pass:INP[w:100%, h:44, r:8, bg:#1E293B, color:#F8FAFC, placeholder_color:#94A3B8, border:#334155, type:password, bind:#S_pass]{"Contraseña"}
#N_notes:INP[w:100%, h:90, r:8, bg:#1E293B, color:#F8FAFC, border:#334155, multiline:true, bind:#S_notes]{"Respuesta soporte..."}
#N_env:SEL[w:100%, h:44, r:8, bg:#1E293B, color:#F8FAFC, border:#334155, bind:#S_env]{"prod|Producción", "dev|Desarrollo"}
#N_chart:CANVAS[w:320, h:160, bg:#1E293B, bind:#S_cmds] @hover->#S_hover_x=item.x
#N_copy:BTN[w:180, h:44, r:8, bg:#2563EB]{#N_copy_lbl} @tap->CLIPBOARD(#C_fmt_dt) @tap->TOAST("Copiado")
#N_copy_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Copiar fecha"}
"##;
        let prog = parse_program(src).unwrap();
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok,
            "expected zero P2 diagnostics, got: {:?}",
            rep.diagnostics
        );

        let store = aion_runtime_ui::SignalStore::from_program(&prog);
        assert_eq!(
            store.get(&aion_ast::NodeId::new("#C_badge_color")),
            Some(&aion_runtime_ui::SignalValue::Str("#EF4444".to_string()))
        );
        assert_eq!(
            store.get(&aion_ast::NodeId::new("#C_fmt_dt")),
            Some(&aion_runtime_ui::SignalValue::Str("04/12/2026 15:30".to_string()))
        );

        let out_dir = std::env::temp_dir().join(format!(
            "aion_p2_web_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out_dir);
        let res = crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: out_dir.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(res.ok);
        let html = fs::read_to_string(out_dir.join("index.html")).unwrap();
        assert!(html.contains("function aionFmtDate("));
        assert!(html.contains("function aionClipboard("));
        assert!(html.contains("k === 'ternary'"));
        assert!(html.contains("firePt('hover', ev)"));
        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn std_ui_stdlib_full_catalog_check_layout_and_sim() {
        let src = r#"
#USE "aion/ui"

#S_name:str = ""
#S_country:str = "MX"
#S_notif:bool = false
#S_taps:i32 = 0
#S_dialog_open:bool = false

#N_root:ROOT[pad:0, w:100%, h:100%, bg:#F8FAFC]{#N_shell}
#N_shell:FLEX[dir:v, justify:s, align:st, gap:12, scroll:true]{#N_bar, #N_body, #N_dlg}

#N_bar:UiAppBar[title:"UI Kit Demo"]{#N_badge}
#N_badge:UiBadge[label:"v1"]

#N_body:FLEX[dir:v, justify:s, align:st, gap:12, pad:16, scroll:true]{#N_stats, #N_sp, #N_form, #N_chips, #N_actions, #N_tile}
#N_sp:UiSpacer[h:8]

#N_stats:FLEX[dir:h, justify:s, align:c, gap:12, h:88, wrap:true]{#N_stat1}
#N_stat1:UiStatCard[label:"Taps", value:"{#S_taps}"]

#N_form:UiCard[title:"Preferencias", h:290]{#N_tf, #N_dd, #N_sw}
#N_tf:UiTextField[label:"Nombre", placeholder:"Tu nombre", bind:#S_name] @change->#S_taps=#S_taps+1
#N_dd:UiDropdown[label:"País", bind:#S_country]{"MX|México", "CO|Colombia", "ES|España"} @change->#S_taps=#S_taps+1
#N_sw:UiSwitchTile[title:"Notificaciones", subtitle:"Alertas push", bind:#S_notif] @change->#S_taps=#S_taps+1

#N_chips:FLEX[dir:h, justify:s, align:c, gap:8, h:40, wrap:true]{#N_ch1, #N_ch2}
#N_ch1:UiChip[label:"Filtro"] @tap->#S_taps=#S_taps+1
#N_ch2:UiIconChip[icon:"star", label:"Pro"] @tap->#S_taps=#S_taps+1

#N_actions:FLEX[dir:h, justify:s, align:c, gap:8, h:280, wrap:true]{#N_b1, #N_b2, #N_b3, #N_b4, #N_fab}
#N_b1:UiBtn[label:"Guardar"] @tap->#S_taps=#S_taps+1
#N_b2:UiBtnTonal[label:"Secundario"] @tap->#S_taps=#S_taps+1
#N_b3:UiBtnOutlined[label:"Abrir diálogo"] @tap->#S_dialog_open=true
#N_b4:UiIconBtn[icon:"check", label:"Confirmar"] @tap->#S_taps=#S_taps+1
#N_fab:UiFab[] @tap->#S_taps=#S_taps+1

#N_tile:UiListTile[title:"Cuenta", subtitle:"Configuración general"] @tap->#S_taps=#S_taps+1

#N_dlg:UiDialog[open:#S_dialog_open, title:"Confirmación"]{#N_dlg_close}
#N_dlg_close:UiBtn[label:"Cerrar"] @tap->#S_dialog_open=false
"#;

        // 1. Raw parse + format preserves `#USE "aion/ui"` without inlining
        let raw_prog = parse_program(src).expect("raw parse");
        let formatted = aion_ast::format_program(&raw_prog);
        assert!(formatted.contains("#USE \"aion/ui\""));

        // 2. Full stdlib resolution + static check (types + Taffy mobile/desktop layout)
        let prog = parse_program_with_stdlib(src).expect("resolve aion/ui");
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok,
            "expected zero diagnostics for full aion/ui app, got: {:?}",
            rep.diagnostics
        );

        // 3. Headless simulation verifies @tap and @change forwarding through #CMP wrappers
        let sim_args = json!({
            "steps": [
                { "tap": "#N_b1" },
                { "tap": "#N_ch1" },
                { "tap": "#N_fab" },
                { "tap": "#N_b3" },
                { "change": "#N_N_dd__N_sel", "value": "CO" },
                { "change": "#N_N_sw__N_sw", "value": true },
                { "change": "#N_N_tf__N_inp", "value": "Ada" }
            ],
            "assert": {
                "#S_taps": 6,
                "#S_dialog_open": true,
                "#S_country": "CO",
                "#S_notif": true,
                "#S_name": "Ada"
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim failed: {sim_res}");
        assert_eq!(sim_res["ok"], json!(true), "sim result: {sim_res}");
    }

    #[test]
    fn std_fns_sum_where_count_where_clamp_map_get_shadow_and_mcp_sim_schema() {
        let src = r#"
#M_Mov:Mov{id:str, cat:str, monto:f64}
#S_movs:list<#M_Mov> = []
#S_moneda:str = "EUR"
#S_fijos_on:bool = true
#S_fijos:f64 = 120.0

#C_comida:f64 = SUM_WHERE(#S_movs, "monto", "cat", "Comida")
#C_comida_n:i32 = COUNT_WHERE(#S_movs, "cat", "Comida")
#C_simbolo:str = MAP_GET({MXN:"$", EUR:"€", USD:"$"}, #S_moneda, "$")
#C_fijos_ef:f64 = #S_fijos_on ? #S_fijos : 0.0
#C_pct:f64 = CLAMP(MAX(#C_comida, 0.0) / 100.0 * 100.0, 0.0, 100.0)
#C_tope:f64 = MIN(#C_comida, 50.0)

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_card}
#N_card:FLEX[dir:v, justify:s, align:st, gap:10, pad:16, bg:#FFFFFF, r:12, border:#E2E8F0, shadow:md]{#N_txt, #N_add}
#N_txt:TXT[size:16, weight:700, color:#0F172A]{"{#C_simbolo}{#C_comida} ({#C_comida_n})"}
#N_add:BTN[w:180, h:44, r:10, bg:#2563EB, shadow:sm]{#N_add_lbl} @tap->PUSH(#S_movs, {id:"1", cat:"Comida", monto:40.0}) @tap->PUSH(#S_movs, {id:"2", cat:"Ocio", monto:25.0}) @tap->PUSH(#S_movs, {id:"3", cat:"Comida", monto:35.0})
#N_add_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Agregar"}
"#;
        let prog = parse_program(src).expect("parse");
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "expected 0 diagnostics, got: {:?}", rep.diagnostics);

        let sim_args = json!({
            "steps": [
                { "tap": "#N_add" }
            ],
            "assert": {
                "#C_comida": 75.0,
                "#C_comida_n": 2,
                "#C_simbolo": "€",
                "#C_fijos_ef": 120.0,
                "#C_pct": 75.0,
                "#C_tope": 50.0
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim failed: {sim_res}");
        assert_eq!(sim_res["ok"], json!(true));

        // Verify invalid shadow value is rejected statically
        let bad_shadow = r#"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_card}
#N_card:FLEX[dir:v, justify:s, align:st, gap:8, shadow:huge]{}
"#;
        let bad_prog = parse_program(bad_shadow).unwrap();
        let bad_rep = check_program(&bad_prog, &reg);
        assert!(!bad_rep.ok);
        assert!(bad_rep.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH"));

        // Verify MCP `aion_sim` schema declares `steps.items`
        let tools_req = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{}}\n";
        let mut out_buf = Vec::new();
        crate::mcp::serve_mcp_stdio(std::io::Cursor::new(tools_req.as_bytes()), &mut out_buf, &reg)
            .unwrap();
        let tools_resp = String::from_utf8(out_buf).unwrap();
        let tools_val: Value = serde_json::from_str(tools_resp.trim()).unwrap();
        let sim_tool = tools_val["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "aion_sim")
            .unwrap();
        assert_eq!(
            sim_tool["inputSchema"]["properties"]["steps"]["items"]["type"],
            json!("object")
        );

        // Verify Web bundle expands #CMP / #USE "aion/ui", initializes #C_* in signals,
        // and emits recomputeComputedSignals + block/RUN action support in index.html
        let ui_src = r#"
#USE "aion/ui"
#S_count:i32 = 2
#C_double:i32 = #S_count * 2
#ACT_inc { #S_count = #S_count + 1; TOAST("OK") }
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:v, justify:s, align:st, gap:12]{#N_stat, #N_btn}
#N_stat:UiStatCard[label:"Doble", value:"{#C_double}"]
#N_btn:UiBtn[label:"Sumar"] @tap->RUN(#ACT_inc)
"#;
        let ui_prog = parse_program_with_stdlib(ui_src).unwrap();
        let out_dir = std::env::temp_dir().join(format!(
            "aion_web_cmp_c_act_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out_dir);
        let res = crate::web_build::build_web_bundle(
            &ui_prog,
            &crate::web_build::WebBuildOptions {
                out_dir: out_dir.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(res.ok);
        let bundle_json: Value =
            serde_json::from_str(&fs::read_to_string(out_dir.join("aion_bundle.json")).unwrap())
                .unwrap();
        // #CMP nodes must be expanded (zero raw UiStatCard/UiBtn widgets in bundle)
        let nodes = bundle_json["program"]["nodes"].as_array().unwrap();
        assert!(
            !nodes.iter().any(|n| n["kind"]["node_type"] == "component"),
            "bundle must not contain unexpanded #CMP definitions"
        );
        assert!(
            !nodes.iter().any(|n| n["kind"]["widget"] == "UiStatCard"),
            "bundle must not contain unexpanded UiStatCard instance"
        );
        // Initial #C_double value must be populated in bundle.signals
        assert_eq!(bundle_json["signals"]["#C_double"], json!(4));
        // Generated index.html must support recomputeComputedSignals, block, and RUN
        let html = fs::read_to_string(out_dir.join("index.html")).unwrap();
        assert!(html.contains("function recomputeComputedSignals()"));
        assert!(html.contains("act.action_kind === 'block'"));
        assert!(html.contains("act.name === 'RUN'"));
        assert!(html.contains("cn === 'FILTER_CONTAINS'"));
        assert!(html.contains("cn === 'SORT_BY'"));
        let _ = fs::remove_dir_all(&out_dir);

        // Verify FILTER, FILTER_CONTAINS, SORT_BY, ABS/FLOOR/CEIL, TO_*, and UI text parity (TRIM/LOWER/UPPER/LEN/CONTAINS)
        let util_src = r#"
#M_Item:Item{title:str, cat:str, price:f64}
#S_items:list<#M_Item> = []
#S_query:str = "  café  "
#S_num_str:str = "42.7"
#C_clean_q:str = LOWER(TRIM(#S_query))
#C_upper_q:str = UPPER(TRIM(#S_query))
#C_has_q:bool = LEN(TRIM(#S_query)) > 0 && CONTAINS(#C_clean_q, "caf")
#C_filtered:list<#M_Item> = FILTER(#S_items, "cat", "Food")
#C_searched:list<#M_Item> = FILTER_CONTAINS(#S_items, "title", #S_query)
#C_sorted:list<#M_Item> = SORT_BY(#C_filtered, "price", "desc")
#C_filtered_n:i32 = COUNT(#C_filtered)
#C_searched_n:i32 = COUNT(#C_searched)
#C_abs:f64 = ABS(-15.5)
#C_floor:f64 = FLOOR(42.7)
#C_ceil:f64 = CEIL(42.1)
#C_int:i32 = TO_INT(#S_num_str)
#C_flt:f64 = TO_FLOAT(#S_num_str)
#C_str:str = TO_STR(#C_int)

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:v, justify:s, align:st, gap:8]{#N_lbl, #N_add}
#N_lbl:TXT[size:14, weight:600, color:#0F172A]{"{#C_upper_q} {#C_str}"}
#N_add:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_add_t} @tap->PUSH(#S_items, {title:"Café Latte", cat:"Food", price:4.5}) @tap->PUSH(#S_items, {title:"Libro", cat:"Books", price:20.0}) @tap->PUSH(#S_items, {title:"Té Verde", cat:"Food", price:9.0})
#N_add_t:TXT[size:14, weight:600, color:#FFFFFF]{"Cargar"}
"#;
        let util_prog = parse_program(util_src).expect("parse util_src");
        let util_rep = check_program(&util_prog, &reg);
        assert!(util_rep.ok, "expected 0 diagnostics, got: {:?}", util_rep.diagnostics);
        let util_sim = json!({
            "steps": [{ "tap": "#N_add" }],
            "assert": {
                "#C_clean_q": "café",
                "#C_upper_q": "CAFÉ",
                "#C_has_q": true,
                "#C_filtered_n": 2,
                "#C_searched_n": 1,
                "#C_abs": 15.5,
                "#C_floor": 42.0,
                "#C_ceil": 43.0,
                "#C_int": 42,
                "#C_flt": 42.7,
                "#C_str": "42"
            }
        });
        let (u_res, u_err) = crate::sim::run_sim(&util_prog, &util_sim).expect("sim ok");
        assert!(!u_err, "util sim failed: {u_res}");
        assert_eq!(u_res["ok"], json!(true));
        // Verify SORT_BY desc put 9.0 before 4.5
        let sorted_arr = u_res["signals"]["#C_sorted"].as_array().unwrap();
        assert_eq!(sorted_arr[0]["price"], json!(9.0));
        assert_eq!(sorted_arr[1]["price"], json!(4.5));
    }

    #[test]
    fn client_sqlite_works_in_checker_sim_android_and_ios() {
        let src = r#"
#EXT:db = "aion/sqlite@1.0"
#USE "aion/ui"

#M_Mov:Mov{id:i32, cat:str, monto:f64}
#S_movs:list<#M_Mov> = []
#S_cat:str = "Comida"
#S_monto:f64 = 45.5
#C_total:f64 = SUM(#S_movs, "monto")
#C_count:i32 = COUNT(#S_movs)

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col} @init->{ db.open("budget.db"); db.exec("CREATE TABLE IF NOT EXISTS movs (id INTEGER PRIMARY KEY AUTOINCREMENT, cat TEXT, monto REAL)", []); #S_movs = db.query("SELECT id, cat, monto FROM movs ORDER BY id DESC", []) }
#N_col:FLEX[dir:v, justify:s, align:st, gap:12]{#N_lbl, #N_add, #N_del}
#N_lbl:TXT[size:16, weight:700, color:#0F172A]{"Total: {#C_total} ({#C_count})"}
#N_add:UiBtn[label:"Guardar"] @tap->{ db.exec("INSERT INTO movs (cat, monto) VALUES (?, ?)", [#S_cat, #S_monto]); #S_movs = db.query("SELECT id, cat, monto FROM movs ORDER BY id DESC", []) }
#N_del:UiBtnOutlined[label:"Limpiar"] @tap->{ db.exec("DELETE FROM movs WHERE cat = ?", ["Comida"]); #S_movs = db.query("SELECT id, cat, monto FROM movs ORDER BY id DESC", []) }
"#;
        let prog = parse_program_with_stdlib(src).expect("parse client sqlite app");
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "expected 0 diagnostics, got: {:?}", rep.diagnostics);

        // 1. Live in-memory SQLite execution inside aion_sim
        let sim_args = json!({
            "steps": [
                { "event": "init" },
                { "tap": "#N_add" },
                { "set": "#S_monto", "value": 54.5 },
                { "tap": "#N_add" }
            ],
            "assert": {
                "#C_count": 2,
                "#C_total": 100.0
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim failed: {sim_res}");
        assert_eq!(sim_res["ok"], json!(true));

        // 2. Verify DELETE also updates queried rows
        let sim_del = json!({
            "steps": [
                { "event": "init" },
                { "tap": "#N_add" },
                { "tap": "#N_del" }
            ],
            "assert": {
                "#C_count": 0,
                "#C_total": 0.0
            }
        });
        let (del_res, del_err) = crate::sim::run_sim(&prog, &sim_del).expect("sim del ok");
        assert!(!del_err, "sim del failed: {del_res}");
        assert_eq!(del_res["ok"], json!(true));

        // 3. Verify Android native SQLiteDatabase runtime generation
        let android_dir = std::env::temp_dir().join(format!(
            "aion_android_sqlite_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&android_dir);
        let a_res = crate::android::build_android_aab(
            &prog,
            &crate::android::AndroidBuildOptions {
                out_dir: android_dir.clone(),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(a_res.ok);
        let main_java = fs::read_to_string(
            android_dir.join("app/src/main/java/com/aion/app/MainActivity.java"),
        )
        .unwrap();
        assert!(main_java.contains("import android.database.sqlite.SQLiteDatabase;"));
        assert!(main_java.contains("private Object invokeSqlite("));
        let _ = fs::remove_dir_all(&android_dir);

        // 4. Verify iOS native SQLite3 SwiftUI runtime generation
        let ios_dir = std::env::temp_dir().join(format!(
            "aion_ios_sqlite_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&ios_dir);
        let i_res = crate::ios::build_ios_app(
            &prog,
            &crate::ios::IosBuildOptions {
                out_dir: ios_dir.clone(),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(i_res.ok);
        let swift_app =
            fs::read_to_string(ios_dir.join("AionApp/AionApp.swift")).unwrap();
        assert!(swift_app.contains("import SQLite3"));
        assert!(swift_app.contains("private func invokeSqlite("));
        let _ = fs::remove_dir_all(&ios_dir);
    }

    #[test]
    fn android_and_ios_parity_with_web_and_aion_ui_stdlib() {
        let src = r##"
#USE "aion/ui"
#M_Gasto:Gasto{id:str, cat:str, monto:f64}

#S_presupuesto:f64 = 1000.0
#S_moneda:str = "MXN"
#S_bloqueado:bool = false
#S_modal_open:bool = false
#S_gastos:list<#M_Gasto> = [{id:"g1", cat:"comida", monto:250.0}]

#C_gastado:f64 = SUM(#S_gastos, "monto")
#C_disponible:f64 = #S_presupuesto - #C_gastado
#C_simbolo:str = #S_moneda == "MXN" ? "$" : "US$"
#C_alerta:bool = !#S_bloqueado && #C_disponible < 300.0
#C_status_color:str = #C_alerta ? "#DC2626" : "#16A34A"

#ACT_reset {
  #S_gastos = [];
  #S_modal_open = false;
  #S_bloqueado = false
}

#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:#F8FAFC]{#N_shell}
#N_shell:FLEX[dir:col, justify:start, align:stretch, gap:12, scroll:true]{#N_bar, #N_body, #N_dlg}
#N_bar:UiAppBar[title:"Finanzas {#C_simbolo}"]{#N_badge}
#N_badge:UiBadge[label:"Activo", bg:#C_status_color, color:#FFFFFF]
#N_body:FLEX[dir:col, justify:start, align:stretch, gap:12, pad:16, scroll:true]{#N_stats, #N_warn_box, #N_card}
#N_stats:FLEX[dir:row, justify:start, align:center, gap:12, h:88, wrap:true]{#N_stat_disp}
#N_stat_disp:UiStatCard[label:"Disponible", value:"{#C_simbolo}{#C_disponible}", accent:#C_status_color]
#N_warn_box:FLEX[dir:row, justify:center, align:center, gap:8, pad:10, bg:#FEE2E2, border:#C_status_color, r:10, h:44, visible:#C_alerta]{#N_warn_txt}
#N_warn_txt:TXT[size:13, weight:600, color:#C_status_color]{"Saldo bajo"}
#N_card:UiCard[title:"Acciones", h:220]{#N_btn_add, #N_btn_reset}
#N_btn_add:UiBtn[label:"Gastar 600", bg:#C_status_color] @tap if !#S_bloqueado -> { PUSH(#S_gastos, {id:"g2", cat:"comida", monto:600.0}); #S_modal_open = true }
#N_btn_reset:UiBtnOutlined[label:"Reiniciar"] @tap -> RUN(#ACT_reset)
#N_dlg:UiDialog[open:#S_modal_open, title:"Confirmado"]{#N_dlg_ok}
#N_dlg_ok:UiBtn[label:"Cerrar"] @tap -> #S_modal_open = false
"##;
        let prog = parse_program_with_stdlib(src).expect("parse aion/ui parity app");
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "check failed: {}", rep.to_json_pretty().unwrap());
        assert_eq!(rep.warning_count, 0, "expected 0 warnings: {}", rep.to_json_pretty().unwrap());

        // Verify headless simulation of all 6 features
        let sim_args = json!({
            "steps": [
                { "tap": "#N_btn_add" }
            ],
            "assert": {
                "#C_gastado": 850.0,
                "#C_disponible": 150.0,
                "#C_alerta": true,
                "#C_status_color": "#DC2626",
                "#S_modal_open": true
            }
        });
        let (sim_res, sim_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim add");
        assert!(!sim_err, "sim add failed: {sim_res}");

        let sim_reset = json!({
            "steps": [
                { "tap": "#N_btn_add" },
                { "tap": "#N_btn_reset" }
            ],
            "assert": {
                "#C_gastado": 0.0,
                "#C_disponible": 1000.0,
                "#C_alerta": false,
                "#C_status_color": "#16A34A",
                "#S_modal_open": false
            }
        });
        let (rst_res, rst_err) = crate::sim::run_sim(&prog, &sim_reset).expect("sim reset");
        assert!(!rst_err, "sim reset failed: {rst_res}");

        // Generate Android project and verify all 6 parity mechanisms in bundle + MainActivity.java
        let android_dir = std::env::temp_dir().join(format!(
            "aion_android_parity_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&android_dir);
        let a_res = crate::android::build_android_aab(
            &prog,
            &crate::android::AndroidBuildOptions {
                out_dir: android_dir.clone(),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(a_res.ok);
        let a_bundle: Value = serde_json::from_str(
            &fs::read_to_string(&a_res.bundle_json_path).unwrap(),
        )
        .unwrap();
        assert_eq!(a_bundle["signals"]["#C_disponible"], json!(750.0));
        assert_eq!(a_bundle["signals"]["#C_status_color"], json!("#16A34A"));
        let main_java = fs::read_to_string(
            android_dir.join("app/src/main/java/com/aion/app/MainActivity.java"),
        )
        .unwrap();
        for needle in [
            "private void recomputeComputedSignals()",
            "private void expandActionList(",
            "private void runActionChain(",
            "if (\"ternary\".equals(k))",
            "if (\"not\".equals(k))",
            "private boolean isSingleNodeVisibleProp(",
            "private String resolveColor(",
            "private static JSONObject getUiArgObj(",
            "private float effectiveElevationDp(",
        ] {
            assert!(main_java.contains(needle), "MainActivity.java missing `{needle}`");
        }
        let _ = fs::remove_dir_all(&android_dir);

        // Generate iOS project and verify all 6 parity mechanisms in bundle + AionApp.swift
        let ios_dir = std::env::temp_dir().join(format!(
            "aion_ios_parity_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&ios_dir);
        let i_res = crate::ios::build_ios_app(
            &prog,
            &crate::ios::IosBuildOptions {
                out_dir: ios_dir.clone(),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(i_res.ok);
        let i_bundle: Value = serde_json::from_str(
            &fs::read_to_string(&i_res.bundle_json_path).unwrap(),
        )
        .unwrap();
        assert_eq!(i_bundle["signals"]["#C_disponible"], json!(750.0));
        assert_eq!(i_bundle["signals"]["#C_status_color"], json!("#16A34A"));
        let swift_app = fs::read_to_string(ios_dir.join("AionApp/AionApp.swift")).unwrap();
        for needle in [
            "func recomputeComputedSignals()",
            "private func expandActionList(",
            "private func runActionChain(",
            "case \"ternary\":",
            "case \"not\":",
            "func isSingleNodeVisibleProp(",
            "func resolveColor(",
            "func uiArgObj(",
            "case \"FLEX\":",
            "func aionShadow(",
        ] {
            assert!(swift_app.contains(needle), "AionApp.swift missing `{needle}`");
        }
        let _ = fs::remove_dir_all(&ios_dir);
    }

    #[test]
    fn auto_fix_converges_multiple_deterministic_errors_to_clean_program() {
        let reg = ExtRegistry::new();
        let broken = r##"
#CFG:ENV{PORT}
#SRV_api:REMOTE[url:"https://api.example.com"]
#API_ping:#SRV_api.GET["/ping"] OUT{ok:bool}
#FN_count() -> i32 {
  let n = 1
  n = n + 1
  let s = CFG.API_SECRET
  n -> RET
}
#S_ok:bool = false
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_card}
#N_card:FLEX[dir:col, background:#FFFFFF, gap:12, pad:12, r:10]{#N_ico, #N_btn}
#N_ico:ICON[size:24, color:#0F172A]{"serach"}
#N_btn:BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->CALL(#API_ping, {})=>#S_ok=res.ok
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Ping"}
"##;
        let res = crate::mcp::auto_fix_source(broken, None, &reg);
        assert!(
            res.applied_fixes >= 5,
            "expected at least 5 deterministic fixes, got: {}",
            res.applied_fixes
        );
        assert!(
            res.report.ok && res.report.error_count == 0,
            "expected auto_fix to converge to 0 errors, got: {:?}",
            res.report.diagnostics
        );
        let fixed = res.formatted_source.expect("formatted_source");
        assert!(fixed.contains("API_SECRET"), "got:\n{fixed}");
        assert!(fixed.contains("let mut n"), "got:\n{fixed}");
        assert!(fixed.contains("bg:#FFFFFF"), "got:\n{fixed}");
        assert!(fixed.contains("\"search\""), "got:\n{fixed}");
        assert!(fixed.contains("@err->TOAST"), "got:\n{fixed}");
    }

    #[test]
    fn docs_and_spec_stay_in_sync_with_compiler() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert!(root.join("schema.json").exists(), "schema.json must exist at repo root");
        assert!(!root.join("scehma.json").exists(), "obsolete typo scehma.json must not exist");
        assert!(!root.join("arquitecture.md").exists(), "obsolete draft arquitecture.md must not exist");

        let arch = fs::read_to_string(root.join("ARCHITECTURE.md")).expect("read ARCHITECTURE.md");
        let skill = fs::read_to_string(root.join(".agents/skills/aion-language/SKILL.md"))
            .expect("read SKILL.md");

        // All 16 frozen base primitives must be documented in both ARCHITECTURE.md and SKILL.md
        for w in aion_ast::spec::BASE_UI_WIDGETS {
            assert!(
                arch.contains(w.name),
                "ARCHITECTURE.md missing base primitive `{}`",
                w.name
            );
            assert!(
                skill.contains(w.name),
                "SKILL.md missing base primitive `{}`",
                w.name
            );
        }

        // All registered MCP tools must be documented in SKILL.md
        let reg = ExtRegistry::new();
        let tools_req = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{}}\n";
        let mut out_buf = Vec::new();
        crate::mcp::serve_mcp_stdio(
            std::io::Cursor::new(tools_req.as_bytes()),
            &mut out_buf,
            &reg,
        )
        .expect("tools/list response");
        let list_resp: Value =
            serde_json::from_str(String::from_utf8(out_buf).unwrap().trim()).unwrap();
        let tools = list_resp["result"]["tools"]
            .as_array()
            .expect("tools array");
        for t in tools {
            let name = t["name"].as_str().expect("tool name");
            assert!(
                skill.contains(name),
                "SKILL.md missing registered MCP tool `{name}`"
            );
        }

        // Regression guards against previously fixed doc drift
        assert!(
            !arch.contains("persistencia local automática"),
            "ARCHITECTURE.md must document opt-in @persist, not automatic persistence"
        );
        assert!(
            skill.contains("13-scenario") && !skill.contains("12-scenario"),
            "SKILL.md must reflect the 13 conformance scenarios"
        );
        assert!(
            skill.contains("UPDATE_WHERE") && skill.contains("REMOVE_WHERE"),
            "SKILL.md must document UPDATE_WHERE and REMOVE_WHERE"
        );
    }
}
=======
pub mod android;
pub mod android_dev;
pub mod conformance;
pub mod ext_pkg;
pub mod ios;
pub mod mcp;
pub mod native_args;
pub mod query;
pub mod sim;
pub mod web;
pub mod web_build;
pub mod windows;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aion_ast::{DiagnosticReport, Program};
use aion_checker::check_program;
use aion_ext::{manifest_to_wit, ExtRegistry, WasmExtPlugin};
use aion_ext_crypto::CryptoPlugin;
use aion_ext_fs::FsPlugin;
use aion_ext_http::HttpPlugin;
use aion_ext_sqlite::SqlitePlugin;
use aion_parser::{parse_program, parse_program_with_stdlib, parse_to_json_report};
use serde_json::{json, Value};

use crate::mcp::parse_patch_ops_value;

/// User-global external WASM plugin directory (`~/.aion/ext`).
pub fn global_ext_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|h| PathBuf::from(h).join(".aion").join("ext"))
}

/// Project-local external WASM plugin directory (`./.aion/ext`).
pub fn local_ext_dir() -> PathBuf {
    PathBuf::from(".aion").join("ext")
}

/// Builds an [`ExtRegistry`] preloaded with built-in plugins, any `.json` ABI manifests in
/// `manifests_dir`, and dynamically discovered external `.wasm` plugins from `~/.aion/ext` and
/// `./.aion/ext`.
pub fn build_registry(manifests_dir: Option<&Path>) -> Result<ExtRegistry, String> {
    build_registry_with_ext_dir(manifests_dir, None)
}

/// Same as [`build_registry`], plus an optional extra directory `ext_dir` containing WASM plugins.
pub fn build_registry_with_ext_dir(
    manifests_dir: Option<&Path>,
    ext_dir: Option<&Path>,
) -> Result<ExtRegistry, String> {
    let mut reg = ExtRegistry::new();
    // Core SDK built-ins: the 4 local OS/network/storage primitives (`http`, `fs`, `crypto`, `sqlite`).
    // All other `#EXT` modules (`dotenv`, `mongo`, `firebase-auth`, etc. — or a Turso/libSQL WASM
    // override for `aion/sqlite`) are external WebAssembly plugins installed via
    // `aion ext install github.com/<owner>/<repo>[@tag]`.
    reg.register_plugin(Arc::new(CryptoPlugin::new()))
        .map_err(|e| format!("failed to register crypto plugin: {e}"))?;
    reg.register_plugin(Arc::new(HttpPlugin::new()))
        .map_err(|e| format!("failed to register http plugin: {e}"))?;
    reg.register_plugin(Arc::new(FsPlugin::new()))
        .map_err(|e| format!("failed to register fs plugin: {e}"))?;
    reg.register_plugin(Arc::new(SqlitePlugin::new()))
        .map_err(|e| format!("failed to register sqlite plugin: {e}"))?;

    let fallback_local = Path::new("manifests");
    let fallback_sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../manifests");
    let dirs: Vec<&Path> = match manifests_dir {
        Some(dir) => vec![dir, fallback_sdk.as_path()],
        None => vec![fallback_local, fallback_sdk.as_path()],
    };

    for dir in dirs {
        if dir.is_dir() {
            let entries = fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) == Some("json") {
                    if let Ok(manifest) = aion_ext::ExtManifest::from_file(&p) {
                        if reg.resolve(&manifest.id, &manifest.ver).is_none() {
                            let _ = reg.register_manifest(manifest);
                        }
                    }
                }
            }
        }
    }

    // Auto-discover external WebAssembly plugins (global -> project-local -> explicit --ext-dir).
    if let Some(gdir) = global_ext_dir() {
        let _ = reg.load_wasm_dir(&gdir);
    }
    let ldir = local_ext_dir();
    let _ = reg.load_wasm_dir(&ldir);
    if let Some(extra) = ext_dir {
        reg.load_wasm_dir(extra)?;
    }

    Ok(reg)
}

/// Lists all registered `#EXT` modules (built-in, dynamic `.wasm`, and manifest-only).
pub fn cmd_ext_list(reg: &ExtRegistry) -> Value {
    let modules: Vec<Value> = reg
        .list_modules_detailed()
        .into_iter()
        .map(|(id, ver, backend, caps)| {
            json!({
                "id": id,
                "ver": ver,
                "backend": backend,
                "caps": caps
            })
        })
        .collect();
    json!({
        "ok": true,
        "count": modules.len(),
        "modules": modules
    })
}

/// Validates and installs an external `#EXT` plugin directory (WASM `manifest.json` + `plugin.wasm`
/// or native Android `manifest.json` + `android.sources`) into `<target_root>/<org>/<pkg>/<ver>/`.
pub fn cmd_ext_install(source_dir: &Path, target_root: &Path) -> Result<Value, String> {
    let manifest_src = source_dir.join("manifest.json");
    let wasm_src = source_dir.join("plugin.wasm");
    if !manifest_src.is_file() {
        return Err(format!("missing manifest.json in {}", source_dir.display()));
    }

    let manifest = aion_ext::ExtManifest::from_file(&manifest_src)
        .map_err(|e| format!("invalid manifest.json in {}: {e}", source_dir.display()))?;

    let has_wasm = wasm_src.is_file();
    let has_android = manifest
        .android
        .as_ref()
        .map(|a| !a.sources.is_empty())
        .unwrap_or(false);

    if !has_wasm && !has_android {
        return Err(format!(
            "missing plugin.wasm (and no android.sources declared in manifest.json) in {}",
            source_dir.display()
        ));
    }

    if has_wasm {
        // Validate manifest + compile WASM module + check ABI v1 exports before installing.
        let _ = WasmExtPlugin::from_files(&manifest_src, &wasm_src)?;
    }

    if let Some(android) = &manifest.android {
        for rel in &android.sources {
            let src_file = source_dir.join(rel);
            if !src_file.is_file() {
                return Err(format!(
                    "missing declared android source `{rel}` in {}",
                    source_dir.display()
                ));
            }
        }
    }

    let (org, pkg) = manifest
        .id
        .split_once('/')
        .ok_or_else(|| format!("invalid module id `{}`", manifest.id))?;

    let dest_dir = target_root.join(org).join(pkg).join(&manifest.ver);
    fs::create_dir_all(&dest_dir)
        .map_err(|e| format!("failed to create {}: {e}", dest_dir.display()))?;
    fs::copy(&manifest_src, dest_dir.join("manifest.json"))
        .map_err(|e| format!("failed to copy manifest.json: {e}"))?;

    if has_wasm {
        fs::copy(&wasm_src, dest_dir.join("plugin.wasm"))
            .map_err(|e| format!("failed to copy plugin.wasm: {e}"))?;
    }

    let mut copied_android_sources = Vec::new();
    if let Some(android) = &manifest.android {
        for rel in &android.sources {
            let src_file = source_dir.join(rel);
            let dst_file = dest_dir.join(rel);
            if let Some(parent) = dst_file.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
            }
            fs::copy(&src_file, &dst_file)
                .map_err(|e| format!("failed to copy {rel}: {e}"))?;
            copied_android_sources.push(rel.clone());
        }
    }

    let backend = if has_wasm && has_android {
        "wasm+native-platform"
    } else if has_wasm {
        "wasm"
    } else {
        "native-platform"
    };

    Ok(json!({
        "ok": true,
        "id": manifest.id,
        "ver": manifest.ver,
        "backend": backend,
        "caps": manifest.caps,
        "android_sources": copied_android_sources,
        "installed_path": dest_dir.display().to_string()
    }))
}

/// Removes an installed external WASM `#EXT` plugin (`org/pkg`) from `target_root`.
pub fn cmd_ext_remove(module_id: &str, target_root: &Path) -> Result<Value, String> {
    let Some((org, pkg)) = module_id.split_once('/') else {
        return Err(format!(
            "invalid module id `{module_id}`: expected `org/pkg`"
        ));
    };
    if org.is_empty()
        || pkg.is_empty()
        || org.contains("..")
        || pkg.contains("..")
        || pkg.contains('/')
        || pkg.contains('\\')
    {
        return Err(format!("invalid module id `{module_id}`"));
    }
    let pkg_dir = target_root.join(org).join(pkg);
    if !pkg_dir.exists() {
        return Err(format!(
            "wasm plugin `{module_id}` is not installed in {}",
            target_root.display()
        ));
    }
    fs::remove_dir_all(&pkg_dir)
        .map_err(|e| format!("failed to remove {}: {e}", pkg_dir.display()))?;
    Ok(json!({
        "ok": true,
        "removed": module_id,
        "path": pkg_dir.display().to_string()
    }))
}

/// Inspects a registered `#EXT` module (manifest JSON, backend kind, and generated WIT).
pub fn cmd_ext_inspect(
    reg: &ExtRegistry,
    module_id: &str,
    version_req: Option<&str>,
) -> Result<Value, String> {
    let entry = if let Some(ver) = version_req {
        reg.resolve_entry(module_id, ver)
    } else {
        reg.list_modules()
            .into_iter()
            .filter(|(id, _)| *id == module_id)
            .last()
            .and_then(|(id, ver)| reg.resolve_entry(id, ver))
    }
    .ok_or_else(|| format!("module `{module_id}` not found"))?;

    Ok(json!({
        "ok": true,
        "id": entry.manifest.id,
        "ver": entry.manifest.ver,
        "backend": entry.backend.kind_name(),
        "manifest": entry.manifest,
        "wit": manifest_to_wit(&entry.manifest)
    }))
}

/// Executes `aion create <name> [dir]`: scaffolds a canonical 3-file AION project
/// (`aion.toml`, `app.aion`, `AGENTS.md`) ready for AI-driven development.
pub fn cmd_create(project_name: &str, base_dir: &Path) -> Result<serde_json::Value, String> {
    let trimmed = project_name.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!(
            "invalid project name `{project_name}`: use ASCII letters, digits, `-`, or `_`"
        ));
    }

    let project_dir = base_dir.join(trimmed);
    if project_dir.exists() {
        return Err(format!(
            "directory `{}` already exists",
            project_dir.display()
        ));
    }

    fs::create_dir_all(&project_dir)
        .map_err(|e| format!("failed to create {}: {e}", project_dir.display()))?;

    let safe_pkg: String = trimmed
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let default_app_id = if safe_pkg.is_empty() {
        "com.aion.app".to_string()
    } else {
        format!("com.aion.{safe_pkg}")
    };
    let aion_sdk_ver = env!("CARGO_PKG_VERSION");

    let aion_toml = format!(
        r#"[project]
name = "{trimmed}"
app_id = "{default_app_id}"
version = "0.1.0+1"
aion_version = "{aion_sdk_ver}"
entry = "app.aion"
targets = ["web", "android", "ios"]

[ext]
# External native ABI modules (#EXT):
# db = "aion/mongo@1.2"
# auth = "aion/firebase-auth@2.0"
# maps = "aion/maps@1.0"

[libs]
# External pure-AION UI libraries (imported with #USE "libs/..."):
# ui = "libs/ui_kit.aion"
"#
    );

    let app_aion = format!(
        r#"// {trimmed} — Canonical AION Full-Stack Starter
#SRV0:HTTP[port:8080, proto:on]

#M_StatusRes:StatusRes{{message:str, count:i32}}

#API_ping:#SRV0.POST["/v1/ping"] IN{{current:i32}} OUT{{#M_StatusRes}} {{
  {{message: "ok", count: in.current + 1}} -> RET
}}

#S_count:i32 = 0
#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:#F8FAFC]{{#N_main}}
#N_main:FLEX[dir:col, justify:center, align:center, gap:16]{{#N_title, #N_count, #N_btn_inc}}
#N_title:TXT[size:22, weight:700, color:#0F172A]{{"{trimmed} · AION"}}
#N_count:TXT[size:16, weight:500, color:#334155]{{"Contador: {{#S_count}}"}}
#N_btn_inc:BTN[w:180, h:46, r:8, bg:#2563EB]{{#N_lbl_inc}} @tap->CALL(#API_ping, {{current:#S_count}})=>#S_count=res.count @err->TOAST("Error")
#N_lbl_inc:TXT[size:15, weight:600, color:#FFFFFF]{{"Incrementar (+1)"}}
"#
    );

    let agents_md = format!(
        r#"# {trimmed} — AION Agent Guidelines

1. **Zero Nesting & Canonical Props:** Keep `app.aion` strictly flat with semantic IDs (`#M_Item`, `#API_save`, `#S_count`, `#C_total`, `#ACT_reset`, `#N_root`) and explicit `key:value` UI properties (`w:`, `h:`, `r:`, `bg:`, `dir:col|row`, `justify:`, `align:`).
2. **Verify External Modules First:** Always call MCP tool `aion_inspect_ext` before invoking any `#EXT` method.
3. **Mandatory Validation Loop:** After every edit or `aion_patch`, run:
   - `aion_check` (must return `ok: true` with `0` errors and `0` `W_POSITIONAL_UI_ARGS` warnings).
   - `aion_layout_tree` for both `mobile` (`390x844`) and `desktop` (`1440x900`).
4. **Live Web Preview:** Run `aion web app.aion` to test the UI + `#API` endpoints in the browser.
"#
    );

    let toml_path = project_dir.join("aion.toml");
    let app_path = project_dir.join("app.aion");
    let agents_path = project_dir.join("AGENTS.md");

    fs::write(&toml_path, aion_toml).map_err(|e| format!("write aion.toml: {e}"))?;
    fs::write(&app_path, &app_aion).map_err(|e| format!("write app.aion: {e}"))?;
    fs::write(&agents_path, agents_md).map_err(|e| format!("write AGENTS.md: {e}"))?;

    Ok(json!({
        "ok": true,
        "project": trimmed,
        "path": project_dir.display().to_string(),
        "files": [
            toml_path.display().to_string(),
            app_path.display().to_string(),
            agents_path.display().to_string(),
        ],
        "next_steps": [
            format!("aion check {}/app.aion", project_dir.display()),
            format!("aion web {}/app.aion", project_dir.display()),
        ]
    }))
}

/// Executes `aion parse`: returns pretty JSON of the AST or structured JSON errors.
pub fn cmd_parse(source: &str) -> Result<String, String> {
    let prog = parse_to_json_report(source)?;
    serde_json::to_string_pretty(&prog).map_err(|e| e.to_string())
}

/// Executes `aion check`: parses and runs `aion-checker` (types + `#EXT` + `@err` + layout).
pub fn cmd_check(source: &str, registry: &ExtRegistry) -> (bool, String) {
    let report = match parse_program_with_stdlib(source) {
        Ok(prog) => check_program(&prog, registry),
        Err(diags) => DiagnosticReport::from_diagnostics(diags),
    };
    let ok = report.ok;
    let json = report
        .to_json_pretty()
        .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"{e}\"}}"));
    (ok, json)
}

/// Executes `aion patch`: applies `PatchOp`/`PatchDelta` transactionally and validates with `aion-checker`.
pub fn cmd_patch(
    source: &str,
    patch_json: &str,
    registry: &ExtRegistry,
) -> (bool, String, Option<Program>) {
    let mut prog = match parse_program(source) {
        Ok(p) => p,
        Err(diags) => {
            let report = DiagnosticReport::from_diagnostics(diags);
            return (false, report.to_json_pretty().unwrap(), None);
        }
    };

    let patch_val: Value = match serde_json::from_str(patch_json) {
        Ok(v) => v,
        Err(e) => {
            return (
                false,
                json!({ "ok": false, "error": format!("invalid patch JSON: {e}") }).to_string(),
                None,
            );
        }
    };

    let ops = match parse_patch_ops_value(&patch_val) {
        Ok(ops) => ops,
        Err(e) => {
            return (
                false,
                json!({ "ok": false, "error": e }).to_string(),
                None,
            );
        }
    };

    match prog.apply_patches(&ops) {
        Ok(patch_report) => {
            let check_report = check_program(&prog, registry);
            let ok = check_report.ok;
            let formatted_source = aion_ast::format_program(&prog);
            let out = serde_json::to_string_pretty(&json!({
                "ok": ok,
                "patch_report": patch_report,
                "check_report": check_report,
                "formatted_source": formatted_source,
                "program": prog
            }))
            .unwrap();
            (ok, out, Some(prog))
        }
        Err(err) => (
            false,
            serde_json::to_string_pretty(&json!({
                "ok": false,
                "patch_error": err.to_string()
            }))
            .unwrap(),
            None,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::serve_mcp_stdio;
    use std::io::Cursor;

    const EXAMPLE_AION: &str = r#"
#CFG:ENV{MONGO_URI, FB_PROJ_ID}
#EXT:db = "aion/mongo@1.2"
#EXT:auth = "aion/firebase-auth@2.0"
#SRV0:HTTP[port:8080, proto:on]
#MW0:PIPE(ctx) {
  let tok = ctx.hdr("Authorization")
  let usr = auth.verify(tok, CFG.FB_PROJ_ID) ? ERR(401, "invalid_token")
  ctx.set("uid", usr.uid) -> NEXT
}
#M0:User{id:str, uid:str, pts:i32}
#API0:#SRV0.POST["/v1/pts", #MW0] IN{delta:i32} OUT{#M0} {
  db.connect(CFG.MONGO_URI)
  db.upd("users", {uid:ctx.get("uid")}, {$inc:{pts:in.delta}}) -> RET
}
#S0:i32=0
#N0:ROOT[0,0,100%,100%,#F8FAFC]{#N1}
#N1:FLEX[v,c,c,16]{#N2,#N3}
#N2:TXT[24,700,#0F172A]{"Puntos: {#S0}"}
#N3:BTN[160,48,8,#2563EB]{#N4} @tap->CALL(#API0,{delta:10})=>#S0=res.pts @err->TOAST("Error")
#N4:TXT[16,600,#FFFFFF]{"Sumar +10"}
"#;

    #[test]
    fn cli_parse_check_and_patch_commands_work() {
        let reg = build_registry(None).unwrap();

        let ast_json = cmd_parse(EXAMPLE_AION).expect("parse should succeed");
        assert!(ast_json.contains("#API0"));

        let (ok, check_json) = cmd_check(EXAMPLE_AION, &reg);
        assert!(ok, "expected check ok, got: {check_json}");

        let patch_op = aion_ast::PatchOp::Patch {
            id: aion_ast::NodeId::new("#S0"),
            delta: aion_ast::PatchDelta::SetSignalInit {
                init: aion_ast::Expr {
                    kind: aion_ast::ExprKind::Int(42),
                    span: aion_ast::Span::default(),
                },
            },
        };
        let patch_json = serde_json::to_string(&patch_op).unwrap();
        let (patch_ok, patch_out, patched_prog) = cmd_patch(EXAMPLE_AION, &patch_json, &reg);
        assert!(patch_ok, "expected patch ok, got: {patch_out}");
        assert!(patched_prog.is_some());
    }

    #[test]
    fn mcp_stdio_exposes_and_executes_all_four_tools() {
        let reg = build_registry(None).unwrap();

        let patch_op = aion_ast::PatchOp::Patch {
            id: aion_ast::NodeId::new("#S0"),
            delta: aion_ast::PatchDelta::SetSignalInit {
                init: aion_ast::Expr {
                    kind: aion_ast::ExprKind::Int(99),
                    span: aion_ast::Span::default(),
                },
            },
        };

        let requests = [
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "aion_check",
                    "arguments": { "source": EXAMPLE_AION }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "aion_patch",
                    "arguments": {
                        "source": EXAMPLE_AION,
                        "patches": [patch_op]
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "aion_inspect_ext",
                    "arguments": { "module_id": "aion/mongo", "version": "1.2" }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "aion_layout_tree",
                    "arguments": {
                        "source": "#N0:ROOT[0,0,100%,100%,#F8FAFC]{#N1}\n#N1:FLEX[v,c,c,16]{#N2}\n#N2:BTN[500,48,8,#2563EB]{}",
                        "viewport": "mobile"
                    }
                }
            }),
        ];

        let input = requests
            .iter()
            .map(|r| serde_json::to_string(r).unwrap())
            .collect::<Vec<_>>()
            .join("\n");

        let mut output = Vec::new();
        serve_mcp_stdio(Cursor::new(input.as_bytes()), &mut output, &reg).unwrap();

        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();

        // 6 responses (notification produces no response)
        assert_eq!(lines.len(), 6);
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], "aion-mcp");

        // tools/list returns all 4 required MCP tools
        let tools = lines[1]["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "aion_check",
                "aion_patch",
                "aion_inspect_ext",
                "aion_layout_tree",
                "aion_query",
                "aion_sim",
                "aion_create",
                "aion_spec",
                "aion_build_android",
                "aion_build_web",
                "aion_build_ios",
                "aion_build_windows"
            ]
        );

        // aion_check succeeds on EXAMPLE_AION
        assert_eq!(lines[2]["result"]["isError"], false);

        // aion_patch succeeds transactionally and validates
        assert_eq!(lines[3]["result"]["isError"], false);
        let patch_text = lines[3]["result"]["content"][0]["text"].as_str().unwrap();
        let patch_body: Value = serde_json::from_str(patch_text).unwrap();
        assert_eq!(patch_body["ok"], true);
        assert_eq!(patch_body["patch_report"]["applied"], 1);

        // aion_inspect_ext returns manifest + WIT for aion/mongo
        assert_eq!(lines[4]["result"]["isError"], false);
        let ext_text = lines[4]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(ext_text.contains("aion/mongo"));
        assert!(ext_text.contains("interface mongo"));

        // aion_layout_tree detects 500px overflow on mobile 390px viewport
        assert_eq!(lines[5]["result"]["isError"], true);
        let layout_text = lines[5]["result"]["content"][0]["text"].as_str().unwrap();
        let layout_body: Value = serde_json::from_str(layout_text).unwrap();
        assert_eq!(layout_body["ok"], false);
        assert_eq!(layout_body["overflows"][0]["child_id"], "#N2");
    }

    #[test]
    fn cmd_create_scaffolds_valid_aion_project() {
        let reg = build_registry(None).unwrap();
        let tmp = std::env::temp_dir().join(format!("aion_create_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let res = cmd_create("xion", &tmp).expect("create should succeed");
        assert_eq!(res["ok"], true);
        let app_src = fs::read_to_string(tmp.join("xion/app.aion")).unwrap();
        let (ok, report_json) = cmd_check(&app_src, &reg);
        assert!(ok, "starter app.aion must pass aion check: {report_json}");
        let report_val: Value = serde_json::from_str(&report_json).unwrap();
        assert_eq!(
            report_val["warning_count"], 0,
            "starter app.aion must emit zero deprecation warnings: {report_json}"
        );
        assert!(tmp.join("xion/aion.toml").is_file());
        assert!(tmp.join("xion/AGENTS.md").is_file());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn android_generate_only_scaffolds_valid_gradle_project() {
        let prog = parse_program(EXAMPLE_AION).unwrap();
        let tmp = std::env::temp_dir().join(format!("aion_android_gen_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);

        let mut opts = crate::android::AndroidBuildOptions::default();
        opts.app_id = "com.grupoeho.nidox".to_string();
        opts.app_name = "Nidox".to_string();
        opts.out_dir = tmp.clone();
        opts.generate_only = true;

        let res = crate::android::build_android_aab(&prog, &opts).unwrap();
        assert!(res.ok);
        assert!(tmp.join("settings.gradle.kts").is_file());
        assert!(tmp.join("app/build.gradle.kts").is_file());
        assert!(tmp.join("app/src/main/AndroidManifest.xml").is_file());
        assert!(tmp.join("app/src/main/assets/aion_bundle.json").is_file());
        assert!(tmp
            .join("app/src/main/java/com/grupoeho/nidox/MainActivity.java")
            .is_file());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn web_hot_reload_and_hot_restart_swap_program_and_preserve_on_error() {
        let mut reg = build_registry(None).unwrap();
        reg.register_plugin(Arc::new(aion_ext_sqlite::SqlitePlugin::new()))
            .unwrap();
        let reg = Arc::new(reg);
        let tmp_file = std::env::temp_dir().join(format!("aion_hot_reload_{}.aion", std::process::id()));
        let v1 = r#"
#SRV0:HTTP[port:8080, proto:on]
#S0:i32=0
#N0:ROOT[0,0,100%,100%,#F8FAFC]{#N1}
#N1:TXT[18,600,#0F172A]{"V1: {#S0}"}
"#;
        fs::write(&tmp_file, v1).unwrap();
        let prog1 = parse_program(v1).unwrap();
        let state = crate::web::WebState::new(
            Some(tmp_file.clone()),
            prog1,
            reg,
            aion_runtime_net::RuntimeConfig::new(),
        )
        .unwrap();
        let mut rx = state.events_tx.subscribe();

        // Hot Reload with valid v2 edit
        let v2 = r#"
#SRV0:HTTP[port:8080, proto:on]
#S0:i32=0
#N0:ROOT[0,0,100%,100%,#F8FAFC]{#N1}
#N1:TXT[18,600,#0F172A]{"V2: {#S0}"}
"#;
        fs::write(&tmp_file, v2).unwrap();
        let rev2 = state.reload_from_disk(false).expect("hot reload v2 should succeed");
        assert_eq!(rev2, 2);
        let ev_reload = rx.try_recv().unwrap();
        assert!(ev_reload.contains("\"hot_reload\""));

        // Invalid edit does NOT crash or overwrite revision 2
        fs::write(&tmp_file, "#N0:BTN[500,48,8,#2563EB]{}").unwrap();
        let err_report = state.reload_from_disk(false).unwrap_err();
        assert!(!err_report.ok);
        assert_eq!(state.live.read().unwrap().revision, 2);
        let ev_err = rx.try_recv().unwrap();
        assert!(ev_err.contains("\"check_error\""));

        // Hot Restart after fixing file
        fs::write(&tmp_file, v2).unwrap();
        let rev3 = state.reload_from_disk(true).expect("hot restart should succeed");
        assert_eq!(rev3, 3);
        let ev_restart = rx.try_recv().unwrap();
        assert!(ev_restart.contains("\"hot_restart\""));

        let _ = fs::remove_file(&tmp_file);
    }

    #[test]
    fn web_build_release_emits_static_hosting_bundle() {
        let prog = parse_program(EXAMPLE_AION).unwrap();
        let tmp = std::env::temp_dir().join(format!("aion_web_dist_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);

        let opts = crate::web_build::WebBuildOptions {
            app_name: "Nidox Web".to_string(),
            version_name: "1.2.3".to_string(),
            build_number: 14,
            api_base_url: Some("https://api.nidox.app".to_string()),
            out_dir: tmp.clone(),
            release: true,
            wasm: false,
            ..Default::default()
        };
        let res = crate::web_build::build_web_bundle(&prog, &opts).unwrap();
        assert!(res.ok);
        assert_eq!(res.mode, "release");
        assert!(tmp.join("index.html").is_file());
        assert!(tmp.join("aion_bundle.json").is_file());
        assert!(tmp.join("version.json").is_file());
        assert!(tmp.join("schema.proto").is_file());

        let html = fs::read_to_string(tmp.join("index.html")).unwrap();
        assert!(html.contains("aion_bundle.json?v=1.2.3-14"));
        assert!(html.contains("version.json"));

        let meta = crate::web_build::ProjectMeta::parse_toml_str(
            r#"
[project]
name = "BudgetApp"
app_id = "com.aho.budget"
version = "1.2.3+14"
aion_version = "0.1.0"
entry = "app.aion"
"#,
        );
        assert_eq!(meta.version.as_deref(), Some("1.2.3"));
        assert_eq!(meta.build_number, Some(14));
        assert_eq!(meta.aion_version.as_deref(), Some("0.1.0"));
        assert_eq!(meta.full_version(), "1.2.3+14");

        let bundle_raw = fs::read_to_string(tmp.join("aion_bundle.json")).unwrap();
        assert!(bundle_raw.contains("https://api.nidox.app"));
        assert!(bundle_raw.contains("\"mobile\""));
        assert!(bundle_raw.contains("\"desktop\""));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn mcp_ai_first_features_file_path_patches_query_sim_and_spec_parity() {
        let reg = build_registry(None).unwrap();
        let example_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/countdown_ai_first.aion");
        let tmp_file =
            std::env::temp_dir().join(format!("aion_ai_first_patch_{}.aion", std::process::id()));
        fs::copy(&example_path, &tmp_file).unwrap();

        let requests = [
            // 1. aion_spec single source of truth parity
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "aion_spec", "arguments": {} }
            }),
            // 2. aion_check using file_path
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "aion_check",
                    "arguments": { "file_path": tmp_file.display().to_string() }
                }
            }),
            // 3. aion_query summary, refs, subtree, orphans
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "aion_query",
                    "arguments": { "file_path": tmp_file.display().to_string(), "mode": "summary" }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "aion_query",
                    "arguments": { "file_path": tmp_file.display().to_string(), "mode": "refs", "target": "#S_left" }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "aion_query",
                    "arguments": { "file_path": tmp_file.display().to_string(), "mode": "subtree", "root": "#N_controls" }
                }
            }),
            // 4. aion_sim headless deterministic run with #C_pct, #ACT_reset, atomic guard block & assertions
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "aion_sim",
                    "arguments": {
                        "file_path": tmp_file.display().to_string(),
                        "steps": [
                            { "tap": "#N_btn_start" },
                            { "tick": 5 }
                        ],
                        "assert": {
                            "#S_running": true,
                            "#S_left": 5,
                            "#C_pct": 50.0,
                            "#S_alarm": false,
                            "beeps": 0
                        }
                    }
                }
            }),
            // 5. aion_sim reaching 0 triggers atomic guard block (BEEP + NOTIFY + alarm=true + running=false), then reset restores state
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "aion_sim",
                    "arguments": {
                        "file_path": tmp_file.display().to_string(),
                        "steps": [
                            { "tap": "#N_btn_start" },
                            { "tick": 11 }
                        ],
                        "assert": {
                            "#S_left": 0,
                            "#C_pct": 0.0,
                            "#S_alarm": true,
                            "#S_running": false,
                            "beeps": 1,
                            "notifications_count": 1
                        }
                    }
                }
            }),
            // 6. aion_patch using high-level AION syntax UPSERT + SET_PROP + APPEND_EVENT + write:true
            json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/call",
                "params": {
                    "name": "aion_patch",
                    "arguments": {
                        "file_path": tmp_file.display().to_string(),
                        "write": true,
                        "patches": [
                            { "op": "SET_PROP", "id": "#N_btn_start", "prop": "bg", "value": "#15803D" },
                            { "op": "APPEND_EVENT", "id": "#N_btn_pause", "code": "@tap->TOAST(\"Pausado\")" },
                            { "op": "UPSERT", "code": "#N_title:TXT[size:24, weight:700, color:#0F172A]{\"Temporizador V2\"}" }
                        ]
                    }
                }
            }),
        ];

        let input = requests
            .iter()
            .map(|r| serde_json::to_string(r).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        let mut output = Vec::new();
        serve_mcp_stdio(Cursor::new(input.as_bytes()), &mut output, &reg).unwrap();
        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 8);

        // 1. spec parity: 16 frozen widgets
        let spec: Value = serde_json::from_str(lines[0]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(spec["base_widget_count"], 16);
        assert!(spec["canvas_ops"]["rect"].is_object());

        // 2. check ok via file_path
        assert_eq!(lines[1]["result"]["isError"], false);

        // 3. query summary / refs / subtree
        let summary: Value = serde_json::from_str(lines[2]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(summary["computed"].as_array().unwrap().len(), 1);
        assert_eq!(summary["actions"].as_array().unwrap().len(), 1);
        assert_eq!(summary["components"].as_array().unwrap().len(), 1);

        let refs: Value = serde_json::from_str(lines[3]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert!(refs["readers"].as_array().unwrap().iter().any(|v| v == "#C_pct"));
        assert!(refs["writers"].as_array().unwrap().iter().any(|v| v == "#ACT_reset"));

        let subtree: Value = serde_json::from_str(lines[4]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(subtree["node_count"], 7);
        assert!(subtree["referenced_actions"].as_array().unwrap().iter().any(|v| v == "#ACT_reset"));

        // 4 & 5. sim assertions passed
        assert_eq!(lines[5]["result"]["isError"], false, "sim #1 failed: {}", lines[5]);
        assert_eq!(lines[6]["result"]["isError"], false, "sim #2 failed: {}", lines[6]);

        // 6. high-level AION patch succeeded and wrote back to tmp_file
        assert_eq!(lines[7]["result"]["isError"], false, "patch failed: {}", lines[7]);
        let disk_src = fs::read_to_string(&tmp_file).unwrap();
        assert!(disk_src.contains("#15803D"));
        assert!(disk_src.contains("TOAST(\"Pausado\")"));
        assert!(disk_src.contains("Temporizador V2"));

        let _ = fs::remove_file(&tmp_file);
    }

    #[test]
    fn e2e_mini_ehostore_webhook_hmac_sqlite_fs_fn_and_cli_task() {
        use aion_runtime_net::{
            build_router, run_task_by_flag, EvalOutcome, RuntimeConfig, JSON_MIME,
        };
        use axum::body::Body;
        use axum::http::{header, Request, StatusCode};
        use std::sync::atomic::AtomicBool;
        use tower::ServiceExt;

        let tmp_dir =
            std::env::temp_dir().join(format!("aion_ehostore_e2e_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();
        let log_file = tmp_dir
            .join("webhook_debug.log")
            .to_string_lossy()
            .replace('\\', "/");

        let src = format!(
            r#"
#CFG:ENV{{TN_SECRET, DB_PATH}}
#EXT:crypto = "aion/crypto@1.0"
#EXT:db = "aion/sqlite@1.0"
#EXT:fs = "aion/fs@1.0"

#SRV0:HTTP[port:8080, proto:on]
#M_OrderRes:OrderRes{{ok:bool, saved:i32}}

#MW_hmac:PIPE(ctx) {{
  let sig = ctx.hdr("x-linkedstore-hmac-sha256")
  let valid = crypto.verify_hmac_sha256(ctx.raw_body_str(), CFG.TN_SECRET, sig, "hex")
  if !valid {{
    -> ERR(401, "invalid_hmac")
  }}
  ctx.set("verified", true) -> NEXT
}}

#FN_normalize_sku(raw:str) -> str {{
  UPPER(TRIM(raw)) -> RET
}}

#API_order:#SRV0.POST["/orders/created", #MW_hmac] IN{{order_id:str, sku:str, total:f64}} OUT{{#M_OrderRes}} {{
  let sku = #FN_normalize_sku(in.sku)
  db.exec("INSERT INTO orders (id, sku, total) VALUES (?1, ?2, ?3)", [in.order_id, sku, in.total])
  fs.append_line("{log_file}", "order:" + in.order_id + ":" + sku)
  let rows = db.query("SELECT id FROM orders", [])
  {{ok: true, saved: LEN(rows)}} -> RET
}}

#TASK_migrate:CLI[flag:"--migrate", desc:"Create SQLite tables"] {{
  db.open(CFG.DB_PATH)
  db.exec("CREATE TABLE IF NOT EXISTS orders (id TEXT PRIMARY KEY, sku TEXT, total REAL)", [])
  {{migrated: true}} -> RET
}}
"#
        );

        let mut reg = build_registry(None).unwrap();
        reg.register_plugin(Arc::new(aion_ext_sqlite::SqlitePlugin::new()))
            .unwrap();
        let reg = Arc::new(reg);
        let prog = parse_program(&src).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "mini-ehostore check failed: {:?}", rep.diagnostics);

        let cfg = RuntimeConfig::new()
            .with_env("TN_SECRET", "super-secret-key")
            .with_env("DB_PATH", ":memory:");

        // 1. Run `--migrate` CLI task to open SQLite and create table
        let mig = run_task_by_flag(
            &prog,
            &reg,
            &cfg,
            "--migrate",
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        assert!(matches!(mig, EvalOutcome::Ret(_)));

        // 2. Compute real HMAC-SHA256 over raw JSON payload
        let raw_payload = r#"{"order_id":"ORD-900","sku":"  ds-2cd  ","total":1599.9}"#;
        let sig_val = reg
            .invoke(
                "aion/crypto",
                "1.0",
                "hmac_sha256_hex",
                vec![
                    aion_ext::ExtValue::Str(raw_payload.into()),
                    aion_ext::ExtValue::Str("super-secret-key".into()),
                ],
            )
            .unwrap();
        let aion_ext::ExtValue::Str(valid_sig) = sig_val else {
            panic!("expected hex signature");
        };

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let router = build_router(prog, Arc::clone(&reg), cfg).unwrap();

            // 3. Invalid HMAC -> 401
            let bad_req = Request::builder()
                .method("POST")
                .uri("/orders/created")
                .header(header::CONTENT_TYPE, JSON_MIME)
                .header(header::ACCEPT, JSON_MIME)
                .header("x-linkedstore-hmac-sha256", "deadbeef")
                .body(Body::from(raw_payload))
                .unwrap();
            let bad_resp = router.clone().oneshot(bad_req).await.unwrap();
            assert_eq!(bad_resp.status(), StatusCode::UNAUTHORIZED);

            // 4. Valid HMAC -> 200, stored in SQLite, appended to log file
            let ok_req = Request::builder()
                .method("POST")
                .uri("/orders/created")
                .header(header::CONTENT_TYPE, JSON_MIME)
                .header(header::ACCEPT, JSON_MIME)
                .header("x-linkedstore-hmac-sha256", valid_sig)
                .body(Body::from(raw_payload))
                .unwrap();
            let ok_resp = router.oneshot(ok_req).await.unwrap();
            assert_eq!(ok_resp.status(), StatusCode::OK);
        });

        let log_contents = fs::read_to_string(&log_file).unwrap();
        assert!(log_contents.contains("order:ORD-900:DS-2CD"));
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn e2e_dotenv_ext_loads_env_file_for_cfg_and_get() {
        use aion_runtime_net::{run_task_by_flag, EvalOutcome, RuntimeConfig};
        use std::sync::atomic::AtomicBool;

        let pid = std::process::id();
        let tmp_dir = std::env::temp_dir().join(format!("aion_dotenv_e2e_{pid}"));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();

        let env_file = tmp_dir.join(".env");
        let env_path = env_file.to_string_lossy().replace('\\', "/");
        let var_name = format!("AION_E2E_API_TOKEN_{pid}");
        std::env::remove_var(&var_name);
        fs::write(
            &env_file,
            format!("# local secrets\n{var_name}=\"tok_live_12345\"\n"),
        )
        .unwrap();

        let src = format!(
            r#"
#CFG:ENV{{{var_name}}}
#EXT:dotenv = "aion/dotenv@1.0"

#TASK_check_env:CLI[flag:"--check-env", desc:"Verify dotenv loading"] {{
  let loaded = dotenv.load("{env_path}")
  let via_cfg = CFG.{var_name}
  let via_get = dotenv.get("{var_name}", "missing")
  let via_fallback = dotenv.get("AION_NONEXISTENT_{pid}", "default_ok")
  {{cfg: via_cfg, get: via_get, fallback: via_fallback, map_val: loaded.{var_name}}} -> RET
}}
"#
        );

        let dist_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist");
        let reg = Arc::new(build_registry_with_ext_dir(None, Some(&dist_dir)).unwrap());
        let prog = parse_program(&src).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "dotenv e2e check failed: {:?}", rep.diagnostics);

        let outcome = run_task_by_flag(
            &prog,
            &reg,
            &RuntimeConfig::new(),
            "--check-env",
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();

        let EvalOutcome::Ret(aion_ext::ExtValue::Map(res)) = outcome else {
            panic!("expected Ret(Map), got {outcome:?}");
        };
        assert_eq!(
            res.get("cfg"),
            Some(&aion_ext::ExtValue::Str("tok_live_12345".into()))
        );
        assert_eq!(
            res.get("get"),
            Some(&aion_ext::ExtValue::Str("tok_live_12345".into()))
        );
        assert_eq!(
            res.get("fallback"),
            Some(&aion_ext::ExtValue::Str("default_ok".into()))
        );
        assert_eq!(
            res.get("map_val"),
            Some(&aion_ext::ExtValue::Str("tok_live_12345".into()))
        );

        std::env::remove_var(&var_name);
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn e2e_external_wasm_plugin_install_discover_check_and_run() {
        use aion_runtime_net::{run_task_by_flag, EvalOutcome, RuntimeConfig};
        use std::sync::atomic::AtomicBool;

        let pid = std::process::id();
        let tmp_dir = std::env::temp_dir().join(format!("aion_wasm_ext_e2e_{pid}"));
        let _ = fs::remove_dir_all(&tmp_dir);
        let pkg_src = tmp_dir.join("pkg_src");
        let ext_root = tmp_dir.join("ext_installed");
        fs::create_dir_all(&pkg_src).unwrap();

        let manifest_json = r#"{
          "abi": 1,
          "id": "acme/tax-wasm",
          "ver": "1.0.0",
          "caps": ["clock"],
          "types": {},
          "errs": [],
          "fns": {
            "rate_label": {
              "args": [{ "n": "country", "t": "str" }],
              "ret": "str",
              "async": false,
              "errs": []
            }
          }
        }"#;

        let wat_src = r#"
        (module
          (import "aion_host" "clock_now_ms" (func $clock_now_ms (result i64)))
          (memory (export "memory") 1)
          (global $heap (mut i32) (i32.const 1024))
          (data (i32.const 64) "{\"ok\":\"IVA-16-WASM\"}")

          (func (export "aion_alloc") (param $len i32) (result i32)
            (local $ptr i32)
            (local.set $ptr (global.get $heap))
            (global.set $heap (i32.add (global.get $heap) (local.get $len)))
            (local.get $ptr)
          )

          (func (export "aion_invoke") (param $req_ptr i32) (param $req_len i32) (result i64)
            (drop (call $clock_now_ms))
            ;; ptr=64, len=20
            (i64.or
              (i64.shl (i64.const 64) (i64.const 32))
              (i64.const 20)
            )
          )
        )
        "#;

        let wasm_bytes = wat::parse_str(wat_src).unwrap();
        fs::write(pkg_src.join("manifest.json"), manifest_json).unwrap();
        fs::write(pkg_src.join("plugin.wasm"), wasm_bytes).unwrap();

        // 1. Install external WASM plugin into ext_root
        let installed = cmd_ext_install(&pkg_src, &ext_root).unwrap();
        assert_eq!(installed["ok"], true);
        assert_eq!(installed["backend"], "wasm");

        // 2. Auto-discover via build_registry_with_ext_dir
        let reg = Arc::new(build_registry_with_ext_dir(None, Some(&ext_root)).unwrap());
        let listed = cmd_ext_list(&reg);
        let found = listed["modules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "acme/tax-wasm")
            .expect("wasm plugin should be listed");
        assert_eq!(found["backend"], "wasm");

        // 3. Parse, check, and execute an AION program invoking the external .wasm plugin
        let src = r#"
#EXT:tax = "acme/tax-wasm@1.0"

#TASK_tax:CLI[flag:"--tax", desc:"Invoke external WASM plugin"] {
  let label = tax.rate_label("MX")
  {label: label} -> RET
}
"#;
        let prog = parse_program(src).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "wasm e2e check failed: {:?}", rep.diagnostics);

        let outcome = run_task_by_flag(
            &prog,
            &reg,
            &RuntimeConfig::new(),
            "--tax",
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        let EvalOutcome::Ret(aion_ext::ExtValue::Map(res)) = outcome else {
            panic!("expected Ret(Map), got {outcome:?}");
        };
        assert_eq!(
            res.get("label"),
            Some(&aion_ext::ExtValue::Str("IVA-16-WASM".into()))
        );

        // 4. Uninstall cleanly
        let removed = cmd_ext_remove("acme/tax-wasm", &ext_root).unwrap();
        assert_eq!(removed["ok"], true);
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn e2e_remote_http_install_records_aion_toml_and_ext_sync_restores() {
        use crate::ext_pkg::{install_remote_ext, sync_ext_from_toml};
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let pid = std::process::id();
        let tmp_dir = std::env::temp_dir().join(format!("aion_ext_remote_e2e_{pid}"));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();

        let manifest_bytes = br#"{
          "abi": 1,
          "id": "acme/remote-demo",
          "ver": "1.2.0",
          "caps": [],
          "types": {},
          "errs": [],
          "fns": {
            "ping": {
              "args": [],
              "ret": "str",
              "async": false,
              "errs": []
            }
          }
        }"#
        .to_vec();
        let wasm_bytes = wat::parse_str(
            r#"
        (module
          (memory (export "memory") 1)
          (global $heap (mut i32) (i32.const 1024))
          (data (i32.const 64) "{\"ok\":\"remote-pong\"}")
          (func (export "aion_alloc") (param $len i32) (result i32)
            (local $ptr i32)
            (local.set $ptr (global.get $heap))
            (global.set $heap (i32.add (global.get $heap) (local.get $len)))
            (local.get $ptr)
          )
          (func (export "aion_invoke") (param $req_ptr i32) (param $req_len i32) (result i64)
            (i64.or (i64.shl (i64.const 64) (i64.const 32)) (i64.const 20))
          )
        )
        "#,
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let m_clone = manifest_bytes.clone();
        let w_clone = wasm_bytes.clone();
        // Serve 4 HTTP requests: 2 for install_remote_ext + 2 for sync_ext_from_toml
        let server = std::thread::spawn(move || {
            for _ in 0..4 {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut buf = [0u8; 1024];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let (body, ctype) = if req.contains("GET /manifest.json") {
                        (&m_clone[..], "application/json")
                    } else if req.contains("GET /plugin.wasm") {
                        (&w_clone[..], "application/wasm")
                    } else {
                        (&b"not found"[..], "text/plain")
                    };
                    let status = if req.contains("GET /manifest.json") || req.contains("GET /plugin.wasm") {
                        "200 OK"
                    } else {
                        "404 Not Found"
                    };
                    let header = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(body);
                }
            }
        });

        let toml_path = tmp_dir.join("aion.toml");
        fs::write(&toml_path, "[project]\nname = \"demo\"\n\n[ext]\n").unwrap();
        let ext_root = tmp_dir.join(".aion").join("ext");
        let base_url = format!("http://{addr}");

        // 1. Install remote plugin and verify it records into aion.toml
        let res = install_remote_ext(&base_url, &ext_root, Some(&toml_path)).unwrap();
        assert_eq!(res["ok"], true);
        assert_eq!(res["id"], "acme/remote-demo");
        assert_eq!(res["recorded_in_toml"], true);
        assert!(res["sha256"].as_str().unwrap().starts_with("sha256:"));

        let toml_after = fs::read_to_string(&toml_path).unwrap();
        assert!(toml_after.contains(&format!("remote_demo = \"{base_url}\"")));

        // 2. Wipe .aion/ext and restore with `sync_ext_from_toml`
        fs::remove_dir_all(&ext_root).unwrap();
        let sync_res = sync_ext_from_toml(&toml_path, &ext_root).unwrap();
        assert_eq!(sync_res["ok"], true);
        assert_eq!(sync_res["synced_count"], 1);

        // 3. Verify restored WASM plugin executes cleanly
        let reg = build_registry_with_ext_dir(None, Some(&ext_root)).unwrap();
        let out = reg.invoke("acme/remote-demo", "1.2", "ping", vec![]).unwrap();
        assert_eq!(out, aion_ext::ExtValue::Str("remote-pong".into()));

        let _ = server.join();
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn slim_sdk_bundles_only_crypto_fs_http_and_sqlite() {
        let reg = build_registry(None).unwrap();
        let mut builtins: Vec<&str> = reg
            .list_modules_detailed()
            .into_iter()
            .filter(|(_, _, backend, _)| *backend == "builtin")
            .map(|(id, _, _, _)| id)
            .collect();
        builtins.sort();
        assert_eq!(
            builtins,
            vec!["aion/crypto", "aion/fs", "aion/http", "aion/sqlite"]
        );
    }

    #[test]
    fn e2e_native_android_camera_and_barcode_plugins_install_check_and_generate() {
        let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cam_dist = workspace_root.join("dist/aion-ext-camera");
        let bc_dist = workspace_root.join("dist/aion-ext-barcode");

        let tmp_dir = std::env::temp_dir().join(format!(
            "aion_android_ext_e2e_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ext_root = tmp_dir.join(".aion/ext");
        let out_dir = tmp_dir.join("build/android");

        // 1. Install both external native Android plugins into isolated ext_root
        let cam_res = cmd_ext_install(&cam_dist, &ext_root).unwrap();
        assert_eq!(cam_res["ok"], true);
        assert_eq!(cam_res["id"], "aion/camera");
        assert_eq!(cam_res["backend"], "native-platform");

        let bc_res = cmd_ext_install(&bc_dist, &ext_root).unwrap();
        assert_eq!(bc_res["ok"], true);
        assert_eq!(bc_res["id"], "aion/barcode");
        assert_eq!(bc_res["backend"], "native-platform");

        // 2. Check a full AION program using both CameraView and BarcodeScanner
        let src = r#"
#EXT:cam = "aion/camera@1.0"
#EXT:bc = "aion/barcode@1.0"

#S_facing:str = "back"
#S_torch:bool = false
#S_capture_seq:i32 = 0
#S_photo:str = ""
#S_code:str = ""
#S_fmt:str = ""

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#0F172A]{#N_router}
#N_router:ROUTER[#N_scr_scan]{#N_scr_scan, #N_scr_cam}

#N_scr_scan:FLEX[dir:v, justify:s, align:c, gap:12]{#N_scanner, #N_lbl_code}
#N_scanner:bc.BarcodeScanner[w:340, h:300, formats:"QR,EAN13,CODE128", torch:#S_torch]{}
  @scan->{ #S_code = item.code; #S_fmt = item.format }
  @error->TOAST(item.message)
#N_lbl_code:TXT[size:16, weight:700, color:#38BDF8]{"[{#S_fmt}] {#S_code}"}

#N_scr_cam:FLEX[dir:v, justify:s, align:c, gap:12]{#N_cam, #N_lbl_photo}
#N_cam:cam.CameraView[w:340, h:300, facing:#S_facing, torch:#S_torch, capture:#S_capture_seq]{}
  @capture->#S_photo = item.path
  @error->TOAST(item.message)
#N_lbl_photo:TXT[size:14, weight:500, color:#E2E8F0]{"{#S_photo}"}
"#;

        let reg = build_registry_with_ext_dir(None, Some(&ext_root)).unwrap();
        let prog = parse_program(src).expect("parse camera + barcode app");
        let report = check_program(&prog, &reg);
        assert!(report.ok, "{}", report.to_json_pretty().unwrap());

        // 3. Generate native Android Gradle project and verify permissions, deps, and Java sources
        let mut opts = android::AndroidBuildOptions::default();
        opts.app_id = "com.aion.scannerdemo".to_string();
        opts.app_name = "AION Scanner Demo".to_string();
        opts.out_dir = out_dir.clone();
        opts.generate_only = true;
        opts.ext_dir = Some(ext_root.clone());

        let build_res = android::build_android_aab(&prog, &opts).unwrap();
        assert!(build_res.ok);

        let manifest_xml = fs::read_to_string(out_dir.join("app/src/main/AndroidManifest.xml")).unwrap();
        assert!(manifest_xml.contains("android.permission.CAMERA"));
        assert!(manifest_xml.contains("android.hardware.camera.any"));

        let gradle_kts = fs::read_to_string(out_dir.join("app/build.gradle.kts")).unwrap();
        assert!(gradle_kts.contains("androidx.camera:camera-core:1.4.1"));
        assert!(gradle_kts.contains("com.google.mlkit:barcode-scanning:17.3.0"));

        assert!(out_dir.join("app/src/main/java/dev/aion/ext/AionExtHost.java").is_file());
        assert!(out_dir.join("app/src/main/java/dev/aion/ext/camera/AionCameraView.java").is_file());
        assert!(out_dir.join("app/src/main/java/dev/aion/ext/barcode/AionBarcodeScannerView.java").is_file());

        let bundle_json: Value = serde_json::from_str(
            &fs::read_to_string(out_dir.join("app/src/main/assets/aion_bundle.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            bundle_json["extWidgets"]["cam.CameraView"],
            "dev.aion.ext.camera.AionCameraView"
        );
        assert_eq!(
            bundle_json["extWidgets"]["bc.BarcodeScanner"],
            "dev.aion.ext.barcode.AionBarcodeScannerView"
        );

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn windows_generate_only_scaffolds_valid_webview2_project() {
        let src = r#"
#S_count:i32 = 0
#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:v, justify:c, align:c, gap:12]{#N_title, #N_btn}
#N_title:TXT[size:20, weight:700, color:#0F172A]{"Windows App: {#S_count}"}
#N_btn:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->#S_count=#S_count+1
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Sumar +1"}
"#;
        let prog = parse_program(src).unwrap();
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "unexpected diagnostics: {:?}", rep.diagnostics);

        let out_dir = std::env::temp_dir().join(format!(
            "aion_win_gen_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out_dir);

        let opts = crate::windows::WindowsBuildOptions {
            app_name: "Demo Win".to_string(),
            version_name: "1.2.3".to_string(),
            build_number: 7,
            width: 1024,
            height: 700,
            out_dir: out_dir.clone(),
            generate_only: true,
            ..Default::default()
        };
        let res = crate::windows::build_windows_exe(&prog, &opts).unwrap();
        assert!(res.ok);
        assert!(res.generate_only);
        assert!(out_dir.join("Cargo.toml").is_file());
        assert!(out_dir.join("src/main.rs").is_file());
        assert!(out_dir.join("assets/index.html").is_file());
        assert!(out_dir.join("assets/aion_bundle.json").is_file());

        let cargo_toml = fs::read_to_string(out_dir.join("Cargo.toml")).unwrap();
        assert!(cargo_toml.contains("name = \"demo_win\""));
        assert!(cargo_toml.contains("version = \"1.2.3\""));
        assert!(cargo_toml.contains("wry = \"0.47\""));

        let main_rs = fs::read_to_string(out_dir.join("src/main.rs")).unwrap();
        assert!(main_rs.contains("windows_subsystem = \"windows\""));
        assert!(main_rs.contains("with_title(\"Demo Win\")"));
        assert!(main_rs.contains("http://aion.localhost/index.html"));

        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn p0_scrollable_flex_allows_tall_nested_cards_and_remote_srv_checks() {
        let src = r#"
#SRV_api:REMOTE[url:"https://api.example.com", auth:#S_token]
#M_Dash:Dash{total:i32}
#API_dash:#SRV_api.GET["/v1/dashboard"] OUT{#M_Dash}

#S_token:str = "secret"
#S_total:i32 = 0

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#0F172A]{#N_scroll}
#N_scroll:FLEX[dir:v, justify:s, align:st, gap:16, scroll:true]{#N_c1, #N_c2, #N_c3, #N_c4}
#N_c1:FLEX[dir:v, justify:c, align:c, gap:8, pad:16, bg:#1E293B, r:12, border:#334155, h:300]{#N_t1}
#N_c2:FLEX[dir:v, justify:c, align:c, gap:8, pad:16, bg:#1E293B, r:12, border:#334155, h:300]{#N_t2}
#N_c3:FLEX[dir:v, justify:c, align:c, gap:8, pad:16, bg:#1E293B, r:12, border:#334155, h:300]{#N_t3}
#N_c4:FLEX[dir:v, justify:c, align:c, gap:8, pad:16, bg:#1E293B, r:12, border:#334155, h:300]{#N_btn}
#N_t1:TXT[size:16, weight:600, color:#FFFFFF]{"Card 1 ↓ ↑ — áéíóú"}
#N_t2:TXT[size:16, weight:600, color:#FFFFFF]{"Card 2"}
#N_t3:TXT[size:16, weight:600, color:#FFFFFF]{"Total: {#S_total}"}
#N_btn:BTN[w:180, h:44, r:8, bg:#2563EB, border:#60A5FA]{#N_blbl} @tap->CALL(#API_dash, {})=>#S_total=res.total @err->TOAST("Error")
#N_blbl:TXT[size:14, weight:600, color:#FFFFFF]{"Cargar"}
"#;
        let prog = parse_program(src).unwrap();
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok,
            "expected zero errors for scrollable FLEX + REMOTE #SRV, got: {:?}",
            rep.diagnostics
        );

        let out_dir = std::env::temp_dir().join(format!(
            "aion_p0_web_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out_dir);
        let res = crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: out_dir.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(res.ok);
        let html = fs::read_to_string(out_dir.join("index.html")).unwrap();
        assert!(html.contains("function getUiArg("));
        assert!(html.contains("function hasUiFlag("));
        assert!(html.contains("applyBorderStyle("));
        assert!(html.contains("REMOTE"));
        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn p0_remote_srv_rejects_missing_url_or_unknown_auth_signal() {
        let src = r#"
#SRV_api:REMOTE[auth:#S_missing]
#N0:ROOT[0,0,100%,100%,#FFFFFF]{#N1}
#N1:TXT[16,400,#000000]{"Hi"}
"#;
        let prog = parse_program(src).unwrap();
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(!rep.ok);
        let codes: Vec<&str> = rep.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_MISSING_PROP"), "codes: {codes:?}");
        assert!(codes.contains(&"E_UNKNOWN_NODE"), "codes: {codes:?}");
    }

    #[test]
    fn p1_responsive_flex_wrap_txt_ellipsis_and_cmp_dynamic_colors() {
        let src = r##"
#S_dash:map<str,any> = {}
#S_badge_bg:str = "#16A34A"

#CMP_StatusBadge(label:str, accent:str) {
  #N_box:FLEX[dir:v, justify:c, align:c, gap:4, pad:12, bg:{accent}, r:10, w_mobile:100%, w_desktop:48%, h:72]{#N_lbl}
  #N_lbl:TXT[size:14, weight:700, color:#FFFFFF, ellipsis:true]{"{label}"}
}

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#0F172A]{#N_main}
#N_main:FLEX[dir:v, justify:s, align:st, gap:12, scroll:true]{#N_grid, #N_desc, #N_metric}
#N_grid:FLEX[dir_mobile:v, dir_desktop:h, justify:sb, align:st, gap:12, wrap:true, h:180]{#N_b1, #N_b2}
#N_b1:CMP_StatusBadge[label:"Completado", accent:#16A34A]
#N_b2:CMP_StatusBadge[label:"Dinámico", accent:#S_badge_bg]
#N_desc:TXT[size:14, weight:400, color:#CBD5E1, wrap:true]{"Texto largo multilínea que debe envolverse limpiamente tanto en mobile como en desktop sin disparar overflow."}
#N_metric:TXT[size:18, weight:700, color:#FFFFFF]{"Módulos: {#S_dash.total_active_modules}"}
"##;
        let prog = parse_program(src).unwrap();
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok,
            "expected zero P1 diagnostics, got: {:?}",
            rep.diagnostics
        );

        let out_dir = std::env::temp_dir().join(format!(
            "aion_p1_web_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out_dir);
        let res = crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: out_dir.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(res.ok);
        let html = fs::read_to_string(out_dir.join("index.html")).unwrap();
        assert!(html.contains("function resolveColor("));
        assert!(html.contains("function applyTxtStyle("));
        assert!(html.contains("width: 100vw; height: 100vh;"));
        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn p2_ternary_visible_inp_sel_dark_props_hover_clipboard_and_fmt_date() {
        let src = r##"
#S_has_err:bool = true
#S_pass:str = ""
#S_notes:str = ""
#S_env:str = "prod"
#S_iso:str = "2026-12-04T15:30:00Z"
#S_cmds:list<map<str,any>> = []
#S_hover_x:i32 = 0

#C_badge_color:str = #S_has_err ? "#EF4444" : "#22C55E"
#C_fmt_dt:str = FMT_DATE(#S_iso, "DD/MM/YYYY HH:mm")

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#0F172A]{#N_col}
#N_col:FLEX[dir:v, justify:s, align:st, gap:12, scroll:true]{#N_err_box, #N_pass, #N_notes, #N_env, #N_chart, #N_copy}
#N_err_box:FLEX[dir:h, justify:c, align:c, gap:8, pad:10, bg:#C_badge_color, r:8, h:44, visible:#S_has_err]{#N_err_txt}
#N_err_txt:TXT[size:14, weight:600, color:#FFFFFF]{"Fecha: {#C_fmt_dt}"}
#N_pass:INP[w:100%, h:44, r:8, bg:#1E293B, color:#F8FAFC, placeholder_color:#94A3B8, border:#334155, type:password, bind:#S_pass]{"Contraseña"}
#N_notes:INP[w:100%, h:90, r:8, bg:#1E293B, color:#F8FAFC, border:#334155, multiline:true, bind:#S_notes]{"Respuesta soporte..."}
#N_env:SEL[w:100%, h:44, r:8, bg:#1E293B, color:#F8FAFC, border:#334155, bind:#S_env]{"prod|Producción", "dev|Desarrollo"}
#N_chart:CANVAS[w:320, h:160, bg:#1E293B, bind:#S_cmds] @hover->#S_hover_x=item.x
#N_copy:BTN[w:180, h:44, r:8, bg:#2563EB]{#N_copy_lbl} @tap->CLIPBOARD(#C_fmt_dt) @tap->TOAST("Copiado")
#N_copy_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Copiar fecha"}
"##;
        let prog = parse_program(src).unwrap();
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok,
            "expected zero P2 diagnostics, got: {:?}",
            rep.diagnostics
        );

        let store = aion_runtime_ui::SignalStore::from_program(&prog);
        assert_eq!(
            store.get(&aion_ast::NodeId::new("#C_badge_color")),
            Some(&aion_runtime_ui::SignalValue::Str("#EF4444".to_string()))
        );
        assert_eq!(
            store.get(&aion_ast::NodeId::new("#C_fmt_dt")),
            Some(&aion_runtime_ui::SignalValue::Str("04/12/2026 15:30".to_string()))
        );

        let out_dir = std::env::temp_dir().join(format!(
            "aion_p2_web_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out_dir);
        let res = crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: out_dir.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(res.ok);
        let html = fs::read_to_string(out_dir.join("index.html")).unwrap();
        assert!(html.contains("function aionFmtDate("));
        assert!(html.contains("function aionClipboard("));
        assert!(html.contains("k === 'ternary'"));
        assert!(html.contains("firePt('hover', ev)"));
        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn std_ui_stdlib_full_catalog_check_layout_and_sim() {
        let src = r#"
#USE "aion/ui"

#S_name:str = ""
#S_country:str = "MX"
#S_notif:bool = false
#S_taps:i32 = 0
#S_dialog_open:bool = false

#N_root:ROOT[pad:0, w:100%, h:100%, bg:#F8FAFC]{#N_shell}
#N_shell:FLEX[dir:v, justify:s, align:st, gap:12, scroll:true]{#N_bar, #N_body, #N_dlg}

#N_bar:UiAppBar[title:"UI Kit Demo"]{#N_badge}
#N_badge:UiBadge[label:"v1"]

#N_body:FLEX[dir:v, justify:s, align:st, gap:12, pad:16, scroll:true]{#N_stats, #N_sp, #N_form, #N_chips, #N_actions, #N_tile}
#N_sp:UiSpacer[h:8]

#N_stats:FLEX[dir:h, justify:s, align:c, gap:12, h:88, wrap:true]{#N_stat1}
#N_stat1:UiStatCard[label:"Taps", value:"{#S_taps}"]

#N_form:UiCard[title:"Preferencias", h:290]{#N_tf, #N_dd, #N_sw}
#N_tf:UiTextField[label:"Nombre", placeholder:"Tu nombre", bind:#S_name] @change->#S_taps=#S_taps+1
#N_dd:UiDropdown[label:"País", bind:#S_country]{"MX|México", "CO|Colombia", "ES|España"} @change->#S_taps=#S_taps+1
#N_sw:UiSwitchTile[title:"Notificaciones", subtitle:"Alertas push", bind:#S_notif] @change->#S_taps=#S_taps+1

#N_chips:FLEX[dir:h, justify:s, align:c, gap:8, h:40, wrap:true]{#N_ch1, #N_ch2}
#N_ch1:UiChip[label:"Filtro"] @tap->#S_taps=#S_taps+1
#N_ch2:UiIconChip[icon:"star", label:"Pro"] @tap->#S_taps=#S_taps+1

#N_actions:FLEX[dir:h, justify:s, align:c, gap:8, h:280, wrap:true]{#N_b1, #N_b2, #N_b3, #N_b4, #N_fab}
#N_b1:UiBtn[label:"Guardar"] @tap->#S_taps=#S_taps+1
#N_b2:UiBtnTonal[label:"Secundario"] @tap->#S_taps=#S_taps+1
#N_b3:UiBtnOutlined[label:"Abrir diálogo"] @tap->#S_dialog_open=true
#N_b4:UiIconBtn[icon:"check", label:"Confirmar"] @tap->#S_taps=#S_taps+1
#N_fab:UiFab[] @tap->#S_taps=#S_taps+1

#N_tile:UiListTile[title:"Cuenta", subtitle:"Configuración general"] @tap->#S_taps=#S_taps+1

#N_dlg:UiDialog[open:#S_dialog_open, title:"Confirmación"]{#N_dlg_close}
#N_dlg_close:UiBtn[label:"Cerrar"] @tap->#S_dialog_open=false
"#;

        // 1. Raw parse + format preserves `#USE "aion/ui"` without inlining
        let raw_prog = parse_program(src).expect("raw parse");
        let formatted = aion_ast::format_program(&raw_prog);
        assert!(formatted.contains("#USE \"aion/ui\""));

        // 2. Full stdlib resolution + static check (types + Taffy mobile/desktop layout)
        let prog = parse_program_with_stdlib(src).expect("resolve aion/ui");
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok,
            "expected zero diagnostics for full aion/ui app, got: {:?}",
            rep.diagnostics
        );

        // 3. Headless simulation verifies @tap and @change forwarding through #CMP wrappers
        let sim_args = json!({
            "steps": [
                { "tap": "#N_b1" },
                { "tap": "#N_ch1" },
                { "tap": "#N_fab" },
                { "tap": "#N_b3" },
                { "change": "#N_N_dd__N_sel", "value": "CO" },
                { "change": "#N_N_sw__N_sw", "value": true },
                { "change": "#N_N_tf__N_inp", "value": "Ada" }
            ],
            "assert": {
                "#S_taps": 6,
                "#S_dialog_open": true,
                "#S_country": "CO",
                "#S_notif": true,
                "#S_name": "Ada"
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim failed: {sim_res}");
        assert_eq!(sim_res["ok"], json!(true), "sim result: {sim_res}");
    }

    #[test]
    fn std_fns_sum_where_count_where_clamp_map_get_shadow_and_mcp_sim_schema() {
        let src = r#"
#M_Mov:Mov{id:str, cat:str, monto:f64}
#S_movs:list<#M_Mov> = []
#S_moneda:str = "EUR"
#S_fijos_on:bool = true
#S_fijos:f64 = 120.0

#C_comida:f64 = SUM_WHERE(#S_movs, "monto", "cat", "Comida")
#C_comida_n:i32 = COUNT_WHERE(#S_movs, "cat", "Comida")
#C_simbolo:str = MAP_GET({MXN:"$", EUR:"€", USD:"$"}, #S_moneda, "$")
#C_fijos_ef:f64 = #S_fijos_on ? #S_fijos : 0.0
#C_pct:f64 = CLAMP(MAX(#C_comida, 0.0) / 100.0 * 100.0, 0.0, 100.0)
#C_tope:f64 = MIN(#C_comida, 50.0)

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_card}
#N_card:FLEX[dir:v, justify:s, align:st, gap:10, pad:16, bg:#FFFFFF, r:12, border:#E2E8F0, shadow:md]{#N_txt, #N_add}
#N_txt:TXT[size:16, weight:700, color:#0F172A]{"{#C_simbolo}{#C_comida} ({#C_comida_n})"}
#N_add:BTN[w:180, h:44, r:10, bg:#2563EB, shadow:sm]{#N_add_lbl} @tap->PUSH(#S_movs, {id:"1", cat:"Comida", monto:40.0}) @tap->PUSH(#S_movs, {id:"2", cat:"Ocio", monto:25.0}) @tap->PUSH(#S_movs, {id:"3", cat:"Comida", monto:35.0})
#N_add_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Agregar"}
"#;
        let prog = parse_program(src).expect("parse");
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "expected 0 diagnostics, got: {:?}", rep.diagnostics);

        let sim_args = json!({
            "steps": [
                { "tap": "#N_add" }
            ],
            "assert": {
                "#C_comida": 75.0,
                "#C_comida_n": 2,
                "#C_simbolo": "€",
                "#C_fijos_ef": 120.0,
                "#C_pct": 75.0,
                "#C_tope": 50.0
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim failed: {sim_res}");
        assert_eq!(sim_res["ok"], json!(true));

        // Verify invalid shadow value is rejected statically
        let bad_shadow = r#"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_card}
#N_card:FLEX[dir:v, justify:s, align:st, gap:8, shadow:huge]{}
"#;
        let bad_prog = parse_program(bad_shadow).unwrap();
        let bad_rep = check_program(&bad_prog, &reg);
        assert!(!bad_rep.ok);
        assert!(bad_rep.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH"));

        // Verify MCP `aion_sim` schema declares `steps.items`
        let tools_req = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{}}\n";
        let mut out_buf = Vec::new();
        crate::mcp::serve_mcp_stdio(std::io::Cursor::new(tools_req.as_bytes()), &mut out_buf, &reg)
            .unwrap();
        let tools_resp = String::from_utf8(out_buf).unwrap();
        let tools_val: Value = serde_json::from_str(tools_resp.trim()).unwrap();
        let sim_tool = tools_val["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "aion_sim")
            .unwrap();
        assert_eq!(
            sim_tool["inputSchema"]["properties"]["steps"]["items"]["type"],
            json!("object")
        );

        // Verify Web bundle expands #CMP / #USE "aion/ui", initializes #C_* in signals,
        // and emits recomputeComputedSignals + block/RUN action support in index.html
        let ui_src = r#"
#USE "aion/ui"
#S_count:i32 = 2
#C_double:i32 = #S_count * 2
#ACT_inc { #S_count = #S_count + 1; TOAST("OK") }
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:v, justify:s, align:st, gap:12]{#N_stat, #N_btn}
#N_stat:UiStatCard[label:"Doble", value:"{#C_double}"]
#N_btn:UiBtn[label:"Sumar"] @tap->RUN(#ACT_inc)
"#;
        let ui_prog = parse_program_with_stdlib(ui_src).unwrap();
        let out_dir = std::env::temp_dir().join(format!(
            "aion_web_cmp_c_act_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out_dir);
        let res = crate::web_build::build_web_bundle(
            &ui_prog,
            &crate::web_build::WebBuildOptions {
                out_dir: out_dir.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(res.ok);
        let bundle_json: Value =
            serde_json::from_str(&fs::read_to_string(out_dir.join("aion_bundle.json")).unwrap())
                .unwrap();
        // #CMP nodes must be expanded (zero raw UiStatCard/UiBtn widgets in bundle)
        let nodes = bundle_json["program"]["nodes"].as_array().unwrap();
        assert!(
            !nodes.iter().any(|n| n["kind"]["node_type"] == "component"),
            "bundle must not contain unexpanded #CMP definitions"
        );
        assert!(
            !nodes.iter().any(|n| n["kind"]["widget"] == "UiStatCard"),
            "bundle must not contain unexpanded UiStatCard instance"
        );
        // Initial #C_double value must be populated in bundle.signals
        assert_eq!(bundle_json["signals"]["#C_double"], json!(4));
        // Generated index.html must support recomputeComputedSignals, block, and RUN
        let html = fs::read_to_string(out_dir.join("index.html")).unwrap();
        assert!(html.contains("function recomputeComputedSignals()"));
        assert!(html.contains("act.action_kind === 'block'"));
        assert!(html.contains("act.name === 'RUN'"));
        assert!(html.contains("cn === 'FILTER_CONTAINS'"));
        assert!(html.contains("cn === 'SORT_BY'"));
        let _ = fs::remove_dir_all(&out_dir);

        // Verify FILTER, FILTER_CONTAINS, SORT_BY, ABS/FLOOR/CEIL, TO_*, and UI text parity (TRIM/LOWER/UPPER/LEN/CONTAINS)
        let util_src = r#"
#M_Item:Item{title:str, cat:str, price:f64}
#S_items:list<#M_Item> = []
#S_query:str = "  café  "
#S_num_str:str = "42.7"
#C_clean_q:str = LOWER(TRIM(#S_query))
#C_upper_q:str = UPPER(TRIM(#S_query))
#C_has_q:bool = LEN(TRIM(#S_query)) > 0 && CONTAINS(#C_clean_q, "caf")
#C_filtered:list<#M_Item> = FILTER(#S_items, "cat", "Food")
#C_searched:list<#M_Item> = FILTER_CONTAINS(#S_items, "title", #S_query)
#C_sorted:list<#M_Item> = SORT_BY(#C_filtered, "price", "desc")
#C_filtered_n:i32 = COUNT(#C_filtered)
#C_searched_n:i32 = COUNT(#C_searched)
#C_abs:f64 = ABS(-15.5)
#C_floor:f64 = FLOOR(42.7)
#C_ceil:f64 = CEIL(42.1)
#C_int:i32 = TO_INT(#S_num_str)
#C_flt:f64 = TO_FLOAT(#S_num_str)
#C_str:str = TO_STR(#C_int)

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:v, justify:s, align:st, gap:8]{#N_lbl, #N_add}
#N_lbl:TXT[size:14, weight:600, color:#0F172A]{"{#C_upper_q} {#C_str}"}
#N_add:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_add_t} @tap->PUSH(#S_items, {title:"Café Latte", cat:"Food", price:4.5}) @tap->PUSH(#S_items, {title:"Libro", cat:"Books", price:20.0}) @tap->PUSH(#S_items, {title:"Té Verde", cat:"Food", price:9.0})
#N_add_t:TXT[size:14, weight:600, color:#FFFFFF]{"Cargar"}
"#;
        let util_prog = parse_program(util_src).expect("parse util_src");
        let util_rep = check_program(&util_prog, &reg);
        assert!(util_rep.ok, "expected 0 diagnostics, got: {:?}", util_rep.diagnostics);
        let util_sim = json!({
            "steps": [{ "tap": "#N_add" }],
            "assert": {
                "#C_clean_q": "café",
                "#C_upper_q": "CAFÉ",
                "#C_has_q": true,
                "#C_filtered_n": 2,
                "#C_searched_n": 1,
                "#C_abs": 15.5,
                "#C_floor": 42.0,
                "#C_ceil": 43.0,
                "#C_int": 42,
                "#C_flt": 42.7,
                "#C_str": "42"
            }
        });
        let (u_res, u_err) = crate::sim::run_sim(&util_prog, &util_sim).expect("sim ok");
        assert!(!u_err, "util sim failed: {u_res}");
        assert_eq!(u_res["ok"], json!(true));
        // Verify SORT_BY desc put 9.0 before 4.5
        let sorted_arr = u_res["signals"]["#C_sorted"].as_array().unwrap();
        assert_eq!(sorted_arr[0]["price"], json!(9.0));
        assert_eq!(sorted_arr[1]["price"], json!(4.5));
    }

    #[test]
    fn client_sqlite_works_in_checker_sim_android_and_ios() {
        let src = r#"
#EXT:db = "aion/sqlite@1.0"
#USE "aion/ui"

#M_Mov:Mov{id:i32, cat:str, monto:f64}
#S_movs:list<#M_Mov> = []
#S_cat:str = "Comida"
#S_monto:f64 = 45.5
#C_total:f64 = SUM(#S_movs, "monto")
#C_count:i32 = COUNT(#S_movs)

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col} @init->{ db.open("budget.db"); db.exec("CREATE TABLE IF NOT EXISTS movs (id INTEGER PRIMARY KEY AUTOINCREMENT, cat TEXT, monto REAL)", []); #S_movs = db.query("SELECT id, cat, monto FROM movs ORDER BY id DESC", []) }
#N_col:FLEX[dir:v, justify:s, align:st, gap:12]{#N_lbl, #N_add, #N_del}
#N_lbl:TXT[size:16, weight:700, color:#0F172A]{"Total: {#C_total} ({#C_count})"}
#N_add:UiBtn[label:"Guardar"] @tap->{ db.exec("INSERT INTO movs (cat, monto) VALUES (?, ?)", [#S_cat, #S_monto]); #S_movs = db.query("SELECT id, cat, monto FROM movs ORDER BY id DESC", []) }
#N_del:UiBtnOutlined[label:"Limpiar"] @tap->{ db.exec("DELETE FROM movs WHERE cat = ?", ["Comida"]); #S_movs = db.query("SELECT id, cat, monto FROM movs ORDER BY id DESC", []) }
"#;
        let prog = parse_program_with_stdlib(src).expect("parse client sqlite app");
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "expected 0 diagnostics, got: {:?}", rep.diagnostics);

        // 1. Live in-memory SQLite execution inside aion_sim
        let sim_args = json!({
            "steps": [
                { "event": "init" },
                { "tap": "#N_add" },
                { "set": "#S_monto", "value": 54.5 },
                { "tap": "#N_add" }
            ],
            "assert": {
                "#C_count": 2,
                "#C_total": 100.0
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim failed: {sim_res}");
        assert_eq!(sim_res["ok"], json!(true));

        // 2. Verify DELETE also updates queried rows
        let sim_del = json!({
            "steps": [
                { "event": "init" },
                { "tap": "#N_add" },
                { "tap": "#N_del" }
            ],
            "assert": {
                "#C_count": 0,
                "#C_total": 0.0
            }
        });
        let (del_res, del_err) = crate::sim::run_sim(&prog, &sim_del).expect("sim del ok");
        assert!(!del_err, "sim del failed: {del_res}");
        assert_eq!(del_res["ok"], json!(true));

        // 3. Verify Android native SQLiteDatabase runtime generation
        let android_dir = std::env::temp_dir().join(format!(
            "aion_android_sqlite_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&android_dir);
        let a_res = crate::android::build_android_aab(
            &prog,
            &crate::android::AndroidBuildOptions {
                out_dir: android_dir.clone(),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(a_res.ok);
        let main_java = fs::read_to_string(
            android_dir.join("app/src/main/java/com/aion/app/MainActivity.java"),
        )
        .unwrap();
        assert!(main_java.contains("import android.database.sqlite.SQLiteDatabase;"));
        assert!(main_java.contains("private Object invokeSqlite("));
        let _ = fs::remove_dir_all(&android_dir);

        // 4. Verify iOS native SQLite3 SwiftUI runtime generation
        let ios_dir = std::env::temp_dir().join(format!(
            "aion_ios_sqlite_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&ios_dir);
        let i_res = crate::ios::build_ios_app(
            &prog,
            &crate::ios::IosBuildOptions {
                out_dir: ios_dir.clone(),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(i_res.ok);
        let swift_app =
            fs::read_to_string(ios_dir.join("AionApp/AionApp.swift")).unwrap();
        assert!(swift_app.contains("import SQLite3"));
        assert!(swift_app.contains("private func invokeSqlite("));
        let _ = fs::remove_dir_all(&ios_dir);
    }

    #[test]
    fn android_and_ios_parity_with_web_and_aion_ui_stdlib() {
        let src = r##"
#USE "aion/ui"
#M_Gasto:Gasto{id:str, cat:str, monto:f64}

#S_presupuesto:f64 = 1000.0
#S_moneda:str = "MXN"
#S_bloqueado:bool = false
#S_modal_open:bool = false
#S_gastos:list<#M_Gasto> = [{id:"g1", cat:"comida", monto:250.0}]

#C_gastado:f64 = SUM(#S_gastos, "monto")
#C_disponible:f64 = #S_presupuesto - #C_gastado
#C_simbolo:str = #S_moneda == "MXN" ? "$" : "US$"
#C_alerta:bool = !#S_bloqueado && #C_disponible < 300.0
#C_status_color:str = #C_alerta ? "#DC2626" : "#16A34A"

#ACT_reset {
  #S_gastos = [];
  #S_modal_open = false;
  #S_bloqueado = false
}

#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:#F8FAFC]{#N_shell}
#N_shell:FLEX[dir:col, justify:start, align:stretch, gap:12, scroll:true]{#N_bar, #N_body, #N_dlg}
#N_bar:UiAppBar[title:"Finanzas {#C_simbolo}"]{#N_badge}
#N_badge:UiBadge[label:"Activo", bg:#C_status_color, color:#FFFFFF]
#N_body:FLEX[dir:col, justify:start, align:stretch, gap:12, pad:16, scroll:true]{#N_stats, #N_warn_box, #N_card}
#N_stats:FLEX[dir:row, justify:start, align:center, gap:12, h:88, wrap:true]{#N_stat_disp}
#N_stat_disp:UiStatCard[label:"Disponible", value:"{#C_simbolo}{#C_disponible}", accent:#C_status_color]
#N_warn_box:FLEX[dir:row, justify:center, align:center, gap:8, pad:10, bg:#FEE2E2, border:#C_status_color, r:10, h:44, visible:#C_alerta]{#N_warn_txt}
#N_warn_txt:TXT[size:13, weight:600, color:#C_status_color]{"Saldo bajo"}
#N_card:UiCard[title:"Acciones", h:220]{#N_btn_add, #N_btn_reset}
#N_btn_add:UiBtn[label:"Gastar 600", bg:#C_status_color] @tap if !#S_bloqueado -> { PUSH(#S_gastos, {id:"g2", cat:"comida", monto:600.0}); #S_modal_open = true }
#N_btn_reset:UiBtnOutlined[label:"Reiniciar"] @tap -> RUN(#ACT_reset)
#N_dlg:UiDialog[open:#S_modal_open, title:"Confirmado"]{#N_dlg_ok}
#N_dlg_ok:UiBtn[label:"Cerrar"] @tap -> #S_modal_open = false
"##;
        let prog = parse_program_with_stdlib(src).expect("parse aion/ui parity app");
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "check failed: {}", rep.to_json_pretty().unwrap());
        assert_eq!(rep.warning_count, 0, "expected 0 warnings: {}", rep.to_json_pretty().unwrap());

        // Verify headless simulation of all 6 features
        let sim_args = json!({
            "steps": [
                { "tap": "#N_btn_add" }
            ],
            "assert": {
                "#C_gastado": 850.0,
                "#C_disponible": 150.0,
                "#C_alerta": true,
                "#C_status_color": "#DC2626",
                "#S_modal_open": true
            }
        });
        let (sim_res, sim_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim add");
        assert!(!sim_err, "sim add failed: {sim_res}");

        let sim_reset = json!({
            "steps": [
                { "tap": "#N_btn_add" },
                { "tap": "#N_btn_reset" }
            ],
            "assert": {
                "#C_gastado": 0.0,
                "#C_disponible": 1000.0,
                "#C_alerta": false,
                "#C_status_color": "#16A34A",
                "#S_modal_open": false
            }
        });
        let (rst_res, rst_err) = crate::sim::run_sim(&prog, &sim_reset).expect("sim reset");
        assert!(!rst_err, "sim reset failed: {rst_res}");

        // Generate Android project and verify all 6 parity mechanisms in bundle + MainActivity.java
        let android_dir = std::env::temp_dir().join(format!(
            "aion_android_parity_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&android_dir);
        let a_res = crate::android::build_android_aab(
            &prog,
            &crate::android::AndroidBuildOptions {
                out_dir: android_dir.clone(),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(a_res.ok);
        let a_bundle: Value = serde_json::from_str(
            &fs::read_to_string(&a_res.bundle_json_path).unwrap(),
        )
        .unwrap();
        assert_eq!(a_bundle["signals"]["#C_disponible"], json!(750.0));
        assert_eq!(a_bundle["signals"]["#C_status_color"], json!("#16A34A"));
        let main_java = fs::read_to_string(
            android_dir.join("app/src/main/java/com/aion/app/MainActivity.java"),
        )
        .unwrap();
        for needle in [
            "private void recomputeComputedSignals()",
            "private void expandActionList(",
            "private void runActionChain(",
            "if (\"ternary\".equals(k))",
            "if (\"not\".equals(k))",
            "private boolean isSingleNodeVisibleProp(",
            "private String resolveColor(",
            "private static JSONObject getUiArgObj(",
            "private float effectiveElevationDp(",
        ] {
            assert!(main_java.contains(needle), "MainActivity.java missing `{needle}`");
        }
        let _ = fs::remove_dir_all(&android_dir);

        // Generate iOS project and verify all 6 parity mechanisms in bundle + AionApp.swift
        let ios_dir = std::env::temp_dir().join(format!(
            "aion_ios_parity_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&ios_dir);
        let i_res = crate::ios::build_ios_app(
            &prog,
            &crate::ios::IosBuildOptions {
                out_dir: ios_dir.clone(),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(i_res.ok);
        let i_bundle: Value = serde_json::from_str(
            &fs::read_to_string(&i_res.bundle_json_path).unwrap(),
        )
        .unwrap();
        assert_eq!(i_bundle["signals"]["#C_disponible"], json!(750.0));
        assert_eq!(i_bundle["signals"]["#C_status_color"], json!("#16A34A"));
        let swift_app = fs::read_to_string(ios_dir.join("AionApp/AionApp.swift")).unwrap();
        for needle in [
            "func recomputeComputedSignals()",
            "private func expandActionList(",
            "private func runActionChain(",
            "case \"ternary\":",
            "case \"not\":",
            "func isSingleNodeVisibleProp(",
            "func resolveColor(",
            "func uiArgObj(",
            "case \"FLEX\":",
            "func aionShadow(",
        ] {
            assert!(swift_app.contains(needle), "AionApp.swift missing `{needle}`");
        }
        let _ = fs::remove_dir_all(&ios_dir);
    }

    #[test]
    fn auto_fix_converges_multiple_deterministic_errors_to_clean_program() {
        let reg = ExtRegistry::new();
        let broken = r##"
#CFG:ENV{PORT}
#SRV_api:REMOTE[url:"https://api.example.com"]
#API_ping:#SRV_api.GET["/ping"] OUT{ok:bool}
#FN_count() -> i32 {
  let n = 1
  n = n + 1
  let s = CFG.API_SECRET
  n -> RET
}
#S_ok:bool = false
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_card}
#N_card:FLEX[dir:col, background:#FFFFFF, gap:12, pad:12, r:10]{#N_ico, #N_btn}
#N_ico:ICON[size:24, color:#0F172A]{"serach"}
#N_btn:BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->CALL(#API_ping, {})=>#S_ok=res.ok
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Ping"}
"##;
        let res = crate::mcp::auto_fix_source(broken, None, &reg);
        assert!(
            res.applied_fixes >= 5,
            "expected at least 5 deterministic fixes, got: {}",
            res.applied_fixes
        );
        assert!(
            res.report.ok && res.report.error_count == 0,
            "expected auto_fix to converge to 0 errors, got: {:?}",
            res.report.diagnostics
        );
        let fixed = res.formatted_source.expect("formatted_source");
        assert!(fixed.contains("API_SECRET"), "got:\n{fixed}");
        assert!(fixed.contains("let mut n"), "got:\n{fixed}");
        assert!(fixed.contains("bg:#FFFFFF"), "got:\n{fixed}");
        assert!(fixed.contains("\"search\""), "got:\n{fixed}");
        assert!(fixed.contains("@err->TOAST"), "got:\n{fixed}");
    }

    #[test]
    fn docs_and_spec_stay_in_sync_with_compiler() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert!(root.join("schema.json").exists(), "schema.json must exist at repo root");
        assert!(!root.join("scehma.json").exists(), "obsolete typo scehma.json must not exist");
        assert!(!root.join("arquitecture.md").exists(), "obsolete draft arquitecture.md must not exist");

        let arch = fs::read_to_string(root.join("ARCHITECTURE.md")).expect("read ARCHITECTURE.md");
        let skill = fs::read_to_string(root.join(".agents/skills/aion-language/SKILL.md"))
            .expect("read SKILL.md");

        // All 16 frozen base primitives must be documented in both ARCHITECTURE.md and SKILL.md
        for w in aion_ast::spec::BASE_UI_WIDGETS {
            assert!(
                arch.contains(w.name),
                "ARCHITECTURE.md missing base primitive `{}`",
                w.name
            );
            assert!(
                skill.contains(w.name),
                "SKILL.md missing base primitive `{}`",
                w.name
            );
        }

        // All registered MCP tools must be documented in SKILL.md
        let reg = ExtRegistry::new();
        let tools_req = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{}}\n";
        let mut out_buf = Vec::new();
        crate::mcp::serve_mcp_stdio(
            std::io::Cursor::new(tools_req.as_bytes()),
            &mut out_buf,
            &reg,
        )
        .expect("tools/list response");
        let list_resp: Value =
            serde_json::from_str(String::from_utf8(out_buf).unwrap().trim()).unwrap();
        let tools = list_resp["result"]["tools"]
            .as_array()
            .expect("tools array");
        for t in tools {
            let name = t["name"].as_str().expect("tool name");
            assert!(
                skill.contains(name),
                "SKILL.md missing registered MCP tool `{name}`"
            );
        }

        // Regression guards against previously fixed doc drift
        assert!(
            !arch.contains("persistencia local automática"),
            "ARCHITECTURE.md must document opt-in @persist, not automatic persistence"
        );
        assert!(
            skill.contains("12-scenario") && !skill.contains("11-scenario"),
            "SKILL.md must reflect the 12 conformance scenarios"
        );
        assert!(
            skill.contains("UPDATE_WHERE") && skill.contains("REMOVE_WHERE"),
            "SKILL.md must document UPDATE_WHERE and REMOVE_WHERE"
        );
    }
}
>>>>>>> 5f1bc0f21ce799cb0f8afc52593a55ca128324b2
