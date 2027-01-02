pub mod chunks;
mod prod_html;
pub(crate) mod pwa;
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

/// Configuration for authenticated deferred modules (`[deferred_modules]` in `aion.toml`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeferredModuleEntryConfig {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeferredModulesConfig {
    /// Endpoint template for fetching chunks (e.g. `"/api/aion/modules/{module}"`).
    pub base_url: Option<String>,
    /// Delivery policy per target: `"remote"` (default) or `"embedded"`.
    pub web: Option<String>,
    pub desktop: Option<String>,
    pub mobile: Option<String>,
    /// Dynamic HTTP headers with reactive signal interpolation (e.g. `"Bearer {#S_token}"`).
    pub headers: BTreeMap<String, String>,
    /// Optional module entries mirrored/declared in `aion.toml` (`[deferred_modules.entries]`).
    pub entries: BTreeMap<String, DeferredModuleEntryConfig>,
}

impl DeferredModulesConfig {
    pub fn effective_base_url(&self) -> String {
        self.base_url
            .clone()
            .unwrap_or_else(|| "/api/aion/modules/{module}".to_string())
    }

    pub fn policy_for(&self, target: &str) -> &str {
        match target {
            "web" => self.web.as_deref().unwrap_or("remote"),
            "desktop" => self.desktop.as_deref().unwrap_or("remote"),
            "mobile" | "android" | "ios" => self.mobile.as_deref().unwrap_or("remote"),
            _ => "remote",
        }
    }
}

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
    pub adaptive_icon_background: Option<String>,
    pub adaptive_icon_foreground: Option<String>,
    pub adaptive_icon_monochrome: Option<String>,
    pub web_icon: Option<String>,
    pub short_name: Option<String>,
    pub theme_color: Option<String>,
    pub background_color: Option<String>,
    pub client_env: BTreeMap<String, String>,
    pub lang: Option<String>,
    pub routing: Option<String>,
    pub source_map: bool,
    pub i18n: BTreeMap<String, String>,
    pub deferred_modules: DeferredModulesConfig,
    /// Per-plugin configuration sections (`[ext.<name>]` in `aion.toml`).
    pub ext_config: BTreeMap<String, BTreeMap<String, String>>,
}

