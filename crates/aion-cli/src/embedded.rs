use std::path::PathBuf;

use aion_ast::Program;
use aion_runtime_net::{write_bundled_binary, DesktopBundleConfig, ServerBundleInput};
use serde::Serialize;

use crate::desktop::sanitize_exe_stem;
use crate::server_build::{
    collect_wasm_exts_for_program, current_host_triple, download_named_stub_to_cache,
    stubs_cache_dir, target_exe_suffix,
};

#[derive(Debug, Clone)]
pub struct EmbeddedBuildOptions {
    pub app_name: String,
    pub app_version: String,
    pub width: u32,
    pub height: u32,
    pub fullscreen: bool,
    pub target: Option<String>,
    pub stub_path: Option<PathBuf>,
    pub out_dir: PathBuf,
    pub offline: bool,
    pub ext_dir: Option<PathBuf>,
}

impl Default for EmbeddedBuildOptions {
    fn default() -> Self {
        Self {
            app_name: "aion_embedded".to_string(),
            app_version: "0.1.0+1".to_string(),
            width: 800,
            height: 480,
            fullscreen: false,
            target: None,
            stub_path: None,
            out_dir: PathBuf::from("dist/embedded"),
            offline: false,
            ext_dir: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct EmbeddedBuildResult {
    pub ok: bool,
    pub strategy: String,
    pub renderer: String,
    pub binary_path: String,
    pub stub_used: String,
    pub sha256: String,
    pub target: Option<String>,
    pub width: u32,
    pub height: u32,
    pub wasm_ext_count: usize,
}

fn resolve_embedded_stub(opts: &EmbeddedBuildOptions) -> Result<PathBuf, String> {
    if let Some(ref p) = opts.stub_path {
        if p.is_file() {
            return Ok(p.clone());
        }
        return Err(format!("specified --stub `{}` does not exist", p.display()));
    }
    if let Ok(env_stub) = std::env::var("AION_EMBEDDED_STUB") {
        let p = PathBuf::from(env_stub.trim());
        if p.is_file() {
            return Ok(p);
        }
    }

    let target_name = opts
        .target
        .as_deref()
        .unwrap_or_else(|| current_host_triple());
    let suffix = target_exe_suffix(opts.target.as_deref());

    let cached_candidate = stubs_cache_dir()
        .map(|cache| cache.join(format!("aion-embedded-stub-{target_name}{suffix}")));
    if let Some(ref candidate) = cached_candidate {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }

    if target_name.eq_ignore_ascii_case(current_host_triple()) {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let sibling = dir.join(format!("aion-embedded-stub{suffix}"));
                if sibling.is_file() {
                    return Ok(sibling);
                }
            }
        }
    }

    if !opts.offline {
        if let Some(ref dest) = cached_candidate {
            if let Ok(downloaded) =
                download_named_stub_to_cache("aion-embedded-stub", target_name, suffix, dest)
            {
                return Ok(downloaded);
            }
        }
    }

    let expected = cached_candidate
        .map(|c| c.display().to_string())
        .unwrap_or_else(|| format!("~/.aion/stubs/aion-embedded-stub-{target_name}{suffix}"));
    Err(format!(
        "no prebuilt embedded GPU stub found for target `{target_name}`. Place `aion-embedded-stub-{target_name}{suffix}` at `{expected}` or pass `--stub <path>`."
    ))
}

/// Packages an AION UI app directly into a bare-GPU standalone executable (`wgpu` + `taffy` +
/// `Signals`, zero WebView, zero Rust/Cargo on build host) using `AIONBIN1`.
pub fn build_embedded_standalone(
    program: &Program,
    opts: &EmbeddedBuildOptions,
) -> Result<EmbeddedBuildResult, String> {
    let stub = resolve_embedded_stub(opts)?;
    let suffix = target_exe_suffix(opts.target.as_deref());
    let exe_stem = sanitize_exe_stem(&opts.app_name);
    let bin_path = opts.out_dir.join(format!("{exe_stem}{suffix}"));

    let lowered = aion_ir::LoweredProgram::for_ui_target(program).map_err(|diags| {
        diags
            .into_iter()
            .map(|d| d.message)
            .collect::<Vec<_>>()
            .join("; ")
    })?;
    let lowered_program = lowered.program;

    let wasm_exts = collect_wasm_exts_for_program(&lowered_program, opts.ext_dir.as_deref())?;

    let bundle_input = ServerBundleInput {
        app_name: opts.app_name.clone(),
        version: opts.app_version.clone(),
        default_mode: Some("prod".to_string()),
        desktop: Some(DesktopBundleConfig {
            title: opts.app_name.clone(),
            width: opts.width,
            height: opts.height,
            min_width: Some(320),
            min_height: Some(240),
            resizable: !opts.fullscreen,
            embed_backend: false,
            api_base_url: None,
        }),
        program: lowered_program,
        wasm_exts,
        web_assets: vec![],
    };

    let info = write_bundled_binary(&stub, &bin_path, &bundle_input)?;

    Ok(EmbeddedBuildResult {
        ok: true,
        strategy: "standalone-bundle".to_string(),
        renderer: "wgpu-native".to_string(),
        binary_path: bin_path.display().to_string(),
        stub_used: stub.display().to_string(),
        sha256: info.sha256,
        target: opts.target.clone(),
        width: opts.width,
        height: opts.height,
        wasm_ext_count: info.wasm_ext_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use aion_parser::parse_program;
    use std::fs;

    #[test]
    fn builds_embedded_gpu_standalone_binary_without_cargo() {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp = std::env::temp_dir().join(format!("aion_embedded_gpu_{uniq}"));
        fs::create_dir_all(&tmp).unwrap();
        let fake_stub = tmp.join("aion-embedded-stub");
        fs::write(&fake_stub, b"FAKE_EMBEDDED_GPU_STUB").unwrap();

        let src = r#"
#S_temp:i32 = 24
#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#0F172A]{#N_lbl}
#N_lbl:TXT[size:28, weight:700, color:#FFFFFF]{"Temp: {#S_temp}C"}
"#;
        let prog = parse_program(src).expect("parse");
        let opts = EmbeddedBuildOptions {
            app_name: "kiosk_ui".to_string(),
            width: 800,
            height: 480,
            stub_path: Some(fake_stub),
            target: Some("aarch64-unknown-linux-gnu".to_string()),
            out_dir: tmp.join("out"),
            ..EmbeddedBuildOptions::default()
        };
        let res = build_embedded_standalone(&prog, &opts).expect("build embedded");
        assert!(res.ok);
        assert_eq!(res.renderer, "wgpu-native");
        assert_eq!(res.width, 800);
        assert_eq!(res.height, 480);

        let loaded = aion_runtime_net::read_bundle_from_path(std::path::Path::new(&res.binary_path))
            .unwrap()
            .expect("bundle readable");
        assert_eq!(loaded.manifest.app_name, "kiosk_ui");
        assert_eq!(loaded.manifest.desktop.as_ref().unwrap().width, 800);

        let _ = fs::remove_dir_all(&tmp);
    }
}
