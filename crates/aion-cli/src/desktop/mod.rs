mod ipc;
mod packaging;

use crate::codegen_util::xml_escape;
use ipc::generate_desktop_ipc_module;
use packaging::*;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aion_ast::{NodeKind, Program};
use aion_runtime_net::{write_bundled_binary, DesktopBundleConfig, ServerBundleInput};
use serde::{Deserialize, Serialize};

use crate::server_build::{
    collect_dir_files_recursive, collect_wasm_exts_for_program, current_host_triple,
    download_named_stub_to_cache, generate_embedded_server_module, has_local_http_backend,
    stubs_cache_dir, target_exe_suffix,
};
use crate::web_build::{build_web_bundle, WebBuildOptions};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DesktopPlatform {
    Auto,
    Windows,
    Macos,
    Linux,
}

impl Default for DesktopPlatform {
    fn default() -> Self {
        Self::Auto
    }
}

impl DesktopPlatform {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" | "" => Ok(Self::Auto),
            "windows" | "win" | "exe" => Ok(Self::Windows),
            "macos" | "mac" | "darwin" | "osx" => Ok(Self::Macos),
            "linux" => Ok(Self::Linux),
            other => Err(format!(
                "unsupported desktop platform `{other}` (expected auto, windows, macos, or linux)"
            )),
        }
    }

    pub fn resolve(self, target_triple: Option<&str>) -> Self {
        if let Some(t) = target_triple {
            let lower = t.to_ascii_lowercase();
            if lower.contains("windows") {
                return Self::Windows;
            }
            if lower.contains("apple-darwin") || lower.contains("macos") {
                return Self::Macos;
            }
            if lower.contains("linux") {
                return Self::Linux;
            }
        }
        match self {
            Self::Auto => {
                if cfg!(target_os = "windows") {
                    Self::Windows
                } else if cfg!(target_os = "macos") {
                    Self::Macos
                } else {
                    Self::Linux
                }
            }
            other => other,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Windows => "windows",
            Self::Macos => "macos",
            Self::Linux => "linux",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopBuildOptions {
    pub app_name: String,
    pub version_name: String,
    pub build_number: u32,
    pub aion_version: String,
    pub api_base_url: Option<String>,
    pub embed_backend: bool,
    pub platform: DesktopPlatform,
    pub target: Option<String>,
    pub width: u32,
    pub height: u32,
    pub min_width: Option<u32>,
    pub min_height: Option<u32>,
    pub resizable: bool,
    pub out_dir: PathBuf,
    pub debug: bool,
    pub generate_only: bool,
    pub offline: bool,
    pub codegen_rust: bool,
    pub stub_path: Option<PathBuf>,
    pub ext_dir: Option<PathBuf>,
    #[serde(default)]
    pub icon: Option<PathBuf>,
    #[serde(default)]
    pub installer: bool,
    #[serde(default)]
    pub sign_identity: Option<String>,
    #[serde(default)]
    pub bundle_id: Option<String>,
}

impl Default for DesktopBuildOptions {
    fn default() -> Self {
        Self {
            app_name: "AION App".to_string(),
            version_name: "0.1.0".to_string(),
            build_number: 1,
            aion_version: env!("CARGO_PKG_VERSION").to_string(),
            api_base_url: None,
            embed_backend: true,
            platform: DesktopPlatform::Auto,
            target: None,
            width: 1280,
            height: 820,
            min_width: Some(420),
            min_height: Some(520),
            resizable: true,
            out_dir: PathBuf::from("build/desktop"),
            debug: false,
            generate_only: false,
            offline: false,
            codegen_rust: false,
            stub_path: None,
            ext_dir: None,
            icon: None,
            installer: false,
            sign_identity: None,
            bundle_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DesktopBuildResult {
    pub ok: bool,
    pub platform: String,
    pub app_name: String,
    pub version: String,
    pub build_number: u32,
    pub mode: String,
    pub embedded_backend: bool,
    pub embedded_routes: usize,
    pub desktop_ipc: bool,
    pub project_dir: String,
    pub generate_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bundle_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installer_path: Option<String>,
    #[serde(default)]
    pub signed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binary_size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cargo_log: Option<String>,
}

pub(crate) fn sanitize_crate_name(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if (ch == '-' || ch == '_' || ch == ' ') && !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() || trimmed.chars().next().unwrap().is_ascii_digit() {
        format!("aion_app_{trimmed}")
    } else {
        trimmed
    }
}

pub(crate) fn sanitize_exe_stem(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if cleaned.is_empty() {
        "AionApp".to_string()
    } else {
        cleaned
    }
}

pub(crate) fn normalize_semver(ver: &str) -> String {
    let parts: Vec<&str> = ver.trim().split('.').collect();
    match parts.as_slice() {
        [maj] if maj.parse::<u32>().is_ok() => format!("{maj}.0.0"),
        [maj, min] if maj.parse::<u32>().is_ok() && min.parse::<u32>().is_ok() => {
            format!("{maj}.{min}.0")
        }
        [maj, min, pat]
            if maj.parse::<u32>().is_ok()
                && min.parse::<u32>().is_ok()
                && pat.parse::<u32>().is_ok() =>
        {
            format!("{maj}.{min}.{pat}")
        }
        _ => "0.1.0".to_string(),
    }
}


fn merge_cargo_dependencies(base: &[(&str, &str)], extra_toml: &str) -> String {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in base {
        map.insert((*k).to_string(), (*v).to_string());
    }
    for line in extra_toml.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            map.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    let mut out = String::new();
    for (k, v) in map {
        out.push_str(&format!("{k} = {v}\n"));
    }
    out
}

fn program_uses_ext(program: &Program, module_id: &str) -> bool {
    program.nodes.iter().any(|n| match &n.kind {
        NodeKind::Ext(ext) => ext.module_id == module_id,
        _ => false,
    })
}

/// Generates a self-contained native desktop application project (Windows, macOS, or Linux)
/// using Rust + `tao` + `wry` (system WebView) and optionally embeds the compiled AION `#SRV`/`#API`
/// backend (`axum` + `tokio` + `aion/sqlite` + `aion/fs` + native `#EXT` plugins) in-process for
/// 100% local-first desktop execution.
fn resolve_desktop_target_triple(platform: DesktopPlatform, target: Option<&str>) -> String {
    if let Some(t) = target {
        return t.to_string();
    }
    match platform {
        DesktopPlatform::Windows => "x86_64-pc-windows-msvc".to_string(),
        DesktopPlatform::Macos => "aarch64-apple-darwin".to_string(),
        DesktopPlatform::Linux => "x86_64-unknown-linux-gnu".to_string(),
        DesktopPlatform::Auto => current_host_triple().to_string(),
    }
}

fn resolve_desktop_stub(
    opts: &DesktopBuildOptions,
    resolved_platform: DesktopPlatform,
) -> Result<PathBuf, String> {
    if let Some(ref p) = opts.stub_path {
        if p.is_file() {
            return Ok(p.clone());
        }
        return Err(format!("specified --stub `{}` does not exist", p.display()));
    }
    if let Ok(env_stub) = std::env::var("AION_DESKTOP_STUB") {
        let p = PathBuf::from(env_stub.trim());
        if p.is_file() {
            return Ok(p);
        }
    }

    let target_name = resolve_desktop_target_triple(resolved_platform, opts.target.as_deref());
    let suffix = target_exe_suffix(Some(&target_name));

    let cached_candidate = stubs_cache_dir()
        .map(|cache| cache.join(format!("aion-desktop-stub-{target_name}{suffix}")));
    if let Some(ref candidate) = cached_candidate {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }

    if target_name.eq_ignore_ascii_case(current_host_triple()) {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let sibling = dir.join(format!("aion-desktop-stub{suffix}"));
                if sibling.is_file() {
                    return Ok(sibling);
                }
            }
        }
    }

    if !opts.offline {
        if let Some(ref dest) = cached_candidate {
            if let Ok(downloaded) =
                download_named_stub_to_cache("aion-desktop-stub", &target_name, suffix, dest)
            {
                return Ok(downloaded);
            }
        }
    }

    let expected = cached_candidate
        .map(|c| c.display().to_string())
        .unwrap_or_else(|| format!("~/.aion/stubs/aion-desktop-stub-{target_name}{suffix}"));
    Err(format!(
        "no prebuilt desktop stub found for target `{target_name}`. Place `aion-desktop-stub-{target_name}{suffix}` at `{expected}`, pass `--stub <path>`, or use `--codegen-rust`."
    ))
}

/// Packages a cross-platform AION desktop app directly into a standalone executable via `AIONBIN1`
/// using a prebuilt `aion-desktop-stub`, requiring zero `rustc` or `cargo` on the build machine.
pub fn build_desktop_standalone(
    program: &Program,
    opts: &DesktopBuildOptions,
) -> Result<DesktopBuildResult, String> {
    let resolved_platform = opts.platform.resolve(opts.target.as_deref());
    let stub = resolve_desktop_stub(opts, resolved_platform)?;
    let target_name = resolve_desktop_target_triple(resolved_platform, opts.target.as_deref());
    let suffix = target_exe_suffix(Some(&target_name));
    let exe_stem = sanitize_exe_stem(&opts.app_name);
    let bin_path = opts.out_dir.join(format!("{exe_stem}{suffix}"));

    let uniq = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_web_dir = std::env::temp_dir().join(format!("aion_desktop_web_{uniq}"));
    let use_wasm = should_use_wasm_for_desktop(false);
    let web_opts = WebBuildOptions {
        app_name: opts.app_name.clone(),
        version_name: opts.version_name.clone(),
        build_number: opts.build_number,
        aion_version: opts.aion_version.clone(),
        api_base_url: opts.api_base_url.clone(),
        out_dir: tmp_web_dir.clone(),
        release: !opts.debug,
        wasm: use_wasm,
        ..Default::default()
    };
    build_web_bundle(program, &web_opts)?;
    let mut web_assets = Vec::new();
    let web_root = if tmp_web_dir.join("public").is_dir() {
        tmp_web_dir.join("public")
    } else {
        tmp_web_dir.clone()
    };
    collect_dir_files_recursive(&web_root, &web_root, &mut web_assets)?;
    let project_meta = crate::web_build::ProjectMeta::load_from_dir(Path::new("."));
    if tmp_web_dir.join("modules").is_dir()
        && project_meta.deferred_modules.policy_for("desktop") == "embedded"
    {
        collect_dir_files_recursive(&tmp_web_dir.join("modules"), &tmp_web_dir, &mut web_assets)?;
    }
    let _ = fs::remove_dir_all(&tmp_web_dir);

    let wasm_exts = collect_wasm_exts_for_program(program, opts.ext_dir.as_deref())?;
    let should_embed =
        opts.embed_backend && opts.api_base_url.is_none() && has_local_http_backend(program);
    let embedded_routes = if should_embed {
        program
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Api(_)))
            .count()
    } else {
        0
    };

    let bundle_input = ServerBundleInput {
        app_name: opts.app_name.clone(),
        version: format!("{}+{}", opts.version_name, opts.build_number),
        default_mode: Some(if opts.debug { "debug" } else { "prod" }.to_string()),
        desktop: Some(DesktopBundleConfig {
            title: opts.app_name.clone(),
            width: opts.width,
            height: opts.height,
            min_width: opts.min_width,
            min_height: opts.min_height,
            resizable: opts.resizable,
            embed_backend: should_embed,
            api_base_url: opts.api_base_url.clone(),
        }),
        program: program.clone(),
        wasm_exts,
        web_assets,
    };

    let info = write_bundled_binary(&stub, &bin_path, &bundle_input)?;

    let (bundle_path, installer_path, signed) = package_desktop_artifacts(
        resolved_platform,
        &opts.out_dir,
        &bin_path,
        opts,
    )?;

    Ok(DesktopBuildResult {
        ok: true,
        platform: resolved_platform.as_str().to_string(),
        app_name: opts.app_name.clone(),
        version: opts.version_name.clone(),
        build_number: opts.build_number,
        mode: if opts.debug { "debug" } else { "release" }.to_string(),
        embedded_backend: should_embed,
        embedded_routes,
        desktop_ipc: program_uses_ext(program, "aion/desktop")
            || program_uses_ext(program, "aion/fs")
            || program_uses_ext(program, "aion/sqlite")
            || program_uses_ext(program, "aion/pdf")
            || program_uses_ext(program, "aion/offline"),
        project_dir: opts.out_dir.display().to_string(),
        generate_only: false,
        binary_path: Some(bin_path.display().to_string()),
        bundle_path,
        installer_path,
        signed,
        binary_size_bytes: Some(info.total_size),
        cargo_log: None,
    })
}

pub fn build_desktop_app(
    program: &Program,
    opts: &DesktopBuildOptions,
) -> Result<DesktopBuildResult, String> {
    if !opts.generate_only && !opts.codegen_rust {
        return build_desktop_standalone(program, opts);
    }
    let resolved_platform = opts.platform.resolve(opts.target.as_deref());
    let project_dir = &opts.out_dir;
    let assets_dir = project_dir.join("assets");
    let src_dir = project_dir.join("src");
    fs::create_dir_all(&src_dir)
        .map_err(|e| format!("failed to create {}: {e}", src_dir.display()))?;

    // 1. Generate the full AION static web bundle (all 16 primitives + icons + bundle JSON) into assets/.
    let use_wasm = should_use_wasm_for_desktop(opts.generate_only);
    let web_opts = WebBuildOptions {
        app_name: opts.app_name.clone(),
        version_name: opts.version_name.clone(),
        build_number: opts.build_number,
        aion_version: opts.aion_version.clone(),
        api_base_url: opts.api_base_url.clone(),
        out_dir: assets_dir.clone(),
        release: !opts.debug,
        wasm: use_wasm,
        ..Default::default()
    };
    build_web_bundle(program, &web_opts)?;
    if assets_dir.join("public").is_dir() {
        let pub_dir = assets_dir.join("public");
        if let Ok(entries) = fs::read_dir(&pub_dir) {
            for ent in entries.flatten() {
                let dst = assets_dir.join(ent.file_name());
                let _ = fs::rename(ent.path(), dst);
            }
        }
        let _ = fs::remove_dir_all(&pub_dir);
        if assets_dir.join("core.bundle.json").is_file()
            && !assets_dir.join("aion_bundle.json").is_file()
        {
            let _ = fs::copy(
                assets_dir.join("core.bundle.json"),
                assets_dir.join("aion_bundle.json"),
            );
        }
        let project_meta = crate::web_build::ProjectMeta::load_from_dir(Path::new("."));
        if project_meta.deferred_modules.policy_for("desktop") != "embedded" {
            let _ = fs::remove_dir_all(assets_dir.join("modules"));
        }
    }

    // 2. Optionally compile local `#SRV` + `#API` endpoints into an embedded Rust module.
    let should_embed =
        opts.embed_backend && opts.api_base_url.is_none() && has_local_http_backend(program);
    let embedded = if should_embed {
        Some(generate_embedded_server_module(
            program,
            opts.ext_dir.as_ref(),
        )?)
    } else {
        None
    };

    let embedded_backend = embedded.is_some();
    let embedded_routes = embedded.as_ref().map(|e| e.routes).unwrap_or(0);

    if let Some(ref emb) = embedded {
        fs::write(src_dir.join("embedded_server.rs"), &emb.module_rs)
            .map_err(|e| format!("failed to write src/embedded_server.rs: {e}"))?;
        if !emb.extra_files.is_empty() {
            let sub_dir = src_dir.join("embedded_server");
            fs::create_dir_all(&sub_dir)
                .map_err(|e| format!("failed to create {}: {e}", sub_dir.display()))?;
            for (rel, content) in &emb.extra_files {
                let target_path = sub_dir.join(rel);
                if let Some(parent) = target_path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
                }
                fs::write(&target_path, content)
                    .map_err(|e| format!("failed to write {}: {e}", target_path.display()))?;
            }
        }
    }

    let crate_name = sanitize_crate_name(&opts.app_name);
    let exe_stem = sanitize_exe_stem(&opts.app_name);
    let semver = normalize_semver(&opts.version_name);
    let mode = if opts.debug { "debug" } else { "release" };

    let has_desktop_ext = program_uses_ext(program, "aion/desktop");
    let has_fs_ext = program_uses_ext(program, "aion/fs");
    let has_sqlite_ext = program_uses_ext(program, "aion/sqlite");
    let has_pdf_ext = program_uses_ext(program, "aion/pdf");
    let has_offline_ext = program_uses_ext(program, "aion/offline");
    let desktop_ipc = has_desktop_ext || has_fs_ext || has_sqlite_ext || has_pdf_ext || has_offline_ext;

    if desktop_ipc {
        let ipc_rs = generate_desktop_ipc_module(
            has_desktop_ext,
            has_fs_ext,
            has_sqlite_ext,
            has_pdf_ext,
            has_offline_ext,
        );
        fs::write(src_dir.join("desktop_ipc.rs"), ipc_rs)
            .map_err(|e| format!("failed to write src/desktop_ipc.rs: {e}"))?;
    }

    // 3. Write standalone Cargo.toml with `[workspace]` isolation and deduplicated dependencies.
    let mut base_deps: Vec<(&str, &str)> = vec![
        ("tao", "\"0.30\""),
        ("wry", "\"0.47\""),
        ("serde_json", "\"1.0\""),
        ("rfd", "\"0.15\""),
    ];
    if desktop_ipc {
        base_deps.push(("serde", "{ version = \"1.0\", features = [\"derive\"] }"));
        base_deps.push(("getrandom", "\"0.2\""));
    }
    if has_sqlite_ext && desktop_ipc {
        base_deps.push((
            "rusqlite",
            "{ version = \"0.32\", features = [\"bundled\"] }",
        ));
    }
    let extra_deps = embedded
        .as_ref()
        .map(|e| e.dependencies_toml.as_str())
        .unwrap_or("");
    let merged_deps = merge_cargo_dependencies(&base_deps, extra_deps);
    let macos_menu_deps = if resolved_platform == DesktopPlatform::Macos {
        "\n[target.'cfg(target_os = \"macos\")'.dependencies]\ncocoa = \"0.26\"\nobjc = \"0.2\"\n"
    } else {
        ""
    };
    let mut win_icon_build_deps = String::new();
    if resolved_platform == DesktopPlatform::Windows {
        if let Some(ref icon_path) = opts.icon {
            let resolved_icon = if icon_path.is_file() {
                Some(icon_path.clone())
            } else {
                std::env::current_dir()
                    .ok()
                    .map(|c| c.join(icon_path))
                    .filter(|p| p.is_file())
            };
            if let Some(src_icon) = resolved_icon {
                let is_ico = src_icon
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("ico"));
                if is_ico {
                    let dst_ico = assets_dir.join("AppIcon.ico");
                    let _ = fs::copy(&src_icon, &dst_ico);
                    win_icon_build_deps.push_str(
                        "\n[target.'cfg(windows)'.build-dependencies]\nwinresource = \"0.1\"\n",
                    );
                    let build_rs = r#"fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/AppIcon.ico");
        let _ = res.compile();
    }
}
"#;
                    fs::write(project_dir.join("build.rs"), build_rs)
                        .map_err(|e| format!("failed to write build.rs: {e}"))?;
                }
            }
        }
    }

    let cargo_toml = format!(
        r#"[workspace]

[package]
name = "{crate_name}"
version = "{semver}"
edition = "2021"

[dependencies]
{merged_deps}{win_icon_build_deps}{macos_menu_deps}
[profile.release]
opt-level = "s"
lto = true
codegen-units = 1
strip = true
"#
    );
    fs::write(project_dir.join("Cargo.toml"), cargo_toml)
        .map_err(|e| format!("failed to write Cargo.toml: {e}"))?;

    // 4. Write cross-platform src/main.rs (Windows WebView2, macOS WKWebView, Linux WebKitGTK).
    let escaped_title = opts.app_name.replace('\\', "\\\\").replace('"', "\\\"");
    let width = opts.width.max(390) as f64;
    let height = opts.height.max(500) as f64;
    let min_size_chain = match (opts.min_width, opts.min_height) {
        (Some(mw), Some(mh)) => format!(
            "\n        .with_min_inner_size(LogicalSize::new({:.1}, {:.1}))",
            mw.max(320) as f64,
            mh.max(360) as f64
        ),
        _ => String::new(),
    };
    let resizable_lit = if opts.resizable { "true" } else { "false" };

    let mut mod_decls = String::new();
    if embedded_backend {
        mod_decls.push_str("mod embedded_server;\n");
    }
    if desktop_ipc {
        mod_decls.push_str("mod desktop_ipc;\n");
    }
    if !mod_decls.is_empty() {
        mod_decls.push('\n');
    }

    let event_loop_imports = if desktop_ipc {
        "use tao::event_loop::{ControlFlow, EventLoopBuilder};"
    } else {
        "use tao::event_loop::{ControlFlow, EventLoop};"
    };

    let mut startup_lines = String::new();
    if embedded_backend || desktop_ipc {
        startup_lines.push_str("    let mut init_script = String::new();\n");
    }
    if embedded_backend {
        startup_lines.push_str(
            "    let api_port = embedded_server::start_embedded_server();\n    init_script.push_str(&format!(\"window.__AION_API_BASE_URL__ = \\\"http://127.0.0.1:{api_port}\\\";\\n\"));\n",
        );
    }
    if desktop_ipc {
        startup_lines.push_str(
            r#"    let event_loop = EventLoopBuilder::<desktop_ipc::DesktopUserEvent>::with_user_event().build();
    let granted_paths = std::sync::Arc::new(std::sync::Mutex::new(std::collections::BTreeSet::new()));
    let (ipc_port, ipc_token) = desktop_ipc::start_desktop_ipc(event_loop.create_proxy(), granted_paths.clone());
    init_script.push_str(&format!("window.__AION_DESKTOP_IPC__ = {{ url: \"http://127.0.0.1:{ipc_port}/__aion/ext\", token: \"{ipc_token}\" }};\n"));
"#,
        );
    } else {
        startup_lines.push_str("    let event_loop = EventLoop::new();\n");
    }

    let init_script_chain = if embedded_backend || desktop_ipc {
        "\n        .with_initialization_script(&init_script)"
    } else {
        ""
    };

    let event_loop_handler = if desktop_ipc {
        r#"    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent {
                event: WindowEvent::DroppedFile(path),
                ..
            } => {
                if let Ok(mut g) = granted_paths.lock() {
                    g.insert(path.clone());
                }
                let p_json = serde_json::to_string(&path.to_string_lossy().to_string()).unwrap_or_else(|_| "\"\"".to_string());
                let js = format!("window.dispatchEvent(new CustomEvent('aion:file-drop', {{ detail: {{ path: {p_json} }} }}));");
                let _ = webview.evaluate_script(&js);
            }
            Event::UserEvent(user_ev) => {
                desktop_ipc::handle_user_event(user_ev, &window, control_flow, &granted_paths);
            }
            _ => {}
        }
    });"#
    } else {
        r#"    let _ = &webview;
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control_flow = ControlFlow::Exit;
        }
    });"#
    };

    let has_wasm_pkg = assets_dir.join("pkg/aion_web_wasm.js").is_file()
        && assets_dir.join("pkg/aion_web_wasm_bg.wasm").is_file();
    let wasm_consts = if has_wasm_pkg {
        "const WASM_JS: &[u8] = include_bytes!(\"../assets/pkg/aion_web_wasm.js\");\nconst WASM_BG: &[u8] = include_bytes!(\"../assets/pkg/aion_web_wasm_bg.wasm\");\n"
    } else {
        ""
    };
    let wasm_routes = if has_wasm_pkg {
        "                \"/pkg/aion_web_wasm.js\" => (\"application/javascript; charset=utf-8\", WASM_JS),\n                \"/pkg/aion_web_wasm_bg.wasm\" => (\"application/wasm\", WASM_BG),\n"
    } else {
        ""
    };

    // Recursively embed all files under assets/ext/** with proper MIME types so web #EXT modules
    // (e.g. /ext/aion/csv/1.0.0/web/index.js) load cleanly instead of hitting the index.html fallback.
    let mut ext_files: Vec<(String, String)> = Vec::new();
    fn collect_ext_files(dir: &Path, assets_root: &Path, out: &mut Vec<(String, String)>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut sorted: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        sorted.sort();
        for p in sorted {
            if p.is_dir() {
                collect_ext_files(&p, assets_root, out);
            } else if p.is_file() {
                if let Ok(rel) = p.strip_prefix(assets_root) {
                    let rel_posix = rel
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().to_string())
                        .collect::<Vec<_>>()
                        .join("/");
                    out.push((format!("/{rel_posix}"), rel_posix));
                }
            }
        }
    }
    let ext_assets_dir = assets_dir.join("ext");
    if ext_assets_dir.is_dir() {
        collect_ext_files(&ext_assets_dir, &assets_dir, &mut ext_files);
    }
    let mut ext_consts = String::new();
    let mut ext_routes = String::new();
    for (idx, (url_path, rel_posix)) in ext_files.iter().enumerate() {
        let mime = match Path::new(rel_posix)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref()
        {
            Some("js" | "mjs") => "application/javascript; charset=utf-8",
            Some("wasm") => "application/wasm",
            Some("json" | "webmanifest") => "application/json; charset=utf-8",
            Some("css") => "text/css; charset=utf-8",
            Some("svg") => "image/svg+xml",
            Some("png") => "image/png",
            Some("jpg" | "jpeg") => "image/jpeg",
            Some("html" | "htm") => "text/html; charset=utf-8",
            Some("txt" | "proto" | "csv") => "text/plain; charset=utf-8",
            _ => "application/octet-stream",
        };
        let escaped_url = url_path.replace('\\', "\\\\").replace('"', "\\\"");
        let escaped_rel = rel_posix.replace('\\', "\\\\").replace('"', "\\\"");
        ext_consts.push_str(&format!(
            "const EXT_ASSET_{idx}: &[u8] = include_bytes!(\"../assets/{escaped_rel}\");\n"
        ));
        ext_routes.push_str(&format!(
            "                \"{escaped_url}\" => (\"{mime}\", EXT_ASSET_{idx}),\n"
        ));
    }

    let main_rs = format!(
        r#"#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

{mod_decls}use std::borrow::Cow;
use tao::dpi::LogicalSize;
use tao::event::{{Event, WindowEvent}};
{event_loop_imports}
use tao::window::WindowBuilder;
use wry::http::{{header::CONTENT_TYPE, Response}};
use wry::WebViewBuilder;

const INDEX_HTML: &[u8] = include_bytes!("../assets/index.html");
const RUNTIME_JS: &[u8] = include_bytes!("../assets/aion_runtime.js");
const RUNTIME_CSS: &[u8] = include_bytes!("../assets/aion_runtime.css");
const BUNDLE_JSON: &[u8] = include_bytes!("../assets/aion_bundle.json");
const VERSION_JSON: &[u8] = include_bytes!("../assets/version.json");
const SCHEMA_PROTO: &[u8] = include_bytes!("../assets/schema.proto");
{wasm_consts}{ext_consts}
fn decode_base64(input: &str) -> Vec<u8> {{
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for b in input.bytes() {{
        let val = match b {{
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => continue,
        }};
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {{
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }}
    }}
    out
}}

fn handle_desktop_download_ipc(body: &str) {{
    let Ok(val) = serde_json::from_str::<serde_json::Value>(body) else {{
        return;
    }};
    if val.get("aion_download").and_then(|v| v.as_bool()) != Some(true) {{
        return;
    }}
    let raw_name = val.get("name").and_then(|v| v.as_str()).unwrap_or("export.csv");
    let safe_name = std::path::Path::new(raw_name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("export.csv");
    let bytes = if let Some(b64) = val.get("data_b64").and_then(|v| v.as_str()) {{
        decode_base64(b64)
    }} else if let Some(text) = val.get("text").and_then(|v| v.as_str()) {{
        text.as_bytes().to_vec()
    }} else {{
        return;
    }};
    if let Some(path) = rfd::FileDialog::new().set_file_name(safe_name).save_file() {{
        let _ = std::fs::write(path, bytes);
    }}
}}

#[cfg(target_os = "macos")]
fn install_macos_main_menu(app_name: &str) {{
    use cocoa::appkit::{{NSApp, NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem}};
    use cocoa::base::{{id, nil}};
    use cocoa::foundation::NSString;
    use objc::{{sel, sel_impl}};

    unsafe fn add_item(menu: id, title: &str, action: objc::runtime::Sel, key: &str, shift: bool) {{
        let item = NSMenuItem::alloc(nil).initWithTitle_action_keyEquivalent_(
            NSString::alloc(nil).init_str(title),
            action,
            NSString::alloc(nil).init_str(key),
        );
        let mut mask = NSEventModifierFlags::NSCommandKeyMask;
        if shift {{
            mask |= NSEventModifierFlags::NSShiftKeyMask;
        }}
        if !key.is_empty() {{
            item.setKeyEquivalentModifierMask_(mask);
        }}
        menu.addItem_(item);
    }}

    unsafe {{
        let app = NSApp();
        let menubar = NSMenu::new(nil);

        // App menu
        let app_menu_item = NSMenuItem::new(nil);
        menubar.addItem_(app_menu_item);
        let app_menu = NSMenu::alloc(nil).initWithTitle_(NSString::alloc(nil).init_str(app_name));
        add_item(app_menu, &format!("Hide {{app_name}}"), sel!(hide:), "h", false);
        add_item(app_menu, "Hide Others", sel!(hideOtherApplications:), "h", true);
        add_item(app_menu, "Show All", sel!(unhideAllApplications:), "", false);
        app_menu.addItem_(NSMenuItem::separatorItem(nil));
        add_item(app_menu, &format!("Quit {{app_name}}"), sel!(terminate:), "q", false);
        app_menu_item.setSubmenu_(app_menu);

        // Edit menu (required for Cmd+C / Cmd+V / Cmd+X / Cmd+A / Cmd+Z in WKWebView)
        let edit_menu_item = NSMenuItem::new(nil);
        menubar.addItem_(edit_menu_item);
        let edit_menu = NSMenu::alloc(nil).initWithTitle_(NSString::alloc(nil).init_str("Edit"));
        add_item(edit_menu, "Undo", sel!(undo:), "z", false);
        add_item(edit_menu, "Redo", sel!(redo:), "z", true);
        edit_menu.addItem_(NSMenuItem::separatorItem(nil));
        add_item(edit_menu, "Cut", sel!(cut:), "x", false);
        add_item(edit_menu, "Copy", sel!(copy:), "c", false);
        add_item(edit_menu, "Paste", sel!(paste:), "v", false);
        add_item(edit_menu, "Select All", sel!(selectAll:), "a", false);
        edit_menu_item.setSubmenu_(edit_menu);

        // Window menu
        let win_menu_item = NSMenuItem::new(nil);
        menubar.addItem_(win_menu_item);
        let win_menu = NSMenu::alloc(nil).initWithTitle_(NSString::alloc(nil).init_str("Window"));
        add_item(win_menu, "Minimize", sel!(performMiniaturize:), "m", false);
        add_item(win_menu, "Close Window", sel!(performClose:), "w", false);
        win_menu_item.setSubmenu_(win_menu);

        app.setMainMenu_(menubar);
    }}
}}

#[cfg(target_os = "windows")]
const APP_URL: &str = "http://aion.localhost/index.html";
#[cfg(not(target_os = "windows"))]
const APP_URL: &str = "aion://localhost/index.html";

fn main() -> wry::Result<()> {{
{startup_lines}    let window = WindowBuilder::new()
        .with_title("{escaped_title}")
        .with_inner_size(LogicalSize::new({width:.1}, {height:.1})){min_size_chain}
        .with_resizable({resizable_lit})
        .build(&event_loop)
        .expect("failed to create native desktop window");

    let builder = WebViewBuilder::new()
        .with_custom_protocol("aion".into(), |_id, request| {{
            let path = request.uri().path();
            let (mime, body): (&str, &'static [u8]) = match path {{
                "/" | "/index.html" => ("text/html; charset=utf-8", INDEX_HTML),
                "/aion_bundle.json" | "/core.bundle.json" => ("application/json; charset=utf-8", BUNDLE_JSON),
                "/aion_runtime.js" => ("application/javascript; charset=utf-8", RUNTIME_JS),
                "/aion_runtime.css" => ("text/css; charset=utf-8", RUNTIME_CSS),
                "/version.json" => ("application/json; charset=utf-8", VERSION_JSON),
                "/schema.proto" => ("text/plain; charset=utf-8", SCHEMA_PROTO),
{wasm_routes}{ext_routes}                _ => ("text/html; charset=utf-8", INDEX_HTML),
            }};
            Response::builder()
                .status(200)
                .header(CONTENT_TYPE, mime)
                .body(Cow::Borrowed(body))
                .unwrap()
        }})
        .with_ipc_handler(|req| {{
            handle_desktop_download_ipc(req.body());
        }}){init_script_chain}
        .with_url(APP_URL);

    #[cfg(target_os = "linux")]
    let webview = {{
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window
            .default_vbox()
            .expect("failed to get GTK vbox for Linux WebView");
        builder.build_gtk(vbox)?
    }};
    #[cfg(not(target_os = "linux"))]
    let webview = builder.build(&window)?;
    #[cfg(target_os = "macos")]
    install_macos_main_menu("{escaped_title}");

{event_loop_handler}
}}
"#
    );
    fs::write(src_dir.join("main.rs"), main_rs)
        .map_err(|e| format!("failed to write src/main.rs: {e}"))?;

    if opts.generate_only {
        return Ok(DesktopBuildResult {
            ok: true,
            platform: resolved_platform.as_str().to_string(),
            app_name: opts.app_name.clone(),
            version: format!("{}+{}", opts.version_name, opts.build_number),
            build_number: opts.build_number,
            mode: mode.to_string(),
            embedded_backend,
            embedded_routes,
            desktop_ipc,
            project_dir: project_dir.display().to_string(),
            generate_only: true,
            binary_path: None,
            bundle_path: None,
            installer_path: None,
            signed: false,
            binary_size_bytes: None,
            cargo_log: None,
        });
    }

    // 5. Compile native desktop binary via Cargo.
    let mut cmd = Command::new("cargo");
    cmd.arg("build");
    if !opts.debug {
        cmd.arg("--release");
    }
    if opts.offline {
        cmd.arg("--offline");
    }
    if let Some(ref target) = opts.target {
        cmd.arg("--target").arg(target);
    }
    cmd.current_dir(project_dir);

    let output = cmd
        .output()
        .map_err(|e| format!("failed to invoke cargo for desktop build: {e}"))?;
    let combined_log = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !output.status.success() {
        return Err(format!(
            "Desktop ({}) cargo build failed (exit {:?}):\n{}",
            resolved_platform.as_str(),
            output.status.code(),
            combined_log.trim()
        ));
    }

    let profile_dir = if opts.debug { "debug" } else { "release" };
    let exe_suffix = if resolved_platform == DesktopPlatform::Windows {
        ".exe"
    } else {
        ""
    };
    let built_bin = if let Some(ref target) = opts.target {
        project_dir
            .join("target")
            .join(target)
            .join(profile_dir)
            .join(format!("{crate_name}{exe_suffix}"))
    } else {
        project_dir
            .join("target")
            .join(profile_dir)
            .join(format!("{crate_name}{exe_suffix}"))
    };
    if !built_bin.is_file() {
        return Err(format!(
            "cargo succeeded but expected executable was not found at {}",
            built_bin.display()
        ));
    }

    let final_bin = project_dir.join(format!("{exe_stem}{exe_suffix}"));
    fs::copy(&built_bin, &final_bin).map_err(|e| {
        format!(
            "failed to copy {} to {}: {e}",
            built_bin.display(),
            final_bin.display()
        )
    })?;
    let binary_size_bytes = fs::metadata(&final_bin).map(|m| m.len()).ok();

    // 6. On macOS, Linux, or Windows, assemble native bundles/installers when requested.
    let (bundle_path, installer_path, signed) =
        package_desktop_artifacts(resolved_platform, project_dir, &final_bin, opts)?;

    Ok(DesktopBuildResult {
        ok: true,
        platform: resolved_platform.as_str().to_string(),
        app_name: opts.app_name.clone(),
        version: format!("{}+{}", opts.version_name, opts.build_number),
        build_number: opts.build_number,
        mode: mode.to_string(),
        embedded_backend,
        embedded_routes,
        desktop_ipc,
        project_dir: project_dir.display().to_string(),
        generate_only: false,
        binary_path: Some(final_bin.display().to_string()),
        bundle_path,
        installer_path,
        signed,
        binary_size_bytes,
        cargo_log: None,
    })
}

fn should_use_wasm_for_desktop(generate_only: bool) -> bool {
    if let Ok(val) = std::env::var("AION_DESKTOP_WASM") {
        let lower = val.trim().to_ascii_lowercase();
        if matches!(lower.as_str(), "1" | "true" | "yes" | "on") {
            return true;
        }
        if matches!(lower.as_str(), "0" | "false" | "no" | "off") {
            return false;
        }
    }
    if generate_only {
        return false;
    }
    let has_target = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .is_ok_and(|o| {
            o.status.success()
                && String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|l| l.trim() == "wasm32-unknown-unknown")
        });
    if !has_target {
        return false;
    }
    Command::new("wasm-bindgen")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}


#[cfg(test)]
mod tests;