fn parse_inline_deferred_entry(raw: &str) -> Option<DeferredModuleEntryConfig> {
    let trimmed = raw.trim();
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut path = String::new();
        let mut entry = None;
        let mut depends = Vec::new();
        // Split top-level key = value pairs (respecting [...] brackets and quotes)
        let mut parts = Vec::new();
        let mut cur = String::new();
        let mut bracket_depth = 0usize;
        let mut in_quote = false;
        for ch in inner.chars() {
            match ch {
                '"' => {
                    in_quote = !in_quote;
                    cur.push(ch);
                }
                '[' if !in_quote => {
                    bracket_depth += 1;
                    cur.push(ch);
                }
                ']' if !in_quote => {
                    bracket_depth = bracket_depth.saturating_sub(1);
                    cur.push(ch);
                }
                ',' if !in_quote && bracket_depth == 0 => {
                    parts.push(std::mem::take(&mut cur));
                }
                _ => cur.push(ch),
            }
        }
        if !cur.trim().is_empty() {
            parts.push(cur);
        }
        for part in parts {
            if let Some((k, v)) = part.split_once('=') {
                let key = k.trim();
                let val = v.trim();
                match key {
                    "path" => path = val.trim_matches('"').trim_matches('\'').to_string(),
                    "entry" => {
                        let e = val.trim_matches('"').trim_matches('\'').to_string();
                        if !e.is_empty() {
                            entry = Some(e);
                        }
                    }
                    "depends" => {
                        let arr = val.trim().trim_start_matches('[').trim_end_matches(']');
                        for item in arr.split(',') {
                            let s = item.trim().trim_matches('"').trim_matches('\'').trim();
                            if !s.is_empty() {
                                depends.push(s.to_string());
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if !path.is_empty() {
            return Some(DeferredModuleEntryConfig { path, entry, depends });
        }
        None
    } else {
        let p = trimmed.trim_matches('"').trim_matches('\'').to_string();
        if p.is_empty() {
            None
        } else {
            Some(DeferredModuleEntryConfig {
                path: p,
                entry: None,
                depends: Vec::new(),
            })
        }
    }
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
                // Strip trailing comments only outside quotes (preserve `#S_token` / `#N_scr_*` inside quotes!)
                let raw_val = strip_toml_comment_outside_quotes(v).trim();
                let val = raw_val.trim_matches('"').trim_matches('\'').to_string();
                if section == "client_env" || section == "firebase" {
                    meta.client_env.insert(key.to_string(), val);
                    continue;
                }
                if section == "i18n" {
                    meta.i18n.insert(key.to_string(), val);
                    continue;
                }
                if section == "deferred_modules" {
                    match key {
                        "base_url" => meta.deferred_modules.base_url = Some(val),
                        "web" => meta.deferred_modules.web = Some(val),
                        "desktop" => meta.deferred_modules.desktop = Some(val),
                        "mobile" => meta.deferred_modules.mobile = Some(val),
                        _ => {}
                    }
                    continue;
                }
                if section == "deferred_modules.headers" {
                    meta.deferred_modules.headers.insert(key.to_string(), val);
                    continue;
                }
                if section == "deferred_modules.entries" {
                    if let Some(entry_cfg) = parse_inline_deferred_entry(raw_val) {
                        meta.deferred_modules
                            .entries
                            .insert(key.to_string(), entry_cfg);
                    }
                    continue;
                }
                if let Some(ext_name) = section.strip_prefix("ext.") {
                    let ext_key = ext_name.trim();
                    if !ext_key.is_empty() {
                        meta.ext_config
                            .entry(ext_key.to_string())
                            .or_default()
                            .insert(key.to_string(), val);
                    }
                    continue;
                }
                if section == "desktop" && key == "icon" {
                    if meta.icon.is_none() {
                        meta.icon = Some(val);
                    }
                    continue;
                }
                if section == "web" {
                    match key {
                        "icon" => meta.web_icon = Some(val),
                        "short_name" => meta.short_name = Some(val),
                        "theme_color" => meta.theme_color = Some(val),
                        "background_color" => meta.background_color = Some(val),
                        "lang" => meta.lang = Some(val),
                        "routing" => meta.routing = Some(val),
                        "source_map" => meta.source_map = val == "true",
                        _ => {}
                    }
                    continue;
                }
                if section != "project" {
                    continue;
                }
                match key {
                    "name" => meta.name = Some(val),
                    "short_name" => {
                        if meta.short_name.is_none() {
                            meta.short_name = Some(val);
                        }
                    }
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
                    "adaptive_icon_background" => meta.adaptive_icon_background = Some(val),
                    "adaptive_icon_foreground" => meta.adaptive_icon_foreground = Some(val),
                    "adaptive_icon_monochrome" => meta.adaptive_icon_monochrome = Some(val),
                    "theme_color" => {
                        if meta.theme_color.is_none() {
                            meta.theme_color = Some(val);
                        }
                    }
                    "background_color" => {
                        if meta.background_color.is_none() {
                            meta.background_color = Some(val);
                        }
                    }
                    "lang" => meta.lang = Some(val),
                    "routing" => meta.routing = Some(val),
                    "source_map" => meta.source_map = val == "true",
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

    /// Returns the `[ext.<name>]` config table matching a module ID like `aion/firebase-analytics`
    /// (checking full ID, package name, and snake_case package name).
    pub fn ext_config_for(&self, module_id: &str) -> Option<&BTreeMap<String, String>> {
        if let Some(cfg) = self.ext_config.get(module_id) {
            return Some(cfg);
        }
        let pkg = module_id.split_once('/').map(|(_, p)| p).unwrap_or(module_id);
        if let Some(cfg) = self.ext_config.get(pkg) {
            return Some(cfg);
        }
        let snake = pkg.replace('-', "_");
        self.ext_config.get(&snake)
    }

    /// Returns `[client_env]` merged with uppercased `[ext.<name>]` entries (`<NAME>_<KEY>`)
    /// without overriding explicit `[client_env]` values.
    pub fn merged_client_env(&self) -> BTreeMap<String, String> {
        let mut merged = self.client_env.clone();
        for (ext_name, kv) in &self.ext_config {
            let prefix = ext_name.to_ascii_uppercase().replace(['-', '.'], "_");
            for (k, v) in kv {
                let env_key = format!(
                    "{prefix}_{}",
                    k.to_ascii_uppercase().replace(['-', '.'], "_")
                );
                merged.entry(env_key).or_insert_with(|| v.clone());
            }
        }
        merged
    }
}

fn strip_toml_comment_outside_quotes(s: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    for (idx, ch) in s.char_indices() {
        match ch {
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_double && !in_single => return &s[..idx],
            _ => {}
        }
    }
    s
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
    #[serde(default)]
    pub project_dir: Option<PathBuf>,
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
            project_dir: None,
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
    pub runtime_js_path: String,
    pub runtime_css_path: String,
    pub bundle_json_path: String,
    pub version_json_path: String,
    pub proto_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wasm_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wasm_size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest_json_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modules_dir: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub module_chunks: Vec<String>,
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
    let project_dir = opts.project_dir.as_deref().unwrap_or(Path::new("."));
    let project_meta = ProjectMeta::load_from_dir(project_dir);
    let merged_client_env = project_meta.merged_client_env();
    let is_deferred = chunks::has_deferred_modules(program);
    let public_dir = if is_deferred {
        opts.out_dir.join("public")
    } else {
        opts.out_dir.clone()
    };
    fs::create_dir_all(&public_dir)
        .map_err(|e| format!("failed to create {}: {e}", public_dir.display()))?;

    let (
        bundle_json,
        bundle_filename,
        manifest_json_path,
        modules_dir_str,
        module_chunk_paths,
        extra_bytes,
    ) = if is_deferred {
        let split = chunks::split_lowered_program(
            program,
            &signal_store,
            &mobile_layout,
            &desktop_layout,
            &reg,
            Some(&public_dir),
            &full_version,
            opts.release,
        )?;

        let mut core_signals = serde_json::Map::new();
        for n in &split.core_program.nodes {
            if matches!(n.kind, NodeKind::Signal(_) | NodeKind::Computed(_)) {
                if let Some(val) = signal_store.get(&n.id) {
                    core_signals.insert(
                        n.id.as_str().to_string(),
                        serde_json::to_value(val).unwrap_or(serde_json::Value::Null),
                    );
                }
            }
        }
        let core_icons = aion_ext::collect_program_icons(&split.core_program, &reg);
        let core_ext_plugins = collect_web_ext_plugins(&split.core_program, &reg, &public_dir)?;
        let core_mobile_layout = chunks::filter_layout_tree(&mobile_layout, &split.core_ids);
        let core_desktop_layout = chunks::filter_layout_tree(&desktop_layout, &split.core_ids);

        let placeholder_manifest = chunks::build_deferred_manifest(
            &opts.app_name,
            &full_version,
            &split.build_hash,
            "core.bundle.json",
            "",
            &project_meta,
            &split.chunks,
            None,
        );

        let core_payload = json!({
            "appName": opts.app_name,
            "version": opts.version_name,
            "buildNumber": opts.build_number,
            "fullVersion": full_version,
            "aionVersion": opts.aion_version,
            "buildHash": split.build_hash,
            "mode": if opts.release { "release" } else { "debug" },
            "apiBaseUrl": api_base_url,
            "program": split.core_program,
            "signals": core_signals,
            "icons": core_icons,
            "extPlugins": core_ext_plugins,
            "clientEnv": merged_client_env,
            "extConfig": project_meta.ext_config,
            "lang": project_meta.lang.clone().unwrap_or_else(|| "en".to_string()),
            "routing": if project_meta.routing.as_deref() == Some("history") { "history" } else { "hash" },
            "i18n": project_meta.i18n,
            "sourceMap": if !opts.release || project_meta.source_map { source_map_table(&split.core_program) } else { serde_json::Value::Null },
            "layouts": {
                "mobile": core_mobile_layout,
                "desktop": core_desktop_layout,
            },
            "deferred": placeholder_manifest,
            "proto": generate_proto3(&split.core_program),
        });

        let core_json = if opts.release {
            serde_json::to_string(&core_payload).unwrap()
        } else {
            serde_json::to_string_pretty(&core_payload).unwrap()
        };
        let core_sha256 = chunks::sha256_prefixed(core_json.as_bytes());
        let manifest_val = chunks::build_deferred_manifest(
            &opts.app_name,
            &full_version,
            &split.build_hash,
            "core.bundle.json",
            &core_sha256,
            &project_meta,
            &split.chunks,
            None,
        );
        let manifest_json = serde_json::to_string_pretty(&manifest_val).unwrap();

        let modules_dir = opts.out_dir.join("modules");
        fs::create_dir_all(&modules_dir)
            .map_err(|e| format!("failed to create {}: {e}", modules_dir.display()))?;

        let pub_manifest_path = public_dir.join("manifest.json");
        let priv_manifest_path = modules_dir.join("manifest.json");
        fs::write(&pub_manifest_path, &manifest_json)
            .map_err(|e| format!("write public/manifest.json: {e}"))?;
        fs::write(&priv_manifest_path, &manifest_json)
            .map_err(|e| format!("write modules/manifest.json: {e}"))?;

        let mut chunk_paths = Vec::new();
        let mut chunks_bytes = manifest_json.len() as u64;
        for (mod_name, chunk) in &split.chunks {
            let chunk_path = modules_dir.join(format!("{mod_name}.chunk.json"));
            fs::write(&chunk_path, &chunk.payload_json)
                .map_err(|e| format!("write modules/{mod_name}.chunk.json: {e}"))?;
            chunks_bytes += chunk.size_bytes as u64;
            chunk_paths.push(chunk_path.display().to_string());
        }

        (
            core_json,
            "core.bundle.json",
            Some(pub_manifest_path.display().to_string()),
            Some(modules_dir.display().to_string()),
            chunk_paths,
            chunks_bytes,
        )
    } else {
        let icons = aion_ext::collect_program_icons(program, &reg);
        let ext_plugins = collect_web_ext_plugins(program, &reg, &public_dir)?;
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
            "clientEnv": merged_client_env,
            "extConfig": project_meta.ext_config,
            "lang": project_meta.lang.clone().unwrap_or_else(|| "en".to_string()),
            "routing": if project_meta.routing.as_deref() == Some("history") { "history" } else { "hash" },
            "i18n": project_meta.i18n,
            "sourceMap": if !opts.release || project_meta.source_map { source_map_table(program) } else { serde_json::Value::Null },
            "layouts": {
                "mobile": mobile_layout,
                "desktop": desktop_layout,
            },
            "proto": proto,
        });
        let json_str = if opts.release {
            serde_json::to_string(&bundle_payload).unwrap()
        } else {
            serde_json::to_string_pretty(&bundle_payload).unwrap()
        };
        (json_str, "aion_bundle.json", None, None, Vec::new(), 0u64)
    };

    let version_payload = json!({
        "appName": opts.app_name,
        "version": opts.version_name,
        "buildNumber": opts.build_number,
        "fullVersion": full_version,
        "aionVersion": opts.aion_version,
    });
    let version_json = serde_json::to_string_pretty(&version_payload).unwrap();

    let bundle_json_path = public_dir.join(bundle_filename);
    let version_json_path = public_dir.join("version.json");
    let proto_path = public_dir.join("schema.proto");
    let index_html_path = public_dir.join("index.html");
    let runtime_js_path = public_dir.join("aion_runtime.js");
    let runtime_css_path = public_dir.join("aion_runtime.css");

    fs::write(&bundle_json_path, &bundle_json)
        .map_err(|e| format!("write {bundle_filename}: {e}"))?;
    fs::write(&version_json_path, &version_json)
        .map_err(|e| format!("write version.json: {e}"))?;
    fs::write(&proto_path, &proto).map_err(|e| format!("write schema.proto: {e}"))?;

    let mut runtime_js = build_runtime_js(opts.wasm, &full_version, &cache_tag, opts.release);
    if is_deferred {
        runtime_js = runtime_js.replace("./aion_bundle.json?v=", "./core.bundle.json?v=");
    }
    let runtime_css = web_runtime_core_css();
    fs::write(&runtime_js_path, &runtime_js)
        .map_err(|e| format!("write aion_runtime.js: {e}"))?;
    fs::write(&runtime_css_path, runtime_css)
        .map_err(|e| format!("write aion_runtime.css: {e}"))?;

    let (html, wasm_path, wasm_size_bytes) = if opts.wasm {
        let (wp, wsize) = compile_wasm_runtime(&public_dir, opts.release)?;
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

    let lang_attr = project_meta
        .lang
        .as_deref()
        .filter(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or("en");
    let html = html.replacen("<html lang=\"en\">", &format!("<html lang=\"{lang_attr}\">"), 1);
    let (theme_fallback, bg_fallback) = extract_theme_pwa_colors(program);
    let html = apply_pwa_assets(
        project_dir,
        &public_dir,
        &opts.app_name,
        &cache_tag,
        &project_meta,
        theme_fallback.as_deref(),
        bg_fallback.as_deref(),
        html,
    );
    fs::write(&index_html_path, &html).map_err(|e| format!("write index.html: {e}"))?;

    let total_size_bytes = bundle_json.len() as u64
        + version_json.len() as u64
        + proto.len() as u64
        + html.len() as u64
        + runtime_js.len() as u64
        + runtime_css.len() as u64
        + wasm_size_bytes.unwrap_or(0)
        + extra_bytes;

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
        runtime_js_path: runtime_js_path.display().to_string(),
        runtime_css_path: runtime_css_path.display().to_string(),
        bundle_json_path: bundle_json_path.display().to_string(),
        version_json_path: version_json_path.display().to_string(),
        proto_path: proto_path.display().to_string(),
        wasm_path,
        wasm_size_bytes,
        manifest_json_path,
        modules_dir: modules_dir_str,
        module_chunks: module_chunk_paths,
        total_size_bytes,
    })
}

#[cfg(test)]
pub(crate) fn generate_prod_html_for_test(app_name: &str, full_version: &str, aion_version: &str) -> String {
    generate_prod_index_html(app_name, full_version, full_version, aion_version)
}

#[cfg(test)]
pub(crate) fn generate_wasm_html_for_test(app_name: &str, full_version: &str, aion_version: &str) -> String {
    generate_wasm_index_html(app_name, full_version, full_version, aion_version)
}

/// Extracts optional `(theme_color, background_color)` fallback hex colors from `#THEME`.
fn extract_theme_pwa_colors(program: &Program) -> (Option<String>, Option<String>) {
    let mut theme_color: Option<String> = None;
    let mut bg_color: Option<String> = None;
    let mut accent_color: Option<String> = None;
    let mut surface_color: Option<String> = None;
    for node in &program.nodes {
        if let NodeKind::Theme(theme) = &node.kind {
            for tok in &theme.tokens {
                let val = tok.light.trim();
                if !pwa::is_valid_css_hex_color(val) {
                    continue;
                }
                match tok.name.as_str() {
                    "primary" if theme_color.is_none() => theme_color = Some(val.to_string()),
                    "accent" if accent_color.is_none() => accent_color = Some(val.to_string()),
                    "bg" | "background" if bg_color.is_none() => bg_color = Some(val.to_string()),
                    "surface" if surface_color.is_none() => surface_color = Some(val.to_string()),
                    _ => {}
                }
            }
        }
    }
    (theme_color.or(accent_color), bg_color.or(surface_color))
}

/// Lightweight `node_id -> source line` table used by the runtime error hook.
fn source_map_table(program: &Program) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    for n in &program.nodes {
        if matches!(n.kind, NodeKind::Ui(_) | NodeKind::Action(_)) && n.span.line > 0 {
            m.insert(n.id.as_str().to_string(), json!(n.span.line));
        }
    }
    serde_json::Value::Object(m)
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
            if matches!(entry.manifest.id.as_str(), "aion/offline" | "aion/ws") {
                out.insert(
                    ext.alias.clone(),
                    json!({
                        "moduleId": entry.manifest.id,
                        "version": entry.manifest.ver,
                        "builtin": true,
                        "entry": serde_json::Value::Null,
                        "wasmUrl": serde_json::Value::Null,
                        "clientWasm": false,
                        "dependencies": {},
                    }),
                );
            }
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

pub(crate) const AION_FAVICON_DATA_URI: &str =
    include_str!("../templates/web_runtime/favicon.txt");

pub(crate) fn web_runtime_core_css() -> &'static str {
    include_str!("../templates/web_runtime/core.css")
}

pub(crate) fn web_runtime_core_js() -> &'static str {
    include_str!("../templates/web_runtime/core.js")
}

pub(crate) fn web_runtime_adapter_prod_js() -> &'static str {
    include_str!("../templates/web_runtime/adapter_prod.js")
}

pub(crate) fn web_runtime_adapter_wasm_js() -> &'static str {
    include_str!("../templates/web_runtime/adapter_wasm.js")
}

