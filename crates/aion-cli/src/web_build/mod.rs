mod prod_html;
mod pwa;
mod wasm_html;

use prod_html::generate_prod_index_html;
use pwa::apply_pwa_assets;
use wasm_html::generate_wasm_index_html;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aion_ast::{NodeKind, Program};
use aion_ext::ExtRegistry;
use aion_runtime_net::generate_proto3;
use aion_runtime_ui::{compute_layout, SignalStore, Viewport};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Metadata read automatically from `aion.toml` when running `aion build` inside a project folder.
/// Supports Flutter-style `version = "1.2.3+14"` (or separate `build = 14`) and `aion_version`.
#[derive(Debug, Clone, Default)]
pub struct ProjectMeta {
    pub name: Option<String>,
    pub version: Option<String>,
    pub build_number: Option<u32>,
    pub aion_version: Option<String>,
    pub entry: Option<String>,
    pub app_id: Option<String>,
    pub icon: Option<String>,
    pub client_env: BTreeMap<String, String>,
}

impl ProjectMeta {
    pub fn load_from_dir(dir: &Path) -> Self {
        let toml_path = dir.join("aion.toml");
        let Ok(raw) = fs::read_to_string(&toml_path) else {
            return Self::default();
        };
        Self::parse_toml_str(&raw)
    }

