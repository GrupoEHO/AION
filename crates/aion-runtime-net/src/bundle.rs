use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use aion_ast::Program;
use aion_ext::{ExtManifest, ExtRegistry, WasmExtPlugin};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::eval::EvalOutcome;
use crate::jobs::{list_cli_tasks, run_task_by_flag, spawn_job_scheduler};
use crate::proto::ext_value_to_json;
use crate::server::serve;
use crate::RuntimeConfig;

pub const BUNDLE_MAGIC: &[u8; 8] = b"AIONBIN1";
pub const BUNDLE_FORMAT_VERSION: u32 = 1;
pub const TRAILER_BYTES: usize = 72;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundledWasmExtMeta {
    pub id: String,
    pub ver: String,
    pub manifest_json: String,
    pub offset: u64,
    pub len: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundledWebAssetMeta {
    pub rel_path: String,
    pub offset: u64,
    pub len: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopBundleConfig {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub min_width: Option<u32>,
    pub min_height: Option<u32>,
    pub resizable: bool,
    pub embed_backend: bool,
    pub api_base_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerBundleManifest {
    pub format_version: u32,
    pub app_name: String,
    pub version: String,
    pub default_mode: Option<String>,
    #[serde(default)]
    pub desktop: Option<DesktopBundleConfig>,
    pub program: Program,
    pub wasm_exts: Vec<BundledWasmExtMeta>,
    pub web_assets: Vec<BundledWebAssetMeta>,
}

#[derive(Debug, Clone)]
pub struct BundledWasmExtInput {
    pub id: String,
    pub ver: String,
    pub manifest_json: String,
    pub wasm_bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct BundledWebAssetInput {
    pub rel_path: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct ServerBundleInput {
    pub app_name: String,
    pub version: String,
    pub default_mode: Option<String>,
    pub desktop: Option<DesktopBundleConfig>,
    pub program: Program,
    pub wasm_exts: Vec<BundledWasmExtInput>,
    pub web_assets: Vec<BundledWebAssetInput>,
}

#[derive(Debug, Clone)]
pub struct LoadedServerBundle {
    pub manifest: ServerBundleManifest,
    pub wasm_exts: Vec<(ExtManifest, Vec<u8>)>,
    pub web_assets: HashMap<String, Vec<u8>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BundledBinaryInfo {
    pub stub_size: u64,
    pub bundle_size: u64,
    pub total_size: u64,
    pub sha256: String,
    pub wasm_ext_count: usize,
    pub web_asset_count: usize,
}

/// Copies `stub_path` to `out_path` and appends an indexed, SHA-256-verified `AIONBIN1` bundle.
pub fn write_bundled_binary(
    stub_path: &Path,
    out_path: &Path,
    input: &ServerBundleInput,
) -> Result<BundledBinaryInfo, String> {
    let stub_bytes = fs::read(stub_path)
        .map_err(|e| format!("failed to read server stub `{}`: {e}", stub_path.display()))?;
    if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create output dir `{}`: {e}", parent.display()))?;
    }

    let stub_size = stub_bytes.len() as u64;
    let bundle_offset = stub_size;

    let mut blobs = Vec::new();
    let mut wasm_metas = Vec::with_capacity(input.wasm_exts.len());
    for ext in &input.wasm_exts {
        let rel_offset = blobs.len() as u64;
        blobs.extend_from_slice(&ext.wasm_bytes);
        wasm_metas.push(BundledWasmExtMeta {
            id: ext.id.clone(),
            ver: ext.ver.clone(),
            manifest_json: ext.manifest_json.clone(),
            offset: rel_offset,
            len: ext.wasm_bytes.len() as u64,
        });
    }

    let mut web_metas = Vec::with_capacity(input.web_assets.len());
    for asset in &input.web_assets {
        let rel_offset = blobs.len() as u64;
        blobs.extend_from_slice(&asset.bytes);
        let normalized = asset
            .rel_path
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_string();
        web_metas.push(BundledWebAssetMeta {
            rel_path: normalized,
            offset: rel_offset,
            len: asset.bytes.len() as u64,
        });
    }

    let manifest = ServerBundleManifest {
        format_version: BUNDLE_FORMAT_VERSION,
        app_name: input.app_name.clone(),
        version: input.version.clone(),
        default_mode: input.default_mode.clone(),
        desktop: input.desktop.clone(),
        program: input.program.clone(),
        wasm_exts: wasm_metas,
        web_assets: web_metas,
    };

    let index_bytes = serde_json::to_vec(&manifest)
        .map_err(|e| format!("failed to serialize server bundle manifest: {e}"))?;
    let index_offset = bundle_offset + blobs.len() as u64;
    let index_len = index_bytes.len() as u64;
    let payload_len = blobs.len() as u64 + index_len;

    let mut hasher = Sha256::new();
    hasher.update(&blobs);
    hasher.update(&index_bytes);
    let digest: [u8; 32] = hasher.finalize().into();

    let mut file = File::create(out_path)
        .map_err(|e| format!("failed to create bundled binary `{}`: {e}", out_path.display()))?;
    file.write_all(&stub_bytes)
        .and_then(|_| file.write_all(&blobs))
        .and_then(|_| file.write_all(&index_bytes))
        .and_then(|_| file.write_all(&bundle_offset.to_le_bytes()))
        .and_then(|_| file.write_all(&index_offset.to_le_bytes()))
        .and_then(|_| file.write_all(&index_len.to_le_bytes()))
        .and_then(|_| file.write_all(&payload_len.to_le_bytes()))
        .and_then(|_| file.write_all(&digest))
        .and_then(|_| file.write_all(BUNDLE_MAGIC))
        .map_err(|e| format!("failed to write bundled binary `{}`: {e}", out_path.display()))?;
    file.flush()
        .map_err(|e| format!("failed to flush bundled binary `{}`: {e}", out_path.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(out_path, fs::Permissions::from_mode(0o755));
    }

    let total_size = stub_size + payload_len + (TRAILER_BYTES as u64);
    let sha256_hex = digest.iter().map(|b| format!("{b:02x}")).collect::<String>();

    Ok(BundledBinaryInfo {
        stub_size,
        bundle_size: payload_len + (TRAILER_BYTES as u64),
        total_size,
        sha256: format!("sha256:{sha256_hex}"),
        wasm_ext_count: input.wasm_exts.len(),
        web_asset_count: input.web_assets.len(),
    })
}

/// Reads and verifies an `AIONBIN1` bundle appended to `exe_path`.
/// Returns `Ok(None)` if `exe_path` does not contain an `AIONBIN1` trailer.
pub fn read_bundle_from_path(exe_path: &Path) -> Result<Option<LoadedServerBundle>, String> {
    let mut file = File::open(exe_path)
        .map_err(|e| format!("failed to open executable `{}`: {e}", exe_path.display()))?;
    let file_len = file
        .metadata()
        .map_err(|e| format!("failed to stat executable `{}`: {e}", exe_path.display()))?
        .len();
    if file_len < TRAILER_BYTES as u64 {
        return Ok(None);
    }

    file.seek(SeekFrom::End(-(TRAILER_BYTES as i64)))
        .map_err(|e| format!("failed to seek trailer: {e}"))?;
    let mut trailer = [0u8; TRAILER_BYTES];
    file.read_exact(&mut trailer)
        .map_err(|e| format!("failed to read trailer: {e}"))?;

    if &trailer[64..72] != BUNDLE_MAGIC {
        return Ok(None);
    }

    let bundle_offset = u64::from_le_bytes(trailer[0..8].try_into().map_err(|_| "E_BUNDLE_CORRUPT: invalid trailer slice".to_string())?);
    let index_offset = u64::from_le_bytes(trailer[8..16].try_into().map_err(|_| "E_BUNDLE_CORRUPT: invalid trailer slice".to_string())?);
    let index_len = u64::from_le_bytes(trailer[16..24].try_into().map_err(|_| "E_BUNDLE_CORRUPT: invalid trailer slice".to_string())?);
    let payload_len = u64::from_le_bytes(trailer[24..32].try_into().map_err(|_| "E_BUNDLE_CORRUPT: invalid trailer slice".to_string())?);
    let expected_sha = &trailer[32..64];

    let trailer_start = file_len - TRAILER_BYTES as u64;
    if bundle_offset > index_offset
        || index_offset.saturating_add(index_len) != trailer_start
        || bundle_offset.saturating_add(payload_len) != trailer_start
    {
        return Err("E_BUNDLE_CORRUPT: invalid AIONBIN1 bundle offsets".to_string());
    }

    file.seek(SeekFrom::Start(bundle_offset))
        .map_err(|e| format!("failed to seek bundle payload: {e}"))?;
    let mut payload = vec![0u8; payload_len as usize];
    file.read_exact(&mut payload)
        .map_err(|e| format!("failed to read bundle payload: {e}"))?;

    let mut hasher = Sha256::new();
    hasher.update(&payload);
    let actual_sha: [u8; 32] = hasher.finalize().into();
    if actual_sha.as_slice() != expected_sha {
        return Err("E_BUNDLE_HASH_MISMATCH: AIONBIN1 bundle SHA-256 verification failed".to_string());
    }

    let blobs_len = (index_offset - bundle_offset) as usize;
    let blobs = &payload[..blobs_len];
    let index_bytes = &payload[blobs_len..];

    let manifest: ServerBundleManifest = serde_json::from_slice(index_bytes)
        .map_err(|e| format!("E_BUNDLE_MANIFEST: failed to parse manifest: {e}"))?;
    if manifest.format_version != BUNDLE_FORMAT_VERSION {
        return Err(format!(
            "E_BUNDLE_VERSION: unsupported AIONBIN format version {}",
            manifest.format_version
        ));
    }

    let mut wasm_exts = Vec::with_capacity(manifest.wasm_exts.len());
    for ext in &manifest.wasm_exts {
        let start = ext.offset as usize;
        let end = start
            .checked_add(ext.len as usize)
            .ok_or_else(|| "E_BUNDLE_CORRUPT: wasm ext slice overflow".to_string())?;
        if end > blobs.len() {
            return Err("E_BUNDLE_CORRUPT: wasm ext slice out of bounds".to_string());
        }
        let parsed_manifest = ExtManifest::from_json_str(&ext.manifest_json)
            .map_err(|e| format!("E_BUNDLE_MANIFEST: invalid ext manifest `{}`: {e}", ext.id))?;
        wasm_exts.push((parsed_manifest, blobs[start..end].to_vec()));
    }

    let mut web_assets = HashMap::with_capacity(manifest.web_assets.len());
    for asset in &manifest.web_assets {
        let start = asset.offset as usize;
        let end = start
            .checked_add(asset.len as usize)
            .ok_or_else(|| "E_BUNDLE_CORRUPT: web asset slice overflow".to_string())?;
        if end > blobs.len() {
            return Err("E_BUNDLE_CORRUPT: web asset slice out of bounds".to_string());
        }
        web_assets.insert(asset.rel_path.clone(), blobs[start..end].to_vec());
    }

    Ok(Some(LoadedServerBundle {
        manifest,
        wasm_exts,
        web_assets,
    }))
}

/// Checks if the currently running executable carries an appended `AIONBIN1` bundle.
pub fn read_self_bundle() -> Result<Option<LoadedServerBundle>, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("failed to resolve current_exe: {e}"))?;
    read_bundle_from_path(&exe)
}

/// Registers all embedded `.wasm` `#EXT` plugins from `bundle` into `registry` in memory.
pub fn register_bundled_wasm_exts(
    bundle: &LoadedServerBundle,
    registry: &mut ExtRegistry,
) -> Result<(), String> {
    for (manifest, wasm_bytes) in &bundle.wasm_exts {
        let plugin = WasmExtPlugin::from_bytes(manifest.clone(), wasm_bytes, None)?;
        registry
            .register_plugin(Arc::new(plugin))
            .map_err(|e| format!("failed to register bundled wasm plugin `{}`: {e}", manifest.id))?;
    }
    Ok(())
}

fn find_cli_flag(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

/// Executes a loaded `AIONBIN1` server bundle (supporting `--bundle-info`, `--prod`/`--debug`,
/// `--port`, `--no-web`, `--web-dir`, `#TASK:CLI` one-shot flags, `#JOB` schedulers, and HTTP/Protobuf).
pub fn run_bundled_server_cli(
    bundle: LoadedServerBundle,
    mut registry: ExtRegistry,
    cli_args: &[String],
) -> Result<(), String> {
    if cli_args.iter().any(|a| a == "--bundle-info") {
        let info = serde_json::json!({
            "ok": true,
            "format_version": bundle.manifest.format_version,
            "app_name": bundle.manifest.app_name,
            "version": bundle.manifest.version,
            "default_mode": bundle.manifest.default_mode,
            "wasm_exts": bundle.manifest.wasm_exts.iter().map(|e| format!("{}@{}", e.id, e.ver)).collect::<Vec<_>>(),
            "web_assets": bundle.web_assets.len(),
        });
        println!("{}", serde_json::to_string_pretty(&info).unwrap_or_else(|_| "{}".to_string()));
        return Ok(());
    }

    register_bundled_wasm_exts(&bundle, &mut registry)?;
    let reg = Arc::new(registry);
    let prog = bundle.manifest.program;

    let mut config = RuntimeConfig::new();
    if let Some(ref mode) = bundle.manifest.default_mode {
        config = config.with_env("AION_MODE", mode.clone());
    }
    if cli_args.iter().any(|a| a == "--prod" || a == "--release") {
        config = config.with_env("AION_MODE", "prod");
    } else if cli_args.iter().any(|a| a == "--debug") {
        config = config.with_env("AION_MODE", "debug");
    }
    if let Some(port) = find_cli_flag(cli_args, "--port") {
        config = config.with_env("AION_PORT", port);
    }

    let disable_web = cli_args.iter().any(|a| a == "--no-web");
    if disable_web {
        config = config.with_env("AION_WEB_DIR", "none");
    } else if let Some(dir) = find_cli_flag(cli_args, "--web-dir") {
        config = config.with_env("AION_WEB_DIR", dir);
    } else if !bundle.web_assets.is_empty() {
        config = config.with_embedded_web(bundle.web_assets);
    }

    let cli_tasks = list_cli_tasks(&prog);
    let matched_flags: Vec<String> = cli_args
        .iter()
        .filter(|a| cli_tasks.iter().any(|(_, flag, _)| flag == *a))
        .cloned()
        .collect();

    if !matched_flags.is_empty() {
        let cancel = Arc::new(AtomicBool::new(false));
        for flag in matched_flags {
            match run_task_by_flag(&prog, &reg, &config, &flag, Arc::clone(&cancel)) {
                Ok(EvalOutcome::Ret(val)) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "ok": true,
                            "task": flag,
                            "result": ext_value_to_json(&val)
                        }))
                        .unwrap_or_else(|_| "{}".to_string())
                    );
                }
                Ok(EvalOutcome::Next) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "ok": true,
                            "task": flag
                        }))
                        .unwrap_or_else(|_| "{}".to_string())
                    );
                }
                Ok(EvalOutcome::Err { status, message }) => {
                    return Err(format!("task `{flag}` failed ({status}): {message}"));
                }
                Err(e) => return Err(format!("task `{flag}` error: {e}")),
            }
        }
        return Ok(());
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("tokio runtime error: {e}"))?;
    let shutdown = Arc::new(AtomicBool::new(false));
    let prog_arc = Arc::new(prog.clone());
    let reg_jobs = Arc::clone(&reg);
    let cfg_jobs = Arc::new(config.clone());
    let shut_jobs = Arc::clone(&shutdown);
    let res = rt.block_on(async move {
        let _job_handles = spawn_job_scheduler(prog_arc, reg_jobs, cfg_jobs, shut_jobs);
        serve(prog, reg, config).await
    });
    shutdown.store(true, Ordering::SeqCst);
    res.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aion_parser::parse_program;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(name: &str) -> std::path::PathBuf {
        let uniq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("aion_bundle_test_{name}_{uniq}"))
    }

    #[test]
    fn roundtrip_bundle_and_detects_tampering() {
        let stub = temp_path("stub.bin");
        let out = temp_path("app.bin");
        fs::write(&stub, b"FAKE_NATIVE_EXECUTABLE_STUB_BYTES").unwrap();

        let prog = parse_program(
            r#"
            #SRV_main:HTTP[port:8080, mode:prod]
            #API_ping:#SRV_main.GET["/ping"] OUT{ok:bool} {
              {ok:true} -> RET
            }
            "#,
        )
        .unwrap();

        let input = ServerBundleInput {
            app_name: "demo_srv".to_string(),
            version: "1.0.0+1".to_string(),
            default_mode: Some("prod".to_string()),
            desktop: None,
            program: prog,
            wasm_exts: vec![],
            web_assets: vec![BundledWebAssetInput {
                rel_path: "index.html".to_string(),
                bytes: b"<!doctype html><h1>AION</h1>".to_vec(),
            }],
        };

        let info = write_bundled_binary(&stub, &out, &input).unwrap();
        assert!(info.sha256.starts_with("sha256:"));
        assert_eq!(info.web_asset_count, 1);

        // Plain stub has no trailer -> Ok(None).
        assert!(read_bundle_from_path(&stub).unwrap().is_none());

        // Bundled binary reads cleanly.
        let loaded = read_bundle_from_path(&out).unwrap().expect("bundle present");
        assert_eq!(loaded.manifest.app_name, "demo_srv");
        assert_eq!(loaded.manifest.version, "1.0.0+1");
        assert_eq!(
            loaded.web_assets.get("index.html").unwrap().as_slice(),
            b"<!doctype html><h1>AION</h1>"
        );

        // Flip 1 byte in the payload -> E_BUNDLE_HASH_MISMATCH.
        let mut tampered = fs::read(&out).unwrap();
        let flip_idx = info.stub_size as usize + 2;
        tampered[flip_idx] ^= 0xFF;
        fs::write(&out, &tampered).unwrap();
        let err = read_bundle_from_path(&out).unwrap_err();
        assert!(
            err.contains("E_BUNDLE_HASH_MISMATCH"),
            "expected hash mismatch, got: {err}"
        );

        let _ = fs::remove_file(&stub);
        let _ = fs::remove_file(&out);
    }
}
