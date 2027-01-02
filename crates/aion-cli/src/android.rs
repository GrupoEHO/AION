use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aion_ast::{NodeKind, Program};
use aion_ext::ExtRegistry;
use aion_runtime_net::generate_proto3;
use aion_runtime_ui::{compute_layout, SignalStore, Viewport};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Default)]
struct AndroidPluginBundle {
    min_sdk: u32,
    permissions: Vec<String>,
    removed_permissions: Vec<String>,
    features: Vec<(String, bool)>,
    dependencies: Vec<String>,
    gradle_plugins: Vec<String>,
    config_files: Vec<PathBuf>,
    widget_classes: BTreeMap<String, String>,
    service_classes: BTreeMap<String, String>,
    receivers: Vec<String>,
    sqlite_aliases: Vec<String>,
    offline_aliases: Vec<String>,
    source_files: Vec<PathBuf>,
}

const AD_ID_PERMISSION: &str = "com.google.android.gms.permission.AD_ID";

fn resolve_ext_config_override(
    ext_cfg: Option<&BTreeMap<String, String>>,
    cfg_filename: &str,
    project_root: &Path,
) -> Option<PathBuf> {
    let table = ext_cfg?;
    let normalized = cfg_filename
        .to_ascii_lowercase()
        .replace(['-', '.'], "_");
    let candidate = table
        .get(&normalized)
        .or_else(|| table.get("config_file"))?;
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = PathBuf::from(trimmed);
    let resolved = if path.is_absolute() {
        path
    } else {
        project_root.join(path)
    };
    if resolved.is_file() {
        Some(resolved)
    } else {
        None
    }
}

