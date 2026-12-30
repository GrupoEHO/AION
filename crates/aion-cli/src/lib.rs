#![recursion_limit = "256"]

pub mod android;
pub mod android_dev;
pub mod cache;
pub mod codegen_util;
pub mod conformance;
pub mod desktop;
pub mod embedded;
pub mod esp32;
pub mod ext_pkg;
pub mod import;
pub mod ios;
pub mod ios_dev;
pub mod lsp;
pub mod mcp;
pub mod migrate;
pub mod native_args;
pub mod preview;
pub mod query;
pub mod rt_build;
pub mod server_build;
pub mod sim;
pub mod test_runner;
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

/// Builds a minimal [`ExtRegistry`] containing only the 4 built-in SDK plugins
/// (`aion/crypto`, `aion/http`, `aion/fs`, `aion/sqlite`), without scanning host directories.
pub fn build_sdk_registry() -> Result<ExtRegistry, String> {
    let mut reg = ExtRegistry::new();
    reg.register_plugin(Arc::new(CryptoPlugin::new()))
        .map_err(|e| format!("failed to register crypto plugin: {e}"))?;
    reg.register_plugin(Arc::new(HttpPlugin::new()))
        .map_err(|e| format!("failed to register http plugin: {e}"))?;
    reg.register_plugin(Arc::new(FsPlugin::new()))
        .map_err(|e| format!("failed to register fs plugin: {e}"))?;
    reg.register_plugin(Arc::new(SqlitePlugin::new()))
        .map_err(|e| format!("failed to register sqlite plugin: {e}"))?;
    Ok(reg)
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

    // Auto-discover external WebAssembly plugins (global -> project-local -> explicit --ext-dir -> editable overrides).
    if let Some(gdir) = global_ext_dir() {
        let _ = reg.load_wasm_dir(&gdir);
    }
    let ldir = local_ext_dir();
    let _ = reg.load_wasm_dir(&ldir);
    if let Some(extra) = ext_dir {
        reg.load_wasm_dir(extra)?;
    }
    if let Ok(cwd) = std::env::current_dir() {
        for (_id, entry) in crate::ext_pkg::read_ext_overrides(&cwd) {
            let src_dir = PathBuf::from(&entry.source_dir);
            let manifest_path = src_dir.join("manifest.json");
            let wasm_path = src_dir.join("plugin.wasm");
            if manifest_path.is_file() {
                if wasm_path.is_file() {
                    if let Ok(plugin) = WasmExtPlugin::from_files(&manifest_path, &wasm_path) {
                        let _ = reg.register_plugin(Arc::new(plugin));
                        continue;
                    }
                }
                if let Ok(manifest) = aion_ext::ExtManifest::from_file(&manifest_path) {
                    let _ = reg.register_manifest(manifest);
                }
            }
        }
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
    let has_web = manifest
        .web
        .as_ref()
        .map(|w| !w.sources.is_empty() || w.entry.is_some())
        .unwrap_or(false);
    let has_android = manifest
        .android
        .as_ref()
        .map(|a| !a.sources.is_empty())
        .unwrap_or(false);
    let has_ios = manifest
        .ios
        .as_ref()
        .map(|i| !i.sources.is_empty())
        .unwrap_or(false);
    let has_rust = manifest
        .rust
        .as_ref()
        .map(|r| !r.sources.is_empty())
        .unwrap_or(false);
    let has_c = manifest
        .c
        .as_ref()
        .map(|c| !c.sources.is_empty() || !c.headers.is_empty())
        .unwrap_or(false);
    let has_manifest_only_ui = !manifest.widgets.is_empty() || !manifest.icons.is_empty();

    if !has_wasm
        && !has_web
        && !has_android
        && !has_ios
        && !has_rust
        && !has_c
        && !has_manifest_only_ui
    {
        return Err(format!(
            "missing plugin.wasm (and no web/android/ios/rust/c sources or widgets/icons declared in manifest.json) in {}",
            source_dir.display()
        ));
    }

    if has_wasm {
        // Validate manifest + compile WASM module + check ABI v1 exports before installing.
        let _ = WasmExtPlugin::from_files(&manifest_src, &wasm_src)?;
    }

    if let Some(web) = &manifest.web {
        for rel in &web.sources {
            let src_file = source_dir.join(rel);
            if !src_file.is_file() {
                return Err(format!(
                    "missing declared web source `{rel}` in {}",
                    source_dir.display()
                ));
            }
        }
        if let Some(entry) = &web.entry {
            let entry_file = source_dir.join(entry);
            if !entry_file.is_file() {
                return Err(format!(
                    "missing declared web entry `{entry}` in {}",
                    source_dir.display()
                ));
            }
        }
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
    if let Some(ios) = &manifest.ios {
        for rel in &ios.sources {
            let src_file = source_dir.join(rel);
            if !src_file.is_file() {
                return Err(format!(
                    "missing declared ios source `{rel}` in {}",
                    source_dir.display()
                ));
            }
        }
    }
    if let Some(rust) = &manifest.rust {
        for rel in &rust.sources {
            let src_file = source_dir.join(rel);
            if !src_file.is_file() {
                return Err(format!(
                    "missing declared rust source `{rel}` in {}",
                    source_dir.display()
                ));
            }
        }
    }
    if let Some(c) = &manifest.c {
        for rel in c.sources.iter().chain(c.headers.iter()) {
            let src_file = source_dir.join(rel);
            if !src_file.is_file() {
                return Err(format!(
                    "missing declared c source `{rel}` in {}",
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

    let copy_rel_files = |rels: &[String]| -> Result<Vec<String>, String> {
        let mut copied = Vec::new();
        for rel in rels {
            let src_file = source_dir.join(rel);
            let dst_file = dest_dir.join(rel);
            if let Some(parent) = dst_file.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
            }
            fs::copy(&src_file, &dst_file).map_err(|e| format!("failed to copy {rel}: {e}"))?;
            copied.push(rel.clone());
        }
        Ok(copied)
    };

    let copy_optional_rel_files = |rels: &[String]| -> Result<(), String> {
        for rel in rels {
            let src_file = source_dir.join(rel);
            if !src_file.is_file() {
                continue;
            }
            let dst_file = dest_dir.join(rel);
            if let Some(parent) = dst_file.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
            }
            fs::copy(&src_file, &dst_file).map_err(|e| format!("failed to copy {rel}: {e}"))?;
        }
        Ok(())
    };

    if let Some(web) = &manifest.web {
        let _ = copy_rel_files(&web.sources)?;
        if let Some(entry) = &web.entry {
            if !web.sources.contains(entry) {
                let _ = copy_rel_files(std::slice::from_ref(entry))?;
            }
        }
    }
    let copied_android_sources = if let Some(android) = &manifest.android {
        copy_optional_rel_files(&android.config_files)?;
        copy_rel_files(&android.sources)?
    } else {
        Vec::new()
    };
    if let Some(ios) = &manifest.ios {
        let _ = copy_rel_files(&ios.sources)?;
        copy_optional_rel_files(&ios.resources)?;
    }
    if let Some(rust) = &manifest.rust {
        let _ = copy_rel_files(&rust.sources)?;
    }
    if let Some(c) = &manifest.c {
        let _ = copy_rel_files(&c.sources)?;
        let _ = copy_rel_files(&c.headers)?;
    }

    let has_native = has_web || has_android || has_ios || has_rust || has_c;
    let backend = if has_wasm && has_native {
        "wasm+native-platform"
    } else if has_wasm {
        "wasm"
    } else if has_native {
        "native-platform"
    } else {
        "manifest-only"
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
#N_main:FLEX[dir:col, justify:center, align:center, gap:16, pad:20]{{#N_title, #N_count, #N_btn_inc}}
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
#[path = "lib_tests.rs"]
mod tests;
