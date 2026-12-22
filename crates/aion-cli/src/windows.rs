use std::path::PathBuf;

use aion_ast::Program;
use serde::{Deserialize, Serialize};

use crate::desktop::{build_desktop_app, DesktopBuildOptions, DesktopPlatform};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowsBuildOptions {
    pub app_name: String,
    pub version_name: String,
    pub build_number: u32,
    pub aion_version: String,
    pub api_base_url: Option<String>,
    #[serde(default = "default_embed_backend")]
    pub embed_backend: bool,
    pub width: u32,
    pub height: u32,
    pub out_dir: PathBuf,
    pub debug: bool,
    pub generate_only: bool,
    #[serde(default)]
    pub icon: Option<PathBuf>,
}

fn default_embed_backend() -> bool {
    true
}

impl Default for WindowsBuildOptions {
    fn default() -> Self {
        Self {
            app_name: "AION App".to_string(),
            version_name: "0.1.0".to_string(),
            build_number: 1,
            aion_version: env!("CARGO_PKG_VERSION").to_string(),
            api_base_url: None,
            embed_backend: true,
            width: 1280,
            height: 820,
            out_dir: PathBuf::from("build/windows"),
            debug: false,
            generate_only: false,
            icon: None,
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
    pub embedded_backend: bool,
    pub embedded_routes: usize,
    pub project_dir: String,
    pub generate_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exe_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exe_size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cargo_log: Option<String>,
}

/// Generates a self-contained native Windows desktop project (Rust + WebView2 via `tao` + `wry`,
/// embedding the AION UI bundle and optionally the local `#SRV`/`#API` backend inside the binary)
/// and optionally compiles it into a single `.exe`.
pub fn build_windows_exe(
    program: &Program,
    opts: &WindowsBuildOptions,
) -> Result<WindowsBuildResult, String> {
    let desktop_opts = DesktopBuildOptions {
        app_name: opts.app_name.clone(),
        version_name: opts.version_name.clone(),
        build_number: opts.build_number,
        aion_version: opts.aion_version.clone(),
        api_base_url: opts.api_base_url.clone(),
        embed_backend: opts.embed_backend,
        platform: DesktopPlatform::Windows,
        width: opts.width,
        height: opts.height,
        out_dir: opts.out_dir.clone(),
        debug: opts.debug,
        generate_only: opts.generate_only,
        icon: opts.icon.clone(),
        ..Default::default()
    };

    let res = build_desktop_app(program, &desktop_opts)?;
    Ok(WindowsBuildResult {
        ok: res.ok,
        app_name: res.app_name,
        version: res.version,
        build_number: res.build_number,
        mode: res.mode,
        embedded_backend: res.embedded_backend,
        embedded_routes: res.embedded_routes,
        project_dir: res.project_dir,
        generate_only: res.generate_only,
        exe_path: res.binary_path,
        exe_size_bytes: res.binary_size_bytes,
        cargo_log: res.cargo_log,
    })
}