    pub fn parse_toml_str(raw: &str) -> Self {
        let mut meta = Self::default();
        let mut section = String::from("project");
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                section = trimmed[1..trimmed.len() - 1].trim().to_string();
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                let key = k.trim();
                let raw_val = v.split('#').next().unwrap_or("").trim();
                let val = raw_val.trim_matches('"').trim_matches('\'').to_string();
                if section == "client_env" || section == "firebase" {
                    meta.client_env.insert(key.to_string(), val);
                    continue;
                }
                if section == "desktop" && key == "icon" {
                    meta.icon = Some(val);
                    continue;
                }
                if section != "project" {
                    continue;
                }
                match key {
                    "name" => meta.name = Some(val),
                    "version" => {
                        if let Some((ver_part, build_part)) = val.split_once('+') {
                            meta.version = Some(ver_part.trim().to_string());
                            if let Ok(bn) = build_part.trim().parse::<u32>() {
                                meta.build_number = Some(bn);
                            }
                        } else {
                            meta.version = Some(val);
                        }
                    }
                    "build" | "build_number" | "version_code" => {
                        if let Ok(bn) = val.parse::<u32>() {
                            meta.build_number = Some(bn);
                        }
                    }
                    "aion_version" | "aion" => meta.aion_version = Some(val),
                    "entry" => meta.entry = Some(val),
                    "app_id" | "bundle_id" => meta.app_id = Some(val),
                    "icon" => meta.icon = Some(val),
                    _ => {}
                }
            }
        }
        meta
    }

    pub fn full_version(&self) -> String {
        let ver = self.version.as_deref().unwrap_or("0.1.0");
        let bn = self.build_number.unwrap_or(1);
        format!("{ver}+{bn}")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebBuildOptions {
    pub app_name: String,
    pub version_name: String,
    pub build_number: u32,
    pub aion_version: String,
    pub api_base_url: Option<String>,
    pub out_dir: PathBuf,
    pub release: bool,
    pub wasm: bool,
    #[serde(default)]
    pub ext_dir: Option<PathBuf>,
}

impl Default for WebBuildOptions {
    fn default() -> Self {
        Self {
            app_name: "AION App".to_string(),
            version_name: "0.1.0".to_string(),
            build_number: 1,
            aion_version: env!("CARGO_PKG_VERSION").to_string(),
            api_base_url: None,
            out_dir: PathBuf::from("build/web"),
            release: true,
            wasm: false,
            ext_dir: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WebBuildResult {
    pub ok: bool,
    pub app_name: String,
    pub version: String,
    pub build_number: u32,
    pub aion_version: String,
    pub mode: String,
    pub wasm: bool,
    pub out_dir: String,
    pub index_html_path: String,
    pub bundle_json_path: String,
    pub version_json_path: String,
    pub proto_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wasm_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wasm_size_bytes: Option<u64>,
    pub total_size_bytes: u64,
}

/// Compiles a validated AION [`Program`] into a standalone static web bundle
/// (`index.html`, `aion_bundle.json`, `schema.proto`) ready for Firebase Hosting,
/// Cloudflare Pages, Netlify, or Nginx.
pub fn build_web_bundle(
    program: &Program,
    opts: &WebBuildOptions,
) -> Result<WebBuildResult, String> {
    fs::create_dir_all(&opts.out_dir)
        .map_err(|e| format!("failed to create {}: {e}", opts.out_dir.display()))?;

    let lowered = aion_ir::LoweredProgram::for_ui_target(program)
        .map_err(|diags| format!("IR lowering error: {:?}", diags))?;
    let program = lowered.as_program();

    let signal_store = SignalStore::from_program(program);
    let mut initial_signals = serde_json::Map::new();
    for node in &program.nodes {
        if matches!(node.kind, NodeKind::Signal(_) | NodeKind::Computed(_)) {
            if let Some(val) = signal_store.get(&node.id) {
                initial_signals.insert(
                    node.id.as_str().to_string(),
                    serde_json::to_value(val).unwrap_or(serde_json::Value::Null),
                );
            }
        }
    }

    let mut mobile_layout = compute_layout(program, Viewport::MOBILE, Some(&signal_store))
        .map_err(|e| format!("mobile layout error: {e}"))?;
    if let Ok(unmasked_mobile) = compute_layout(program, Viewport::MOBILE, None) {
        backfill_hidden_layout_boxes(&mut mobile_layout, &unmasked_mobile);
    }
    let mut desktop_layout = compute_layout(program, Viewport::DESKTOP, Some(&signal_store))
        .map_err(|e| format!("desktop layout error: {e}"))?;
    if let Ok(unmasked_desktop) = compute_layout(program, Viewport::DESKTOP, None) {
        backfill_hidden_layout_boxes(&mut desktop_layout, &unmasked_desktop);
    }
    let proto = generate_proto3(program);

    let default_port = extract_port(program).unwrap_or(8080);
    let api_base_url = opts
        .api_base_url
        .clone()
        .unwrap_or_else(|| format!("http://127.0.0.1:{default_port}"));

    let full_version = format!("{}+{}", opts.version_name, opts.build_number);
    let cache_tag = format!("{}-{}", opts.version_name, opts.build_number);

    let reg = crate::build_registry_with_ext_dir(None, opts.ext_dir.as_deref()).unwrap_or_default();
    let icons = aion_ext::collect_program_icons(program, &reg);
    let ext_plugins = collect_web_ext_plugins(program, &reg, &opts.out_dir)?;
    let project_meta = ProjectMeta::load_from_dir(Path::new("."));
    let bundle_payload = json!({
        "appName": opts.app_name,
        "version": opts.version_name,
        "buildNumber": opts.build_number,
        "fullVersion": full_version,
        "aionVersion": opts.aion_version,
        "mode": if opts.release { "release" } else { "debug" },
        "apiBaseUrl": api_base_url,
        "program": program,
        "signals": initial_signals,
        "icons": icons,
        "extPlugins": ext_plugins,
        "clientEnv": project_meta.client_env,
        "layouts": {
            "mobile": mobile_layout,
            "desktop": desktop_layout,
        },
        "proto": proto,
    });

    let version_payload = json!({
        "appName": opts.app_name,
        "version": opts.version_name,
        "buildNumber": opts.build_number,
        "fullVersion": full_version,
        "aionVersion": opts.aion_version,
    });

    let bundle_json = if opts.release {
        serde_json::to_string(&bundle_payload).unwrap()
    } else {
        serde_json::to_string_pretty(&bundle_payload).unwrap()
    };
    let version_json = serde_json::to_string_pretty(&version_payload).unwrap();

    let bundle_json_path = opts.out_dir.join("aion_bundle.json");
    let version_json_path = opts.out_dir.join("version.json");
    let proto_path = opts.out_dir.join("schema.proto");
    let index_html_path = opts.out_dir.join("index.html");

    fs::write(&bundle_json_path, &bundle_json)
        .map_err(|e| format!("write aion_bundle.json: {e}"))?;
    fs::write(&version_json_path, &version_json)
        .map_err(|e| format!("write version.json: {e}"))?;
    fs::write(&proto_path, &proto).map_err(|e| format!("write schema.proto: {e}"))?;

    let (html, wasm_path, wasm_size_bytes) = if opts.wasm {
        let (wp, wsize) = compile_wasm_runtime(&opts.out_dir, opts.release)?;
        (
            generate_wasm_index_html(&opts.app_name, &full_version, &cache_tag, &opts.aion_version),
            Some(wp.display().to_string()),
            Some(wsize),
        )
    } else {
        (
            generate_prod_index_html(&opts.app_name, &full_version, &cache_tag, &opts.aion_version),
            None,
            None,
        )
    };

    let html = apply_pwa_assets(&opts.out_dir, &opts.app_name, html);
    fs::write(&index_html_path, &html).map_err(|e| format!("write index.html: {e}"))?;

    let total_size_bytes = bundle_json.len() as u64
        + version_json.len() as u64
        + proto.len() as u64
        + html.len() as u64
        + wasm_size_bytes.unwrap_or(0);

    Ok(WebBuildResult {
        ok: true,
        app_name: opts.app_name.clone(),
        version: opts.version_name.clone(),
        build_number: opts.build_number,
        aion_version: opts.aion_version.clone(),
        mode: if opts.release { "release" } else { "debug" }.to_string(),
        wasm: opts.wasm,
        out_dir: opts.out_dir.display().to_string(),
        index_html_path: index_html_path.display().to_string(),
        bundle_json_path: bundle_json_path.display().to_string(),
        version_json_path: version_json_path.display().to_string(),
        proto_path: proto_path.display().to_string(),
        wasm_path,
        wasm_size_bytes,
        total_size_bytes,
    })
}

#[cfg(test)]
pub(crate) fn generate_wasm_html_for_test(app_name: &str, full_version: &str, aion_version: &str) -> String {
    generate_wasm_index_html(app_name, full_version, full_version, aion_version)
}

fn backfill_hidden_layout_boxes(
    masked: &mut aion_runtime_ui::LayoutTree,
    unmasked: &aion_runtime_ui::LayoutTree,
) {
    for (id, bx) in masked.boxes.iter_mut() {
        if bx.width <= 0.0 && bx.height <= 0.0 {
            if let Some(ubx) = unmasked.boxes.get(id) {
                if ubx.width > 0.0 || ubx.height > 0.0 {
                    *bx = ubx.clone();
                }
            }
        }
    }
}

fn compile_wasm_runtime(out_dir: &Path, release: bool) -> Result<(PathBuf, u64), String> {
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .map(Path::to_path_buf)
        .ok_or_else(|| "unable to locate AION workspace root".to_string())?;
    let manifest_path = workspace_root.join("Cargo.toml");

    let cargo_bin = detect_rustup_cargo();
    let mut cmd = Command::new(&cargo_bin);
    if let Some(bin_dir) = cargo_bin.parent() {
        let rustc_bin = bin_dir.join(if cfg!(windows) { "rustc.exe" } else { "rustc" });
        if rustc_bin.is_file() {
            cmd.env("RUSTC", &rustc_bin);
        }
    }
    cmd.arg("build")
        .arg("--manifest-path")
        .arg(&manifest_path)
        .arg("-p")
        .arg("aion-web-wasm")
        .arg("--target")
        .arg("wasm32-unknown-unknown");
    if release {
        cmd.arg("--release");
    }

    let build_out = cmd
        .output()
        .map_err(|e| format!("failed to run cargo ({}): {e}", cargo_bin.display()))?;
    if !build_out.status.success() {
        let stderr = String::from_utf8_lossy(&build_out.stderr);
        return Err(format!(
            "cargo wasm32 build failed (ensure `rustup target add wasm32-unknown-unknown` is installed):\n{stderr}"
        ));
    }

    let profile = if release { "release" } else { "debug" };
    let raw_wasm = workspace_root
        .join("target/wasm32-unknown-unknown")
        .join(profile)
        .join("aion_web_wasm.wasm");
    if !raw_wasm.is_file() {
        return Err(format!(
            "expected compiled WASM module not found at {}",
            raw_wasm.display()
        ));
    }

    let pkg_dir = out_dir.join("pkg");
    fs::create_dir_all(&pkg_dir)
        .map_err(|e| format!("failed to create {}: {e}", pkg_dir.display()))?;

    let bindgen_bin = detect_wasm_bindgen();
    let bg_out = Command::new(&bindgen_bin)
        .arg("--target")
        .arg("web")
        .arg("--no-typescript")
        .arg("--out-dir")
        .arg(&pkg_dir)
        .arg(&raw_wasm)
        .output()
        .map_err(|e| {
            format!(
                "failed to run wasm-bindgen (`{}`): {e}. Install with `brew install wasm-bindgen` or `cargo install wasm-bindgen-cli`.",
                bindgen_bin.display()
            )
        })?;
    if !bg_out.status.success() {
        let stderr = String::from_utf8_lossy(&bg_out.stderr);
        return Err(format!("wasm-bindgen failed:\n{stderr}"));
    }

    let final_wasm = pkg_dir.join("aion_web_wasm_bg.wasm");
    let size = fs::metadata(&final_wasm)
        .map(|m| m.len())
        .map_err(|e| format!("missing {}: {e}", final_wasm.display()))?;
    Ok((final_wasm, size))
}

fn detect_rustup_cargo() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        let p = PathBuf::from(&home).join(".cargo/bin/cargo");
        if p.is_file() {
            return p;
        }
    }
    let brew_rustup = PathBuf::from("/opt/homebrew/opt/rustup/bin/cargo");
    if brew_rustup.is_file() {
        return brew_rustup;
    }
    PathBuf::from("cargo")
}

fn detect_wasm_bindgen() -> PathBuf {
    for candidate in ["/opt/homebrew/bin/wasm-bindgen", "/usr/local/bin/wasm-bindgen"] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return p;
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let p = PathBuf::from(home).join(".cargo/bin/wasm-bindgen");
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from("wasm-bindgen")
}

fn collect_web_ext_plugins(
    program: &Program,
    reg: &ExtRegistry,
    out_dir: &Path,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    collect_web_ext_plugins_inner(program, reg, Some(out_dir))
}

pub(crate) fn collect_web_ext_plugins_inner(
    program: &Program,
    reg: &ExtRegistry,
    out_dir: Option<&Path>,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let mut out = serde_json::Map::new();
    for node in &program.nodes {
        let NodeKind::Ext(ext) = &node.kind else {
            continue;
        };
        let Some(entry) = reg.resolve_entry(&ext.module_id, &ext.version_req) else {
            continue;
        };
        let Some(web) = &entry.manifest.web else {
            continue;
        };
        let (org, pkg) = entry
            .manifest
            .id
            .split_once('/')
            .unwrap_or(("ext", entry.manifest.id.as_str()));
        let rel_base = PathBuf::from("ext")
            .join(org)
            .join(pkg)
            .join(&entry.manifest.ver);
        let root_dir = entry.backend.plugin_root_dir();

        if let (Some(out_base), Some(root)) = (out_dir, root_dir) {
            let dest_base = out_base.join(&rel_base);
            for rel in &web.sources {
                let src_file = root.join(rel);
                if !src_file.is_file() {
                    return Err(format!(
                        "web plugin `{}` is missing source file `{}`",
                        entry.manifest.id,
                        src_file.display()
                    ));
                }
                let dst_file = dest_base.join(rel);
                if let Some(parent) = dst_file.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("create {}: {e}", parent.display()))?;
                }
                fs::copy(&src_file, &dst_file)
                    .map_err(|e| format!("copy web source `{rel}`: {e}"))?;
            }
            if let Some(entry_rel) = &web.entry {
                if !web.sources.contains(entry_rel) {
                    let src_file = root.join(entry_rel);
                    if !src_file.is_file() {
                        return Err(format!(
                            "web plugin `{}` is missing entry `{}`",
                            entry.manifest.id,
                            src_file.display()
                        ));
                    }
                    let dst_file = dest_base.join(entry_rel);
                    if let Some(parent) = dst_file.parent() {
                        fs::create_dir_all(parent)
                            .map_err(|e| format!("create {}: {e}", parent.display()))?;
                    }
                    fs::copy(&src_file, &dst_file)
                        .map_err(|e| format!("copy web entry `{entry_rel}`: {e}"))?;
                }
            }
        }

        let mut wasm_url = serde_json::Value::Null;
        if web.client_wasm {
            if let Some(root) = root_dir {
                let wasm_src = root.join("plugin.wasm");
                if wasm_src.is_file() {
                    if let Some(out_base) = out_dir {
                        let dest_base = out_base.join(&rel_base);
                        fs::create_dir_all(&dest_base)
                            .map_err(|e| format!("create {}: {e}", dest_base.display()))?;
                        fs::copy(&wasm_src, dest_base.join("plugin.wasm"))
                            .map_err(|e| format!("copy web plugin.wasm: {e}"))?;
                    }
                    wasm_url =
                        json!(format!("{}/plugin.wasm", rel_base.display()).replace('\\', "/"));
                }
            }
        }

        let entry_url = web
            .entry
            .as_ref()
            .map(|e| json!(format!("{}/{}", rel_base.display(), e).replace('\\', "/")))
            .unwrap_or(serde_json::Value::Null);

        out.insert(
            ext.alias.clone(),
            json!({
                "moduleId": entry.manifest.id,
                "version": entry.manifest.ver,
                "entry": entry_url,
                "wasmUrl": wasm_url,
                "clientWasm": web.client_wasm,
                "dependencies": web.dependencies,
            }),
        );
    }
    Ok(out)
}