fn collect_android_ext_plugins(
    program: &Program,
    reg: &ExtRegistry,
    needs_dev_net: bool,
    project_root: &Path,
    project_meta: &crate::web_build::ProjectMeta,
) -> Result<AndroidPluginBundle, String> {
    let mut out = AndroidPluginBundle {
        min_sdk: 24,
        ..Default::default()
    };
    let caps = aion_ir::LoweredProgram::for_ui_target(program)
        .map(|l| l.capabilities)
        .unwrap_or_default();
    let mut seen_perms: BTreeSet<String> = BTreeSet::new();
    let mut seen_removed_perms: BTreeSet<String> = BTreeSet::new();
    let mut add_perm = |p: &str| {
        if !seen_removed_perms.contains(p) && seen_perms.insert(p.to_string()) {
            out.permissions.push(p.to_string());
        }
    };
    if caps.uses_network || needs_dev_net {
        add_perm("android.permission.INTERNET");
    }
    if caps.uses_vibration {
        add_perm("android.permission.VIBRATE");
    }
    if caps.uses_notifications {
        add_perm("android.permission.POST_NOTIFICATIONS");
    }
    let mut seen_features: BTreeSet<String> = BTreeSet::new();
    let mut seen_deps: BTreeSet<String> = BTreeSet::new();
    let mut seen_gradle_plugins: BTreeSet<String> = BTreeSet::new();
    let mut seen_config_files: BTreeSet<String> = BTreeSet::new();
    let mut seen_receivers: BTreeSet<String> = BTreeSet::new();

    for node in &program.nodes {
        if let NodeKind::Ext(ext) = &node.kind {
            if ext.module_id == "aion/sqlite" {
                out.sqlite_aliases.push(ext.alias.clone());
            }
            if ext.module_id == "aion/offline" {
                out.offline_aliases.push(ext.alias.clone());
            }
            let ext_cfg = project_meta.ext_config_for(&ext.module_id);
            let disable_ad_id = ext_cfg
                .and_then(|t| t.get("collect_ad_id"))
                .is_some_and(|v| {
                    let lv = v.trim().to_ascii_lowercase();
                    lv == "false" || lv == "0"
                });
            if disable_ad_id && seen_removed_perms.insert(AD_ID_PERMISSION.to_string()) {
                out.removed_permissions.push(AD_ID_PERMISSION.to_string());
                out.permissions.retain(|p| p != AD_ID_PERMISSION);
                seen_perms.remove(AD_ID_PERMISSION);
            }
            if let Some(entry) = reg.resolve_entry(&ext.module_id, &ext.version_req) {
                if let Some(android) = &entry.manifest.android {
                    if let Some(msdk) = android.min_sdk {
                        out.min_sdk = out.min_sdk.max(msdk);
                    }
                    for perm in &android.permissions {
                        if seen_removed_perms.contains(perm) {
                            continue;
                        }
                        if seen_perms.insert(perm.clone()) {
                            out.permissions.push(perm.clone());
                        }
                    }
                    for feat in &android.features {
                        if seen_features.insert(feat.name.clone()) {
                            out.features.push((feat.name.clone(), feat.required));
                        }
                    }
                    for dep in &android.dependencies {
                        if seen_deps.insert(dep.clone()) {
                            out.dependencies.push(dep.clone());
                        }
                    }
                    for gp in &android.gradle_plugins {
                        let (gp_id, _) = parse_gradle_plugin(gp);
                        if seen_gradle_plugins.insert(gp_id.to_string()) {
                            out.gradle_plugins.push(gp.clone());
                        }
                    }
                    for cfg in &android.config_files {
                        if seen_config_files.insert(cfg.clone()) {
                            if let Some(override_cfg) =
                                resolve_ext_config_override(ext_cfg, cfg, project_root)
                            {
                                out.config_files.push(override_cfg);
                                continue;
                            }
                            let proj_cfg = project_root.join(cfg);
                            let cwd_cfg = PathBuf::from(cfg);
                            if proj_cfg.is_file() {
                                out.config_files.push(proj_cfg);
                            } else if cwd_cfg.is_file() {
                                out.config_files.push(cwd_cfg);
                            } else if let Some(root_dir) = entry.backend.plugin_root_dir() {
                                let plugin_cfg = root_dir.join(cfg);
                                if plugin_cfg.is_file() {
                                    out.config_files.push(plugin_cfg);
                                }
                            }
                        }
                    }
                    for (wname, class_name) in &android.widget_classes {
                        out.widget_classes
                            .insert(format!("{}.{wname}", ext.alias), class_name.clone());
                    }
                    for (key, class_name) in &android.service_classes {
                        if key == "default" {
                            out.service_classes
                                .insert(ext.alias.clone(), class_name.clone());
                        } else {
                            out.service_classes
                                .insert(format!("{}.{key}", ext.alias), class_name.clone());
                        }
                    }
                    for rcv in &android.receivers {
                        if seen_receivers.insert(rcv.clone()) {
                            out.receivers.push(rcv.clone());
                        }
                    }
                    if let Some(root_dir) = entry.backend.plugin_root_dir() {
                        for rel in &android.sources {
                            let full = root_dir.join(rel);
                            if !full.is_file() {
                                return Err(format!(
                                    "android plugin `{}` is missing source file `{}`",
                                    entry.manifest.id,
                                    full.display()
                                ));
                            }
                            out.source_files.push(full);
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

fn extract_java_package(source: &str) -> Option<String> {
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("package ") {
            let pkg = rest.trim_end_matches(';').trim();
            if !pkg.is_empty() {
                return Some(pkg.to_string());
            }
        }
    }
    None
}

fn generate_aion_ext_host_java() -> &'static str {
    r#"package dev.aion.ext;

import android.app.Activity;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Stable host contract implemented by AION's MainActivity and passed to
 * external native Android #EXT UI widgets via `public static View create(AionExtHost host)`.
 */
public interface AionExtHost {
    Activity getActivity();
    void emitEvent(String eventName, JSONObject payload);
    Object getSignal(String signalId);
    void setSignal(String signalId, Object value);
    void addSignalListener(Runnable listener);
    void requestPermission(String permission, Runnable onGranted, Runnable onDenied);
    void showToast(String message);
    float getScale();
    JSONArray getArgs();
    JSONObject getUiNode();
    String getClientEnv(String key);
}
"#
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AndroidBuildOptions {
    pub app_id: String,
    pub app_name: String,
    pub version_code: u32,
    pub version_name: String,
    pub api_base_url: Option<String>,
    pub out_dir: PathBuf,
    pub debug: bool,
    #[serde(default)]
    pub apk: bool,
    #[serde(default)]
    pub dev_server_url: Option<String>,
    pub generate_only: bool,
    pub keystore: Option<PathBuf>,
    pub keystore_pass: Option<String>,
    pub key_alias: Option<String>,
    pub key_pass: Option<String>,
    #[serde(default)]
    pub ext_dir: Option<PathBuf>,
    #[serde(default)]
    pub project_dir: Option<PathBuf>,
}

impl Default for AndroidBuildOptions {
    fn default() -> Self {
        Self {
            app_id: "com.aion.app".to_string(),
            app_name: "AION App".to_string(),
            version_code: 1,
            version_name: "0.1.0".to_string(),
            api_base_url: None,
            out_dir: PathBuf::from("build/android"),
            debug: false,
            apk: false,
            dev_server_url: None,
            generate_only: false,
            keystore: None,
            keystore_pass: None,
            key_alias: None,
            key_pass: None,
            ext_dir: None,
            project_dir: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AndroidBuildResult {
    pub ok: bool,
    pub app_id: String,
    pub app_name: String,
    pub version_code: u32,
    pub version_name: String,
    pub project_dir: String,
    pub bundle_json_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aab_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aab_size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apk_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apk_size_bytes: Option<u64>,
    pub mode: String,
}

/// Builds the `aion_bundle.json` payload for the Android runtime (used by both static builds
/// and live Hot Reload / Hot Restart in `aion dev android`).
pub fn build_android_bundle_payload(
    program: &Program,
    api_base_url: Option<&str>,
    dev_server_url: Option<&str>,
    ext_dir: Option<&Path>,
) -> Result<serde_json::Value, String> {
    let reg = crate::build_registry_with_ext_dir(None, ext_dir).unwrap_or_default();
    let project_root = Path::new(".");
    let project_meta = crate::web_build::ProjectMeta::load_from_dir(project_root);
    let needs_dev_net = api_base_url.is_some() || dev_server_url.is_some();
    let plugin_bundle =
        collect_android_ext_plugins(program, &reg, needs_dev_net, project_root, &project_meta)?;
    build_android_bundle_payload_with_plugins(
        program,
        api_base_url,
        dev_server_url,
        &reg,
        &plugin_bundle,
        &project_meta,
    )
}

fn build_android_bundle_payload_with_plugins(
    program: &Program,
    api_base_url: Option<&str>,
    dev_server_url: Option<&str>,
    reg: &ExtRegistry,
    plugin_bundle: &AndroidPluginBundle,
    project_meta: &crate::web_build::ProjectMeta,
) -> Result<serde_json::Value, String> {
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
    let layout = compute_layout(program, Viewport::MOBILE, Some(&signal_store))
        .map_err(|e| format!("layout error: {e}"))?;
    let proto = generate_proto3(program);
    let default_port = extract_port(program).unwrap_or(8080);
    let api_base_url = api_base_url
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("http://10.0.2.2:{default_port}"));
    let icons = aion_ext::collect_program_icons(program, reg);
    let use_remote_deferred = crate::web_build::chunks::has_deferred_modules(program)
        && project_meta.deferred_modules.policy_for("mobile") != "embedded";

    let (final_program_json, final_signals, final_layout, build_hash_opt, deferred_manifest_opt) =
        if use_remote_deferred {
            let desktop_layout = compute_layout(program, Viewport::DESKTOP, Some(&signal_store))
                .unwrap_or_else(|_| layout.clone());
            let split = crate::web_build::chunks::split_lowered_program(
                program,
                &signal_store,
                &layout,
                &desktop_layout,
                reg,
                None,
                &project_meta.full_version(),
                true,
            )?;
            let mut core_sigs = serde_json::Map::new();
            for n in &split.core_program.nodes {
                if matches!(n.kind, NodeKind::Signal(_) | NodeKind::Computed(_)) {
                    if let Some(val) = signal_store.get(&n.id) {
                        core_sigs.insert(
                            n.id.as_str().to_string(),
                            serde_json::to_value(val).unwrap_or(serde_json::Value::Null),
                        );
                    }
                }
            }
            let core_layout =
                crate::web_build::chunks::filter_layout_tree(&layout, &split.core_ids);
            let manifest = crate::web_build::chunks::build_deferred_manifest(
                project_meta.name.as_deref().unwrap_or("AION App"),
                &project_meta.full_version(),
                &split.build_hash,
                "aion_bundle.json",
                "",
                &project_meta,
                &split.chunks,
                dev_server_url.map(|_| "/__aion/modules/{module}"),
            );
            (
                crate::native_args::native_program_json(&split.core_program),
                core_sigs,
                core_layout,
                Some(split.build_hash),
                Some(manifest),
            )
        } else {
            (
                crate::native_args::native_program_json(program),
                initial_signals,
                layout,
                None,
                None,
            )
        };

    let mut obj = json!({
        "apiBaseUrl": api_base_url,
        "program": final_program_json,
        "signals": final_signals,
        "icons": icons,
        "extWidgets": plugin_bundle.widget_classes,
        "extServices": plugin_bundle.service_classes,
        "sqliteAliases": plugin_bundle.sqlite_aliases,
        "offlineAliases": plugin_bundle.offline_aliases,
        "clientEnv": project_meta.merged_client_env(),
        "extConfig": project_meta.ext_config,
        "lang": project_meta.lang.clone().unwrap_or_else(|| "en".to_string()),
        "i18n": project_meta.i18n,
        "layout": final_layout,
        "proto": proto,
    });
    if let Some(bh) = build_hash_opt {
        obj["buildHash"] = json!(bh);
    }
    if let Some(dm) = deferred_manifest_opt {
        obj["deferred"] = dm;
    }
    if let Some(dev_url) = dev_server_url {
        obj["devServerUrl"] = json!(dev_url);
    }
    Ok(obj)
}

fn parse_properties(path: &std::path::Path) -> Option<std::collections::HashMap<String, String>> {
    let text = fs::read_to_string(path).ok()?;
    let mut m = std::collections::HashMap::new();
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = l.split_once('=') {
            m.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    Some(m)
}

/// Fills missing signing fields (explicit flags win): env vars, then `key.properties` in the
/// output dir / its parents / cwd (also under `android/`), then `~/.aion/signing/<app_id>.properties`
/// and `~/.aion/signing.properties`. Relative `storeFile` resolves against the properties file.
fn resolve_signing(opts: &AndroidBuildOptions) -> AndroidBuildOptions {
    let mut o = opts.clone();
    if o.keystore.is_some() {
        return o;
    }
    if let Ok(ks) = std::env::var("AION_KEYSTORE") {
        o.keystore = Some(PathBuf::from(ks));
        o.keystore_pass = o.keystore_pass.or_else(|| std::env::var("AION_KEYSTORE_PASS").ok());
        o.key_alias = o.key_alias.or_else(|| std::env::var("AION_KEY_ALIAS").ok());
        o.key_pass = o.key_pass.or_else(|| std::env::var("AION_KEY_PASS").ok());
    } else {
        let mut candidates: Vec<PathBuf> = Vec::new();
        let base = fs::canonicalize(&o.out_dir).unwrap_or_else(|_| o.out_dir.clone());
        let mut dirs: Vec<PathBuf> = base.ancestors().map(|p| p.to_path_buf()).collect();
        if let Ok(cwd) = std::env::current_dir() {
            dirs.push(cwd);
        }
        for d in dirs {
            candidates.push(d.join("key.properties"));
            candidates.push(d.join("android/key.properties"));
        }
        if let Ok(home) = std::env::var("HOME") {
            let h = PathBuf::from(home).join(".aion");
            candidates.push(h.join("signing").join(format!("{}.properties", o.app_id)));
            candidates.push(h.join("signing.properties"));
        }
        for c in candidates {
            if let Some(m) = parse_properties(&c) {
                if let Some(sf) = m.get("storeFile") {
                    let mut p = PathBuf::from(sf);
                    if p.is_relative() {
                        p = c.parent().unwrap_or(std::path::Path::new(".")).join(p);
                    }
                    if !p.is_file() {
                        continue;
                    }
                    o.keystore = Some(p);
                    o.keystore_pass = o.keystore_pass.or_else(|| m.get("storePassword").cloned());
                    o.key_alias = o.key_alias.or_else(|| m.get("keyAlias").cloned());
                    o.key_pass = o.key_pass.or_else(|| m.get("keyPassword").cloned());
                    eprintln!("aion: signing with keystore from {}", c.display());
                    break;
                }
            }
        }
    }
    if o.keystore.is_some() && o.key_pass.is_none() {
        o.key_pass = o.keystore_pass.clone();
    }
    o
}

/// Generates a self-contained native Android project for `program` and compiles an
/// Android App Bundle (`.aab`) via Gradle (`:app:bundleRelease` or `:app:bundleDebug`).
pub fn build_android_aab(
    program: &Program,
    opts: &AndroidBuildOptions,
) -> Result<AndroidBuildResult, String> {
    validate_app_id(&opts.app_id)?;
    let resolved_opts = resolve_signing(opts);
    let opts = &resolved_opts;
    if !opts.debug && !opts.generate_only && opts.keystore.is_none() {
        return Err(
            "release build has no signing key (Google Play rejects unsigned bundles). Provide \
             --keystore/--keystore-pass/--key-alias/--key-pass, env AION_KEYSTORE, AION_KEYSTORE_PASS, \
             AION_KEY_ALIAS, AION_KEY_PASS, or a `key.properties` (storeFile, storePassword, keyAlias, \
             keyPassword) in the project dir, or ~/.aion/signing/<app_id>.properties"
                .to_string(),
        );
    }
    if opts.keystore.is_some() && !(opts.keystore_pass.is_some() && opts.key_alias.is_some()) {
        return Err("incomplete signing config: keystore needs password and key alias".to_string());
    }

    let project_dir = &opts.out_dir;
    let app_dir = project_dir.join("app");
    let pkg_rel_path = opts.app_id.replace('.', "/");
    let java_dir = app_dir.join("src/main/java").join(&pkg_rel_path);
    let assets_dir = app_dir.join("src/main/assets");

    fs::create_dir_all(&java_dir)
        .map_err(|e| format!("failed to create {}: {e}", java_dir.display()))?;
    fs::create_dir_all(&assets_dir)
        .map_err(|e| format!("failed to create {}: {e}", assets_dir.display()))?;

    // 1. Precompute mobile (390x844) Taffy layout + Signals + AST + .proto bundle.
    let reg = crate::build_registry_with_ext_dir(None, opts.ext_dir.as_deref()).unwrap_or_default();
    let project_root = opts.project_dir.as_deref().unwrap_or(Path::new("."));
    let project_meta = crate::web_build::ProjectMeta::load_from_dir(project_root);
    let needs_dev_net = opts.api_base_url.is_some() || opts.dev_server_url.is_some();
    let plugin_bundle =
        collect_android_ext_plugins(program, &reg, needs_dev_net, project_root, &project_meta)?;
    let bundle_payload = build_android_bundle_payload_with_plugins(
        program,
        opts.api_base_url.as_deref(),
        opts.dev_server_url.as_deref(),
        &reg,
        &plugin_bundle,
        &project_meta,
    )?;
    let bundle_json_path = assets_dir.join("aion_bundle.json");
    fs::write(
        &bundle_json_path,
        serde_json::to_string_pretty(&bundle_payload).unwrap(),
    )
    .map_err(|e| format!("write aion_bundle.json: {e}"))?;

    // Copy AionExtHost interface + external native Android #EXT plugin sources.
    let java_src_root = app_dir.join("src/main/java");
    let ext_host_dir = java_src_root.join("dev/aion/ext");
    fs::create_dir_all(&ext_host_dir)
        .map_err(|e| format!("failed to create {}: {e}", ext_host_dir.display()))?;
    fs::write(
        ext_host_dir.join("AionExtHost.java"),
        generate_aion_ext_host_java(),
    )
    .map_err(|e| format!("write AionExtHost.java: {e}"))?;

    for src_path in &plugin_bundle.source_files {
        let src_text = fs::read_to_string(src_path)
            .map_err(|e| format!("read {}: {e}", src_path.display()))?;
        let pkg_rel = extract_java_package(&src_text)
            .map(|p| p.replace('.', "/"))
            .unwrap_or_else(|| "dev/aion/ext".to_string());
        let file_name = src_path
            .file_name()
            .ok_or_else(|| format!("invalid plugin source path {}", src_path.display()))?;
        let dest_dir = java_src_root.join(pkg_rel);
        fs::create_dir_all(&dest_dir)
            .map_err(|e| format!("create {}: {e}", dest_dir.display()))?;
        fs::write(dest_dir.join(file_name), src_text)
            .map_err(|e| format!("write plugin source {}: {e}", dest_dir.display()))?;
    }
    for cfg_path in &plugin_bundle.config_files {
        if let Some(fname) = cfg_path.file_name() {
            fs::copy(cfg_path, app_dir.join(fname))
                .map_err(|e| format!("copy android config {}: {e}", cfg_path.display()))?;
        }
    }

    // 2. Write Gradle project files.
    let sdk_dir = detect_android_sdk();
    if let Some(ref sdk) = sdk_dir {
        let escaped = sdk.display().to_string().replace('\\', "\\\\");
        fs::write(
            project_dir.join("local.properties"),
            format!("sdk.dir={escaped}\n"),
        )
        .map_err(|e| format!("write local.properties: {e}"))?;
    }

    fs::write(
        project_dir.join("settings.gradle.kts"),
        generate_settings_gradle(&opts.app_name, &plugin_bundle),
    )
    .map_err(|e| format!("write settings.gradle.kts: {e}"))?;

    fs::write(
        project_dir.join("build.gradle.kts"),
        "// Generated by AION compiler\n",
    )
    .map_err(|e| format!("write build.gradle.kts: {e}"))?;

    fs::write(
        project_dir.join("gradle.properties"),
        "org.gradle.jvmargs=-Xmx2048m -Dfile.encoding=UTF-8\n",
    )
    .map_err(|e| format!("write gradle.properties: {e}"))?;

    fs::write(
        app_dir.join("build.gradle.kts"),
        generate_app_build_gradle(opts, &plugin_bundle),
    )
    .map_err(|e| format!("write app/build.gradle.kts: {e}"))?;

    fs::write(
        app_dir.join("proguard-rules.pro"),
        generate_proguard_rules(&plugin_bundle),
    )
    .map_err(|e| format!("write app/proguard-rules.pro: {e}"))?;

    let configured_icon = crate::web_build::pwa::resolve_project_icon_path(
        project_root,
        project_meta.icon.as_deref(),
    )
    .filter(|p| {
        matches!(
            p.extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .as_deref(),
            Some("png" | "jpg" | "jpeg" | "webp")
        )
    });
    let proj_icon_512 = project_root.join("assets/icons/icon-512.png");
    let proj_icon_192 = project_root.join("assets/icons/icon-192.png");
    let custom_hi_path = configured_icon
        .clone()
        .or_else(|| proj_icon_512.is_file().then_some(proj_icon_512));
    let custom_lo_path = configured_icon
        .or_else(|| proj_icon_192.is_file().then_some(proj_icon_192))
        .or_else(|| custom_hi_path.clone());
    let custom_hi = custom_hi_path.as_ref().and_then(|p| fs::read(p).ok());
    let custom_lo = custom_lo_path
        .as_ref()
        .and_then(|p| fs::read(p).ok())
        .or_else(|| custom_hi.clone());
    for (density, px, default_bytes, use_hi) in [
        ("mipmap-mdpi", 48u32, include_bytes!("../../../assets/icons/android/mipmap-mdpi/ic_launcher.png").as_slice(), false),
        ("mipmap-hdpi", 72u32, include_bytes!("../../../assets/icons/android/mipmap-hdpi/ic_launcher.png").as_slice(), false),
        ("mipmap-xhdpi", 96u32, include_bytes!("../../../assets/icons/android/mipmap-xhdpi/ic_launcher.png").as_slice(), false),
        ("mipmap-xxhdpi", 144u32, include_bytes!("../../../assets/icons/android/mipmap-xxhdpi/ic_launcher.png").as_slice(), true),
        ("mipmap-xxxhdpi", 192u32, include_bytes!("../../../assets/icons/android/mipmap-xxxhdpi/ic_launcher.png").as_slice(), true),
    ] {
        let res_dir = app_dir.join("src/main/res").join(density);
        fs::create_dir_all(&res_dir).map_err(|e| format!("mkdir {density}: {e}"))?;
        let dst = res_dir.join("ic_launcher.png");
        let src_path = if use_hi { &custom_hi_path } else { &custom_lo_path };
        let resized = src_path
            .as_ref()
            .map(|p| crate::web_build::pwa::resize_png_with_sips(p, &dst, px, true))
            .unwrap_or(false);
        if !resized {
            let bytes = if use_hi {
                custom_hi.as_deref().unwrap_or(default_bytes)
            } else {
                custom_lo.as_deref().unwrap_or(default_bytes)
            };
            fs::write(&dst, bytes)
                .map_err(|e| format!("write {density}/ic_launcher.png: {e}"))?;
        }
    }

    // Adaptive / themed launcher icons (API 26+ foreground + API 33+ monochrome).
    let adaptive_fg = crate::web_build::pwa::resolve_project_icon_path(
        project_root,
        project_meta.adaptive_icon_foreground.as_deref(),
    )
    .or_else(|| {
        let fallback = project_root.join("assets/icons/app_icon_adaptive_foreground.png");
        fallback.is_file().then_some(fallback)
    });
    let adaptive_mono = crate::web_build::pwa::resolve_project_icon_path(
        project_root,
        project_meta.adaptive_icon_monochrome.as_deref(),
    )
    .or_else(|| {
        let fallback = project_root.join("assets/icons/app_icon_monochrome.png");
        fallback.is_file().then_some(fallback)
    });
    if let Some(fg_src) = adaptive_fg {
        let bg_color = project_meta
            .adaptive_icon_background
            .as_deref()
            .map(str::trim)
            .filter(|s| crate::web_build::pwa::is_valid_css_hex_color(s))
            .unwrap_or("#FFFFFF");
        let values_dir = app_dir.join("src/main/res/values");
        fs::create_dir_all(&values_dir).map_err(|e| format!("mkdir values: {e}"))?;
        fs::write(
            values_dir.join("colors.xml"),
            format!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<resources>\n    <color name=\"ic_launcher_background\">{bg_color}</color>\n</resources>\n"
            ),
        )
        .map_err(|e| format!("write values/colors.xml: {e}"))?;

        for (density, px) in [
            ("drawable-mdpi", 108u32),
            ("drawable-hdpi", 162u32),
            ("drawable-xhdpi", 216u32),
            ("drawable-xxhdpi", 324u32),
            ("drawable-xxxhdpi", 432u32),
        ] {
            let ddir = app_dir.join("src/main/res").join(density);
            fs::create_dir_all(&ddir).map_err(|e| format!("mkdir {density}: {e}"))?;
            let fg_dst = ddir.join("ic_launcher_foreground.png");
            if !crate::web_build::pwa::resize_png_with_sips(&fg_src, &fg_dst, px, true) {
                fs::copy(&fg_src, &fg_dst)
                    .map_err(|e| format!("copy {density}/ic_launcher_foreground.png: {e}"))?;
            }
            if let Some(ref mono_src) = adaptive_mono {
                let mono_dst = ddir.join("ic_launcher_monochrome.png");
                if !crate::web_build::pwa::resize_png_with_sips(mono_src, &mono_dst, px, true) {
                    fs::copy(mono_src, &mono_dst)
                        .map_err(|e| format!("copy {density}/ic_launcher_monochrome.png: {e}"))?;
                }
            }
        }

        let anydpi_dir = app_dir.join("src/main/res/mipmap-anydpi-v26");
        fs::create_dir_all(&anydpi_dir).map_err(|e| format!("mkdir mipmap-anydpi-v26: {e}"))?;
        let mono_xml = if adaptive_mono.is_some() {
            "  <monochrome>\n      <inset\n          android:drawable=\"@drawable/ic_launcher_monochrome\"\n          android:inset=\"16%\" />\n  </monochrome>\n"
        } else {
            ""
        };
        fs::write(
            anydpi_dir.join("ic_launcher.xml"),
            format!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<adaptive-icon xmlns:android=\"http://schemas.android.com/apk/res/android\">\n  <background android:drawable=\"@color/ic_launcher_background\"/>\n  <foreground>\n      <inset\n          android:drawable=\"@drawable/ic_launcher_foreground\"\n          android:inset=\"16%\" />\n  </foreground>\n{mono_xml}</adaptive-icon>\n"
            ),
        )
        .map_err(|e| format!("write mipmap-anydpi-v26/ic_launcher.xml: {e}"))?;
    } else {
        let stale_anydpi = app_dir.join("src/main/res/mipmap-anydpi-v26/ic_launcher.xml");
        if stale_anydpi.is_file() {
            let _ = fs::remove_file(stale_anydpi);
        }
    }

    fs::write(
        app_dir.join("src/main/AndroidManifest.xml"),
        generate_manifest(
            &opts.app_name,
            &plugin_bundle,
            is_dark_root_bg(program),
            android_allows_cleartext(opts),
        ),
    )
    .map_err(|e| format!("write AndroidManifest.xml: {e}"))?;

    fs::write(
        java_dir.join("MainActivity.java"),
        generate_main_activity_java(&opts.app_id),
    )
    .map_err(|e| format!("write MainActivity.java: {e}"))?;

    let mode = if opts.debug { "debug" } else { "release" }.to_string();

    if opts.generate_only {
        return Ok(AndroidBuildResult {
            ok: true,
            app_id: opts.app_id.clone(),
            app_name: opts.app_name.clone(),
            version_code: opts.version_code,
            version_name: opts.version_name.clone(),
            project_dir: project_dir.display().to_string(),
            bundle_json_path: bundle_json_path.display().to_string(),
            aab_path: None,
            aab_size_bytes: None,
            apk_path: None,
            apk_size_bytes: None,
            mode,
        });
    }

    // 3. Locate Android SDK, JDK, and Gradle to assemble the `.aab` or `.apk`.
    let sdk = sdk_dir.ok_or_else(|| {
        "Android SDK not found. Set ANDROID_HOME or install Android SDK in ~/Library/Android/sdk."
            .to_string()
    })?;
    let java_home = detect_java_home().ok_or_else(|| {
        "JDK 17+ not found. Set JAVA_HOME or install Android Studio (JBR).".to_string()
    })?;
    let gradle_bin = detect_gradle_bin().ok_or_else(|| {
        "Gradle binary not found on PATH or in ~/.gradle/wrapper/dists. Install gradle or run a Gradle wrapper once."
            .to_string()
    })?;

    let task = match (opts.apk, opts.debug) {
        (true, true) => ":app:assembleDebug",
        (true, false) => ":app:assembleRelease",
        (false, true) => ":app:bundleDebug",
        (false, false) => ":app:bundleRelease",
    };

    let mut gradle_cmd = Command::new(&gradle_bin);
    gradle_cmd
        .current_dir(project_dir)
        .env("JAVA_HOME", &java_home)
        .env("ANDROID_HOME", &sdk)
        .env("ANDROID_SDK_ROOT", &sdk);
    if let Some(ref kp) = opts.keystore_pass {
        gradle_cmd.env("AION_KEYSTORE_PASS", kp);
    }
    if let Some(ref keyp) = opts.key_pass {
        gradle_cmd.env("AION_KEY_PASS", keyp);
    }
    let output = gradle_cmd
        .arg(task)
        .arg("--no-daemon")
        .output()
        .map_err(|e| format!("failed to run gradle `{}`: {e}", gradle_bin.display()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!(
            "Gradle `{task}` failed (exit {:?}):\n{stdout}\n{stderr}",
            output.status.code()
        ));
    }

    if opts.apk {
        let apk_file = if opts.debug {
            app_dir.join("build/outputs/apk/debug/app-debug.apk")
        } else {
            let signed = app_dir.join("build/outputs/apk/release/app-release.apk");
            if signed.is_file() {
                signed
            } else {
                app_dir.join("build/outputs/apk/release/app-release-unsigned.apk")
            }
        };
        if !apk_file.is_file() {
            return Err(format!(
                "Gradle succeeded but expected APK was not found at {}",
                apk_file.display()
            ));
        }
        let size_bytes = fs::metadata(&apk_file).map(|m| m.len()).ok();
        return Ok(AndroidBuildResult {
            ok: true,
            app_id: opts.app_id.clone(),
            app_name: opts.app_name.clone(),
            version_code: opts.version_code,
            version_name: opts.version_name.clone(),
            project_dir: project_dir.display().to_string(),
            bundle_json_path: bundle_json_path.display().to_string(),
            aab_path: None,
            aab_size_bytes: None,
            apk_path: Some(apk_file.display().to_string()),
            apk_size_bytes: size_bytes,
            mode,
        });
    }

    let aab_file = if opts.debug {
        app_dir.join("build/outputs/bundle/debug/app-debug.aab")
    } else {
        app_dir.join("build/outputs/bundle/release/app-release.aab")
    };

    if !aab_file.is_file() {
        return Err(format!(
            "Gradle succeeded but expected App Bundle was not found at {}",
            aab_file.display()
        ));
    }

    let size_bytes = fs::metadata(&aab_file).map(|m| m.len()).ok();

    Ok(AndroidBuildResult {
        ok: true,
        app_id: opts.app_id.clone(),
        app_name: opts.app_name.clone(),
        version_code: opts.version_code,
        version_name: opts.version_name.clone(),
        project_dir: project_dir.display().to_string(),
        bundle_json_path: bundle_json_path.display().to_string(),
        aab_path: Some(aab_file.display().to_string()),
        aab_size_bytes: size_bytes,
        apk_path: None,
        apk_size_bytes: None,
        mode,
    })
}

fn validate_app_id(app_id: &str) -> Result<(), String> {
    let parts: Vec<&str> = app_id.split('.').collect();
    if parts.len() < 2
        || parts.iter().any(|p| {
            p.is_empty()
                || !p.chars().next().unwrap().is_ascii_alphabetic()
                || !p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    {
        return Err(format!(
            "invalid Android applicationId `{app_id}` (expected e.g. `com.aion.myapp`)"
        ));
    }
    Ok(())
}

fn extract_port(program: &Program) -> Option<u16> {
    crate::codegen_util::extract_srv_port(program)
}

pub fn detect_android_sdk() -> Option<PathBuf> {
    for var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Ok(val) = std::env::var(var) {
            let p = PathBuf::from(val);
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        for rel in ["Library/Android/sdk", "Android/Sdk"] {
            let p = PathBuf::from(&home).join(rel);
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        let p = PathBuf::from(local_app).join("Android/Sdk");
        if p.is_dir() {
            return Some(p);
        }
    }
    None
}

pub fn detect_java_home() -> Option<PathBuf> {
    if let Ok(val) = std::env::var("JAVA_HOME") {
        let p = PathBuf::from(val);
        if p.is_dir() {
            return Some(p);
        }
    }
    let candidates = [
        "/Applications/Android Studio.app/Contents/jbr/Contents/Home",
        "/Applications/Android Studio.app/Contents/jre/Contents/Home",
    ];
    for c in candidates {
        let p = PathBuf::from(c);
        if p.is_dir() {
            return Some(p);
        }
    }
    None
}

pub fn detect_gradle_bin() -> Option<PathBuf> {
    if let Ok(status) = Command::new("gradle").arg("--version").output() {
        if status.status.success() {
            return Some(PathBuf::from("gradle"));
        }
    }
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok()?;
    let dists = PathBuf::from(home).join(".gradle/wrapper/dists");
    if !dists.is_dir() {
        return None;
    }
    let mut found: Vec<PathBuf> = Vec::new();
    collect_gradle_bins(&dists, 0, &mut found);
    found.sort();
    found.pop()
}

fn collect_gradle_bins(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 5 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let bin_name = if cfg!(windows) { "gradle.bat" } else { "gradle" };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() && p.file_name().and_then(|n| n.to_str()) == Some(bin_name) {
            if p.parent().and_then(|d| d.file_name()).and_then(|n| n.to_str()) == Some("bin") {
                out.push(p);
            }
        } else if p.is_dir() {
            collect_gradle_bins(&p, depth + 1, out);
        }
    }
}

fn parse_gradle_plugin(gp: &str) -> (&str, Option<&str>) {
    let trimmed = gp.trim();
    if let Some((id, ver)) = trimmed.split_once(':') {
        let ver = ver.trim();
        (id.trim(), if ver.is_empty() { None } else { Some(ver) })
    } else if trimmed == "com.google.gms.google-services" {
        (trimmed, Some("4.4.2"))
    } else {
        (trimmed, None)
    }
}

fn format_gradle_dependency(dep: &str) -> String {
    let trimmed = dep.trim();
    if trimmed.starts_with("implementation(")
        || trimmed.starts_with("api(")
        || trimmed.starts_with("kapt(")
        || trimmed.starts_with("ksp(")
        || trimmed.starts_with("compileOnly(")
        || trimmed.starts_with("runtimeOnly(")
    {
        return trimmed.to_string();
    }
    if let Some(inner) = trimmed
        .strip_prefix("platform(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let coord = inner.trim().trim_matches('"').trim_matches('\'');
        return format!("implementation(platform(\"{coord}\"))");
    }
    if let Some(coord) = trimmed.strip_prefix("bom:") {
        let coord = coord.trim().trim_matches('"').trim_matches('\'');
        return format!("implementation(platform(\"{coord}\"))");
    }
    format!("implementation(\"{trimmed}\")")
}

fn generate_settings_gradle(app_name: &str, plugins: &AndroidPluginBundle) -> String {
    let safe_name = app_name.replace('"', "");
    let mut extra_plugin_decls = String::new();
    for gp in &plugins.gradle_plugins {
        let (gp_id, gp_ver) = parse_gradle_plugin(gp);
        if let Some(ver) = gp_ver {
            extra_plugin_decls.push_str(&format!(
                "    id(\"{gp_id}\") version \"{ver}\" apply false\n"
            ));
        } else {
            extra_plugin_decls.push_str(&format!("    id(\"{gp_id}\") apply false\n"));
        }
    }
    format!(
        r#"pluginManagement {{
    repositories {{
        google()
        mavenCentral()
        gradlePluginPortal()
    }}
}}

dependencyResolutionManagement {{
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {{
        google()
        mavenCentral()
    }}
}}

plugins {{
    id("com.android.application") version "9.3.1" apply false
{extra_plugin_decls}}}

rootProject.name = "{safe_name}"
include(":app")
"#
    )
}

fn generate_app_build_gradle(
    opts: &AndroidBuildOptions,
    plugins: &AndroidPluginBundle,
) -> String {
    let signing_block = match (
        &opts.keystore,
        &opts.keystore_pass,
        &opts.key_alias,
        &opts.key_pass,
    ) {
        (Some(ks), Some(_kp), Some(alias), Some(_keyp)) => {
            let ks_escaped = ks
                .display()
                .to_string()
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('$', "\\$");
            let alias_escaped = alias
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('$', "\\$");
            format!(
                r#"
    signingConfigs {{
        create("release") {{
            storeFile = file("{ks_escaped}")
            storePassword = System.getenv("AION_KEYSTORE_PASS") ?: ""
            keyAlias = "{alias_escaped}"
            keyPassword = System.getenv("AION_KEY_PASS") ?: ""
        }}
    }}"#
            )
        }
        _ => String::new(),
    };

    let release_signing = if opts.keystore.is_some()
        && opts.keystore_pass.is_some()
        && opts.key_alias.is_some()
        && opts.key_pass.is_some()
    {
        "            signingConfig = signingConfigs.getByName(\"release\")\n"
    } else {
        ""
    };

    let deps_block = if plugins.dependencies.is_empty() {
        String::new()
    } else {
        let mut lines = String::from("\ndependencies {\n");
        for dep in &plugins.dependencies {
            lines.push_str(&format!("    {}\n", format_gradle_dependency(dep)));
        }
        lines.push_str("}\n");
        lines
    };

    let mut extra_app_plugins = String::new();
    let mut conditional_app_plugins = String::new();
    for gp in &plugins.gradle_plugins {
        let (gp_id, _) = parse_gradle_plugin(gp);
        if gp_id == "com.google.gms.google-services" {
            conditional_app_plugins.push_str(
                "\nif (file(\"google-services.json\").exists()) {\n    apply(plugin = \"com.google.gms.google-services\")\n}\n",
            );
        } else {
            extra_app_plugins.push_str(&format!("    id(\"{gp_id}\")\n"));
        }
    }

    format!(
        r#"plugins {{
    id("com.android.application")
{extra_app_plugins}}}

android {{
    namespace = "{app_id}"
    compileSdk = 36

    defaultConfig {{
        applicationId = "{app_id}"
        minSdk = {min_sdk}
        targetSdk = 36
        versionCode = {version_code}
        versionName = "{version_name}"
    }}
{signing_block}

    buildTypes {{
        release {{
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
{release_signing}        }}
    }}

    compileOptions {{
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }}

    bundle {{
        language {{
            enableSplit = false
        }}
        density {{
            enableSplit = true
        }}
        abi {{
            enableSplit = true
        }}
    }}
}}
{deps_block}{conditional_app_plugins}"#,
        app_id = opts.app_id,
        min_sdk = plugins.min_sdk,
        version_code = opts.version_code,
        version_name = opts.version_name,
        signing_block = signing_block,
        release_signing = release_signing,
        deps_block = deps_block,
    )
}

fn generate_proguard_rules(plugins: &AndroidPluginBundle) -> String {
    let mut out = String::from(
        "# Generated by AION compiler\n\
         # Preserve AION #EXT reflection bridge interface\n\
         -keep interface dev.aion.ext.AionExtHost { *; }\n",
    );

    let widget_classes: BTreeSet<&str> = plugins
        .widget_classes
        .values()
        .map(String::as_str)
        .collect();
    if !widget_classes.is_empty() {
        out.push_str("\n# Preserve native #EXT widget entry points invoked via Class.forName\n");
        for cls in widget_classes {
            out.push_str(&format!(
                "-keep class {cls} {{\n    public static android.view.View create(dev.aion.ext.AionExtHost);\n}}\n"
            ));
        }
    }

    let service_classes: BTreeSet<&str> = plugins
        .service_classes
        .values()
        .map(String::as_str)
        .collect();
    if !service_classes.is_empty() {
        out.push_str("\n# Preserve native #EXT service entry points invoked via Class.forName\n");
        for cls in service_classes {
            out.push_str(&format!(
                "-keep class {cls} {{\n    public static *** invoke(dev.aion.ext.AionExtHost, java.lang.String, org.json.JSONArray);\n}}\n"
            ));
        }
    }

    if !plugins.receivers.is_empty() {
        out.push_str("\n# Preserve native #EXT BroadcastReceiver classes\n");
        for cls in &plugins.receivers {
            out.push_str(&format!("-keep class {cls} {{ *; }}\n"));
        }
    }

    out
}

fn is_dark_root_bg(program: &Program) -> bool {
    for node in &program.nodes {
        if let NodeKind::Ui(ui) = &node.kind {
            if ui.widget == "ROOT" {
                for arg in &ui.args {
                    if let aion_ast::UiArg::Named { key, value } = arg {
                        if key == "bg" {
                            if let aion_ast::UiArg::HexColor(hex) | aion_ast::UiArg::Str(hex) =
                                value.as_ref()
                            {
                                let h = hex.trim().trim_start_matches('#');
                                if h.len() == 6 {
                                    if let (Ok(r), Ok(g), Ok(b)) = (
                                        u8::from_str_radix(&h[0..2], 16),
                                        u8::from_str_radix(&h[2..4], 16),
                                        u8::from_str_radix(&h[4..6], 16),
                                    ) {
                                        let lum = 0.299 * (r as f64)
                                            + 0.587 * (g as f64)
                                            + 0.114 * (b as f64);
                                        return lum < 128.0;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    false
}

/// Cleartext HTTP is allowed only for debug builds, an active dev server, or local emulator/loopback API hosts.
pub(crate) fn android_allows_cleartext(opts: &AndroidBuildOptions) -> bool {
    if opts.debug || opts.dev_server_url.is_some() {
        return true;
    }
    opts.api_base_url.as_deref().is_some_and(|u| {
        u.starts_with("http://")
            && (u.contains("10.0.2.2") || u.contains("localhost") || u.contains("127.0.0.1"))
    })
}

fn generate_manifest(
    app_name: &str,
    plugins: &AndroidPluginBundle,
    is_dark: bool,
    cleartext: bool,
) -> String {
    let safe_name = app_name
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    let mut extra_perms = String::new();
    for perm in &plugins.permissions {
        extra_perms.push_str(&format!("    <uses-permission android:name=\"{perm}\" />\n"));
    }
    for perm in &plugins.removed_permissions {
        extra_perms.push_str(&format!(
            "    <uses-permission android:name=\"{perm}\" tools:node=\"remove\" />\n"
        ));
    }
    let tools_ns = if plugins.removed_permissions.is_empty() {
        ""
    } else {
        "\n    xmlns:tools=\"http://schemas.android.com/tools\""
    };
    let mut extra_features = String::new();
    for (feat, req) in &plugins.features {
        let req_str = if *req { "true" } else { "false" };
        extra_features.push_str(&format!(
            "    <uses-feature android:name=\"{feat}\" android:required=\"{req_str}\" />\n"
        ));
    }
    let mut extra_receivers = String::new();
    for rcv in &plugins.receivers {
        extra_receivers.push_str(&format!(
            "        <receiver\n            android:name=\"{rcv}\"\n            android:exported=\"false\" />\n"
        ));
    }
    let theme = if is_dark {
        "@android:style/Theme.Material.NoActionBar"
    } else {
        "@android:style/Theme.Material.Light.NoActionBar"
    };
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"{tools_ns}>
{extra_perms}{extra_features}
    <application
        android:icon="@mipmap/ic_launcher"
        android:label="{safe_name}"
        android:usesCleartextTraffic="{cleartext}"
        android:theme="{theme}">
        <activity
            android:name=".MainActivity"
            android:windowSoftInputMode="adjustResize"
            android:exported="true">
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
{extra_receivers}    </application>
</manifest>
"#
    )
}

fn generate_main_activity_java(package_name: &str) -> String {
    include_str!("templates/MainActivity.java.tmpl").replace("__AION_PACKAGE__", package_name)
}