/// Light, regex/URL-safe whitespace and standalone comment stripping for `--release` builds.
pub(crate) fn minify_js_light(src: &str) -> String {
    let mut out = String::with_capacity(src.len() * 3 / 4);
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        out.push_str(trimmed);
        out.push('\n');
    }
    out
}

/// Assembles the standalone `aion_runtime.js` from the single shared core + ext runtime + target adapter.
pub(crate) fn build_runtime_js(
    wasm: bool,
    full_version: &str,
    cache_tag: &str,
    release: bool,
) -> String {
    let adapter = if wasm {
        web_runtime_adapter_wasm_js()
    } else {
        web_runtime_adapter_prod_js()
    }
    .replace("__AION_FULL_VERSION__", full_version)
    .replace("__AION_CACHE_TAG__", cache_tag);
    let combined = format!(
        "{}\n{}\n{}",
        web_runtime_core_js(),
        client_ext_runtime_js(),
        adapter
    );
    if release {
        minify_js_light(&combined)
    } else {
        combined
    }
}

pub(crate) fn client_ext_runtime_js() -> &'static str {
    include_str!("../templates/web_runtime/ext_runtime.js")
}

fn extract_port(program: &Program) -> Option<u16> {
    crate::codegen_util::extract_srv_port(program)
}