pub(crate) fn client_ext_runtime_js() -> &'static str {
    r##"
    function resolveExtModuleId(alias) {
      const extNode = (bundle?.program?.nodes || []).find(n => n.kind?.node_type === 'ext' && n.kind?.alias === alias);
      return extNode ? extNode.kind.module_id : null;
    }

    function extractExtMemberCall(expr) {
      if (!expr?.kind || expr.kind.expr_kind !== 'call') return null;
      const callee = expr.kind.value?.callee;
      if (!callee?.kind || callee.kind.expr_kind !== 'member') return null;
      const obj = callee.kind.value?.object;
      if (!obj?.kind || obj.kind.expr_kind !== 'ident') return null;
      const alias = obj.kind.value;
      const moduleId = resolveExtModuleId(alias);
      if (!moduleId) return null;
      return { alias, moduleId, method: callee.kind.value.field, args: expr.kind.value.args || [] };
    }

    async function invokeDesktopExt(alias, method, evArgs) {
      const moduleId = resolveExtModuleId(alias);
      if (!moduleId) return null;
      const ipc = window.__AION_DESKTOP_IPC__;
      if (!ipc || !ipc.url) {
        throw new Error('Desktop #EXT `' + moduleId + '` requires native desktop runtime');
      }
      const resp = await fetch(ipc.url, {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          'X-Aion-Desktop-Token': ipc.token || ''
        },
        body: JSON.stringify({ module: moduleId, alias, method, args: evArgs })
      });
      const body = await resp.json();
      if (!resp.ok || !body.ok) {
        throw new Error(body.error || ('Desktop IPC error ' + resp.status));
      }
      return body.result;
    }

    let __aionWasmExtWorker = null;
    let __aionWasmExtReqId = 1;
    const __aionWasmExtPending = new Map();
    const __aionWebExtModuleCache = new Map();

    function getWasmExtWorker() {
      if (__aionWasmExtWorker) return __aionWasmExtWorker;
      const workerSrc = [
        "const cache = {};",
        "function packPtrLen(ptr, len) { return (BigInt(ptr >>> 0) << 32n) | BigInt(len >>> 0); }",
        "function unpackPtrLen(p) { const b = BigInt.asUintN(64, p); return [Number((b >> 32n) & 0xFFFFFFFFn), Number(b & 0xFFFFFFFFn)]; }",
        "function writeGuestBytes(inst, bytes) { const ptr = inst.exports.aion_alloc(bytes.length); new Uint8Array(inst.exports.memory.buffer, ptr, bytes.length).set(bytes); return ptr; }",
        "function readGuestStr(inst, ptr, len) { return new TextDecoder().decode(new Uint8Array(inst.exports.memory.buffer, ptr, len)); }",
        "async function loadInst(wasmUrl, clientEnv) {",
        "  if (cache[wasmUrl]) return cache[wasmUrl];",
        "  const resp = await fetch(wasmUrl);",
        "  if (!resp.ok) throw new Error('Failed to load WASM plugin: ' + wasmUrl);",
        "  const bytes = await resp.arrayBuffer();",
        "  let inst = null;",
        "  const imports = { aion_host: {",
        "    env_get(kPtr, kLen) { const key = readGuestStr(inst, kPtr, kLen); if (!clientEnv || !(key in clientEnv)) return 0n; const enc = new TextEncoder().encode(String(clientEnv[key])); return packPtrLen(writeGuestBytes(inst, enc), enc.length); },",
        "    env_set() { return 0; },",
        "    fs_read() { return 0n; },",
        "    fs_write() { return -1; },",
        "    clock_now_ms() { return BigInt(Date.now()); },",
        "    http_request(reqPtr, reqLen) {",
        "      try {",
        "        const req = JSON.parse(readGuestStr(inst, reqPtr, reqLen));",
        "        const xhr = new XMLHttpRequest();",
        "        xhr.open(String(req.method || 'GET').toUpperCase(), String(req.url || ''), false);",
        "        if (req.headers && typeof req.headers === 'object') { for (const [hk, hv] of Object.entries(req.headers)) { try { xhr.setRequestHeader(hk, String(hv)); } catch (_) {} } }",
        "        if (Array.isArray(req.body_bytes)) { xhr.send(new Uint8Array(req.body_bytes)); } else { xhr.send(req.body !== undefined && req.body !== null ? String(req.body) : null); }",
        "        const hdrs = {};",
        "        for (const line of (xhr.getAllResponseHeaders() || '').split(/\\r?\\n/)) { const idx = line.indexOf(':'); if (idx > 0) hdrs[line.slice(0, idx).trim().toLowerCase()] = line.slice(idx + 1).trim(); }",
        "        const enc = new TextEncoder().encode(JSON.stringify({ status: xhr.status, body: xhr.responseText || '', headers: hdrs }));",
        "        return packPtrLen(writeGuestBytes(inst, enc), enc.length);",
        "      } catch (err) {",
        "        const enc = new TextEncoder().encode(JSON.stringify({ error: 'network_error: ' + (err?.message || String(err)) }));",
        "        return packPtrLen(writeGuestBytes(inst, enc), enc.length);",
        "      }",
        "    }",
        "  } };",
        "  const compiled = await WebAssembly.instantiate(bytes, imports);",
        "  inst = compiled.instance;",
        "  cache[wasmUrl] = inst;",
        "  return inst;",
        "}",
        "self.onmessage = async (ev) => {",
        "  const { id, wasmUrl, fnName, args, clientEnv } = ev.data;",
        "  try {",
        "    const inst = await loadInst(wasmUrl, clientEnv);",
        "    if (typeof inst.exports.aion_reset === 'function') inst.exports.aion_reset();",
        "    const reqBytes = new TextEncoder().encode(JSON.stringify({ fn: fnName, args }));",
        "    const packed = inst.exports.aion_invoke(writeGuestBytes(inst, reqBytes), reqBytes.length);",
        "    const [resPtr, resLen] = unpackPtrLen(packed);",
        "    const raw = resLen > 0 ? readGuestStr(inst, resPtr, resLen) : '';",
        "    const parsed = raw ? JSON.parse(raw) : { ok: null };",
        "    if (parsed.err !== undefined) self.postMessage({ id, err: String(parsed.err) });",
        "    else self.postMessage({ id, ok: parsed.ok ?? null });",
        "  } catch (e) { self.postMessage({ id, err: e?.message || String(e) }); }",
        "};"
      ].join('\n');
      const url = URL.createObjectURL(new Blob([workerSrc], { type: 'application/javascript' }));
      __aionWasmExtWorker = new Worker(url);
      __aionWasmExtWorker.onmessage = (ev) => {
        const entry = __aionWasmExtPending.get(ev.data.id);
        if (!entry) return;
        __aionWasmExtPending.delete(ev.data.id);
        if (ev.data.err !== undefined) entry.reject(new Error(ev.data.err));
        else entry.resolve(ev.data.ok);
      };
      return __aionWasmExtWorker;
    }

    async function invokeWasmClientExt(wasmUrl, method, evArgs) {
      const absUrl = new URL(wasmUrl, location.href).href;
      const worker = getWasmExtWorker();
      const id = __aionWasmExtReqId++;
      return new Promise((resolve, reject) => {
        __aionWasmExtPending.set(id, { resolve, reject });
        worker.postMessage({
          id,
          wasmUrl: absUrl,
          fnName: method,
          args: evArgs,
          clientEnv: bundle?.clientEnv || {}
        });
      });
    }

    const __aionWsConns = new Map();
    let __aionWsSeq = 1;

    function invokeBuiltInWsExt(method, evArgs) {
      if (method === 'connect') {
        const url = String(evArgs[0] ?? '').trim();
        if (!/^wss?:\/\//i.test(url)) {
          return Promise.reject(new Error('invalid_url: WebSocket URL must start with ws:// or wss://'));
        }
        if (typeof WebSocket === 'undefined') {
          return Promise.reject(new Error('connect_failed: WebSocket API unavailable in this runtime'));
        }
        return new Promise((resolve, reject) => {
          let settled = false;
          const id = 'ws_' + (__aionWsSeq++);
          const queue = [];
          try {
            const ws = new WebSocket(url);
            ws.addEventListener('open', () => {
              __aionWsConns.set(id, { ws, queue });
              if (!settled) { settled = true; resolve(id); }
            });
            ws.addEventListener('message', (ev) => {
              queue.push(typeof ev.data === 'string' ? ev.data : String(ev.data ?? ''));
            });
            ws.addEventListener('close', () => {
              const entry = __aionWsConns.get(id);
              if (entry) entry.closed = true;
            });
            ws.addEventListener('error', () => {
              if (!settled) { settled = true; reject(new Error('connect_failed: WebSocket connection failed')); }
            });
          } catch (e) {
            if (!settled) { settled = true; reject(new Error('connect_failed: ' + String(e))); }
          }
        });
      }
      const connId = String(evArgs[0] ?? '');
      const entry = __aionWsConns.get(connId);
      if (method === 'send') {
        if (!entry || !entry.ws || entry.ws.readyState !== 1) {
          throw new Error('not_connected: WebSocket `' + connId + '` is not open');
        }
        entry.ws.send(String(evArgs[1] ?? ''));
        return true;
      }
      if (method === 'poll') {
        if (!entry) return [];
        return entry.queue.splice(0, entry.queue.length);
      }
      if (method === 'is_open') {
        return Boolean(entry && entry.ws && entry.ws.readyState === 1);
      }
      if (method === 'close') {
        if (entry && entry.ws) {
          try { entry.ws.close(); } catch (_) {}
          __aionWsConns.delete(connId);
        }
        return null;
      }
      throw new Error('Unknown aion/ws method: ' + method);
    }

    async function invokeClientExt(alias, method, evArgs) {
      const moduleId = resolveExtModuleId(alias);
      if (!moduleId) return null;
      if (moduleId === 'aion/ws') {
        return await invokeBuiltInWsExt(method, evArgs);
      }
      const globalImpl = window.__AION_EXT__?.[moduleId] || window.__AION_EXT__?.[alias];
      if (globalImpl && typeof globalImpl[method] === 'function') {
        return await globalImpl[method](...evArgs, bundle?.clientEnv || {});
      }
      const pluginInfo = bundle?.extPlugins?.[alias];
      if (pluginInfo?.entry) {
        let mod = __aionWebExtModuleCache.get(pluginInfo.entry);
        if (!mod) {
          mod = await import(new URL(pluginInfo.entry, location.href).href);
          __aionWebExtModuleCache.set(pluginInfo.entry, mod);
        }
        const fn = mod[method] || mod.default?.[method];
        if (typeof fn === 'function') {
          return await fn(...evArgs, bundle?.clientEnv || {});
        }
      }
      if (pluginInfo?.clientWasm && pluginInfo?.wasmUrl) {
        return await invokeWasmClientExt(pluginInfo.wasmUrl, method, evArgs);
      }
      if (window.__AION_DESKTOP_IPC__?.url) {
        return await invokeDesktopExt(alias, method, evArgs);
      }
      if (moduleId === 'aion/desktop' && (method === 'open_file' || method === 'open_files')) {
        return await aionPickFiles(evArgs[1], method === 'open_files');
      }
      throw new Error('Client #EXT `' + moduleId + '` has no web runtime loaded');
    }

    function _pbWriteVarint(out, n) {
      let raw;
      if (typeof n === 'bigint') {
        raw = n;
      } else if (typeof n === 'string' && /^-?\d+$/.test(n.trim())) {
        raw = BigInt(n.trim());
      } else {
        raw = BigInt(Math.trunc(Number(n) || 0));
      }
      let v = BigInt.asUintN(64, raw);
      while (v >= 0x80n) { out.push(Number((v & 0x7fn) | 0x80n)); v >>= 7n; }
      out.push(Number(v));
    }
    function _pbReadVarintBigInt(buf, pos) {
      let res = 0n, shift = 0n;
      while (pos < buf.length) {
        const b = BigInt(buf[pos++]);
        res |= (b & 0x7fn) << shift;
        if ((b & 0x80n) === 0n) break;
        shift += 7n;
      }
      return [res, pos];
    }
    function _pbReadVarint(buf, pos) {
      const [res, next] = _pbReadVarintBigInt(buf, pos);
      return [Number(res), next];
    }
    function _pbUnwrapOpt(ty) {
      let cur = ty;
      while (cur && typeof cur === 'object' && (cur.opt || cur.Opt)) cur = cur.opt || cur.Opt;
      return cur;
    }
    function _pbPrim(ty) {
      const t = _pbUnwrapOpt(ty);
      return typeof t === 'string' ? t.toLowerCase() : '';
    }
    function _pbModelRef(ty) {
      ty = _pbUnwrapOpt(ty);
      return (ty && typeof ty === 'object') ? (ty.model_ref || ty.ModelRef || null) : null;
    }
    function _pbListType(ty) {
      ty = _pbUnwrapOpt(ty);
      return (ty && typeof ty === 'object') ? (ty.list || ty.List || null) : null;
    }
    function _pbMapType(ty) {
      const t = _pbUnwrapOpt(ty);
      if (t && typeof t === 'object') {
        const m = t.map || t.Map;
        if (Array.isArray(m) && m.length === 2) return m;
      }
      return null;
    }
    function _pbFieldTag(f, idx) {
      if (f && Array.isArray(f.constraints)) {
        for (const c of f.constraints) {
          if (c && c.key === 'tag' && c.value) {
            const k = c.value.kind || c.value;
            const n = typeof k === 'number' ? k : (typeof k?.Int === 'number' ? k.Int : (typeof k?.int === 'number' ? k.int : null));
            if (typeof n === 'number' && n > 0) return n;
          }
        }
      }
      return idx + 1;
    }
    function _pbResolveFields(typeRef, nodeMap) {
      if (!typeRef) return [];
      if (Array.isArray(typeRef)) return typeRef;
      if (typeRef.out_kind === 'fields' && Array.isArray(typeRef.value)) return typeRef.value;
      if (typeRef.out_kind === 'model_ref' && nodeMap?.[typeRef.value]?.fields) return nodeMap[typeRef.value].fields;
      if (typeof typeRef === 'string' && nodeMap?.[typeRef]?.fields) return nodeMap[typeRef].fields;
      return [];
    }
    function _pbEncodeField(out, tag, ty, val, nodeMap, enc) {
      if (val === undefined || val === null) return;
      const u = _pbUnwrapOpt(ty);
      const prim = _pbPrim(u);
      const modelRef = _pbModelRef(u);
      const listTy = _pbListType(u);
      const mapTy = _pbMapType(u);
      if (prim === 'i32' || prim === 'i64' || prim === 'u64' || prim === 'bool') {
        _pbWriteVarint(out, (BigInt(tag) << 3n) | 0n);
        _pbWriteVarint(out, prim === 'bool' ? (val ? 1n : 0n) : val);
      } else if (prim === 'f64') {
        _pbWriteVarint(out, (BigInt(tag) << 3n) | 1n);
        const dv = new DataView(new ArrayBuffer(8));
        dv.setFloat64(0, Number(val) || 0, true);
        for (let j = 0; j < 8; j++) out.push(dv.getUint8(j));
      } else if (prim === 'bytes') {
        const bytes = val instanceof Uint8Array ? val : (Array.isArray(val) ? new Uint8Array(val) : enc.encode(String(val)));
        _pbWriteVarint(out, (BigInt(tag) << 3n) | 2n);
        _pbWriteVarint(out, bytes.length);
        for (const b of bytes) out.push(b);
      } else if (prim === 'str' || prim === 'ts') {
        const bytes = enc.encode(String(val));
        _pbWriteVarint(out, (BigInt(tag) << 3n) | 2n);
        _pbWriteVarint(out, bytes.length);
        for (const b of bytes) out.push(b);
      } else if (modelRef) {
        const sub = encodeProtoMessage(val, modelRef, nodeMap);
        _pbWriteVarint(out, (BigInt(tag) << 3n) | 2n);
        _pbWriteVarint(out, sub.length);
        for (const b of sub) out.push(b);
      } else if (mapTy && val && typeof val === 'object') {
        const [kTy, vTy] = mapTy;
        for (const [k, v] of Object.entries(val)) {
          const entry = [];
          _pbEncodeField(entry, 1, kTy, k, nodeMap, enc);
          if (v !== undefined && v !== null) _pbEncodeField(entry, 2, vTy, v, nodeMap, enc);
          _pbWriteVarint(out, (BigInt(tag) << 3n) | 2n);
          _pbWriteVarint(out, entry.length);
          for (const b of entry) out.push(b);
        }
      } else if (listTy && Array.isArray(val)) {
        for (const el of val) {
          _pbEncodeField(out, tag, listTy, el, nodeMap, enc);
        }
      }
    }
    function encodeProtoMessage(obj, fields, nodeMap) {
      const out = [];
      const enc = new TextEncoder();
      const flds = _pbResolveFields(fields, nodeMap);
      for (let i = 0; i < flds.length; i++) {
        const f = flds[i];
        const tag = _pbFieldTag(f, i);
        const val = obj ? obj[f.name] : undefined;
        if (val === undefined || val === null) continue;
        _pbEncodeField(out, tag, f.ty, val, nodeMap, enc);
      }
      return new Uint8Array(out);
    }
    function _pbDecodeVarintVal(ty, rawBigInt) {
      const prim = _pbPrim(ty);
      if (prim === 'bool') return rawBigInt !== 0n;
      if (prim === 'i64' || prim === 'ts') {
        const signed = BigInt.asIntN(64, rawBigInt);
        return (signed >= -9007199254740991n && signed <= 9007199254740991n) ? Number(signed) : signed.toString();
      }
      if (prim === 'u64') {
        return rawBigInt <= 9007199254740991n ? Number(rawBigInt) : rawBigInt.toString();
      }
      return Number(BigInt.asIntN(32, rawBigInt));
    }
    function _pbDefaultVal(ty) {
      const prim = _pbPrim(ty);
      if (prim === 'i32' || prim === 'i64' || prim === 'u64' || prim === 'f64') return 0;
      if (prim === 'bool') return false;
      if (prim === 'str' || prim === 'ts') return '';
      if (prim === 'bytes' || _pbListType(ty)) return [];
      if (_pbMapType(ty) || _pbModelRef(ty)) return {};
      return null;
    }
    function decodeProtoMessage(u8, fields, nodeMap) {
      const dec = new TextDecoder();
      const flds = _pbResolveFields(fields, nodeMap);
      const res = {};
      const byTag = {};
      for (let i = 0; i < flds.length; i++) {
        const f = flds[i];
        byTag[_pbFieldTag(f, i)] = f;
        if (_pbListType(f.ty)) res[f.name] = [];
        else if (_pbMapType(f.ty)) res[f.name] = {};
      }
      let pos = 0;
      while (pos < u8.length) {
        let keyBig;
        [keyBig, pos] = _pbReadVarintBigInt(u8, pos);
        const fieldNum = Number(keyBig >> 3n);
        const wireType = Number(keyBig & 7n);
        const f = byTag[fieldNum];
        if (wireType === 0) {
          let vBig; [vBig, pos] = _pbReadVarintBigInt(u8, pos);
          if (f) {
            const listTy = _pbListType(f.ty);
            if (listTy) res[f.name].push(_pbDecodeVarintVal(listTy, vBig));
            else res[f.name] = _pbDecodeVarintVal(f.ty, vBig);
          }
        } else if (wireType === 1) {
          const dv = new DataView(u8.buffer, u8.byteOffset + pos, 8);
          const v = dv.getFloat64(0, true);
          pos += 8;
          if (f) {
            if (_pbListType(f.ty)) res[f.name].push(v);
            else res[f.name] = v;
          }
        } else if (wireType === 2) {
          let len; [len, pos] = _pbReadVarint(u8, pos);
          const slice = u8.subarray(pos, pos + len);
          pos += len;
          if (f) {
            const listTy = _pbListType(f.ty);
            const mapTy = _pbMapType(f.ty);
            const modelRef = _pbModelRef(f.ty);
            if (mapTy) {
              const [kTy, vTy] = mapTy;
              const entry = decodeProtoMessage(slice, [
                { name: 'key', ty: kTy, constraints: [{ key: 'tag', value: { kind: { Int: 1 } } }] },
                { name: 'value', ty: vTy, constraints: [{ key: 'tag', value: { kind: { Int: 2 } } }] },
              ], nodeMap);
              const k = entry.key !== undefined ? String(entry.key) : '';
              const v = entry.value !== undefined ? entry.value : _pbDefaultVal(vTy);
              res[f.name][k] = v;
            } else if (listTy) {
              const elModelRef = _pbModelRef(listTy);
              if (elModelRef) {
                res[f.name].push(decodeProtoMessage(slice, elModelRef, nodeMap));
              } else if (_pbPrim(listTy) === 'bytes') {
                res[f.name].push(Array.from(slice));
              } else {
                res[f.name].push(dec.decode(slice));
              }
            } else if (modelRef) {
              res[f.name] = decodeProtoMessage(slice, modelRef, nodeMap);
            } else if (_pbPrim(f.ty) === 'bytes') {
              res[f.name] = Array.from(slice);
            } else {
              res[f.name] = dec.decode(slice);
            }
          }
        } else if (wireType === 5) {
          const dv = new DataView(u8.buffer, u8.byteOffset + pos, 4);
          const v = dv.getFloat32(0, true);
          pos += 4;
          if (f) {
            if (_pbListType(f.ty)) res[f.name].push(v);
            else res[f.name] = v;
          }
        } else {
          break;
        }
      }
      return res;
    }

    async function triggerErrHandler(ui, evName, err, itemCtx) {
      const hasErr = evName !== 'err' && (ui.events || []).some(e => e.event === 'err');
      if (hasErr) {
        const errCtx = {
          ...(itemCtx || {}),
          err: {
            status: (err && typeof err.status === 'number') ? err.status : 0,
            body: (err && err.body !== undefined) ? err.body : null,
            message: String((err && err.message) ? err.message : err)
          }
        };
        await runNodeEvent(ui, 'err', errCtx);
      } else {
        showToast('Error: ' + (err?.message || String(err)));
      }
    }
"##
}


fn extract_port(program: &Program) -> Option<u16> {
    crate::codegen_util::extract_srv_port(program)
}
