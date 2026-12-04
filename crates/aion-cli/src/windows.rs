use std::fs;
use std::path::PathBuf;
use std::process::Command;

use aion_ast::Program;
use serde::{Deserialize, Serialize};

use crate::web_build::{build_web_bundle, WebBuildOptions};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowsBuildOptions {
    pub app_name: String,
    pub version_name: String,
    pub build_number: u32,
    pub aion_version: String,
    pub api_base_url: Option<String>,
    pub width: u32,
    pub height: u32,
    pub out_dir: PathBuf,
    pub debug: bool,
    pub generate_only: bool,
}

impl Default for WindowsBuildOptions {
    fn default() -> Self {
        Self {
            app_name: "AION App".to_string(),
            version_name: "0.1.0".to_string(),
            build_number: 1,
            aion_version: env!("CARGO_PKG_VERSION").to_string(),
            api_base_url: None,
            width: 1280,
            height: 820,
            out_dir: PathBuf::from("build/windows"),
            debug: false,
            generate_only: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WindowsBuildResult {
    pub ok: bool,
    pub app_name: String,
    pub version: String,
    pub build_number: u32,
    pub mode: String,
    pub project_dir: String,
    pub generate_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exe_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exe_size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cargo_log: Option<String>,
}

fn sanitize_crate_name(name: &str) -> String {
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

fn sanitize_exe_stem(name: &str) -> String {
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

fn normalize_semver(ver: &str) -> String {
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

/// Generates a self-contained native Windows desktop project (Rust + WebView2 via `tao` + `wry`,
/// embedding the AION UI bundle inside the binary) and optionally compiles it into a single `.exe`.
pub fn build_windows_exe(
    program: &Program,
    opts: &WindowsBuildOptions,
) -> Result<WindowsBuildResult, String> {
    let project_dir = &opts.out_dir;
    let assets_dir = project_dir.join("assets");
    let src_dir = project_dir.join("src");
    fs::create_dir_all(&src_dir)
        .map_err(|e| format!("failed to create {}: {e}", src_dir.display()))?;

    // 1. Generate the full AION static web bundle (all 16 primitives + icons + bundle JSON) into assets/.
    let web_opts = WebBuildOptions {
        app_name: opts.app_name.clone(),
        version_name: opts.version_name.clone(),
        build_number: opts.build_number,
        aion_version: opts.aion_version.clone(),
        api_base_url: opts.api_base_url.clone(),
        out_dir: assets_dir.clone(),
        release: !opts.debug,
        wasm: false,
    };
    build_web_bundle(program, &web_opts)?;

    let crate_name = sanitize_crate_name(&opts.app_name);
    let exe_stem = sanitize_exe_stem(&opts.app_name);
    let semver = normalize_semver(&opts.version_name);
    let mode = if opts.debug { "debug" } else { "release" };

    // 2. Write standalone Cargo.toml (native Windows WebView2 shell via tao + wry).
    let cargo_toml = format!(
        r#"[package]
name = "{crate_name}"
version = "{semver}"
edition = "2021"

[dependencies]
tao = "0.30"
wry = "0.47"

[profile.release]
opt-level = "s"
lto = true
codegen-units = 1
strip = true
"#
    );
    fs::write(project_dir.join("Cargo.toml"), cargo_toml)
        .map_err(|e| format!("failed to write Cargo.toml: {e}"))?;

    // 3. Write src/main.rs embedding assets via include_bytes! and serving them on http://aion.localhost/
    //    so fetch("./aion_bundle.json") and localStorage (#S persistence) work natively inside WebView2.
    let escaped_title = opts.app_name.replace('\\', "\\\\").replace('"', "\\\"");
    let width = opts.width.max(390) as f64;
    let height = opts.height.max(500) as f64;

    let main_rs = format!(
        r#"#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::borrow::Cow;
use tao::dpi::LogicalSize;
use tao::event::{{Event, WindowEvent}};
use tao::event_loop::{{ControlFlow, EventLoop}};
use tao::window::WindowBuilder;
use wry::http::{{header::CONTENT_TYPE, Response}};
use wry::WebViewBuilder;

const INDEX_HTML: &[u8] = include_bytes!("../assets/index.html");
const BUNDLE_JSON: &[u8] = include_bytes!("../assets/aion_bundle.json");
const VERSION_JSON: &[u8] = include_bytes!("../assets/version.json");
const SCHEMA_PROTO: &[u8] = include_bytes!("../assets/schema.proto");

fn main() -> wry::Result<()> {{
    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("{escaped_title}")
        .with_inner_size(LogicalSize::new({width:.1}, {height:.1}))
        .build(&event_loop)
        .expect("failed to create native Windows window");

    let _webview = WebViewBuilder::new()
        .with_custom_protocol("aion".into(), |_id, request| {{
            let path = request.uri().path();
            let (mime, body): (&str, &'static [u8]) = match path {{
                "/" | "/index.html" => ("text/html; charset=utf-8", INDEX_HTML),
                "/aion_bundle.json" => ("application/json; charset=utf-8", BUNDLE_JSON),
                "/version.json" => ("application/json; charset=utf-8", VERSION_JSON),
                "/schema.proto" => ("text/plain; charset=utf-8", SCHEMA_PROTO),
                _ => ("text/html; charset=utf-8", INDEX_HTML),
            }};
            Response::builder()
                .status(200)
                .header(CONTENT_TYPE, mime)
                .body(Cow::Borrowed(body))
                .unwrap()
        }})
        .with_url("http://aion.localhost/index.html")
        .build(&window)?;

    event_loop.run(move |event, _, control_flow| {{
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent {{
            event: WindowEvent::CloseRequested,
            ..
        }} = event
        {{
            *control_flow = ControlFlow::Exit;
        }}
    }});
}}
"#
    );
    fs::write(src_dir.join("main.rs"), main_rs)
        .map_err(|e| format!("failed to write src/main.rs: {e}"))?;

    if opts.generate_only {
        return Ok(WindowsBuildResult {
            ok: true,
            app_name: opts.app_name.clone(),
            version: format!("{}+{}", opts.version_name, opts.build_number),
            build_number: opts.build_number,
            mode: mode.to_string(),
            project_dir: project_dir.display().to_string(),
            generate_only: true,
            exe_path: None,
            exe_size_bytes: None,
            cargo_log: None,
        });
    }

    // 4. Compile native Windows .exe via Cargo.
    let mut cmd = Command::new("cargo");
    cmd.arg("build");
    if !opts.debug {
        cmd.arg("--release");
    }
    cmd.current_dir(project_dir);

    let output = cmd
        .output()
        .map_err(|e| format!("failed to invoke cargo for Windows build: {e}"))?;
    let combined_log = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !output.status.success() {
        return Err(format!(
            "Windows cargo build failed (exit {:?}):\n{}",
            output.status.code(),
            combined_log.trim()
        ));
    }

    let profile_dir = if opts.debug { "debug" } else { "release" };
    let built_exe = project_dir
        .join("target")
        .join(profile_dir)
        .join(format!("{crate_name}.exe"));
    if !built_exe.is_file() {
        return Err(format!(
            "cargo succeeded but expected executable was not found at {}",
            built_exe.display()
        ));
    }

    let final_exe = project_dir.join(format!("{exe_stem}.exe"));
    fs::copy(&built_exe, &final_exe).map_err(|e| {
        format!(
            "failed to copy {} to {}: {e}",
            built_exe.display(),
            final_exe.display()
        )
    })?;
    let exe_size_bytes = fs::metadata(&final_exe).map(|m| m.len()).ok();

    Ok(WindowsBuildResult {
        ok: true,
        app_name: opts.app_name.clone(),
        version: format!("{}+{}", opts.version_name, opts.build_number),
        build_number: opts.build_number,
        mode: mode.to_string(),
        project_dir: project_dir.display().to_string(),
        generate_only: false,
        exe_path: Some(final_exe.display().to_string()),
        exe_size_bytes,
        cargo_log: None,
    })
}
