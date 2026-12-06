<<<<<<< HEAD
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aion_ast::{NodeKind, Program, PropValue};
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
        let mut in_project = true;
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                in_project = trimmed == "[project]";
                continue;
            }
            if !in_project {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                let key = k.trim();
                let raw_val = v.split('#').next().unwrap_or("").trim();
                let val = raw_val.trim_matches('"').trim_matches('\'').to_string();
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

    let expanded_program = aion_ast::expand_components(program)
        .map_err(|diags| format!("component expansion error: {:?}", diags))?;
    let program = &expanded_program;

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

    let reg = crate::build_registry(None).unwrap_or_default();
    let icons = aion_ext::collect_program_icons(program, &reg);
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
    format!(
        r##"<!doctype html>
<html lang="es">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <meta name="aion-version" content="{full_version}" />
  <meta name="aion-sdk" content="{aion_version}" />
  <title>{safe_title}</title>
  <style>
    * {{ box-sizing: border-box; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; scrollbar-width: thin; scrollbar-color: rgba(100,116,139,.35) transparent; }}
    ::-webkit-scrollbar {{ width: 5px; height: 5px; }}
    ::-webkit-scrollbar-track {{ background: transparent; }}
    ::-webkit-scrollbar-thumb {{ background: rgba(100,116,139,.35); border-radius: 999px; }}
    ::-webkit-scrollbar-thumb:hover {{ background: rgba(100,116,139,.55); }}
    html, body {{ margin: 0; padding: 0; width: 100vw; height: 100vh; background: #F8FAFC; overflow: hidden; }}
    #stage {{ position: relative; width: 100vw; height: 100vh; margin: 0; overflow: hidden; }}
    .aion-node {{ position: absolute; display: flex; align-items: center; }}
    .aion-btn {{ border: 0; cursor: pointer; justify-content: center; transition: opacity .15s; }}
    .aion-btn:hover {{ opacity: .9; }}
    .aion-inp {{ border: 1px solid #CBD5E1; padding: 0 12px; color: #0F172A; font-size: 14px; outline: none; }}
    .aion-inp::placeholder {{ color: var(--aion-ph, #94A3B8); }}
    .aion-inp:focus {{ border-color: #2563EB; box-shadow: 0 0 0 2px rgba(37,99,235,.2); }}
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
    let signalTypes = {{}};
    let persistedSet = new Set();
    let activeScreens = {{}};
    const STORAGE_PREFIX = 'aion_state:' + (location.pathname || 'root') + ':';

    function currentSignals() {{
      return JSON.parse(wasmApp.signals_json());
    }}

    function initPersisted() {{
      for (const n of bundle.program.nodes) {{
        if (n.kind?.node_type === 'signal') {{
          signalTypes[n.id] = n.kind.ty;
          if (Boolean(n.kind.persist) && !Boolean(n.kind.sensitive)) {{
            persistedSet.add(n.id);
            try {{
              const raw = localStorage.getItem(STORAGE_PREFIX + n.id);
              if (raw !== null) wasmApp.set_signal(n.id, raw);
            }} catch (_) {{}}
          }}
        }}
      }}
    }}

    function savePersisted() {{
      const sigs = currentSignals();
      for (const id of persistedSet) {{
        try {{ localStorage.setItem(STORAGE_PREFIX + id, JSON.stringify(sigs[id])); }} catch (_) {{}}
      }}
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
        const valField = getUiArg(ui, 'value_field', null);
        const lblField = getUiArg(ui, 'label_field', null);
        return signals[optSig].map(entry => {{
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

    function applyBorderStyle(el, borderVal) {{
      const resolved = resolveColor(borderVal, null);
      if (!resolved) return;
      const s = String(resolved).trim();
      if (!s) return;
      el.style.border = s.startsWith('#') || s.startsWith('rgb') ? ('1px solid ' + s) : s;
      el.style.boxSizing = 'border-box';
    }}

    function applyShadowStyle(el, shadowVal) {{
      if (!shadowVal) return;
      const s = String(shadowVal).trim().toLowerCase();
      if (s === 'none') el.style.boxShadow = 'none';
      else if (s === 'sm') el.style.boxShadow = '0 1px 3px rgba(15,23,42,.12), 0 1px 2px rgba(15,23,42,.06)';
      else if (s === 'md') el.style.boxShadow = '0 4px 12px rgba(15,23,42,.12), 0 2px 4px rgba(15,23,42,.08)';
      else if (s === 'lg') el.style.boxShadow = '0 12px 28px rgba(15,23,42,.18), 0 4px 10px rgba(15,23,42,.08)';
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

    function initRouters() {{
      for (const n of bundle.program.nodes) {{
        const ui = n.kind;
        if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {{
          const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
          const initial = getUiArg(ui, 'initial', 0) || children[0];
          if (initial && !(n.id in activeScreens)) activeScreens[n.id] = initial;
        }}
      }}
    }}

    function isNodeVisible(id, nodeMap, parentMap) {{
      if (isInsideDynamicListTemplate(id, nodeMap, parentMap)) return false;
      let mc = id;
      while (mc) {{
        const mu = nodeMap[mc];
        if (mu?.widget === 'MODAL' && !truthy(sigVal(getUiArg(mu, 'open', 0)))) return false;
        const visArg = getUiArg(mu, 'visible', null);
        if (visArg !== undefined) {{
          const visVal = (typeof visArg === 'string' && (visArg.startsWith('#S') || visArg.startsWith('#C'))) ? sigVal(visArg) : visArg;
          if (!truthy(visVal)) return false;
        }}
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

    function navigateTo(targetId) {{
      for (const n of bundle.program.nodes) {{
        const ui = n.kind;
        if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {{
          const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
          if (children.includes(targetId)) {{
            activeScreens[n.id] = targetId;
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

    function showToast(msg) {{
      const el = document.getElementById('toast');
      el.textContent = msg;
      el.style.display = 'block';
      clearTimeout(window._toastTimer);
      window._toastTimer = setTimeout(() => el.style.display = 'none', 3000);
    }}

    function resolveText(tpl, signals, itemCtx) {{
      let out = wasmApp.resolve_text(tpl);
      if (itemCtx && itemCtx.item !== undefined) {{
        if (itemCtx.item && typeof itemCtx.item === 'object') {{
          for (const [fk, fv] of Object.entries(itemCtx.item)) {{
            out = out.replaceAll('{{item.' + fk + '}}', String(fv ?? ''));
          }}
        }} else {{
          out = out.replaceAll('{{item}}', String(itemCtx.item ?? ''));
        }}
      }}
      return out;
    }}

    function evalExpr(expr, resObj, signals, itemCtx) {{
      if (!expr || !expr.kind) return null;
      const k = expr.kind.expr_kind;
      const v = expr.kind.value;
      if (k === 'int' || k === 'float' || k === 'str' || k === 'bool') return v;
      if (k === 'node_ref') return signals[v];
      if (k === 'ident') {{
        if (v === 'res') return resObj;
        if (v === 'item') return itemCtx?.item;
        if (v === 'index') return itemCtx?.index;
        return null;
      }}
      if (k === 'member') {{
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
        const evArgs = (v.args || []).map(a => (typeof wasmApp !== 'undefined' && wasmApp) ? evalExpr(a, resObj, currentSignals(), itemCtx) : evalExpr(a, resObj, itemCtx));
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
        el.textContent = resolveText(el.dataset.template, sigs, null);
      }}
    }}

    function expandActionList(act, depth) {{
      if (!act || (depth || 0) > 8) return [];
      if (act.action_kind === 'block') {{
        return (act.actions || []).flatMap(a => expandActionList(a, (depth || 0) + 1));
      }}
      if (act.action_kind === 'generic' && act.name === 'RUN') {{
        const actId = act.args?.[0]?.kind?.value;
        const actNode = (bundle?.program?.nodes || []).find(n => n.id === actId && n.kind?.node_type === 'action');
        if (actNode) {{
          return (actNode.kind.actions || []).flatMap(a => expandActionList(a, (depth || 0) + 1));
        }}
        return [];
      }}
      return [act];
    }}

    async function runNodeEvent(ui, evName, itemCtx) {{
      const handlers = (ui.events || []).filter(e => e.event === evName);
      if (!handlers.length) return;
      let needsRender = false;

      for (const handler of handlers) {{
        const signals = currentSignals();
        if (handler.guard && !truthy(evalExpr(handler.guard, null, signals, itemCtx))) continue;
        for (const act of expandActionList(handler.action, 0)) {{
        if (act.action_kind === 'generic') {{
          if (act.name === 'NAV') {{
            const target = act.args?.[0]?.kind?.value;
            if (target) {{
              savePersisted();
              navigateTo(target);
              needsRender = false;
            }}
            continue;
          }}
          if (act.name === 'BEEP') {{ aionBeep(); continue; }}
          if (act.name === 'CLIPBOARD') {{
            const txt = (typeof wasmApp !== 'undefined' && wasmApp) ? evalExpr(act.args?.[0], null, currentSignals(), itemCtx) : evalExpr(act.args?.[0], null, itemCtx);
            aionClipboard(txt);
            continue;
          }}
          if (act.name === 'NOTIFY') {{
            aionNotify(
              resolveText(String(evalExpr(act.args?.[0], null, signals, itemCtx) ?? ''), signals, itemCtx),
              resolveText(String(evalExpr(act.args?.[1], null, signals, itemCtx) ?? ''), signals, itemCtx)
            );
            continue;
          }}
          if (act.name === 'SETAT') {{
            const sigId = act.args?.[0]?.kind?.value;
            const idx = Number(evalExpr(act.args?.[1], null, signals, itemCtx));
            const val = evalExpr(act.args?.[2], null, signals, itemCtx);
            if (sigId && Array.isArray(signals[sigId]) && idx >= 0 && idx < signals[sigId].length) {{
              const cur = [...signals[sigId]];
              cur[idx] = val;
              wasmApp.set_signal(sigId, JSON.stringify(cur));
              needsRender = true;
            }}
            continue;
          }}
          if (act.name === 'PUSH') {{
            const sigId = act.args?.[0]?.kind?.value;
            const elem = evalExpr(act.args?.[1], null, signals, itemCtx);
            if (sigId) {{
              const cur = Array.isArray(signals[sigId]) ? [...signals[sigId]] : [];
              cur.push(elem);
              wasmApp.set_signal(sigId, JSON.stringify(cur));
              needsRender = true;
            }}
            continue;
          }}
          if (act.name === 'REMOVE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const target = evalExpr(act.args?.[1], null, signals, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {{
              const cur = [...signals[sigId]];
              if (typeof target === 'number') cur.splice(target, 1);
              else {{ const idx = cur.indexOf(target); if (idx >= 0) cur.splice(idx, 1); }}
              wasmApp.set_signal(sigId, JSON.stringify(cur));
              needsRender = true;
            }}
            continue;
          }}
          if (act.name === 'UPDATE_WHERE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, signals, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, signals, itemCtx);
            const patch = evalExpr(act.args?.[3], null, signals, itemCtx);
            if (sigId && Array.isArray(signals[sigId]) && patch && typeof patch === 'object') {{
              const cur = signals[sigId].map((el) => {{
                if (el && typeof el === 'object' && el[field] === matchVal) {{
                  return {{ ...el, ...patch }};
                }}
                return el;
              }});
              wasmApp.set_signal(sigId, JSON.stringify(cur));
              needsRender = true;
            }}
            continue;
          }}
          if (act.name === 'REMOVE_WHERE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, signals, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, signals, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {{
              const cur = signals[sigId].filter((el) => !(el && typeof el === 'object' && el[field] === matchVal));
              wasmApp.set_signal(sigId, JSON.stringify(cur));
              needsRender = true;
            }}
            continue;
          }}
        }}
        if (act.action_kind === 'set') {{
          const nextVal = evalExpr(act.value, null, signals, itemCtx);
          wasmApp.set_signal(act.signal, JSON.stringify(nextVal));
          needsRender = true;
          continue;
        }}
        if (act.action_kind === 'toast') {{
          showToast(resolveText(String(evalExpr(act.message, null, signals, itemCtx) ?? ''), signals, itemCtx));
          continue;
        }}
        if (act.action_kind === 'call') {{
          const apiNode = bundle.program.nodes.find(n => n.id === act.api)?.kind;
          if (!apiNode) continue;
          const payload = evalExpr(act.payload, null, signals, itemCtx) || {{}};
          const srvNode = bundle.program.nodes.find(n => n.id === apiNode.srv_ref)?.kind;
          const isRemote = srvNode?.node_type === 'srv' && String(srvNode.protocol || '').toUpperCase() === 'REMOTE';
          const headers = {{ 'Content-Type': 'application/json', 'Accept': 'application/json' }};
          let base = (bundle.apiBaseUrl || '').replace(/\/+$/, '');
          if (isRemote) {{
            const urlProp = (srvNode.props || []).find(p => p.key === 'url')?.value;
            if (urlProp) base = String(urlProp).replace(/\/+$/, '');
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
          }}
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
            const resp = await fetch(finalUrl, {{
              method,
              headers,
              body: (method === 'GET' || method === 'DELETE') ? undefined : JSON.stringify(remaining)
            }});
            const data = await resp.json();
            if (!resp.ok) throw new Error(data.error || ('HTTP ' + resp.status));
            if (act.bind) {{
              const nextVal = evalExpr(act.bind.value, data, currentSignals(), itemCtx);
              wasmApp.set_signal(act.bind.signal, JSON.stringify(nextVal));
              needsRender = true;
            }}
          }} catch (err) {{
            const errHandler = (ui.events || []).find(e => e.event === 'err');
            if (errHandler && errHandler.action.action_kind === 'toast') {{
              showToast(evalExpr(errHandler.action.message, null, signals, itemCtx) || String(err));
            }} else {{
              showToast('Error: ' + err.message);
            }}
            break;
          }}
        }}
        }}
      }}

      if (needsRender) {{
        savePersisted();
        renderStage();
      }}
    }}

    async function handleNodeClick(ui) {{ return runNodeEvent(ui, 'tap', null); }}

    function renderDynamicNode(tplId, nodeMap, signals, itemCtx) {{
      const ui = nodeMap[tplId];
      if (!ui || ui.node_type !== 'ui') return null;
      if (ui.widget === 'TXT') {{
        const span = document.createElement('span');
        span.style.fontSize = (getUiArg(ui, 'size', 0) ?? 14) + 'px';
        span.style.fontWeight = String(getUiArg(ui, 'weight', 1) ?? 400);
        span.style.color = getUiArg(ui, 'color', 2) ?? '#0F172A';
        if (ui.body?.body_kind === 'text') span.textContent = resolveText(ui.body.value.template, signals, itemCtx);
        return span;
      }}
      if (ui.widget === 'BTN') {{
        const btn = document.createElement('button');
        btn.className = 'aion-btn';
        btn.style.display = 'inline-flex';
        btn.style.alignItems = 'center';
        btn.style.width = (getUiArg(ui, 'w', 0) ?? 90) + 'px';
        btn.style.height = (getUiArg(ui, 'h', 1) ?? 32) + 'px';
        btn.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
        btn.style.background = getUiArg(ui, 'bg', 3) ?? '#2563EB';
        applyBorderStyle(btn, getUiArg(ui, 'border', null));
        applyShadowStyle(btn, getUiArg(ui, 'shadow', null));
        btn.onclick = () => runNodeEvent(ui, 'tap', itemCtx);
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
      div.style.padding = (padY !== undefined ? padY : 8) + 'px ' + (padX !== undefined ? padX : 10) + 'px';
      div.style.background = getUiArg(ui, 'bg', null) ?? '#FFFFFF';
      div.style.borderRadius = (getUiArg(ui, 'r', null) ?? 8) + 'px';
      const bdr = getUiArg(ui, 'border', null);
      if (bdr) applyBorderStyle(div, bdr); else div.style.border = '1px solid #E2E8F0';
      applyShadowStyle(div, getUiArg(ui, 'shadow', null));
      for (const ch of (ui.body?.body_kind === 'children' ? ui.body.value : [])) {{
        const c = renderDynamicNode(ch, nodeMap, signals, itemCtx);
        if (c) div.appendChild(c);
      }}
      return div;
    }}

    function renderStage() {{
      if (typeof recomputeComputedSignals === 'function') recomputeComputedSignals();
      if (window.__aionTicking && ['INPUT', 'SELECT'].includes(document.activeElement?.tagName)) {{
        if (typeof updateSignalsUI === 'function') updateSignalsUI();
        else if (typeof refreshTexts === 'function') refreshTexts();
        return;
      }}
      const stage = document.getElementById('stage');
      const w = Math.max(320, window.innerWidth);
      const h = Math.max(480, window.innerHeight);
      const layout = JSON.parse(wasmApp.compute_layout_json(w, h));
      const signals = currentSignals();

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
          el.style.background = resolveColor(getUiArg(ui, 'bg', 3), '#2563EB');
          applyBorderStyle(el, getUiArg(ui, 'border', null));
          applyShadowStyle(el, getUiArg(ui, 'shadow', null));
          el.onclick = () => handleNodeClick(ui);
        }} else if (ui.widget === 'INP') {{
          const isMultiline = hasUiFlag(ui, 'multiline');
          el = document.createElement(isMultiline ? 'textarea' : 'input');
          el.className = 'aion-node aion-inp';
          if (!isMultiline) el.type = String(getUiArg(ui, 'type', null) || 'text');
          else {{ el.style.padding = '8px 12px'; el.style.resize = 'none'; }}
          const boundSig = getUiArg(ui, 'bind', 4);
          el.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
          el.style.background = resolveColor(getUiArg(ui, 'bg', 3), '#FFFFFF');
          const inpColor = resolveColor(getUiArg(ui, 'color', null), null);
          if (inpColor) el.style.color = inpColor;
          applyBorderStyle(el, getUiArg(ui, 'border', null));
          applyShadowStyle(el, getUiArg(ui, 'shadow', null));
          const phColor = resolveColor(getUiArg(ui, 'placeholder_color', null), null);
          if (phColor) el.style.setProperty('--aion-ph', phColor);
          if (ui.body?.body_kind === 'text') el.placeholder = ui.body.value.template;
          if (boundSig) {{
            el.value = signals[boundSig] ?? '';
            el.addEventListener('input', e => {{
              wasmApp.set_signal(boundSig, JSON.stringify(coerceVal(boundSig, e.target.value)));
              savePersisted();
              refreshTexts();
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
                      wasmApp.set_signal(boundSig, JSON.stringify(coerceVal(boundSig, o.value)));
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
                wasmApp.set_signal(boundSig, JSON.stringify(coerceVal(boundSig, e.target.value)));
                savePersisted();
              }}
              await runNodeEvent(ui, 'change', null);
              await runNodeEvent(ui, 'tap', null);
              renderStage();
            }});
          }}
        }} else if (ui.widget === 'SW' || ui.widget === 'SWITCH') {{
          const boundSig = getUiArg(ui, 'bind', 4);
          const offBg = getUiArg(ui, 'off', 2) ?? '#CBD5E1';
          const onBg = getUiArg(ui, 'on', 3) ?? '#2563EB';
          const isOn = boundSig ? truthy(sigVal(boundSig)) : false;
          el = document.createElement('button');
          el.className = 'aion-node';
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
              if (typeof wasmApp !== 'undefined' && wasmApp) wasmApp.set_signal(boundSig, JSON.stringify(nextB));
              else signals[boundSig] = nextB;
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
          const color = getUiArg(ui, 'color', 1) ?? '#0F172A';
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
          if (ui.widget === 'MODAL') el.style.background = 'rgba(15,23,42,.55)';
          if (ui.widget === 'FLEX') {{
            const fBg = resolveColor(getUiArg(ui, 'bg', null), null);
            const fR = getUiArg(ui, 'r', null);
            const fBorder = getUiArg(ui, 'border', null);
            if (fBg) el.style.background = fBg;
            if (fR !== undefined) el.style.borderRadius = fR + 'px';
            if (fBorder) applyBorderStyle(el, fBorder);
            applyShadowStyle(el, getUiArg(ui, 'shadow', null));
            if (isScrollFlex) {{
              el.style.overflow = 'auto';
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
              el.style.display = 'flex';
              const lDir = getUiArg(ui, 'dir', 0);
              el.style.flexDirection = (lDir === 'h' || lDir === 'row') ? 'row' : 'column';
              el.style.alignItems = 'stretch';
              el.style.gap = (getUiArg(ui, 'gap', 1) ?? 8) + 'px';
              const items = Array.isArray(signals[listSig]) ? signals[listSig] : [];
              const tplId = ui.body?.body_kind === 'children' ? ui.body.value[0] : null;
              if (tplId) {{
                items.forEach((item, index) => {{
                  const rowEl = renderDynamicNode(tplId, nodeMap, signals, {{ item, index }});
                  if (rowEl) el.appendChild(rowEl);
                }});
              }}
            }} else if (isStaticScrollList) {{
              scrollContainers.add(id);
            }}
          }}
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
      window.addEventListener('resize', renderStage);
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
    format!(
        r##"<!doctype html>
<html lang="es">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <meta name="aion-version" content="{full_version}" />
  <meta name="aion-sdk" content="{aion_version}" />
  <title>{safe_title}</title>
  <style>
    * {{ box-sizing: border-box; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; scrollbar-width: thin; scrollbar-color: rgba(100,116,139,.35) transparent; }}
    ::-webkit-scrollbar {{ width: 5px; height: 5px; }}
    ::-webkit-scrollbar-track {{ background: transparent; }}
    ::-webkit-scrollbar-thumb {{ background: rgba(100,116,139,.35); border-radius: 999px; }}
    ::-webkit-scrollbar-thumb:hover {{ background: rgba(100,116,139,.55); }}
    html, body {{ margin: 0; padding: 0; width: 100vw; height: 100vh; background: #F8FAFC; overflow: hidden; }}
    #stage {{ position: relative; width: 100vw; height: 100vh; margin: 0; overflow: hidden; }}
    .aion-node {{ position: absolute; display: flex; align-items: center; }}
    .aion-btn {{ border: 0; cursor: pointer; justify-content: center; transition: opacity .15s; }}
    .aion-btn:hover {{ opacity: .9; }}
    .aion-inp {{ border: 1px solid #CBD5E1; padding: 0 12px; color: #0F172A; font-size: 14px; outline: none; }}
    .aion-inp::placeholder {{ color: var(--aion-ph, #94A3B8); }}
    .aion-inp:focus {{ border-color: #2563EB; box-shadow: 0 0 0 2px rgba(37,99,235,.2); }}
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
    let activeScreens = {{}};
    const STORAGE_PREFIX = 'aion_state:' + (location.pathname || 'root') + ':';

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

    function savePersisted() {{
      for (const id of persistedSet) {{
        try {{ localStorage.setItem(STORAGE_PREFIX + id, JSON.stringify(signals[id])); }} catch (_) {{}}
      }}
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
        const valField = getUiArg(ui, 'value_field', null);
        const lblField = getUiArg(ui, 'label_field', null);
        return signals[optSig].map(entry => {{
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

    function applyBorderStyle(el, borderVal) {{
      const resolved = resolveColor(borderVal, null);
      if (!resolved) return;
      const s = String(resolved).trim();
      if (!s) return;
      el.style.border = s.startsWith('#') || s.startsWith('rgb') ? ('1px solid ' + s) : s;
      el.style.boxSizing = 'border-box';
    }}

    function applyShadowStyle(el, shadowVal) {{
      if (!shadowVal) return;
      const s = String(shadowVal).trim().toLowerCase();
      if (s === 'none') el.style.boxShadow = 'none';
      else if (s === 'sm') el.style.boxShadow = '0 1px 3px rgba(15,23,42,.12), 0 1px 2px rgba(15,23,42,.06)';
      else if (s === 'md') el.style.boxShadow = '0 4px 12px rgba(15,23,42,.12), 0 2px 4px rgba(15,23,42,.08)';
      else if (s === 'lg') el.style.boxShadow = '0 12px 28px rgba(15,23,42,.18), 0 4px 10px rgba(15,23,42,.08)';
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

    function initRouters() {{
      for (const n of bundle.program.nodes) {{
        const ui = n.kind;
        if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {{
          const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
          const initial = getUiArg(ui, 'initial', 0) || children[0];
          if (initial && !(n.id in activeScreens)) activeScreens[n.id] = initial;
        }}
      }}
    }}

    function isNodeVisible(id, nodeMap, parentMap) {{
      if (isInsideDynamicListTemplate(id, nodeMap, parentMap)) return false;
      let mc = id;
      while (mc) {{
        const mu = nodeMap[mc];
        if (mu?.widget === 'MODAL' && !truthy(sigVal(getUiArg(mu, 'open', 0)))) return false;
        const visArg = getUiArg(mu, 'visible', null);
        if (visArg !== undefined) {{
          const visVal = (typeof visArg === 'string' && (visArg.startsWith('#S') || visArg.startsWith('#C'))) ? sigVal(visArg) : visArg;
          if (!truthy(visVal)) return false;
        }}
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

    function navigateTo(targetId) {{
      for (const n of bundle.program.nodes) {{
        const ui = n.kind;
        if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {{
          const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
          if (children.includes(targetId)) {{
            activeScreens[n.id] = targetId;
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

    function showToast(msg) {{
      const el = document.getElementById('toast');
      el.textContent = msg;
      el.style.display = 'block';
      clearTimeout(window._toastTimer);
      window._toastTimer = setTimeout(() => el.style.display = 'none', 3000);
    }}

    function resolveText(tpl, itemCtx) {{
      let out = String(tpl ?? '');
      out = out.replace(/\{{(#(?:S|C)[A-Za-z0-9_]*)(?:\.([A-Za-z0-9_.]+))?\}}/g, (m, sigId, path) => {{
        if (!(sigId in signals)) return m;
        let cur = signals[sigId];
        if (path) {{
          for (const part of path.split('.')) {{
            if (cur && typeof cur === 'object' && part in cur) cur = cur[part];
            else return '';
          }}
        }}
        return (typeof cur === 'object' && cur !== null) ? JSON.stringify(cur) : String(cur ?? '');
      }});
      if (itemCtx && itemCtx.item !== undefined) {{
        if (itemCtx.item && typeof itemCtx.item === 'object') {{
          for (const [fk, fv] of Object.entries(itemCtx.item)) {{
            out = out.replaceAll('{{item.' + fk + '}}', String(fv ?? ''));
          }}
        }} else {{
          out = out.replaceAll('{{item}}', String(itemCtx.item ?? ''));
        }}
      }}
      return out;
    }}

    function evalExpr(expr, resObj, itemCtx) {{
      if (!expr || !expr.kind) return null;
      const k = expr.kind.expr_kind;
      const v = expr.kind.value;
      if (k === 'int' || k === 'float' || k === 'str' || k === 'bool') return v;
      if (k === 'node_ref') return signals[v];
      if (k === 'ident') {{
        if (v === 'res') return resObj;
        if (v === 'item') return itemCtx?.item;
        if (v === 'index') return itemCtx?.index;
        return null;
      }}
      if (k === 'member') {{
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
        const evArgs = (v.args || []).map(a => (typeof wasmApp !== 'undefined' && wasmApp) ? evalExpr(a, resObj, currentSignals(), itemCtx) : evalExpr(a, resObj, itemCtx));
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

    function recomputeComputedSignals() {{
      if (!bundle?.program?.nodes) return;
      const computed = bundle.program.nodes.filter(n => n.kind?.node_type === 'computed');
      for (let pass = 0; pass < Math.min(computed.length + 1, 8); pass++) {{
        let changed = false;
        for (const n of computed) {{
          const next = evalExpr(n.kind.expr, null, null);
          if (signals[n.id] !== next) {{
            signals[n.id] = next;
            changed = true;
          }}
        }}
        if (!changed) break;
      }}
    }}

    function expandActionList(act, depth) {{
      if (!act || (depth || 0) > 8) return [];
      if (act.action_kind === 'block') {{
        return (act.actions || []).flatMap(a => expandActionList(a, (depth || 0) + 1));
      }}
      if (act.action_kind === 'generic' && act.name === 'RUN') {{
        const actId = act.args?.[0]?.kind?.value;
        const actNode = (bundle?.program?.nodes || []).find(n => n.id === actId && n.kind?.node_type === 'action');
        if (actNode) {{
          return (actNode.kind.actions || []).flatMap(a => expandActionList(a, (depth || 0) + 1));
        }}
        return [];
      }}
      return [act];
    }}

    function updateSignalsUI() {{
      recomputeComputedSignals();
      for (const el of document.querySelectorAll('[data-template]')) {{
        el.textContent = resolveText(el.dataset.template, null);
      }}
    }}

    async function runNodeEvent(ui, evName, itemCtx) {{
      const handlers = (ui.events || []).filter(e => e.event === evName);
      if (!handlers.length) return;
      let needsRender = false;

      for (const handler of handlers) {{
        if (handler.guard && !truthy(evalExpr(handler.guard, null, itemCtx))) continue;
        for (const act of expandActionList(handler.action, 0)) {{
        if (act.action_kind === 'generic') {{
          if (act.name === 'NAV') {{
            const target = act.args?.[0]?.kind?.value;
            if (target) {{
              savePersisted();
              navigateTo(target);
              needsRender = false;
            }}
            continue;
          }}
          if (act.name === 'BEEP') {{ aionBeep(); continue; }}
          if (act.name === 'CLIPBOARD') {{
            const txt = (typeof wasmApp !== 'undefined' && wasmApp) ? evalExpr(act.args?.[0], null, currentSignals(), itemCtx) : evalExpr(act.args?.[0], null, itemCtx);
            aionClipboard(txt);
            continue;
          }}
          if (act.name === 'NOTIFY') {{
            aionNotify(
              resolveText(String(evalExpr(act.args?.[0], null, itemCtx) ?? ''), itemCtx),
              resolveText(String(evalExpr(act.args?.[1], null, itemCtx) ?? ''), itemCtx)
            );
            continue;
          }}
          if (act.name === 'SETAT') {{
            const sigId = act.args?.[0]?.kind?.value;
            const idx = Number(evalExpr(act.args?.[1], null, itemCtx));
            const val = evalExpr(act.args?.[2], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId]) && idx >= 0 && idx < signals[sigId].length) {{
              const cur = [...signals[sigId]];
              cur[idx] = val;
              signals[sigId] = cur;
              recomputeComputedSignals();
              needsRender = true;
            }}
            continue;
          }}
          if (act.name === 'PUSH') {{
            const sigId = act.args?.[0]?.kind?.value;
            const elem = evalExpr(act.args?.[1], null, itemCtx);
            if (sigId) {{
              const cur = Array.isArray(signals[sigId]) ? [...signals[sigId]] : [];
              cur.push(elem);
              signals[sigId] = cur;
              recomputeComputedSignals();
              needsRender = true;
            }}
            continue;
          }}
          if (act.name === 'REMOVE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const target = evalExpr(act.args?.[1], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {{
              const cur = [...signals[sigId]];
              if (typeof target === 'number') cur.splice(target, 1);
              else {{ const idx = cur.indexOf(target); if (idx >= 0) cur.splice(idx, 1); }}
              signals[sigId] = cur;
              recomputeComputedSignals();
              needsRender = true;
            }}
            continue;
          }}
          if (act.name === 'UPDATE_WHERE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, itemCtx);
            const patch = evalExpr(act.args?.[3], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId]) && patch && typeof patch === 'object') {{
              signals[sigId] = signals[sigId].map((el) => {{
                if (el && typeof el === 'object' && el[field] === matchVal) {{
                  return {{ ...el, ...patch }};
                }}
                return el;
              }});
              recomputeComputedSignals();
              needsRender = true;
            }}
            continue;
          }}
          if (act.name === 'REMOVE_WHERE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {{
              signals[sigId] = signals[sigId].filter((el) => !(el && typeof el === 'object' && el[field] === matchVal));
              recomputeComputedSignals();
              needsRender = true;
            }}
            continue;
          }}
        }}
        if (act.action_kind === 'set') {{
          signals[act.signal] = coerceVal(act.signal, evalExpr(act.value, null, itemCtx));
          recomputeComputedSignals();
          needsRender = true;
          continue;
        }}
        if (act.action_kind === 'toast') {{
          showToast(resolveText(String(evalExpr(act.message, null, itemCtx) ?? ''), itemCtx));
          continue;
        }}
        if (act.action_kind === 'call') {{
          const apiNode = bundle.program.nodes.find(n => n.id === act.api)?.kind;
          if (!apiNode) continue;
          const payload = evalExpr(act.payload, null, itemCtx) || {{}};
          const srvNode = bundle.program.nodes.find(n => n.id === apiNode.srv_ref)?.kind;
          const isRemote = srvNode?.node_type === 'srv' && String(srvNode.protocol || '').toUpperCase() === 'REMOTE';
          const headers = {{ 'Content-Type': 'application/json', 'Accept': 'application/json' }};
          let base = (bundle.apiBaseUrl || '').replace(/\/+$/, '');
          if (isRemote) {{
            const urlProp = (srvNode.props || []).find(p => p.key === 'url')?.value;
            if (urlProp) base = String(urlProp).replace(/\/+$/, '');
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
          }}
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
            const resp = await fetch(finalUrl, {{
              method,
              headers,
              body: (method === 'GET' || method === 'DELETE') ? undefined : JSON.stringify(remaining)
            }});
            const data = await resp.json();
            if (!resp.ok) throw new Error(data.error || ('HTTP ' + resp.status));
            if (act.bind) {{
              signals[act.bind.signal] = evalExpr(act.bind.value, data, itemCtx);
              needsRender = true;
            }}
          }} catch (err) {{
            const errHandler = (ui.events || []).find(e => e.event === 'err');
            if (errHandler && errHandler.action.action_kind === 'toast') {{
              showToast(evalExpr(errHandler.action.message, null, itemCtx) || String(err));
            }} else {{
              showToast('Error: ' + err.message);
            }}
            break;
          }}
        }}
        }}
      }}

      if (needsRender) {{
        recomputeComputedSignals();
        savePersisted();
        renderStage();
      }}
    }}

    async function handleNodeClick(ui) {{ return runNodeEvent(ui, 'tap', null); }}

    function renderDynamicNode(tplId, nodeMap, itemCtx) {{
      const ui = nodeMap[tplId];
      if (!ui || ui.node_type !== 'ui') return null;
      if (ui.widget === 'TXT') {{
        const span = document.createElement('span');
        span.style.fontSize = (getUiArg(ui, 'size', 0) ?? 14) + 'px';
        span.style.fontWeight = String(getUiArg(ui, 'weight', 1) ?? 400);
        span.style.color = getUiArg(ui, 'color', 2) ?? '#0F172A';
        if (ui.body?.body_kind === 'text') span.textContent = resolveText(ui.body.value.template, itemCtx);
        return span;
      }}
      if (ui.widget === 'BTN') {{
        const btn = document.createElement('button');
        btn.className = 'aion-btn';
        btn.style.display = 'inline-flex';
        btn.style.alignItems = 'center';
        btn.style.width = (getUiArg(ui, 'w', 0) ?? 90) + 'px';
        btn.style.height = (getUiArg(ui, 'h', 1) ?? 32) + 'px';
        btn.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
        btn.style.background = getUiArg(ui, 'bg', 3) ?? '#2563EB';
        applyBorderStyle(btn, getUiArg(ui, 'border', null));
        applyShadowStyle(btn, getUiArg(ui, 'shadow', null));
        btn.onclick = () => runNodeEvent(ui, 'tap', itemCtx);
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
      div.style.padding = (padY !== undefined ? padY : 8) + 'px ' + (padX !== undefined ? padX : 10) + 'px';
      div.style.background = getUiArg(ui, 'bg', null) ?? '#FFFFFF';
      div.style.borderRadius = (getUiArg(ui, 'r', null) ?? 8) + 'px';
      const bdr = getUiArg(ui, 'border', null);
      if (bdr) applyBorderStyle(div, bdr); else div.style.border = '1px solid #E2E8F0';
      applyShadowStyle(div, getUiArg(ui, 'shadow', null));
      for (const ch of (ui.body?.body_kind === 'children' ? ui.body.value : [])) {{
        const c = renderDynamicNode(ch, nodeMap, itemCtx);
        if (c) div.appendChild(c);
      }}
      return div;
    }}

    function renderStage() {{
      if (typeof recomputeComputedSignals === 'function') recomputeComputedSignals();
      if (window.__aionTicking && ['INPUT', 'SELECT'].includes(document.activeElement?.tagName)) {{
        if (typeof updateSignalsUI === 'function') updateSignalsUI();
        else if (typeof refreshTexts === 'function') refreshTexts();
        return;
      }}
      const stage = document.getElementById('stage');
      const vw = Math.max(320, window.innerWidth);
      const vh = Math.max(480, window.innerHeight);
      const isDesktop = vw >= 900;
      const layout = isDesktop ? bundle.layouts.desktop : bundle.layouts.mobile;
      const vp = layout.viewport;
      const sx = vw / vp.width;
      const sy = vh / vp.height;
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
          el.style.background = resolveColor(getUiArg(ui, 'bg', 3), '#2563EB');
          applyBorderStyle(el, getUiArg(ui, 'border', null));
          applyShadowStyle(el, getUiArg(ui, 'shadow', null));
          el.onclick = () => handleNodeClick(ui);
        }} else if (ui.widget === 'INP') {{
          const isMultiline = hasUiFlag(ui, 'multiline');
          el = document.createElement(isMultiline ? 'textarea' : 'input');
          el.className = 'aion-node aion-inp';
          if (!isMultiline) el.type = String(getUiArg(ui, 'type', null) || 'text');
          else {{ el.style.padding = '8px 12px'; el.style.resize = 'none'; }}
          const boundSig = getUiArg(ui, 'bind', 4);
          el.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
          el.style.background = resolveColor(getUiArg(ui, 'bg', 3), '#FFFFFF');
          const inpColor = resolveColor(getUiArg(ui, 'color', null), null);
          if (inpColor) el.style.color = inpColor;
          applyBorderStyle(el, getUiArg(ui, 'border', null));
          applyShadowStyle(el, getUiArg(ui, 'shadow', null));
          const phColor = resolveColor(getUiArg(ui, 'placeholder_color', null), null);
          if (phColor) el.style.setProperty('--aion-ph', phColor);
          if (ui.body?.body_kind === 'text') el.placeholder = ui.body.value.template;
          if (boundSig) {{
            el.value = signals[boundSig] ?? '';
            el.addEventListener('input', e => {{
              signals[boundSig] = coerceVal(boundSig, e.target.value);
              savePersisted();
              updateSignalsUI();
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
          const offBg = getUiArg(ui, 'off', 2) ?? '#CBD5E1';
          const onBg = getUiArg(ui, 'on', 3) ?? '#2563EB';
          const isOn = boundSig ? truthy(sigVal(boundSig)) : false;
          el = document.createElement('button');
          el.className = 'aion-node';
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
              if (typeof wasmApp !== 'undefined' && wasmApp) wasmApp.set_signal(boundSig, JSON.stringify(nextB));
              else signals[boundSig] = nextB;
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
          const color = getUiArg(ui, 'color', 1) ?? '#0F172A';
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
          if (ui.widget === 'MODAL') el.style.background = 'rgba(15,23,42,.55)';
          if (ui.widget === 'FLEX') {{
            const fBg = resolveColor(getUiArg(ui, 'bg', null), null);
            const fR = getUiArg(ui, 'r', null);
            const fBorder = getUiArg(ui, 'border', null);
            if (fBg) el.style.background = fBg;
            if (fR !== undefined) el.style.borderRadius = fR + 'px';
            if (fBorder) applyBorderStyle(el, fBorder);
            applyShadowStyle(el, getUiArg(ui, 'shadow', null));
            if (isScrollFlex) {{
              el.style.overflow = 'auto';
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
              el.style.display = 'flex';
              const lDir = getUiArg(ui, 'dir', 0);
              el.style.flexDirection = (lDir === 'h' || lDir === 'row') ? 'row' : 'column';
              el.style.alignItems = 'stretch';
              el.style.gap = (getUiArg(ui, 'gap', 1) ?? 8) + 'px';
              const items = Array.isArray(signals[listSig]) ? signals[listSig] : [];
              const tplId = ui.body?.body_kind === 'children' ? ui.body.value[0] : null;
              if (tplId) {{
                items.forEach((item, index) => {{
                  const rowEl = renderDynamicNode(tplId, nodeMap, {{ item, index }});
                  if (rowEl) el.appendChild(rowEl);
                }});
              }}
            }} else if (isStaticScrollList) {{
              scrollContainers.add(id);
            }}
          }}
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
      window.addEventListener('resize', renderStage);
    }})();
  </script>
</body>
</html>
"##
    )
}
=======
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aion_ast::{NodeKind, Program, PropValue};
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
        let mut in_project = true;
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                in_project = trimmed == "[project]";
                continue;
            }
            if !in_project {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                let key = k.trim();
                let raw_val = v.split('#').next().unwrap_or("").trim();
                let val = raw_val.trim_matches('"').trim_matches('\'').to_string();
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

    let expanded_program = aion_ast::expand_components(program)
        .map_err(|diags| format!("component expansion error: {:?}", diags))?;
    let program = &expanded_program;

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

    let reg = crate::build_registry(None).unwrap_or_default();
    let icons = aion_ext::collect_program_icons(program, &reg);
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
    format!(
        r##"<!doctype html>
<html lang="es">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <meta name="aion-version" content="{full_version}" />
  <meta name="aion-sdk" content="{aion_version}" />
  <title>{safe_title}</title>
  <style>
    * {{ box-sizing: border-box; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; scrollbar-width: thin; scrollbar-color: rgba(100,116,139,.35) transparent; }}
    ::-webkit-scrollbar {{ width: 5px; height: 5px; }}
    ::-webkit-scrollbar-track {{ background: transparent; }}
    ::-webkit-scrollbar-thumb {{ background: rgba(100,116,139,.35); border-radius: 999px; }}
    ::-webkit-scrollbar-thumb:hover {{ background: rgba(100,116,139,.55); }}
    html, body {{ margin: 0; padding: 0; width: 100vw; height: 100vh; background: #F8FAFC; overflow: hidden; }}
    #stage {{ position: relative; width: 100vw; height: 100vh; margin: 0; overflow: hidden; }}
    .aion-node {{ position: absolute; display: flex; align-items: center; }}
    .aion-btn {{ border: 0; cursor: pointer; justify-content: center; transition: opacity .15s; }}
    .aion-btn:hover {{ opacity: .9; }}
    .aion-inp {{ border: 1px solid #CBD5E1; padding: 0 12px; color: #0F172A; font-size: 14px; outline: none; }}
    .aion-inp::placeholder {{ color: var(--aion-ph, #94A3B8); }}
    .aion-inp:focus {{ border-color: #2563EB; box-shadow: 0 0 0 2px rgba(37,99,235,.2); }}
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
    let signalTypes = {{}};
    let persistedSet = new Set();
    let activeScreens = {{}};
    const STORAGE_PREFIX = 'aion_state:' + (location.pathname || 'root') + ':';

    function currentSignals() {{
      return JSON.parse(wasmApp.signals_json());
    }}

    function initPersisted() {{
      for (const n of bundle.program.nodes) {{
        if (n.kind?.node_type === 'signal') {{
          signalTypes[n.id] = n.kind.ty;
          if (Boolean(n.kind.persist) && !Boolean(n.kind.sensitive)) {{
            persistedSet.add(n.id);
            try {{
              const raw = localStorage.getItem(STORAGE_PREFIX + n.id);
              if (raw !== null) wasmApp.set_signal(n.id, raw);
            }} catch (_) {{}}
          }}
        }}
      }}
    }}

    function savePersisted() {{
      const sigs = currentSignals();
      for (const id of persistedSet) {{
        try {{ localStorage.setItem(STORAGE_PREFIX + id, JSON.stringify(sigs[id])); }} catch (_) {{}}
      }}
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

    function applyBorderStyle(el, borderVal) {{
      const resolved = resolveColor(borderVal, null);
      if (!resolved) return;
      const s = String(resolved).trim();
      if (!s) return;
      el.style.border = s.startsWith('#') || s.startsWith('rgb') ? ('1px solid ' + s) : s;
      el.style.boxSizing = 'border-box';
    }}

    function applyShadowStyle(el, shadowVal) {{
      if (!shadowVal) return;
      const s = String(shadowVal).trim().toLowerCase();
      if (s === 'none') el.style.boxShadow = 'none';
      else if (s === 'sm') el.style.boxShadow = '0 1px 3px rgba(15,23,42,.12), 0 1px 2px rgba(15,23,42,.06)';
      else if (s === 'md') el.style.boxShadow = '0 4px 12px rgba(15,23,42,.12), 0 2px 4px rgba(15,23,42,.08)';
      else if (s === 'lg') el.style.boxShadow = '0 12px 28px rgba(15,23,42,.18), 0 4px 10px rgba(15,23,42,.08)';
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

    function initRouters() {{
      for (const n of bundle.program.nodes) {{
        const ui = n.kind;
        if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {{
          const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
          const initial = getUiArg(ui, 'initial', 0) || children[0];
          if (initial && !(n.id in activeScreens)) activeScreens[n.id] = initial;
        }}
      }}
    }}

    function isNodeVisible(id, nodeMap, parentMap) {{
      if (isInsideDynamicListTemplate(id, nodeMap, parentMap)) return false;
      let mc = id;
      while (mc) {{
        const mu = nodeMap[mc];
        if (mu?.widget === 'MODAL' && !truthy(sigVal(getUiArg(mu, 'open', 0)))) return false;
        const visArg = getUiArg(mu, 'visible', null);
        if (visArg !== undefined) {{
          const visVal = (typeof visArg === 'string' && (visArg.startsWith('#S') || visArg.startsWith('#C'))) ? sigVal(visArg) : visArg;
          if (!truthy(visVal)) return false;
        }}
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

    function navigateTo(targetId) {{
      for (const n of bundle.program.nodes) {{
        const ui = n.kind;
        if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {{
          const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
          if (children.includes(targetId)) {{
            activeScreens[n.id] = targetId;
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

    function showToast(msg) {{
      const el = document.getElementById('toast');
      el.textContent = msg;
      el.style.display = 'block';
      clearTimeout(window._toastTimer);
      window._toastTimer = setTimeout(() => el.style.display = 'none', 3000);
    }}

    function resolveText(tpl, signals, itemCtx) {{
      let out = wasmApp.resolve_text(tpl);
      if (itemCtx && itemCtx.item !== undefined) {{
        if (itemCtx.item && typeof itemCtx.item === 'object') {{
          for (const [fk, fv] of Object.entries(itemCtx.item)) {{
            out = out.replaceAll('{{item.' + fk + '}}', String(fv ?? ''));
          }}
        }} else {{
          out = out.replaceAll('{{item}}', String(itemCtx.item ?? ''));
        }}
      }}
      return out;
    }}

    function evalExpr(expr, resObj, signals, itemCtx) {{
      if (!expr || !expr.kind) return null;
      const k = expr.kind.expr_kind;
      const v = expr.kind.value;
      if (k === 'int' || k === 'float' || k === 'str' || k === 'bool') return v;
      if (k === 'node_ref') return signals[v];
      if (k === 'ident') {{
        if (v === 'res') return resObj;
        if (v === 'item') return itemCtx?.item;
        if (v === 'index') return itemCtx?.index;
        return null;
      }}
      if (k === 'member') {{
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
        const evArgs = (v.args || []).map(a => (typeof wasmApp !== 'undefined' && wasmApp) ? evalExpr(a, resObj, currentSignals(), itemCtx) : evalExpr(a, resObj, itemCtx));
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
        el.textContent = resolveText(el.dataset.template, sigs, null);
      }}
    }}

    function expandActionList(act, depth) {{
      if (!act || (depth || 0) > 8) return [];
      if (act.action_kind === 'block') {{
        return (act.actions || []).flatMap(a => expandActionList(a, (depth || 0) + 1));
      }}
      if (act.action_kind === 'generic' && act.name === 'RUN') {{
        const actId = act.args?.[0]?.kind?.value;
        const actNode = (bundle?.program?.nodes || []).find(n => n.id === actId && n.kind?.node_type === 'action');
        if (actNode) {{
          return (actNode.kind.actions || []).flatMap(a => expandActionList(a, (depth || 0) + 1));
        }}
        return [];
      }}
      return [act];
    }}

    async function runNodeEvent(ui, evName, itemCtx) {{
      const handlers = (ui.events || []).filter(e => e.event === evName);
      if (!handlers.length) return;
      let needsRender = false;

      for (const handler of handlers) {{
        const signals = currentSignals();
        if (handler.guard && !truthy(evalExpr(handler.guard, null, signals, itemCtx))) continue;
        for (const act of expandActionList(handler.action, 0)) {{
        if (act.action_kind === 'generic') {{
          if (act.name === 'NAV') {{
            const target = act.args?.[0]?.kind?.value;
            if (target) {{
              savePersisted();
              navigateTo(target);
              needsRender = false;
            }}
            continue;
          }}
          if (act.name === 'BEEP') {{ aionBeep(); continue; }}
          if (act.name === 'CLIPBOARD') {{
            const txt = (typeof wasmApp !== 'undefined' && wasmApp) ? evalExpr(act.args?.[0], null, currentSignals(), itemCtx) : evalExpr(act.args?.[0], null, itemCtx);
            aionClipboard(txt);
            continue;
          }}
          if (act.name === 'NOTIFY') {{
            aionNotify(
              resolveText(String(evalExpr(act.args?.[0], null, signals, itemCtx) ?? ''), signals, itemCtx),
              resolveText(String(evalExpr(act.args?.[1], null, signals, itemCtx) ?? ''), signals, itemCtx)
            );
            continue;
          }}
          if (act.name === 'SETAT') {{
            const sigId = act.args?.[0]?.kind?.value;
            const idx = Number(evalExpr(act.args?.[1], null, signals, itemCtx));
            const val = evalExpr(act.args?.[2], null, signals, itemCtx);
            if (sigId && Array.isArray(signals[sigId]) && idx >= 0 && idx < signals[sigId].length) {{
              const cur = [...signals[sigId]];
              cur[idx] = val;
              wasmApp.set_signal(sigId, JSON.stringify(cur));
              needsRender = true;
            }}
            continue;
          }}
          if (act.name === 'PUSH') {{
            const sigId = act.args?.[0]?.kind?.value;
            const elem = evalExpr(act.args?.[1], null, signals, itemCtx);
            if (sigId) {{
              const cur = Array.isArray(signals[sigId]) ? [...signals[sigId]] : [];
              cur.push(elem);
              wasmApp.set_signal(sigId, JSON.stringify(cur));
              needsRender = true;
            }}
            continue;
          }}
          if (act.name === 'REMOVE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const target = evalExpr(act.args?.[1], null, signals, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {{
              const cur = [...signals[sigId]];
              if (typeof target === 'number') cur.splice(target, 1);
              else {{ const idx = cur.indexOf(target); if (idx >= 0) cur.splice(idx, 1); }}
              wasmApp.set_signal(sigId, JSON.stringify(cur));
              needsRender = true;
            }}
            continue;
          }}
          if (act.name === 'UPDATE_WHERE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, signals, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, signals, itemCtx);
            const patch = evalExpr(act.args?.[3], null, signals, itemCtx);
            if (sigId && Array.isArray(signals[sigId]) && patch && typeof patch === 'object') {{
              const cur = signals[sigId].map((el) => {{
                if (el && typeof el === 'object' && el[field] === matchVal) {{
                  return {{ ...el, ...patch }};
                }}
                return el;
              }});
              wasmApp.set_signal(sigId, JSON.stringify(cur));
              needsRender = true;
            }}
            continue;
          }}
          if (act.name === 'REMOVE_WHERE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, signals, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, signals, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {{
              const cur = signals[sigId].filter((el) => !(el && typeof el === 'object' && el[field] === matchVal));
              wasmApp.set_signal(sigId, JSON.stringify(cur));
              needsRender = true;
            }}
            continue;
          }}
        }}
        if (act.action_kind === 'set') {{
          const nextVal = evalExpr(act.value, null, signals, itemCtx);
          wasmApp.set_signal(act.signal, JSON.stringify(nextVal));
          needsRender = true;
          continue;
        }}
        if (act.action_kind === 'toast') {{
          showToast(resolveText(String(evalExpr(act.message, null, signals, itemCtx) ?? ''), signals, itemCtx));
          continue;
        }}
        if (act.action_kind === 'call') {{
          const apiNode = bundle.program.nodes.find(n => n.id === act.api)?.kind;
          if (!apiNode) continue;
          const payload = evalExpr(act.payload, null, signals, itemCtx) || {{}};
          const srvNode = bundle.program.nodes.find(n => n.id === apiNode.srv_ref)?.kind;
          const isRemote = srvNode?.node_type === 'srv' && String(srvNode.protocol || '').toUpperCase() === 'REMOTE';
          const headers = {{ 'Content-Type': 'application/json', 'Accept': 'application/json' }};
          let base = (bundle.apiBaseUrl || '').replace(/\/+$/, '');
          if (isRemote) {{
            const urlProp = (srvNode.props || []).find(p => p.key === 'url')?.value;
            if (urlProp) base = String(urlProp).replace(/\/+$/, '');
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
          }}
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
            const resp = await fetch(finalUrl, {{
              method,
              headers,
              body: (method === 'GET' || method === 'DELETE') ? undefined : JSON.stringify(remaining)
            }});
            const data = await resp.json();
            if (!resp.ok) throw new Error(data.error || ('HTTP ' + resp.status));
            if (act.bind) {{
              const nextVal = evalExpr(act.bind.value, data, currentSignals(), itemCtx);
              wasmApp.set_signal(act.bind.signal, JSON.stringify(nextVal));
              needsRender = true;
            }}
          }} catch (err) {{
            const errHandler = (ui.events || []).find(e => e.event === 'err');
            if (errHandler && errHandler.action.action_kind === 'toast') {{
              showToast(evalExpr(errHandler.action.message, null, signals, itemCtx) || String(err));
            }} else {{
              showToast('Error: ' + err.message);
            }}
            break;
          }}
        }}
        }}
      }}

      if (needsRender) {{
        savePersisted();
        renderStage();
      }}
    }}

    async function handleNodeClick(ui) {{ return runNodeEvent(ui, 'tap', null); }}

    function renderDynamicNode(tplId, nodeMap, signals, itemCtx) {{
      const ui = nodeMap[tplId];
      if (!ui || ui.node_type !== 'ui') return null;
      if (ui.widget === 'TXT') {{
        const span = document.createElement('span');
        span.style.fontSize = (getUiArg(ui, 'size', 0) ?? 14) + 'px';
        span.style.fontWeight = String(getUiArg(ui, 'weight', 1) ?? 400);
        span.style.color = getUiArg(ui, 'color', 2) ?? '#0F172A';
        if (ui.body?.body_kind === 'text') span.textContent = resolveText(ui.body.value.template, signals, itemCtx);
        return span;
      }}
      if (ui.widget === 'BTN') {{
        const btn = document.createElement('button');
        btn.className = 'aion-btn';
        btn.style.display = 'inline-flex';
        btn.style.alignItems = 'center';
        btn.style.width = (getUiArg(ui, 'w', 0) ?? 90) + 'px';
        btn.style.height = (getUiArg(ui, 'h', 1) ?? 32) + 'px';
        btn.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
        btn.style.background = getUiArg(ui, 'bg', 3) ?? '#2563EB';
        applyBorderStyle(btn, getUiArg(ui, 'border', null));
        applyShadowStyle(btn, getUiArg(ui, 'shadow', null));
        btn.onclick = () => runNodeEvent(ui, 'tap', itemCtx);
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
      div.style.padding = (padY !== undefined ? padY : 8) + 'px ' + (padX !== undefined ? padX : 10) + 'px';
      div.style.background = getUiArg(ui, 'bg', null) ?? '#FFFFFF';
      div.style.borderRadius = (getUiArg(ui, 'r', null) ?? 8) + 'px';
      const bdr = getUiArg(ui, 'border', null);
      if (bdr) applyBorderStyle(div, bdr); else div.style.border = '1px solid #E2E8F0';
      applyShadowStyle(div, getUiArg(ui, 'shadow', null));
      for (const ch of (ui.body?.body_kind === 'children' ? ui.body.value : [])) {{
        const c = renderDynamicNode(ch, nodeMap, signals, itemCtx);
        if (c) div.appendChild(c);
      }}
      return div;
    }}

    function renderStage() {{
      if (typeof recomputeComputedSignals === 'function') recomputeComputedSignals();
      if (window.__aionTicking && ['INPUT', 'SELECT'].includes(document.activeElement?.tagName)) {{
        if (typeof updateSignalsUI === 'function') updateSignalsUI();
        else if (typeof refreshTexts === 'function') refreshTexts();
        return;
      }}
      const stage = document.getElementById('stage');
      const w = Math.max(320, window.innerWidth);
      const h = Math.max(480, window.innerHeight);
      const layout = JSON.parse(wasmApp.compute_layout_json(w, h));
      const signals = currentSignals();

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
          el.style.background = resolveColor(getUiArg(ui, 'bg', 3), '#2563EB');
          applyBorderStyle(el, getUiArg(ui, 'border', null));
          applyShadowStyle(el, getUiArg(ui, 'shadow', null));
          el.onclick = () => handleNodeClick(ui);
        }} else if (ui.widget === 'INP') {{
          const isMultiline = hasUiFlag(ui, 'multiline');
          el = document.createElement(isMultiline ? 'textarea' : 'input');
          el.className = 'aion-node aion-inp';
          if (!isMultiline) el.type = String(getUiArg(ui, 'type', null) || 'text');
          else {{ el.style.padding = '8px 12px'; el.style.resize = 'none'; }}
          const boundSig = getUiArg(ui, 'bind', 4);
          el.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
          el.style.background = resolveColor(getUiArg(ui, 'bg', 3), '#FFFFFF');
          const inpColor = resolveColor(getUiArg(ui, 'color', null), null);
          if (inpColor) el.style.color = inpColor;
          applyBorderStyle(el, getUiArg(ui, 'border', null));
          applyShadowStyle(el, getUiArg(ui, 'shadow', null));
          const phColor = resolveColor(getUiArg(ui, 'placeholder_color', null), null);
          if (phColor) el.style.setProperty('--aion-ph', phColor);
          if (ui.body?.body_kind === 'text') el.placeholder = ui.body.value.template;
          if (boundSig) {{
            el.value = signals[boundSig] ?? '';
            el.addEventListener('input', e => {{
              wasmApp.set_signal(boundSig, JSON.stringify(coerceVal(boundSig, e.target.value)));
              savePersisted();
              refreshTexts();
            }});
          }}
        }} else if (ui.widget === 'SEL' || ui.widget === 'SELECT') {{
          el = document.createElement('select');
          el.className = 'aion-node aion-sel';
          const boundSig = getUiArg(ui, 'bind', 4);
          el.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
          el.style.background = resolveColor(getUiArg(ui, 'bg', 3), '#FFFFFF');
          const selColor = resolveColor(getUiArg(ui, 'color', null), null);
          if (selColor) el.style.color = selColor;
          applyBorderStyle(el, getUiArg(ui, 'border', null));
          applyShadowStyle(el, getUiArg(ui, 'shadow', null));
          const opts = extractSelectOptions(ui, signals);
          const curVal = boundSig ? String(signals[boundSig] ?? '') : '';
          for (const o of opts) {{
            const optEl = document.createElement('option');
            optEl.value = o.value;
            optEl.textContent = resolveText(o.label, signals, null);
            if (o.value === curVal) optEl.selected = true;
            el.appendChild(optEl);
          }}
          el.addEventListener('change', async e => {{
            if (boundSig) {{
              wasmApp.set_signal(boundSig, JSON.stringify(coerceVal(boundSig, e.target.value)));
              savePersisted();
            }}
            await runNodeEvent(ui, 'change', null);
            await runNodeEvent(ui, 'tap', null);
            renderStage();
          }});
        }} else if (ui.widget === 'SW' || ui.widget === 'SWITCH') {{
          const boundSig = getUiArg(ui, 'bind', 4);
          const offBg = getUiArg(ui, 'off', 2) ?? '#CBD5E1';
          const onBg = getUiArg(ui, 'on', 3) ?? '#2563EB';
          const isOn = boundSig ? truthy(sigVal(boundSig)) : false;
          el = document.createElement('button');
          el.className = 'aion-node';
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
              if (typeof wasmApp !== 'undefined' && wasmApp) wasmApp.set_signal(boundSig, JSON.stringify(nextB));
              else signals[boundSig] = nextB;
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
          const color = getUiArg(ui, 'color', 1) ?? '#0F172A';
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
          if (ui.widget === 'MODAL') el.style.background = 'rgba(15,23,42,.55)';
          if (ui.widget === 'FLEX') {{
            const fBg = resolveColor(getUiArg(ui, 'bg', null), null);
            const fR = getUiArg(ui, 'r', null);
            const fBorder = getUiArg(ui, 'border', null);
            if (fBg) el.style.background = fBg;
            if (fR !== undefined) el.style.borderRadius = fR + 'px';
            if (fBorder) applyBorderStyle(el, fBorder);
            applyShadowStyle(el, getUiArg(ui, 'shadow', null));
            if (isScrollFlex) {{
              el.style.overflow = 'auto';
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
              el.style.display = 'flex';
              const lDir = getUiArg(ui, 'dir', 0);
              el.style.flexDirection = (lDir === 'h' || lDir === 'row') ? 'row' : 'column';
              el.style.alignItems = 'stretch';
              el.style.gap = (getUiArg(ui, 'gap', 1) ?? 8) + 'px';
              const items = Array.isArray(signals[listSig]) ? signals[listSig] : [];
              const tplId = ui.body?.body_kind === 'children' ? ui.body.value[0] : null;
              if (tplId) {{
                items.forEach((item, index) => {{
                  const rowEl = renderDynamicNode(tplId, nodeMap, signals, {{ item, index }});
                  if (rowEl) el.appendChild(rowEl);
                }});
              }}
            }} else if (isStaticScrollList) {{
              scrollContainers.add(id);
            }}
          }}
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
      window.addEventListener('resize', renderStage);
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
    format!(
        r##"<!doctype html>
<html lang="es">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <meta name="aion-version" content="{full_version}" />
  <meta name="aion-sdk" content="{aion_version}" />
  <title>{safe_title}</title>
  <style>
    * {{ box-sizing: border-box; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; scrollbar-width: thin; scrollbar-color: rgba(100,116,139,.35) transparent; }}
    ::-webkit-scrollbar {{ width: 5px; height: 5px; }}
    ::-webkit-scrollbar-track {{ background: transparent; }}
    ::-webkit-scrollbar-thumb {{ background: rgba(100,116,139,.35); border-radius: 999px; }}
    ::-webkit-scrollbar-thumb:hover {{ background: rgba(100,116,139,.55); }}
    html, body {{ margin: 0; padding: 0; width: 100vw; height: 100vh; background: #F8FAFC; overflow: hidden; }}
    #stage {{ position: relative; width: 100vw; height: 100vh; margin: 0; overflow: hidden; }}
    .aion-node {{ position: absolute; display: flex; align-items: center; }}
    .aion-btn {{ border: 0; cursor: pointer; justify-content: center; transition: opacity .15s; }}
    .aion-btn:hover {{ opacity: .9; }}
    .aion-inp {{ border: 1px solid #CBD5E1; padding: 0 12px; color: #0F172A; font-size: 14px; outline: none; }}
    .aion-inp::placeholder {{ color: var(--aion-ph, #94A3B8); }}
    .aion-inp:focus {{ border-color: #2563EB; box-shadow: 0 0 0 2px rgba(37,99,235,.2); }}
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
    let activeScreens = {{}};
    const STORAGE_PREFIX = 'aion_state:' + (location.pathname || 'root') + ':';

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

    function savePersisted() {{
      for (const id of persistedSet) {{
        try {{ localStorage.setItem(STORAGE_PREFIX + id, JSON.stringify(signals[id])); }} catch (_) {{}}
      }}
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

    function applyBorderStyle(el, borderVal) {{
      const resolved = resolveColor(borderVal, null);
      if (!resolved) return;
      const s = String(resolved).trim();
      if (!s) return;
      el.style.border = s.startsWith('#') || s.startsWith('rgb') ? ('1px solid ' + s) : s;
      el.style.boxSizing = 'border-box';
    }}

    function applyShadowStyle(el, shadowVal) {{
      if (!shadowVal) return;
      const s = String(shadowVal).trim().toLowerCase();
      if (s === 'none') el.style.boxShadow = 'none';
      else if (s === 'sm') el.style.boxShadow = '0 1px 3px rgba(15,23,42,.12), 0 1px 2px rgba(15,23,42,.06)';
      else if (s === 'md') el.style.boxShadow = '0 4px 12px rgba(15,23,42,.12), 0 2px 4px rgba(15,23,42,.08)';
      else if (s === 'lg') el.style.boxShadow = '0 12px 28px rgba(15,23,42,.18), 0 4px 10px rgba(15,23,42,.08)';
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

    function initRouters() {{
      for (const n of bundle.program.nodes) {{
        const ui = n.kind;
        if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {{
          const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
          const initial = getUiArg(ui, 'initial', 0) || children[0];
          if (initial && !(n.id in activeScreens)) activeScreens[n.id] = initial;
        }}
      }}
    }}

    function isNodeVisible(id, nodeMap, parentMap) {{
      if (isInsideDynamicListTemplate(id, nodeMap, parentMap)) return false;
      let mc = id;
      while (mc) {{
        const mu = nodeMap[mc];
        if (mu?.widget === 'MODAL' && !truthy(sigVal(getUiArg(mu, 'open', 0)))) return false;
        const visArg = getUiArg(mu, 'visible', null);
        if (visArg !== undefined) {{
          const visVal = (typeof visArg === 'string' && (visArg.startsWith('#S') || visArg.startsWith('#C'))) ? sigVal(visArg) : visArg;
          if (!truthy(visVal)) return false;
        }}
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

    function navigateTo(targetId) {{
      for (const n of bundle.program.nodes) {{
        const ui = n.kind;
        if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {{
          const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
          if (children.includes(targetId)) {{
            activeScreens[n.id] = targetId;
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

    function showToast(msg) {{
      const el = document.getElementById('toast');
      el.textContent = msg;
      el.style.display = 'block';
      clearTimeout(window._toastTimer);
      window._toastTimer = setTimeout(() => el.style.display = 'none', 3000);
    }}

    function resolveText(tpl, itemCtx) {{
      let out = String(tpl ?? '');
      out = out.replace(/\{{(#(?:S|C)[A-Za-z0-9_]*)(?:\.([A-Za-z0-9_.]+))?\}}/g, (m, sigId, path) => {{
        if (!(sigId in signals)) return m;
        let cur = signals[sigId];
        if (path) {{
          for (const part of path.split('.')) {{
            if (cur && typeof cur === 'object' && part in cur) cur = cur[part];
            else return '';
          }}
        }}
        return (typeof cur === 'object' && cur !== null) ? JSON.stringify(cur) : String(cur ?? '');
      }});
      if (itemCtx && itemCtx.item !== undefined) {{
        if (itemCtx.item && typeof itemCtx.item === 'object') {{
          for (const [fk, fv] of Object.entries(itemCtx.item)) {{
            out = out.replaceAll('{{item.' + fk + '}}', String(fv ?? ''));
          }}
        }} else {{
          out = out.replaceAll('{{item}}', String(itemCtx.item ?? ''));
        }}
      }}
      return out;
    }}

    function evalExpr(expr, resObj, itemCtx) {{
      if (!expr || !expr.kind) return null;
      const k = expr.kind.expr_kind;
      const v = expr.kind.value;
      if (k === 'int' || k === 'float' || k === 'str' || k === 'bool') return v;
      if (k === 'node_ref') return signals[v];
      if (k === 'ident') {{
        if (v === 'res') return resObj;
        if (v === 'item') return itemCtx?.item;
        if (v === 'index') return itemCtx?.index;
        return null;
      }}
      if (k === 'member') {{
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
        const evArgs = (v.args || []).map(a => (typeof wasmApp !== 'undefined' && wasmApp) ? evalExpr(a, resObj, currentSignals(), itemCtx) : evalExpr(a, resObj, itemCtx));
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

    function recomputeComputedSignals() {{
      if (!bundle?.program?.nodes) return;
      const computed = bundle.program.nodes.filter(n => n.kind?.node_type === 'computed');
      for (let pass = 0; pass < Math.min(computed.length + 1, 8); pass++) {{
        let changed = false;
        for (const n of computed) {{
          const next = evalExpr(n.kind.expr, null, null);
          if (signals[n.id] !== next) {{
            signals[n.id] = next;
            changed = true;
          }}
        }}
        if (!changed) break;
      }}
    }}

    function expandActionList(act, depth) {{
      if (!act || (depth || 0) > 8) return [];
      if (act.action_kind === 'block') {{
        return (act.actions || []).flatMap(a => expandActionList(a, (depth || 0) + 1));
      }}
      if (act.action_kind === 'generic' && act.name === 'RUN') {{
        const actId = act.args?.[0]?.kind?.value;
        const actNode = (bundle?.program?.nodes || []).find(n => n.id === actId && n.kind?.node_type === 'action');
        if (actNode) {{
          return (actNode.kind.actions || []).flatMap(a => expandActionList(a, (depth || 0) + 1));
        }}
        return [];
      }}
      return [act];
    }}

    function updateSignalsUI() {{
      recomputeComputedSignals();
      for (const el of document.querySelectorAll('[data-template]')) {{
        el.textContent = resolveText(el.dataset.template, null);
      }}
    }}

    async function runNodeEvent(ui, evName, itemCtx) {{
      const handlers = (ui.events || []).filter(e => e.event === evName);
      if (!handlers.length) return;
      let needsRender = false;

      for (const handler of handlers) {{
        if (handler.guard && !truthy(evalExpr(handler.guard, null, itemCtx))) continue;
        for (const act of expandActionList(handler.action, 0)) {{
        if (act.action_kind === 'generic') {{
          if (act.name === 'NAV') {{
            const target = act.args?.[0]?.kind?.value;
            if (target) {{
              savePersisted();
              navigateTo(target);
              needsRender = false;
            }}
            continue;
          }}
          if (act.name === 'BEEP') {{ aionBeep(); continue; }}
          if (act.name === 'CLIPBOARD') {{
            const txt = (typeof wasmApp !== 'undefined' && wasmApp) ? evalExpr(act.args?.[0], null, currentSignals(), itemCtx) : evalExpr(act.args?.[0], null, itemCtx);
            aionClipboard(txt);
            continue;
          }}
          if (act.name === 'NOTIFY') {{
            aionNotify(
              resolveText(String(evalExpr(act.args?.[0], null, itemCtx) ?? ''), itemCtx),
              resolveText(String(evalExpr(act.args?.[1], null, itemCtx) ?? ''), itemCtx)
            );
            continue;
          }}
          if (act.name === 'SETAT') {{
            const sigId = act.args?.[0]?.kind?.value;
            const idx = Number(evalExpr(act.args?.[1], null, itemCtx));
            const val = evalExpr(act.args?.[2], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId]) && idx >= 0 && idx < signals[sigId].length) {{
              const cur = [...signals[sigId]];
              cur[idx] = val;
              signals[sigId] = cur;
              recomputeComputedSignals();
              needsRender = true;
            }}
            continue;
          }}
          if (act.name === 'PUSH') {{
            const sigId = act.args?.[0]?.kind?.value;
            const elem = evalExpr(act.args?.[1], null, itemCtx);
            if (sigId) {{
              const cur = Array.isArray(signals[sigId]) ? [...signals[sigId]] : [];
              cur.push(elem);
              signals[sigId] = cur;
              recomputeComputedSignals();
              needsRender = true;
            }}
            continue;
          }}
          if (act.name === 'REMOVE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const target = evalExpr(act.args?.[1], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {{
              const cur = [...signals[sigId]];
              if (typeof target === 'number') cur.splice(target, 1);
              else {{ const idx = cur.indexOf(target); if (idx >= 0) cur.splice(idx, 1); }}
              signals[sigId] = cur;
              recomputeComputedSignals();
              needsRender = true;
            }}
            continue;
          }}
          if (act.name === 'UPDATE_WHERE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, itemCtx);
            const patch = evalExpr(act.args?.[3], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId]) && patch && typeof patch === 'object') {{
              signals[sigId] = signals[sigId].map((el) => {{
                if (el && typeof el === 'object' && el[field] === matchVal) {{
                  return {{ ...el, ...patch }};
                }}
                return el;
              }});
              recomputeComputedSignals();
              needsRender = true;
            }}
            continue;
          }}
          if (act.name === 'REMOVE_WHERE') {{
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {{
              signals[sigId] = signals[sigId].filter((el) => !(el && typeof el === 'object' && el[field] === matchVal));
              recomputeComputedSignals();
              needsRender = true;
            }}
            continue;
          }}
        }}
        if (act.action_kind === 'set') {{
          signals[act.signal] = coerceVal(act.signal, evalExpr(act.value, null, itemCtx));
          recomputeComputedSignals();
          needsRender = true;
          continue;
        }}
        if (act.action_kind === 'toast') {{
          showToast(resolveText(String(evalExpr(act.message, null, itemCtx) ?? ''), itemCtx));
          continue;
        }}
        if (act.action_kind === 'call') {{
          const apiNode = bundle.program.nodes.find(n => n.id === act.api)?.kind;
          if (!apiNode) continue;
          const payload = evalExpr(act.payload, null, itemCtx) || {{}};
          const srvNode = bundle.program.nodes.find(n => n.id === apiNode.srv_ref)?.kind;
          const isRemote = srvNode?.node_type === 'srv' && String(srvNode.protocol || '').toUpperCase() === 'REMOTE';
          const headers = {{ 'Content-Type': 'application/json', 'Accept': 'application/json' }};
          let base = (bundle.apiBaseUrl || '').replace(/\/+$/, '');
          if (isRemote) {{
            const urlProp = (srvNode.props || []).find(p => p.key === 'url')?.value;
            if (urlProp) base = String(urlProp).replace(/\/+$/, '');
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
          }}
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
            const resp = await fetch(finalUrl, {{
              method,
              headers,
              body: (method === 'GET' || method === 'DELETE') ? undefined : JSON.stringify(remaining)
            }});
            const data = await resp.json();
            if (!resp.ok) throw new Error(data.error || ('HTTP ' + resp.status));
            if (act.bind) {{
              signals[act.bind.signal] = evalExpr(act.bind.value, data, itemCtx);
              needsRender = true;
            }}
          }} catch (err) {{
            const errHandler = (ui.events || []).find(e => e.event === 'err');
            if (errHandler && errHandler.action.action_kind === 'toast') {{
              showToast(evalExpr(errHandler.action.message, null, itemCtx) || String(err));
            }} else {{
              showToast('Error: ' + err.message);
            }}
            break;
          }}
        }}
        }}
      }}

      if (needsRender) {{
        recomputeComputedSignals();
        savePersisted();
        renderStage();
      }}
    }}

    async function handleNodeClick(ui) {{ return runNodeEvent(ui, 'tap', null); }}

    function renderDynamicNode(tplId, nodeMap, itemCtx) {{
      const ui = nodeMap[tplId];
      if (!ui || ui.node_type !== 'ui') return null;
      if (ui.widget === 'TXT') {{
        const span = document.createElement('span');
        span.style.fontSize = (getUiArg(ui, 'size', 0) ?? 14) + 'px';
        span.style.fontWeight = String(getUiArg(ui, 'weight', 1) ?? 400);
        span.style.color = getUiArg(ui, 'color', 2) ?? '#0F172A';
        if (ui.body?.body_kind === 'text') span.textContent = resolveText(ui.body.value.template, itemCtx);
        return span;
      }}
      if (ui.widget === 'BTN') {{
        const btn = document.createElement('button');
        btn.className = 'aion-btn';
        btn.style.display = 'inline-flex';
        btn.style.alignItems = 'center';
        btn.style.width = (getUiArg(ui, 'w', 0) ?? 90) + 'px';
        btn.style.height = (getUiArg(ui, 'h', 1) ?? 32) + 'px';
        btn.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
        btn.style.background = getUiArg(ui, 'bg', 3) ?? '#2563EB';
        applyBorderStyle(btn, getUiArg(ui, 'border', null));
        applyShadowStyle(btn, getUiArg(ui, 'shadow', null));
        btn.onclick = () => runNodeEvent(ui, 'tap', itemCtx);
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
      div.style.padding = (padY !== undefined ? padY : 8) + 'px ' + (padX !== undefined ? padX : 10) + 'px';
      div.style.background = getUiArg(ui, 'bg', null) ?? '#FFFFFF';
      div.style.borderRadius = (getUiArg(ui, 'r', null) ?? 8) + 'px';
      const bdr = getUiArg(ui, 'border', null);
      if (bdr) applyBorderStyle(div, bdr); else div.style.border = '1px solid #E2E8F0';
      applyShadowStyle(div, getUiArg(ui, 'shadow', null));
      for (const ch of (ui.body?.body_kind === 'children' ? ui.body.value : [])) {{
        const c = renderDynamicNode(ch, nodeMap, itemCtx);
        if (c) div.appendChild(c);
      }}
      return div;
    }}

    function renderStage() {{
      if (typeof recomputeComputedSignals === 'function') recomputeComputedSignals();
      if (window.__aionTicking && ['INPUT', 'SELECT'].includes(document.activeElement?.tagName)) {{
        if (typeof updateSignalsUI === 'function') updateSignalsUI();
        else if (typeof refreshTexts === 'function') refreshTexts();
        return;
      }}
      const stage = document.getElementById('stage');
      const vw = Math.max(320, window.innerWidth);
      const vh = Math.max(480, window.innerHeight);
      const isDesktop = vw >= 900;
      const layout = isDesktop ? bundle.layouts.desktop : bundle.layouts.mobile;
      const vp = layout.viewport;
      const sx = vw / vp.width;
      const sy = vh / vp.height;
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
          el.style.background = resolveColor(getUiArg(ui, 'bg', 3), '#2563EB');
          applyBorderStyle(el, getUiArg(ui, 'border', null));
          applyShadowStyle(el, getUiArg(ui, 'shadow', null));
          el.onclick = () => handleNodeClick(ui);
        }} else if (ui.widget === 'INP') {{
          const isMultiline = hasUiFlag(ui, 'multiline');
          el = document.createElement(isMultiline ? 'textarea' : 'input');
          el.className = 'aion-node aion-inp';
          if (!isMultiline) el.type = String(getUiArg(ui, 'type', null) || 'text');
          else {{ el.style.padding = '8px 12px'; el.style.resize = 'none'; }}
          const boundSig = getUiArg(ui, 'bind', 4);
          el.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
          el.style.background = resolveColor(getUiArg(ui, 'bg', 3), '#FFFFFF');
          const inpColor = resolveColor(getUiArg(ui, 'color', null), null);
          if (inpColor) el.style.color = inpColor;
          applyBorderStyle(el, getUiArg(ui, 'border', null));
          applyShadowStyle(el, getUiArg(ui, 'shadow', null));
          const phColor = resolveColor(getUiArg(ui, 'placeholder_color', null), null);
          if (phColor) el.style.setProperty('--aion-ph', phColor);
          if (ui.body?.body_kind === 'text') el.placeholder = ui.body.value.template;
          if (boundSig) {{
            el.value = signals[boundSig] ?? '';
            el.addEventListener('input', e => {{
              signals[boundSig] = coerceVal(boundSig, e.target.value);
              savePersisted();
              updateSignalsUI();
            }});
          }}
        }} else if (ui.widget === 'SEL' || ui.widget === 'SELECT') {{
          el = document.createElement('select');
          el.className = 'aion-node aion-sel';
          const boundSig = getUiArg(ui, 'bind', 4);
          el.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
          el.style.background = resolveColor(getUiArg(ui, 'bg', 3), '#FFFFFF');
          const selColor = resolveColor(getUiArg(ui, 'color', null), null);
          if (selColor) el.style.color = selColor;
          applyBorderStyle(el, getUiArg(ui, 'border', null));
          applyShadowStyle(el, getUiArg(ui, 'shadow', null));
          const opts = extractSelectOptions(ui);
          const curVal = boundSig ? String(signals[boundSig] ?? '') : '';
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
              savePersisted();
            }}
            await runNodeEvent(ui, 'change', null);
            await runNodeEvent(ui, 'tap', null);
            renderStage();
          }});
        }} else if (ui.widget === 'SW' || ui.widget === 'SWITCH') {{
          const boundSig = getUiArg(ui, 'bind', 4);
          const offBg = getUiArg(ui, 'off', 2) ?? '#CBD5E1';
          const onBg = getUiArg(ui, 'on', 3) ?? '#2563EB';
          const isOn = boundSig ? truthy(sigVal(boundSig)) : false;
          el = document.createElement('button');
          el.className = 'aion-node';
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
              if (typeof wasmApp !== 'undefined' && wasmApp) wasmApp.set_signal(boundSig, JSON.stringify(nextB));
              else signals[boundSig] = nextB;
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
          const color = getUiArg(ui, 'color', 1) ?? '#0F172A';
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
          if (ui.widget === 'MODAL') el.style.background = 'rgba(15,23,42,.55)';
          if (ui.widget === 'FLEX') {{
            const fBg = resolveColor(getUiArg(ui, 'bg', null), null);
            const fR = getUiArg(ui, 'r', null);
            const fBorder = getUiArg(ui, 'border', null);
            if (fBg) el.style.background = fBg;
            if (fR !== undefined) el.style.borderRadius = fR + 'px';
            if (fBorder) applyBorderStyle(el, fBorder);
            applyShadowStyle(el, getUiArg(ui, 'shadow', null));
            if (isScrollFlex) {{
              el.style.overflow = 'auto';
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
              el.style.display = 'flex';
              const lDir = getUiArg(ui, 'dir', 0);
              el.style.flexDirection = (lDir === 'h' || lDir === 'row') ? 'row' : 'column';
              el.style.alignItems = 'stretch';
              el.style.gap = (getUiArg(ui, 'gap', 1) ?? 8) + 'px';
              const items = Array.isArray(signals[listSig]) ? signals[listSig] : [];
              const tplId = ui.body?.body_kind === 'children' ? ui.body.value[0] : null;
              if (tplId) {{
                items.forEach((item, index) => {{
                  const rowEl = renderDynamicNode(tplId, nodeMap, {{ item, index }});
                  if (rowEl) el.appendChild(rowEl);
                }});
              }}
            }} else if (isStaticScrollList) {{
              scrollContainers.add(id);
            }}
          }}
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
      window.addEventListener('resize', renderStage);
    }})();
  </script>
</body>
</html>
"##
    )
}
>>>>>>> 5f1bc0f21ce799cb0f8afc52593a55ca128324b2
