use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aion_ast::{NodeKind, Program, PropValue};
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

    let mobile_layout = compute_layout(program, Viewport::MOBILE, Some(&signal_store))
        .map_err(|e| format!("mobile layout error: {e}"))?;
    let desktop_layout = compute_layout(program, Viewport::DESKTOP, Some(&signal_store))
        .map_err(|e| format!("desktop layout error: {e}"))?;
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

fn generate_wasm_index_html(
    app_name: &str,
    full_version: &str,
    cache_tag: &str,
    aion_version: &str,
) -> String {
    let safe_title = app_name
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let client_ext_js = client_ext_runtime_js();
    format!(
        r##"<!doctype html>
<!-- DO NOT EDIT THIS FILE — AUTO-GENERATED BY AION.
     Changes here will be overwritten on the next `aion build web`.
     Fix your `.aion` source instead (or the AION generator in `crates/aion-cli/src/web_build.rs` if it is a runtime bug). -->
<html lang="es">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <meta name="aion-version" content="{full_version}" />
  <meta name="aion-sdk" content="{aion_version}" />
  <title>{safe_title}</title>
  <link rel="icon" type="image/png" href="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAIAAAAlC+aJAAAABGdBTUEAALGPC/xhBQAAACBjSFJNAAB6JgAAgIQAAPoAAACA6AAAdTAAAOpgAAA6mAAAF3CculE8AAAARGVYSWZNTQAqAAAACAABh2kABAAAAAEAAAAaAAAAAAADoAEAAwAAAAEAAQAAoAIABAAAAAEAAABAoAMABAAAAAEAAABAAAAAAEZRQrAAAAHNaVRYdFhNTDpjb20uYWRvYmUueG1wAAAAAAA8eDp4bXBtZXRhIHhtbG5zOng9ImFkb2JlOm5zOm1ldGEvIiB4OnhtcHRrPSJYTVAgQ29yZSA2LjAuMCI+CiAgIDxyZGY6UkRGIHhtbG5zOnJkZj0iaHR0cDovL3d3dy53My5vcmcvMTk5OS8wMi8yMi1yZGYtc3ludGF4LW5zIyI+CiAgICAgIDxyZGY6RGVzY3JpcHRpb24gcmRmOmFib3V0PSIiCiAgICAgICAgICAgIHhtbG5zOmV4aWY9Imh0dHA6Ly9ucy5hZG9iZS5jb20vZXhpZi8xLjAvIj4KICAgICAgICAgPGV4aWY6Q29sb3JTcGFjZT4xPC9leGlmOkNvbG9yU3BhY2U+CiAgICAgICAgIDxleGlmOlBpeGVsWERpbWVuc2lvbj4xMDI0PC9leGlmOlBpeGVsWERpbWVuc2lvbj4KICAgICAgICAgPGV4aWY6UGl4ZWxZRGltZW5zaW9uPjEwMjQ8L2V4aWY6UGl4ZWxZRGltZW5zaW9uPgogICAgICA8L3JkZjpEZXNjcmlwdGlvbj4KICAgPC9yZGY6UkRGPgo8L3g6eG1wbWV0YT4Kwe07qQAADY9JREFUaAXVWvtXE1ceJzOZSQghvAJIkAhSrGIVfB4f1VpXoa5Aa3mpZ9ftsfvjtj+u+4/0sf1tt63LY6vWtY9tQUBP67q2HhCrYMtDBcEgSgCFJJOZ/dzcyc3kSYB4evYeTGbuvd/v9/N93kfUbdq6M+nXa4qiQLhOp1syBP2SKRNCuBzoFAAXggOmWLo1QnjF9xpbXAw8dChIAdoVm2N8qOKdRSQqUU2GAKOQwtkxqAEFKG6EJInKsBaNESZSwjCKQEfsCQRjlMbpoF1kPIxCzQGKL8ZsKiVcN0oIduFDVAa1ULTRaP2gpYQyQxrlIeCBKBOW2w2IMVDG4B4nleqBBcVEs8SChKiR0IB8+CpmDMQhQ7E5s9HnXkZJIvrKPKuYi9UkRLGQ1+cbQl402avN0sSihzLP0QOyLBcUFCB6HoyM6DjVUvBDYnV4jh4A0JN/fPvEH054ZRnPCskChG6C2/PygMvlKt9Uvm3bdkWRS0tLe3t7RYPIkiFIE6qUNs4Wo6Pfs766ixf8RWRFh6JxBomWEPj0en1dfQPP41tsaDyKr4jVlBDqSI0Kb/FIDJ1DDROJWzj/WD0ej2f37t3btm7Fg9vt2bptG17xTGmCzA97RYQfi33QGHQgDW5Epceqjs+IJT9afxA5ZaXIJpPp6NFjHE/iE/A4jmtsbEwxmRRfMlASRuhFYkTSIR6JmKMq4Ge6fOsnIfr379+/5sUXmcklSSpZ++K+/fvnXS41DYLjNMQnfjBxfYcoEBdNjEkonVlZ1tr6BiwAbBpAw/R19fVZWVnoxysqEhtd5kOCFYDVq6urUf4ljQIwsOSRCgrs1TU1brd7OfYO1zaRCsC6+fkrq6pqWPBo5QH64aoqW36+JJFsJrGUgIANzQGtxEU/I9Zra2uzrFYEUjixGl21b2J3QUcTokHCPACrI3EPHDwIS4ejpz2oqRUHK9euXQtf0TSgOR1tfjz9CVMAwkitNJtlJWB+4EMNZTgUWTGbU48dO0Z6ArPY+FIeAtyXQu2ngdXLN23atWu31vyCIHz//XdXr/5HFEX/xCS3x71jx87y8nKX24VsjpHQSJB4ciQBCgCEKBqOH/+dIIoMEEw/Pzd/+pNPP/7b3589m6OhgoUS5ZMX9NhcCHqBTVbVC4Yc/MYsoD6AlpInQAFYfc/ePWVlZVrzGwzi5cuXBgZ++fnnO50dF/FKJUMqNhdlZeW797ysnU9GoZxmedA8qqC1X7AINcpyFcDuwJxqbmhs0Pobcf/kyZPWlmbs4fS8/uyZz6anp3helQUddJzu+PHjFouFWlGLjCji23XjIIe/kKHw1+Uq4EJhqagsLn4BNZRxR3h8/vnng0NDPLajgn54ePiLC18IguoEWE6SvC+UlFRUVGhXDMD2SjLP6/R63Keo2P3fjHfow7IUQGnPzsk+8matJJEjC+UN0A8ejF44f17AFtrX4IZzZ8+NjIywioQa6pHk2ob6nJxsumj4yBXrCqPNbmF1DJ3KQtVqWQrAfkeOHMnPt3m9AfMD7tlz5yYnH0ETqgBwP3z48MxnZzCEmOA4nUEUnc6pjosXfX6DlRVrrrFsa+6addZHD2fAjED3W4Qyifa59BMZZBcWFR367WEkJeMOiIODA+3ffqMtnRg1GAztbd9UVx0uKVkzMzvd1vZta3PrwMCgaNBnWU2rVqdnZBkRPEO/TM/OeFRHkfiHqxZIg6UrANfX19elpaW5XIGlF8Zsbm5xOp1AzLTCAzDNzs42NzXv3LWrtbW5r68P9s20GvML0nLyzIIAlN6ZaXnkrhNZoxYjEpILoMcMVQFMxB9IYhcvhgkVsHT9S6/s28/Mjy2yIAo9N3ouX+rUmp/FqFEUOzs7vm1rk2VvRqZp5ao0a46R43VeBSnN6Xlu+BenxyWjQFEplDDaek0BBxRgyOJ8QHxjR2A0Glkth+0RVKdPn3a7XFjXIvLBHZExmc+3Z9jsqQYDJ0vYW8BipNKMjTydeDjH0Eckj9ipeiB+24MLdgG7dr28bft2oCfXx76GS4eurs7u69dD0Mu+MEC8CaLOXmDJW2lONmENliUPOfEAu56s2fLQwGPfFZ5qfgxFsz0VxwAvOgdQHGD4o0cbEdbs2AUcCPGmpibKPfCJKigrvKDk2Uz5dkuKWY9XWjdVHOT+gn9w3zn/FL6QRFGIJ+4D/MPOxNqhyM+w+quv/gYJQNcgsr3RJYlGsf1iW39/H6oQIyOHAk7JzjOWbcldU5plMvNAz0bpA0rqk0n32Ohsekbaxg0bkQ0hExZ8ZTm24EwyAQjS09Pr6uu0VoQrJicnz5z5zIeeQAR0WfFmWoUNm62lG63mNAHz2S6bhDyqhe8uAhengz8/fvp0vqrq8J9P/SUtzaLlTEQu1BangNvteu3QoaLCIt8CpPLGtvns2bP37t7Tkw0mhyJjSefXl2W/VJ6bnmHAK4ImEgzsdLgHI7NPHs8VrlpVU/O63V5w+HCVdnMBKqptJHK1bxEKIOJttrw3jhzxaLY9ep6/f+/+l198CfNjPTZb9Gs3ZG3cnGfNSU7CXQRBzipeAAZgCYJ+Ztp9d2AK90ZvvXUyMyNrbm6upro6Ly+PpRYIIq7H2s5FKADbvPFmbU5OjlYAx3PNzf9ACCWb9KvXpG/cYl1hMyfxsoSYCQS8v7b4ehD3AOaccg/emX72zIXzzct797o8bskrZ2XnwECsNEfW3u8WMMNfvAogZoqLiysrKtnKBe4Intu3bl1sbzeI+nUbsu1FFoADDhLgAfTEjviHxvFJqPQz066+m4+7r41PPXatWJF78u2TxNCYo0OBdldUvlZSUsJCNIL7KC8fdKAPKOC3kn88+Bv2bGhoTLVok0yH4G5pbnHNufLyUyzponrdoIIhqOkfOCFvETbTTqmvd7LnB8fEuCtJ4STJXVS0urCwkLkUsWGxpDYexaFZhcM4aOFotVIVoF3RdEDwlJeV7X1ln9a52C9cu3btypUrKRaDfXUmM3NAEtFE4XQK3DLt9PTdfHTjx3HH2Jws090aDqJCd3f31av/1W494OE9e/fi0AyhWhMwtgw9HVUViKioSqMkYYN19Ngx7M9Y9sCcLtd8S3OTxyPl2symFB5oafPVDSIFuBEw007v7d7J3usOx5hLIdDJdTpmYhoaylpzcxNZ0X21Ff0QIQoCvE1245HLV8CxmB8IoWg6uObdO3ft3rxlKy4UKER84vze0d7e3dNtSTPkF2jjikzBTQpwzjjd/Tcf98LqD+YUbNIi2QoHg5s3ejo6LgY5weXevHnzjp07mMOZemAegjOgAJEc1lAIk03J2DbDMGh0nITE1FRrawvWJpvdjP2Zb8hnV45YfgaxfnOy98eJCUBHBPFkKGrT6VpbWqannTSw6DRIqm9oNOJGPuxHzhA+CyiAQDxYcWDtulJSFvwwELvffP3l3eG76ZnJuStSoCQsxHE4qnMz04A+4Yv1ZzJWqtjQfebEAjI8NPjvr7/CdlBFr0vyeKXSdesr/YdmYjy/+RahAJBlZ2cjHNWl1OcAhKbDMXH+/L/0Al9UnCEacG6EArC6p+/G5I1rDx0PcGPFw+whkmK86gUBh+aH4+Mk7n0NtoL0ujpyI4+HGLSxPADz17xes9Juxz6esYDBIGx0dDzTasrOS4bfYfXbvQ4UR8f4M3JjQliGBCqjjvzAc/zY2Ni5M2fxkxqbIXmllavsVdXVOGCwzvCHqAoAPa7CsfPBLy5wH00jWOjOnTsXLlxITtGvLsmYdbpv3XiEWHeMzZNY9x+mwsUs2IMk/urrr4YGB5kTQOJ2uQ8dOmTLs7F1LZxPkAJwHN5pFwxQW1ebmWGVJS85tSCiFfKL4j9bmp1TUyaTEXvg7h8c46NPsfL68s8XYeESYvZQieST45xTTmQzgg+C6DkJC5w1K/tIbR2KdQgbBjVIATZJ8nhKS9cfOHAQazvthAdSUlL6+/qufPddstEwO+Mauz+r4BqK9xdwRrzUB4NB6Orq6Ou/DUFqwVCSUEkrKivXry9lq7VaUv05zefZCiCRKoQHGryY9Kd33il+AXsSXJnocFqHWXp6ej766K+OiQmOoCZtqVCD6JjjwBChMjw8lJubiwsvvSCS9FUU/LyZmpZ66dJlLIwBSvJDG0EbUIAOItzxM8T27dt/f+KEJHtFQUQGY8vwwfvvf/LJxxMTE75TS4BPYp8QSA6Ho72t7dZPP6WYU202m9FgRDYW2Ffe+unW/Xs4cgSynIpWFcCL1hLvvvtuUWEhKK9fu/bee++dPv3p6MgIwgUtsYjDuZFSoNPdHxnp6uxExKZaUvNsK0ymlFRLWmdHJ3wQ4vmAApQXQCPx8UtjR2fnhx9+0NLUNDo6gm0zoIdQhstOWA+uKnDBy3Gjo6NdXV0IXU7H4RLkyZPH/f39IUYM8gjix2w248hy6tQp7BPBAnsVbHsShmwxjGAvGA4UN6BBdzd+f9iyZQvyG2Vda0pdyP/cBWhkElIeNtDOW4xosqNcMm0UQb7rO44DqpCFOcgDIMYwdECLwiiu7kSjh1ASVBReCIJlAQ3h9au8qgqghtK/aCBijwZKWBj9AoTR5S5ISEUFPACCGG0BdtGJYxPGGI0xpMUZUEDb+3/0/D+JYQiKj28ypAAAAABJRU5ErkJggg==" />
  <style>
    * {{ box-sizing: border-box; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; scrollbar-width: thin; scrollbar-color: rgba(100,116,139,.35) transparent; }}
    ::-webkit-scrollbar {{ width: 5px; height: 5px; }}
    ::-webkit-scrollbar-track {{ background: transparent; }}
    ::-webkit-scrollbar-thumb {{ background: rgba(100,116,139,.35); border-radius: 999px; }}
    ::-webkit-scrollbar-thumb:hover {{ background: rgba(100,116,139,.55); }}
    html, body {{ margin: 0; padding: 0; width: 100vw; height: 100vh; background: #F8FAFC; overflow: hidden; }}
    #stage {{ position: relative; width: 100vw; height: 100vh; margin: 0; overflow: hidden; }}
    .aion-node {{ position: absolute; display: flex; align-items: center; }}
    .aion-btn {{ border: 0; cursor: pointer; justify-content: center; transition: transform 120ms ease, filter 140ms ease, box-shadow 150ms ease, background 150ms ease, opacity 150ms ease; user-select: none; -webkit-tap-highlight-color: transparent; }}
    .aion-btn:hover:not(:disabled) {{ filter: brightness(1.06); }}
    .aion-btn:active:not(:disabled) {{ transform: scale(0.98); filter: brightness(0.96); }}
    .aion-btn:focus-visible {{ outline: 2px solid var(--aion-focus-ring, #2563EB); outline-offset: 2px; }}
    .aion-btn:disabled {{ opacity: 0.48; cursor: not-allowed; filter: grayscale(0.2); }}
    .aion-btn[data-hover-bg]:hover:not(:disabled) {{ background: var(--aion-hover-bg) !important; filter: none; }}
    .aion-btn[data-active-bg]:active:not(:disabled) {{ background: var(--aion-active-bg) !important; filter: none; }}
    @keyframes aionFadeIn {{ from {{ opacity: 0; }} to {{ opacity: 1; }} }}
    @keyframes aionSlideUp {{ from {{ opacity: 0; transform: translateY(24px); }} to {{ opacity: 1; transform: translateY(0); }} }}
    @keyframes aionSlideLeft {{ from {{ opacity: 0; transform: translateX(32px); }} to {{ opacity: 1; transform: translateX(0); }} }}
    @keyframes aionScaleIn {{ from {{ opacity: 0; transform: scale(0.94); }} to {{ opacity: 1; transform: scale(1); }} }}
    @keyframes aionShimmer {{ 0% {{ background-position: 200% 0; }} 100% {{ background-position: -200% 0; }} }}
    .aion-skeleton {{ background: linear-gradient(90deg, #E2E8F0 25%, #F1F5F9 50%, #E2E8F0 75%) !important; background-size: 200% 100% !important; animation: aionShimmer 1.4s ease-in-out infinite !important; color: transparent !important; border-color: transparent !important; pointer-events: none !important; }}
    .aion-inp {{ border: 1px solid #CBD5E1; padding: 0 12px; color: #0F172A; font-size: 14px; outline: none; }}
    .aion-inp::placeholder {{ color: var(--aion-ph, #94A3B8); }}
    .aion-inp {{ transition: border-color .18s ease, box-shadow .18s ease; }}
    .aion-inp:focus {{ border-color: var(--aion-focus-border, #2563EB) !important; box-shadow: 0 0 0 2px color-mix(in srgb, var(--aion-focus-border, #2563EB) 22%, transparent); }}
    .aion-inp-wrap {{ position: absolute; display: block; overflow: visible !important; }}
    .aion-inp-wrap > .aion-inp {{ width: 100%; height: 100%; box-sizing: border-box; }}
    .aion-inp-lbl {{ position: absolute; left: 10px; top: 50%; transform: translateY(-50%); padding: 0 4px; font-size: 14px; color: var(--aion-ph, #64748B); background: transparent; pointer-events: none; transition: top .16s ease, transform .16s ease, font-size .16s ease, color .16s ease, background .16s ease; white-space: nowrap; }}
    .aion-inp-wrap.aion-multiline > .aion-inp-lbl {{ top: 14px; transform: none; }}
    .aion-inp-wrap > .aion-inp:focus + .aion-inp-lbl, .aion-inp-wrap > .aion-inp:not(:placeholder-shown) + .aion-inp-lbl {{ top: 0; transform: translateY(-50%); font-size: 11px; font-weight: 600; background: var(--aion-inp-bg, #FFFFFF); }}
    .aion-inp-wrap > .aion-inp:focus + .aion-inp-lbl {{ color: var(--aion-focus-border, #2563EB); }}
    .aion-sel {{ border: 1px solid #CBD5E1; padding: 0 10px; color: #0F172A; font-size: 14px; outline: none; cursor: pointer; }}
    .aion-txt {{ white-space: nowrap; pointer-events: none; }}
    #toast {{ position: fixed; bottom: 20px; left: 50%; transform: translateX(-50%); background: #0F172A; color: #F8FAFC; padding: 10px 18px; border-radius: 8px; display: none; font-size: 14px; z-index: 99; box-shadow: 0 10px 25px rgba(0,0,0,.25); }}
  </style>
</head>
<body>
  <div id="stage"></div>
  <div id="toast"></div>
  <script type="module">
    import init, {{ AionWasmApp }} from './pkg/aion_web_wasm.js?v={cache_tag}';

    const APP_VERSION = "{full_version}";
    let bundle = null;
    let wasmApp = null;
    let signalsCache = {{}};
    let actionMap = {{}};
    let signalTypes = {{}};
    let persistedSet = new Set();
    let dirtyPersistedSet = new Set();
    let persistTimer = null;
    const selOptionsCache = new Map();
    let activeScreens = {{}};
    const STORAGE_PREFIX = 'aion_state:' + (location.pathname || 'root') + ':';

    function currentSignals() {{
      return signalsCache;
    }}

    function initRuntimeCaches() {{
      signalsCache = wasmApp ? JSON.parse(wasmApp.signals_json()) : {{}};
      actionMap = {{}};
      for (const n of (bundle?.program?.nodes || [])) {{
        if (n.kind?.node_type === 'action') actionMap[n.id] = n;
      }}
    }}

    function collectActiveComputedIds() {{
      if (!bundle?.program?.nodes) return [];
      const nodeMap = {{}};
      const parents = {{}};
      for (const n of bundle.program.nodes) {{
        nodeMap[n.id] = n.kind;
        if (n.kind?.node_type === 'ui') {{
          if (n.kind.body?.body_kind === 'children') {{
            for (const c of n.kind.body.value) parents[c] = n.id;
          }}
          for (const a of (n.kind.args || [])) {{
            if (a?.arg_kind === 'named' && (a.value?.key === 'swipe_start' || a.value?.key === 'swipe_end') && a.value?.value?.arg_kind === 'node_ref') {{
              parents[a.value.value.value] = n.id;
            }}
          }}
        }}
      }}
      const active = new Set();
      const scanStr = (s) => {{
        if (typeof s !== 'string') return;
        const re = /#(C[A-Za-z0-9_]*)/g;
        let m;
        while ((m = re.exec(s)) !== null) {{
          if (!m[0].startsWith('#CFG') && !m[0].startsWith('#CMP')) active.add(m[0]);
        }}
      }};
      const scanExpr = (e) => {{
        if (!e || typeof e !== 'object') return;
        if (e.expr_kind === 'node_ref' && typeof e.value === 'string' && e.value.startsWith('#C') && !e.value.startsWith('#CFG') && !e.value.startsWith('#CMP')) {{
          active.add(e.value);
        }}
        for (const v of Object.values(e)) {{
          if (Array.isArray(v)) v.forEach(scanExpr);
          else if (v && typeof v === 'object') scanExpr(v);
        }}
      }};
      for (const n of bundle.program.nodes) {{
        if (n.kind?.node_type !== 'ui') continue;
        if (!isNodeInActiveRoute(n.id, parents, nodeMap)) continue;
        if (n.kind.body?.body_kind === 'text') scanStr(n.kind.body.value.template);
        if (n.kind.body?.body_kind === 'options') (n.kind.body.value || []).forEach(scanStr);
        for (const a of (n.kind.args || [])) {{
          const v = a?.arg_kind === 'named' ? a.value?.value : a;
          if (!v) continue;
          if (v.arg_kind === 'node_ref' && typeof v.value === 'string' && v.value.startsWith('#C') && !v.value.startsWith('#CFG') && !v.value.startsWith('#CMP')) {{
            active.add(v.value);
          }} else if (v.arg_kind === 'str') {{
            scanStr(v.value);
          }} else if (v.arg_kind === 'expr') {{
            scanExpr(v.value?.kind || v.value);
          }}
        }}
      }}
      return Array.from(active);
    }}

    function syncActiveComputed() {{
      if (!wasmApp || typeof wasmApp.set_active_computed !== 'function') return;
      const hasRouter = (bundle?.program?.nodes || []).some(n => n.kind?.node_type === 'ui' && n.kind.widget === 'ROUTER');
      if (!hasRouter) return;
      try {{
        const ids = collectActiveComputedIds();
        const raw = wasmApp.set_active_computed(JSON.stringify(ids));
        const res = JSON.parse(raw);
        if (res && res.delta) Object.assign(signalsCache, res.delta);
      }} catch (_) {{}}
    }}

    function defaultValForSignal(sigId) {{
      const ty = signalTypes[sigId];
      if (ty === 'Str') return '';
      if (ty === 'Bool') return false;
      if (ty === 'I32' || ty === 'I64' || ty === 'U64' || ty === 'F64' || ty === 'Ts') return 0;
      if (ty && typeof ty === 'object') {{
        if ('Opt' in ty) return null;
        if ('List' in ty) return [];
        if ('Map' in ty || 'ModelRef' in ty || 'ExtType' in ty) return {{}};
      }}
      return null;
    }}

    function markDirtyPersist(sigId) {{
      if (sigId && persistedSet.has(sigId)) dirtyPersistedSet.add(sigId);
    }}

    function aionIdbPut(key, val) {{
      try {{
        if (typeof indexedDB === 'undefined') return;
        const req = indexedDB.open('aion_persist_db', 1);
        req.onupgradeneeded = () => {{
          const db = req.result;
          if (!db.objectStoreNames.contains('signals')) db.createObjectStore('signals');
        }};
        req.onsuccess = () => {{
          try {{
            const tx = req.result.transaction('signals', 'readwrite');
            tx.objectStore('signals').put(val, key);
          }} catch (_) {{}}
        }};
      }} catch (_) {{}}
    }}

    function flushPersisted() {{
      if (persistTimer) {{
        clearTimeout(persistTimer);
        persistTimer = null;
      }}
      if (dirtyPersistedSet.size === 0) return;
      const sigs = currentSignals();
      for (const id of dirtyPersistedSet) {{
        const key = STORAGE_PREFIX + id;
        try {{
          const raw = JSON.stringify(sigs[id]);
          if (raw && raw.length > 262144) {{
            aionIdbPut(key, sigs[id]);
            try {{ localStorage.removeItem(key); }} catch (_) {{}}
          }} else {{
            localStorage.setItem(key, raw);
          }}
        }} catch (_) {{
          aionIdbPut(key, sigs[id]);
        }}
      }}
      dirtyPersistedSet.clear();
    }}

    function scheduleSavePersisted() {{
      if (dirtyPersistedSet.size === 0 || persistTimer) return;
      persistTimer = setTimeout(() => {{
        persistTimer = null;
        flushPersisted();
      }}, 150);
    }}

    function setSignalSafe(sigId, rawVal) {{
      if (!wasmApp || !sigId) return null;
      const safeVal = (rawVal === undefined || rawVal === null) ? defaultValForSignal(sigId) : rawVal;
      signalsCache[sigId] = safeVal;
      markDirtyPersist(sigId);
      const serialized = JSON.stringify(safeVal);
      if (typeof wasmApp.set_signal_delta === 'function') {{
        const raw = wasmApp.set_signal_delta(sigId, serialized === undefined ? 'null' : serialized);
        try {{
          const parsed = JSON.parse(raw);
          if (parsed && parsed.delta) Object.assign(signalsCache, parsed.delta);
        }} catch (_) {{}}
        return raw;
      }}
      const raw = wasmApp.set_signal(sigId, serialized === undefined ? 'null' : serialized);
      try {{
        const parsed = JSON.parse(raw);
        if (parsed && parsed.signals) signalsCache = parsed.signals;
      }} catch (_) {{}}
      return raw;
    }}

    function initPersisted() {{
      for (const n of bundle.program.nodes) {{
        if (n.kind?.node_type === 'signal') {{
          signalTypes[n.id] = n.kind.ty;
          if (Boolean(n.kind.persist) && !Boolean(n.kind.sensitive)) {{
            persistedSet.add(n.id);
            try {{
              const raw = localStorage.getItem(STORAGE_PREFIX + n.id);
              if (raw !== null && raw !== 'undefined') setSignalSafe(n.id, JSON.parse(raw));
            }} catch (_) {{}}
          }}
        }}
      }}
    }}

    function savePersisted() {{
      scheduleSavePersisted();
    }}

    if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {{
      window.addEventListener('pagehide', flushPersisted);
    }}
    if (typeof document !== 'undefined' && typeof document.addEventListener === 'function') {{
      document.addEventListener('visibilitychange', () => {{
        if (document.visibilityState === 'hidden') flushPersisted();
      }});
    }}

    function coerceVal(sigId, rawVal) {{
      const ty = signalTypes[sigId];
      if (ty === 'I32') {{
        if (typeof rawVal === 'number') return Math.round(rawVal);
        const n = parseInt(rawVal, 10);
        return Number.isNaN(n) ? 0 : n;
      }}
      if (ty === 'F64') {{
        if (typeof rawVal === 'number') return rawVal;
        const n = parseFloat(rawVal);
        return Number.isNaN(n) ? 0 : n;
      }}
      if (ty === 'Bool') return truthy(rawVal);
      if (ty === 'Str') return String(rawVal ?? '');
      return rawVal;
    }}

    function extractSelectOptions(ui, signals) {{
      const optSig = getUiArg(ui, 'options', null);
      if (optSig && Array.isArray(signals[optSig])) {{
        const srcArr = signals[optSig];
        const valField = getUiArg(ui, 'value_field', null);
        const lblField = getUiArg(ui, 'label_field', null);
        const cacheKey = `${{optSig}}|${{valField || ''}}|${{lblField || ''}}`;
        const cached = selOptionsCache.get(cacheKey);
        if (cached && cached.ref === srcArr && cached.len === srcArr.length) {{
          return cached.opts;
        }}
        const opts = srcArr.map(entry => {{
          if (entry && typeof entry === 'object') {{
            const vf = valField || ('id' in entry ? 'id' : ('value' in entry ? 'value' : Object.keys(entry)[0]));
            const lf = lblField || ('name' in entry ? 'name' : ('label' in entry ? 'label' : vf));
            const v = entry[vf] ?? '';
            const l = entry[lf] ?? v;
            return {{ value: String(v), label: String(l) }};
          }}
          const s = String(entry ?? '');
          const bar = s.indexOf('|');
          return bar >= 0 ? {{ value: s.slice(0, bar), label: s.slice(bar + 1) }} : {{ value: s, label: s }};
        }});
        selOptionsCache.set(cacheKey, {{ ref: srcArr, len: srcArr.length, opts }});
        return opts;
      }}
      let raw = [];
      if (ui.body?.body_kind === 'options') raw = ui.body.value || [];
      else if (ui.body?.body_kind === 'text' && ui.body.value?.template) {{
        raw = ui.body.value.template.split(',').map(s => s.trim()).filter(Boolean);
      }} else if (ui.args?.[5]?.arg_kind === 'node_ref') {{
        const arr = signals[ui.args[5].value];
        if (Array.isArray(arr)) raw = arr.map(x => String(x));
      }}
      return raw.map(entry => {{
        const s = String(entry);
        const bar = s.indexOf('|');
        return bar >= 0 ? {{ value: s.slice(0, bar), label: s.slice(bar + 1) }} : {{ value: s, label: s }};
      }});
    }}

    function getUiArg(ui, name, posIndex) {{
      const args = ui?.args || [];
      if (name) {{
        const named = args.find(a => a?.arg_kind === 'named' && a.value?.key === name);
        if (named) return named.value?.value?.value;
      }}
      if (posIndex !== undefined && posIndex !== null) {{
        let pi = 0;
        for (const a of args) {{
          if (a?.arg_kind === 'named') continue;
          if (pi === posIndex) return a?.value;
          pi++;
        }}
      }}
      return undefined;
    }}

    function hasUiFlag(ui, name) {{
      const args = ui?.args || [];
      for (const a of args) {{
        if (a?.arg_kind === 'ident' && a.value === name) return true;
        if (a?.arg_kind === 'named' && a.value?.key === name) {{
          const inner = a.value?.value;
          if (!inner) return true;
          if (inner.arg_kind === 'bool') return Boolean(inner.value);
          if (inner.arg_kind === 'ident') return inner.value === 'true' || inner.value === 'on';
          if (inner.arg_kind === 'int') return inner.value !== 0;
          return true;
        }}
      }}
      return false;
    }}

    function applyBorderStyle(el, borderVal, borderW) {{
      const resolved = resolveColor(borderVal, null);
      if (!resolved) return;
      const s = String(resolved).trim();
      if (!s) return;
      const bw = (borderW !== undefined && borderW !== null) ? Number(borderW) : 1;
      el.style.border = s.startsWith('#') || s.startsWith('rgb') ? ((bw > 0 ? bw : 1) + 'px solid ' + s) : s;
      el.style.boxSizing = 'border-box';
    }}

    function applySurfaceBg(el, bg, bgEnd, gradDir) {{
      const c1 = resolveColor(bg, null);
      const c2 = resolveColor(bgEnd, null);
      if (c1 && c2) {{
        const d = String(gradDir || 'diag').toLowerCase();
        const angle = d === 'row' ? '90deg' : d === 'col' ? '180deg' : '135deg';
        el.style.background = `linear-gradient(${{angle}}, ${{c1}}, ${{c2}})`;
      }} else if (c1) {{
        el.style.background = c1;
      }}
    }}

    function resolveBoolProp(val) {{
      if (val === true) return true;
      if (typeof val === 'string' && (val.startsWith('#S') || val.startsWith('#C'))) {{
        return !!sigVal(val);
      }}
      return false;
    }}

    function applyVisualExtras(el, ui) {{
      const op = getUiArg(ui, 'opacity', null);
      if (op !== undefined && op !== null) el.style.opacity = String(op);
      const blur = getUiArg(ui, 'blur', null);
      if (blur !== undefined && blur !== null && Number(blur) > 0) {{
        el.style.backdropFilter = `blur(${{Number(blur)}}px)`;
        el.style.webkitBackdropFilter = `blur(${{Number(blur)}}px)`;
      }}
      const anim = getUiArg(ui, 'anim', null);
      if (anim && anim !== 'none') {{
        const ms = Number(getUiArg(ui, 'anim_ms', null) ?? 200);
        const kf = anim === 'slide_up' ? 'aionSlideUp' : anim === 'slide_left' ? 'aionSlideLeft' : anim === 'scale' ? 'aionScaleIn' : 'aionFadeIn';
        el.style.animation = `${{kf}} ${{ms}}ms cubic-bezier(0.16, 1, 0.3, 1) both`;
      }}
      const zIdx = getUiArg(ui, 'z', null);
      if (zIdx !== undefined && zIdx !== null) el.style.zIndex = String(zIdx);
      if (resolveBoolProp(getUiArg(ui, 'skeleton', null))) {{
        el.classList.add('aion-skeleton');
      }}
    }}

    function applyBtnStyle(el, ui) {{
      const bg = resolveColor(getUiArg(ui, 'bg', 3), '#2563EB');
      const bgEnd = resolveColor(getUiArg(ui, 'bg_end', null), null);
      const gradDir = getUiArg(ui, 'grad_dir', null);
      applySurfaceBg(el, bg, bgEnd, gradDir);
      applyBorderStyle(el, getUiArg(ui, 'border', null), getUiArg(ui, 'border_w', null));
      applyShadowStyle(el, getUiArg(ui, 'shadow', null));
      const hoverBg = resolveColor(getUiArg(ui, 'hover_bg', null), null);
      if (hoverBg) {{ el.setAttribute('data-hover-bg', '1'); el.style.setProperty('--aion-hover-bg', hoverBg); }}
      const activeBg = resolveColor(getUiArg(ui, 'active_bg', null), null);
      if (activeBg) {{ el.setAttribute('data-active-bg', '1'); el.style.setProperty('--aion-active-bg', activeBg); }}
      const focusRing = resolveColor(getUiArg(ui, 'focus_border', null), null)
        || resolveThemeTokenColor('accent_dark')
        || resolveThemeTokenColor('accent');
      if (focusRing) el.style.setProperty('--aion-focus-ring', focusRing);
      const padX = getUiArg(ui, 'pad_x', null);
      const padY = getUiArg(ui, 'pad_y', null);
      if (padX !== undefined || padY !== undefined) {{
        el.style.padding = `${{padY ?? 0}}px ${{padX ?? 0}}px`;
        el.style.boxSizing = 'border-box';
      }}
      applyVisualExtras(el, ui);
      const isDisabled = resolveBoolProp(getUiArg(ui, 'disabled', null));
      if (isDisabled) el.disabled = true;
      return isDisabled;
    }}

    function applyShadowStyle(el, shadowVal) {{
      if (!shadowVal) return;
      const s = String(shadowVal).trim().toLowerCase();
      if (s === 'none') el.style.boxShadow = 'none';
      else if (s === 'sm') el.style.boxShadow = '0 1px 3px rgba(15,23,42,.12), 0 1px 2px rgba(15,23,42,.06)';
      else if (s === 'md') el.style.boxShadow = '0 4px 12px rgba(15,23,42,.12), 0 2px 4px rgba(15,23,42,.08)';
      else if (s === 'lg') el.style.boxShadow = '0 12px 28px rgba(15,23,42,.18), 0 4px 10px rgba(15,23,42,.08)';
    }}

    function resolveThemeTokenColor(tokenName) {{
      if (!tokenName) return null;
      const dynVal = sigVal('#C___theme_' + tokenName);
      if (typeof dynVal === 'string' && dynVal.trim()) return dynVal.trim();
      const themeNode = (bundle?.program?.nodes || []).find(n => n.kind?.node_type === 'theme')?.kind;
      if (!themeNode || !Array.isArray(themeNode.tokens)) return null;
      const tok = themeNode.tokens.find(t => t.name === tokenName);
      if (!tok) return null;
      if (themeNode.mode_signal && tok.dark && truthy(sigVal(themeNode.mode_signal))) {{
        return tok.dark;
      }}
      return tok.light || null;
    }}

    function resolveColor(val, fallback) {{
      if (typeof val === 'string' && (val.startsWith('#S') || val.startsWith('#C'))) {{
        const resolved = sigVal(val);
        return (typeof resolved === 'string' && resolved.trim()) ? resolved.trim() : fallback;
      }}
      return (val !== undefined && val !== null && val !== '') ? val : fallback;
    }}

    function applyTxtStyle(el, ui) {{
      const isWrap = hasUiFlag(ui, 'wrap');
      const isEllipsis = hasUiFlag(ui, 'ellipsis');
      if (isWrap) {{
        el.style.whiteSpace = 'normal';
        el.style.wordBreak = 'break-word';
        el.style.lineHeight = '1.3';
        el.style.alignItems = 'flex-start';
      }} else if (isEllipsis) {{
        el.style.display = 'block';
        el.style.whiteSpace = 'nowrap';
        el.style.overflow = 'hidden';
        el.style.textOverflow = 'ellipsis';
      }}
      const align = getUiArg(ui, 'align', null);
      if (align) {{
        el.style.textAlign = String(align);
        el.style.justifyContent = align === 'center' ? 'center' : align === 'right' ? 'flex-end' : 'flex-start';
      }}
      const ls = getUiArg(ui, 'letter_spacing', null);
      if (ls !== undefined && ls !== null) el.style.letterSpacing = Number(ls) + 'px';
      const lh = getUiArg(ui, 'line_height', null);
      if (lh !== undefined && lh !== null) el.style.lineHeight = String(lh);
      if (hasUiFlag(ui, 'italic')) el.style.fontStyle = 'italic';
      const decs = [];
      if (hasUiFlag(ui, 'underline')) decs.push('underline');
      if (hasUiFlag(ui, 'strike')) decs.push('line-through');
      if (decs.length) el.style.textDecoration = decs.join(' ');
      const op = getUiArg(ui, 'opacity', null);
      if (op !== undefined && op !== null) el.style.opacity = String(op);
    }}

    function getDynamicListSig(ui) {{
      if (!ui || ui.widget !== 'LIST') return null;
      const named = (ui.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'bind' && a.value?.value?.arg_kind === 'node_ref');
      if (named) return named.value.value.value;
      const ref = (ui.args || []).find(a => a?.arg_kind === 'node_ref');
      return ref ? ref.value : null;
    }}

    function isInsideDynamicListTemplate(id, nodeMap, parentMap) {{
      let cur = id;
      while (cur) {{
        const p = parentMap[cur];
        if (!p) break;
        if (getDynamicListSig(nodeMap[p])) return true;
        cur = p;
      }}
      return false;
    }}

    function aionScreenSlug(id) {{
      return String(id || '').replace(/^#N_?/, '');
    }}
    function aionApplyHashQueryParams() {{
      try {{
        const hash = String(window.location.hash || '');
        const qIdx = hash.indexOf('?');
        if (qIdx < 0) return;
        const qs = new URLSearchParams(hash.slice(qIdx + 1));
        for (const [k, v] of qs.entries()) {{
          const sigId = k.startsWith('#') ? k : ('#S_' + k);
          if (!(sigId in signalTypes)) continue;
          const coerced = coerceVal(sigId, v);
          if (typeof setSignalSafe === 'function' && typeof wasmApp !== 'undefined' && wasmApp) {{
            setSignalSafe(sigId, coerced);
          }} else {{
            signals[sigId] = coerced;
            if (typeof markComputedDirty === 'function') markComputedDirty(sigId);
          }}
        }}
      }} catch (_) {{}}
    }}
    function aionResolveScreenFromHash(children) {{
      try {{
        const raw = decodeURIComponent(String(window.location.hash || '').replace(/^#\/?/, '')).split('?')[0].trim();
        if (!raw) return null;
        const firstSeg = raw.split('/')[0];
        for (const cid of children) {{
          if (cid === raw || cid === ('#' + raw) || aionScreenSlug(cid) === raw || aionScreenSlug(cid) === firstSeg) {{
            aionApplyHashQueryParams();
            return cid;
          }}
        }}
      }} catch (_) {{}}
      return null;
    }}
    let __aionHistoryBound = false;
    function initRouters() {{
      for (const n of bundle.program.nodes) {{
        const ui = n.kind;
        if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {{
          const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
          const fromHash = aionResolveScreenFromHash(children);
          const initial = fromHash || getUiArg(ui, 'initial', 0) || children[0];
          if (initial && !(n.id in activeScreens)) activeScreens[n.id] = initial;
        }}
      }}
      if (!__aionHistoryBound && typeof window !== 'undefined' && window.addEventListener) {{
        __aionHistoryBound = true;
        const syncFromUrl = () => {{
          for (const n of bundle.program.nodes) {{
            const ui = n.kind;
            if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {{
              const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
              const target = aionResolveScreenFromHash(children) || getUiArg(ui, 'initial', 0) || children[0];
              if (target && activeScreens[n.id] !== target) {{
                navigateTo(target, {{ skipPush: true }});
                return;
              }}
            }}
          }}
        }};
        window.addEventListener('popstate', syncFromUrl);
        window.addEventListener('hashchange', syncFromUrl);
      }}
    }}

    function evalUiVisible(ui, sigs, itemCtx) {{
      if (!ui) return true;
      const rawNamed = (ui.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'visible')?.value?.value;
      if (!rawNamed) return true;
      if (rawNamed.arg_kind === 'expr') {{
        const curSigs = sigs || (typeof currentSignals === 'function' ? currentSignals() : signals);
        return truthy(evalExpr.length >= 4 ? evalExpr(rawNamed.value, null, curSigs, itemCtx) : evalExpr(rawNamed.value, null, itemCtx));
      }}
      const v = rawNamed.value;
      if (rawNamed.arg_kind === 'node_ref' || (typeof v === 'string' && (v.startsWith('#S') || v.startsWith('#C')))) {{
        return truthy(sigs && (v in sigs) ? sigs[v] : sigVal(v));
      }}
      return truthy(v);
    }}

    function isNodeVisible(id, nodeMap, parentMap) {{
      if (isInsideDynamicListTemplate(id, nodeMap, parentMap)) return false;
      const curSigs = typeof currentSignals === 'function' ? currentSignals() : signals;
      let mc = id;
      while (mc) {{
        const mu = nodeMap[mc];
        if (mu?.widget === 'MODAL' && !truthy(sigVal(getUiArg(mu, 'open', 0)))) return false;
        if (!evalUiVisible(mu, curSigs, null)) return false;
        mc = parentMap[mc];
      }}
      let cur = id;
      while (cur) {{
        const p = parentMap[cur];
        if (!p) break;
        const pUi = nodeMap[p];
        if (pUi?.widget === 'ROUTER' && activeScreens[p] && activeScreens[p] !== cur) return false;
        cur = p;
      }}
      return true;
    }}

    function navigateTo(targetId, navOpts) {{
      for (const n of bundle.program.nodes) {{
        const ui = n.kind;
        if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {{
          const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
          if (children.includes(targetId)) {{
            activeScreens[n.id] = targetId;
            if (typeof syncActiveComputed === 'function') syncActiveComputed();
            if (!navOpts?.skipPush && typeof window !== 'undefined' && window.history && window.history.pushState) {{
              try {{
                const nextHash = '#/' + aionScreenSlug(targetId);
                if (window.location.hash !== nextHash) {{
                  window.history.pushState({{ aionScreen: targetId }}, '', nextHash);
                }}
              }} catch (_) {{}}
            }}
            renderStage();
            const screenUi = bundle.program.nodes.find(x => x.id === targetId)?.kind;
            if (screenUi) runNodeEvent(screenUi, 'init', null);
            return true;
          }}
        }}
      }}
      return false;
    }}

    function truthy(v) {{ return !(v === false || v === null || v === undefined || v === 0 || v === '' || v === 'false'); }}
    function clampPct(v) {{ const n = Number(v) || 0; return Math.max(0, Math.min(100, n)); }}
    function aionFmtTime(sec) {{
      const s = Math.max(0, Math.floor(Number(sec) || 0));
      const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60), r = s % 60;
      const p = n => String(n).padStart(2, '0');
      return h > 0 ? (p(h) + ':' + p(m) + ':' + p(r)) : (p(m) + ':' + p(r));
    }}
    function aionFmtMoney(val, sym) {{
      const n = Number(val) || 0;
      const s = sym !== undefined && sym !== null ? String(sym) : '$';
      return s + n.toLocaleString('en-US', {{ minimumFractionDigits: 2, maximumFractionDigits: 2 }});
    }}
    function aionFmtDate(raw, fmt) {{
      const s = String(raw ?? '').trim();
      if (!s) return '';
      const f = (fmt !== undefined && fmt !== null && String(fmt)) ? String(fmt) : 'YYYY-MM-DD HH:mm';
      const iso = /^(\d{{4}})-(\d{{2}})-(\d{{2}})(?:[T ](\d{{2}}):(\d{{2}})(?::(\d{{2}}))?)?/.exec(s);
      if (iso) {{
        return f
          .replaceAll('YYYY', iso[1])
          .replaceAll('MM', iso[2])
          .replaceAll('DD', iso[3])
          .replaceAll('HH', iso[4] || '00')
          .replaceAll('mm', iso[5] || '00')
          .replaceAll('ss', iso[6] || '00');
      }}
      const d = new Date(isNaN(Number(s)) ? s : Number(s));
      if (isNaN(d.getTime())) return s;
      const p = n => String(n).padStart(2, '0');
      return f
        .replaceAll('YYYY', String(d.getUTCFullYear()))
        .replaceAll('MM', p(d.getUTCMonth() + 1))
        .replaceAll('DD', p(d.getUTCDate()))
        .replaceAll('HH', p(d.getUTCHours()))
        .replaceAll('mm', p(d.getUTCMinutes()))
        .replaceAll('ss', p(d.getUTCSeconds()));
    }}
    function aionClipboard(text) {{
      const s = String(text ?? '');
      try {{
        if (navigator.clipboard && navigator.clipboard.writeText) {{
          navigator.clipboard.writeText(s).catch(() => {{}});
          return;
        }}
      }} catch (_) {{}}
      try {{
        const ta = document.createElement('textarea');
        ta.value = s;
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        document.body.appendChild(ta);
        ta.select();
        document.execCommand('copy');
        document.body.removeChild(ta);
      }} catch (_) {{}}
    }}
    function aionToUint8Array(raw) {{
      if (raw instanceof Uint8Array) return raw;
      if (Array.isArray(raw)) return new Uint8Array(raw);
      if (raw && typeof raw === 'object' && raw.bytes !== undefined) return aionToUint8Array(raw.bytes);
      if (typeof raw === 'string') {{
        if (raw.startsWith('data:')) {{
          const idx = raw.indexOf(',');
          const b64 = idx >= 0 ? raw.slice(idx + 1) : '';
          const bin = atob(b64);
          const u8 = new Uint8Array(bin.length);
          for (let i = 0; i < bin.length; i++) u8[i] = bin.charCodeAt(i);
          return u8;
        }}
        return new TextEncoder().encode(raw);
      }}
      return new Uint8Array(0);
    }}
    function aionDownloadBlob(data, filename, mime) {{
      try {{
        const u8 = aionToUint8Array(data);
        const fname = String(filename || (data && typeof data === 'object' && data.name) || 'download');
        const mimeType = String(mime || (data && typeof data === 'object' && data.mime) || 'application/octet-stream');
        const blob = new Blob([u8], {{ type: mimeType }});
        const url = URL.createObjectURL(blob);
        const a = document.createElement('a');
        a.href = url;
        a.download = fname;
        a.style.display = 'none';
        document.body.appendChild(a);
        a.click();
        setTimeout(() => {{ try {{ URL.revokeObjectURL(url); a.remove(); }} catch (_) {{}} }}, 1500);
      }} catch (e) {{
        console.warn('AION DOWNLOAD failed:', e);
      }}
    }}
    function aionBuildMultipartBody(obj) {{
      const fd = new FormData();
      const appendOne = (k, v) => {{
        if (v === undefined || v === null) return;
        if (v instanceof Blob) {{
          fd.append(k, v, v.name || k);
        }} else if (v instanceof Uint8Array) {{
          fd.append(k, new Blob([v], {{ type: 'application/octet-stream' }}), k);
        }} else if (typeof v === 'object' && ('bytes' in v)) {{
          const u8 = aionToUint8Array(v.bytes);
          const blob = new Blob([u8], {{ type: v.mime || 'application/octet-stream' }});
          fd.append(k, blob, v.name || k);
        }} else {{
          fd.append(k, String(v));
        }}
      }};
      for (const [k, v] of Object.entries(obj || {{}})) {{
        if (Array.isArray(v) && v.length > 0 && v.every(x => x instanceof Blob || (x && typeof x === 'object' && 'bytes' in x))) {{
          for (const item of v) appendOne(k, item);
        }} else {{
          appendOne(k, v);
        }}
      }}
      return fd;
    }}
    function aionIsBinaryResponse(ct, apiNode) {{
      const respProp = String((apiNode.props || []).find(p => p.key === 'response')?.value || '').toLowerCase();
      if (respProp === 'blob' || respProp === 'bytes') return true;
      if (apiNode.output && apiNode.output.out_kind === 'type' && String(apiNode.output.value || '').toLowerCase() === 'bytes') return true;
      const mime = (ct || '').split(';')[0].trim().toLowerCase();
      return mime === 'application/pdf' || mime === 'application/xml' || mime === 'text/xml'
        || mime === 'application/zip' || mime === 'text/csv' || mime === 'application/octet-stream'
        || mime.startsWith('image/');
    }}
    function aionFilenameFromDisposition(cd) {{
      if (!cd) return '';
      const m = /filename\*?=(?:UTF-8''|")?([^";\r\n]+)/i.exec(cd);
      return m ? decodeURIComponent(m[1].replace(/"/g, '').trim()) : '';
    }}
    function aionPickFiles(accept, multiple) {{
      return new Promise((resolve) => {{
        const inp = document.createElement('input');
        inp.type = 'file';
        if (accept) inp.accept = String(accept);
        if (multiple) inp.multiple = true;
        inp.style.display = 'none';
        let settled = false;
        const finish = (val) => {{
          if (settled) return;
          settled = true;
          try {{ inp.remove(); }} catch (_) {{}}
          resolve(val);
        }};
        inp.onchange = async () => {{
          const files = Array.from(inp.files || []);
          const out = [];
          for (const f of files) {{
            const ab = await f.arrayBuffer();
            out.push({{
              name: f.name,
              mime: f.type || 'application/octet-stream',
              bytes: Array.from(new Uint8Array(ab)),
              size: f.size
            }});
          }}
          finish(multiple ? out : (out[0] || null));
        }};
        inp.oncancel = () => finish(multiple ? [] : null);
        document.body.appendChild(inp);
        inp.click();
      }});
    }}
    function aionCanvasToPng(nodeId) {{
      try {{
        const cvs = document.querySelector('canvas[data-aion-id="' + String(nodeId || '') + '"]');
        if (!cvs) return [];
        const dataUrl = cvs.toDataURL('image/png');
        return Array.from(aionToUint8Array(dataUrl));
      }} catch (_) {{
        return [];
      }}
    }}
    function aionSum(arr, field) {{
      if (!Array.isArray(arr)) return 0;
      return arr.reduce((acc, el) => acc + (Number(field && el && typeof el === 'object' ? el[field] : el) || 0), 0);
    }}
    const sigVal = (id) => (typeof wasmApp !== 'undefined' && wasmApp) ? currentSignals()[id] : signals[id];

    function aionBeep() {{
      try {{
        const C = window.AudioContext || window.webkitAudioContext;
        const ctx = new C();
        [0, 0.25, 0.5].forEach(t => {{
          const o = ctx.createOscillator();
          const g = ctx.createGain();
          o.type = 'square';
          o.frequency.value = 880;
          g.gain.value = 0.15;
          o.connect(g); g.connect(ctx.destination);
          o.start(ctx.currentTime + t);
          o.stop(ctx.currentTime + t + 0.16);
        }});
      }} catch (_) {{}}
      try {{ if (navigator.vibrate) navigator.vibrate([200, 100, 200]); }} catch (_) {{}}
    }}

    function aionNotify(title, body) {{
      const fallback = () => showToast(title + (body ? ': ' + body : ''));
      try {{
        if (!('Notification' in window)) return fallback();
        if (Notification.permission === 'granted') {{ new Notification(title, {{ body }}); }}
        else if (Notification.permission !== 'denied') {{
          Notification.requestPermission().then(p => {{ if (p === 'granted') new Notification(title, {{ body }}); else fallback(); }});
        }} else fallback();
      }} catch (_) {{ fallback(); }}
    }}

    function startTicks() {{
      (window.__aionTimers || []).forEach(clearInterval);
      window.__aionTimers = [];
      for (const n of bundle.program.nodes) {{
        const ui = n.kind;
        if (ui?.node_type !== 'ui') continue;
        const evs = new Set((ui.events || []).map(e => e.event).filter(e => /^tick\d*$/.test(e)));
        for (const evName of evs) {{
          const ms = evName === 'tick' ? 1000 : Math.max(50, parseInt(evName.slice(4), 10) || 1000);
          window.__aionTimers.push(setInterval(async () => {{
            window.__aionTicking = true;
            try {{ await runNodeEvent(ui, evName, null); }} finally {{ window.__aionTicking = false; }}
          }}, ms));
        }}
      }}
    }}

    function normalizeKeyComboJs(raw) {{
      let ctrl = false, alt = false, shift = false, meta = false, key = '';
      for (const part of String(raw || '').split('+')) {{
        const p = part.trim();
        if (!p) continue;
        const l = p.toLowerCase();
        if (l === 'ctrl' || l === 'control' || l === 'cmd' || l === 'command' || l === 'mod') ctrl = true;
        else if (l === 'alt' || l === 'option' || l === 'opt') alt = true;
        else if (l === 'shift') shift = true;
        else if (l === 'meta' || l === 'super' || l === 'win') meta = true;
        else if (l === 'esc' || l === 'escape') key = 'Escape';
        else if (l === 'enter' || l === 'return') key = 'Enter';
        else if (l === 'tab') key = 'Tab';
        else if (l === 'space' || l === 'spacebar' || p === ' ') key = 'Space';
        else if (l === 'backspace') key = 'Backspace';
        else if (l === 'del' || l === 'delete') key = 'Delete';
        else if (l === 'up' || l === 'arrowup') key = 'ArrowUp';
        else if (l === 'down' || l === 'arrowdown') key = 'ArrowDown';
        else if (l === 'left' || l === 'arrowleft') key = 'ArrowLeft';
        else if (l === 'right' || l === 'arrowright') key = 'ArrowRight';
        else if (l === 'home') key = 'Home';
        else if (l === 'end') key = 'End';
        else if (l === 'pageup') key = 'PageUp';
        else if (l === 'pagedown') key = 'PageDown';
        else if (p.length === 1) key = p.toUpperCase();
        else if (/^f([1-9]|1[0-2])$/i.test(p)) key = p.toUpperCase();
        else key = p;
      }}
      if (!key) return '';
      const out = [];
      if (ctrl) out.push('Ctrl');
      if (alt) out.push('Alt');
      if (shift) out.push('Shift');
      if (meta) out.push('Meta');
      out.push(key);
      return out.join('+');
    }}

    function eventToKeyCombo(e) {{
      const k = e.key;
      if (!k || k === 'Control' || k === 'Shift' || k === 'Alt' || k === 'Meta') return '';
      const isMac = /Mac|iPhone|iPad/i.test(navigator.platform || navigator.userAgent || '');
      const parts = [];
      if (e.ctrlKey || (isMac && e.metaKey)) parts.push('Ctrl');
      if (e.altKey) parts.push('Alt');
      if (e.shiftKey) parts.push('Shift');
      if (!isMac && e.metaKey) parts.push('Meta');
      parts.push(k === ' ' ? 'Space' : k);
      return normalizeKeyComboJs(parts.join('+'));
    }}

    function startKeyShortcuts() {{
      if (window.__aionKeyHandler) window.removeEventListener('keydown', window.__aionKeyHandler);
      window.__aionKeyHandler = async (e) => {{
        const combo = eventToKeyCombo(e);
        if (!combo) return;
        const inInput = ['INPUT', 'TEXTAREA', 'SELECT'].includes(document.activeElement?.tagName);
        const hasMod = e.ctrlKey || e.metaKey || e.altKey;
        if (inInput && !hasMod && combo !== 'Escape') return;
        const inactiveScreens = new Set();
        for (const n of bundle.program.nodes) {{
          if (n.kind?.node_type === 'ui' && n.kind.widget === 'ROUTER') {{
            const active = activeScreens[n.id];
            for (const c of (n.kind.body?.body_kind === 'children' ? n.kind.body.value : [])) {{
              if (c !== active) inactiveScreens.add(c);
            }}
          }}
        }}
        for (const n of bundle.program.nodes) {{
          const ui = n.kind;
          if (ui?.node_type !== 'ui' || ui.widget === 'INP' || inactiveScreens.has(n.id)) continue;
          const matching = (ui.events || []).filter(ev => ev.event.startsWith('key:') && normalizeKeyComboJs(ev.event.slice(4)) === combo);
          if (matching.length) {{
            e.preventDefault();
            for (const evName of new Set(matching.map(m => m.event))) {{
              await runNodeEvent(ui, evName, null);
            }}
          }}
        }}
      }};
      window.addEventListener('keydown', window.__aionKeyHandler);
    }}

    function showToast(msg) {{
      const el = document.getElementById('toast');
      el.textContent = msg;
      el.style.display = 'block';
      clearTimeout(window._toastTimer);
      window._toastTimer = setTimeout(() => el.style.display = 'none', 3000);
    }}

    function splitTplArgs(s) {{
      const out = [];
      let cur = '', quote = null, depth = 0;
      for (let i = 0; i < s.length; i++) {{
        const ch = s[i];
        if (quote) {{ cur += ch; if (ch === quote) quote = null; continue; }}
        if (ch === '"' || ch === "'") {{ quote = ch; cur += ch; continue; }}
        if (ch === '(') {{ depth++; cur += ch; continue; }}
        if (ch === ')') {{ depth = Math.max(0, depth - 1); cur += ch; continue; }}
        if (ch === ',' && depth === 0) {{ out.push(cur.trim()); cur = ''; continue; }}
        cur += ch;
      }}
      if (cur.trim()) out.push(cur.trim());
      return out;
    }}

    function evalTplVal(expr, signals, itemCtx) {{
      const qIdx = expr.indexOf('??');
      if (qIdx !== -1) {{
        const lhs = evalTplVal(expr.slice(0, qIdx).trim(), signals, itemCtx);
        if (lhs === undefined || lhs === null) return evalTplVal(expr.slice(qIdx + 2).trim(), signals, itemCtx);
        return lhs;
      }}
      if ((expr.startsWith('"') && expr.endsWith('"')) || (expr.startsWith("'") && expr.endsWith("'"))) return expr.slice(1, -1);
      if (expr === 'true') return true;
      if (expr === 'false') return false;
      if (expr === 'null') return null;
      if (/^-?\d+(\.\d+)?$/.test(expr)) return Number(expr);
      if (expr === 'index') return itemCtx?.index;
      if (expr === 'item') return itemCtx?.item;
      if (expr.startsWith('item.')) {{
        if (!itemCtx || itemCtx.item === undefined) return undefined;
        let cur = itemCtx.item;
        for (const p of expr.slice(5).split('.')) {{
          if (cur && typeof cur === 'object' && p in cur) cur = cur[p];
          else return null;
        }}
        return cur;
      }}
      if (expr.startsWith('#')) {{
        const dot = expr.indexOf('.');
        const sigId = dot === -1 ? expr : expr.slice(0, dot);
        if (!signals || !(sigId in signals)) return undefined;
        let cur = signals[sigId];
        if (dot !== -1) {{
          for (const p of expr.slice(dot + 1).split('.')) {{
            if (cur && typeof cur === 'object' && p in cur) cur = cur[p];
            else return null;
          }}
        }}
        return cur;
      }}
      if (itemCtx?.locals && Object.prototype.hasOwnProperty.call(itemCtx.locals, expr)) return itemCtx.locals[expr];
      return undefined;
    }}

    function resolveText(tpl, signals, itemCtx) {{
      const sigs = signals || currentSignals();
      return String(tpl ?? '').replace(/\{{([^{{}}]+)\}}/g, (m, raw) => {{
        const expr = raw.trim();
        const fnMatch = /^([A-Z_][A-Z0-9_]*)\((.*)\)$/.exec(expr);
        if (fnMatch) {{
          const fn = fnMatch[1];
          const args = splitTplArgs(fnMatch[2]).map(a => evalTplVal(a, sigs, itemCtx));
          if (fn === 'FMT_MONEY') return aionFmtMoney(args[0] ?? 0, args[1]);
          if (fn === 'FMT_TIME') return aionFmtTime(args[0] ?? 0);
          if (fn === 'FMT_DATE') return aionFmtDate(args[0] ?? '', args[1]);
          if (fn === 'ROUND') {{ const n = Number(args[0] ?? 0) || 0, d = Math.max(0, Math.trunc(Number(args[1] ?? 0) || 0)), f = Math.pow(10, d); return String(Math.round(n * f) / f); }}
          if (fn === 'ABS') return String(Math.abs(Number(args[0] ?? 0) || 0));
          if (fn === 'FLOOR') return String(Math.floor(Number(args[0] ?? 0) || 0));
          if (fn === 'CEIL') return String(Math.ceil(Number(args[0] ?? 0) || 0));
          if (fn === 'UPPER') return String(args[0] ?? '').toUpperCase();
          if (fn === 'LOWER') return String(args[0] ?? '').toLowerCase();
          if (fn === 'TRIM') return String(args[0] ?? '').trim();
          if (fn === 'TO_STR') return String(args[0] ?? '');
        }}
        const val = evalTplVal(expr, sigs, itemCtx);
        if (val === undefined) return m;
        if (val === null) return '';
        return (typeof val === 'object') ? JSON.stringify(val) : String(val);
      }});
    }}

    function evalExpr(expr, resObj, signals, itemCtx) {{
      if (!expr || !expr.kind) return null;
      const k = expr.kind.expr_kind;
      const v = expr.kind.value;
      if (k === 'int' || k === 'float' || k === 'str' || k === 'bool') return v;
      if (k === 'node_ref') {{
        if (typeof ensureComputedFresh === 'function') ensureComputedFresh(v);
        return signals[v];
      }}
      if (k === 'ident') {{
        if (itemCtx?.locals && Object.prototype.hasOwnProperty.call(itemCtx.locals, v)) return itemCtx.locals[v];
        if (v === 'res') return resObj;
        if (v === 'item') return itemCtx?.item;
        if (v === 'index') return itemCtx?.index;
        if (v === 'cur') return itemCtx?.cur;
        if (v === 'err') return itemCtx?.err;
        return null;
      }}
      if (k === 'member') {{
        if (v.object?.kind?.expr_kind === 'node_ref' && typeof v.object.kind.value === 'string' && /^#E(?!XT)[A-Za-z0-9_]+$/.test(v.object.kind.value)) {{
          return v.field;
        }}
        const obj = evalExpr(v.object, resObj, signals, itemCtx);
        return obj && typeof obj === 'object' ? obj[v.field] : null;
      }}
      if (k === 'object') {{
        const obj = {{}};
        for (const [key, valExpr] of v) obj[key] = evalExpr(valExpr, resObj, signals, itemCtx);
        return obj;
      }}
      if (k === 'list') return (v || []).map(x => evalExpr(x, resObj, signals, itemCtx));
      if (k === 'call') {{
        const cn = v.callee?.kind?.value;
        const evArgs = (v.args || []).map(a => evalExpr(a, resObj, signals, itemCtx));
        if (cn === 'LIST_PUSH') return [...(Array.isArray(evArgs[0]) ? evArgs[0] : []), evArgs[1]];
        if (cn === 'UID') return 'id' + Date.now().toString(36) + Math.random().toString(36).slice(2, 8);
        if (cn === 'NOW') return Date.now();
        if (cn === 'FMT_TIME') return aionFmtTime(evArgs[0]);
        if (cn === 'FMT_MONEY') return aionFmtMoney(evArgs[0], evArgs[1]);
        if (cn === 'FMT_DATE') return aionFmtDate(evArgs[0], evArgs[1]);
        if (cn === 'SUM') return aionSum(evArgs[0], evArgs[1]);
        if (cn === 'SUM_WHERE') {{
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const sf = String(evArgs[1] ?? '');
          const wf = String(evArgs[2] ?? '');
          const mv = evArgs[3];
          return arr.reduce((acc, el) => (el && typeof el === 'object' && el[wf] == mv) ? acc + (Number(el[sf]) || 0) : acc, 0);
        }}
        if (cn === 'COUNT') return Array.isArray(evArgs[0]) ? evArgs[0].length : 0;
        if (cn === 'COUNT_WHERE') {{
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const wf = String(evArgs[1] ?? '');
          const mv = evArgs[2];
          return arr.filter(el => el && typeof el === 'object' && el[wf] == mv).length;
        }}
        if (cn === 'MIN') return Math.min(Number(evArgs[0]) || 0, Number(evArgs[1]) || 0);
        if (cn === 'MAX') return Math.max(Number(evArgs[0]) || 0, Number(evArgs[1]) || 0);
        if (cn === 'CLAMP') {{
          const val = Number(evArgs[0]) || 0;
          const lo = Number(evArgs[1]) || 0;
          const hi = Number(evArgs[2]) || 0;
          return Math.min(Math.max(val, Math.min(lo, hi)), Math.max(lo, hi));
        }}
        if (cn === 'CANVAS_TO_PNG') {{
          const rawArg = k.args?.[0]?.kind;
          const targetId = rawArg?.expr_kind === 'node_ref' ? rawArg.value : String(evArgs[0] ?? '');
          return aionCanvasToPng(targetId);
        }}
        if (cn === 'MAP_GET') {{
          const obj = evArgs[0];
          const key = String(evArgs[1] ?? '');
          const def = evArgs.length > 2 ? evArgs[2] : null;
          return (obj && typeof obj === 'object' && Object.prototype.hasOwnProperty.call(obj, key)) ? obj[key] : def;
        }}
        if (cn === 'FILTER') {{
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const wf = String(evArgs[1] ?? '');
          const mv = evArgs[2];
          return arr.filter(el => el && typeof el === 'object' && el[wf] == mv);
        }}
        if (cn === 'FIND') {{
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const wf = String(evArgs[1] ?? '');
          const mv = evArgs[2];
          const found = arr.find(el => el && typeof el === 'object' && el[wf] == mv);
          return found !== undefined ? found : null;
        }}
        if (cn === 'AT') {{
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const idx = Math.trunc(Number(evArgs[1] ?? -1));
          return (idx >= 0 && idx < arr.length) ? arr[idx] : null;
        }}
        if (cn.endsWith('.is_online')) return typeof navigator !== 'undefined' ? Boolean(navigator.onLine) : true;
        if (cn.endsWith('.status')) return (typeof navigator !== 'undefined' && !navigator.onLine) ? 'offline' : 'online';
        if (cn === 'FILTER_CONTAINS') {{
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const fld = String(evArgs[1] ?? '');
          const q = String(evArgs[2] ?? '').trim().toLowerCase();
          if (!q) return [...arr];
          return arr.filter(el => {{
            const val = (el && typeof el === 'object') ? el[fld] : el;
            return String(val ?? '').toLowerCase().includes(q);
          }});
        }}
        if (cn === 'SORT_BY') {{
          const arr = Array.isArray(evArgs[0]) ? [...evArgs[0]] : [];
          const fld = String(evArgs[1] ?? '');
          const desc = String(evArgs[2] ?? 'asc').toLowerCase() === 'desc';
          arr.sort((a, b) => {{
            const av = (a && typeof a === 'object') ? a[fld] : a;
            const bv = (b && typeof b === 'object') ? b[fld] : b;
            const an = Number(av), bn = Number(bv);
            let cmp = (!Number.isNaN(an) && !Number.isNaN(bn) && av !== '' && bv !== '')
              ? (an - bn)
              : String(av ?? '').localeCompare(String(bv ?? ''));
            return desc ? -cmp : cmp;
          }});
          return arr;
        }}
        if (cn === 'ABS') return Math.abs(Number(evArgs[0]) || 0);
        if (cn === 'FLOOR') return Math.floor(Number(evArgs[0]) || 0);
        if (cn === 'CEIL') return Math.ceil(Number(evArgs[0]) || 0);
        if (cn === 'SQRT') return Math.sqrt(Number(evArgs[0]) || 0);
        if (cn === 'POW') return Math.pow(Number(evArgs[0]) || 0, Number(evArgs[1]) || 0);
        if (cn === 'HYPOT') return Math.hypot(Number(evArgs[0]) || 0, Number(evArgs[1]) || 0);
        if (cn === 'SIN') return Math.sin(Number(evArgs[0]) || 0);
        if (cn === 'COS') return Math.cos(Number(evArgs[0]) || 0);
        if (cn === 'TAN') return Math.tan(Number(evArgs[0]) || 0);
        if (cn === 'ASIN') return Math.asin(Number(evArgs[0]) || 0);
        if (cn === 'ACOS') return Math.acos(Number(evArgs[0]) || 0);
        if (cn === 'ATAN') return Math.atan(Number(evArgs[0]) || 0);
        if (cn === 'ATAN2') return Math.atan2(Number(evArgs[0]) || 0, Number(evArgs[1]) || 0);
        if (cn === 'LN') return Math.log(Number(evArgs[0]) || 0);
        if (cn === 'LOG10') return Math.log10(Number(evArgs[0]) || 0);
        if (cn === 'EXP') return Math.exp(Number(evArgs[0]) || 0);
        if (cn === 'LERP') {{ const a = Number(evArgs[0]) || 0, b = Number(evArgs[1]) || 0, t = Number(evArgs[2]) || 0; return a + (b - a) * t; }}
        if (cn === 'SIGN') return Math.sign(Number(evArgs[0]) || 0);
        if (cn === 'RAD') return (Number(evArgs[0]) || 0) * Math.PI / 180;
        if (cn === 'DEG') return (Number(evArgs[0]) || 0) * 180 / Math.PI;
        if (cn === 'PI') return Math.PI;
        if (cn === 'AVG') {{
          const list = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          if (!list.length) return 0;
          const fld = evArgs[1];
          let tot = 0;
          for (const it of list) tot += Number((fld && it && typeof it === 'object') ? it[fld] : it) || 0;
          return tot / list.length;
        }}
        if (cn === 'DATE_PARSE') {{
          const raw = String(evArgs[0] ?? '').trim();
          if (!raw) return 0;
          if (/^-?\d+$/.test(raw)) return Number(raw);
          const ms = Date.parse(raw.includes('T') || raw.includes(' ') ? (raw.endsWith('Z') ? raw : raw + 'Z') : raw + 'T00:00:00Z');
          return Number.isNaN(ms) ? 0 : ms;
        }}
        if (cn === 'DATE_ADD') {{
          const ts = Number(evArgs[0]) || 0, amt = Math.trunc(Number(evArgs[1]) || 0), u = String(evArgs[2] ?? 'days').toLowerCase();
          if (u.startsWith('ms')) return ts + amt;
          if (u.startsWith('s')) return ts + amt * 1000;
          if (u === 'm' || u.startsWith('min')) return ts + amt * 60000;
          if (u.startsWith('h')) return ts + amt * 3600000;
          if (u.startsWith('d')) return ts + amt * 86400000;
          if (u.startsWith('w')) return ts + amt * 604800000;
          const d = new Date(ts);
          if (u.startsWith('mo')) d.setUTCMonth(d.getUTCMonth() + amt);
          else if (u.startsWith('y')) d.setUTCFullYear(d.getUTCFullYear() + amt);
          return d.getTime();
        }}
        if (cn === 'DATE_DIFF') {{
          const diff = (Number(evArgs[0]) || 0) - (Number(evArgs[1]) || 0), u = String(evArgs[2] ?? 'days').toLowerCase();
          if (u.startsWith('ms')) return diff;
          if (u.startsWith('s')) return diff / 1000;
          if (u === 'm' || u.startsWith('min')) return diff / 60000;
          if (u.startsWith('h')) return diff / 3600000;
          if (u.startsWith('w')) return diff / 604800000;
          return diff / 86400000;
        }}
        if (cn === 'DATE_PARTS') {{
          const d = new Date(Number(evArgs[0]) || 0);
          return {{ year: d.getUTCFullYear(), month: d.getUTCMonth() + 1, day: d.getUTCDate(), hour: d.getUTCHours(), minute: d.getUTCMinutes(), second: d.getUTCSeconds(), weekday: d.getUTCDay() }};
        }}
        if (cn === 'SLICE') {{
          const list = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const s = Math.trunc(Number(evArgs[1]) || 0);
          return evArgs.length > 2 ? list.slice(s, Math.trunc(Number(evArgs[2]) || 0)) : list.slice(s);
        }}
        if (cn === 'REVERSE') return Array.isArray(evArgs[0]) ? [...evArgs[0]].reverse() : [];
        if (cn === 'UNIQUE') {{
          const list = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const fld = evArgs[1];
          const seen = new Set(), out = [];
          for (const it of list) {{
            const k = String((fld && it && typeof it === 'object') ? it[fld] : it);
            if (!seen.has(k)) {{ seen.add(k); out.push(it); }}
          }}
          return out;
        }}
        if (cn === 'PLUCK') {{
          const list = Array.isArray(evArgs[0]) ? evArgs[0] : [], fld = String(evArgs[1] ?? '');
          return list.map(it => (it && typeof it === 'object') ? it[fld] : null);
        }}
        if (cn === 'GROUP_BY') {{
          const list = Array.isArray(evArgs[0]) ? evArgs[0] : [], fld = String(evArgs[1] ?? ''), out = {{}};
          for (const it of list) {{
            const k = String((it && typeof it === 'object') ? (it[fld] ?? '') : it);
            if (!out[k]) out[k] = [];
            out[k].push(it);
          }}
          return out;
        }}
        if (cn === 'KEYS') return (evArgs[0] && typeof evArgs[0] === 'object' && !Array.isArray(evArgs[0])) ? Object.keys(evArgs[0]) : [];
        if (cn === 'MERGE') return Object.assign({{}}, (evArgs[0] && typeof evArgs[0] === 'object') ? evArgs[0] : {{}}, (evArgs[1] && typeof evArgs[1] === 'object') ? evArgs[1] : {{}});
        if (cn === 'STARTS_WITH') return String(evArgs[0] ?? '').startsWith(String(evArgs[1] ?? ''));
        if (cn === 'ENDS_WITH') return String(evArgs[0] ?? '').endsWith(String(evArgs[1] ?? ''));
        if (cn === 'SUBSTR') {{
          const chars = Array.from(String(evArgs[0] ?? ''));
          let s = Math.trunc(Number(evArgs[1]) || 0);
          if (s < 0) s = Math.max(0, chars.length + s);
          const len = evArgs.length > 2 ? Math.max(0, Math.trunc(Number(evArgs[2]) || 0)) : (chars.length - s);
          return chars.slice(s, s + len).join('');
        }}
        if (cn === 'PAD_LEFT') return String(evArgs[0] ?? '').padStart(Math.max(0, Math.trunc(Number(evArgs[1]) || 0)), String(evArgs[2] ?? ' ')[0] || ' ');
        if (cn === 'PAD_RIGHT') return String(evArgs[0] ?? '').padEnd(Math.max(0, Math.trunc(Number(evArgs[1]) || 0)), String(evArgs[2] ?? ' ')[0] || ' ');
        if (cn === 'URL_ENCODE') return encodeURIComponent(String(evArgs[0] ?? ''));
        if (cn === 'URL_DECODE') {{ try {{ return decodeURIComponent(String(evArgs[0] ?? '').replace(/\+/g, ' ')); }} catch {{ return String(evArgs[0] ?? ''); }} }}
        if (cn === 'BASE64_ENCODE') {{ try {{ return btoa(unescape(encodeURIComponent(String(evArgs[0] ?? '')))); }} catch {{ return ''; }} }}
        if (cn === 'BASE64_DECODE') {{ try {{ return decodeURIComponent(escape(atob(String(evArgs[0] ?? '').trim()))); }} catch {{ return ''; }} }}
        if (cn === 'CSV_PARSE') {{
          const txt = String(evArgs[0] ?? '');
          const rows = []; let row = [], cur = '', inQ = false;
          for (let i = 0; i < txt.length; i++) {{
            const c = txt[i];
            if (inQ) {{
              if (c === '"' && txt[i + 1] === '"') {{ cur += '"'; i++; }}
              else if (c === '"') inQ = false;
              else cur += c;
            }} else if (c === '"') inQ = true;
            else if (c === ',') {{ row.push(cur); cur = ''; }}
            else if (c === '\r' || c === '\n') {{
              if (c === '\r' && txt[i + 1] === '\n') i++;
              row.push(cur); cur = ''; rows.push(row); row = [];
            }} else cur += c;
          }}
          if (cur.length || row.length) {{ row.push(cur); rows.push(row); }}
          if (rows.length < 2) return [];
          const hdr = rows[0].map(h => h.trim());
          return rows.slice(1).filter(r => !(r.length === 1 && r[0] === '')).map(r => {{
            const o = {{}}; hdr.forEach((h, idx) => o[h] = r[idx] ?? ''); return o;
          }});
        }}
        if (cn === 'CSV_STRINGIFY') {{
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          if (!arr.length) return '';
          const hdr = [];
          for (const r of arr) if (r && typeof r === 'object') for (const k of Object.keys(r)) if (!hdr.includes(k)) hdr.push(k);
          const esc = (v) => {{ const s = String(v ?? ''); return /[,"\n\r]/.test(s) ? '"' + s.replace(/"/g, '""') + '"' : s; }};
          return [hdr.map(esc).join(','), ...arr.map(r => hdr.map(h => esc(r?.[h])).join(','))].join('\n');
        }}
        if (cn === 'RAND') return Math.random();
        if (cn === 'RAND_INT') {{
          const a = Math.trunc(Number(evArgs[0]) || 0), b = Math.trunc(Number(evArgs[1]) || 100);
          const lo = Math.min(a, b), hi = Math.max(a, b);
          return lo + Math.floor(Math.random() * (hi - lo + 1));
        }}
        if (cn === 'TO_INT') return Math.trunc(Number(evArgs[0]) || 0);
        if (cn === 'TO_FLOAT') return Number(evArgs[0]) || 0;
        if (cn === 'TO_STR') return String(evArgs[0] ?? '');
        if (cn === 'TRIM') return String(evArgs[0] ?? '').trim();
        if (cn === 'LOWER') return String(evArgs[0] ?? '').toLowerCase();
        if (cn === 'UPPER') return String(evArgs[0] ?? '').toUpperCase();
        if (cn === 'LEN') {{
          const x = evArgs[0];
          if (Array.isArray(x) || typeof x === 'string') return x.length;
          if (x && typeof x === 'object') return Object.keys(x).length;
          return 0;
        }}
        if (cn === 'CONTAINS') {{
          const h = evArgs[0], n = evArgs[1];
          if (Array.isArray(h)) return h.includes(n);
          if (typeof h === 'string') return h.includes(String(n ?? ''));
          if (h && typeof h === 'object') return Object.prototype.hasOwnProperty.call(h, String(n ?? ''));
          return false;
        }}
        if (cn === 'ROUND') {{
          const d = Math.pow(10, Number(evArgs[1]) || 0);
          return Math.round((Number(evArgs[0]) || 0) * d) / d;
        }}
        return null;
      }}
      if (k === 'binary') {{
        if (v.op === 'Coalesce') {{
          const l = evalExpr(v.left, resObj, signals, itemCtx);
          return (l !== null && l !== undefined) ? l : evalExpr(v.right, resObj, signals, itemCtx);
        }}
        const l = evalExpr(v.left, resObj, signals, itemCtx);
        const r = evalExpr(v.right, resObj, signals, itemCtx);
        switch (v.op) {{
          case 'Add': return (typeof l === 'string' || typeof r === 'string') ? (String(l ?? '') + String(r ?? '')) : ((Number(l) || 0) + (Number(r) || 0));
          case 'Sub': return (Number(l) || 0) - (Number(r) || 0);
          case 'Mul': return (Number(l) || 0) * (Number(r) || 0);
          case 'Div': return Number(r) ? (Number(l) / Number(r)) : 0;
          case 'Eq': return l === r;
          case 'Ne': return l !== r;
          case 'Lt': return Number(l) < Number(r);
          case 'Le': return Number(l) <= Number(r);
          case 'Gt': return Number(l) > Number(r);
          case 'Ge': return Number(l) >= Number(r);
          case 'And': return truthy(l) && truthy(r);
          case 'Or': return truthy(l) || truthy(r);
        }}
      }}
      if (k === 'not') return !truthy(evalExpr(v, resObj, signals, itemCtx));
      if (k === 'ternary') {{
        return truthy(evalExpr(v.cond, resObj, signals, itemCtx))
          ? evalExpr(v.then_expr, resObj, signals, itemCtx)
          : evalExpr(v.else_expr, resObj, signals, itemCtx);
      }}
      return null;
    }}

    function refreshTexts() {{
      const sigs = currentSignals();
      for (const el of document.querySelectorAll('[data-template]')) {{
        const nextText = resolveText(el.dataset.template, sigs, null);
        if (el.textContent !== nextText) el.textContent = nextText;
      }}
    }}

{client_ext_js}

    async function runNodeEvent(ui, evName, itemCtx) {{
      const handlers = (ui.events || []).filter(e => e.event === evName);
      if (!handlers.length) return;
      const state = {{ needsRender: false, aborted: false }};

      async function execActionList(actions, ctx, depth) {{
        for (const inner of (actions || [])) {{
          await execAction(inner, ctx, depth);
          if (state.aborted) return;
        }}
      }}

      async function execAction(act, ctx, depth) {{
        if (!act || depth > 16 || state.aborted) return;
        const signals = currentSignals();
        if (act.action_kind === 'block') {{
          const childCtx = {{ ...(ctx || {{}}), locals: {{ ...(ctx?.locals || {{}}) }} }};
          await execActionList(act.actions, childCtx, depth + 1);
          return;
        }}
        if (act.action_kind === 'let' || act.action_kind === 'assign_local') {{
          if (!ctx.locals) ctx.locals = {{}};
          ctx.locals[act.name] = evalExpr(act.value, null, signals, ctx);
          return;
        }}
        if (act.action_kind === 'for') {{
          const list = evalExpr(act.iter, null, signals, ctx);
          if (Array.isArray(list)) {{
            if (!ctx.locals) ctx.locals = {{}};
            const hadItem = Object.prototype.hasOwnProperty.call(ctx.locals, act.item);
            const prevItem = ctx.locals[act.item];
            const hasIdx = Boolean(act.index);
            const hadIdx = hasIdx && Object.prototype.hasOwnProperty.call(ctx.locals, act.index);
            const prevIdx = hasIdx ? ctx.locals[act.index] : undefined;
            for (let i = 0; i < list.length; i++) {{
              ctx.locals[act.item] = list[i];
              if (hasIdx) ctx.locals[act.index] = i;
              await execActionList(act.actions, ctx, depth + 1);
              if (state.aborted) break;
            }}
            if (hadItem) ctx.locals[act.item] = prevItem; else delete ctx.locals[act.item];
            if (hasIdx) {{ if (hadIdx) ctx.locals[act.index] = prevIdx; else delete ctx.locals[act.index]; }}
          }}
          return;
        }}
        if (act.action_kind === 'if') {{
          if (truthy(evalExpr(act.cond, null, signals, ctx))) {{
            await execActionList(act.then_actions, ctx, depth + 1);
          }} else if (act.else_actions) {{
            await execActionList(act.else_actions, ctx, depth + 1);
          }}
          return;
        }}
        if (act.action_kind === 'generic' && act.name === 'RUN') {{
          const actId = act.args?.[0]?.kind?.value;
          const actNode = actionMap[actId] || (bundle?.program?.nodes || []).find(n => n.id === actId && n.kind?.node_type === 'action');
          if (actNode) {{
            const params = actNode.kind.params || [];
            const callLocals = {{ ...(ctx?.locals || {{}}) }};
            for (let pi = 0; pi < params.length; pi++) {{
              const argExpr = act.args?.[pi + 1];
              callLocals[params[pi].name] = argExpr ? evalExpr(argExpr, null, signals, ctx) : null;
            }}
            const callCtx = {{ ...(ctx || {{}}), locals: callLocals }};
            await execActionList(actNode.kind.actions, callCtx, depth + 1);
          }}
          return;
        }}
        await execSingleAction(act, ctx);
      }}

      async function execSingleAction(act, itemCtx) {{
        let signals = currentSignals();
        if (act.action_kind === 'generic') {{
          if (act.name === 'NAV') {{
            const target = act.args?.[0]?.kind?.value;
            if (target) {{
              flushPersisted();
              navigateTo(target);
              state.needsRender = false;
            }}
            return;
          }}
          if (act.name === 'BEEP') {{ aionBeep(); return; }}
          if (act.name === 'CLIPBOARD') {{
            const txt = evalExpr(act.args?.[0], null, signals, itemCtx);
            aionClipboard(txt);
            return;
          }}
          if (act.name === 'DOWNLOAD') {{
            const evArg = (idx) => evalExpr(act.args?.[idx], null, signals, itemCtx);
            aionDownloadBlob(evArg(0), act.args?.[1] ? evArg(1) : undefined, act.args?.[2] ? evArg(2) : undefined);
            return;
          }}
          if (act.name === 'NOTIFY') {{
            aionNotify(
              resolveText(String(evalExpr(act.args?.[0], null, signals, itemCtx) ?? ''), signals, itemCtx),
              resolveText(String(evalExpr(act.args?.[1], null, signals, itemCtx) ?? ''), signals, itemCtx)
            );
            return;
          }}
          if (act.name === 'SETAT') {{
            const sigId = act.args?.[0]?.kind?.value;
            const idx = Number(evalExpr(act.args?.[1], null, signals, itemCtx));
            const val = evalExpr(act.args?.[2], null, signals, itemCtx);
            if (sigId && Array.isArray(signals[sigId]) && idx >= 0 && idx < signals[sigId].length) {{
              const cur = [...signals[sigId]];
              cur[idx] = val;
              setSignalSafe(sigId, cur);
              state.needsRender = true;
            }}
            return;
          }}
          if (act.name === 'PUSH') {{
            const sigId = act.args?.[0]?.kind?.value;
            const elem = evalExpr(act.args?.[1], null, signals, itemCtx);
            if (sigId) {{
              const cur = Array.isArray(signals[sigId]) ? [...signals[sigId]] : [];
              cur.push(elem);
              setSignalSafe(sigId, cur);
              state.needsRender = true;
            }}
            return;
          }}
          if (act.name === 'REMOVE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const target = evalExpr(act.args?.[1], null, signals, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {{
              const cur = [...signals[sigId]];
              if (typeof target === 'number') cur.splice(target, 1);
              else {{ const idx = cur.indexOf(target); if (idx >= 0) cur.splice(idx, 1); }}
              setSignalSafe(sigId, cur);
              state.needsRender = true;
            }}
            return;
          }}
          if (act.name === 'UPDATE_WHERE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, signals, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, signals, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {{
              const curList = signals[sigId].map((el) => {{
                if (el && typeof el === 'object' && el[field] === matchVal) {{
                  const curCtx = {{ ...(itemCtx || {{}}), cur: el }};
                  const patch = evalExpr(act.args?.[3], null, signals, curCtx);
                  if (patch && typeof patch === 'object') {{
                    return {{ ...el, ...patch }};
                  }}
                }}
                return el;
              }});
              setSignalSafe(sigId, curList);
              state.needsRender = true;
            }}
            return;
          }}
          if (act.name === 'REMOVE_WHERE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, signals, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, signals, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {{
              const cur = signals[sigId].filter((el) => !(el && typeof el === 'object' && el[field] === matchVal));
              setSignalSafe(sigId, cur);
              state.needsRender = true;
            }}
            return;
          }}
          if (act.name && act.name.includes('.')) {{
            const dotIdx = act.name.indexOf('.');
            const alias = act.name.slice(0, dotIdx);
            const method = act.name.slice(dotIdx + 1);
            const evArgs = (act.args || []).map(a => evalExpr(a, null, signals, itemCtx));
            try {{
              await invokeClientExt(alias, method, evArgs);
            }} catch (err) {{
              await triggerErrHandler(ui, evName, err, itemCtx);
              state.aborted = true;
            }}
            return;
          }}
        }}
        if (act.action_kind === 'set') {{
          const extCall = extractExtMemberCall(act.value);
          let nextVal;
          const setCallKind = act.value?.kind;
          const setCallVal = setCallKind?.expr_kind === 'call' ? (setCallKind.value || setCallKind) : null;
          if (setCallVal?.callee?.kind?.expr_kind === 'ident' && (setCallVal.callee.kind.value === 'PICK_FILE' || setCallVal.callee.kind.value === 'PICK_FILES')) {{
            const isMulti = setCallVal.callee.kind.value === 'PICK_FILES';
            const acc = setCallVal.args?.[0] ? evalExpr(setCallVal.args[0], null, signals, itemCtx) : undefined;
            nextVal = await aionPickFiles(acc, isMulti);
          }} else if (extCall) {{
            const evArgs = extCall.args.map(a => evalExpr(a, null, signals, itemCtx));
            try {{
              nextVal = await invokeClientExt(extCall.alias, extCall.method, evArgs);
            }} catch (err) {{
              await triggerErrHandler(ui, evName, err, itemCtx);
              state.aborted = true;
              return;
            }}
          }} else {{
            nextVal = evalExpr(act.value, null, signals, itemCtx);
          }}
          setSignalSafe(act.signal, nextVal);
          state.needsRender = true;
          return;
        }}
        if (act.action_kind === 'toast') {{
          showToast(resolveText(String(evalExpr(act.message, null, signals, itemCtx) ?? ''), signals, itemCtx));
          return;
        }}
        if (act.action_kind === 'call') {{
          const apiNode = bundle.program.nodes.find(n => n.id === act.api)?.kind;
          if (!apiNode) return;
          const payload = evalExpr(act.payload, null, signals, itemCtx) || {{}};
          const srvNode = bundle.program.nodes.find(n => n.id === apiNode.srv_ref)?.kind;
          const isRemote = srvNode?.node_type === 'srv' && String(srvNode.protocol || '').toUpperCase() === 'REMOTE';
          let base = (window.__AION_API_BASE_URL__ || bundle.apiBaseUrl || '').replace(/\/+$/, '');
          if (isRemote) {{
            const urlProp = (srvNode.props || []).find(p => p.key === 'url')?.value;
            if (urlProp) base = String(urlProp).replace(/\/+$/, '');
          }}
          const buildHeaders = (isProto, isMultipart) => {{
            const headers = isMultipart
              ? {{ 'Accept': 'application/json' }}
              : {{ 'Content-Type': 'application/json', 'Accept': 'application/json' }};
            if (isRemote) {{
              const authProp = (srvNode.props || []).find(p => p.key === 'auth')?.value;
              if (typeof authProp === 'string' && authProp) {{
                if (authProp.startsWith('#S') || authProp.startsWith('#C')) {{
                  const tok = sigVal(authProp);
                  if (tok) headers['Authorization'] = 'Bearer ' + String(tok);
                }} else {{
                  const resolvedAuth = resolveText(authProp, currentSignals(), itemCtx);
                  if (resolvedAuth) headers['Authorization'] = resolvedAuth;
                }}
              }}
              const applyHdrs = (propsList) => {{
                const hMap = (propsList || []).find(p => p.key === 'headers')?.value;
                if (hMap && typeof hMap === 'object' && !Array.isArray(hMap)) {{
                  const curSigs = currentSignals();
                  for (const [hk, hv] of Object.entries(hMap)) {{
                    if (typeof hv === 'string' && (hv.startsWith('#S') || hv.startsWith('#C'))) {{
                      const v = curSigs[hv];
                      if (v !== undefined && v !== null && String(v) !== '') headers[hk] = String(v);
                    }} else if (typeof hv === 'string') {{
                      headers[hk] = resolveText(hv, curSigs, itemCtx);
                    }} else if (hv !== undefined && hv !== null) {{
                      headers[hk] = String(hv);
                    }}
                  }}
                }}
              }};
              applyHdrs(srvNode.props);
              applyHdrs(apiNode.props);
            }}
            if (isProto && !isMultipart) {{
              headers['Content-Type'] = 'application/x-protobuf';
              headers['Accept'] = 'application/x-protobuf';
            }}
            return headers;
          }};
          const remaining = {{ ...payload }};
          let resolvedPath = String(apiNode.path || '');
          resolvedPath = resolvedPath.replace(/:([A-Za-z_][A-Za-z0-9_]*)|\{{([A-Za-z_][A-Za-z0-9_]*)\}}/g, (m, k1, k2) => {{
            const key = k1 || k2;
            if (key in remaining) {{
              const v = remaining[key];
              delete remaining[key];
              return encodeURIComponent(String(v ?? ''));
            }}
            return m;
          }});
          const method = apiNode.method.toUpperCase();
          let finalUrl = base + resolvedPath;
          if ((method === 'GET' || method === 'DELETE') && Object.keys(remaining).length > 0) {{
            const qs = new URLSearchParams();
            for (const [k, v] of Object.entries(remaining)) {{
              if (v !== undefined && v !== null) qs.append(k, String(v));
            }}
            const qstr = qs.toString();
            if (qstr) finalUrl += (finalUrl.includes('?') ? '&' : '?') + qstr;
          }}
          try {{
            const isMultipart = Boolean((apiNode.props || []).find(p => p.key === 'multipart')?.value)
              || Object.values(remaining).some(v => v instanceof Blob || (v && typeof v === 'object' && 'bytes' in v && 'name' in v));
            const isProto = !isMultipart && Boolean(
              (apiNode.props || []).find(p => p.key === 'proto')?.value
              ?? (srvNode && srvNode.props || []).find(p => p.key === 'proto')?.value
            );
            const nodeMap = isProto
              ? Object.fromEntries(((bundle && bundle.program && bundle.program.nodes) || []).map(n => [n.id, n.kind]))
              : null;
            const makeReqBody = () => (method === 'GET' || method === 'DELETE')
              ? undefined
              : (isMultipart
                  ? aionBuildMultipartBody(remaining)
                  : (isProto
                      ? (typeof wasmApp.encode_proto_in === 'function'
                          ? wasmApp.encode_proto_in(act.api, JSON.stringify(remaining))
                          : encodeProtoMessage(remaining, apiNode.input_fields, nodeMap))
                      : JSON.stringify(remaining)));
            let resp = await fetch(finalUrl, {{
              method,
              headers: buildHeaders(isProto, isMultipart),
              body: makeReqBody()
            }});
            const on401Act = isRemote && ((srvNode.props || []).find(p => p.key === 'on_401' || p.key === 'refresh')?.value);
            if (resp.status === 401 && typeof on401Act === 'string' && on401Act.startsWith('#ACT') && !itemCtx?.__aion401Retry) {{
              await runNodeEvent(
                {{ events: [{{ event: '__on_401', action: {{ action_kind: 'generic', name: 'RUN', args: [{{ kind: {{ value: on401Act }} }}] }} }}] }},
                '__on_401',
                {{ ...(itemCtx || {{}}), __aion401Retry: true }}
              );
              resp = await fetch(finalUrl, {{
                method,
                headers: buildHeaders(isProto, isMultipart),
                body: makeReqBody()
              }});
            }}
            const ct = (resp.headers.get('content-type') || '').toLowerCase();
            let data;
            if (isProto && ct.includes('protobuf')) {{
              data = typeof wasmApp.decode_proto_out === 'function'
                ? JSON.parse(wasmApp.decode_proto_out(act.api, new Uint8Array(await resp.arrayBuffer())))
                : decodeProtoMessage(new Uint8Array(await resp.arrayBuffer()), apiNode.output, nodeMap);
            }} else if (resp.ok && aionIsBinaryResponse(ct, apiNode)) {{
              const u8 = new Uint8Array(await resp.arrayBuffer());
              data = {{
                bytes: Array.from(u8),
                mime: ct.split(';')[0].trim() || 'application/octet-stream',
                name: aionFilenameFromDisposition(resp.headers.get('content-disposition')) || 'download'
              }};
            }} else {{
              data = await resp.json().catch(() => ({{}}));
            }}
            const acceptStatus = (apiNode.props || []).find(p => p.key === 'accept_status')?.value;
            const isAccepted = resp.ok || (Array.isArray(acceptStatus) && acceptStatus.includes(resp.status));
            if (!isAccepted) {{
              const httpErr = new Error((data && data.error) || ('HTTP ' + resp.status));
              httpErr.status = resp.status;
              httpErr.body = data;
              throw httpErr;
            }}
            if (act.bind) {{
              const nextVal = evalExpr(act.bind.value, data, currentSignals(), itemCtx);
              setSignalSafe(act.bind.signal, nextVal);
              state.needsRender = true;
            }}
          }} catch (err) {{
            await triggerErrHandler(ui, evName, err, itemCtx);
            state.aborted = true;
          }}
        }}
      }}

      for (const handler of handlers) {{
        const signals = currentSignals();
        if (handler.guard && !truthy(evalExpr(handler.guard, null, signals, itemCtx))) continue;
        state.aborted = false;
        const rootCtx = {{ ...(itemCtx || {{}}), locals: {{ ...(itemCtx?.locals || {{}}) }} }};
        await execAction(handler.action, rootCtx, 0);
      }}

      if (state.needsRender) {{
        savePersisted();
        renderStage();
      }}
    }}

    async function handleNodeClick(ui) {{ return runNodeEvent(ui, 'tap', null); }}

    // Swipe-to-reveal actions for dynamic LIST rows (`swipe_start` / `swipe_end`).
    function wrapSwipeRow(rowEl, startId, endId, nodeMap, signals, itemCtx) {{
      const wrap = document.createElement('div');
      wrap.className = 'aion-swipe-row';
      wrap.style.cssText = 'position:relative;overflow:hidden;flex:none;border-radius:' + (rowEl.style.borderRadius || '0');
      const makePanel = (id, side) => {{
        if (!id) return null;
        const panel = document.createElement('div');
        panel.style.cssText = 'position:absolute;top:0;bottom:0;display:flex;align-items:stretch;' + side + ':0;';
        const c = renderDynamicNode(id, nodeMap, signals, itemCtx);
        if (c) {{
          c.style.height = '100%';
          c.style.borderRadius = '0';
          c.style.border = 'none';
          c.style.boxSizing = 'border-box';
          panel.appendChild(c);
        }}
        wrap.appendChild(panel);
        return panel;
      }};
      const startPanel = makePanel(startId, 'left');
      const endPanel = makePanel(endId, 'right');
      const fg = document.createElement('div');
      fg.style.cssText = 'position:relative;touch-action:pan-y;background:#FFFFFF;';
      fg.appendChild(rowEl);
      wrap.appendChild(fg);
      let x = 0, startX = 0, startY = 0, base = 0, dragging = false, moved = false;
      const maxStart = () => (startPanel ? startPanel.offsetWidth : 0);
      const maxEnd = () => (endPanel ? endPanel.offsetWidth : 0);
      const setX = (v, animate) => {{
        x = Math.max(-maxEnd(), Math.min(maxStart(), v));
        fg.style.transition = animate ? 'transform .18s ease-out' : 'none';
        fg.style.transform = 'translateX(' + x + 'px)';
      }};
      fg.addEventListener('pointerdown', ev => {{
        if (ev.button !== undefined && ev.button !== 0) return;
        dragging = true; moved = false;
        startX = ev.clientX; startY = ev.clientY; base = x;
      }});
      fg.addEventListener('pointermove', ev => {{
        if (!dragging) return;
        const dx = ev.clientX - startX, dy = ev.clientY - startY;
        if (!moved) {{
          if (Math.abs(dx) < 6 || Math.abs(dx) < Math.abs(dy)) return;
          moved = true;
          try {{ fg.setPointerCapture(ev.pointerId); }} catch (_) {{}}
        }}
        setX(base + dx, false);
      }});
      const endDrag = () => {{
        if (!dragging) return;
        dragging = false;
        if (!moved) return;
        if (x > 0) setX(x > maxStart() / 2 ? maxStart() : 0, true);
        else setX(-x > maxEnd() / 2 ? -maxEnd() : 0, true);
      }};
      fg.addEventListener('pointerup', endDrag);
      fg.addEventListener('pointercancel', endDrag);
      fg.addEventListener('click', ev => {{
        if (moved) {{ moved = false; ev.stopPropagation(); ev.preventDefault(); }}
        else if (x !== 0) {{ setX(0, true); ev.stopPropagation(); ev.preventDefault(); }}
      }}, true);
      return wrap;
    }}

    function renderDynamicNode(tplId, nodeMap, signals, itemCtx) {{
      const ui = nodeMap[tplId];
      if (!ui || ui.node_type !== 'ui') return null;
      if (!evalUiVisible(ui, signals, itemCtx)) return null;
      if (ui.widget === 'TXT') {{
        const span = document.createElement('span');
        span.style.fontSize = (getUiArg(ui, 'size', 0) ?? 14) + 'px';
        span.style.fontWeight = String(getUiArg(ui, 'weight', 1) ?? 400);
        span.style.color = resolveColor(getUiArg(ui, 'color', 2), '#0F172A');
        const wArg = (ui?.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'w')?.value?.value;
        if (wArg) {{
          span.style.display = 'inline-block';
          span.style.boxSizing = 'border-box';
          span.style.flexShrink = '0';
          if (wArg.arg_kind === 'percent') span.style.width = wArg.value + '%';
          else if (typeof wArg.value === 'number') span.style.width = wArg.value + 'px';
        }}
        const maxWArg = (ui?.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'max_w')?.value?.value;
        if (maxWArg && typeof maxWArg.value === 'number') {{
          span.style.maxWidth = maxWArg.value + 'px';
        }}
        const alignArg = getUiArg(ui, 'align', null);
        if (alignArg === 'center' || alignArg === 'right' || alignArg === 'left') span.style.textAlign = alignArg;
        if (getUiArg(ui, 'ellipsis', null) === true) {{
          span.style.overflow = 'hidden';
          span.style.textOverflow = 'ellipsis';
          span.style.whiteSpace = 'nowrap';
          if (!span.style.display) span.style.display = 'block';
        }} else if (getUiArg(ui, 'wrap', null) === true) {{
          span.style.whiteSpace = 'normal';
          span.style.wordBreak = 'break-word';
        }}
        if (ui.body?.body_kind === 'text') span.textContent = resolveText(ui.body.value.template, signals, itemCtx);
        return span;
      }}
      if (ui.widget === 'ICON') {{
        const size = getUiArg(ui, 'size', 0) ?? 24;
        const color = resolveColor(getUiArg(ui, 'color', 1), '#0F172A');
        const name = ui.body?.body_kind === 'text' ? resolveText(ui.body.value.template, signals, itemCtx).trim() : '';
        const d = (bundle.icons && bundle.icons[name]) || '';
        const el = document.createElement('span');
        el.style.display = 'inline-flex';
        el.style.alignItems = 'center';
        el.style.justifyContent = 'center';
        el.style.flexShrink = '0';
        el.style.pointerEvents = 'none';
        const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
        svg.setAttribute('viewBox', '0 0 24 24');
        svg.setAttribute('width', String(size));
        svg.setAttribute('height', String(size));
        svg.setAttribute('fill', 'none');
        svg.setAttribute('stroke', color);
        svg.setAttribute('stroke-width', '2');
        svg.setAttribute('stroke-linecap', 'round');
        svg.setAttribute('stroke-linejoin', 'round');
        if (d) {{
          const p = document.createElementNS('http://www.w3.org/2000/svg', 'path');
          p.setAttribute('d', d);
          svg.appendChild(p);
        }}
        el.appendChild(svg);
        return el;
      }}
      if (ui.widget === 'BTN') {{
        const btn = document.createElement('button');
        btn.className = 'aion-btn';
        btn.style.display = 'inline-flex';
        btn.style.alignItems = 'center';
        btn.style.justifyContent = 'center';
        btn.style.width = (getUiArg(ui, 'w', 0) ?? 90) + 'px';
        btn.style.height = (getUiArg(ui, 'h', 1) ?? 32) + 'px';
        btn.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
        const isDisabled = applyBtnStyle(btn, ui);
        btn.onclick = () => {{ if (!isDisabled) runNodeEvent(ui, 'tap', itemCtx); }};
        for (const ch of (ui.body?.body_kind === 'children' ? ui.body.value : [])) {{
          const c = renderDynamicNode(ch, nodeMap, signals, itemCtx);
          if (c) btn.appendChild(c);
        }}
        return btn;
      }}
      const div = document.createElement('div');
      div.style.display = 'flex';
      const dir = getUiArg(ui, 'dir', 0);
      div.style.flexDirection = (dir === 'h' || dir === 'row') ? 'row' : 'column';
      const j = getUiArg(ui, 'justify', 1);
      div.style.justifyContent = (j === 'sb' || j === 'space_between') ? 'space-between' : (j === 'sa' || j === 'space_around') ? 'space-around' : (j === 'c' || j === 'center') ? 'center' : (j === 'e' || j === 'end') ? 'flex-end' : 'flex-start';
      const al = getUiArg(ui, 'align', 2);
      div.style.alignItems = (al === 's' || al === 'start') ? 'flex-start' : (al === 'e' || al === 'end') ? 'flex-end' : (al === 'st' || al === 'stretch') ? 'stretch' : 'center';
      div.style.gap = (getUiArg(ui, 'gap', 3) ?? 8) + 'px';
      const pad = getUiArg(ui, 'pad', null);
      const padX = getUiArg(ui, 'pad_x', null) ?? pad;
      const padY = getUiArg(ui, 'pad_y', null) ?? pad;
      div.style.padding = (padY !== undefined ? padY : 0) + 'px ' + (padX !== undefined ? padX : 0) + 'px';
      const bg = resolveColor(getUiArg(ui, 'bg', null), null);
      const bgEnd = resolveColor(getUiArg(ui, 'bg_end', null), null);
      if (bg && bgEnd) applySurfaceBg(div, bg, bgEnd, getUiArg(ui, 'grad_dir', null));
      else div.style.background = bg || 'transparent';
      div.style.borderRadius = (getUiArg(ui, 'r', null) ?? 0) + 'px';
      const bdr = resolveColor(getUiArg(ui, 'border', null), null);
      if (bdr) applyBorderStyle(div, bdr, getUiArg(ui, 'border_w', null)); else div.style.border = 'none';
      applyShadowStyle(div, getUiArg(ui, 'shadow', null));
      const wArg = (ui?.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'w')?.value?.value;
      if (wArg) {{
        if (wArg.arg_kind === 'percent') {{
          div.style.width = wArg.value + '%';
          div.style.flexShrink = '0';
        }} else if (typeof wArg.value === 'number') {{
          div.style.width = wArg.value + 'px';
          div.style.flexShrink = '0';
        }}
      }}
      const hArg = (ui?.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'h')?.value?.value;
      if (hArg) {{
        if (hArg.arg_kind === 'percent') div.style.minHeight = hArg.value + '%';
        else if (typeof hArg.value === 'number') div.style.minHeight = hArg.value + 'px';
      }}
      for (const ch of (ui.body?.body_kind === 'children' ? ui.body.value : [])) {{
        const c = renderDynamicNode(ch, nodeMap, signals, itemCtx);
        if (c) div.appendChild(c);
      }}
      if ((ui.events || []).some(ev => ev.event === 'context')) {{
        div.addEventListener('contextmenu', e => {{
          e.preventDefault();
          e.stopPropagation();
          runNodeEvent(ui, 'context', itemCtx);
        }});
      }}
      return div;
    }}

    let lastRenderW = window.innerWidth;
    let lastRenderH = window.innerHeight;
    let pendingResizeRender = false;
    function isFormControlFocused() {{
      return ['INPUT', 'TEXTAREA', 'SELECT'].includes(document.activeElement?.tagName);
    }}
    function handleViewportResize() {{
      if (isFormControlFocused()) {{
        pendingResizeRender = true;
        return;
      }}
      pendingResizeRender = false;
      renderStage();
    }}
    function handleFocusOutAfterResize() {{
      if (!pendingResizeRender) return;
      setTimeout(() => {{
        if (!pendingResizeRender || isFormControlFocused()) return;
        pendingResizeRender = false;
        if (window.innerWidth !== lastRenderW || window.innerHeight !== lastRenderH) {{
          renderStage();
        }}
      }}, 250);
    }}

    function renderStage() {{
      if (typeof recomputeComputedSignals === 'function') recomputeComputedSignals();
      if (window.__aionTicking && isFormControlFocused()) {{
        if (typeof updateSignalsUI === 'function') updateSignalsUI();
        else if (typeof refreshTexts === 'function') refreshTexts();
        return;
      }}
      lastRenderW = window.innerWidth;
      lastRenderH = window.innerHeight;
      pendingResizeRender = false;
      const stage = document.getElementById('stage');
      const w = Math.max(320, window.innerWidth);
      const h = Math.max(480, window.innerHeight);
      const layout = JSON.parse(wasmApp.compute_layout_json(w, h));
      const signals = currentSignals();

      const prevActive = document.activeElement;
      const focusSnapshot = (prevActive && prevActive.dataset && prevActive.dataset.aionId)
        ? {{
            id: prevActive.dataset.aionId,
            start: typeof prevActive.selectionStart === 'number' ? prevActive.selectionStart : null,
            end: typeof prevActive.selectionEnd === 'number' ? prevActive.selectionEnd : null
          }}
        : null;
      stage.style.width = layout.viewport.width + 'px';
      stage.style.height = layout.viewport.height + 'px';
      stage.innerHTML = '';

      const nodeMap = {{}};
      for (const n of bundle.program.nodes) nodeMap[n.id] = n.kind;
      const parentMap = {{}};
      for (const [id, b] of Object.entries(layout.boxes)) {{
        if (b.parent) parentMap[id] = b.parent;
      }}
      initRouters();

      const elMap = {{}};
      const scrollContainers = new Set();
      function findScrollAncestor(id) {{
        let cur = parentMap[id];
        while (cur) {{
          if (scrollContainers.has(cur) && elMap[cur]) return cur;
          cur = parentMap[cur];
        }}
        return null;
      }}

      for (const id of layout.paint_order) {{
        const box = layout.boxes[id];
        const ui = nodeMap[id];
        if (!box || !ui || ui.node_type !== 'ui') continue;
        if (!isNodeVisible(id, nodeMap, parentMap)) continue;

        let el;
        if (ui.widget === 'BTN') {{
          el = document.createElement('button');
          el.className = 'aion-node aion-btn';
          el.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
          const isDisabled = applyBtnStyle(el, ui);
          el.onclick = () => {{ if (!isDisabled) handleNodeClick(ui); }};
        }} else if (ui.widget === 'INP') {{
          const isMultiline = hasUiFlag(ui, 'multiline');
          const inpEl = document.createElement(isMultiline ? 'textarea' : 'input');
          const floatLabel = getUiArg(ui, 'label', null);
          const focusBorder = resolveColor(getUiArg(ui, 'focus_border', null), null);
          inpEl.className = floatLabel ? 'aion-inp' : 'aion-node aion-inp';
          if (!isMultiline) {{
            const inpType = String(getUiArg(ui, 'type', null) || 'text');
            inpEl.type = inpType;
            const minV = getUiArg(ui, 'min', null);
            const maxV = getUiArg(ui, 'max', null);
            const stepV = getUiArg(ui, 'step', null);
            if (minV !== undefined && minV !== null) inpEl.min = String(minV);
            if (maxV !== undefined && maxV !== null) inpEl.max = String(maxV);
            if (stepV !== undefined && stepV !== null) inpEl.step = String(stepV);
            if (inpType === 'range') {{
              inpEl.style.accentColor = focusBorder || '#2563EB';
              inpEl.style.padding = '0';
              inpEl.style.cursor = 'pointer';
            }}
          }}
          else {{ inpEl.style.padding = '8px 12px'; inpEl.style.resize = 'none'; }}
          const boundSig = getUiArg(ui, 'bind', 4);
          const bg = resolveColor(getUiArg(ui, 'bg', 3), '#FFFFFF');
          inpEl.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
          inpEl.style.background = bg;
          const inpColor = resolveColor(getUiArg(ui, 'color', null), null);
          if (inpColor) inpEl.style.color = inpColor;
          applyBorderStyle(inpEl, getUiArg(ui, 'border', null));
          applyShadowStyle(inpEl, getUiArg(ui, 'shadow', null));
          const phColor = resolveColor(getUiArg(ui, 'placeholder_color', null), null);
          if (phColor) inpEl.style.setProperty('--aion-ph', phColor);
          if (focusBorder) inpEl.style.setProperty('--aion-focus-border', focusBorder);
          if (floatLabel) inpEl.placeholder = ' ';
          else if (ui.body?.body_kind === 'text') inpEl.placeholder = ui.body.value.template;
          if (boundSig) {{
            inpEl.dataset.aionId = id;
            inpEl.value = signals[boundSig] ?? '';
            const debounceMs = Math.max(0, Number(getUiArg(ui, 'debounce_ms', null) ?? 0) || 0);
            let inpTimer = null;
            inpEl.addEventListener('input', e => {{
              const val = e.target.value;
              const applyInput = () => {{
                setSignalSafe(boundSig, coerceVal(boundSig, val));
                savePersisted();
                refreshTexts();
              }};
              if (debounceMs > 0) {{
                if (inpTimer) clearTimeout(inpTimer);
                inpTimer = setTimeout(() => {{
                  inpTimer = null;
                  applyInput();
                }}, debounceMs);
              }} else {{
                applyInput();
              }}
            }});
          }}
          if (floatLabel) {{
            const wrap = document.createElement('div');
            wrap.className = 'aion-node aion-inp-wrap' + (isMultiline ? ' aion-multiline' : '');
            wrap.style.setProperty('--aion-inp-bg', bg);
            if (phColor) wrap.style.setProperty('--aion-ph', phColor);
            if (focusBorder) wrap.style.setProperty('--aion-focus-border', focusBorder);
            const lblEl = document.createElement('label');
            lblEl.className = 'aion-inp-lbl';
            lblEl.textContent = resolveText(String(floatLabel), signals, null);
            wrap.appendChild(inpEl);
            wrap.appendChild(lblEl);
            el = wrap;
          }} else {{
            el = inpEl;
          }}
          if ((ui.events || []).some(ev => ev.event.startsWith('key:'))) {{
            el.addEventListener('keydown', async e => {{
              const combo = eventToKeyCombo(e);
              if (!combo) return;
              const matching = (ui.events || []).filter(ev => ev.event.startsWith('key:') && normalizeKeyComboJs(ev.event.slice(4)) === combo);
              if (matching.length) {{
                e.preventDefault();
                e.stopPropagation();
                for (const evName of new Set(matching.map(m => m.event))) {{
                  await runNodeEvent(ui, evName, null);
                }}
              }}
            }});
          }}
        }} else if (ui.widget === 'SEL' || ui.widget === 'SELECT') {{
          const boundSig = getUiArg(ui, 'bind', 4);
          const radius = getUiArg(ui, 'r', 2) ?? 6;
          const bg = resolveColor(getUiArg(ui, 'bg', 3), '#FFFFFF');
          const selColor = resolveColor(getUiArg(ui, 'color', null), '#0F172A');
          const isSearchable = getUiArg(ui, 'searchable', null) === true;
          const opts = extractSelectOptions(ui, signals);
          const curVal = boundSig ? String(signals[boundSig] ?? '') : '';
          if (isSearchable) {{
            el = document.createElement('button');
            el.type = 'button';
            el.className = 'aion-node aion-sel';
            el.style.borderRadius = radius + 'px';
            el.style.background = bg;
            el.style.color = selColor;
            el.style.display = 'flex';
            el.style.alignItems = 'center';
            el.style.justifyContent = 'space-between';
            el.style.padding = '0 10px';
            el.style.cursor = 'pointer';
            el.style.border = '1px solid #CBD5E1';
            applyBorderStyle(el, getUiArg(ui, 'border', null));
            applyShadowStyle(el, getUiArg(ui, 'shadow', null));
            const placeholder = getUiArg(ui, 'placeholder', null) || (ui.body?.body_kind === 'text' ? (ui.body.value?.template || 'Buscar...') : 'Buscar...');
            const matched = opts.find(o => o.value === curVal);
            el.textContent = (matched ? resolveText(matched.label, signals, null) : (curVal || placeholder)) + ' ▾';
            el.addEventListener('click', ev => {{
              ev.stopPropagation();
              document.querySelectorAll('.aion-search-pop').forEach(p => p.remove());
              const rect = el.getBoundingClientRect();
              const pop = document.createElement('div');
              pop.className = 'aion-search-pop';
              pop.style.cssText = 'position:fixed;z-index:99999;background:#FFFFFF;border:1px solid #CBD5E1;border-radius:10px;box-shadow:0 12px 32px rgba(15,23,42,.18);padding:8px;display:flex;flex-direction:column;gap:6px;';
              pop.style.left = Math.max(8, Math.min(rect.left, window.innerWidth - Math.max(rect.width, 240) - 8)) + 'px';
              pop.style.top = Math.min(rect.bottom + 4, window.innerHeight - 280) + 'px';
              pop.style.width = Math.max(rect.width, 240) + 'px';
              const searchInp = document.createElement('input');
              searchInp.type = 'text';
              searchInp.placeholder = placeholder;
              searchInp.style.cssText = 'width:100%;box-sizing:border-box;padding:8px 10px;border:1px solid #CBD5E1;border-radius:6px;font-size:13px;outline:none;color:#0F172A;background:#F8FAFC;';
              const listBox = document.createElement('div');
              listBox.style.cssText = 'max-height:220px;overflow-y:auto;display:flex;flex-direction:column;gap:2px;';
              const closePop = () => {{ pop.remove(); document.removeEventListener('click', onDocClick); }};
              const onDocClick = e2 => {{ if (!pop.contains(e2.target) && e2.target !== el) closePop(); }};
              const renderMatches = q => {{
                listBox.innerHTML = '';
                const needle = String(q || '').trim().toLowerCase();
                const allMatches = needle ? opts.filter(o => o.label.toLowerCase().includes(needle) || o.value.toLowerCase().includes(needle)) : opts;
                const cap = 100;
                for (const o of allMatches.slice(0, cap)) {{
                  const row = document.createElement('div');
                  row.textContent = resolveText(o.label, signals, null);
                  row.style.cssText = 'padding:7px 10px;border-radius:6px;font-size:13px;cursor:pointer;color:#0F172A;' + (o.value === curVal ? 'background:#EFF6FF;font-weight:600;color:#1D4ED8;' : '');
                  row.addEventListener('click', async () => {{
                    closePop();
                    if (boundSig) {{
                      setSignalSafe(boundSig, coerceVal(boundSig, o.value));
                      savePersisted();
                    }}
                    await runNodeEvent(ui, 'change', null);
                    await runNodeEvent(ui, 'tap', null);
                    renderStage();
                  }});
                  listBox.appendChild(row);
                }}
              }};
              searchInp.addEventListener('input', () => renderMatches(searchInp.value));
              pop.appendChild(searchInp);
              pop.appendChild(listBox);
              document.body.appendChild(pop);
              renderMatches('');
              setTimeout(() => {{ searchInp.focus(); document.addEventListener('click', onDocClick); }}, 0);
            }});
          }} else {{
            el = document.createElement('select');
            el.className = 'aion-node aion-sel';
            el.style.borderRadius = radius + 'px';
            el.style.background = bg;
            if (selColor) el.style.color = selColor;
            applyBorderStyle(el, getUiArg(ui, 'border', null));
            applyShadowStyle(el, getUiArg(ui, 'shadow', null));
            for (const o of opts) {{
              const optEl = document.createElement('option');
              optEl.value = o.value;
              optEl.textContent = resolveText(o.label, signals, null);
              if (o.value === curVal) optEl.selected = true;
              el.appendChild(optEl);
            }}
            el.addEventListener('change', async e => {{
              if (boundSig) {{
                setSignalSafe(boundSig, coerceVal(boundSig, e.target.value));
                savePersisted();
              }}
              await runNodeEvent(ui, 'change', null);
              await runNodeEvent(ui, 'tap', null);
              renderStage();
            }});
          }}
        }} else if (ui.widget === 'SW' || ui.widget === 'SWITCH') {{
          const boundSig = getUiArg(ui, 'bind', 4);
          const offBg = resolveColor(getUiArg(ui, 'off', 2), '#CBD5E1');
          const onBg = resolveColor(getUiArg(ui, 'on', 3), '#2563EB');
          const isOn = boundSig ? truthy(sigVal(boundSig)) : false;
          el = document.createElement('button');
          el.className = 'aion-node';
          el.setAttribute('role', 'switch');
          el.setAttribute('aria-checked', String(isOn));
          el.style.border = '0';
          el.style.cursor = 'pointer';
          el.style.padding = '3px';
          el.style.borderRadius = '999px';
          el.style.background = isOn ? onBg : offBg;
          el.style.justifyContent = isOn ? 'flex-end' : 'flex-start';
          const knob = document.createElement('span');
          const ks = Math.max(12, box.height - 6);
          knob.style.width = ks + 'px';
          knob.style.height = ks + 'px';
          knob.style.borderRadius = '50%';
          knob.style.background = '#FFFFFF';
          knob.style.boxShadow = '0 1px 3px rgba(0,0,0,.25)';
          el.appendChild(knob);
          el.onclick = async () => {{
            if (boundSig) {{
              const nextB = !truthy(sigVal(boundSig));
              if (typeof wasmApp !== 'undefined' && wasmApp) setSignalSafe(boundSig, nextB);
              else {{
                signals[boundSig] = nextB;
                if (typeof markComputedDirty === 'function') markComputedDirty(boundSig);
                if (typeof markDirtyPersist === 'function') markDirtyPersist(boundSig);
              }}
              savePersisted();
            }}
            await runNodeEvent(ui, 'change', null);
            await runNodeEvent(ui, 'tap', null);
            renderStage();
          }};
        }} else if (ui.widget === 'IMG') {{
          el = document.createElement('img');
          el.className = 'aion-node';
          el.style.pointerEvents = 'none';
          el.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 0) + 'px';
          el.style.objectFit = getUiArg(ui, 'fit', 3) === 'contain' ? 'contain' : 'cover';
          el.style.background = '#E2E8F0';
          if (ui.body?.body_kind === 'text') {{
            el.src = (typeof wasmApp !== 'undefined' && wasmApp) ? resolveText(ui.body.value.template, currentSignals(), null) : resolveText(ui.body.value.template, null);
          }}
        }} else if (ui.widget === 'ICON') {{
          const size = getUiArg(ui, 'size', 0) ?? 24;
          const color = resolveColor(getUiArg(ui, 'color', 1), '#0F172A');
          const name = ui.body?.body_kind === 'text'
            ? ((typeof wasmApp !== 'undefined' && wasmApp) ? resolveText(ui.body.value.template, currentSignals(), null) : resolveText(ui.body.value.template, null)).trim()
            : '';
          const d = (bundle.icons && bundle.icons[name]) || '';
          el = document.createElement('div');
          el.className = 'aion-node';
          el.style.pointerEvents = 'none';
          el.style.justifyContent = 'center';
          el.style.alignItems = 'center';
          const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
          svg.setAttribute('viewBox', '0 0 24 24');
          svg.setAttribute('width', String(size));
          svg.setAttribute('height', String(size));
          svg.setAttribute('fill', 'none');
          svg.setAttribute('stroke', color);
          svg.setAttribute('stroke-width', '2');
          svg.setAttribute('stroke-linecap', 'round');
          svg.setAttribute('stroke-linejoin', 'round');
          if (d) {{
            const p = document.createElementNS('http://www.w3.org/2000/svg', 'path');
            p.setAttribute('d', d);
            svg.appendChild(p);
          }}
          el.appendChild(svg);
        }} else if (ui.widget === 'CANVAS') {{
          const bgHex = getUiArg(ui, 'bg', 2) ?? '#0F172A';
          const cmdSig = getUiArg(ui, 'bind', 3);
          const cmds = Array.isArray(sigVal(cmdSig)) ? sigVal(cmdSig) : [];
          el = document.createElement('canvas');
          el.className = 'aion-node';
          el.setAttribute('data-aion-id', id);
          const hasEvents = (ui.events || []).length > 0;
          el.style.pointerEvents = hasEvents ? 'auto' : 'none';
          el.style.cursor = hasEvents ? 'crosshair' : 'default';
          el.style.touchAction = 'none';
          const dpr = window.devicePixelRatio || 1;
          el.width = Math.max(1, Math.round(box.width * dpr));
          el.height = Math.max(1, Math.round(box.height * dpr));
          const ctx = el.getContext('2d');
          if (ctx) {{
            ctx.scale(dpr, dpr);
            ctx.fillStyle = bgHex;
            ctx.fillRect(0, 0, box.width, box.height);
            for (const c of cmds) {{
              if (!c || typeof c !== 'object') continue;
              const op = c.op;
              ctx.save();
              ctx.lineCap = 'round';
              ctx.lineJoin = 'round';
              if (op === 'rect') {{
                const r = Number(c.r) || 0;
                ctx.beginPath();
                if (r > 0 && ctx.roundRect) ctx.roundRect(Number(c.x)||0, Number(c.y)||0, Number(c.w)||0, Number(c.h)||0, r);
                else ctx.rect(Number(c.x)||0, Number(c.y)||0, Number(c.w)||0, Number(c.h)||0);
                if (c.fill) {{ ctx.fillStyle = c.fill; ctx.fill(); }}
                if (c.stroke) {{ ctx.strokeStyle = c.stroke; ctx.lineWidth = Number(c.sw)||2; ctx.stroke(); }}
              }} else if (op === 'circle') {{
                ctx.beginPath();
                ctx.arc(Number(c.cx)||0, Number(c.cy)||0, Math.max(0, Number(c.r)||0), 0, Math.PI * 2);
                if (c.fill) {{ ctx.fillStyle = c.fill; ctx.fill(); }}
                if (c.stroke) {{ ctx.strokeStyle = c.stroke; ctx.lineWidth = Number(c.sw)||2; ctx.stroke(); }}
              }} else if (op === 'arc') {{
                const st = ((Number(c.start)||0) * Math.PI) / 180;
                const sw = ((Number(c.sweep)||90) * Math.PI) / 180;
                ctx.beginPath();
                ctx.arc(Number(c.cx)||0, Number(c.cy)||0, Math.max(0, Number(c.r)||0), st, st + sw, sw < 0);
                ctx.strokeStyle = c.stroke || '#2563EB';
                ctx.lineWidth = Number(c.sw)||2;
                ctx.stroke();
              }} else if (op === 'line') {{
                ctx.beginPath();
                ctx.moveTo(Number(c.x1)||0, Number(c.y1)||0);
                ctx.lineTo(Number(c.x2)||0, Number(c.y2)||0);
                ctx.strokeStyle = c.stroke || '#FFFFFF';
                ctx.lineWidth = Number(c.sw)||2;
                ctx.stroke();
              }} else if (op === 'path' && c.d) {{
                const p2d = new Path2D(String(c.d));
                if (c.fill) {{ ctx.fillStyle = c.fill; ctx.fill(p2d); }}
                if (c.stroke) {{ ctx.strokeStyle = c.stroke; ctx.lineWidth = Number(c.sw)||2; ctx.stroke(p2d); }}
              }} else if (op === 'text') {{
                ctx.font = (Number(c.size)||14) + 'px -apple-system, BlinkMacSystemFont, sans-serif';
                ctx.fillStyle = c.color || '#FFFFFF';
                ctx.fillText(String(c.text ?? ''), Number(c.x)||0, Number(c.y)||0);
              }} else if (op === 'pixel') {{
                const sz = Math.max(1, Number(c.size)||1);
                ctx.fillStyle = c.color || '#FFFFFF';
                ctx.fillRect(Number(c.x)||0, Number(c.y)||0, sz, sz);
              }} else if (op === 'pixels' && Array.isArray(c.pts)) {{
                const sz = Math.max(1, Number(c.size)||1);
                for (const pt of c.pts) {{
                  if (Array.isArray(pt)) {{
                    ctx.fillStyle = pt[2] || c.color || '#FFFFFF';
                    ctx.fillRect(Number(pt[0])||0, Number(pt[1])||0, sz, sz);
                  }} else if (pt && typeof pt === 'object') {{
                    ctx.fillStyle = pt.color || c.color || '#FFFFFF';
                    ctx.fillRect(Number(pt.x)||0, Number(pt.y)||0, sz, sz);
                  }}
                }}
              }}
              ctx.restore();
            }}
          }}
          if (hasEvents) {{
            const firePt = async (evName, ev) => {{
              const rect = el.getBoundingClientRect();
              const pt = {{ x: Math.round(ev.clientX - rect.left), y: Math.round(ev.clientY - rect.top) }};
              await runNodeEvent(ui, evName, {{ item: pt, index: 0 }});
              renderStage();
            }};
            el.onpointerdown = (ev) => {{ el._aionDown = true; firePt('tap', ev); }};
            el.onpointermove = (ev) => {{
              if (el._aionDown) firePt('drag', ev);
              else if ((ui.events || []).some(e => e.event === 'hover')) firePt('hover', ev);
            }};
            el.onpointerup = () => {{ el._aionDown = false; }};
            el.onpointerleave = () => {{ el._aionDown = false; }};
          }}
        }} else if (ui.widget === 'PROG') {{
          el = document.createElement('div');
          el.className = 'aion-node';
          el.style.pointerEvents = 'none';
          el.style.overflow = 'hidden';
          el.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
          el.style.background = getUiArg(ui, 'track', 3) ?? '#E2E8F0';
          const fill = document.createElement('div');
          fill.style.height = '100%';
          fill.style.width = clampPct(sigVal(getUiArg(ui, 'bind', 5))) + '%';
          fill.style.background = getUiArg(ui, 'fill', 4) ?? '#2563EB';
          fill.style.transition = 'width .4s linear';
          el.appendChild(fill);
        }} else if (ui.widget === 'RING') {{
          el = document.createElement('div');
          el.className = 'aion-node';
          el.style.pointerEvents = 'none';
          el.style.borderRadius = '50%';
          const thick = getUiArg(ui, 'thickness', 1) ?? 10;
          const track = getUiArg(ui, 'track', 2) ?? '#E2E8F0';
          const fillC = getUiArg(ui, 'fill', 3) ?? '#2563EB';
          const pct = clampPct(sigVal(getUiArg(ui, 'bind', 4)));
          el.style.background = 'conic-gradient(' + fillC + ' ' + (pct * 3.6) + 'deg, ' + track + ' 0)';
          const mask = 'radial-gradient(farthest-side, transparent calc(100% - ' + thick + 'px), #000 calc(100% - ' + thick + 'px))';
          el.style.webkitMask = mask;
          el.style.mask = mask;
        }} else if (/\.(LineChart|AreaChart|BarChart|HorizontalBarChart|PieChart|DonutChart|GaugeChart|ScatterChart|RadarChart|SparklineChart)$/.test(ui.widget)) {{
          const chartType = ui.widget.split('.').pop();
          const dataArg = getUiArg(ui, 'data', 2);
          const rawData = typeof dataArg === 'string' && (dataArg.startsWith('#S') || dataArg.startsWith('#C')) ? signals[dataArg] : dataArg;
          const items = Array.isArray(rawData) ? rawData : [];
          const bgHex = resolveColor(getUiArg(ui, 'bg', null), '#FFFFFF');
          const accent = resolveColor(getUiArg(ui, 'color', null), '#2563EB');
          const title = getUiArg(ui, 'title', null);
          const showTitle = getUiArg(ui, 'show_title', null) !== false && !!title;
          const showGrid = getUiArg(ui, 'show_grid', null) !== false;
          const showAxes = getUiArg(ui, 'show_axes', null) !== false;
          const showLabels = getUiArg(ui, 'show_labels', null) !== false;
          const showValues = getUiArg(ui, 'show_values', null) !== false;
          const showLegend = getUiArg(ui, 'show_legend', null) === true;
          const labelColor = resolveColor(getUiArg(ui, 'label_color', null), '#64748B');
          const labelSize = Number(getUiArg(ui, 'label_size', null) ?? 10);
          const palette = ['#2563EB', '#10B981', '#F59E0B', '#EF4444', '#8B5CF6', '#06B6D4', '#EC4899'];
          el = document.createElement('div');
          el.className = 'aion-node';
          el.style.borderRadius = '12px';
          el.style.background = bgHex;
          el.style.overflow = 'hidden';
          const cw = Math.max(80, Math.round(box.width || 320));
          const ch = Math.max(32, Math.round(box.height || 210));
          const cvs = document.createElement('canvas');
          cvs.style.position = 'absolute';
          cvs.style.left = '0';
          cvs.style.top = '0';
          cvs.style.width = cw + 'px';
          cvs.style.height = ch + 'px';
          const dpr = Math.min(window.devicePixelRatio || 1, 2);
          cvs.width = Math.round(cw * dpr);
          cvs.height = Math.round(ch * dpr);
          el.appendChild(cvs);
          const addTxt = (text, x, y, opts = {{}}) => {{
            const s = document.createElement('span');
            s.className = 'aion-txt';
            s.textContent = String(text);
            s.style.position = 'absolute';
            s.style.left = Math.round(x) + 'px';
            s.style.top = Math.round(y) + 'px';
            s.style.fontSize = (opts.size ?? labelSize) + 'px';
            s.style.fontWeight = String(opts.weight ?? 400);
            s.style.color = opts.color ?? labelColor;
            s.style.whiteSpace = 'nowrap';
            s.style.pointerEvents = 'none';
            s.style.lineHeight = '1';
            if (opts.align === 'center') s.style.transform = 'translate(-50%, -50%)';
            else if (opts.align === 'right') s.style.transform = 'translate(-100%, -50%)';
            else if (opts.vcenter) s.style.transform = 'translateY(-50%)';
            el.appendChild(s);
          }};
          const ctx = cvs.getContext('2d');
          if (ctx) {{
            ctx.scale(dpr, dpr);
            ctx.fillStyle = bgHex;
            ctx.fillRect(0, 0, cw, ch);
            const padT = showTitle ? 32 : 16;
            const padB = showLabels ? 28 : 14;
            let padL = showAxes ? 42 : 14;
            const padR = 16;
            if (showTitle) {{
              addTxt(title, 14, 10, {{ size: 13, weight: 600, color: '#0F172A' }});
            }}
            const fmtChartTick = (v) => {{
              const av = Math.abs(v);
              if (av >= 1000000) return (v / 1000000).toFixed(av >= 10000000 ? 0 : 1).replace(/\.0$/, '') + 'M';
              if (av >= 10000) return (v / 1000).toFixed(av >= 100000 ? 0 : 1).replace(/\.0$/, '') + 'k';
              if (av >= 1000) return Math.round(v).toLocaleString('es-MX');
              return String(Math.round(v));
            }};
            const fmtChartVal = (v, compact) => {{
              const av = Math.abs(v);
              if (compact && av >= 1000) return fmtChartTick(v);
              return Number.isInteger(v) ? v.toLocaleString('es-MX') : v.toLocaleString('es-MX', {{ maximumFractionDigits: 2 }});
            }};
            if ((chartType === 'LineChart' || chartType === 'AreaChart') && items.length > 0) {{
              const ys = items.map(it => Number(it.y ?? it.value ?? 0));
              const maxY = Math.max(1, ...ys) * 1.1;
              const minY = Math.min(0, ...ys);
              if (showAxes) {{
                const maxLblLen = Math.max(fmtChartTick(maxY).length, fmtChartTick(minY).length);
                padL = Math.max(38, Math.min(72, Math.round(maxLblLen * labelSize * 0.68 + 14)));
              }}
              const pw = Math.max(20, cw - padL - padR), ph = Math.max(20, ch - padT - padB);
              const curved = getUiArg(ui, 'curved', null) !== false;
              const fillArea = chartType === 'AreaChart' ? true : (getUiArg(ui, 'fill', null) !== false);
              const showDots = getUiArg(ui, 'show_dots', null) !== false;
              const dotInset = showDots ? 8 : 0;
              const plotW = Math.max(10, pw - dotInset * 2);
              let lastTickTxt = null;
              for (let g = 0; g <= 4; g++) {{
                const gy = padT + (ph * g) / 4;
                if (showGrid) {{
                  ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1;
                  ctx.beginPath(); ctx.moveTo(padL, gy); ctx.lineTo(padL + pw, gy); ctx.stroke();
                }}
                if (showAxes) {{
                  const tLbl = fmtChartTick(maxY - ((maxY - minY) * g) / 4);
                  if (tLbl !== lastTickTxt) {{
                    addTxt(tLbl, padL - 8, gy, {{ align: 'right' }});
                    lastTickTxt = tLbl;
                  }}
                }}
              }}
              const pts = items.map((it, i) => ({{
                x: padL + dotInset + (items.length === 1 ? plotW / 2 : (plotW * i) / (items.length - 1)),
                y: padT + ph - ((Number(it.y ?? it.value ?? 0) - minY) / Math.max(0.001, maxY - minY)) * ph,
                label: String(it.label ?? i)
              }}));
              const trace = () => {{
                ctx.beginPath(); ctx.moveTo(pts[0].x, pts[0].y);
                for (let i = 1; i < pts.length; i++) {{
                  if (curved) {{
                    const mx = (pts[i - 1].x + pts[i].x) / 2;
                    ctx.bezierCurveTo(mx, pts[i - 1].y, mx, pts[i].y, pts[i].x, pts[i].y);
                  }} else ctx.lineTo(pts[i].x, pts[i].y);
                }}
              }};
              if (fillArea && pts.length > 1) {{
                trace(); ctx.lineTo(pts[pts.length - 1].x, padT + ph); ctx.lineTo(pts[0].x, padT + ph); ctx.closePath();
                const grad = ctx.createLinearGradient(0, padT, 0, padT + ph);
                grad.addColorStop(0, accent + (chartType === 'AreaChart' ? '66' : '44')); grad.addColorStop(1, accent + '05');
                ctx.fillStyle = grad; ctx.fill();
              }}
              trace(); ctx.strokeStyle = accent; ctx.lineWidth = 2.5; ctx.stroke();
              pts.forEach(p => {{
                if (showDots) {{
                  ctx.beginPath(); ctx.arc(p.x, p.y, 4, 0, Math.PI * 2);
                  ctx.fillStyle = '#FFFFFF'; ctx.fill();
                  ctx.strokeStyle = accent; ctx.lineWidth = 2; ctx.stroke();
                }}
                if (showLabels) {{
                  addTxt(p.label, p.x, padT + ph + 13, {{ align: 'center' }});
                }}
              }});
            }} else if (chartType === 'SparklineChart' && items.length > 0) {{
              const ys = items.map(it => typeof it === 'number' ? it : Number(it.y ?? it.value ?? 0));
              const maxY = Math.max(...ys), minY = Math.min(...ys);
              const span = Math.max(0.001, maxY - minY);
              const sp = 6, spw = Math.max(10, cw - sp * 2), sph = Math.max(10, ch - sp * 2);
              const curved = getUiArg(ui, 'curved', null) !== false;
              const fillArea = getUiArg(ui, 'fill', null) !== false;
              const pts = ys.map((v, i) => ({{
                x: sp + (ys.length === 1 ? spw / 2 : (spw * i) / (ys.length - 1)),
                y: sp + sph - ((v - minY) / span) * sph
              }}));
              const trace = () => {{
                ctx.beginPath(); ctx.moveTo(pts[0].x, pts[0].y);
                for (let i = 1; i < pts.length; i++) {{
                  if (curved) {{
                    const mx = (pts[i - 1].x + pts[i].x) / 2;
                    ctx.bezierCurveTo(mx, pts[i - 1].y, mx, pts[i].y, pts[i].x, pts[i].y);
                  }} else ctx.lineTo(pts[i].x, pts[i].y);
                }}
              }};
              if (fillArea && pts.length > 1) {{
                trace(); ctx.lineTo(pts[pts.length - 1].x, sp + sph); ctx.lineTo(pts[0].x, sp + sph); ctx.closePath();
                const grad = ctx.createLinearGradient(0, sp, 0, sp + sph);
                grad.addColorStop(0, accent + '44'); grad.addColorStop(1, accent + '00');
                ctx.fillStyle = grad; ctx.fill();
              }}
              trace(); ctx.strokeStyle = accent; ctx.lineWidth = 2; ctx.stroke();
            }} else if (chartType === 'BarChart' && items.length > 0) {{
              const vals = items.map(it => Number(it.value ?? it.y ?? 0));
              const maxRaw = Math.max(0, ...vals);
              const maxV = maxRaw > 0 ? maxRaw * 1.15 : 1;
              if (showAxes) {{
                const maxLblLen = fmtChartTick(maxV).length;
                padL = Math.max(38, Math.min(72, Math.round(maxLblLen * labelSize * 0.68 + 14)));
              }}
              const pw = Math.max(20, cw - padL - padR), ph = Math.max(20, ch - padT - padB);
              const barR = Number(getUiArg(ui, 'radius', null) ?? 6);
              if (maxRaw <= 0) {{
                for (let g = 0; g <= 4; g++) {{
                  const gy = padT + (ph * g) / 4;
                  if (showGrid) {{
                    ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1;
                    ctx.beginPath(); ctx.moveTo(padL, gy); ctx.lineTo(padL + pw, gy); ctx.stroke();
                  }}
                }}
                if (showAxes) {{
                  addTxt('1', padL - 8, padT, {{ align: 'right' }});
                  addTxt('0', padL - 8, padT + ph, {{ align: 'right' }});
                }}
              }} else {{
                let lastTickTxt = null;
                for (let g = 0; g <= 4; g++) {{
                  const gy = padT + (ph * g) / 4;
                  if (showGrid) {{
                    ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1;
                    ctx.beginPath(); ctx.moveTo(padL, gy); ctx.lineTo(padL + pw, gy); ctx.stroke();
                  }}
                  if (showAxes) {{
                    const tLbl = fmtChartTick(maxV - (maxV * g) / 4);
                    if (tLbl !== lastTickTxt) {{
                      addTxt(tLbl, padL - 8, gy, {{ align: 'right' }});
                      lastTickTxt = tLbl;
                    }}
                  }}
                }}
              }}
              const slot = pw / items.length;
              const bw = Math.min(Number(getUiArg(ui, 'bar_width', null) ?? slot * 0.56), slot * 0.8);
              const maxXLen = items.reduce((m, it, i) => Math.max(m, String(it.label ?? i).length), 0);
              const estLblW = maxXLen * labelSize * 0.62 + 6;
              const lblStep = items.length > 1 && estLblW > slot ? Math.ceil(estLblW / Math.max(10, slot)) : 1;
              const compactVals = slot < 56;
              items.forEach((it, i) => {{
                const v = Number(it.value ?? it.y ?? 0);
                const bh = maxRaw > 0 ? Math.max(2, (v / maxV) * ph) : 2;
                const bx = padL + slot * i + (slot - bw) / 2;
                const by = padT + ph - bh;
                ctx.fillStyle = resolveColor(it.color, palette[i % palette.length]);
                ctx.beginPath(); ctx.roundRect(bx, by, bw, bh, [barR, barR, 0, 0]); ctx.fill();
                if (showLabels && (i % lblStep === 0 || (i === items.length - 1 && (items.length - 1) % lblStep >= Math.ceil(lblStep * 0.7)))) {{
                  addTxt(String(it.label ?? i), bx + bw / 2, padT + ph + 13, {{ align: 'center' }});
                }}
                if (showValues && (maxRaw > 0 || !compactVals)) {{
                  addTxt(fmtChartVal(v, compactVals), bx + bw / 2, by - 9, {{ align: 'center', weight: 600, color: '#0F172A' }});
                }}
              }});
            }} else if (chartType === 'HorizontalBarChart' && items.length > 0) {{
              const vals = items.map(it => Number(it.value ?? it.y ?? 0));
              const maxV = Math.max(1, ...vals) * 1.15;
              const barR = Number(getUiArg(ui, 'radius', null) ?? 6);
              const hPadL = showLabels ? 72 : 14, hPadR = showValues ? 40 : 16;
              const hpw = Math.max(20, cw - hPadL - hPadR), ph = Math.max(20, ch - padT - 14);
              if (showGrid) {{
                ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1;
                for (let g = 0; g <= 4; g++) {{
                  const gx = hPadL + (hpw * g) / 4;
                  ctx.beginPath(); ctx.moveTo(gx, padT); ctx.lineTo(gx, padT + ph); ctx.stroke();
                }}
              }}
              const slot = ph / items.length;
              const bh = Math.min(Number(getUiArg(ui, 'bar_height', null) ?? slot * 0.58), slot * 0.82);
              items.forEach((it, i) => {{
                const v = Number(it.value ?? it.y ?? 0);
                const bw = Math.max(2, (v / maxV) * hpw);
                const by = padT + slot * i + (slot - bh) / 2;
                ctx.fillStyle = resolveColor(it.color, palette[i % palette.length]);
                ctx.beginPath(); ctx.roundRect(hPadL, by, bw, bh, [0, barR, barR, 0]); ctx.fill();
                if (showLabels) {{
                  addTxt(String(it.label ?? i), hPadL - 8, by + bh / 2, {{ align: 'right' }});
                }}
                if (showValues) {{
                  addTxt(String(v), hPadL + bw + 6, by + bh / 2, {{ vcenter: true, weight: 600, color: '#0F172A' }});
                }}
              }});
            }} else if ((chartType === 'PieChart' || chartType === 'DonutChart') && items.length > 0) {{
              const pw = Math.max(20, cw - 32), ph = Math.max(20, ch - padT - 16);
              const total = Math.max(0.001, items.reduce((s, it) => s + Math.max(0, Number(it.value ?? 0)), 0));
              const donut = chartType === 'DonutChart' || getUiArg(ui, 'donut', null) === true;
              const cx = showLegend ? cw * 0.36 : cw / 2, cy = padT + ph / 2 + 2;
              const r = Math.max(24, Math.min(showLegend ? cw * 0.3 : pw, ph) * 0.44);
              let ang = -Math.PI / 2;
              items.forEach((it, i) => {{
                const v = Math.max(0, Number(it.value ?? 0));
                const slice = (v / total) * Math.PI * 2;
                ctx.beginPath(); ctx.moveTo(cx, cy); ctx.arc(cx, cy, r, ang, ang + slice); ctx.closePath();
                ctx.fillStyle = resolveColor(it.color, palette[i % palette.length]); ctx.fill();
                if (showLabels && slice > 0.25) {{
                  const mid = ang + slice / 2;
                  const lr = donut ? r * 0.74 : r * 0.62;
                  addTxt(Math.round((v / total) * 100) + '%', cx + Math.cos(mid) * lr, cy + Math.sin(mid) * lr, {{ align: 'center', size: 11, weight: 600, color: '#FFFFFF' }});
                }}
                ang += slice;
              }});
              if (donut) {{
                ctx.beginPath(); ctx.arc(cx, cy, r * 0.52, 0, Math.PI * 2);
                ctx.fillStyle = bgHex; ctx.fill();
                const centerText = getUiArg(ui, 'center_text', null);
                if (showValues && (centerText || chartType === 'DonutChart')) {{
                  addTxt(String(centerText ?? Math.round(total)), cx, cy, {{ align: 'center', size: 14, weight: 700, color: '#0F172A' }});
                }}
              }}
              if (showLegend) {{
                const lx = cw * 0.68, lyStart = padT + 14;
                items.forEach((it, i) => {{
                  const ly = lyStart + i * 20;
                  ctx.fillStyle = resolveColor(it.color, palette[i % palette.length]);
                  ctx.fillRect(lx, ly - 5, 10, 10);
                  addTxt(String(it.label ?? i), lx + 15, ly, {{ vcenter: true, size: 11, color: '#334155' }});
                }});
              }}
            }} else if (chartType === 'GaugeChart') {{
              const pw = Math.max(20, cw - 32), ph = Math.max(20, ch - padT - padB);
              const rawVal = getUiArg(ui, 'value', 2);
              const valNum = Number(typeof rawVal === 'string' && (rawVal.startsWith('#S') || rawVal.startsWith('#C')) ? signals[rawVal] : (rawVal ?? 0));
              const maxV = Math.max(0.001, Number(getUiArg(ui, 'max', null) ?? 100));
              const pct = Math.max(0, Math.min(1, valNum / maxV));
              const trackCol = resolveColor(getUiArg(ui, 'track', null), '#E2E8F0');
              const unit = String(getUiArg(ui, 'unit', null) ?? '%');
              const cx = cw / 2, cy = padT + ph * 0.82;
              const r = Math.max(28, Math.min(pw * 0.45, ph * 0.72));
              const lw = Math.max(10, r * 0.2);
              ctx.lineCap = 'round';
              ctx.beginPath(); ctx.arc(cx, cy, r, Math.PI, Math.PI * 2);
              ctx.strokeStyle = trackCol; ctx.lineWidth = lw; ctx.stroke();
              if (pct > 0) {{
                ctx.beginPath(); ctx.arc(cx, cy, r, Math.PI, Math.PI + Math.PI * pct);
                ctx.strokeStyle = accent; ctx.lineWidth = lw; ctx.stroke();
              }}
              if (showValues) {{
                addTxt(Math.round(valNum) + unit, cx, cy - 16, {{ align: 'center', size: 22, weight: 700, color: '#0F172A' }});
              }}
              if (showLabels) {{
                addTxt('0', cx - r, cy + 14, {{ align: 'center' }});
                addTxt(String(Math.round(maxV)), cx + r, cy + 14, {{ align: 'center' }});
              }}
            }} else if (chartType === 'ScatterChart' && items.length > 0) {{
              const xs = items.map(it => Number(it.x ?? 0)), ys = items.map(it => Number(it.y ?? 0));
              const maxX = Math.max(1, ...xs) * 1.1, maxY = Math.max(1, ...ys) * 1.1;
              if (showAxes) {{
                padL = Math.max(40, Math.min(82, Math.round(String(Math.round(maxY)).length * labelSize * 0.68 + 14)));
              }}
              const pw = Math.max(20, cw - padL - padR), ph = Math.max(20, ch - padT - padB);
              const dr = Number(getUiArg(ui, 'dot_radius', null) ?? 6);
              for (let g = 0; g <= 4; g++) {{
                const gy = padT + (ph * g) / 4;
                if (showGrid) {{
                  ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1;
                  ctx.beginPath(); ctx.moveTo(padL, gy); ctx.lineTo(padL + pw, gy); ctx.stroke();
                }}
                if (showAxes) {{
                  addTxt(Math.round(maxY - (maxY * g) / 4), padL - 6, gy, {{ align: 'right' }});
                }}
              }}
              items.forEach((it, i) => {{
                const px = padL + (Number(it.x ?? 0) / maxX) * pw;
                const py = padT + ph - (Number(it.y ?? 0) / maxY) * ph;
                const pr = Number(it.r ?? it.size ?? dr);
                ctx.beginPath(); ctx.arc(px, py, pr, 0, Math.PI * 2);
                ctx.fillStyle = resolveColor(it.color, accent); ctx.fill();
                if (showLabels && it.label) {{
                  addTxt(String(it.label), px, py - pr - 7, {{ align: 'center' }});
                }}
              }});
            }} else if (chartType === 'RadarChart' && items.length >= 3) {{
              const pw = Math.max(20, cw - 32), ph = Math.max(20, ch - padT - 16);
              const cx = cw / 2, cy = padT + ph / 2 + 2;
              const r = Math.max(24, Math.min(pw, ph) * 0.40);
              const ticks = Math.max(2, Number(getUiArg(ui, 'ticks', null) ?? 4));
              const maxV = Math.max(1, ...items.map(it => Number(it.value ?? 0)));
              const n = items.length;
              for (let t = 1; t <= ticks; t++) {{
                ctx.beginPath();
                for (let i = 0; i < n; i++) {{
                  const a = -Math.PI / 2 + (Math.PI * 2 * i) / n;
                  const rr = (r * t) / ticks;
                  const x = cx + Math.cos(a) * rr, y = cy + Math.sin(a) * rr;
                  if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
                }}
                ctx.closePath(); ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1; ctx.stroke();
              }}
              ctx.beginPath();
              items.forEach((it, i) => {{
                const a = -Math.PI / 2 + (Math.PI * 2 * i) / n;
                const rr = (Number(it.value ?? 0) / maxV) * r;
                const x = cx + Math.cos(a) * rr, y = cy + Math.sin(a) * rr;
                if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
              }});
              ctx.closePath(); ctx.fillStyle = accent + '33'; ctx.fill();
              ctx.strokeStyle = accent; ctx.lineWidth = 2; ctx.stroke();
              if (showLabels) {{
                items.forEach((it, i) => {{
                  const a = -Math.PI / 2 + (Math.PI * 2 * i) / n;
                  addTxt(String(it.label ?? i), cx + Math.cos(a) * (r + 14), cy + Math.sin(a) * (r + 14), {{ align: 'center' }});
                }});
              }}
            }}
          }}
        }} else if (ui.widget === 'TXT') {{
          el = document.createElement('span');
          el.className = 'aion-node aion-txt';
          el.style.fontSize = (getUiArg(ui, 'size', 0) ?? 16) + 'px';
          el.style.fontWeight = String(getUiArg(ui, 'weight', 1) ?? 400);
          el.style.color = resolveColor(getUiArg(ui, 'color', 2), '#0F172A');
          applyTxtStyle(el, ui);
          if (ui.body?.body_kind === 'text') {{
            el.dataset.template = ui.body.value.template;
            el.textContent = resolveText(ui.body.value.template, signals, null);
          }}
        }} else {{
          el = document.createElement('div');
          el.className = 'aion-node';
          const isScrollFlex = ui.widget === 'FLEX' && hasUiFlag(ui, 'scroll');
          const isStaticScrollList = ui.widget === 'LIST' && !hasUiFlag(ui, 'noscroll') && !getDynamicListSig(ui);
          el.style.pointerEvents = (ui.widget === 'LIST' || ui.widget === 'MODAL' || isScrollFlex) ? 'auto' : 'none';
          if (ui.widget === 'NAV') {{
            el.setAttribute('role', 'navigation');
          }}
          if (ui.widget === 'MODAL') {{
            el.setAttribute('role', 'dialog');
            el.setAttribute('aria-modal', 'true');
            el.tabIndex = -1;
            el.addEventListener('keydown', (e) => {{
              if (e.key !== 'Tab') return;
              const focusables = el.querySelectorAll('button, input, select, textarea, [tabindex]:not([tabindex="-1"])');
              if (!focusables.length) return;
              const first = focusables[0];
              const last = focusables[focusables.length - 1];
              if (e.shiftKey && document.activeElement === first) {{
                e.preventDefault();
                last.focus();
              }} else if (!e.shiftKey && document.activeElement === last) {{
                e.preventDefault();
                first.focus();
              }}
            }});
            el.style.background = 'rgba(15,23,42,.55)';
            el.style.backdropFilter = 'blur(3px)';
            el.style.webkitBackdropFilter = 'blur(3px)';
            const mAnim = getUiArg(ui, 'anim', null);
            const mMs = Number(getUiArg(ui, 'anim_ms', null) ?? 200);
            if (mAnim !== 'none') el.style.animation = `aionFadeIn ${{mMs}}ms ease-out both`;
          }}
          if (ui.widget === 'FLEX') {{
            const fBg = resolveColor(getUiArg(ui, 'bg', null), null);
            const fBgEnd = resolveColor(getUiArg(ui, 'bg_end', null), null);
            const fGradDir = getUiArg(ui, 'grad_dir', null);
            const fR = getUiArg(ui, 'r', null);
            const fBorder = getUiArg(ui, 'border', null);
            const fBorderW = getUiArg(ui, 'border_w', null);
            applySurfaceBg(el, fBg, fBgEnd, fGradDir);
            if (fR !== undefined) el.style.borderRadius = fR + 'px';
            if (fBorder) applyBorderStyle(el, fBorder, fBorderW);
            applyShadowStyle(el, getUiArg(ui, 'shadow', null));
            applyVisualExtras(el, ui);
            if (isScrollFlex) {{
              const fDir = getUiArg(ui, 'dir', null);
              if (fDir === 'h' || fDir === 'row') {{
                el.style.overflowX = 'auto';
                el.style.overflowY = 'hidden';
              }} else {{
                el.style.overflowY = 'auto';
                el.style.overflowX = 'hidden';
              }}
              scrollContainers.add(id);
            }}
          }}
          const rootBg = ui.widget === 'ROOT' ? resolveColor(getUiArg(ui, 'bg', 4), null) : null;
          if (rootBg) el.style.background = rootBg;
          const navBg = ui.widget === 'NAV' ? resolveColor(getUiArg(ui, 'bg', 2), null) : null;
          if (navBg) el.style.background = navBg;
          if (ui.widget === 'LIST') {{
            el.style.overflow = hasUiFlag(ui, 'noscroll') ? 'hidden' : 'auto';
            const listSig = getDynamicListSig(ui);
            if (listSig) {{
              const vw = window.innerWidth;
              const lDir = getUiArg(ui, 'dir', 0);
              const lCols = (vw > 1100
                ? getUiArg(ui, 'cols_desktop', null)
                : (vw >= 600 ? (getUiArg(ui, 'cols_tablet', null) ?? getUiArg(ui, 'cols_desktop', null)) : getUiArg(ui, 'cols_mobile', null)))
                ?? getUiArg(ui, 'cols', null);
              const isGrid = Boolean(lCols && Number(lCols) > 0);
              const cols = isGrid ? Math.max(1, Number(lCols)) : 1;
              const isWrap = !isGrid && Boolean(getUiArg(ui, 'wrap', null));
              const isSnap = Boolean(getUiArg(ui, 'snap', null));
              const hasEndReached = (ui.events || []).some(ev => ev.event === 'end_reached');
              const isRow = !isGrid && (lDir === 'h' || lDir === 'row');
              const gapPx = Number(getUiArg(ui, 'gap', 1) ?? 8);
              const items = Array.isArray(signals[listSig]) ? signals[listSig] : [];
              const tplId = ui.body?.body_kind === 'children' ? ui.body.value[0] : null;
              if (isSnap) el.style.scrollSnapType = isRow ? 'x mandatory' : 'y mandatory';
              if (tplId) {{
                const swipeStart = getUiArg(ui, 'swipe_start', null);
                const swipeEnd = getUiArg(ui, 'swipe_end', null);
                const swipeable = !isRow && !isWrap && (swipeStart || swipeEnd);
                const tplNode = nodeMap[tplId];
                const tplUi = tplNode?.kind?.ui;
                const tplBox = layout.boxes[tplId];
                let rawItemSize = isRow
                  ? Number(getUiArg(tplUi, 'w', null) ?? tplBox?.width ?? 0)
                  : Number(getUiArg(tplUi, 'h', null) ?? tplBox?.height ?? 0);
                const listVp = isRow ? box.width : box.height;
                if (rawItemSize <= 0 && listVp > 0 && items.length > 50 && !hasUiFlag(ui, 'noscroll') && !isWrap) {{
                  const probe = renderDynamicNode(tplId, nodeMap, signals, {{ item: items[0], index: 0 }});
                  if (probe) {{
                    probe.style.visibility = 'hidden';
                    probe.style.position = 'absolute';
                    probe.style.pointerEvents = 'none';
                    el.appendChild(probe);
                    rawItemSize = isRow ? probe.offsetWidth : probe.offsetHeight;
                    probe.remove();
                  }}
                }}
                const stride = rawItemSize > 0 ? (rawItemSize + gapPx) : 0;
                const totalRows = Math.ceil(items.length / cols);
                const overscan = 3;
                const visibleRows = stride > 0 ? Math.max(1, Math.ceil(listVp / stride)) : totalRows;
                const shouldVirtualize = !hasUiFlag(ui, 'noscroll') && !isWrap && stride > 0 && listVp > 0 && totalRows > (visibleRows + overscan * 2);

                const applyItemsLayout = (target) => {{
                  if (isGrid) {{
                    target.style.display = 'grid';
                    target.style.gridTemplateColumns = `repeat(${{cols}}, minmax(0, 1fr))`;
                    target.style.alignContent = 'start';
                  }} else {{
                    target.style.display = 'flex';
                    target.style.flexDirection = isRow ? 'row' : 'column';
                    target.style.alignItems = isWrap ? 'flex-start' : 'stretch';
                    if (isWrap) {{
                      target.style.flexWrap = 'wrap';
                      target.style.alignContent = 'flex-start';
                    }}
                  }}
                  target.style.gap = gapPx + 'px';
                }};

                let endReachedFiredForLen = -1;
                const checkEndReached = () => {{
                  if (!hasEndReached) return;
                  const pos = isRow ? el.scrollLeft : el.scrollTop;
                  const client = isRow ? el.clientWidth : el.clientHeight;
                  const total = isRow ? el.scrollWidth : el.scrollHeight;
                  const threshold = Math.max(80, stride || 120);
                  if (total > client && pos + client >= total - threshold) {{
                    if (endReachedFiredForLen !== items.length) {{
                      endReachedFiredForLen = items.length;
                      runNodeEvent(ui, 'end_reached', null);
                    }}
                  }} else if (pos + client < total - threshold * 1.5) {{
                    endReachedFiredForLen = -1;
                  }}
                }};

                if (shouldVirtualize) {{
                  el.style.display = 'block';
                  el.dataset.virtual = 'true';
                  const totalExtent = Math.max(0, totalRows * stride - gapPx);
                  const spacer = document.createElement('div');
                  spacer.style.position = 'relative';
                  spacer.style.width = isRow ? (totalExtent + 'px') : '100%';
                  spacer.style.height = isRow ? '100%' : (totalExtent + 'px');
                  const winEl = document.createElement('div');
                  winEl.style.position = 'absolute';
                  if (isRow) {{
                    winEl.style.top = '0';
                    winEl.style.bottom = '0';
                  }} else {{
                    winEl.style.left = '0';
                    winEl.style.right = '0';
                  }}
                  applyItemsLayout(winEl);
                  spacer.appendChild(winEl);
                  el.appendChild(spacer);

                  window.__aionListScroll = window.__aionListScroll || {{}};
                  const savedScroll = Math.min(window.__aionListScroll[id] || 0, Math.max(0, totalExtent - listVp));
                  let lastFirst = -1, lastLast = -1, rafId = 0;
                  const rowCache = new Map();
                  const buildRowEl = (index) => {{
                    const item = items[index];
                    const rowEl = renderDynamicNode(tplId, nodeMap, signals, {{ item, index }});
                    if (!rowEl) return null;
                    if (rowEl) rowEl.dataset.aionIdx = String(index);
                    if (isSnap) rowEl.style.scrollSnapAlign = 'start';
                    return swipeable
                      ? wrapSwipeRow(rowEl, swipeStart, swipeEnd, nodeMap, signals, {{ item, index }})
                      : rowEl;
                  }};
                  const renderWindow = (scrollPos) => {{
                    const firstRow = Math.max(0, Math.floor(scrollPos / stride) - overscan);
                    const lastRow = Math.min(totalRows - 1, Math.ceil((scrollPos + listVp) / stride) + overscan);
                    if (firstRow === lastFirst && lastRow === lastLast) return;
                    const prevStart = lastFirst >= 0 ? lastFirst * cols : -1;
                    const prevEnd = lastLast >= 0 ? Math.min(items.length - 1, (lastLast + 1) * cols - 1) : -1;
                    lastFirst = firstRow;
                    lastLast = lastRow;
                    if (isRow) winEl.style.left = (firstRow * stride) + 'px';
                    else winEl.style.top = (firstRow * stride) + 'px';
                    const startIdx = firstRow * cols;
                    const endIdx = Math.min(items.length - 1, (lastRow + 1) * cols - 1);
                    if (prevStart < 0 || startIdx > prevEnd || endIdx < prevStart) {{
                      rowCache.clear();
                      const frag = document.createDocumentFragment();
                      for (let index = startIdx; index <= endIdx; index++) {{
                        const node = buildRowEl(index);
                        if (node) {{ rowCache.set(index, node); frag.appendChild(node); }}
                      }}
                      winEl.replaceChildren(frag);
                      return;
                    }}
                    for (let index = prevStart; index < startIdx; index++) {{
                      const node = rowCache.get(index);
                      if (node) {{ node.remove(); rowCache.delete(index); }}
                    }}
                    for (let index = endIdx + 1; index <= prevEnd; index++) {{
                      const node = rowCache.get(index);
                      if (node) {{ node.remove(); rowCache.delete(index); }}
                    }}
                    if (startIdx < prevStart) {{
                      const preFrag = document.createDocumentFragment();
                      for (let index = startIdx; index < prevStart; index++) {{
                        const node = buildRowEl(index);
                        if (node) {{ rowCache.set(index, node); preFrag.appendChild(node); }}
                      }}
                      winEl.insertBefore(preFrag, winEl.firstChild);
                    }}
                    if (endIdx > prevEnd) {{
                      const postFrag = document.createDocumentFragment();
                      for (let index = prevEnd + 1; index <= endIdx; index++) {{
                        const node = buildRowEl(index);
                        if (node) {{ rowCache.set(index, node); postFrag.appendChild(node); }}
                      }}
                      winEl.appendChild(postFrag);
                    }}
                  }};
                  renderWindow(savedScroll);
                  el.addEventListener('scroll', () => {{
                    const pos = isRow ? el.scrollLeft : el.scrollTop;
                    window.__aionListScroll[id] = pos;
                    checkEndReached();
                    if (!rafId) {{
                      rafId = requestAnimationFrame(() => {{
                        rafId = 0;
                        renderWindow(isRow ? el.scrollLeft : el.scrollTop);
                      }});
                    }}
                  }}, {{ passive: true }});
                  if (savedScroll > 0) {{
                    queueMicrotask(() => {{
                      if (isRow) el.scrollLeft = savedScroll;
                      else el.scrollTop = savedScroll;
                    }});
                  }}
                }} else {{
                  applyItemsLayout(el);
                  items.forEach((item, index) => {{
                    const rowEl = renderDynamicNode(tplId, nodeMap, signals, {{ item, index }});
                    if (!rowEl) return;
                    rowEl.dataset.aionIdx = String(index);
                    rowEl.style.contentVisibility = 'auto';
                    if (isSnap) rowEl.style.scrollSnapAlign = 'start';
                    el.appendChild(swipeable
                      ? wrapSwipeRow(rowEl, swipeStart, swipeEnd, nodeMap, signals, {{ item, index }})
                      : rowEl);
                  }});
                  if (hasEndReached) {{
                    el.addEventListener('scroll', checkEndReached, {{ passive: true }});
                  }}
                }}
                if (items.length > 0) {{
                  el.setAttribute('role', 'listbox');
                  el.tabIndex = 0;
                  el.dataset.aionId = id;
                  el.style.outline = 'none';
                  window.__aionListActive = window.__aionListActive || {{}};
                  const highlightActive = (idx) => {{
                    const container = el.dataset.virtual === 'true' ? el.querySelector('div > div') : el;
                    if (!container) return;
                    for (const ch of container.children) {{
                      const match = ch.dataset && Number(ch.dataset.aionIdx) === idx;
                      ch.style.outline = match ? '2px solid var(--aion-focus-ring, #2563EB)' : '';
                      ch.style.outlineOffset = match ? '-2px' : '';
                      if (match) ch.setAttribute('aria-selected', 'true');
                      else ch.removeAttribute('aria-selected');
                    }}
                  }};
                  if (typeof window.__aionListActive[id] === 'number') {{
                    highlightActive(Math.min(items.length - 1, Math.max(0, window.__aionListActive[id])));
                  }}
                  el.addEventListener('keydown', (e) => {{
                    if (e.target && e.target !== el && ['INPUT', 'TEXTAREA', 'SELECT'].includes(e.target.tagName)) return;
                    if (!['ArrowDown', 'ArrowUp', 'Home', 'End', 'Enter'].includes(e.key)) return;
                    const step = isGrid ? cols : 1;
                    let cur = typeof window.__aionListActive[id] === 'number' ? window.__aionListActive[id] : -1;
                    if (e.key === 'ArrowDown') cur = Math.min(items.length - 1, cur + step);
                    else if (e.key === 'ArrowUp') cur = Math.max(0, cur <= 0 ? 0 : cur - step);
                    else if (e.key === 'Home') cur = 0;
                    else if (e.key === 'End') cur = items.length - 1;
                    else if (e.key === 'Enter' && cur >= 0 && cur < items.length) {{
                      const tplNodeObj = nodeMap[tplId];
                      if (tplNodeObj && (tplNodeObj.events || []).some(ev => ev.event === 'tap')) {{
                        e.preventDefault();
                        runNodeEvent(tplNodeObj, 'tap', {{ item: items[cur], index: cur }});
                      }}
                      return;
                    }}
                    e.preventDefault();
                    window.__aionListActive[id] = cur;
                    if (stride > 0) {{
                      const rowIdx = Math.floor(cur / cols);
                      const rowPos = rowIdx * stride;
                      const pos = isRow ? el.scrollLeft : el.scrollTop;
                      const vpSize = isRow ? el.clientWidth : el.clientHeight;
                      if (rowPos < pos) {{
                        if (isRow) el.scrollLeft = rowPos; else el.scrollTop = rowPos;
                      }} else if (rowPos + stride > pos + vpSize) {{
                        const target = Math.max(0, rowPos + stride - vpSize);
                        if (isRow) el.scrollLeft = target; else el.scrollTop = target;
                      }}
                    }}
                    highlightActive(cur);
                  }});
                }}
              }}
            }} else if (isStaticScrollList) {{
              scrollContainers.add(id);
            }}
          }}
        }}

        if ((ui.events || []).some(ev => ev.event === 'context')) {{
          el.style.pointerEvents = 'auto';
          el.addEventListener('contextmenu', e => {{
            e.preventDefault();
            e.stopPropagation();
            runNodeEvent(ui, 'context', null);
          }});
        }}

        const scrollAnc = findScrollAncestor(id);
        if (scrollAnc) {{
          const sBox = layout.boxes[scrollAnc];
          el.style.left = (box.x - sBox.x) + 'px';
          el.style.top = (box.y - sBox.y) + 'px';
          el.style.width = box.width + 'px';
          el.style.height = box.height + 'px';
          elMap[scrollAnc].appendChild(el);
        }} else {{
          el.style.left = box.x + 'px';
          el.style.top = box.y + 'px';
          el.style.width = box.width + 'px';
          el.style.height = box.height + 'px';
          stage.appendChild(el);
        }}
        elMap[id] = el;
      }}
      if (focusSnapshot) {{
        const restoreEl = stage.querySelector('[data-aion-id="' + focusSnapshot.id + '"]');
        if (restoreEl && typeof restoreEl.focus === 'function') {{
          restoreEl.focus({{ preventScroll: true }});
          if (focusSnapshot.start !== null && typeof restoreEl.setSelectionRange === 'function') {{
            try {{ restoreEl.setSelectionRange(focusSnapshot.start, focusSnapshot.end ?? focusSnapshot.start); }} catch (_) {{}}
          }}
        }}
      }}
    }}

    async function checkForNewVersion() {{
      try {{
        const vr = await fetch('./version.json?t=' + Date.now(), {{ cache: 'no-store' }});
        if (!vr.ok) return;
        const info = await vr.json();
        if (info?.fullVersion && info.fullVersion !== APP_VERSION) {{
          const key = 'aion_reloaded:' + info.fullVersion;
          if (!sessionStorage.getItem(key)) {{
            sessionStorage.setItem(key, '1');
            location.reload();
          }}
        }}
      }} catch (_) {{}}
    }}

    (async () => {{
      checkForNewVersion();
      await init('./pkg/aion_web_wasm_bg.wasm?v={cache_tag}');
      const resp = await fetch('./aion_bundle.json?v={cache_tag}');
      const raw = await resp.text();
      bundle = JSON.parse(raw);
      wasmApp = new AionWasmApp(raw);
      initRuntimeCaches();
      initPersisted();
      renderStage();
      syncActiveComputed();
      const inactiveScreens = new Set();
      for (const n of bundle.program.nodes) {{
        if (n.kind?.node_type === 'ui' && n.kind.widget === 'ROUTER' && n.kind.body?.body_kind === 'children') {{
          for (const cid of (n.kind.body.value || [])) {{
            if (activeScreens[n.id] && activeScreens[n.id] !== cid) inactiveScreens.add(cid);
          }}
        }}
      }}
      for (const n of bundle.program.nodes) {{
        if (n.kind?.node_type === 'ui' && !inactiveScreens.has(n.id)) runNodeEvent(n.kind, 'init', null);
      }}
      startTicks();
      startKeyShortcuts();
      const dispatchNetEvent = (ev) => {{
        for (const n of bundle.program.nodes) {{
          if (n.kind?.node_type === 'ui' && (n.kind.events || []).some(e => e.event === ev)) {{
            runNodeEvent(n.kind, ev, null);
          }}
        }}
      }};
      window.addEventListener('online', () => dispatchNetEvent('online'));
      window.addEventListener('offline', () => dispatchNetEvent('offline'));
      window.addEventListener('resize', handleViewportResize);
      document.addEventListener('focusout', handleFocusOutAfterResize);
    }})();
  </script>
</body>
</html>
"##
    )
}

fn extract_port(program: &Program) -> Option<u16> {
    for node in &program.nodes {
        if let NodeKind::Srv(srv) = &node.kind {
            for p in &srv.props {
                if p.key == "port" {
                    if let PropValue::Int(port) = p.value {
                        return u16::try_from(port).ok();
                    }
                }
            }
        }
    }
    None
}

fn generate_prod_index_html(
    app_name: &str,
    full_version: &str,
    cache_tag: &str,
    aion_version: &str,
) -> String {
    let safe_title = app_name
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let client_ext_js = client_ext_runtime_js();
    format!(
        r##"<!doctype html>
<!-- DO NOT EDIT THIS FILE — AUTO-GENERATED BY AION.
     Changes here will be overwritten on the next `aion build web`.
     Fix your `.aion` source instead (or the AION generator in `crates/aion-cli/src/web_build.rs` if it is a runtime bug). -->
<html lang="es">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <meta name="aion-version" content="{full_version}" />
  <meta name="aion-sdk" content="{aion_version}" />
  <title>{safe_title}</title>
  <link rel="icon" type="image/png" href="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAIAAAAlC+aJAAAABGdBTUEAALGPC/xhBQAAACBjSFJNAAB6JgAAgIQAAPoAAACA6AAAdTAAAOpgAAA6mAAAF3CculE8AAAARGVYSWZNTQAqAAAACAABh2kABAAAAAEAAAAaAAAAAAADoAEAAwAAAAEAAQAAoAIABAAAAAEAAABAoAMABAAAAAEAAABAAAAAAEZRQrAAAAHNaVRYdFhNTDpjb20uYWRvYmUueG1wAAAAAAA8eDp4bXBtZXRhIHhtbG5zOng9ImFkb2JlOm5zOm1ldGEvIiB4OnhtcHRrPSJYTVAgQ29yZSA2LjAuMCI+CiAgIDxyZGY6UkRGIHhtbG5zOnJkZj0iaHR0cDovL3d3dy53My5vcmcvMTk5OS8wMi8yMi1yZGYtc3ludGF4LW5zIyI+CiAgICAgIDxyZGY6RGVzY3JpcHRpb24gcmRmOmFib3V0PSIiCiAgICAgICAgICAgIHhtbG5zOmV4aWY9Imh0dHA6Ly9ucy5hZG9iZS5jb20vZXhpZi8xLjAvIj4KICAgICAgICAgPGV4aWY6Q29sb3JTcGFjZT4xPC9leGlmOkNvbG9yU3BhY2U+CiAgICAgICAgIDxleGlmOlBpeGVsWERpbWVuc2lvbj4xMDI0PC9leGlmOlBpeGVsWERpbWVuc2lvbj4KICAgICAgICAgPGV4aWY6UGl4ZWxZRGltZW5zaW9uPjEwMjQ8L2V4aWY6UGl4ZWxZRGltZW5zaW9uPgogICAgICA8L3JkZjpEZXNjcmlwdGlvbj4KICAgPC9yZGY6UkRGPgo8L3g6eG1wbWV0YT4Kwe07qQAADY9JREFUaAXVWvtXE1ceJzOZSQghvAJIkAhSrGIVfB4f1VpXoa5Aa3mpZ9ftsfvjtj+u+4/0sf1tt63LY6vWtY9tQUBP67q2HhCrYMtDBcEgSgCFJJOZ/dzcyc3kSYB4evYeTGbuvd/v9/N93kfUbdq6M+nXa4qiQLhOp1syBP2SKRNCuBzoFAAXggOmWLo1QnjF9xpbXAw8dChIAdoVm2N8qOKdRSQqUU2GAKOQwtkxqAEFKG6EJInKsBaNESZSwjCKQEfsCQRjlMbpoF1kPIxCzQGKL8ZsKiVcN0oIduFDVAa1ULTRaP2gpYQyQxrlIeCBKBOW2w2IMVDG4B4nleqBBcVEs8SChKiR0IB8+CpmDMQhQ7E5s9HnXkZJIvrKPKuYi9UkRLGQ1+cbQl402avN0sSihzLP0QOyLBcUFCB6HoyM6DjVUvBDYnV4jh4A0JN/fPvEH054ZRnPCskChG6C2/PygMvlKt9Uvm3bdkWRS0tLe3t7RYPIkiFIE6qUNs4Wo6Pfs766ixf8RWRFh6JxBomWEPj0en1dfQPP41tsaDyKr4jVlBDqSI0Kb/FIDJ1DDROJWzj/WD0ej2f37t3btm7Fg9vt2bptG17xTGmCzA97RYQfi33QGHQgDW5Epceqjs+IJT9afxA5ZaXIJpPp6NFjHE/iE/A4jmtsbEwxmRRfMlASRuhFYkTSIR6JmKMq4Ge6fOsnIfr379+/5sUXmcklSSpZ++K+/fvnXS41DYLjNMQnfjBxfYcoEBdNjEkonVlZ1tr6BiwAbBpAw/R19fVZWVnoxysqEhtd5kOCFYDVq6urUf4ljQIwsOSRCgrs1TU1brd7OfYO1zaRCsC6+fkrq6pqWPBo5QH64aoqW36+JJFsJrGUgIANzQGtxEU/I9Zra2uzrFYEUjixGl21b2J3QUcTokHCPACrI3EPHDwIS4ejpz2oqRUHK9euXQtf0TSgOR1tfjz9CVMAwkitNJtlJWB+4EMNZTgUWTGbU48dO0Z6ArPY+FIeAtyXQu2ngdXLN23atWu31vyCIHz//XdXr/5HFEX/xCS3x71jx87y8nKX24VsjpHQSJB4ciQBCgCEKBqOH/+dIIoMEEw/Pzd/+pNPP/7b3589m6OhgoUS5ZMX9NhcCHqBTVbVC4Yc/MYsoD6AlpInQAFYfc/ePWVlZVrzGwzi5cuXBgZ++fnnO50dF/FKJUMqNhdlZeW797ysnU9GoZxmedA8qqC1X7AINcpyFcDuwJxqbmhs0Pobcf/kyZPWlmbs4fS8/uyZz6anp3helQUddJzu+PHjFouFWlGLjCji23XjIIe/kKHw1+Uq4EJhqagsLn4BNZRxR3h8/vnng0NDPLajgn54ePiLC18IguoEWE6SvC+UlFRUVGhXDMD2SjLP6/R63Keo2P3fjHfow7IUQGnPzsk+8matJJEjC+UN0A8ejF44f17AFtrX4IZzZ8+NjIywioQa6pHk2ob6nJxsumj4yBXrCqPNbmF1DJ3KQtVqWQrAfkeOHMnPt3m9AfMD7tlz5yYnH0ETqgBwP3z48MxnZzCEmOA4nUEUnc6pjosXfX6DlRVrrrFsa+6addZHD2fAjED3W4Qyifa59BMZZBcWFR367WEkJeMOiIODA+3ffqMtnRg1GAztbd9UVx0uKVkzMzvd1vZta3PrwMCgaNBnWU2rVqdnZBkRPEO/TM/OeFRHkfiHqxZIg6UrANfX19elpaW5XIGlF8Zsbm5xOp1AzLTCAzDNzs42NzXv3LWrtbW5r68P9s20GvML0nLyzIIAlN6ZaXnkrhNZoxYjEpILoMcMVQFMxB9IYhcvhgkVsHT9S6/s28/Mjy2yIAo9N3ouX+rUmp/FqFEUOzs7vm1rk2VvRqZp5ao0a46R43VeBSnN6Xlu+BenxyWjQFEplDDaek0BBxRgyOJ8QHxjR2A0Glkth+0RVKdPn3a7XFjXIvLBHZExmc+3Z9jsqQYDJ0vYW8BipNKMjTydeDjH0Eckj9ipeiB+24MLdgG7dr28bft2oCfXx76GS4eurs7u69dD0Mu+MEC8CaLOXmDJW2lONmENliUPOfEAu56s2fLQwGPfFZ5qfgxFsz0VxwAvOgdQHGD4o0cbEdbs2AUcCPGmpibKPfCJKigrvKDk2Uz5dkuKWY9XWjdVHOT+gn9w3zn/FL6QRFGIJ+4D/MPOxNqhyM+w+quv/gYJQNcgsr3RJYlGsf1iW39/H6oQIyOHAk7JzjOWbcldU5plMvNAz0bpA0rqk0n32Ohsekbaxg0bkQ0hExZ8ZTm24EwyAQjS09Pr6uu0VoQrJicnz5z5zIeeQAR0WfFmWoUNm62lG63mNAHz2S6bhDyqhe8uAhengz8/fvp0vqrq8J9P/SUtzaLlTEQu1BangNvteu3QoaLCIt8CpPLGtvns2bP37t7Tkw0mhyJjSefXl2W/VJ6bnmHAK4ImEgzsdLgHI7NPHs8VrlpVU/O63V5w+HCVdnMBKqptJHK1bxEKIOJttrw3jhzxaLY9ep6/f+/+l198CfNjPTZb9Gs3ZG3cnGfNSU7CXQRBzipeAAZgCYJ+Ztp9d2AK90ZvvXUyMyNrbm6upro6Ly+PpRYIIq7H2s5FKADbvPFmbU5OjlYAx3PNzf9ACCWb9KvXpG/cYl1hMyfxsoSYCQS8v7b4ehD3AOaccg/emX72zIXzzct797o8bskrZ2XnwECsNEfW3u8WMMNfvAogZoqLiysrKtnKBe4Intu3bl1sbzeI+nUbsu1FFoADDhLgAfTEjviHxvFJqPQz066+m4+7r41PPXatWJF78u2TxNCYo0OBdldUvlZSUsJCNIL7KC8fdKAPKOC3kn88+Bv2bGhoTLVok0yH4G5pbnHNufLyUyzponrdoIIhqOkfOCFvETbTTqmvd7LnB8fEuCtJ4STJXVS0urCwkLkUsWGxpDYexaFZhcM4aOFotVIVoF3RdEDwlJeV7X1ln9a52C9cu3btypUrKRaDfXUmM3NAEtFE4XQK3DLt9PTdfHTjx3HH2Jws090aDqJCd3f31av/1W494OE9e/fi0AyhWhMwtgw9HVUViKioSqMkYYN19Ngx7M9Y9sCcLtd8S3OTxyPl2symFB5oafPVDSIFuBEw007v7d7J3usOx5hLIdDJdTpmYhoaylpzcxNZ0X21Ff0QIQoCvE1245HLV8CxmB8IoWg6uObdO3ft3rxlKy4UKER84vze0d7e3dNtSTPkF2jjikzBTQpwzjjd/Tcf98LqD+YUbNIi2QoHg5s3ejo6LgY5weXevHnzjp07mMOZemAegjOgAJEc1lAIk03J2DbDMGh0nITE1FRrawvWJpvdjP2Zb8hnV45YfgaxfnOy98eJCUBHBPFkKGrT6VpbWqannTSw6DRIqm9oNOJGPuxHzhA+CyiAQDxYcWDtulJSFvwwELvffP3l3eG76ZnJuStSoCQsxHE4qnMz04A+4Yv1ZzJWqtjQfebEAjI8NPjvr7/CdlBFr0vyeKXSdesr/YdmYjy/+RahAJBlZ2cjHNWl1OcAhKbDMXH+/L/0Al9UnCEacG6EArC6p+/G5I1rDx0PcGPFw+whkmK86gUBh+aH4+Mk7n0NtoL0ujpyI4+HGLSxPADz17xes9Juxz6esYDBIGx0dDzTasrOS4bfYfXbvQ4UR8f4M3JjQliGBCqjjvzAc/zY2Ni5M2fxkxqbIXmllavsVdXVOGCwzvCHqAoAPa7CsfPBLy5wH00jWOjOnTsXLlxITtGvLsmYdbpv3XiEWHeMzZNY9x+mwsUs2IMk/urrr4YGB5kTQOJ2uQ8dOmTLs7F1LZxPkAJwHN5pFwxQW1ebmWGVJS85tSCiFfKL4j9bmp1TUyaTEXvg7h8c46NPsfL68s8XYeESYvZQieST45xTTmQzgg+C6DkJC5w1K/tIbR2KdQgbBjVIATZJ8nhKS9cfOHAQazvthAdSUlL6+/qufPddstEwO+Mauz+r4BqK9xdwRrzUB4NB6Orq6Ou/DUFqwVCSUEkrKivXry9lq7VaUv05zefZCiCRKoQHGryY9Kd33il+AXsSXJnocFqHWXp6ej766K+OiQmOoCZtqVCD6JjjwBChMjw8lJubiwsvvSCS9FUU/LyZmpZ66dJlLIwBSvJDG0EbUIAOItzxM8T27dt/f+KEJHtFQUQGY8vwwfvvf/LJxxMTE75TS4BPYp8QSA6Ho72t7dZPP6WYU202m9FgRDYW2Ffe+unW/Xs4cgSynIpWFcCL1hLvvvtuUWEhKK9fu/bee++dPv3p6MgIwgUtsYjDuZFSoNPdHxnp6uxExKZaUvNsK0ymlFRLWmdHJ3wQ4vmAApQXQCPx8UtjR2fnhx9+0NLUNDo6gm0zoIdQhstOWA+uKnDBy3Gjo6NdXV0IXU7H4RLkyZPH/f39IUYM8gjix2w248hy6tQp7BPBAnsVbHsShmwxjGAvGA4UN6BBdzd+f9iyZQvyG2Vda0pdyP/cBWhkElIeNtDOW4xosqNcMm0UQb7rO44DqpCFOcgDIMYwdECLwiiu7kSjh1ASVBReCIJlAQ3h9au8qgqghtK/aCBijwZKWBj9AoTR5S5ISEUFPACCGG0BdtGJYxPGGI0xpMUZUEDb+3/0/D+JYQiKj28ypAAAAABJRU5ErkJggg==" />
  <style>
    * {{ box-sizing: border-box; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; scrollbar-width: thin; scrollbar-color: rgba(100,116,139,.35) transparent; }}
    ::-webkit-scrollbar {{ width: 5px; height: 5px; }}
    ::-webkit-scrollbar-track {{ background: transparent; }}
    ::-webkit-scrollbar-thumb {{ background: rgba(100,116,139,.35); border-radius: 999px; }}
    ::-webkit-scrollbar-thumb:hover {{ background: rgba(100,116,139,.55); }}
    html, body {{ margin: 0; padding: 0; width: 100vw; height: 100vh; background: #F8FAFC; overflow: hidden; }}
    #stage {{ position: relative; width: 100vw; height: 100vh; margin: 0; overflow: hidden; }}
    .aion-node {{ position: absolute; display: flex; align-items: center; }}
    .aion-btn {{ border: 0; cursor: pointer; justify-content: center; transition: transform 120ms ease, filter 140ms ease, box-shadow 150ms ease, background 150ms ease, opacity 150ms ease; user-select: none; -webkit-tap-highlight-color: transparent; }}
    .aion-btn:hover:not(:disabled) {{ filter: brightness(1.06); }}
    .aion-btn:active:not(:disabled) {{ transform: scale(0.98); filter: brightness(0.96); }}
    .aion-btn:focus-visible {{ outline: 2px solid var(--aion-focus-ring, #2563EB); outline-offset: 2px; }}
    .aion-btn:disabled {{ opacity: 0.48; cursor: not-allowed; filter: grayscale(0.2); }}
    .aion-btn[data-hover-bg]:hover:not(:disabled) {{ background: var(--aion-hover-bg) !important; filter: none; }}
    .aion-btn[data-active-bg]:active:not(:disabled) {{ background: var(--aion-active-bg) !important; filter: none; }}
    @keyframes aionFadeIn {{ from {{ opacity: 0; }} to {{ opacity: 1; }} }}
    @keyframes aionSlideUp {{ from {{ opacity: 0; transform: translateY(24px); }} to {{ opacity: 1; transform: translateY(0); }} }}
    @keyframes aionSlideLeft {{ from {{ opacity: 0; transform: translateX(32px); }} to {{ opacity: 1; transform: translateX(0); }} }}
    @keyframes aionScaleIn {{ from {{ opacity: 0; transform: scale(0.94); }} to {{ opacity: 1; transform: scale(1); }} }}
    @keyframes aionShimmer {{ 0% {{ background-position: 200% 0; }} 100% {{ background-position: -200% 0; }} }}
    .aion-skeleton {{ background: linear-gradient(90deg, #E2E8F0 25%, #F1F5F9 50%, #E2E8F0 75%) !important; background-size: 200% 100% !important; animation: aionShimmer 1.4s ease-in-out infinite !important; color: transparent !important; border-color: transparent !important; pointer-events: none !important; }}
    .aion-inp {{ border: 1px solid #CBD5E1; padding: 0 12px; color: #0F172A; font-size: 14px; outline: none; }}
    .aion-inp::placeholder {{ color: var(--aion-ph, #94A3B8); }}
    .aion-inp {{ transition: border-color .18s ease, box-shadow .18s ease; }}
    .aion-inp:focus {{ border-color: var(--aion-focus-border, #2563EB) !important; box-shadow: 0 0 0 2px color-mix(in srgb, var(--aion-focus-border, #2563EB) 22%, transparent); }}
    .aion-inp-wrap {{ position: absolute; display: block; overflow: visible !important; }}
    .aion-inp-wrap > .aion-inp {{ width: 100%; height: 100%; box-sizing: border-box; }}
    .aion-inp-lbl {{ position: absolute; left: 10px; top: 50%; transform: translateY(-50%); padding: 0 4px; font-size: 14px; color: var(--aion-ph, #64748B); background: transparent; pointer-events: none; transition: top .16s ease, transform .16s ease, font-size .16s ease, color .16s ease, background .16s ease; white-space: nowrap; }}
    .aion-inp-wrap.aion-multiline > .aion-inp-lbl {{ top: 14px; transform: none; }}
    .aion-inp-wrap > .aion-inp:focus + .aion-inp-lbl, .aion-inp-wrap > .aion-inp:not(:placeholder-shown) + .aion-inp-lbl {{ top: 0; transform: translateY(-50%); font-size: 11px; font-weight: 600; background: var(--aion-inp-bg, #FFFFFF); }}
    .aion-inp-wrap > .aion-inp:focus + .aion-inp-lbl {{ color: var(--aion-focus-border, #2563EB); }}
    .aion-sel {{ border: 1px solid #CBD5E1; padding: 0 10px; color: #0F172A; font-size: 14px; outline: none; cursor: pointer; }}
    .aion-txt {{ white-space: nowrap; pointer-events: none; }}
    #toast {{ position: fixed; bottom: 20px; left: 50%; transform: translateX(-50%); background: #0F172A; color: #F8FAFC; padding: 10px 18px; border-radius: 8px; display: none; font-size: 14px; z-index: 99; box-shadow: 0 10px 25px rgba(0,0,0,.25); }}
  </style>
</head>
<body>
  <div id="stage"></div>
  <div id="toast"></div>
  <script>
    let bundle = null;
    let signals = {{}};
    let signalTypes = {{}};
    let persistedSet = new Set();
    let dirtyPersistedSet = new Set();
    let persistTimer = null;
    const selOptionsCache = new Map();
    let activeScreens = {{}};
    const STORAGE_PREFIX = 'aion_state:' + (location.pathname || 'root') + ':';

    function defaultValForSignal(sigId) {{
      const ty = signalTypes[sigId];
      if (ty === 'Str') return '';
      if (ty === 'Bool') return false;
      if (ty === 'I32' || ty === 'I64' || ty === 'U64' || ty === 'F64' || ty === 'Ts') return 0;
      if (ty && typeof ty === 'object') {{
        if ('Opt' in ty) return null;
        if ('List' in ty) return [];
        if ('Map' in ty || 'ModelRef' in ty || 'ExtType' in ty) return {{}};
      }}
      return null;
    }}

    function initPersisted() {{
      for (const n of bundle.program.nodes) {{
        if (n.kind?.node_type === 'signal') {{
          signalTypes[n.id] = n.kind.ty;
          if (Boolean(n.kind.persist) && !Boolean(n.kind.sensitive)) {{
            persistedSet.add(n.id);
            try {{
              const raw = localStorage.getItem(STORAGE_PREFIX + n.id);
              if (raw !== null) signals[n.id] = JSON.parse(raw);
            }} catch (_) {{}}
          }}
        }}
      }}
    }}

    function markDirtyPersist(sigId) {{
      if (sigId && persistedSet.has(sigId)) dirtyPersistedSet.add(sigId);
    }}

    function aionIdbPut(key, val) {{
      try {{
        if (typeof indexedDB === 'undefined') return;
        const req = indexedDB.open('aion_persist_db', 1);
        req.onupgradeneeded = () => {{
          const db = req.result;
          if (!db.objectStoreNames.contains('signals')) db.createObjectStore('signals');
        }};
        req.onsuccess = () => {{
          try {{
            const tx = req.result.transaction('signals', 'readwrite');
            tx.objectStore('signals').put(val, key);
          }} catch (_) {{}}
        }};
      }} catch (_) {{}}
    }}

    function flushPersisted() {{
      if (persistTimer) {{
        clearTimeout(persistTimer);
        persistTimer = null;
      }}
      if (dirtyPersistedSet.size === 0) return;
      for (const id of dirtyPersistedSet) {{
        const key = STORAGE_PREFIX + id;
        try {{
          const raw = JSON.stringify(signals[id]);
          if (raw && raw.length > 262144) {{
            aionIdbPut(key, signals[id]);
            try {{ localStorage.removeItem(key); }} catch (_) {{}}
          }} else {{
            localStorage.setItem(key, raw);
          }}
        }} catch (_) {{
          aionIdbPut(key, signals[id]);
        }}
      }}
      dirtyPersistedSet.clear();
    }}

    function scheduleSavePersisted() {{
      if (dirtyPersistedSet.size === 0 || persistTimer) return;
      persistTimer = setTimeout(() => {{
        persistTimer = null;
        flushPersisted();
      }}, 150);
    }}

    function savePersisted() {{
      scheduleSavePersisted();
    }}

    if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {{
      window.addEventListener('pagehide', flushPersisted);
    }}
    if (typeof document !== 'undefined' && typeof document.addEventListener === 'function') {{
      document.addEventListener('visibilitychange', () => {{
        if (document.visibilityState === 'hidden') flushPersisted();
      }});
    }}

    function coerceVal(sigId, rawVal) {{
      const ty = signalTypes[sigId];
      if (ty === 'I32') {{
        if (typeof rawVal === 'number') return Math.round(rawVal);
        const n = parseInt(rawVal, 10);
        return Number.isNaN(n) ? 0 : n;
      }}
      if (ty === 'F64') {{
        if (typeof rawVal === 'number') return rawVal;
        const n = parseFloat(rawVal);
        return Number.isNaN(n) ? 0 : n;
      }}
      if (ty === 'Bool') return truthy(rawVal);
      if (ty === 'Str') return String(rawVal ?? '');
      return rawVal;
    }}

    function extractSelectOptions(ui) {{
      const optSig = getUiArg(ui, 'options', null);
      if (optSig && Array.isArray(signals[optSig])) {{
        const srcArr = signals[optSig];
        const valField = getUiArg(ui, 'value_field', null);
        const lblField = getUiArg(ui, 'label_field', null);
        const cacheKey = `${{optSig}}|${{valField || ''}}|${{lblField || ''}}`;
        const cached = selOptionsCache.get(cacheKey);
        if (cached && cached.ref === srcArr && cached.len === srcArr.length) {{
          return cached.opts;
        }}
        const opts = srcArr.map(entry => {{
          if (entry && typeof entry === 'object') {{
            const vf = valField || ('id' in entry ? 'id' : ('value' in entry ? 'value' : Object.keys(entry)[0]));
            const lf = lblField || ('name' in entry ? 'name' : ('label' in entry ? 'label' : vf));
            const v = entry[vf] ?? '';
            const l = entry[lf] ?? v;
            return {{ value: String(v), label: String(l) }};
          }}
          const s = String(entry ?? '');
          const bar = s.indexOf('|');
          return bar >= 0 ? {{ value: s.slice(0, bar), label: s.slice(bar + 1) }} : {{ value: s, label: s }};
        }});
        selOptionsCache.set(cacheKey, {{ ref: srcArr, len: srcArr.length, opts }});
        return opts;
      }}
      let raw = [];
      if (ui.body?.body_kind === 'options') raw = ui.body.value || [];
      else if (ui.body?.body_kind === 'text' && ui.body.value?.template) {{
        raw = ui.body.value.template.split(',').map(s => s.trim()).filter(Boolean);
      }} else if (ui.args?.[5]?.arg_kind === 'node_ref') {{
        const arr = signals[ui.args[5].value];
        if (Array.isArray(arr)) raw = arr.map(x => String(x));
      }}
      return raw.map(entry => {{
        const s = String(entry);
        const bar = s.indexOf('|');
        return bar >= 0 ? {{ value: s.slice(0, bar), label: s.slice(bar + 1) }} : {{ value: s, label: s }};
      }});
    }}

    function getUiArg(ui, name, posIndex) {{
      const args = ui?.args || [];
      if (name) {{
        const named = args.find(a => a?.arg_kind === 'named' && a.value?.key === name);
        if (named) return named.value?.value?.value;
      }}
      if (posIndex !== undefined && posIndex !== null) {{
        let pi = 0;
        for (const a of args) {{
          if (a?.arg_kind === 'named') continue;
          if (pi === posIndex) return a?.value;
          pi++;
        }}
      }}
      return undefined;
    }}

    function hasUiFlag(ui, name) {{
      const args = ui?.args || [];
      for (const a of args) {{
        if (a?.arg_kind === 'ident' && a.value === name) return true;
        if (a?.arg_kind === 'named' && a.value?.key === name) {{
          const inner = a.value?.value;
          if (!inner) return true;
          if (inner.arg_kind === 'bool') return Boolean(inner.value);
          if (inner.arg_kind === 'ident') return inner.value === 'true' || inner.value === 'on';
          if (inner.arg_kind === 'int') return inner.value !== 0;
          return true;
        }}
      }}
      return false;
    }}

    function applyBorderStyle(el, borderVal, borderW) {{
      const resolved = resolveColor(borderVal, null);
      if (!resolved) return;
      const s = String(resolved).trim();
      if (!s) return;
      const bw = (borderW !== undefined && borderW !== null) ? Number(borderW) : 1;
      el.style.border = s.startsWith('#') || s.startsWith('rgb') ? ((bw > 0 ? bw : 1) + 'px solid ' + s) : s;
      el.style.boxSizing = 'border-box';
    }}

    function applySurfaceBg(el, bg, bgEnd, gradDir) {{
      const c1 = resolveColor(bg, null);
      const c2 = resolveColor(bgEnd, null);
      if (c1 && c2) {{
        const d = String(gradDir || 'diag').toLowerCase();
        const angle = d === 'row' ? '90deg' : d === 'col' ? '180deg' : '135deg';
        el.style.background = `linear-gradient(${{angle}}, ${{c1}}, ${{c2}})`;
      }} else if (c1) {{
        el.style.background = c1;
      }}
    }}

    function resolveBoolProp(val) {{
      if (val === true) return true;
      if (typeof val === 'string' && (val.startsWith('#S') || val.startsWith('#C'))) {{
        return !!sigVal(val);
      }}
      return false;
    }}

    function applyVisualExtras(el, ui) {{
      const op = getUiArg(ui, 'opacity', null);
      if (op !== undefined && op !== null) el.style.opacity = String(op);
      const blur = getUiArg(ui, 'blur', null);
      if (blur !== undefined && blur !== null && Number(blur) > 0) {{
        el.style.backdropFilter = `blur(${{Number(blur)}}px)`;
        el.style.webkitBackdropFilter = `blur(${{Number(blur)}}px)`;
      }}
      const anim = getUiArg(ui, 'anim', null);
      if (anim && anim !== 'none') {{
        const ms = Number(getUiArg(ui, 'anim_ms', null) ?? 200);
        const kf = anim === 'slide_up' ? 'aionSlideUp' : anim === 'slide_left' ? 'aionSlideLeft' : anim === 'scale' ? 'aionScaleIn' : 'aionFadeIn';
        el.style.animation = `${{kf}} ${{ms}}ms cubic-bezier(0.16, 1, 0.3, 1) both`;
      }}
      const zIdx = getUiArg(ui, 'z', null);
      if (zIdx !== undefined && zIdx !== null) el.style.zIndex = String(zIdx);
      if (resolveBoolProp(getUiArg(ui, 'skeleton', null))) {{
        el.classList.add('aion-skeleton');
      }}
    }}

    function applyBtnStyle(el, ui) {{
      const bg = resolveColor(getUiArg(ui, 'bg', 3), '#2563EB');
      const bgEnd = resolveColor(getUiArg(ui, 'bg_end', null), null);
      const gradDir = getUiArg(ui, 'grad_dir', null);
      applySurfaceBg(el, bg, bgEnd, gradDir);
      applyBorderStyle(el, getUiArg(ui, 'border', null), getUiArg(ui, 'border_w', null));
      applyShadowStyle(el, getUiArg(ui, 'shadow', null));
      const hoverBg = resolveColor(getUiArg(ui, 'hover_bg', null), null);
      if (hoverBg) {{ el.setAttribute('data-hover-bg', '1'); el.style.setProperty('--aion-hover-bg', hoverBg); }}
      const activeBg = resolveColor(getUiArg(ui, 'active_bg', null), null);
      if (activeBg) {{ el.setAttribute('data-active-bg', '1'); el.style.setProperty('--aion-active-bg', activeBg); }}
      const focusRing = resolveColor(getUiArg(ui, 'focus_border', null), null)
        || resolveThemeTokenColor('accent_dark')
        || resolveThemeTokenColor('accent');
      if (focusRing) el.style.setProperty('--aion-focus-ring', focusRing);
      const padX = getUiArg(ui, 'pad_x', null);
      const padY = getUiArg(ui, 'pad_y', null);
      if (padX !== undefined || padY !== undefined) {{
        el.style.padding = `${{padY ?? 0}}px ${{padX ?? 0}}px`;
        el.style.boxSizing = 'border-box';
      }}
      applyVisualExtras(el, ui);
      const isDisabled = resolveBoolProp(getUiArg(ui, 'disabled', null));
      if (isDisabled) el.disabled = true;
      return isDisabled;
    }}

    function applyShadowStyle(el, shadowVal) {{
      if (!shadowVal) return;
      const s = String(shadowVal).trim().toLowerCase();
      if (s === 'none') el.style.boxShadow = 'none';
      else if (s === 'sm') el.style.boxShadow = '0 1px 3px rgba(15,23,42,.12), 0 1px 2px rgba(15,23,42,.06)';
      else if (s === 'md') el.style.boxShadow = '0 4px 12px rgba(15,23,42,.12), 0 2px 4px rgba(15,23,42,.08)';
      else if (s === 'lg') el.style.boxShadow = '0 12px 28px rgba(15,23,42,.18), 0 4px 10px rgba(15,23,42,.08)';
    }}

    function resolveThemeTokenColor(tokenName) {{
      if (!tokenName) return null;
      const dynVal = sigVal('#C___theme_' + tokenName);
      if (typeof dynVal === 'string' && dynVal.trim()) return dynVal.trim();
      const themeNode = (bundle?.program?.nodes || []).find(n => n.kind?.node_type === 'theme')?.kind;
      if (!themeNode || !Array.isArray(themeNode.tokens)) return null;
      const tok = themeNode.tokens.find(t => t.name === tokenName);
      if (!tok) return null;
      if (themeNode.mode_signal && tok.dark && truthy(sigVal(themeNode.mode_signal))) {{
        return tok.dark;
      }}
      return tok.light || null;
    }}

    function resolveColor(val, fallback) {{
      if (typeof val === 'string' && (val.startsWith('#S') || val.startsWith('#C'))) {{
        const resolved = sigVal(val);
        return (typeof resolved === 'string' && resolved.trim()) ? resolved.trim() : fallback;
      }}
      return (val !== undefined && val !== null && val !== '') ? val : fallback;
    }}

    function applyTxtStyle(el, ui) {{
      const isWrap = hasUiFlag(ui, 'wrap');
      const isEllipsis = hasUiFlag(ui, 'ellipsis');
      if (isWrap) {{
        el.style.whiteSpace = 'normal';
        el.style.wordBreak = 'break-word';
        el.style.lineHeight = '1.3';
        el.style.alignItems = 'flex-start';
      }} else if (isEllipsis) {{
        el.style.display = 'block';
        el.style.whiteSpace = 'nowrap';
        el.style.overflow = 'hidden';
        el.style.textOverflow = 'ellipsis';
      }}
      const align = getUiArg(ui, 'align', null);
      if (align) {{
        el.style.textAlign = String(align);
        el.style.justifyContent = align === 'center' ? 'center' : align === 'right' ? 'flex-end' : 'flex-start';
      }}
      const ls = getUiArg(ui, 'letter_spacing', null);
      if (ls !== undefined && ls !== null) el.style.letterSpacing = Number(ls) + 'px';
      const lh = getUiArg(ui, 'line_height', null);
      if (lh !== undefined && lh !== null) el.style.lineHeight = String(lh);
      if (hasUiFlag(ui, 'italic')) el.style.fontStyle = 'italic';
      const decs = [];
      if (hasUiFlag(ui, 'underline')) decs.push('underline');
      if (hasUiFlag(ui, 'strike')) decs.push('line-through');
      if (decs.length) el.style.textDecoration = decs.join(' ');
      const op = getUiArg(ui, 'opacity', null);
      if (op !== undefined && op !== null) el.style.opacity = String(op);
    }}

    function getDynamicListSig(ui) {{
      if (!ui || ui.widget !== 'LIST') return null;
      const named = (ui.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'bind' && a.value?.value?.arg_kind === 'node_ref');
      if (named) return named.value.value.value;
      const ref = (ui.args || []).find(a => a?.arg_kind === 'node_ref');
      return ref ? ref.value : null;
    }}

    function isInsideDynamicListTemplate(id, nodeMap, parentMap) {{
      let cur = id;
      while (cur) {{
        const p = parentMap[cur];
        if (!p) break;
        if (getDynamicListSig(nodeMap[p])) return true;
        cur = p;
      }}
      return false;
    }}

    function aionScreenSlug(id) {{
      return String(id || '').replace(/^#N_?/, '');
    }}
    function aionApplyHashQueryParams() {{
      try {{
        const hash = String(window.location.hash || '');
        const qIdx = hash.indexOf('?');
        if (qIdx < 0) return;
        const qs = new URLSearchParams(hash.slice(qIdx + 1));
        for (const [k, v] of qs.entries()) {{
          const sigId = k.startsWith('#') ? k : ('#S_' + k);
          if (!(sigId in signalTypes)) continue;
          const coerced = coerceVal(sigId, v);
          if (typeof setSignalSafe === 'function' && typeof wasmApp !== 'undefined' && wasmApp) {{
            setSignalSafe(sigId, coerced);
          }} else {{
            signals[sigId] = coerced;
            if (typeof markComputedDirty === 'function') markComputedDirty(sigId);
          }}
        }}
      }} catch (_) {{}}
    }}
    function aionResolveScreenFromHash(children) {{
      try {{
        const raw = decodeURIComponent(String(window.location.hash || '').replace(/^#\/?/, '')).split('?')[0].trim();
        if (!raw) return null;
        const firstSeg = raw.split('/')[0];
        for (const cid of children) {{
          if (cid === raw || cid === ('#' + raw) || aionScreenSlug(cid) === raw || aionScreenSlug(cid) === firstSeg) {{
            aionApplyHashQueryParams();
            return cid;
          }}
        }}
      }} catch (_) {{}}
      return null;
    }}
    let __aionHistoryBound = false;
    function initRouters() {{
      for (const n of bundle.program.nodes) {{
        const ui = n.kind;
        if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {{
          const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
          const fromHash = aionResolveScreenFromHash(children);
          const initial = fromHash || getUiArg(ui, 'initial', 0) || children[0];
          if (initial && !(n.id in activeScreens)) activeScreens[n.id] = initial;
        }}
      }}
      if (!__aionHistoryBound && typeof window !== 'undefined' && window.addEventListener) {{
        __aionHistoryBound = true;
        const syncFromUrl = () => {{
          for (const n of bundle.program.nodes) {{
            const ui = n.kind;
            if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {{
              const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
              const target = aionResolveScreenFromHash(children) || getUiArg(ui, 'initial', 0) || children[0];
              if (target && activeScreens[n.id] !== target) {{
                navigateTo(target, {{ skipPush: true }});
                return;
              }}
            }}
          }}
        }};
        window.addEventListener('popstate', syncFromUrl);
        window.addEventListener('hashchange', syncFromUrl);
      }}
    }}

    function evalUiVisible(ui, sigs, itemCtx) {{
      if (!ui) return true;
      const rawNamed = (ui.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'visible')?.value?.value;
      if (!rawNamed) return true;
      if (rawNamed.arg_kind === 'expr') {{
        const curSigs = sigs || (typeof currentSignals === 'function' ? currentSignals() : signals);
        return truthy(evalExpr.length >= 4 ? evalExpr(rawNamed.value, null, curSigs, itemCtx) : evalExpr(rawNamed.value, null, itemCtx));
      }}
      const v = rawNamed.value;
      if (rawNamed.arg_kind === 'node_ref' || (typeof v === 'string' && (v.startsWith('#S') || v.startsWith('#C')))) {{
        return truthy(sigs && (v in sigs) ? sigs[v] : sigVal(v));
      }}
      return truthy(v);
    }}

    function isNodeVisible(id, nodeMap, parentMap) {{
      if (isInsideDynamicListTemplate(id, nodeMap, parentMap)) return false;
      const curSigs = typeof currentSignals === 'function' ? currentSignals() : signals;
      let mc = id;
      while (mc) {{
        const mu = nodeMap[mc];
        if (mu?.widget === 'MODAL' && !truthy(sigVal(getUiArg(mu, 'open', 0)))) return false;
        if (!evalUiVisible(mu, curSigs, null)) return false;
        mc = parentMap[mc];
      }}
      let cur = id;
      while (cur) {{
        const p = parentMap[cur];
        if (!p) break;
        const pUi = nodeMap[p];
        if (pUi?.widget === 'ROUTER' && activeScreens[p] && activeScreens[p] !== cur) return false;
        cur = p;
      }}
      return true;
    }}

    function navigateTo(targetId, navOpts) {{
      for (const n of bundle.program.nodes) {{
        const ui = n.kind;
        if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {{
          const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
          if (children.includes(targetId)) {{
            activeScreens[n.id] = targetId;
            if (typeof syncActiveComputed === 'function') syncActiveComputed();
            if (!navOpts?.skipPush && typeof window !== 'undefined' && window.history && window.history.pushState) {{
              try {{
                const nextHash = '#/' + aionScreenSlug(targetId);
                if (window.location.hash !== nextHash) {{
                  window.history.pushState({{ aionScreen: targetId }}, '', nextHash);
                }}
              }} catch (_) {{}}
            }}
            renderStage();
            const screenUi = bundle.program.nodes.find(x => x.id === targetId)?.kind;
            if (screenUi) runNodeEvent(screenUi, 'init', null);
            return true;
          }}
        }}
      }}
      return false;
    }}

    function truthy(v) {{ return !(v === false || v === null || v === undefined || v === 0 || v === '' || v === 'false'); }}
    function clampPct(v) {{ const n = Number(v) || 0; return Math.max(0, Math.min(100, n)); }}
    function aionFmtTime(sec) {{
      const s = Math.max(0, Math.floor(Number(sec) || 0));
      const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60), r = s % 60;
      const p = n => String(n).padStart(2, '0');
      return h > 0 ? (p(h) + ':' + p(m) + ':' + p(r)) : (p(m) + ':' + p(r));
    }}
    function aionFmtMoney(val, sym) {{
      const n = Number(val) || 0;
      const s = sym !== undefined && sym !== null ? String(sym) : '$';
      return s + n.toLocaleString('en-US', {{ minimumFractionDigits: 2, maximumFractionDigits: 2 }});
    }}
    function aionFmtDate(raw, fmt) {{
      const s = String(raw ?? '').trim();
      if (!s) return '';
      const f = (fmt !== undefined && fmt !== null && String(fmt)) ? String(fmt) : 'YYYY-MM-DD HH:mm';
      const iso = /^(\d{{4}})-(\d{{2}})-(\d{{2}})(?:[T ](\d{{2}}):(\d{{2}})(?::(\d{{2}}))?)?/.exec(s);
      if (iso) {{
        return f
          .replaceAll('YYYY', iso[1])
          .replaceAll('MM', iso[2])
          .replaceAll('DD', iso[3])
          .replaceAll('HH', iso[4] || '00')
          .replaceAll('mm', iso[5] || '00')
          .replaceAll('ss', iso[6] || '00');
      }}
      const d = new Date(isNaN(Number(s)) ? s : Number(s));
      if (isNaN(d.getTime())) return s;
      const p = n => String(n).padStart(2, '0');
      return f
        .replaceAll('YYYY', String(d.getUTCFullYear()))
        .replaceAll('MM', p(d.getUTCMonth() + 1))
        .replaceAll('DD', p(d.getUTCDate()))
        .replaceAll('HH', p(d.getUTCHours()))
        .replaceAll('mm', p(d.getUTCMinutes()))
        .replaceAll('ss', p(d.getUTCSeconds()));
    }}
    function aionClipboard(text) {{
      const s = String(text ?? '');
      try {{
        if (navigator.clipboard && navigator.clipboard.writeText) {{
          navigator.clipboard.writeText(s).catch(() => {{}});
          return;
        }}
      }} catch (_) {{}}
      try {{
        const ta = document.createElement('textarea');
        ta.value = s;
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        document.body.appendChild(ta);
        ta.select();
        document.execCommand('copy');
        document.body.removeChild(ta);
      }} catch (_) {{}}
    }}
    function aionToUint8Array(raw) {{
      if (raw instanceof Uint8Array) return raw;
      if (Array.isArray(raw)) return new Uint8Array(raw);
      if (raw && typeof raw === 'object' && raw.bytes !== undefined) return aionToUint8Array(raw.bytes);
      if (typeof raw === 'string') {{
        if (raw.startsWith('data:')) {{
          const idx = raw.indexOf(',');
          const b64 = idx >= 0 ? raw.slice(idx + 1) : '';
          const bin = atob(b64);
          const u8 = new Uint8Array(bin.length);
          for (let i = 0; i < bin.length; i++) u8[i] = bin.charCodeAt(i);
          return u8;
        }}
        return new TextEncoder().encode(raw);
      }}
      return new Uint8Array(0);
    }}
    function aionDownloadBlob(data, filename, mime) {{
      try {{
        const u8 = aionToUint8Array(data);
        const fname = String(filename || (data && typeof data === 'object' && data.name) || 'download');
        const mimeType = String(mime || (data && typeof data === 'object' && data.mime) || 'application/octet-stream');
        const blob = new Blob([u8], {{ type: mimeType }});
        const url = URL.createObjectURL(blob);
        const a = document.createElement('a');
        a.href = url;
        a.download = fname;
        a.style.display = 'none';
        document.body.appendChild(a);
        a.click();
        setTimeout(() => {{ try {{ URL.revokeObjectURL(url); a.remove(); }} catch (_) {{}} }}, 1500);
      }} catch (e) {{
        console.warn('AION DOWNLOAD failed:', e);
      }}
    }}
    function aionBuildMultipartBody(obj) {{
      const fd = new FormData();
      const appendOne = (k, v) => {{
        if (v === undefined || v === null) return;
        if (v instanceof Blob) {{
          fd.append(k, v, v.name || k);
        }} else if (v instanceof Uint8Array) {{
          fd.append(k, new Blob([v], {{ type: 'application/octet-stream' }}), k);
        }} else if (typeof v === 'object' && ('bytes' in v)) {{
          const u8 = aionToUint8Array(v.bytes);
          const blob = new Blob([u8], {{ type: v.mime || 'application/octet-stream' }});
          fd.append(k, blob, v.name || k);
        }} else {{
          fd.append(k, String(v));
        }}
      }};
      for (const [k, v] of Object.entries(obj || {{}})) {{
        if (Array.isArray(v) && v.length > 0 && v.every(x => x instanceof Blob || (x && typeof x === 'object' && 'bytes' in x))) {{
          for (const item of v) appendOne(k, item);
        }} else {{
          appendOne(k, v);
        }}
      }}
      return fd;
    }}
    function aionIsBinaryResponse(ct, apiNode) {{
      const respProp = String((apiNode.props || []).find(p => p.key === 'response')?.value || '').toLowerCase();
      if (respProp === 'blob' || respProp === 'bytes') return true;
      if (apiNode.output && apiNode.output.out_kind === 'type' && String(apiNode.output.value || '').toLowerCase() === 'bytes') return true;
      const mime = (ct || '').split(';')[0].trim().toLowerCase();
      return mime === 'application/pdf' || mime === 'application/xml' || mime === 'text/xml'
        || mime === 'application/zip' || mime === 'text/csv' || mime === 'application/octet-stream'
        || mime.startsWith('image/');
    }}
    function aionFilenameFromDisposition(cd) {{
      if (!cd) return '';
      const m = /filename\*?=(?:UTF-8''|")?([^";\r\n]+)/i.exec(cd);
      return m ? decodeURIComponent(m[1].replace(/"/g, '').trim()) : '';
    }}
    function aionPickFiles(accept, multiple) {{
      return new Promise((resolve) => {{
        const inp = document.createElement('input');
        inp.type = 'file';
        if (accept) inp.accept = String(accept);
        if (multiple) inp.multiple = true;
        inp.style.display = 'none';
        let settled = false;
        const finish = (val) => {{
          if (settled) return;
          settled = true;
          try {{ inp.remove(); }} catch (_) {{}}
          resolve(val);
        }};
        inp.onchange = async () => {{
          const files = Array.from(inp.files || []);
          const out = [];
          for (const f of files) {{
            const ab = await f.arrayBuffer();
            out.push({{
              name: f.name,
              mime: f.type || 'application/octet-stream',
              bytes: Array.from(new Uint8Array(ab)),
              size: f.size
            }});
          }}
          finish(multiple ? out : (out[0] || null));
        }};
        inp.oncancel = () => finish(multiple ? [] : null);
        document.body.appendChild(inp);
        inp.click();
      }});
    }}
    function aionCanvasToPng(nodeId) {{
      try {{
        const cvs = document.querySelector('canvas[data-aion-id="' + String(nodeId || '') + '"]');
        if (!cvs) return [];
        const dataUrl = cvs.toDataURL('image/png');
        return Array.from(aionToUint8Array(dataUrl));
      }} catch (_) {{
        return [];
      }}
    }}
    function aionSum(arr, field) {{
      if (!Array.isArray(arr)) return 0;
      return arr.reduce((acc, el) => acc + (Number(field && el && typeof el === 'object' ? el[field] : el) || 0), 0);
    }}
    const sigVal = (id) => (typeof wasmApp !== 'undefined' && wasmApp) ? currentSignals()[id] : signals[id];

    function aionBeep() {{
      try {{
        const C = window.AudioContext || window.webkitAudioContext;
        const ctx = new C();
        [0, 0.25, 0.5].forEach(t => {{
          const o = ctx.createOscillator();
          const g = ctx.createGain();
          o.type = 'square';
          o.frequency.value = 880;
          g.gain.value = 0.15;
          o.connect(g); g.connect(ctx.destination);
          o.start(ctx.currentTime + t);
          o.stop(ctx.currentTime + t + 0.16);
        }});
      }} catch (_) {{}}
      try {{ if (navigator.vibrate) navigator.vibrate([200, 100, 200]); }} catch (_) {{}}
    }}

    function aionNotify(title, body) {{
      const fallback = () => showToast(title + (body ? ': ' + body : ''));
      try {{
        if (!('Notification' in window)) return fallback();
        if (Notification.permission === 'granted') {{ new Notification(title, {{ body }}); }}
        else if (Notification.permission !== 'denied') {{
          Notification.requestPermission().then(p => {{ if (p === 'granted') new Notification(title, {{ body }}); else fallback(); }});
        }} else fallback();
      }} catch (_) {{ fallback(); }}
    }}

    function startTicks() {{
      (window.__aionTimers || []).forEach(clearInterval);
      window.__aionTimers = [];
      for (const n of bundle.program.nodes) {{
        const ui = n.kind;
        if (ui?.node_type !== 'ui') continue;
        const evs = new Set((ui.events || []).map(e => e.event).filter(e => /^tick\d*$/.test(e)));
        for (const evName of evs) {{
          const ms = evName === 'tick' ? 1000 : Math.max(50, parseInt(evName.slice(4), 10) || 1000);
          window.__aionTimers.push(setInterval(async () => {{
            window.__aionTicking = true;
            try {{ await runNodeEvent(ui, evName, null); }} finally {{ window.__aionTicking = false; }}
          }}, ms));
        }}
      }}
    }}

    function normalizeKeyComboJs(raw) {{
      let ctrl = false, alt = false, shift = false, meta = false, key = '';
      for (const part of String(raw || '').split('+')) {{
        const p = part.trim();
        if (!p) continue;
        const l = p.toLowerCase();
        if (l === 'ctrl' || l === 'control' || l === 'cmd' || l === 'command' || l === 'mod') ctrl = true;
        else if (l === 'alt' || l === 'option' || l === 'opt') alt = true;
        else if (l === 'shift') shift = true;
        else if (l === 'meta' || l === 'super' || l === 'win') meta = true;
        else if (l === 'esc' || l === 'escape') key = 'Escape';
        else if (l === 'enter' || l === 'return') key = 'Enter';
        else if (l === 'tab') key = 'Tab';
        else if (l === 'space' || l === 'spacebar' || p === ' ') key = 'Space';
        else if (l === 'backspace') key = 'Backspace';
        else if (l === 'del' || l === 'delete') key = 'Delete';
        else if (l === 'up' || l === 'arrowup') key = 'ArrowUp';
        else if (l === 'down' || l === 'arrowdown') key = 'ArrowDown';
        else if (l === 'left' || l === 'arrowleft') key = 'ArrowLeft';
        else if (l === 'right' || l === 'arrowright') key = 'ArrowRight';
        else if (l === 'home') key = 'Home';
        else if (l === 'end') key = 'End';
        else if (l === 'pageup') key = 'PageUp';
        else if (l === 'pagedown') key = 'PageDown';
        else if (p.length === 1) key = p.toUpperCase();
        else if (/^f([1-9]|1[0-2])$/i.test(p)) key = p.toUpperCase();
        else key = p;
      }}
      if (!key) return '';
      const out = [];
      if (ctrl) out.push('Ctrl');
      if (alt) out.push('Alt');
      if (shift) out.push('Shift');
      if (meta) out.push('Meta');
      out.push(key);
      return out.join('+');
    }}

    function eventToKeyCombo(e) {{
      const k = e.key;
      if (!k || k === 'Control' || k === 'Shift' || k === 'Alt' || k === 'Meta') return '';
      const isMac = /Mac|iPhone|iPad/i.test(navigator.platform || navigator.userAgent || '');
      const parts = [];
      if (e.ctrlKey || (isMac && e.metaKey)) parts.push('Ctrl');
      if (e.altKey) parts.push('Alt');
      if (e.shiftKey) parts.push('Shift');
      if (!isMac && e.metaKey) parts.push('Meta');
      parts.push(k === ' ' ? 'Space' : k);
      return normalizeKeyComboJs(parts.join('+'));
    }}

    function startKeyShortcuts() {{
      if (window.__aionKeyHandler) window.removeEventListener('keydown', window.__aionKeyHandler);
      window.__aionKeyHandler = async (e) => {{
        const combo = eventToKeyCombo(e);
        if (!combo) return;
        const inInput = ['INPUT', 'TEXTAREA', 'SELECT'].includes(document.activeElement?.tagName);
        const hasMod = e.ctrlKey || e.metaKey || e.altKey;
        if (inInput && !hasMod && combo !== 'Escape') return;
        const inactiveScreens = new Set();
        for (const n of bundle.program.nodes) {{
          if (n.kind?.node_type === 'ui' && n.kind.widget === 'ROUTER') {{
            const active = activeScreens[n.id];
            for (const c of (n.kind.body?.body_kind === 'children' ? n.kind.body.value : [])) {{
              if (c !== active) inactiveScreens.add(c);
            }}
          }}
        }}
        for (const n of bundle.program.nodes) {{
          const ui = n.kind;
          if (ui?.node_type !== 'ui' || ui.widget === 'INP' || inactiveScreens.has(n.id)) continue;
          const matching = (ui.events || []).filter(ev => ev.event.startsWith('key:') && normalizeKeyComboJs(ev.event.slice(4)) === combo);
          if (matching.length) {{
            e.preventDefault();
            for (const evName of new Set(matching.map(m => m.event))) {{
              await runNodeEvent(ui, evName, null);
            }}
          }}
        }}
      }};
      window.addEventListener('keydown', window.__aionKeyHandler);
    }}

    function showToast(msg) {{
      const el = document.getElementById('toast');
      el.textContent = msg;
      el.style.display = 'block';
      clearTimeout(window._toastTimer);
      window._toastTimer = setTimeout(() => el.style.display = 'none', 3000);
    }}

    function splitTplArgs(s) {{
      const out = [];
      let cur = '', quote = null, depth = 0;
      for (let i = 0; i < s.length; i++) {{
        const ch = s[i];
        if (quote) {{ cur += ch; if (ch === quote) quote = null; continue; }}
        if (ch === '"' || ch === "'") {{ quote = ch; cur += ch; continue; }}
        if (ch === '(') {{ depth++; cur += ch; continue; }}
        if (ch === ')') {{ depth = Math.max(0, depth - 1); cur += ch; continue; }}
        if (ch === ',' && depth === 0) {{ out.push(cur.trim()); cur = ''; continue; }}
        cur += ch;
      }}
      if (cur.trim()) out.push(cur.trim());
      return out;
    }}

    function evalTplVal(expr, itemCtx) {{
      const qIdx = expr.indexOf('??');
      if (qIdx !== -1) {{
        const lhs = evalTplVal(expr.slice(0, qIdx).trim(), itemCtx);
        if (lhs === undefined || lhs === null) return evalTplVal(expr.slice(qIdx + 2).trim(), itemCtx);
        return lhs;
      }}
      if ((expr.startsWith('"') && expr.endsWith('"')) || (expr.startsWith("'") && expr.endsWith("'"))) return expr.slice(1, -1);
      if (expr === 'true') return true;
      if (expr === 'false') return false;
      if (expr === 'null') return null;
      if (/^-?\d+(\.\d+)?$/.test(expr)) return Number(expr);
      if (expr === 'index') return itemCtx?.index;
      if (expr === 'item') return itemCtx?.item;
      if (expr.startsWith('item.')) {{
        if (!itemCtx || itemCtx.item === undefined) return undefined;
        let cur = itemCtx.item;
        for (const p of expr.slice(5).split('.')) {{
          if (cur && typeof cur === 'object' && p in cur) cur = cur[p];
          else return null;
        }}
        return cur;
      }}
      if (expr.startsWith('#')) {{
        const dot = expr.indexOf('.');
        const sigId = dot === -1 ? expr : expr.slice(0, dot);
        if (!(sigId in signals)) return undefined;
        let cur = signals[sigId];
        if (dot !== -1) {{
          for (const p of expr.slice(dot + 1).split('.')) {{
            if (cur && typeof cur === 'object' && p in cur) cur = cur[p];
            else return null;
          }}
        }}
        return cur;
      }}
      if (itemCtx?.locals && Object.prototype.hasOwnProperty.call(itemCtx.locals, expr)) return itemCtx.locals[expr];
      return undefined;
    }}

    function resolveText(tpl, itemCtx) {{
      if (typeof computedGraph !== 'undefined' && computedGraph.dirty.size > 0 && String(tpl ?? '').includes('#C')) {{
        recomputeComputedSignals();
      }}
      return String(tpl ?? '').replace(/\{{([^{{}}]+)\}}/g, (m, raw) => {{
        const expr = raw.trim();
        const fnMatch = /^([A-Z_][A-Z0-9_]*)\((.*)\)$/.exec(expr);
        if (fnMatch) {{
          const fn = fnMatch[1];
          const args = splitTplArgs(fnMatch[2]).map(a => evalTplVal(a, itemCtx));
          if (fn === 'FMT_MONEY') return aionFmtMoney(args[0] ?? 0, args[1]);
          if (fn === 'FMT_TIME') return aionFmtTime(args[0] ?? 0);
          if (fn === 'FMT_DATE') return aionFmtDate(args[0] ?? '', args[1]);
          if (fn === 'ROUND') {{ const n = Number(args[0] ?? 0) || 0, d = Math.max(0, Math.trunc(Number(args[1] ?? 0) || 0)), f = Math.pow(10, d); return String(Math.round(n * f) / f); }}
          if (fn === 'ABS') return String(Math.abs(Number(args[0] ?? 0) || 0));
          if (fn === 'FLOOR') return String(Math.floor(Number(args[0] ?? 0) || 0));
          if (fn === 'CEIL') return String(Math.ceil(Number(args[0] ?? 0) || 0));
          if (fn === 'UPPER') return String(args[0] ?? '').toUpperCase();
          if (fn === 'LOWER') return String(args[0] ?? '').toLowerCase();
          if (fn === 'TRIM') return String(args[0] ?? '').trim();
          if (fn === 'TO_STR') return String(args[0] ?? '');
        }}
        const val = evalTplVal(expr, itemCtx);
        if (val === undefined) return m;
        if (val === null) return '';
        return (typeof val === 'object') ? JSON.stringify(val) : String(val);
      }});
    }}

    function evalExpr(expr, resObj, itemCtx) {{
      if (!expr || !expr.kind) return null;
      const k = expr.kind.expr_kind;
      const v = expr.kind.value;
      if (k === 'int' || k === 'float' || k === 'str' || k === 'bool') return v;
      if (k === 'node_ref') {{
        if (typeof ensureComputedFresh === 'function') ensureComputedFresh(v);
        return signals[v];
      }}
      if (k === 'ident') {{
        if (itemCtx?.locals && Object.prototype.hasOwnProperty.call(itemCtx.locals, v)) return itemCtx.locals[v];
        if (v === 'res') return resObj;
        if (v === 'item') return itemCtx?.item;
        if (v === 'index') return itemCtx?.index;
        if (v === 'cur') return itemCtx?.cur;
        if (v === 'err') return itemCtx?.err;
        return null;
      }}
      if (k === 'member') {{
        if (v.object?.kind?.expr_kind === 'node_ref' && typeof v.object.kind.value === 'string' && /^#E(?!XT)[A-Za-z0-9_]+$/.test(v.object.kind.value)) {{
          return v.field;
        }}
        const obj = evalExpr(v.object, resObj, itemCtx);
        return obj && typeof obj === 'object' ? obj[v.field] : null;
      }}
      if (k === 'object') {{
        const obj = {{}};
        for (const [key, valExpr] of v) obj[key] = evalExpr(valExpr, resObj, itemCtx);
        return obj;
      }}
      if (k === 'list') return (v || []).map(x => evalExpr(x, resObj, itemCtx));
      if (k === 'call') {{
        const cn = v.callee?.kind?.value;
        const evArgs = (v.args || []).map(a => evalExpr(a, resObj, itemCtx));
        if (cn === 'LIST_PUSH') return [...(Array.isArray(evArgs[0]) ? evArgs[0] : []), evArgs[1]];
        if (cn === 'UID') return 'id' + Date.now().toString(36) + Math.random().toString(36).slice(2, 8);
        if (cn === 'NOW') return Date.now();
        if (cn === 'FMT_TIME') return aionFmtTime(evArgs[0]);
        if (cn === 'FMT_MONEY') return aionFmtMoney(evArgs[0], evArgs[1]);
        if (cn === 'FMT_DATE') return aionFmtDate(evArgs[0], evArgs[1]);
        if (cn === 'SUM') return aionSum(evArgs[0], evArgs[1]);
        if (cn === 'SUM_WHERE') {{
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const sf = String(evArgs[1] ?? '');
          const wf = String(evArgs[2] ?? '');
          const mv = evArgs[3];
          return arr.reduce((acc, el) => (el && typeof el === 'object' && el[wf] == mv) ? acc + (Number(el[sf]) || 0) : acc, 0);
        }}
        if (cn === 'COUNT') return Array.isArray(evArgs[0]) ? evArgs[0].length : 0;
        if (cn === 'COUNT_WHERE') {{
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const wf = String(evArgs[1] ?? '');
          const mv = evArgs[2];
          return arr.filter(el => el && typeof el === 'object' && el[wf] == mv).length;
        }}
        if (cn === 'MIN') return Math.min(Number(evArgs[0]) || 0, Number(evArgs[1]) || 0);
        if (cn === 'MAX') return Math.max(Number(evArgs[0]) || 0, Number(evArgs[1]) || 0);
        if (cn === 'CLAMP') {{
          const val = Number(evArgs[0]) || 0;
          const lo = Number(evArgs[1]) || 0;
          const hi = Number(evArgs[2]) || 0;
          return Math.min(Math.max(val, Math.min(lo, hi)), Math.max(lo, hi));
        }}
        if (cn === 'CANVAS_TO_PNG') {{
          const rawArg = k.args?.[0]?.kind;
          const targetId = rawArg?.expr_kind === 'node_ref' ? rawArg.value : String(evArgs[0] ?? '');
          return aionCanvasToPng(targetId);
        }}
        if (cn === 'MAP_GET') {{
          const obj = evArgs[0];
          const key = String(evArgs[1] ?? '');
          const def = evArgs.length > 2 ? evArgs[2] : null;
          return (obj && typeof obj === 'object' && Object.prototype.hasOwnProperty.call(obj, key)) ? obj[key] : def;
        }}
        if (cn === 'FILTER') {{
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const wf = String(evArgs[1] ?? '');
          const mv = evArgs[2];
          return arr.filter(el => el && typeof el === 'object' && el[wf] == mv);
        }}
        if (cn === 'FIND') {{
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const wf = String(evArgs[1] ?? '');
          const mv = evArgs[2];
          const found = arr.find(el => el && typeof el === 'object' && el[wf] == mv);
          return found !== undefined ? found : null;
        }}
        if (cn === 'AT') {{
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const idx = Math.trunc(Number(evArgs[1] ?? -1));
          return (idx >= 0 && idx < arr.length) ? arr[idx] : null;
        }}
        if (cn.endsWith('.is_online')) return typeof navigator !== 'undefined' ? Boolean(navigator.onLine) : true;
        if (cn.endsWith('.status')) return (typeof navigator !== 'undefined' && !navigator.onLine) ? 'offline' : 'online';
        if (cn === 'FILTER_CONTAINS') {{
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const fld = String(evArgs[1] ?? '');
          const q = String(evArgs[2] ?? '').trim().toLowerCase();
          if (!q) return [...arr];
          return arr.filter(el => {{
            const val = (el && typeof el === 'object') ? el[fld] : el;
            return String(val ?? '').toLowerCase().includes(q);
          }});
        }}
        if (cn === 'SORT_BY') {{
          const arr = Array.isArray(evArgs[0]) ? [...evArgs[0]] : [];
          const fld = String(evArgs[1] ?? '');
          const desc = String(evArgs[2] ?? 'asc').toLowerCase() === 'desc';
          arr.sort((a, b) => {{
            const av = (a && typeof a === 'object') ? a[fld] : a;
            const bv = (b && typeof b === 'object') ? b[fld] : b;
            const an = Number(av), bn = Number(bv);
            let cmp = (!Number.isNaN(an) && !Number.isNaN(bn) && av !== '' && bv !== '')
              ? (an - bn)
              : String(av ?? '').localeCompare(String(bv ?? ''));
            return desc ? -cmp : cmp;
          }});
          return arr;
        }}
        if (cn === 'ABS') return Math.abs(Number(evArgs[0]) || 0);
        if (cn === 'FLOOR') return Math.floor(Number(evArgs[0]) || 0);
        if (cn === 'CEIL') return Math.ceil(Number(evArgs[0]) || 0);
        if (cn === 'SQRT') return Math.sqrt(Number(evArgs[0]) || 0);
        if (cn === 'POW') return Math.pow(Number(evArgs[0]) || 0, Number(evArgs[1]) || 0);
        if (cn === 'HYPOT') return Math.hypot(Number(evArgs[0]) || 0, Number(evArgs[1]) || 0);
        if (cn === 'SIN') return Math.sin(Number(evArgs[0]) || 0);
        if (cn === 'COS') return Math.cos(Number(evArgs[0]) || 0);
        if (cn === 'TAN') return Math.tan(Number(evArgs[0]) || 0);
        if (cn === 'ASIN') return Math.asin(Number(evArgs[0]) || 0);
        if (cn === 'ACOS') return Math.acos(Number(evArgs[0]) || 0);
        if (cn === 'ATAN') return Math.atan(Number(evArgs[0]) || 0);
        if (cn === 'ATAN2') return Math.atan2(Number(evArgs[0]) || 0, Number(evArgs[1]) || 0);
        if (cn === 'LN') return Math.log(Number(evArgs[0]) || 0);
        if (cn === 'LOG10') return Math.log10(Number(evArgs[0]) || 0);
        if (cn === 'EXP') return Math.exp(Number(evArgs[0]) || 0);
        if (cn === 'LERP') {{ const a = Number(evArgs[0]) || 0, b = Number(evArgs[1]) || 0, t = Number(evArgs[2]) || 0; return a + (b - a) * t; }}
        if (cn === 'SIGN') return Math.sign(Number(evArgs[0]) || 0);
        if (cn === 'RAD') return (Number(evArgs[0]) || 0) * Math.PI / 180;
        if (cn === 'DEG') return (Number(evArgs[0]) || 0) * 180 / Math.PI;
        if (cn === 'PI') return Math.PI;
        if (cn === 'AVG') {{
          const list = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          if (!list.length) return 0;
          const fld = evArgs[1];
          let tot = 0;
          for (const it of list) tot += Number((fld && it && typeof it === 'object') ? it[fld] : it) || 0;
          return tot / list.length;
        }}
        if (cn === 'DATE_PARSE') {{
          const raw = String(evArgs[0] ?? '').trim();
          if (!raw) return 0;
          if (/^-?\d+$/.test(raw)) return Number(raw);
          const ms = Date.parse(raw.includes('T') || raw.includes(' ') ? (raw.endsWith('Z') ? raw : raw + 'Z') : raw + 'T00:00:00Z');
          return Number.isNaN(ms) ? 0 : ms;
        }}
        if (cn === 'DATE_ADD') {{
          const ts = Number(evArgs[0]) || 0, amt = Math.trunc(Number(evArgs[1]) || 0), u = String(evArgs[2] ?? 'days').toLowerCase();
          if (u.startsWith('ms')) return ts + amt;
          if (u.startsWith('s')) return ts + amt * 1000;
          if (u === 'm' || u.startsWith('min')) return ts + amt * 60000;
          if (u.startsWith('h')) return ts + amt * 3600000;
          if (u.startsWith('d')) return ts + amt * 86400000;
          if (u.startsWith('w')) return ts + amt * 604800000;
          const d = new Date(ts);
          if (u.startsWith('mo')) d.setUTCMonth(d.getUTCMonth() + amt);
          else if (u.startsWith('y')) d.setUTCFullYear(d.getUTCFullYear() + amt);
          return d.getTime();
        }}
        if (cn === 'DATE_DIFF') {{
          const diff = (Number(evArgs[0]) || 0) - (Number(evArgs[1]) || 0), u = String(evArgs[2] ?? 'days').toLowerCase();
          if (u.startsWith('ms')) return diff;
          if (u.startsWith('s')) return diff / 1000;
          if (u === 'm' || u.startsWith('min')) return diff / 60000;
          if (u.startsWith('h')) return diff / 3600000;
          if (u.startsWith('w')) return diff / 604800000;
          return diff / 86400000;
        }}
        if (cn === 'DATE_PARTS') {{
          const d = new Date(Number(evArgs[0]) || 0);
          return {{ year: d.getUTCFullYear(), month: d.getUTCMonth() + 1, day: d.getUTCDate(), hour: d.getUTCHours(), minute: d.getUTCMinutes(), second: d.getUTCSeconds(), weekday: d.getUTCDay() }};
        }}
        if (cn === 'SLICE') {{
          const list = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const s = Math.trunc(Number(evArgs[1]) || 0);
          return evArgs.length > 2 ? list.slice(s, Math.trunc(Number(evArgs[2]) || 0)) : list.slice(s);
        }}
        if (cn === 'REVERSE') return Array.isArray(evArgs[0]) ? [...evArgs[0]].reverse() : [];
        if (cn === 'UNIQUE') {{
          const list = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const fld = evArgs[1];
          const seen = new Set(), out = [];
          for (const it of list) {{
            const k = String((fld && it && typeof it === 'object') ? it[fld] : it);
            if (!seen.has(k)) {{ seen.add(k); out.push(it); }}
          }}
          return out;
        }}
        if (cn === 'PLUCK') {{
          const list = Array.isArray(evArgs[0]) ? evArgs[0] : [], fld = String(evArgs[1] ?? '');
          return list.map(it => (it && typeof it === 'object') ? it[fld] : null);
        }}
        if (cn === 'GROUP_BY') {{
          const list = Array.isArray(evArgs[0]) ? evArgs[0] : [], fld = String(evArgs[1] ?? ''), out = {{}};
          for (const it of list) {{
            const k = String((it && typeof it === 'object') ? (it[fld] ?? '') : it);
            if (!out[k]) out[k] = [];
            out[k].push(it);
          }}
          return out;
        }}
        if (cn === 'KEYS') return (evArgs[0] && typeof evArgs[0] === 'object' && !Array.isArray(evArgs[0])) ? Object.keys(evArgs[0]) : [];
        if (cn === 'MERGE') return Object.assign({{}}, (evArgs[0] && typeof evArgs[0] === 'object') ? evArgs[0] : {{}}, (evArgs[1] && typeof evArgs[1] === 'object') ? evArgs[1] : {{}});
        if (cn === 'STARTS_WITH') return String(evArgs[0] ?? '').startsWith(String(evArgs[1] ?? ''));
        if (cn === 'ENDS_WITH') return String(evArgs[0] ?? '').endsWith(String(evArgs[1] ?? ''));
        if (cn === 'SUBSTR') {{
          const chars = Array.from(String(evArgs[0] ?? ''));
          let s = Math.trunc(Number(evArgs[1]) || 0);
          if (s < 0) s = Math.max(0, chars.length + s);
          const len = evArgs.length > 2 ? Math.max(0, Math.trunc(Number(evArgs[2]) || 0)) : (chars.length - s);
          return chars.slice(s, s + len).join('');
        }}
        if (cn === 'PAD_LEFT') return String(evArgs[0] ?? '').padStart(Math.max(0, Math.trunc(Number(evArgs[1]) || 0)), String(evArgs[2] ?? ' ')[0] || ' ');
        if (cn === 'PAD_RIGHT') return String(evArgs[0] ?? '').padEnd(Math.max(0, Math.trunc(Number(evArgs[1]) || 0)), String(evArgs[2] ?? ' ')[0] || ' ');
        if (cn === 'URL_ENCODE') return encodeURIComponent(String(evArgs[0] ?? ''));
        if (cn === 'URL_DECODE') {{ try {{ return decodeURIComponent(String(evArgs[0] ?? '').replace(/\+/g, ' ')); }} catch {{ return String(evArgs[0] ?? ''); }} }}
        if (cn === 'BASE64_ENCODE') {{ try {{ return btoa(unescape(encodeURIComponent(String(evArgs[0] ?? '')))); }} catch {{ return ''; }} }}
        if (cn === 'BASE64_DECODE') {{ try {{ return decodeURIComponent(escape(atob(String(evArgs[0] ?? '').trim()))); }} catch {{ return ''; }} }}
        if (cn === 'CSV_PARSE') {{
          const txt = String(evArgs[0] ?? '');
          const rows = []; let row = [], cur = '', inQ = false;
          for (let i = 0; i < txt.length; i++) {{
            const c = txt[i];
            if (inQ) {{
              if (c === '"' && txt[i + 1] === '"') {{ cur += '"'; i++; }}
              else if (c === '"') inQ = false;
              else cur += c;
            }} else if (c === '"') inQ = true;
            else if (c === ',') {{ row.push(cur); cur = ''; }}
            else if (c === '\r' || c === '\n') {{
              if (c === '\r' && txt[i + 1] === '\n') i++;
              row.push(cur); cur = ''; rows.push(row); row = [];
            }} else cur += c;
          }}
          if (cur.length || row.length) {{ row.push(cur); rows.push(row); }}
          if (rows.length < 2) return [];
          const hdr = rows[0].map(h => h.trim());
          return rows.slice(1).filter(r => !(r.length === 1 && r[0] === '')).map(r => {{
            const o = {{}}; hdr.forEach((h, idx) => o[h] = r[idx] ?? ''); return o;
          }});
        }}
        if (cn === 'CSV_STRINGIFY') {{
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          if (!arr.length) return '';
          const hdr = [];
          for (const r of arr) if (r && typeof r === 'object') for (const k of Object.keys(r)) if (!hdr.includes(k)) hdr.push(k);
          const esc = (v) => {{ const s = String(v ?? ''); return /[,"\n\r]/.test(s) ? '"' + s.replace(/"/g, '""') + '"' : s; }};
          return [hdr.map(esc).join(','), ...arr.map(r => hdr.map(h => esc(r?.[h])).join(','))].join('\n');
        }}
        if (cn === 'RAND') return Math.random();
        if (cn === 'RAND_INT') {{
          const a = Math.trunc(Number(evArgs[0]) || 0), b = Math.trunc(Number(evArgs[1]) || 100);
          const lo = Math.min(a, b), hi = Math.max(a, b);
          return lo + Math.floor(Math.random() * (hi - lo + 1));
        }}
        if (cn === 'TO_INT') return Math.trunc(Number(evArgs[0]) || 0);
        if (cn === 'TO_FLOAT') return Number(evArgs[0]) || 0;
        if (cn === 'TO_STR') return String(evArgs[0] ?? '');
        if (cn === 'TRIM') return String(evArgs[0] ?? '').trim();
        if (cn === 'LOWER') return String(evArgs[0] ?? '').toLowerCase();
        if (cn === 'UPPER') return String(evArgs[0] ?? '').toUpperCase();
        if (cn === 'LEN') {{
          const x = evArgs[0];
          if (Array.isArray(x) || typeof x === 'string') return x.length;
          if (x && typeof x === 'object') return Object.keys(x).length;
          return 0;
        }}
        if (cn === 'CONTAINS') {{
          const h = evArgs[0], n = evArgs[1];
          if (Array.isArray(h)) return h.includes(n);
          if (typeof h === 'string') return h.includes(String(n ?? ''));
          if (h && typeof h === 'object') return Object.prototype.hasOwnProperty.call(h, String(n ?? ''));
          return false;
        }}
        if (cn === 'ROUND') {{
          const d = Math.pow(10, Number(evArgs[1]) || 0);
          return Math.round((Number(evArgs[0]) || 0) * d) / d;
        }}
        return null;
      }}
      if (k === 'binary') {{
        if (v.op === 'Coalesce') {{
          const l = evalExpr(v.left, resObj, itemCtx);
          return (l !== null && l !== undefined) ? l : evalExpr(v.right, resObj, itemCtx);
        }}
        const l = evalExpr(v.left, resObj, itemCtx);
        const r = evalExpr(v.right, resObj, itemCtx);
        switch (v.op) {{
          case 'Add': return (typeof l === 'string' || typeof r === 'string') ? (String(l ?? '') + String(r ?? '')) : ((Number(l) || 0) + (Number(r) || 0));
          case 'Sub': return (Number(l) || 0) - (Number(r) || 0);
          case 'Mul': return (Number(l) || 0) * (Number(r) || 0);
          case 'Div': return Number(r) ? (Number(l) / Number(r)) : 0;
          case 'Eq': return l === r;
          case 'Ne': return l !== r;
          case 'Lt': return Number(l) < Number(r);
          case 'Le': return Number(l) <= Number(r);
          case 'Gt': return Number(l) > Number(r);
          case 'Ge': return Number(l) >= Number(r);
          case 'And': return truthy(l) && truthy(r);
          case 'Or': return truthy(l) || truthy(r);
        }}
      }}
      if (k === 'not') return !truthy(evalExpr(v, resObj, itemCtx));
      if (k === 'ternary') {{
        return truthy(evalExpr(v.cond, resObj, itemCtx))
          ? evalExpr(v.then_expr, resObj, itemCtx)
          : evalExpr(v.else_expr, resObj, itemCtx);
      }}
      return null;
    }}

    const computedGraph = {{
      programRef: null,
      byId: new Map(),
      revDeps: new Map(),
      topo: [],
      dirty: new Set(),
      initialized: false
    }};

    function ensureComputedGraph() {{
      const prog = bundle?.program;
      if (!prog || !Array.isArray(prog.nodes)) return false;
      if (computedGraph.programRef === prog) return true;
      computedGraph.programRef = prog;
      computedGraph.byId.clear();
      computedGraph.revDeps.clear();
      computedGraph.topo = [];
      computedGraph.dirty.clear();
      computedGraph.initialized = false;

      const depsById = new Map();
      const inDegree = new Map();
      const scanDeps = (val, out) => {{
        if (!val || typeof val !== 'object') return;
        if (val.expr_kind === 'node_ref' && typeof val.value === 'string' && /^#[SC]/.test(val.value) && !val.value.startsWith('#CFG') && !val.value.startsWith('#CMP')) {{
          out.add(val.value);
        }} else if (val.expr_kind === 'str' && typeof val.value === 'string' && val.value.includes('#')) {{
          const re = /#([SC][A-Za-z0-9_]*)/g;
          let m;
          while ((m = re.exec(val.value)) !== null) {{
            if (!m[0].startsWith('#CFG') && !m[0].startsWith('#CMP')) out.add(m[0]);
          }}
        }}
        if (Array.isArray(val)) {{
          for (const el of val) scanDeps(el, out);
        }} else {{
          for (const v of Object.values(val)) {{
            if (v && typeof v === 'object') scanDeps(v, out);
          }}
        }}
      }};

      for (const n of prog.nodes) {{
        if (n.kind?.node_type === 'computed') {{
          computedGraph.byId.set(n.id, n);
          inDegree.set(n.id, 0);
        }}
      }}
      for (const [cid, n] of computedGraph.byId.entries()) {{
        const deps = new Set();
        scanDeps(n.kind.expr, deps);
        deps.delete(cid);
        depsById.set(cid, deps);
        for (const d of deps) {{
          if (!computedGraph.revDeps.has(d)) computedGraph.revDeps.set(d, new Set());
          computedGraph.revDeps.get(d).add(cid);
          if (computedGraph.byId.has(d)) {{
            inDegree.set(cid, (inDegree.get(cid) || 0) + 1);
          }}
        }}
      }}

      const queue = [];
      for (const [cid, deg] of inDegree.entries()) {{
        if (deg === 0) queue.push(cid);
      }}
      while (queue.length > 0) {{
        const cur = queue.shift();
        computedGraph.topo.push(cur);
        const dependents = computedGraph.revDeps.get(cur);
        if (!dependents) continue;
        for (const dep of dependents) {{
          if (!computedGraph.byId.has(dep)) continue;
          const nextDeg = (inDegree.get(dep) || 1) - 1;
          inDegree.set(dep, nextDeg);
          if (nextDeg === 0) queue.push(dep);
        }}
      }}
      if (computedGraph.topo.length < computedGraph.byId.size) {{
        for (const cid of computedGraph.byId.keys()) {{
          if (!computedGraph.topo.includes(cid)) computedGraph.topo.push(cid);
        }}
      }}
      for (const cid of computedGraph.topo) computedGraph.dirty.add(cid);
      return true;
    }}

    function markComputedDirty(sigId) {{
      if (!sigId || !ensureComputedGraph()) return;
      const stack = [sigId];
      const seen = new Set();
      while (stack.length > 0) {{
        const cur = stack.pop();
        const dependents = computedGraph.revDeps.get(cur);
        if (!dependents) continue;
        for (const cid of dependents) {{
          if (seen.has(cid)) continue;
          seen.add(cid);
          computedGraph.dirty.add(cid);
          stack.push(cid);
        }}
      }}
    }}

    function ensureComputedFresh(sigId) {{
      if (computedGraph.dirty.has(sigId)) {{
        recomputeComputedSignals();
      }}
    }}

    function recomputeComputedSignals() {{
      const dirtyRoots = arguments[0];
      if (!ensureComputedGraph()) return;
      if (dirtyRoots) {{
        if (Array.isArray(dirtyRoots)) dirtyRoots.forEach(markComputedDirty);
        else markComputedDirty(dirtyRoots);
      }}
      if (computedGraph.initialized && computedGraph.dirty.size === 0) return;
      const toEval = computedGraph.dirty;
      for (const cid of computedGraph.topo) {{
        if (computedGraph.initialized && !toEval.has(cid)) continue;
        const n = computedGraph.byId.get(cid);
        if (!n) continue;
        signals[cid] = evalExpr(n.kind.expr, null, null);
        toEval.delete(cid);
      }}
      toEval.clear();
      computedGraph.initialized = true;
    }}

    function updateSignalsUI() {{
      recomputeComputedSignals();
      for (const el of document.querySelectorAll('[data-template]')) {{
        const nextText = resolveText(el.dataset.template, null);
        if (el.textContent !== nextText) el.textContent = nextText;
      }}
    }}

{client_ext_js}

    async function runNodeEvent(ui, evName, itemCtx) {{
      const handlers = (ui.events || []).filter(e => e.event === evName);
      if (!handlers.length) return;
      const state = {{ needsRender: false, aborted: false }};

      async function execActionList(actions, ctx, depth) {{
        for (const inner of (actions || [])) {{
          await execAction(inner, ctx, depth);
          if (state.aborted) return;
        }}
      }}

      async function execAction(act, ctx, depth) {{
        if (!act || depth > 16 || state.aborted) return;
        if (act.action_kind === 'block') {{
          const childCtx = {{ ...(ctx || {{}}), locals: {{ ...(ctx?.locals || {{}}) }} }};
          await execActionList(act.actions, childCtx, depth + 1);
          return;
        }}
        if (act.action_kind === 'let' || act.action_kind === 'assign_local') {{
          if (!ctx.locals) ctx.locals = {{}};
          ctx.locals[act.name] = evalExpr(act.value, null, ctx);
          return;
        }}
        if (act.action_kind === 'for') {{
          const list = evalExpr(act.iter, null, ctx);
          if (Array.isArray(list)) {{
            if (!ctx.locals) ctx.locals = {{}};
            const hadItem = Object.prototype.hasOwnProperty.call(ctx.locals, act.item);
            const prevItem = ctx.locals[act.item];
            const hasIdx = Boolean(act.index);
            const hadIdx = hasIdx && Object.prototype.hasOwnProperty.call(ctx.locals, act.index);
            const prevIdx = hasIdx ? ctx.locals[act.index] : undefined;
            for (let i = 0; i < list.length; i++) {{
              ctx.locals[act.item] = list[i];
              if (hasIdx) ctx.locals[act.index] = i;
              await execActionList(act.actions, ctx, depth + 1);
              if (state.aborted) break;
            }}
            if (hadItem) ctx.locals[act.item] = prevItem; else delete ctx.locals[act.item];
            if (hasIdx) {{ if (hadIdx) ctx.locals[act.index] = prevIdx; else delete ctx.locals[act.index]; }}
          }}
          return;
        }}
        if (act.action_kind === 'if') {{
          if (truthy(evalExpr(act.cond, null, ctx))) {{
            await execActionList(act.then_actions, ctx, depth + 1);
          }} else if (act.else_actions) {{
            await execActionList(act.else_actions, ctx, depth + 1);
          }}
          return;
        }}
        if (act.action_kind === 'generic' && act.name === 'RUN') {{
          const actId = act.args?.[0]?.kind?.value;
          const actNode = (bundle?.program?.nodes || []).find(n => n.id === actId && n.kind?.node_type === 'action');
          if (actNode) {{
            const params = actNode.kind.params || [];
            const callLocals = {{ ...(ctx?.locals || {{}}) }};
            for (let pi = 0; pi < params.length; pi++) {{
              const argExpr = act.args?.[pi + 1];
              callLocals[params[pi].name] = argExpr ? evalExpr(argExpr, null, ctx) : null;
            }}
            const callCtx = {{ ...(ctx || {{}}), locals: callLocals }};
            await execActionList(actNode.kind.actions, callCtx, depth + 1);
          }}
          return;
        }}
        await execSingleAction(act, ctx);
      }}

      async function execSingleAction(act, itemCtx) {{
        if (act.action_kind === 'generic') {{
          if (act.name === 'NAV') {{
            const target = act.args?.[0]?.kind?.value;
            if (target) {{
              flushPersisted();
              navigateTo(target);
              state.needsRender = false;
            }}
            return;
          }}
          if (act.name === 'BEEP') {{ aionBeep(); return; }}
          if (act.name === 'CLIPBOARD') {{
            const txt = evalExpr(act.args?.[0], null, itemCtx);
            aionClipboard(txt);
            return;
          }}
          if (act.name === 'DOWNLOAD') {{
            const evArg = (idx) => evalExpr(act.args?.[idx], null, itemCtx);
            aionDownloadBlob(evArg(0), act.args?.[1] ? evArg(1) : undefined, act.args?.[2] ? evArg(2) : undefined);
            return;
          }}
          if (act.name === 'NOTIFY') {{
            aionNotify(
              resolveText(String(evalExpr(act.args?.[0], null, itemCtx) ?? ''), itemCtx),
              resolveText(String(evalExpr(act.args?.[1], null, itemCtx) ?? ''), itemCtx)
            );
            return;
          }}
          if (act.name === 'SETAT') {{
            const sigId = act.args?.[0]?.kind?.value;
            const idx = Number(evalExpr(act.args?.[1], null, itemCtx));
            const val = evalExpr(act.args?.[2], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId]) && idx >= 0 && idx < signals[sigId].length) {{
              const cur = [...signals[sigId]];
              cur[idx] = val;
              signals[sigId] = cur;
              markComputedDirty(sigId);
              markDirtyPersist(sigId);
              state.needsRender = true;
            }}
            return;
          }}
          if (act.name === 'PUSH') {{
            const sigId = act.args?.[0]?.kind?.value;
            const elem = evalExpr(act.args?.[1], null, itemCtx);
            if (sigId) {{
              const cur = Array.isArray(signals[sigId]) ? [...signals[sigId]] : [];
              cur.push(elem);
              signals[sigId] = cur;
              markComputedDirty(sigId);
              markDirtyPersist(sigId);
              state.needsRender = true;
            }}
            return;
          }}
          if (act.name === 'REMOVE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const target = evalExpr(act.args?.[1], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {{
              const cur = [...signals[sigId]];
              if (typeof target === 'number') cur.splice(target, 1);
              else {{ const idx = cur.indexOf(target); if (idx >= 0) cur.splice(idx, 1); }}
              signals[sigId] = cur;
              markComputedDirty(sigId);
              markDirtyPersist(sigId);
              state.needsRender = true;
            }}
            return;
          }}
          if (act.name === 'UPDATE_WHERE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {{
              signals[sigId] = signals[sigId].map((el) => {{
                if (el && typeof el === 'object' && el[field] === matchVal) {{
                  const curCtx = {{ ...(itemCtx || {{}}), cur: el }};
                  const patch = evalExpr(act.args?.[3], null, curCtx);
                  if (patch && typeof patch === 'object') {{
                    return {{ ...el, ...patch }};
                  }}
                }}
                return el;
              }});
              markComputedDirty(sigId);
              markDirtyPersist(sigId);
              state.needsRender = true;
            }}
            return;
          }}
          if (act.name === 'REMOVE_WHERE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {{
              signals[sigId] = signals[sigId].filter((el) => !(el && typeof el === 'object' && el[field] === matchVal));
              markComputedDirty(sigId);
              markDirtyPersist(sigId);
              state.needsRender = true;
            }}
            return;
          }}
          if (act.name && act.name.includes('.')) {{
            const dotIdx = act.name.indexOf('.');
            const alias = act.name.slice(0, dotIdx);
            const method = act.name.slice(dotIdx + 1);
            const evArgs = (act.args || []).map(a => evalExpr(a, null, itemCtx));
            try {{
              await invokeClientExt(alias, method, evArgs);
            }} catch (err) {{
              await triggerErrHandler(ui, evName, err, itemCtx);
              state.aborted = true;
            }}
            return;
          }}
        }}
        if (act.action_kind === 'set') {{
          const extCall = extractExtMemberCall(act.value);
          let nextVal;
          const setCallKind = act.value?.kind;
          const setCallVal = setCallKind?.expr_kind === 'call' ? (setCallKind.value || setCallKind) : null;
          if (setCallVal?.callee?.kind?.expr_kind === 'ident' && (setCallVal.callee.kind.value === 'PICK_FILE' || setCallVal.callee.kind.value === 'PICK_FILES')) {{
            const isMulti = setCallVal.callee.kind.value === 'PICK_FILES';
            const acc = setCallVal.args?.[0] ? evalExpr(setCallVal.args[0], null, itemCtx) : undefined;
            nextVal = await aionPickFiles(acc, isMulti);
          }} else if (extCall) {{
            const evArgs = extCall.args.map(a => evalExpr(a, null, itemCtx));
            try {{
              nextVal = await invokeClientExt(extCall.alias, extCall.method, evArgs);
            }} catch (err) {{
              await triggerErrHandler(ui, evName, err, itemCtx);
              state.aborted = true;
              return;
            }}
          }} else {{
            nextVal = evalExpr(act.value, null, itemCtx);
          }}
          signals[act.signal] = coerceVal(act.signal, nextVal);
          markComputedDirty(act.signal);
          markDirtyPersist(act.signal);
          state.needsRender = true;
          return;
        }}
        if (act.action_kind === 'toast') {{
          showToast(resolveText(String(evalExpr(act.message, null, itemCtx) ?? ''), itemCtx));
          return;
        }}
        if (act.action_kind === 'call') {{
          const apiNode = bundle.program.nodes.find(n => n.id === act.api)?.kind;
          if (!apiNode) return;
          const payload = evalExpr(act.payload, null, itemCtx) || {{}};
          const srvNode = bundle.program.nodes.find(n => n.id === apiNode.srv_ref)?.kind;
          const isRemote = srvNode?.node_type === 'srv' && String(srvNode.protocol || '').toUpperCase() === 'REMOTE';
          let base = (window.__AION_API_BASE_URL__ || bundle.apiBaseUrl || '').replace(/\/+$/, '');
          if (isRemote) {{
            const urlProp = (srvNode.props || []).find(p => p.key === 'url')?.value;
            if (urlProp) base = String(urlProp).replace(/\/+$/, '');
          }}
          const buildHeaders = (isProto, isMultipart) => {{
            const headers = isMultipart
              ? {{ 'Accept': 'application/json' }}
              : {{ 'Content-Type': 'application/json', 'Accept': 'application/json' }};
            if (isRemote) {{
              const authProp = (srvNode.props || []).find(p => p.key === 'auth')?.value;
              if (typeof authProp === 'string' && authProp) {{
                if (authProp.startsWith('#S') || authProp.startsWith('#C')) {{
                  const tok = sigVal(authProp);
                  if (tok) headers['Authorization'] = 'Bearer ' + String(tok);
                }} else {{
                  const resolvedAuth = resolveText(authProp, itemCtx);
                  if (resolvedAuth) headers['Authorization'] = resolvedAuth;
                }}
              }}
              const applyHdrs = (propsList) => {{
                const hMap = (propsList || []).find(p => p.key === 'headers')?.value;
                if (hMap && typeof hMap === 'object' && !Array.isArray(hMap)) {{
                  for (const [hk, hv] of Object.entries(hMap)) {{
                    if (typeof hv === 'string' && (hv.startsWith('#S') || hv.startsWith('#C'))) {{
                      const v = signals[hv];
                      if (v !== undefined && v !== null && String(v) !== '') headers[hk] = String(v);
                    }} else if (typeof hv === 'string') {{
                      headers[hk] = resolveText(hv, itemCtx);
                    }} else if (hv !== undefined && hv !== null) {{
                      headers[hk] = String(hv);
                    }}
                  }}
                }}
              }};
              applyHdrs(srvNode.props);
              applyHdrs(apiNode.props);
            }}
            if (isProto && !isMultipart) {{
              headers['Content-Type'] = 'application/x-protobuf';
              headers['Accept'] = 'application/x-protobuf';
            }}
            return headers;
          }};
          const remaining = {{ ...payload }};
          let resolvedPath = String(apiNode.path || '');
          resolvedPath = resolvedPath.replace(/:([A-Za-z_][A-Za-z0-9_]*)|\{{([A-Za-z_][A-Za-z0-9_]*)\}}/g, (m, k1, k2) => {{
            const key = k1 || k2;
            if (key in remaining) {{
              const v = remaining[key];
              delete remaining[key];
              return encodeURIComponent(String(v ?? ''));
            }}
            return m;
          }});
          const method = apiNode.method.toUpperCase();
          let finalUrl = base + resolvedPath;
          if ((method === 'GET' || method === 'DELETE') && Object.keys(remaining).length > 0) {{
            const qs = new URLSearchParams();
            for (const [k, v] of Object.entries(remaining)) {{
              if (v !== undefined && v !== null) qs.append(k, String(v));
            }}
            const qstr = qs.toString();
            if (qstr) finalUrl += (finalUrl.includes('?') ? '&' : '?') + qstr;
          }}
          try {{
            const isMultipart = Boolean((apiNode.props || []).find(p => p.key === 'multipart')?.value)
              || Object.values(remaining).some(v => v instanceof Blob || (v && typeof v === 'object' && 'bytes' in v && 'name' in v));
            const isProto = !isMultipart && Boolean(
              (apiNode.props || []).find(p => p.key === 'proto')?.value
              ?? (srvNode && srvNode.props || []).find(p => p.key === 'proto')?.value
            );
            const nodeMap = isProto
              ? Object.fromEntries(((bundle && bundle.program && bundle.program.nodes) || []).map(n => [n.id, n.kind]))
              : null;
            const makeReqBody = () => (method === 'GET' || method === 'DELETE')
              ? undefined
              : (isMultipart
                  ? aionBuildMultipartBody(remaining)
                  : (isProto ? encodeProtoMessage(remaining, apiNode.input_fields, nodeMap) : JSON.stringify(remaining)));
            let resp = await fetch(finalUrl, {{
              method,
              headers: buildHeaders(isProto, isMultipart),
              body: makeReqBody()
            }});
            const on401Act = isRemote && ((srvNode.props || []).find(p => p.key === 'on_401' || p.key === 'refresh')?.value);
            if (resp.status === 401 && typeof on401Act === 'string' && on401Act.startsWith('#ACT') && !itemCtx?.__aion401Retry) {{
              await runNodeEvent(
                {{ events: [{{ event: '__on_401', action: {{ action_kind: 'generic', name: 'RUN', args: [{{ kind: {{ value: on401Act }} }}] }} }}] }},
                '__on_401',
                {{ ...(itemCtx || {{}}), __aion401Retry: true }}
              );
              resp = await fetch(finalUrl, {{
                method,
                headers: buildHeaders(isProto, isMultipart),
                body: makeReqBody()
              }});
            }}
            const ct = (resp.headers.get('content-type') || '').toLowerCase();
            let data;
            if (isProto && ct.includes('protobuf')) {{
              data = decodeProtoMessage(new Uint8Array(await resp.arrayBuffer()), apiNode.output, nodeMap);
            }} else if (resp.ok && aionIsBinaryResponse(ct, apiNode)) {{
              const u8 = new Uint8Array(await resp.arrayBuffer());
              data = {{
                bytes: Array.from(u8),
                mime: ct.split(';')[0].trim() || 'application/octet-stream',
                name: aionFilenameFromDisposition(resp.headers.get('content-disposition')) || 'download'
              }};
            }} else {{
              data = await resp.json().catch(() => ({{}}));
            }}
            const acceptStatus = (apiNode.props || []).find(p => p.key === 'accept_status')?.value;
            const isAccepted = resp.ok || (Array.isArray(acceptStatus) && acceptStatus.includes(resp.status));
            if (!isAccepted) {{
              const httpErr = new Error((data && data.error) || ('HTTP ' + resp.status));
              httpErr.status = resp.status;
              httpErr.body = data;
              throw httpErr;
            }}
            if (act.bind) {{
              const nextVal = evalExpr(act.bind.value, data, itemCtx);
              signals[act.bind.signal] = (nextVal === undefined || nextVal === null) ? defaultValForSignal(act.bind.signal) : nextVal;
              markComputedDirty(act.bind.signal);
              markDirtyPersist(act.bind.signal);
              state.needsRender = true;
            }}
          }} catch (err) {{
            await triggerErrHandler(ui, evName, err, itemCtx);
            state.aborted = true;
          }}
        }}
      }}

      for (const handler of handlers) {{
        if (handler.guard && !truthy(evalExpr(handler.guard, null, itemCtx))) continue;
        state.aborted = false;
        const rootCtx = {{ ...(itemCtx || {{}}), locals: {{ ...(itemCtx?.locals || {{}}) }} }};
        await execAction(handler.action, rootCtx, 0);
      }}

      if (state.needsRender) {{
        recomputeComputedSignals();
        savePersisted();
        renderStage();
      }}
    }}

    async function handleNodeClick(ui) {{ return runNodeEvent(ui, 'tap', null); }}

    // Swipe-to-reveal actions for dynamic LIST rows (`swipe_start` / `swipe_end`).
    function wrapSwipeRow(rowEl, startId, endId, nodeMap, itemCtx) {{
      const wrap = document.createElement('div');
      wrap.className = 'aion-swipe-row';
      wrap.style.cssText = 'position:relative;overflow:hidden;flex:none;border-radius:' + (rowEl.style.borderRadius || '0');
      const makePanel = (id, side) => {{
        if (!id) return null;
        const panel = document.createElement('div');
        panel.style.cssText = 'position:absolute;top:0;bottom:0;display:flex;align-items:stretch;' + side + ':0;';
        const c = renderDynamicNode(id, nodeMap, itemCtx);
        if (c) {{
          c.style.height = '100%';
          c.style.borderRadius = '0';
          c.style.border = 'none';
          c.style.boxSizing = 'border-box';
          panel.appendChild(c);
        }}
        wrap.appendChild(panel);
        return panel;
      }};
      const startPanel = makePanel(startId, 'left');
      const endPanel = makePanel(endId, 'right');
      const fg = document.createElement('div');
      fg.style.cssText = 'position:relative;touch-action:pan-y;background:#FFFFFF;';
      fg.appendChild(rowEl);
      wrap.appendChild(fg);
      let x = 0, startX = 0, startY = 0, base = 0, dragging = false, moved = false;
      const maxStart = () => (startPanel ? startPanel.offsetWidth : 0);
      const maxEnd = () => (endPanel ? endPanel.offsetWidth : 0);
      const setX = (v, animate) => {{
        x = Math.max(-maxEnd(), Math.min(maxStart(), v));
        fg.style.transition = animate ? 'transform .18s ease-out' : 'none';
        fg.style.transform = 'translateX(' + x + 'px)';
      }};
      fg.addEventListener('pointerdown', ev => {{
        if (ev.button !== undefined && ev.button !== 0) return;
        dragging = true; moved = false;
        startX = ev.clientX; startY = ev.clientY; base = x;
      }});
      fg.addEventListener('pointermove', ev => {{
        if (!dragging) return;
        const dx = ev.clientX - startX, dy = ev.clientY - startY;
        if (!moved) {{
          if (Math.abs(dx) < 6 || Math.abs(dx) < Math.abs(dy)) return;
          moved = true;
          try {{ fg.setPointerCapture(ev.pointerId); }} catch (_) {{}}
        }}
        setX(base + dx, false);
      }});
      const endDrag = () => {{
        if (!dragging) return;
        dragging = false;
        if (!moved) return;
        if (x > 0) setX(x > maxStart() / 2 ? maxStart() : 0, true);
        else setX(-x > maxEnd() / 2 ? -maxEnd() : 0, true);
      }};
      fg.addEventListener('pointerup', endDrag);
      fg.addEventListener('pointercancel', endDrag);
      fg.addEventListener('click', ev => {{
        if (moved) {{ moved = false; ev.stopPropagation(); ev.preventDefault(); }}
        else if (x !== 0) {{ setX(0, true); ev.stopPropagation(); ev.preventDefault(); }}
      }}, true);
      return wrap;
    }}

    function renderDynamicNode(tplId, nodeMap, itemCtx) {{
      const ui = nodeMap[tplId];
      if (!ui || ui.node_type !== 'ui') return null;
      if (!evalUiVisible(ui, signals, itemCtx)) return null;
      if (ui.widget === 'TXT') {{
        const span = document.createElement('span');
        span.style.fontSize = (getUiArg(ui, 'size', 0) ?? 14) + 'px';
        span.style.fontWeight = String(getUiArg(ui, 'weight', 1) ?? 400);
        span.style.color = resolveColor(getUiArg(ui, 'color', 2), '#0F172A');
        const wArg = (ui?.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'w')?.value?.value;
        if (wArg) {{
          span.style.display = 'inline-block';
          span.style.boxSizing = 'border-box';
          span.style.flexShrink = '0';
          if (wArg.arg_kind === 'percent') span.style.width = wArg.value + '%';
          else if (typeof wArg.value === 'number') span.style.width = wArg.value + 'px';
        }}
        const maxWArg = (ui?.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'max_w')?.value?.value;
        if (maxWArg && typeof maxWArg.value === 'number') {{
          span.style.maxWidth = maxWArg.value + 'px';
        }}
        const alignArg = getUiArg(ui, 'align', null);
        if (alignArg === 'center' || alignArg === 'right' || alignArg === 'left') span.style.textAlign = alignArg;
        if (getUiArg(ui, 'ellipsis', null) === true) {{
          span.style.overflow = 'hidden';
          span.style.textOverflow = 'ellipsis';
          span.style.whiteSpace = 'nowrap';
          if (!span.style.display) span.style.display = 'block';
        }} else if (getUiArg(ui, 'wrap', null) === true) {{
          span.style.whiteSpace = 'normal';
          span.style.wordBreak = 'break-word';
        }}
        if (ui.body?.body_kind === 'text') span.textContent = resolveText(ui.body.value.template, itemCtx);
        return span;
      }}
      if (ui.widget === 'ICON') {{
        const size = getUiArg(ui, 'size', 0) ?? 24;
        const color = resolveColor(getUiArg(ui, 'color', 1), '#0F172A');
        const name = ui.body?.body_kind === 'text' ? resolveText(ui.body.value.template, itemCtx).trim() : '';
        const d = (bundle.icons && bundle.icons[name]) || '';
        const el = document.createElement('span');
        el.style.display = 'inline-flex';
        el.style.alignItems = 'center';
        el.style.justifyContent = 'center';
        el.style.flexShrink = '0';
        el.style.pointerEvents = 'none';
        const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
        svg.setAttribute('viewBox', '0 0 24 24');
        svg.setAttribute('width', String(size));
        svg.setAttribute('height', String(size));
        svg.setAttribute('fill', 'none');
        svg.setAttribute('stroke', color);
        svg.setAttribute('stroke-width', '2');
        svg.setAttribute('stroke-linecap', 'round');
        svg.setAttribute('stroke-linejoin', 'round');
        if (d) {{
          const p = document.createElementNS('http://www.w3.org/2000/svg', 'path');
          p.setAttribute('d', d);
          svg.appendChild(p);
        }}
        el.appendChild(svg);
        return el;
      }}
      if (ui.widget === 'BTN') {{
        const btn = document.createElement('button');
        btn.className = 'aion-btn';
        btn.style.display = 'inline-flex';
        btn.style.alignItems = 'center';
        btn.style.justifyContent = 'center';
        btn.style.width = (getUiArg(ui, 'w', 0) ?? 90) + 'px';
        btn.style.height = (getUiArg(ui, 'h', 1) ?? 32) + 'px';
        btn.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
        const isDisabled = applyBtnStyle(btn, ui);
        btn.onclick = () => {{ if (!isDisabled) runNodeEvent(ui, 'tap', itemCtx); }};
        for (const ch of (ui.body?.body_kind === 'children' ? ui.body.value : [])) {{
          const c = renderDynamicNode(ch, nodeMap, itemCtx);
          if (c) btn.appendChild(c);
        }}
        return btn;
      }}
      const div = document.createElement('div');
      div.style.display = 'flex';
      const dir = getUiArg(ui, 'dir', 0);
      div.style.flexDirection = (dir === 'h' || dir === 'row') ? 'row' : 'column';
      const j = getUiArg(ui, 'justify', 1);
      div.style.justifyContent = (j === 'sb' || j === 'space_between') ? 'space-between' : (j === 'sa' || j === 'space_around') ? 'space-around' : (j === 'c' || j === 'center') ? 'center' : (j === 'e' || j === 'end') ? 'flex-end' : 'flex-start';
      const al = getUiArg(ui, 'align', 2);
      div.style.alignItems = (al === 's' || al === 'start') ? 'flex-start' : (al === 'e' || al === 'end') ? 'flex-end' : (al === 'st' || al === 'stretch') ? 'stretch' : 'center';
      div.style.gap = (getUiArg(ui, 'gap', 3) ?? 8) + 'px';
      const pad = getUiArg(ui, 'pad', null);
      const padX = getUiArg(ui, 'pad_x', null) ?? pad;
      const padY = getUiArg(ui, 'pad_y', null) ?? pad;
      div.style.padding = (padY !== undefined ? padY : 0) + 'px ' + (padX !== undefined ? padX : 0) + 'px';
      const bg = resolveColor(getUiArg(ui, 'bg', null), null);
      const bgEnd = resolveColor(getUiArg(ui, 'bg_end', null), null);
      if (bg && bgEnd) applySurfaceBg(div, bg, bgEnd, getUiArg(ui, 'grad_dir', null));
      else div.style.background = bg || 'transparent';
      div.style.borderRadius = (getUiArg(ui, 'r', null) ?? 0) + 'px';
      const bdr = resolveColor(getUiArg(ui, 'border', null), null);
      if (bdr) applyBorderStyle(div, bdr, getUiArg(ui, 'border_w', null)); else div.style.border = 'none';
      applyShadowStyle(div, getUiArg(ui, 'shadow', null));
      const wArg = (ui?.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'w')?.value?.value;
      if (wArg) {{
        if (wArg.arg_kind === 'percent') {{
          div.style.width = wArg.value + '%';
          div.style.flexShrink = '0';
        }} else if (typeof wArg.value === 'number') {{
          div.style.width = wArg.value + 'px';
          div.style.flexShrink = '0';
        }}
      }}
      const hArg = (ui?.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'h')?.value?.value;
      if (hArg) {{
        if (hArg.arg_kind === 'percent') div.style.minHeight = hArg.value + '%';
        else if (typeof hArg.value === 'number') div.style.minHeight = hArg.value + 'px';
      }}
      for (const ch of (ui.body?.body_kind === 'children' ? ui.body.value : [])) {{
        const c = renderDynamicNode(ch, nodeMap, itemCtx);
        if (c) div.appendChild(c);
      }}
      if ((ui.events || []).some(ev => ev.event === 'context')) {{
        div.addEventListener('contextmenu', e => {{
          e.preventDefault();
          e.stopPropagation();
          runNodeEvent(ui, 'context', itemCtx);
        }});
      }}
      return div;
    }}

    let lastRenderW = window.innerWidth;
    let lastRenderH = window.innerHeight;
    let pendingResizeRender = false;
    function isFormControlFocused() {{
      return ['INPUT', 'TEXTAREA', 'SELECT'].includes(document.activeElement?.tagName);
    }}
    function handleViewportResize() {{
      if (isFormControlFocused()) {{
        pendingResizeRender = true;
        return;
      }}
      pendingResizeRender = false;
      renderStage();
    }}
    function handleFocusOutAfterResize() {{
      if (!pendingResizeRender) return;
      setTimeout(() => {{
        if (!pendingResizeRender || isFormControlFocused()) return;
        pendingResizeRender = false;
        if (window.innerWidth !== lastRenderW || window.innerHeight !== lastRenderH) {{
          renderStage();
        }}
      }}, 250);
    }}

    function renderStage() {{
      if (typeof recomputeComputedSignals === 'function') recomputeComputedSignals();
      if (window.__aionTicking && isFormControlFocused()) {{
        if (typeof updateSignalsUI === 'function') updateSignalsUI();
        else if (typeof refreshTexts === 'function') refreshTexts();
        return;
      }}
      lastRenderW = window.innerWidth;
      lastRenderH = window.innerHeight;
      pendingResizeRender = false;
      const stage = document.getElementById('stage');
      const vw = Math.max(320, window.innerWidth);
      const vh = Math.max(480, window.innerHeight);
      const isDesktop = vw >= 900;
      const layout = isDesktop ? bundle.layouts.desktop : bundle.layouts.mobile;
      const vp = layout.viewport;
      const sx = vw / vp.width;
      const sy = vh / vp.height;
      const prevActive = document.activeElement;
      const focusSnapshot = (prevActive && prevActive.dataset && prevActive.dataset.aionId)
        ? {{
            id: prevActive.dataset.aionId,
            start: typeof prevActive.selectionStart === 'number' ? prevActive.selectionStart : null,
            end: typeof prevActive.selectionEnd === 'number' ? prevActive.selectionEnd : null
          }}
        : null;
      stage.style.width = vw + 'px';
      stage.style.height = vh + 'px';
      stage.innerHTML = '';

      const nodeMap = {{}};
      for (const n of bundle.program.nodes) nodeMap[n.id] = n.kind;
      const parentMap = {{}};
      for (const [id, b] of Object.entries(layout.boxes)) {{
        if (b.parent) parentMap[id] = b.parent;
      }}
      initRouters();

      const elMap = {{}};
      const scrollContainers = new Set();
      function findScrollAncestor(id) {{
        let cur = parentMap[id];
        while (cur) {{
          if (scrollContainers.has(cur) && elMap[cur]) return cur;
          cur = parentMap[cur];
        }}
        return null;
      }}

      for (const id of layout.paint_order) {{
        const box = layout.boxes[id];
        const ui = nodeMap[id];
        if (!box || !ui || ui.node_type !== 'ui') continue;
        if (!isNodeVisible(id, nodeMap, parentMap)) continue;

        let el;
        if (ui.widget === 'BTN') {{
          el = document.createElement('button');
          el.className = 'aion-node aion-btn';
          el.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
          const isDisabled = applyBtnStyle(el, ui);
          el.onclick = () => {{ if (!isDisabled) handleNodeClick(ui); }};
        }} else if (ui.widget === 'INP') {{
          const isMultiline = hasUiFlag(ui, 'multiline');
          const inpEl = document.createElement(isMultiline ? 'textarea' : 'input');
          const floatLabel = getUiArg(ui, 'label', null);
          const focusBorder = resolveColor(getUiArg(ui, 'focus_border', null), null);
          inpEl.className = floatLabel ? 'aion-inp' : 'aion-node aion-inp';
          if (!isMultiline) {{
            const inpType = String(getUiArg(ui, 'type', null) || 'text');
            inpEl.type = inpType;
            const minV = getUiArg(ui, 'min', null);
            const maxV = getUiArg(ui, 'max', null);
            const stepV = getUiArg(ui, 'step', null);
            if (minV !== undefined && minV !== null) inpEl.min = String(minV);
            if (maxV !== undefined && maxV !== null) inpEl.max = String(maxV);
            if (stepV !== undefined && stepV !== null) inpEl.step = String(stepV);
            if (inpType === 'range') {{
              inpEl.style.accentColor = focusBorder || '#2563EB';
              inpEl.style.padding = '0';
              inpEl.style.cursor = 'pointer';
            }}
          }}
          else {{ inpEl.style.padding = '8px 12px'; inpEl.style.resize = 'none'; }}
          const boundSig = getUiArg(ui, 'bind', 4);
          const bg = resolveColor(getUiArg(ui, 'bg', 3), '#FFFFFF');
          inpEl.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
          inpEl.style.background = bg;
          const inpColor = resolveColor(getUiArg(ui, 'color', null), null);
          if (inpColor) inpEl.style.color = inpColor;
          applyBorderStyle(inpEl, getUiArg(ui, 'border', null));
          applyShadowStyle(inpEl, getUiArg(ui, 'shadow', null));
          const phColor = resolveColor(getUiArg(ui, 'placeholder_color', null), null);
          if (phColor) inpEl.style.setProperty('--aion-ph', phColor);
          if (focusBorder) inpEl.style.setProperty('--aion-focus-border', focusBorder);
          if (floatLabel) inpEl.placeholder = ' ';
          else if (ui.body?.body_kind === 'text') inpEl.placeholder = ui.body.value.template;
          if (boundSig) {{
            inpEl.dataset.aionId = id;
            inpEl.value = signals[boundSig] ?? '';
            const debounceMs = Math.max(0, Number(getUiArg(ui, 'debounce_ms', null) ?? 0) || 0);
            let inpTimer = null;
            inpEl.addEventListener('input', e => {{
              const val = e.target.value;
              const applyInput = () => {{
                signals[boundSig] = coerceVal(boundSig, val);
                markComputedDirty(boundSig);
                markDirtyPersist(boundSig);
                savePersisted();
                updateSignalsUI();
              }};
              if (debounceMs > 0) {{
                if (inpTimer) clearTimeout(inpTimer);
                inpTimer = setTimeout(() => {{
                  inpTimer = null;
                  applyInput();
                }}, debounceMs);
              }} else {{
                applyInput();
              }}
            }});
          }}
          if (floatLabel) {{
            const wrap = document.createElement('div');
            wrap.className = 'aion-node aion-inp-wrap' + (isMultiline ? ' aion-multiline' : '');
            wrap.style.setProperty('--aion-inp-bg', bg);
            if (phColor) wrap.style.setProperty('--aion-ph', phColor);
            if (focusBorder) wrap.style.setProperty('--aion-focus-border', focusBorder);
            const lblEl = document.createElement('label');
            lblEl.className = 'aion-inp-lbl';
            lblEl.textContent = resolveText(String(floatLabel), null);
            wrap.appendChild(inpEl);
            wrap.appendChild(lblEl);
            el = wrap;
          }} else {{
            el = inpEl;
          }}
          if ((ui.events || []).some(ev => ev.event.startsWith('key:'))) {{
            el.addEventListener('keydown', async e => {{
              const combo = eventToKeyCombo(e);
              if (!combo) return;
              const matching = (ui.events || []).filter(ev => ev.event.startsWith('key:') && normalizeKeyComboJs(ev.event.slice(4)) === combo);
              if (matching.length) {{
                e.preventDefault();
                e.stopPropagation();
                for (const evName of new Set(matching.map(m => m.event))) {{
                  await runNodeEvent(ui, evName, null);
                }}
              }}
            }});
          }}
        }} else if (ui.widget === 'SEL' || ui.widget === 'SELECT') {{
          const boundSig = getUiArg(ui, 'bind', 4);
          const radius = getUiArg(ui, 'r', 2) ?? 6;
          const bg = resolveColor(getUiArg(ui, 'bg', 3), '#FFFFFF');
          const selColor = resolveColor(getUiArg(ui, 'color', null), '#0F172A');
          const isSearchable = getUiArg(ui, 'searchable', null) === true;
          const opts = extractSelectOptions(ui);
          const curVal = boundSig ? String(signals[boundSig] ?? '') : '';
          if (isSearchable) {{
            el = document.createElement('button');
            el.type = 'button';
            el.className = 'aion-node aion-sel';
            el.style.borderRadius = radius + 'px';
            el.style.background = bg;
            el.style.color = selColor;
            el.style.display = 'flex';
            el.style.alignItems = 'center';
            el.style.justifyContent = 'space-between';
            el.style.padding = '0 10px';
            el.style.cursor = 'pointer';
            el.style.border = '1px solid #CBD5E1';
            applyBorderStyle(el, getUiArg(ui, 'border', null));
            applyShadowStyle(el, getUiArg(ui, 'shadow', null));
            const placeholder = getUiArg(ui, 'placeholder', null) || (ui.body?.body_kind === 'text' ? (ui.body.value?.template || 'Buscar...') : 'Buscar...');
            const matched = opts.find(o => o.value === curVal);
            el.textContent = (matched ? resolveText(matched.label, null) : (curVal || placeholder)) + ' ▾';
            el.addEventListener('click', ev => {{
              ev.stopPropagation();
              document.querySelectorAll('.aion-search-pop').forEach(p => p.remove());
              const rect = el.getBoundingClientRect();
              const pop = document.createElement('div');
              pop.className = 'aion-search-pop';
              pop.style.cssText = 'position:fixed;z-index:99999;background:#FFFFFF;border:1px solid #CBD5E1;border-radius:10px;box-shadow:0 12px 32px rgba(15,23,42,.18);padding:8px;display:flex;flex-direction:column;gap:6px;';
              pop.style.left = Math.max(8, Math.min(rect.left, window.innerWidth - Math.max(rect.width, 240) - 8)) + 'px';
              pop.style.top = Math.min(rect.bottom + 4, window.innerHeight - 280) + 'px';
              pop.style.width = Math.max(rect.width, 240) + 'px';
              const searchInp = document.createElement('input');
              searchInp.type = 'text';
              searchInp.placeholder = placeholder;
              searchInp.style.cssText = 'width:100%;box-sizing:border-box;padding:8px 10px;border:1px solid #CBD5E1;border-radius:6px;font-size:13px;outline:none;color:#0F172A;background:#F8FAFC;';
              const listBox = document.createElement('div');
              listBox.style.cssText = 'max-height:220px;overflow-y:auto;display:flex;flex-direction:column;gap:2px;';
              const closePop = () => {{ pop.remove(); document.removeEventListener('click', onDocClick); }};
              const onDocClick = e2 => {{ if (!pop.contains(e2.target) && e2.target !== el) closePop(); }};
              const renderMatches = q => {{
                listBox.innerHTML = '';
                const needle = String(q || '').trim().toLowerCase();
                const allMatches = needle ? opts.filter(o => o.label.toLowerCase().includes(needle) || o.value.toLowerCase().includes(needle)) : opts;
                const cap = 100;
                for (const o of allMatches.slice(0, cap)) {{
                  const row = document.createElement('div');
                  row.textContent = resolveText(o.label, null);
                  row.style.cssText = 'padding:7px 10px;border-radius:6px;font-size:13px;cursor:pointer;color:#0F172A;' + (o.value === curVal ? 'background:#EFF6FF;font-weight:600;color:#1D4ED8;' : '');
                  row.addEventListener('click', async () => {{
                    closePop();
                    if (boundSig) {{
                      signals[boundSig] = coerceVal(boundSig, o.value);
                      markComputedDirty(boundSig);
                      markDirtyPersist(boundSig);
                      recomputeComputedSignals();
                      savePersisted();
                    }}
                    await runNodeEvent(ui, 'change', null);
                    await runNodeEvent(ui, 'tap', null);
                    renderStage();
                  }});
                  listBox.appendChild(row);
                }}
              }};
              searchInp.addEventListener('input', () => renderMatches(searchInp.value));
              pop.appendChild(searchInp);
              pop.appendChild(listBox);
              document.body.appendChild(pop);
              renderMatches('');
              setTimeout(() => {{ searchInp.focus(); document.addEventListener('click', onDocClick); }}, 0);
            }});
          }} else {{
            el = document.createElement('select');
            el.className = 'aion-node aion-sel';
            el.style.borderRadius = radius + 'px';
            el.style.background = bg;
            if (selColor) el.style.color = selColor;
            applyBorderStyle(el, getUiArg(ui, 'border', null));
            applyShadowStyle(el, getUiArg(ui, 'shadow', null));
            for (const o of opts) {{
              const optEl = document.createElement('option');
              optEl.value = o.value;
              optEl.textContent = resolveText(o.label, null);
              if (o.value === curVal) optEl.selected = true;
              el.appendChild(optEl);
            }}
            el.addEventListener('change', async e => {{
              if (boundSig) {{
                signals[boundSig] = coerceVal(boundSig, e.target.value);
                markComputedDirty(boundSig);
                markDirtyPersist(boundSig);
                recomputeComputedSignals();
                savePersisted();
              }}
              await runNodeEvent(ui, 'change', null);
              await runNodeEvent(ui, 'tap', null);
              renderStage();
            }});
          }}
        }} else if (ui.widget === 'SW' || ui.widget === 'SWITCH') {{
          const boundSig = getUiArg(ui, 'bind', 4);
          const offBg = resolveColor(getUiArg(ui, 'off', 2), '#CBD5E1');
          const onBg = resolveColor(getUiArg(ui, 'on', 3), '#2563EB');
          const isOn = boundSig ? truthy(sigVal(boundSig)) : false;
          el = document.createElement('button');
          el.className = 'aion-node';
          el.setAttribute('role', 'switch');
          el.setAttribute('aria-checked', String(isOn));
          el.style.border = '0';
          el.style.cursor = 'pointer';
          el.style.padding = '3px';
          el.style.borderRadius = '999px';
          el.style.background = isOn ? onBg : offBg;
          el.style.justifyContent = isOn ? 'flex-end' : 'flex-start';
          const knob = document.createElement('span');
          const ks = Math.max(12, box.height - 6);
          knob.style.width = ks + 'px';
          knob.style.height = ks + 'px';
          knob.style.borderRadius = '50%';
          knob.style.background = '#FFFFFF';
          knob.style.boxShadow = '0 1px 3px rgba(0,0,0,.25)';
          el.appendChild(knob);
          el.onclick = async () => {{
            if (boundSig) {{
              const nextB = !truthy(sigVal(boundSig));
              if (typeof wasmApp !== 'undefined' && wasmApp) setSignalSafe(boundSig, nextB);
              else {{
                signals[boundSig] = nextB;
                if (typeof markComputedDirty === 'function') markComputedDirty(boundSig);
                if (typeof markDirtyPersist === 'function') markDirtyPersist(boundSig);
              }}
              savePersisted();
            }}
            await runNodeEvent(ui, 'change', null);
            await runNodeEvent(ui, 'tap', null);
            renderStage();
          }};
        }} else if (ui.widget === 'IMG') {{
          el = document.createElement('img');
          el.className = 'aion-node';
          el.style.pointerEvents = 'none';
          el.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 0) + 'px';
          el.style.objectFit = getUiArg(ui, 'fit', 3) === 'contain' ? 'contain' : 'cover';
          el.style.background = '#E2E8F0';
          if (ui.body?.body_kind === 'text') {{
            el.src = (typeof wasmApp !== 'undefined' && wasmApp) ? resolveText(ui.body.value.template, currentSignals(), null) : resolveText(ui.body.value.template, null);
          }}
        }} else if (ui.widget === 'ICON') {{
          const size = getUiArg(ui, 'size', 0) ?? 24;
          const color = resolveColor(getUiArg(ui, 'color', 1), '#0F172A');
          const name = ui.body?.body_kind === 'text'
            ? ((typeof wasmApp !== 'undefined' && wasmApp) ? resolveText(ui.body.value.template, currentSignals(), null) : resolveText(ui.body.value.template, null)).trim()
            : '';
          const d = (bundle.icons && bundle.icons[name]) || '';
          el = document.createElement('div');
          el.className = 'aion-node';
          el.style.pointerEvents = 'none';
          el.style.justifyContent = 'center';
          el.style.alignItems = 'center';
          const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
          svg.setAttribute('viewBox', '0 0 24 24');
          svg.setAttribute('width', String(size));
          svg.setAttribute('height', String(size));
          svg.setAttribute('fill', 'none');
          svg.setAttribute('stroke', color);
          svg.setAttribute('stroke-width', '2');
          svg.setAttribute('stroke-linecap', 'round');
          svg.setAttribute('stroke-linejoin', 'round');
          if (d) {{
            const p = document.createElementNS('http://www.w3.org/2000/svg', 'path');
            p.setAttribute('d', d);
            svg.appendChild(p);
          }}
          el.appendChild(svg);
        }} else if (ui.widget === 'CANVAS') {{
          const bgHex = getUiArg(ui, 'bg', 2) ?? '#0F172A';
          const cmdSig = getUiArg(ui, 'bind', 3);
          const cmds = Array.isArray(sigVal(cmdSig)) ? sigVal(cmdSig) : [];
          el = document.createElement('canvas');
          el.className = 'aion-node';
          el.setAttribute('data-aion-id', id);
          const hasEvents = (ui.events || []).length > 0;
          el.style.pointerEvents = hasEvents ? 'auto' : 'none';
          el.style.cursor = hasEvents ? 'crosshair' : 'default';
          el.style.touchAction = 'none';
          const dpr = window.devicePixelRatio || 1;
          el.width = Math.max(1, Math.round(box.width * dpr));
          el.height = Math.max(1, Math.round(box.height * dpr));
          const ctx = el.getContext('2d');
          if (ctx) {{
            ctx.scale(dpr, dpr);
            ctx.fillStyle = bgHex;
            ctx.fillRect(0, 0, box.width, box.height);
            for (const c of cmds) {{
              if (!c || typeof c !== 'object') continue;
              const op = c.op;
              ctx.save();
              ctx.lineCap = 'round';
              ctx.lineJoin = 'round';
              if (op === 'rect') {{
                const r = Number(c.r) || 0;
                ctx.beginPath();
                if (r > 0 && ctx.roundRect) ctx.roundRect(Number(c.x)||0, Number(c.y)||0, Number(c.w)||0, Number(c.h)||0, r);
                else ctx.rect(Number(c.x)||0, Number(c.y)||0, Number(c.w)||0, Number(c.h)||0);
                if (c.fill) {{ ctx.fillStyle = c.fill; ctx.fill(); }}
                if (c.stroke) {{ ctx.strokeStyle = c.stroke; ctx.lineWidth = Number(c.sw)||2; ctx.stroke(); }}
              }} else if (op === 'circle') {{
                ctx.beginPath();
                ctx.arc(Number(c.cx)||0, Number(c.cy)||0, Math.max(0, Number(c.r)||0), 0, Math.PI * 2);
                if (c.fill) {{ ctx.fillStyle = c.fill; ctx.fill(); }}
                if (c.stroke) {{ ctx.strokeStyle = c.stroke; ctx.lineWidth = Number(c.sw)||2; ctx.stroke(); }}
              }} else if (op === 'arc') {{
                const st = ((Number(c.start)||0) * Math.PI) / 180;
                const sw = ((Number(c.sweep)||90) * Math.PI) / 180;
                ctx.beginPath();
                ctx.arc(Number(c.cx)||0, Number(c.cy)||0, Math.max(0, Number(c.r)||0), st, st + sw, sw < 0);
                ctx.strokeStyle = c.stroke || '#2563EB';
                ctx.lineWidth = Number(c.sw)||2;
                ctx.stroke();
              }} else if (op === 'line') {{
                ctx.beginPath();
                ctx.moveTo(Number(c.x1)||0, Number(c.y1)||0);
                ctx.lineTo(Number(c.x2)||0, Number(c.y2)||0);
                ctx.strokeStyle = c.stroke || '#FFFFFF';
                ctx.lineWidth = Number(c.sw)||2;
                ctx.stroke();
              }} else if (op === 'path' && c.d) {{
                const p2d = new Path2D(String(c.d));
                if (c.fill) {{ ctx.fillStyle = c.fill; ctx.fill(p2d); }}
                if (c.stroke) {{ ctx.strokeStyle = c.stroke; ctx.lineWidth = Number(c.sw)||2; ctx.stroke(p2d); }}
              }} else if (op === 'text') {{
                ctx.font = (Number(c.size)||14) + 'px -apple-system, BlinkMacSystemFont, sans-serif';
                ctx.fillStyle = c.color || '#FFFFFF';
                ctx.fillText(String(c.text ?? ''), Number(c.x)||0, Number(c.y)||0);
              }} else if (op === 'pixel') {{
                const sz = Math.max(1, Number(c.size)||1);
                ctx.fillStyle = c.color || '#FFFFFF';
                ctx.fillRect(Number(c.x)||0, Number(c.y)||0, sz, sz);
              }} else if (op === 'pixels' && Array.isArray(c.pts)) {{
                const sz = Math.max(1, Number(c.size)||1);
                for (const pt of c.pts) {{
                  if (Array.isArray(pt)) {{
                    ctx.fillStyle = pt[2] || c.color || '#FFFFFF';
                    ctx.fillRect(Number(pt[0])||0, Number(pt[1])||0, sz, sz);
                  }} else if (pt && typeof pt === 'object') {{
                    ctx.fillStyle = pt.color || c.color || '#FFFFFF';
                    ctx.fillRect(Number(pt.x)||0, Number(pt.y)||0, sz, sz);
                  }}
                }}
              }}
              ctx.restore();
            }}
          }}
          if (hasEvents) {{
            const firePt = async (evName, ev) => {{
              const rect = el.getBoundingClientRect();
              const pt = {{ x: Math.round(ev.clientX - rect.left), y: Math.round(ev.clientY - rect.top) }};
              await runNodeEvent(ui, evName, {{ item: pt, index: 0 }});
              renderStage();
            }};
            el.onpointerdown = (ev) => {{ el._aionDown = true; firePt('tap', ev); }};
            el.onpointermove = (ev) => {{
              if (el._aionDown) firePt('drag', ev);
              else if ((ui.events || []).some(e => e.event === 'hover')) firePt('hover', ev);
            }};
            el.onpointerup = () => {{ el._aionDown = false; }};
            el.onpointerleave = () => {{ el._aionDown = false; }};
          }}
        }} else if (ui.widget === 'PROG') {{
          el = document.createElement('div');
          el.className = 'aion-node';
          el.style.pointerEvents = 'none';
          el.style.overflow = 'hidden';
          el.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
          el.style.background = getUiArg(ui, 'track', 3) ?? '#E2E8F0';
          const fill = document.createElement('div');
          fill.style.height = '100%';
          fill.style.width = clampPct(sigVal(getUiArg(ui, 'bind', 5))) + '%';
          fill.style.background = getUiArg(ui, 'fill', 4) ?? '#2563EB';
          fill.style.transition = 'width .4s linear';
          el.appendChild(fill);
        }} else if (ui.widget === 'RING') {{
          el = document.createElement('div');
          el.className = 'aion-node';
          el.style.pointerEvents = 'none';
          el.style.borderRadius = '50%';
          const thick = getUiArg(ui, 'thickness', 1) ?? 10;
          const track = getUiArg(ui, 'track', 2) ?? '#E2E8F0';
          const fillC = getUiArg(ui, 'fill', 3) ?? '#2563EB';
          const pct = clampPct(sigVal(getUiArg(ui, 'bind', 4)));
          el.style.background = 'conic-gradient(' + fillC + ' ' + (pct * 3.6) + 'deg, ' + track + ' 0)';
          const mask = 'radial-gradient(farthest-side, transparent calc(100% - ' + thick + 'px), #000 calc(100% - ' + thick + 'px))';
          el.style.webkitMask = mask;
          el.style.mask = mask;
        }} else if (/\.(LineChart|AreaChart|BarChart|HorizontalBarChart|PieChart|DonutChart|GaugeChart|ScatterChart|RadarChart|SparklineChart)$/.test(ui.widget)) {{
          const chartType = ui.widget.split('.').pop();
          const dataArg = getUiArg(ui, 'data', 2);
          const rawData = typeof dataArg === 'string' && (dataArg.startsWith('#S') || dataArg.startsWith('#C')) ? sigVal(dataArg) : dataArg;
          const items = Array.isArray(rawData) ? rawData : [];
          const bgHex = resolveColor(getUiArg(ui, 'bg', null), '#FFFFFF');
          const accent = resolveColor(getUiArg(ui, 'color', null), '#2563EB');
          const title = getUiArg(ui, 'title', null);
          const showTitle = getUiArg(ui, 'show_title', null) !== false && !!title;
          const showGrid = getUiArg(ui, 'show_grid', null) !== false;
          const showAxes = getUiArg(ui, 'show_axes', null) !== false;
          const showLabels = getUiArg(ui, 'show_labels', null) !== false;
          const showValues = getUiArg(ui, 'show_values', null) !== false;
          const showLegend = getUiArg(ui, 'show_legend', null) === true;
          const labelColor = resolveColor(getUiArg(ui, 'label_color', null), '#64748B');
          const labelSize = Number(getUiArg(ui, 'label_size', null) ?? 10);
          const palette = ['#2563EB', '#10B981', '#F59E0B', '#EF4444', '#8B5CF6', '#06B6D4', '#EC4899'];
          el = document.createElement('div');
          el.className = 'aion-node';
          el.style.borderRadius = '12px';
          el.style.background = bgHex;
          el.style.overflow = 'hidden';
          const cw = Math.max(80, Math.round((box.width * sx) || 320));
          const ch = Math.max(32, Math.round(box.height || 210));
          const cvs = document.createElement('canvas');
          cvs.style.position = 'absolute';
          cvs.style.left = '0';
          cvs.style.top = '0';
          cvs.style.width = cw + 'px';
          cvs.style.height = ch + 'px';
          const dpr = Math.min(window.devicePixelRatio || 1, 2);
          cvs.width = Math.round(cw * dpr);
          cvs.height = Math.round(ch * dpr);
          el.appendChild(cvs);
          const addTxt = (text, x, y, opts = {{}}) => {{
            const s = document.createElement('span');
            s.className = 'aion-txt';
            s.textContent = String(text);
            s.style.position = 'absolute';
            s.style.left = Math.round(x) + 'px';
            s.style.top = Math.round(y) + 'px';
            s.style.fontSize = (opts.size ?? labelSize) + 'px';
            s.style.fontWeight = String(opts.weight ?? 400);
            s.style.color = opts.color ?? labelColor;
            s.style.whiteSpace = 'nowrap';
            s.style.pointerEvents = 'none';
            s.style.lineHeight = '1';
            if (opts.align === 'center') s.style.transform = 'translate(-50%, -50%)';
            else if (opts.align === 'right') s.style.transform = 'translate(-100%, -50%)';
            else if (opts.vcenter) s.style.transform = 'translateY(-50%)';
            el.appendChild(s);
          }};
          const ctx = cvs.getContext('2d');
          if (ctx) {{
            ctx.scale(dpr, dpr);
            ctx.fillStyle = bgHex;
            ctx.fillRect(0, 0, cw, ch);
            const padT = showTitle ? 32 : 16;
            const padB = showLabels ? 28 : 14;
            let padL = showAxes ? 42 : 14;
            const padR = 16;
            if (showTitle) {{
              addTxt(title, 14, 10, {{ size: 13, weight: 600, color: '#0F172A' }});
            }}
            const fmtChartTick = (v) => {{
              const av = Math.abs(v);
              if (av >= 1000000) return (v / 1000000).toFixed(av >= 10000000 ? 0 : 1).replace(/\.0$/, '') + 'M';
              if (av >= 10000) return (v / 1000).toFixed(av >= 100000 ? 0 : 1).replace(/\.0$/, '') + 'k';
              if (av >= 1000) return Math.round(v).toLocaleString('es-MX');
              return String(Math.round(v));
            }};
            const fmtChartVal = (v, compact) => {{
              const av = Math.abs(v);
              if (compact && av >= 1000) return fmtChartTick(v);
              return Number.isInteger(v) ? v.toLocaleString('es-MX') : v.toLocaleString('es-MX', {{ maximumFractionDigits: 2 }});
            }};
            if ((chartType === 'LineChart' || chartType === 'AreaChart') && items.length > 0) {{
              const ys = items.map(it => Number(it.y ?? it.value ?? 0));
              const maxY = Math.max(1, ...ys) * 1.1;
              const minY = Math.min(0, ...ys);
              if (showAxes) {{
                const maxLblLen = Math.max(fmtChartTick(maxY).length, fmtChartTick(minY).length);
                padL = Math.max(38, Math.min(72, Math.round(maxLblLen * labelSize * 0.68 + 14)));
              }}
              const pw = Math.max(20, cw - padL - padR), ph = Math.max(20, ch - padT - padB);
              const curved = getUiArg(ui, 'curved', null) !== false;
              const fillArea = chartType === 'AreaChart' ? true : (getUiArg(ui, 'fill', null) !== false);
              const showDots = getUiArg(ui, 'show_dots', null) !== false;
              const dotInset = showDots ? 8 : 0;
              const plotW = Math.max(10, pw - dotInset * 2);
              let lastTickTxt = null;
              for (let g = 0; g <= 4; g++) {{
                const gy = padT + (ph * g) / 4;
                if (showGrid) {{
                  ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1;
                  ctx.beginPath(); ctx.moveTo(padL, gy); ctx.lineTo(padL + pw, gy); ctx.stroke();
                }}
                if (showAxes) {{
                  const tLbl = fmtChartTick(maxY - ((maxY - minY) * g) / 4);
                  if (tLbl !== lastTickTxt) {{
                    addTxt(tLbl, padL - 8, gy, {{ align: 'right' }});
                    lastTickTxt = tLbl;
                  }}
                }}
              }}
              const pts = items.map((it, i) => ({{
                x: padL + dotInset + (items.length === 1 ? plotW / 2 : (plotW * i) / (items.length - 1)),
                y: padT + ph - ((Number(it.y ?? it.value ?? 0) - minY) / Math.max(0.001, maxY - minY)) * ph,
                label: String(it.label ?? i)
              }}));
              const trace = () => {{
                ctx.beginPath(); ctx.moveTo(pts[0].x, pts[0].y);
                for (let i = 1; i < pts.length; i++) {{
                  if (curved) {{
                    const mx = (pts[i - 1].x + pts[i].x) / 2;
                    ctx.bezierCurveTo(mx, pts[i - 1].y, mx, pts[i].y, pts[i].x, pts[i].y);
                  }} else ctx.lineTo(pts[i].x, pts[i].y);
                }}
              }};
              if (fillArea && pts.length > 1) {{
                trace(); ctx.lineTo(pts[pts.length - 1].x, padT + ph); ctx.lineTo(pts[0].x, padT + ph); ctx.closePath();
                const grad = ctx.createLinearGradient(0, padT, 0, padT + ph);
                grad.addColorStop(0, accent + (chartType === 'AreaChart' ? '66' : '44')); grad.addColorStop(1, accent + '05');
                ctx.fillStyle = grad; ctx.fill();
              }}
              trace(); ctx.strokeStyle = accent; ctx.lineWidth = 2.5; ctx.stroke();
              pts.forEach(p => {{
                if (showDots) {{
                  ctx.beginPath(); ctx.arc(p.x, p.y, 4, 0, Math.PI * 2);
                  ctx.fillStyle = '#FFFFFF'; ctx.fill();
                  ctx.strokeStyle = accent; ctx.lineWidth = 2; ctx.stroke();
                }}
                if (showLabels) {{
                  addTxt(p.label, p.x, padT + ph + 13, {{ align: 'center' }});
                }}
              }});
            }} else if (chartType === 'SparklineChart' && items.length > 0) {{
              const ys = items.map(it => typeof it === 'number' ? it : Number(it.y ?? it.value ?? 0));
              const maxY = Math.max(...ys), minY = Math.min(...ys);
              const span = Math.max(0.001, maxY - minY);
              const sp = 6, spw = Math.max(10, cw - sp * 2), sph = Math.max(10, ch - sp * 2);
              const curved = getUiArg(ui, 'curved', null) !== false;
              const fillArea = getUiArg(ui, 'fill', null) !== false;
              const pts = ys.map((v, i) => ({{
                x: sp + (ys.length === 1 ? spw / 2 : (spw * i) / (ys.length - 1)),
                y: sp + sph - ((v - minY) / span) * sph
              }}));
              const trace = () => {{
                ctx.beginPath(); ctx.moveTo(pts[0].x, pts[0].y);
                for (let i = 1; i < pts.length; i++) {{
                  if (curved) {{
                    const mx = (pts[i - 1].x + pts[i].x) / 2;
                    ctx.bezierCurveTo(mx, pts[i - 1].y, mx, pts[i].y, pts[i].x, pts[i].y);
                  }} else ctx.lineTo(pts[i].x, pts[i].y);
                }}
              }};
              if (fillArea && pts.length > 1) {{
                trace(); ctx.lineTo(pts[pts.length - 1].x, sp + sph); ctx.lineTo(pts[0].x, sp + sph); ctx.closePath();
                const grad = ctx.createLinearGradient(0, sp, 0, sp + sph);
                grad.addColorStop(0, accent + '44'); grad.addColorStop(1, accent + '00');
                ctx.fillStyle = grad; ctx.fill();
              }}
              trace(); ctx.strokeStyle = accent; ctx.lineWidth = 2; ctx.stroke();
            }} else if (chartType === 'BarChart' && items.length > 0) {{
              const vals = items.map(it => Number(it.value ?? it.y ?? 0));
              const maxRaw = Math.max(0, ...vals);
              const maxV = maxRaw > 0 ? maxRaw * 1.15 : 1;
              if (showAxes) {{
                const maxLblLen = fmtChartTick(maxV).length;
                padL = Math.max(38, Math.min(72, Math.round(maxLblLen * labelSize * 0.68 + 14)));
              }}
              const pw = Math.max(20, cw - padL - padR), ph = Math.max(20, ch - padT - padB);
              const barR = Number(getUiArg(ui, 'radius', null) ?? 6);
              if (maxRaw <= 0) {{
                for (let g = 0; g <= 4; g++) {{
                  const gy = padT + (ph * g) / 4;
                  if (showGrid) {{
                    ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1;
                    ctx.beginPath(); ctx.moveTo(padL, gy); ctx.lineTo(padL + pw, gy); ctx.stroke();
                  }}
                }}
                if (showAxes) {{
                  addTxt('1', padL - 8, padT, {{ align: 'right' }});
                  addTxt('0', padL - 8, padT + ph, {{ align: 'right' }});
                }}
              }} else {{
                let lastTickTxt = null;
                for (let g = 0; g <= 4; g++) {{
                  const gy = padT + (ph * g) / 4;
                  if (showGrid) {{
                    ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1;
                    ctx.beginPath(); ctx.moveTo(padL, gy); ctx.lineTo(padL + pw, gy); ctx.stroke();
                  }}
                  if (showAxes) {{
                    const tLbl = fmtChartTick(maxV - (maxV * g) / 4);
                    if (tLbl !== lastTickTxt) {{
                      addTxt(tLbl, padL - 8, gy, {{ align: 'right' }});
                      lastTickTxt = tLbl;
                    }}
                  }}
                }}
              }}
              const slot = pw / items.length;
              const bw = Math.min(Number(getUiArg(ui, 'bar_width', null) ?? slot * 0.56), slot * 0.8);
              const maxXLen = items.reduce((m, it, i) => Math.max(m, String(it.label ?? i).length), 0);
              const estLblW = maxXLen * labelSize * 0.62 + 6;
              const lblStep = items.length > 1 && estLblW > slot ? Math.ceil(estLblW / Math.max(10, slot)) : 1;
              const compactVals = slot < 56;
              items.forEach((it, i) => {{
                const v = Number(it.value ?? it.y ?? 0);
                const bh = maxRaw > 0 ? Math.max(2, (v / maxV) * ph) : 2;
                const bx = padL + slot * i + (slot - bw) / 2;
                const by = padT + ph - bh;
                ctx.fillStyle = resolveColor(it.color, palette[i % palette.length]);
                ctx.beginPath(); ctx.roundRect(bx, by, bw, bh, [barR, barR, 0, 0]); ctx.fill();
                if (showLabels && (i % lblStep === 0 || (i === items.length - 1 && (items.length - 1) % lblStep >= Math.ceil(lblStep * 0.7)))) {{
                  addTxt(String(it.label ?? i), bx + bw / 2, padT + ph + 13, {{ align: 'center' }});
                }}
                if (showValues && (maxRaw > 0 || !compactVals)) {{
                  addTxt(fmtChartVal(v, compactVals), bx + bw / 2, by - 9, {{ align: 'center', weight: 600, color: '#0F172A' }});
                }}
              }});
            }} else if (chartType === 'HorizontalBarChart' && items.length > 0) {{
              const vals = items.map(it => Number(it.value ?? it.y ?? 0));
              const maxV = Math.max(1, ...vals) * 1.15;
              const barR = Number(getUiArg(ui, 'radius', null) ?? 6);
              const hPadL = showLabels ? 72 : 14, hPadR = showValues ? 40 : 16;
              const hpw = Math.max(20, cw - hPadL - hPadR), ph = Math.max(20, ch - padT - 14);
              if (showGrid) {{
                ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1;
                for (let g = 0; g <= 4; g++) {{
                  const gx = hPadL + (hpw * g) / 4;
                  ctx.beginPath(); ctx.moveTo(gx, padT); ctx.lineTo(gx, padT + ph); ctx.stroke();
                }}
              }}
              const slot = ph / items.length;
              const bh = Math.min(Number(getUiArg(ui, 'bar_height', null) ?? slot * 0.58), slot * 0.82);
              items.forEach((it, i) => {{
                const v = Number(it.value ?? it.y ?? 0);
                const bw = Math.max(2, (v / maxV) * hpw);
                const by = padT + slot * i + (slot - bh) / 2;
                ctx.fillStyle = resolveColor(it.color, palette[i % palette.length]);
                ctx.beginPath(); ctx.roundRect(hPadL, by, bw, bh, [0, barR, barR, 0]); ctx.fill();
                if (showLabels) {{
                  addTxt(String(it.label ?? i), hPadL - 8, by + bh / 2, {{ align: 'right' }});
                }}
                if (showValues) {{
                  addTxt(String(v), hPadL + bw + 6, by + bh / 2, {{ vcenter: true, weight: 600, color: '#0F172A' }});
                }}
              }});
            }} else if ((chartType === 'PieChart' || chartType === 'DonutChart') && items.length > 0) {{
              const pw = Math.max(20, cw - 32), ph = Math.max(20, ch - padT - 16);
              const total = Math.max(0.001, items.reduce((s, it) => s + Math.max(0, Number(it.value ?? 0)), 0));
              const donut = chartType === 'DonutChart' || getUiArg(ui, 'donut', null) === true;
              const cx = showLegend ? cw * 0.36 : cw / 2, cy = padT + ph / 2 + 2;
              const r = Math.max(24, Math.min(showLegend ? cw * 0.3 : pw, ph) * 0.44);
              let ang = -Math.PI / 2;
              items.forEach((it, i) => {{
                const v = Math.max(0, Number(it.value ?? 0));
                const slice = (v / total) * Math.PI * 2;
                ctx.beginPath(); ctx.moveTo(cx, cy); ctx.arc(cx, cy, r, ang, ang + slice); ctx.closePath();
                ctx.fillStyle = resolveColor(it.color, palette[i % palette.length]); ctx.fill();
                if (showLabels && slice > 0.25) {{
                  const mid = ang + slice / 2;
                  const lr = donut ? r * 0.74 : r * 0.62;
                  addTxt(Math.round((v / total) * 100) + '%', cx + Math.cos(mid) * lr, cy + Math.sin(mid) * lr, {{ align: 'center', size: 11, weight: 600, color: '#FFFFFF' }});
                }}
                ang += slice;
              }});
              if (donut) {{
                ctx.beginPath(); ctx.arc(cx, cy, r * 0.52, 0, Math.PI * 2);
                ctx.fillStyle = bgHex; ctx.fill();
                const centerText = getUiArg(ui, 'center_text', null);
                if (showValues && (centerText || chartType === 'DonutChart')) {{
                  addTxt(String(centerText ?? Math.round(total)), cx, cy, {{ align: 'center', size: 14, weight: 700, color: '#0F172A' }});
                }}
              }}
              if (showLegend) {{
                const lx = cw * 0.68, lyStart = padT + 14;
                items.forEach((it, i) => {{
                  const ly = lyStart + i * 20;
                  ctx.fillStyle = resolveColor(it.color, palette[i % palette.length]);
                  ctx.fillRect(lx, ly - 5, 10, 10);
                  addTxt(String(it.label ?? i), lx + 15, ly, {{ vcenter: true, size: 11, color: '#334155' }});
                }});
              }}
            }} else if (chartType === 'GaugeChart') {{
              const pw = Math.max(20, cw - 32), ph = Math.max(20, ch - padT - padB);
              const rawVal = getUiArg(ui, 'value', 2);
              const valNum = Number(typeof rawVal === 'string' && (rawVal.startsWith('#S') || rawVal.startsWith('#C')) ? sigVal(rawVal) : (rawVal ?? 0));
              const maxV = Math.max(0.001, Number(getUiArg(ui, 'max', null) ?? 100));
              const pct = Math.max(0, Math.min(1, valNum / maxV));
              const trackCol = resolveColor(getUiArg(ui, 'track', null), '#E2E8F0');
              const unit = String(getUiArg(ui, 'unit', null) ?? '%');
              const cx = cw / 2, cy = padT + ph * 0.82;
              const r = Math.max(28, Math.min(pw * 0.45, ph * 0.72));
              const lw = Math.max(10, r * 0.2);
              ctx.lineCap = 'round';
              ctx.beginPath(); ctx.arc(cx, cy, r, Math.PI, Math.PI * 2);
              ctx.strokeStyle = trackCol; ctx.lineWidth = lw; ctx.stroke();
              if (pct > 0) {{
                ctx.beginPath(); ctx.arc(cx, cy, r, Math.PI, Math.PI + Math.PI * pct);
                ctx.strokeStyle = accent; ctx.lineWidth = lw; ctx.stroke();
              }}
              if (showValues) {{
                addTxt(Math.round(valNum) + unit, cx, cy - 16, {{ align: 'center', size: 22, weight: 700, color: '#0F172A' }});
              }}
              if (showLabels) {{
                addTxt('0', cx - r, cy + 14, {{ align: 'center' }});
                addTxt(String(Math.round(maxV)), cx + r, cy + 14, {{ align: 'center' }});
              }}
            }} else if (chartType === 'ScatterChart' && items.length > 0) {{
              const xs = items.map(it => Number(it.x ?? 0)), ys = items.map(it => Number(it.y ?? 0));
              const maxX = Math.max(1, ...xs) * 1.1, maxY = Math.max(1, ...ys) * 1.1;
              if (showAxes) {{
                padL = Math.max(40, Math.min(82, Math.round(String(Math.round(maxY)).length * labelSize * 0.68 + 14)));
              }}
              const pw = Math.max(20, cw - padL - padR), ph = Math.max(20, ch - padT - padB);
              const dr = Number(getUiArg(ui, 'dot_radius', null) ?? 6);
              for (let g = 0; g <= 4; g++) {{
                const gy = padT + (ph * g) / 4;
                if (showGrid) {{
                  ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1;
                  ctx.beginPath(); ctx.moveTo(padL, gy); ctx.lineTo(padL + pw, gy); ctx.stroke();
                }}
                if (showAxes) {{
                  addTxt(Math.round(maxY - (maxY * g) / 4), padL - 6, gy, {{ align: 'right' }});
                }}
              }}
              items.forEach((it, i) => {{
                const px = padL + (Number(it.x ?? 0) / maxX) * pw;
                const py = padT + ph - (Number(it.y ?? 0) / maxY) * ph;
                const pr = Number(it.r ?? it.size ?? dr);
                ctx.beginPath(); ctx.arc(px, py, pr, 0, Math.PI * 2);
                ctx.fillStyle = resolveColor(it.color, accent); ctx.fill();
                if (showLabels && it.label) {{
                  addTxt(String(it.label), px, py - pr - 7, {{ align: 'center' }});
                }}
              }});
            }} else if (chartType === 'RadarChart' && items.length >= 3) {{
              const pw = Math.max(20, cw - 32), ph = Math.max(20, ch - padT - 16);
              const cx = cw / 2, cy = padT + ph / 2 + 2;
              const r = Math.max(24, Math.min(pw, ph) * 0.40);
              const ticks = Math.max(2, Number(getUiArg(ui, 'ticks', null) ?? 4));
              const maxV = Math.max(1, ...items.map(it => Number(it.value ?? 0)));
              const n = items.length;
              for (let t = 1; t <= ticks; t++) {{
                ctx.beginPath();
                for (let i = 0; i < n; i++) {{
                  const a = -Math.PI / 2 + (Math.PI * 2 * i) / n;
                  const rr = (r * t) / ticks;
                  const x = cx + Math.cos(a) * rr, y = cy + Math.sin(a) * rr;
                  if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
                }}
                ctx.closePath(); ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1; ctx.stroke();
              }}
              ctx.beginPath();
              items.forEach((it, i) => {{
                const a = -Math.PI / 2 + (Math.PI * 2 * i) / n;
                const rr = (Number(it.value ?? 0) / maxV) * r;
                const x = cx + Math.cos(a) * rr, y = cy + Math.sin(a) * rr;
                if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
              }});
              ctx.closePath(); ctx.fillStyle = accent + '33'; ctx.fill();
              ctx.strokeStyle = accent; ctx.lineWidth = 2; ctx.stroke();
              if (showLabels) {{
                items.forEach((it, i) => {{
                  const a = -Math.PI / 2 + (Math.PI * 2 * i) / n;
                  addTxt(String(it.label ?? i), cx + Math.cos(a) * (r + 14), cy + Math.sin(a) * (r + 14), {{ align: 'center' }});
                }});
              }}
            }}
          }}
        }} else if (ui.widget === 'TXT') {{
          el = document.createElement('span');
          el.className = 'aion-node aion-txt';
          el.style.fontSize = (getUiArg(ui, 'size', 0) ?? 16) + 'px';
          el.style.fontWeight = String(getUiArg(ui, 'weight', 1) ?? 400);
          el.style.color = resolveColor(getUiArg(ui, 'color', 2), '#0F172A');
          applyTxtStyle(el, ui);
          if (ui.body?.body_kind === 'text') {{
            el.dataset.template = ui.body.value.template;
            el.textContent = resolveText(ui.body.value.template, null);
          }}
        }} else {{
          el = document.createElement('div');
          el.className = 'aion-node';
          const isScrollFlex = ui.widget === 'FLEX' && hasUiFlag(ui, 'scroll');
          const isStaticScrollList = ui.widget === 'LIST' && !hasUiFlag(ui, 'noscroll') && !getDynamicListSig(ui);
          el.style.pointerEvents = (ui.widget === 'LIST' || ui.widget === 'MODAL' || isScrollFlex) ? 'auto' : 'none';
          if (ui.widget === 'NAV') {{
            el.setAttribute('role', 'navigation');
          }}
          if (ui.widget === 'MODAL') {{
            el.setAttribute('role', 'dialog');
            el.setAttribute('aria-modal', 'true');
            el.tabIndex = -1;
            el.addEventListener('keydown', (e) => {{
              if (e.key !== 'Tab') return;
              const focusables = el.querySelectorAll('button, input, select, textarea, [tabindex]:not([tabindex="-1"])');
              if (!focusables.length) return;
              const first = focusables[0];
              const last = focusables[focusables.length - 1];
              if (e.shiftKey && document.activeElement === first) {{
                e.preventDefault();
                last.focus();
              }} else if (!e.shiftKey && document.activeElement === last) {{
                e.preventDefault();
                first.focus();
              }}
            }});
            el.style.background = 'rgba(15,23,42,.55)';
            el.style.backdropFilter = 'blur(3px)';
            el.style.webkitBackdropFilter = 'blur(3px)';
            const mAnim = getUiArg(ui, 'anim', null);
            const mMs = Number(getUiArg(ui, 'anim_ms', null) ?? 200);
            if (mAnim !== 'none') el.style.animation = `aionFadeIn ${{mMs}}ms ease-out both`;
          }}
          if (ui.widget === 'FLEX') {{
            const fBg = resolveColor(getUiArg(ui, 'bg', null), null);
            const fBgEnd = resolveColor(getUiArg(ui, 'bg_end', null), null);
            const fGradDir = getUiArg(ui, 'grad_dir', null);
            const fR = getUiArg(ui, 'r', null);
            const fBorder = getUiArg(ui, 'border', null);
            const fBorderW = getUiArg(ui, 'border_w', null);
            applySurfaceBg(el, fBg, fBgEnd, fGradDir);
            if (fR !== undefined) el.style.borderRadius = fR + 'px';
            if (fBorder) applyBorderStyle(el, fBorder, fBorderW);
            applyShadowStyle(el, getUiArg(ui, 'shadow', null));
            applyVisualExtras(el, ui);
            if (isScrollFlex) {{
              const fDir = getUiArg(ui, 'dir', null);
              if (fDir === 'h' || fDir === 'row') {{
                el.style.overflowX = 'auto';
                el.style.overflowY = 'hidden';
              }} else {{
                el.style.overflowY = 'auto';
                el.style.overflowX = 'hidden';
              }}
              scrollContainers.add(id);
            }}
          }}
          const rootBg = ui.widget === 'ROOT' ? resolveColor(getUiArg(ui, 'bg', 4), null) : null;
          if (rootBg) el.style.background = rootBg;
          const navBg = ui.widget === 'NAV' ? resolveColor(getUiArg(ui, 'bg', 2), null) : null;
          if (navBg) el.style.background = navBg;
          if (ui.widget === 'LIST') {{
            el.style.overflow = hasUiFlag(ui, 'noscroll') ? 'hidden' : 'auto';
            const listSig = getDynamicListSig(ui);
            if (listSig) {{
              const vw = window.innerWidth;
              const lDir = getUiArg(ui, 'dir', 0);
              const lCols = (vw > 1100
                ? getUiArg(ui, 'cols_desktop', null)
                : (vw >= 600 ? (getUiArg(ui, 'cols_tablet', null) ?? getUiArg(ui, 'cols_desktop', null)) : getUiArg(ui, 'cols_mobile', null)))
                ?? getUiArg(ui, 'cols', null);
              const isGrid = Boolean(lCols && Number(lCols) > 0);
              const cols = isGrid ? Math.max(1, Number(lCols)) : 1;
              const isWrap = !isGrid && Boolean(getUiArg(ui, 'wrap', null));
              const isSnap = Boolean(getUiArg(ui, 'snap', null));
              const hasEndReached = (ui.events || []).some(ev => ev.event === 'end_reached');
              const isRow = !isGrid && (lDir === 'h' || lDir === 'row');
              const gapPx = Number(getUiArg(ui, 'gap', 1) ?? 8);
              const items = Array.isArray(signals[listSig]) ? signals[listSig] : [];
              const tplId = ui.body?.body_kind === 'children' ? ui.body.value[0] : null;
              if (isSnap) el.style.scrollSnapType = isRow ? 'x mandatory' : 'y mandatory';
              if (tplId) {{
                const swipeStart = getUiArg(ui, 'swipe_start', null);
                const swipeEnd = getUiArg(ui, 'swipe_end', null);
                const swipeable = !isRow && !isWrap && (swipeStart || swipeEnd);
                const tplNode = nodeMap[tplId];
                const tplUi = tplNode?.kind?.ui;
                const tplBox = layout.boxes[tplId];
                let rawItemSize = isRow
                  ? Number(getUiArg(tplUi, 'w', null) ?? tplBox?.width ?? 0)
                  : Number(getUiArg(tplUi, 'h', null) ?? tplBox?.height ?? 0);
                const listVp = isRow ? (box.width * sx) : Math.max(box.height, box.height * sy);
                if (rawItemSize <= 0 && listVp > 0 && items.length > 50 && !hasUiFlag(ui, 'noscroll') && !isWrap) {{
                  const probe = renderDynamicNode(tplId, nodeMap, {{ item: items[0], index: 0 }});
                  if (probe) {{
                    probe.style.visibility = 'hidden';
                    probe.style.position = 'absolute';
                    probe.style.pointerEvents = 'none';
                    el.appendChild(probe);
                    rawItemSize = isRow ? probe.offsetWidth : probe.offsetHeight;
                    probe.remove();
                  }}
                }}
                const stride = rawItemSize > 0 ? (rawItemSize + gapPx) : 0;
                const totalRows = Math.ceil(items.length / cols);
                const overscan = 3;
                const visibleRows = stride > 0 ? Math.max(1, Math.ceil(listVp / stride)) : totalRows;
                const shouldVirtualize = !hasUiFlag(ui, 'noscroll') && !isWrap && stride > 0 && listVp > 0 && totalRows > (visibleRows + overscan * 2);

                const applyItemsLayout = (target) => {{
                  if (isGrid) {{
                    target.style.display = 'grid';
                    target.style.gridTemplateColumns = `repeat(${{cols}}, minmax(0, 1fr))`;
                    target.style.alignContent = 'start';
                  }} else {{
                    target.style.display = 'flex';
                    target.style.flexDirection = isRow ? 'row' : 'column';
                    target.style.alignItems = isWrap ? 'flex-start' : 'stretch';
                    if (isWrap) {{
                      target.style.flexWrap = 'wrap';
                      target.style.alignContent = 'flex-start';
                    }}
                  }}
                  target.style.gap = gapPx + 'px';
                }};

                let endReachedFiredForLen = -1;
                const checkEndReached = () => {{
                  if (!hasEndReached) return;
                  const pos = isRow ? el.scrollLeft : el.scrollTop;
                  const client = isRow ? el.clientWidth : el.clientHeight;
                  const total = isRow ? el.scrollWidth : el.scrollHeight;
                  const threshold = Math.max(80, stride || 120);
                  if (total > client && pos + client >= total - threshold) {{
                    if (endReachedFiredForLen !== items.length) {{
                      endReachedFiredForLen = items.length;
                      runNodeEvent(ui, 'end_reached', null);
                    }}
                  }} else if (pos + client < total - threshold * 1.5) {{
                    endReachedFiredForLen = -1;
                  }}
                }};

                if (shouldVirtualize) {{
                  el.style.display = 'block';
                  el.dataset.virtual = 'true';
                  const totalExtent = Math.max(0, totalRows * stride - gapPx);
                  const spacer = document.createElement('div');
                  spacer.style.position = 'relative';
                  spacer.style.width = isRow ? (totalExtent + 'px') : '100%';
                  spacer.style.height = isRow ? '100%' : (totalExtent + 'px');
                  const winEl = document.createElement('div');
                  winEl.style.position = 'absolute';
                  if (isRow) {{
                    winEl.style.top = '0';
                    winEl.style.bottom = '0';
                  }} else {{
                    winEl.style.left = '0';
                    winEl.style.right = '0';
                  }}
                  applyItemsLayout(winEl);
                  spacer.appendChild(winEl);
                  el.appendChild(spacer);

                  window.__aionListScroll = window.__aionListScroll || {{}};
                  const savedScroll = Math.min(window.__aionListScroll[id] || 0, Math.max(0, totalExtent - listVp));
                  let lastFirst = -1, lastLast = -1, rafId = 0;
                  const rowCache = new Map();
                  const buildRowEl = (index) => {{
                    const item = items[index];
                    const rowEl = renderDynamicNode(tplId, nodeMap, {{ item, index }});
                    if (!rowEl) return null;
                    if (rowEl) rowEl.dataset.aionIdx = String(index);
                    if (isSnap) rowEl.style.scrollSnapAlign = 'start';
                    return swipeable
                      ? wrapSwipeRow(rowEl, swipeStart, swipeEnd, nodeMap, {{ item, index }})
                      : rowEl;
                  }};
                  const renderWindow = (scrollPos) => {{
                    const firstRow = Math.max(0, Math.floor(scrollPos / stride) - overscan);
                    const lastRow = Math.min(totalRows - 1, Math.ceil((scrollPos + listVp) / stride) + overscan);
                    if (firstRow === lastFirst && lastRow === lastLast) return;
                    const prevStart = lastFirst >= 0 ? lastFirst * cols : -1;
                    const prevEnd = lastLast >= 0 ? Math.min(items.length - 1, (lastLast + 1) * cols - 1) : -1;
                    lastFirst = firstRow;
                    lastLast = lastRow;
                    if (isRow) winEl.style.left = (firstRow * stride) + 'px';
                    else winEl.style.top = (firstRow * stride) + 'px';
                    const startIdx = firstRow * cols;
                    const endIdx = Math.min(items.length - 1, (lastRow + 1) * cols - 1);
                    if (prevStart < 0 || startIdx > prevEnd || endIdx < prevStart) {{
                      rowCache.clear();
                      const frag = document.createDocumentFragment();
                      for (let index = startIdx; index <= endIdx; index++) {{
                        const node = buildRowEl(index);
                        if (node) {{ rowCache.set(index, node); frag.appendChild(node); }}
                      }}
                      winEl.replaceChildren(frag);
                      return;
                    }}
                    for (let index = prevStart; index < startIdx; index++) {{
                      const node = rowCache.get(index);
                      if (node) {{ node.remove(); rowCache.delete(index); }}
                    }}
                    for (let index = endIdx + 1; index <= prevEnd; index++) {{
                      const node = rowCache.get(index);
                      if (node) {{ node.remove(); rowCache.delete(index); }}
                    }}
                    if (startIdx < prevStart) {{
                      const preFrag = document.createDocumentFragment();
                      for (let index = startIdx; index < prevStart; index++) {{
                        const node = buildRowEl(index);
                        if (node) {{ rowCache.set(index, node); preFrag.appendChild(node); }}
                      }}
                      winEl.insertBefore(preFrag, winEl.firstChild);
                    }}
                    if (endIdx > prevEnd) {{
                      const postFrag = document.createDocumentFragment();
                      for (let index = prevEnd + 1; index <= endIdx; index++) {{
                        const node = buildRowEl(index);
                        if (node) {{ rowCache.set(index, node); postFrag.appendChild(node); }}
                      }}
                      winEl.appendChild(postFrag);
                    }}
                  }};
                  renderWindow(savedScroll);
                  el.addEventListener('scroll', () => {{
                    const pos = isRow ? el.scrollLeft : el.scrollTop;
                    window.__aionListScroll[id] = pos;
                    checkEndReached();
                    if (!rafId) {{
                      rafId = requestAnimationFrame(() => {{
                        rafId = 0;
                        renderWindow(isRow ? el.scrollLeft : el.scrollTop);
                      }});
                    }}
                  }}, {{ passive: true }});
                  if (savedScroll > 0) {{
                    queueMicrotask(() => {{
                      if (isRow) el.scrollLeft = savedScroll;
                      else el.scrollTop = savedScroll;
                    }});
                  }}
                }} else {{
                  applyItemsLayout(el);
                  items.forEach((item, index) => {{
                    const rowEl = renderDynamicNode(tplId, nodeMap, {{ item, index }});
                    if (!rowEl) return;
                    rowEl.dataset.aionIdx = String(index);
                    rowEl.style.contentVisibility = 'auto';
                    if (isSnap) rowEl.style.scrollSnapAlign = 'start';
                    el.appendChild(swipeable
                      ? wrapSwipeRow(rowEl, swipeStart, swipeEnd, nodeMap, {{ item, index }})
                      : rowEl);
                  }});
                  if (hasEndReached) {{
                    el.addEventListener('scroll', checkEndReached, {{ passive: true }});
                  }}
                }}
                if (items.length > 0) {{
                  el.setAttribute('role', 'listbox');
                  el.tabIndex = 0;
                  el.dataset.aionId = id;
                  el.style.outline = 'none';
                  window.__aionListActive = window.__aionListActive || {{}};
                  const highlightActive = (idx) => {{
                    const container = el.dataset.virtual === 'true' ? el.querySelector('div > div') : el;
                    if (!container) return;
                    for (const ch of container.children) {{
                      const match = ch.dataset && Number(ch.dataset.aionIdx) === idx;
                      ch.style.outline = match ? '2px solid var(--aion-focus-ring, #2563EB)' : '';
                      ch.style.outlineOffset = match ? '-2px' : '';
                      if (match) ch.setAttribute('aria-selected', 'true');
                      else ch.removeAttribute('aria-selected');
                    }}
                  }};
                  if (typeof window.__aionListActive[id] === 'number') {{
                    highlightActive(Math.min(items.length - 1, Math.max(0, window.__aionListActive[id])));
                  }}
                  el.addEventListener('keydown', (e) => {{
                    if (e.target && e.target !== el && ['INPUT', 'TEXTAREA', 'SELECT'].includes(e.target.tagName)) return;
                    if (!['ArrowDown', 'ArrowUp', 'Home', 'End', 'Enter'].includes(e.key)) return;
                    const step = isGrid ? cols : 1;
                    let cur = typeof window.__aionListActive[id] === 'number' ? window.__aionListActive[id] : -1;
                    if (e.key === 'ArrowDown') cur = Math.min(items.length - 1, cur + step);
                    else if (e.key === 'ArrowUp') cur = Math.max(0, cur <= 0 ? 0 : cur - step);
                    else if (e.key === 'Home') cur = 0;
                    else if (e.key === 'End') cur = items.length - 1;
                    else if (e.key === 'Enter' && cur >= 0 && cur < items.length) {{
                      const tplNodeObj = nodeMap[tplId];
                      if (tplNodeObj && (tplNodeObj.events || []).some(ev => ev.event === 'tap')) {{
                        e.preventDefault();
                        runNodeEvent(tplNodeObj, 'tap', {{ item: items[cur], index: cur }});
                      }}
                      return;
                    }}
                    e.preventDefault();
                    window.__aionListActive[id] = cur;
                    if (stride > 0) {{
                      const rowIdx = Math.floor(cur / cols);
                      const rowPos = rowIdx * stride;
                      const pos = isRow ? el.scrollLeft : el.scrollTop;
                      const vpSize = isRow ? el.clientWidth : el.clientHeight;
                      if (rowPos < pos) {{
                        if (isRow) el.scrollLeft = rowPos; else el.scrollTop = rowPos;
                      }} else if (rowPos + stride > pos + vpSize) {{
                        const target = Math.max(0, rowPos + stride - vpSize);
                        if (isRow) el.scrollLeft = target; else el.scrollTop = target;
                      }}
                    }}
                    highlightActive(cur);
                  }});
                }}
              }}
            }} else if (isStaticScrollList) {{
              scrollContainers.add(id);
            }}
          }}
        }}

        if ((ui.events || []).some(ev => ev.event === 'context')) {{
          el.style.pointerEvents = 'auto';
          el.addEventListener('contextmenu', e => {{
            e.preventDefault();
            e.stopPropagation();
            runNodeEvent(ui, 'context', null);
          }});
        }}

        const scrollAnc = findScrollAncestor(id);
        if (scrollAnc) {{
          const sBox = layout.boxes[scrollAnc];
          el.style.left = ((box.x - sBox.x) * sx) + 'px';
          el.style.top = (box.y - sBox.y) + 'px';
          el.style.width = (box.width * sx) + 'px';
          el.style.height = box.height + 'px';
          elMap[scrollAnc].appendChild(el);
        }} else {{
          const fillH = box.height >= vp.height - 2 || ui.widget === 'ROOT' || ui.widget === 'ROUTER' || ui.widget === 'MODAL' || scrollContainers.has(id) || ui.widget === 'LIST';
          const topPx = fillH ? (box.y * sy) : box.y;
          const heightPx = fillH ? Math.max(0, box.height * sy) : box.height;
          el.style.left = (box.x * sx) + 'px';
          el.style.top = topPx + 'px';
          el.style.width = (box.width * sx) + 'px';
          el.style.height = heightPx + 'px';
          stage.appendChild(el);
        }}
        elMap[id] = el;
      }}
      updateSignalsUI();
      if (focusSnapshot) {{
        const restoreEl = stage.querySelector('[data-aion-id="' + focusSnapshot.id + '"]');
        if (restoreEl && typeof restoreEl.focus === 'function') {{
          restoreEl.focus({{ preventScroll: true }});
          if (focusSnapshot.start !== null && typeof restoreEl.setSelectionRange === 'function') {{
            try {{ restoreEl.setSelectionRange(focusSnapshot.start, focusSnapshot.end ?? focusSnapshot.start); }} catch (_) {{}}
          }}
        }}
      }}
    }}

    const APP_VERSION = "{full_version}";
    async function checkForNewVersion() {{
      try {{
        const vr = await fetch('./version.json?t=' + Date.now(), {{ cache: 'no-store' }});
        if (!vr.ok) return;
        const info = await vr.json();
        if (info?.fullVersion && info.fullVersion !== APP_VERSION) {{
          const key = 'aion_reloaded:' + info.fullVersion;
          if (!sessionStorage.getItem(key)) {{
            sessionStorage.setItem(key, '1');
            location.reload();
          }}
        }}
      }} catch (_) {{}}
    }}

    (async () => {{
      checkForNewVersion();
      const resp = await fetch('./aion_bundle.json?v={cache_tag}');
      bundle = await resp.json();
      signals = {{ ...bundle.signals }};
      initPersisted();
      renderStage();
      const inactiveScreens = new Set();
      for (const n of bundle.program.nodes) {{
        if (n.kind?.node_type === 'ui' && n.kind.widget === 'ROUTER' && n.kind.body?.body_kind === 'children') {{
          for (const cid of (n.kind.body.value || [])) {{
            if (activeScreens[n.id] && activeScreens[n.id] !== cid) inactiveScreens.add(cid);
          }}
        }}
      }}
      for (const n of bundle.program.nodes) {{
        if (n.kind?.node_type === 'ui' && !inactiveScreens.has(n.id)) runNodeEvent(n.kind, 'init', null);
      }}
      startTicks();
      startKeyShortcuts();
      const dispatchNetEvent = (ev) => {{
        for (const n of bundle.program.nodes) {{
          if (n.kind?.node_type === 'ui' && (n.kind.events || []).some(e => e.event === ev)) {{
            runNodeEvent(n.kind, ev, null);
          }}
        }}
      }};
      window.addEventListener('online', () => dispatchNetEvent('online'));
      window.addEventListener('offline', () => dispatchNetEvent('offline'));
      window.addEventListener('resize', handleViewportResize);
      document.addEventListener('focusout', handleFocusOutAfterResize);
    }})();
  </script>
</body>
</html>
"##
    )
}

fn copy_dir_files(src: &Path, dst: &Path) {
    let Ok(entries) = fs::read_dir(src) else { return };
    if fs::create_dir_all(dst).is_err() { return; }
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            if let Some(name) = path.file_name() {
                let _ = fs::copy(&path, dst.join(name));
            }
        }
    }
}

fn apply_pwa_assets(out_dir: &Path, app_name: &str, mut html: String) -> String {
    let icons_src = Path::new("assets/icons");
    let pwa_src = Path::new("assets/pwa");

    if icons_src.is_dir() {
        let icons_dst = out_dir.join("icons");
        copy_dir_files(icons_src, &icons_dst);
        let fav = icons_src.join("favicon.ico");
        if fav.is_file() {
            let _ = fs::copy(&fav, out_dir.join("favicon.ico"));
        }
    }
    if pwa_src.is_dir() {
        copy_dir_files(pwa_src, out_dir);
    }

    let mut has_manifest = out_dir.join("manifest.webmanifest").is_file();
    let mut has_sw = out_dir.join("sw.js").is_file();
    let has_fav = out_dir.join("favicon.ico").is_file();
    let has_icons = out_dir.join("icons").is_dir();

    if !has_manifest {
        let manifest_json = format!(
            "{{\n  \"name\": \"{}\",\n  \"short_name\": \"{}\",\n  \"start_url\": \"/\",\n  \"display\": \"standalone\",\n  \"theme_color\": \"#1B365D\",\n  \"background_color\": \"#F8FAFC\"\n}}\n",
            app_name.replace('"', "\\\""),
            app_name.chars().take(12).collect::<String>().replace('"', "\\\"")
        );
        if fs::write(out_dir.join("manifest.webmanifest"), manifest_json).is_ok() {
            has_manifest = true;
        }
    }
    if !has_sw {
        let sw_js = r#"const AION_CACHE = 'aion-static-v1';
self.addEventListener('install', (e) => {
  e.waitUntil(caches.open(AION_CACHE).then((c) => c.addAll(['/'])).catch(() => {}));
  self.skipWaiting();
});
self.addEventListener('activate', (e) => {
  e.waitUntil(self.clients.claim());
});
self.addEventListener('fetch', (e) => {
  if (e.request.method !== 'GET') return;
  const url = new URL(e.request.url);
  if (url.pathname.startsWith('/v1/') || url.pathname.startsWith('/__aion/')) return;
  if (/\.(wasm|js|css|png|jpg|jpeg|svg|ico|woff2?)$/i.test(url.pathname)) {
    e.respondWith(
      caches.match(e.request).then((hit) => hit || fetch(e.request).then((res) => {
        const clone = res.clone();
        caches.open(AION_CACHE).then((c) => c.put(e.request, clone)).catch(() => {});
        return res;
      }))
    );
    return;
  }
  e.respondWith(fetch(e.request).catch(() => caches.match(e.request)));
});
"#;
        if fs::write(out_dir.join("sw.js"), sw_js).is_ok() {
            has_sw = true;
        }
    }

    if has_manifest || has_fav || has_icons {
        let mut head_tags = String::new();
        if !html.contains("name=\"theme-color\"") {
            head_tags.push_str("\n  <meta name=\"theme-color\" content=\"#1B365D\" />");
        }
        if has_manifest && !html.contains("apple-mobile-web-app-capable") {
            let safe_name = app_name.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
            head_tags.push_str(&format!(
                "\n  <meta name=\"apple-mobile-web-app-capable\" content=\"yes\" />\n  <meta name=\"mobile-web-app-capable\" content=\"yes\" />\n  <meta name=\"apple-mobile-web-app-status-bar-style\" content=\"black-translucent\" />\n  <meta name=\"apple-mobile-web-app-title\" content=\"{safe_name}\" />"
            ));
        }
        if has_fav && !html.contains("rel=\"icon\"") {
            head_tags.push_str("\n  <link rel=\"icon\" href=\"/favicon.ico\" sizes=\"any\" />");
        }
        if out_dir.join("icons/favicon-32.png").is_file() && !html.contains("favicon-32.png") {
            head_tags.push_str("\n  <link rel=\"icon\" type=\"image/png\" sizes=\"32x32\" href=\"/icons/favicon-32.png\" />");
        }
        if out_dir.join("icons/icon-192.png").is_file() && !html.contains("icon-192.png") {
            head_tags.push_str("\n  <link rel=\"icon\" type=\"image/png\" sizes=\"192x192\" href=\"/icons/icon-192.png\" />");
        }
        if out_dir.join("icons/apple-touch-icon.png").is_file() && !html.contains("apple-touch-icon") {
            head_tags.push_str("\n  <link rel=\"apple-touch-icon\" sizes=\"180x180\" href=\"/icons/apple-touch-icon.png\" />");
        }
        if has_manifest && !html.contains("rel=\"manifest\"") {
            head_tags.push_str("\n  <link rel=\"manifest\" href=\"/manifest.webmanifest\" />");
        }
        if !head_tags.is_empty() {
            if let Some(pos) = html.find("</title>") {
                html.insert_str(pos + "</title>".len(), &head_tags);
            }
        }
    }

    if has_sw && !html.contains("navigator.serviceWorker.register") {
        let sw_snippet = "  <script>\n    if ('serviceWorker' in navigator) {\n      window.addEventListener('load', () => {\n        navigator.serviceWorker.register('/sw.js').catch(() => {});\n      });\n    }\n  </script>\n</body>";
        if let Some(pos) = html.rfind("</body>") {
            html.replace_range(pos..pos + "</body>".len(), sw_snippet);
        }
    }

    html
}
