<<<<<<< HEAD
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aion_ast::{NodeKind, Program, PropValue};
use aion_ext::ExtRegistry;
use aion_runtime_net::generate_proto3;
use aion_runtime_ui::{compute_layout, SignalStore, Viewport};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Default)]
struct AndroidPluginBundle {
    min_sdk: u32,
    permissions: Vec<String>,
    features: Vec<(String, bool)>,
    dependencies: Vec<String>,
    widget_classes: BTreeMap<String, String>,
    source_files: Vec<PathBuf>,
}

fn collect_android_ext_plugins(
    program: &Program,
    reg: &ExtRegistry,
) -> Result<AndroidPluginBundle, String> {
    let mut out = AndroidPluginBundle {
        min_sdk: 24,
        ..Default::default()
    };
    let mut seen_perms: BTreeSet<String> = [
        "android.permission.INTERNET".to_string(),
        "android.permission.VIBRATE".to_string(),
        "android.permission.POST_NOTIFICATIONS".to_string(),
    ]
    .into_iter()
    .collect();
    let mut seen_features: BTreeSet<String> = BTreeSet::new();
    let mut seen_deps: BTreeSet<String> = BTreeSet::new();

    for node in &program.nodes {
        if let NodeKind::Ext(ext) = &node.kind {
            if let Some(entry) = reg.resolve_entry(&ext.module_id, &ext.version_req) {
                if let Some(android) = &entry.manifest.android {
                    if let Some(msdk) = android.min_sdk {
                        out.min_sdk = out.min_sdk.max(msdk);
                    }
                    for perm in &android.permissions {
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
                    for (wname, class_name) in &android.widget_classes {
                        out.widget_classes
                            .insert(format!("{}.{wname}", ext.alias), class_name.clone());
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
    let plugin_bundle = collect_android_ext_plugins(program, &reg)?;
    build_android_bundle_payload_with_plugins(
        program,
        api_base_url,
        dev_server_url,
        &reg,
        &plugin_bundle,
    )
}

fn build_android_bundle_payload_with_plugins(
    program: &Program,
    api_base_url: Option<&str>,
    dev_server_url: Option<&str>,
    reg: &ExtRegistry,
    plugin_bundle: &AndroidPluginBundle,
) -> Result<serde_json::Value, String> {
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
    let layout = compute_layout(program, Viewport::MOBILE, Some(&signal_store))
        .map_err(|e| format!("layout error: {e}"))?;
    let proto = generate_proto3(program);
    let default_port = extract_port(program).unwrap_or(8080);
    let api_base_url = api_base_url
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("http://10.0.2.2:{default_port}"));
    let icons = aion_ext::collect_program_icons(program, reg);
    let native_program = crate::native_args::native_program_json(program);
    let mut obj = json!({
        "apiBaseUrl": api_base_url,
        "program": native_program,
        "signals": initial_signals,
        "icons": icons,
        "extWidgets": plugin_bundle.widget_classes,
        "layout": layout,
        "proto": proto,
    });
    if let Some(dev_url) = dev_server_url {
        obj["devServerUrl"] = json!(dev_url);
    }
    Ok(obj)
}

/// Generates a self-contained native Android project for `program` and compiles an
/// Android App Bundle (`.aab`) via Gradle (`:app:bundleRelease` or `:app:bundleDebug`).
pub fn build_android_aab(
    program: &Program,
    opts: &AndroidBuildOptions,
) -> Result<AndroidBuildResult, String> {
    validate_app_id(&opts.app_id)?;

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
    let plugin_bundle = collect_android_ext_plugins(program, &reg)?;
    let bundle_payload = build_android_bundle_payload_with_plugins(
        program,
        opts.api_base_url.as_deref(),
        opts.dev_server_url.as_deref(),
        &reg,
        &plugin_bundle,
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
        generate_settings_gradle(&opts.app_name),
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
        app_dir.join("src/main/AndroidManifest.xml"),
        generate_manifest(&opts.app_name, &plugin_bundle),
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

    let output = Command::new(&gradle_bin)
        .current_dir(project_dir)
        .env("JAVA_HOME", &java_home)
        .env("ANDROID_HOME", &sdk)
        .env("ANDROID_SDK_ROOT", &sdk)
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

fn generate_settings_gradle(app_name: &str) -> String {
    let safe_name = app_name.replace('"', "");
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
}}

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
        (Some(ks), Some(kp), Some(alias), Some(keyp)) => {
            let ks_escaped = ks.display().to_string().replace('\\', "\\\\");
            format!(
                r#"
    signingConfigs {{
        create("release") {{
            storeFile = file("{ks_escaped}")
            storePassword = "{kp}"
            keyAlias = "{alias}"
            keyPassword = "{keyp}"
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
            lines.push_str(&format!("    implementation(\"{dep}\")\n"));
        }
        lines.push_str("}\n");
        lines
    };

    format!(
        r#"plugins {{
    id("com.android.application")
}}

android {{
    namespace = "{app_id}"
    compileSdk = 35

    defaultConfig {{
        applicationId = "{app_id}"
        minSdk = {min_sdk}
        targetSdk = 35
        versionCode = {version_code}
        versionName = "{version_name}"
    }}
{signing_block}

    buildTypes {{
        release {{
            isMinifyEnabled = false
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
{deps_block}"#,
        app_id = opts.app_id,
        min_sdk = plugins.min_sdk,
        version_code = opts.version_code,
        version_name = opts.version_name,
        signing_block = signing_block,
        release_signing = release_signing,
        deps_block = deps_block,
    )
}

fn generate_manifest(app_name: &str, plugins: &AndroidPluginBundle) -> String {
    let safe_name = app_name
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    let mut extra_perms = String::new();
    for perm in &plugins.permissions {
        extra_perms.push_str(&format!("    <uses-permission android:name=\"{perm}\" />\n"));
    }
    let mut extra_features = String::new();
    for (feat, req) in &plugins.features {
        let req_str = if *req { "true" } else { "false" };
        extra_features.push_str(&format!(
            "    <uses-feature android:name=\"{feat}\" android:required=\"{req_str}\" />\n"
        ));
    }
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android">
    <uses-permission android:name="android.permission.INTERNET" />
    <uses-permission android:name="android.permission.VIBRATE" />
    <uses-permission android:name="android.permission.POST_NOTIFICATIONS" />
{extra_perms}{extra_features}
    <application
        android:label="{safe_name}"
        android:usesCleartextTraffic="true"
        android:theme="@android:style/Theme.Material.Light.NoActionBar">
        <activity
            android:name=".MainActivity"
            android:exported="true">
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
    </application>
</manifest>
"#
    )
}

fn generate_main_activity_java(package_name: &str) -> String {
    format!(
        r##"package {package_name};

import android.app.Activity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.pm.PackageManager;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;
import android.media.AudioManager;
import android.media.ToneGenerator;
import android.os.Build;
import android.os.Vibrator;
import java.util.UUID;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.Editable;
import android.text.InputType;
import android.text.TextUtils;
import android.text.TextWatcher;
import android.util.DisplayMetrics;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.widget.AdapterView;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Spinner;
import android.widget.Switch;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import java.util.Locale;
import android.widget.TextView;
import android.widget.Toast;

import org.json.JSONArray;
import org.json.JSONObject;
import org.json.JSONTokener;
import dev.aion.ext.AionExtHost;

import java.io.BufferedReader;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Date;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Iterator;
import java.util.List;
import java.util.Objects;
import android.database.Cursor;
import android.database.sqlite.SQLiteDatabase;
import android.database.sqlite.SQLiteStatement;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Native Android runtime generated by AION.
 * Renders flat #N nodes using precomputed Taffy coordinates, manages #S/#C reactive signals,
 * #ACT actions, atomic blocks, named UI props, FLEX card styles, visible:#S_bool, and CALL(#API...).
 */
public class MainActivity extends Activity {{
    private static final Pattern INTERP_PATTERN = Pattern.compile("\\{{(#(?:S|C)[A-Za-z0-9_]*)(?:\\.([A-Za-z0-9_.]+))?\\}}");

    private JSONObject bundle;
    private String apiBaseUrl = "http://10.0.2.2:8080";
    private final Map<String, Object> signals = new HashMap<>();
    private final Map<String, String> icons = new HashMap<>();
    private final Set<String> persistedSignals = new HashSet<>();
    private final Map<String, String> signalTypes = new HashMap<>();
    private final List<JSONObject> computedNodes = new ArrayList<>();
    private final Map<String, JSONObject> nodeMap = new HashMap<>();
    private final Map<String, String> parentMap = new HashMap<>();
    private final Map<String, String> activeScreens = new HashMap<>();
    private final Map<String, View> viewMap = new HashMap<>();
    private final List<TextBinding> textBindings = new ArrayList<>();
    private final List<Runnable> styleUpdaters = new ArrayList<>();
    private final List<Runnable> listUpdaters = new ArrayList<>();
    private boolean updatingWidgets = false;
    private float currentScale = 1f;
    private final ExecutorService executor = Executors.newFixedThreadPool(
        Math.max(4, Runtime.getRuntime().availableProcessors())
    );
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final List<View> shapeViews = new ArrayList<>();
    private final Map<String, String> extWidgetClasses = new HashMap<>();
    private final Map<String, SQLiteDatabase> sqliteDbs = new HashMap<>();
    private final List<Runnable> extSignalListeners = new ArrayList<>();
    private final Map<Integer, Runnable[]> pendingPerms = new HashMap<>();
    private int nextPermReqCode = 7000;
    private boolean ticking = false;
    private String devServerUrl = "";
    private volatile boolean devReloadRunning = false;
    private long devReloadVersion = 0L;

    private static class TextBinding {{
        final TextView view;
        final String template;
        final String colorRaw;
        TextBinding(TextView view, String template, String colorRaw) {{
            this.view = view;
            this.template = template;
            this.colorRaw = colorRaw;
        }}
    }}

    @Override
    protected void onCreate(Bundle savedInstanceState) {{
        super.onCreate(savedInstanceState);
        try {{
            String jsonText = readAsset("aion_bundle.json");
            JSONObject initialBundle = new JSONObject(jsonText);
            devServerUrl = initialBundle.optString("devServerUrl", "");
            applyBundle(initialBundle, false, false);
            startDevHotReload();
        }} catch (Exception e) {{
            TextView err = new TextView(this);
            err.setText("AION runtime error: " + e.getMessage());
            err.setPadding(32, 64, 32, 32);
            setContentView(err);
        }}
    }}

    private void applyBundle(JSONObject newBundle, boolean preserveSignals, boolean clearPersisted) throws Exception {{
        mainHandler.removeCallbacksAndMessages(null);
        Map<String, Object> prevSignals = preserveSignals ? new HashMap<>(signals) : null;
        Map<String, String> prevScreens = preserveSignals ? new HashMap<>(activeScreens) : null;

        bundle = newBundle;
        apiBaseUrl = bundle.optString("apiBaseUrl", apiBaseUrl);

        signals.clear();
        icons.clear();
        persistedSignals.clear();
        signalTypes.clear();
        computedNodes.clear();
        nodeMap.clear();
        parentMap.clear();
        activeScreens.clear();
        viewMap.clear();
        textBindings.clear();
        styleUpdaters.clear();
        listUpdaters.clear();
        shapeViews.clear();
        extWidgetClasses.clear();
        extSignalListeners.clear();

        SharedPreferences prefs = getSharedPreferences("aion_persist", MODE_PRIVATE);
        if (clearPersisted) {{
            prefs.edit().clear().apply();
        }}

        JSONObject sigObj = bundle.optJSONObject("signals");
        if (sigObj != null) {{
            Iterator<String> keys = sigObj.keys();
            while (keys.hasNext()) {{
                String k = keys.next();
                if (prevSignals != null && prevSignals.containsKey(k)) {{
                    signals.put(k, prevSignals.get(k));
                }} else {{
                    signals.put(k, sigObj.opt(k));
                }}
            }}
        }}
        JSONObject extObj = bundle.optJSONObject("extWidgets");
        if (extObj != null) {{
            Iterator<String> keys = extObj.keys();
            while (keys.hasNext()) {{
                String k = keys.next();
                extWidgetClasses.put(k, extObj.optString(k));
            }}
        }}

        JSONObject iconObj = bundle.optJSONObject("icons");
        if (iconObj != null) {{
            Iterator<String> ik = iconObj.keys();
            while (ik.hasNext()) {{
                String k = ik.next();
                icons.put(k, iconObj.optString(k, ""));
            }}
        }}

        JSONArray nodes = bundle.getJSONObject("program").getJSONArray("nodes");
        for (int i = 0; i < nodes.length(); i++) {{
            JSONObject n = nodes.getJSONObject(i);
            String nid = n.getString("id");
            JSONObject kind = n.getJSONObject("kind");
            nodeMap.put(nid, kind);
            if ("signal".equals(kind.optString("node_type"))) {{
                signalTypes.put(nid, kind.optString("ty", ""));
                boolean isSensitive = kind.optBoolean("sensitive", false);
                boolean isPersisted = kind.optBoolean("persist", false) && !isSensitive;
                if (isPersisted) {{
                    persistedSignals.add(nid);
                    if (!preserveSignals && !clearPersisted) {{
                        String saved = prefs.getString(nid, null);
                        if (saved != null) {{
                            try {{ signals.put(nid, new JSONTokener(saved).nextValue()); }} catch (Exception ignored) {{}}
                        }}
                    }}
                }}
            }} else if ("computed".equals(kind.optString("node_type"))) {{
                computedNodes.add(n);
            }}
            if ("ui".equals(kind.optString("node_type")) && "ROUTER".equals(kind.optString("widget"))) {{
                JSONArray args = kind.optJSONArray("args");
                String initial = getUiString(args, "initial", 0, null);
                if (initial == null) {{
                    JSONObject body = kind.optJSONObject("body");
                    if (body != null && "children".equals(body.optString("body_kind"))) {{
                        JSONArray ch = body.optJSONArray("value");
                        if (ch != null && ch.length() > 0) initial = ch.optString(0, null);
                    }}
                }}
                if (prevScreens != null && prevScreens.containsKey(nid)) {{
                    activeScreens.put(nid, prevScreens.get(nid));
                }} else if (initial != null) {{
                    activeScreens.put(nid, initial);
                }}
            }}
        }}

        // Ensure preserved activeScreens still point to valid nodes in the new bundle.
        if (prevScreens != null) {{
            for (Map.Entry<String, String> entry : new HashMap<>(activeScreens).entrySet()) {{
                if (!nodeMap.containsKey(entry.getValue())) {{
                    JSONObject routerKind = nodeMap.get(entry.getKey());
                    if (routerKind != null) {{
                        String fallback = getUiString(routerKind.optJSONArray("args"), "initial", 0, null);
                        if (fallback != null) activeScreens.put(entry.getKey(), fallback);
                    }}
                }}
            }}
        }}

        recomputeComputedSignals();
        setContentView(renderStage());
        if (!preserveSignals) {{
            Set<String> inactiveScreens = new HashSet<>();
            for (int i = 0; i < nodes.length(); i++) {{
                JSONObject n = nodes.getJSONObject(i);
                JSONObject k = n.getJSONObject("kind");
                if ("ui".equals(k.optString("node_type")) && "ROUTER".equals(k.optString("widget"))) {{
                    String active = activeScreens.get(n.getString("id"));
                    JSONObject body = k.optJSONObject("body");
                    if (body != null && "children".equals(body.optString("body_kind"))) {{
                        JSONArray ch = body.optJSONArray("value");
                        if (ch != null) {{
                            for (int ci = 0; ci < ch.length(); ci++) {{
                                String cid = ch.optString(ci, null);
                                if (cid != null && active != null && !active.equals(cid)) inactiveScreens.add(cid);
                            }}
                        }}
                    }}
                }}
            }}
            for (int i = 0; i < nodes.length(); i++) {{
                JSONObject n = nodes.getJSONObject(i);
                JSONObject k = n.getJSONObject("kind");
                if ("ui".equals(k.optString("node_type")) && !inactiveScreens.contains(n.getString("id"))) {{
                    runNodeEvent(k, "init", null, -1);
                }}
            }}
            updateTexts();
        }}
        startTicks();
    }}

    private void startDevHotReload() {{
        if (devServerUrl == null || devServerUrl.isEmpty() || devReloadRunning) return;
        devReloadRunning = true;
        Thread t = new Thread(() -> {{
            while (devReloadRunning) {{
                HttpURLConnection conn = null;
                try {{
                    URL url = new URL(devServerUrl + "/__aion/dev/poll?since=" + devReloadVersion);
                    conn = (HttpURLConnection) url.openConnection();
                    conn.setRequestMethod("GET");
                    conn.setConnectTimeout(4000);
                    conn.setReadTimeout(20000);
                    int code = conn.getResponseCode();
                    if (code == 200) {{
                        String body = readStream(conn.getInputStream());
                        JSONObject msg = new JSONObject(body);
                        long ver = msg.optLong("version", devReloadVersion);
                        if (ver > devReloadVersion) {{
                            devReloadVersion = ver;
                            String errMsg = msg.optString("error", "");
                            if (!errMsg.isEmpty()) {{
                                mainHandler.post(() -> Toast.makeText(
                                    MainActivity.this,
                                    "AION check error: " + errMsg,
                                    Toast.LENGTH_LONG
                                ).show());
                            }} else {{
                                JSONObject nextBundle = msg.optJSONObject("bundle");
                                String mode = msg.optString("mode", "reload");
                                if (nextBundle != null) {{
                                    boolean isRestart = "restart".equals(mode);
                                    mainHandler.post(() -> {{
                                        try {{
                                            applyBundle(nextBundle, !isRestart, isRestart);
                                            Toast.makeText(
                                                MainActivity.this,
                                                isRestart ? "AION Hot Restart" : "AION Hot Reload",
                                                Toast.LENGTH_SHORT
                                            ).show();
                                        }} catch (Exception ex) {{
                                            Toast.makeText(
                                                MainActivity.this,
                                                "Hot reload error: " + ex.getMessage(),
                                                Toast.LENGTH_LONG
                                            ).show();
                                        }}
                                    }});
                                }}
                            }}
                        }}
                    }} else if (code != 204) {{
                        Thread.sleep(1000);
                    }}
                }} catch (Exception ignored) {{
                    try {{ Thread.sleep(1000); }} catch (InterruptedException ie) {{ break; }}
                }} finally {{
                    if (conn != null) conn.disconnect();
                }}
            }}
        }}, "aion-dev-hot-reload");
        t.setDaemon(true);
        t.start();
    }}

    private View renderStage() throws Exception {{
        FrameLayout stage = new FrameLayout(this);
        JSONObject layout = bundle.getJSONObject("layout");
        JSONObject vp = layout.getJSONObject("viewport");
        JSONObject boxes = layout.getJSONObject("boxes");
        JSONArray paintOrder = layout.getJSONArray("paint_order");

        DisplayMetrics dm = getResources().getDisplayMetrics();
        float scaleX = dm.widthPixels / (float) vp.getDouble("width");
        float scaleY = dm.heightPixels / (float) vp.getDouble("height");
        float scale = Math.min(scaleX, scaleY);
        currentScale = scale;

        for (int i = 0; i < paintOrder.length(); i++) {{
            String id = paintOrder.getString(i);
            JSONObject box = boxes.optJSONObject(id);
            JSONObject ui = nodeMap.get(id);
            if (box == null || ui == null || !"ui".equals(ui.optString("node_type"))) continue;

            String widget = ui.optString("widget");
            JSONArray args = ui.optJSONArray("args");
            JSONObject body = ui.optJSONObject("body");

            View view;
            int strokePx = Math.max(1, Math.round(1.5f * scale));
            if ("BTN".equals(widget)) {{
                Button btn = new Button(this);
                btn.setAllCaps(false);
                if (Build.VERSION.SDK_INT >= 21) btn.setStateListAnimator(null);
                final float radius = getUiFloat(args, "r", 2, 8f) * scale;
                final String bgRaw = getUiString(args, "bg", 3, "#2563EB");
                final String borderRaw = getUiString(args, "border", -1, null);
                Runnable applyStyle = () -> btn.setBackground(makeBoxDrawable(
                    resolveColor(bgRaw, "#2563EB"),
                    radius,
                    borderRaw != null ? resolveColor(borderRaw, null) : null,
                    strokePx
                ));
                styleUpdaters.add(applyStyle);
                applyStyle.run();
                btn.setOnClickListener(v -> handleNodeClick(ui));
                view = btn;
            }} else if ("INP".equals(widget)) {{
                EditText inp = new EditText(this);
                final float radius = getUiFloat(args, "r", 2, 8f) * scale;
                final String bgRaw = getUiString(args, "bg", 3, "#FFFFFF");
                final String boundSig = getUiString(args, "bind", 4, null);
                final String borderRaw = getUiString(args, "border", -1, "#CBD5E1");
                final String colorRaw = getUiString(args, "color", -1, "#0F172A");
                final String phColorRaw = getUiString(args, "placeholder_color", -1, "#94A3B8");
                String inpType = getUiString(args, "type", -1, "text");
                boolean multiline = hasUiFlag(args, "multiline");
                if (multiline) {{
                    inp.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE);
                    inp.setSingleLine(false);
                    inp.setGravity(Gravity.TOP | Gravity.START);
                }} else if ("password".equalsIgnoreCase(inpType)) {{
                    inp.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
                }} else if ("email".equalsIgnoreCase(inpType)) {{
                    inp.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS);
                }} else if ("number".equalsIgnoreCase(inpType)) {{
                    inp.setInputType(InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL | InputType.TYPE_NUMBER_FLAG_SIGNED);
                }} else {{
                    inp.setInputType(InputType.TYPE_CLASS_TEXT);
                }}
                inp.setTextSize(TypedValue.COMPLEX_UNIT_PX, 14f * scale);
                int padX = Math.round(12f * scale);
                int padY = multiline ? Math.round(10f * scale) : 0;
                inp.setPadding(padX, padY, padX, padY);
                if (body != null && "text".equals(body.optString("body_kind"))) {{
                    inp.setHint(resolveText(body.getJSONObject("value").optString("template", ""), null));
                }}
                Runnable applyInpStyle = () -> {{
                    inp.setBackground(makeBoxDrawable(
                        resolveColor(bgRaw, "#FFFFFF"),
                        radius,
                        borderRaw != null ? resolveColor(borderRaw, "#CBD5E1") : null,
                        strokePx
                    ));
                    inp.setTextColor(parseColorSafe(resolveColor(colorRaw, "#0F172A"), Color.BLACK));
                    inp.setHintTextColor(parseColorSafe(resolveColor(phColorRaw, "#94A3B8"), Color.GRAY));
                    if (boundSig != null) {{
                        Object cur = signals.get(boundSig);
                        String nextStr = cur == null ? "" : formatSignalScalar(cur);
                        if (!inp.getText().toString().equals(nextStr)) {{
                            boolean prev = updatingWidgets;
                            updatingWidgets = true;
                            try {{ inp.setText(nextStr); }} finally {{ updatingWidgets = prev; }}
                        }}
                    }}
                }};
                styleUpdaters.add(applyInpStyle);
                applyInpStyle.run();
                if (boundSig != null) {{
                    inp.addTextChangedListener(new TextWatcher() {{
                        @Override public void beforeTextChanged(CharSequence s, int a, int b, int c) {{}}
                        @Override public void onTextChanged(CharSequence s, int a, int b, int c) {{
                            if (updatingWidgets) return;
                            signals.put(boundSig, coerceSignal(boundSig, s.toString()));
                            recomputeComputedSignals();
                            savePersistedSignals();
                            updateTexts();
                        }}
                        @Override public void afterTextChanged(Editable s) {{}}
                    }});
                }}
                view = inp;
            }} else if ("SEL".equals(widget) || "SELECT".equals(widget)) {{
                final float radius = getUiFloat(args, "r", 2, 8f) * scale;
                final String bgRaw = getUiString(args, "bg", 3, "#FFFFFF");
                final String boundSig = getUiString(args, "bind", 4, null);
                final String borderRaw = getUiString(args, "border", -1, "#CBD5E1");
                final String textRaw = getUiString(args, "color", -1, "#0F172A");
                final boolean isSearchable = "true".equalsIgnoreCase(getUiString(args, "searchable", -1, "false"));
                if (isSearchable) {{
                    final TextView pickerBtn = new TextView(this);
                    pickerBtn.setTextSize(TypedValue.COMPLEX_UNIT_PX, Math.max(12f, 14f * scale));
                    pickerBtn.setGravity(Gravity.CENTER_VERTICAL | Gravity.START);
                    int padH = Math.max(10, Math.round(12f * scale));
                    pickerBtn.setPadding(padH, 0, padH, 0);
                    final String placeholder = getUiString(args, "placeholder", -1, "Buscar...");
                    Runnable applySearchSel = () -> {{
                        pickerBtn.setBackground(makeBoxDrawable(
                            resolveColor(bgRaw, "#FFFFFF"),
                            radius,
                            borderRaw != null ? resolveColor(borderRaw, "#CBD5E1") : null,
                            strokePx
                        ));
                        pickerBtn.setTextColor(resolveColor(textRaw, "#0F172A"));
                        List<String[]> curOpts = extractSelectOptions(ui);
                        String curV = boundSig != null && signals.get(boundSig) != null ? formatSignalScalar(signals.get(boundSig)) : "";
                        String curLbl = curV.isEmpty() ? placeholder : curV;
                        for (String[] o : curOpts) {{
                            if (o[0].equals(curV)) {{ curLbl = resolveText(o[1], null); break; }}
                        }}
                        pickerBtn.setText(curLbl + "  ▾");
                    }};
                    styleUpdaters.add(applySearchSel);
                    applySearchSel.run();
                    pickerBtn.setOnClickListener(v -> {{
                        final List<String[]> allOpts = extractSelectOptions(ui);
                        LinearLayout box = new LinearLayout(this);
                        box.setOrientation(LinearLayout.VERTICAL);
                        int dlgPad = Math.round(16f * scale);
                        box.setPadding(dlgPad, dlgPad, dlgPad, dlgPad);
                        final EditText searchEdit = new EditText(this);
                        searchEdit.setHint(placeholder);
                        box.addView(searchEdit);
                        final android.widget.ListView listView = new android.widget.ListView(this);
                        final List<String[]> filtered = new ArrayList<>();
                        final List<String> filteredLabels = new ArrayList<>();
                        final ArrayAdapter<String> adapter = new ArrayAdapter<>(this, android.R.layout.simple_list_item_1, filteredLabels);
                        listView.setAdapter(adapter);
                        Runnable refreshFilter = () -> {{
                            String q = searchEdit.getText() == null ? "" : searchEdit.getText().toString().trim().toLowerCase();
                            filtered.clear();
                            filteredLabels.clear();
                            for (String[] o : allOpts) {{
                                String lbl = resolveText(o[1], null);
                                if (q.isEmpty() || lbl.toLowerCase().contains(q) || o[0].toLowerCase().contains(q)) {{
                                    filtered.add(o);
                                    filteredLabels.add(lbl);
                                    if (filtered.size() >= 200) break;
                                }}
                            }}
                            adapter.notifyDataSetChanged();
                        }};
                        refreshFilter.run();
                        searchEdit.addTextChangedListener(new TextWatcher() {{
                            @Override public void beforeTextChanged(CharSequence s, int st, int c, int a) {{}}
                            @Override public void onTextChanged(CharSequence s, int st, int b, int c) {{ refreshFilter.run(); }}
                            @Override public void afterTextChanged(Editable s) {{}}
                        }});
                        box.addView(listView, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, Math.round(320f * scale)));
                        final android.app.AlertDialog dlg = new android.app.AlertDialog.Builder(this)
                            .setView(box)
                            .setNegativeButton("Cerrar", null)
                            .create();
                        listView.setOnItemClickListener((parent, itemView, pos, id) -> {{
                            if (pos >= 0 && pos < filtered.size()) {{
                                String newVal = filtered.get(pos)[0];
                                if (boundSig != null) {{
                                    signals.put(boundSig, coerceSignal(boundSig, newVal));
                                    recomputeComputedSignals();
                                    savePersistedSignals();
                                }}
                                runNodeEvent(ui, "change", null, -1);
                                runNodeEvent(ui, "tap", null, -1);
                                updateTexts();
                            }}
                            dlg.dismiss();
                        }});
                        dlg.show();
                    }});
                    view = pickerBtn;
                }} else {{
                    Spinner spinner = new Spinner(this);
                    final List<String[]> opts = extractSelectOptions(ui);
                    List<String> labels = new ArrayList<>();
                    int selIdx = 0;
                    String curVal = boundSig != null && signals.get(boundSig) != null ? formatSignalScalar(signals.get(boundSig)) : "";
                    for (int oi = 0; oi < opts.size(); oi++) {{
                        labels.add(resolveText(opts.get(oi)[1], null));
                        if (opts.get(oi)[0].equals(curVal)) selIdx = oi;
                    }}
                    spinner.setAdapter(new ArrayAdapter<>(this, android.R.layout.simple_spinner_dropdown_item, labels));
                    spinner.setSelection(selIdx, false);
                    Runnable applySelStyle = () -> {{
                        spinner.setBackground(makeBoxDrawable(
                            resolveColor(bgRaw, "#FFFFFF"),
                            radius,
                            borderRaw != null ? resolveColor(borderRaw, "#CBD5E1") : null,
                            strokePx
                        ));
                        if (boundSig != null && !opts.isEmpty()) {{
                            String v = signals.get(boundSig) != null ? formatSignalScalar(signals.get(boundSig)) : "";
                            for (int oi = 0; oi < opts.size(); oi++) {{
                                if (opts.get(oi)[0].equals(v) && spinner.getSelectedItemPosition() != oi) {{
                                    boolean prev = updatingWidgets;
                                    updatingWidgets = true;
                                    try {{ spinner.setSelection(oi, false); }} finally {{ updatingWidgets = prev; }}
                                    break;
                                }}
                            }}
                        }}
                    }};
                    styleUpdaters.add(applySelStyle);
                    applySelStyle.run();
                    spinner.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener() {{
                        @Override public void onItemSelected(AdapterView<?> parent, View v, int pos, long id) {{
                            if (updatingWidgets || pos < 0 || pos >= opts.size()) return;
                            String newVal = opts.get(pos)[0];
                            String prev = boundSig != null && signals.get(boundSig) != null ? formatSignalScalar(signals.get(boundSig)) : "";
                            if (newVal.equals(prev)) return;
                            if (boundSig != null) {{
                                signals.put(boundSig, coerceSignal(boundSig, newVal));
                                recomputeComputedSignals();
                                savePersistedSignals();
                            }}
                            runNodeEvent(ui, "change", null, -1);
                            runNodeEvent(ui, "tap", null, -1);
                            updateTexts();
                        }}
                        @Override public void onNothingSelected(AdapterView<?> parent) {{}}
                    }});
                    view = spinner;
                }}
            }} else if ("SW".equals(widget) || "SWITCH".equals(widget)) {{
                Switch sw = new Switch(this);
                final String boundSig = getUiString(args, "bind", 4, null);
                sw.setChecked(boundSig != null && truthy(signals.get(boundSig)));
                Runnable syncSw = () -> {{
                    if (boundSig != null) {{
                        boolean target = truthy(signals.get(boundSig));
                        if (sw.isChecked() != target) {{
                            boolean prev = updatingWidgets;
                            updatingWidgets = true;
                            try {{ sw.setChecked(target); }} finally {{ updatingWidgets = prev; }}
                        }}
                    }}
                }};
                styleUpdaters.add(syncSw);
                sw.setOnCheckedChangeListener((btn, isChecked) -> {{
                    if (updatingWidgets) return;
                    if (boundSig != null) {{
                        signals.put(boundSig, isChecked);
                        recomputeComputedSignals();
                        savePersistedSignals();
                    }}
                    runNodeEvent(ui, "change", null, -1);
                    runNodeEvent(ui, "tap", null, -1);
                    updateTexts();
                }});
                view = sw;
            }} else if ("IMG".equals(widget)) {{
                ImageView iv = new ImageView(this);
                float radius = getUiFloat(args, "r", 2, 0f) * scale;
                iv.setScaleType("contain".equals(getUiString(args, "fit", 3, "cover"))
                    ? ImageView.ScaleType.FIT_CENTER : ImageView.ScaleType.CENTER_CROP);
                iv.setBackground(makeBoxDrawable("#E2E8F0", radius, null, 0));
                if (radius > 0f && Build.VERSION.SDK_INT >= 21) iv.setClipToOutline(true);
                JSONObject bVal = body != null ? body.optJSONObject("value") : null;
                String rawUrl = bVal != null ? resolveText(bVal.optString("template", ""), null) : "";
                if (!rawUrl.isEmpty()) {{
                    executor.execute(() -> {{
                        try (InputStream is = new URL(rawUrl).openStream()) {{
                            Bitmap bmp = BitmapFactory.decodeStream(is);
                            if (bmp != null) mainHandler.post(() -> iv.setImageBitmap(bmp));
                        }} catch (Exception ignored) {{}}
                    }});
                }}
                view = iv;
            }} else if ("ICON".equals(widget)) {{
                String colorRaw = getUiString(args, "color", 1, "#0F172A");
                JSONObject bVal = body != null ? body.optJSONObject("value") : null;
                String tpl = bVal != null ? bVal.optString("template", "") : "";
                IconView ic = new IconView(tpl, colorRaw);
                shapeViews.add(ic);
                view = ic;
            }} else if ("CANVAS".equals(widget)) {{
                String bgRaw = getUiString(args, "bg", 2, "#0F172A");
                String cmdSig = getUiString(args, "bind", 3, null);
                CanvasView cv = new CanvasView(ui, bgRaw, cmdSig, scale);
                shapeViews.add(cv);
                view = cv;
            }} else if ("PROG".equals(widget) || "RING".equals(widget)) {{
                boolean isRing = "RING".equals(widget);
                ShapeView sh = isRing
                    ? new ShapeView(true, getUiString(args, "bind", 4, null),
                        getUiString(args, "track", 2, "#E2E8F0"),
                        getUiString(args, "fill", 3, "#2563EB"),
                        getUiFloat(args, "thickness", 1, 10f) * scale, 0f)
                    : new ShapeView(false, getUiString(args, "bind", 5, null),
                        getUiString(args, "track", 3, "#E2E8F0"),
                        getUiString(args, "fill", 4, "#2563EB"),
                        0f, getUiFloat(args, "r", 2, 6f) * scale);
                shapeViews.add(sh);
                view = sh;
            }} else if ("TXT".equals(widget)) {{
                TextView txt = new TextView(this);
                float fontSize = getUiFloat(args, "size", 0, 16f);
                int weight = Math.round(getUiFloat(args, "weight", 1, 400f));
                String colorRaw = getUiString(args, "color", 2, "#0F172A");
                txt.setTextSize(TypedValue.COMPLEX_UNIT_PX, fontSize * scale);
                txt.setTextColor(parseColorSafe(resolveColor(colorRaw, "#0F172A"), Color.BLACK));
                if (hasUiFlag(args, "wrap")) {{
                    txt.setSingleLine(false);
                    txt.setGravity(Gravity.TOP | Gravity.START);
                }} else if (hasUiFlag(args, "ellipsis")) {{
                    txt.setSingleLine(true);
                    txt.setEllipsize(TextUtils.TruncateAt.END);
                    txt.setGravity(Gravity.CENTER_VERTICAL);
                }} else {{
                    txt.setGravity(Gravity.CENTER_VERTICAL);
                }}
                if (weight >= 600) txt.setTypeface(null, Typeface.BOLD);
                String tpl = (body != null && "text".equals(body.optString("body_kind")))
                    ? body.getJSONObject("value").optString("template", "") : "";
                textBindings.add(new TextBinding(txt, tpl, colorRaw));
                txt.setText(resolveText(tpl, null));
                view = txt;
            }} else if ("LIST".equals(widget) && getDynamicListSig(ui) != null) {{
                String listSig = getDynamicListSig(ui);
                ScrollView sv = new ScrollView(this);
                LinearLayout ll = new LinearLayout(this);
                boolean isHoriz = "h".equals(getUiString(args, "dir", 0, "col"))
                    || "row".equals(getUiString(args, "dir", 0, "col"));
                ll.setOrientation(isHoriz ? LinearLayout.HORIZONTAL : LinearLayout.VERTICAL);
                sv.addView(ll);
                String tplId = null;
                if (body != null && "children".equals(body.optString("body_kind"))) {{
                    JSONArray ch = body.optJSONArray("value");
                    if (ch != null && ch.length() > 0) tplId = ch.optString(0, null);
                }}
                final String finalTplId = tplId;
                Runnable populate = () -> {{
                    ll.removeAllViews();
                    Object raw = signals.get(listSig);
                    if (raw instanceof JSONArray && finalTplId != null) {{
                        JSONArray arr = (JSONArray) raw;
                        for (int idx = 0; idx < arr.length(); idx++) {{
                            Object elem = arr.opt(idx);
                            View row = buildDynamicRow(finalTplId, elem, idx);
                            if (row != null) ll.addView(row);
                        }}
                    }}
                }};
                listUpdaters.add(populate);
                populate.run();
                view = sv;
            }} else if (widget.contains(".") && extWidgetClasses.containsKey(widget)) {{
                String clsName = extWidgetClasses.get(widget);
                final JSONObject finalUi = ui;
                final JSONArray finalArgs = args;
                final float finalScale = scale;
                AionExtHost host = new AionExtHost() {{
                    @Override public Activity getActivity() {{ return MainActivity.this; }}
                    @Override public void emitEvent(String eventName, JSONObject payload) {{
                        mainHandler.post(() -> {{
                            runNodeEvent(finalUi, eventName, payload, -1);
                            updateTexts();
                        }});
                    }}
                    @Override public Object getSignal(String signalId) {{ return signals.get(signalId); }}
                    @Override public void setSignal(String signalId, Object value) {{
                        mainHandler.post(() -> {{
                            signals.put(signalId, value);
                            recomputeComputedSignals();
                            savePersistedSignals();
                            updateTexts();
                        }});
                    }}
                    @Override public void addSignalListener(Runnable listener) {{
                        if (listener != null) extSignalListeners.add(listener);
                    }}
                    @Override public void requestPermission(String permission, Runnable onGranted, Runnable onDenied) {{
                        requestExtPermission(permission, onGranted, onDenied);
                    }}
                    @Override public void showToast(String message) {{
                        mainHandler.post(() -> Toast.makeText(MainActivity.this, message == null ? "" : message, Toast.LENGTH_SHORT).show());
                    }}
                    @Override public float getScale() {{ return finalScale; }}
                    @Override public JSONArray getArgs() {{ return finalArgs; }}
                    @Override public JSONObject getUiNode() {{ return finalUi; }}
                }};
                try {{
                    Class<?> cls = Class.forName(clsName);
                    Object created = cls.getMethod("create", AionExtHost.class).invoke(null, host);
                    view = (View) created;
                }} catch (Throwable t) {{
                    TextView errTv = new TextView(this);
                    errTv.setText("EXT widget error (" + widget + "): " + t.getMessage());
                    errTv.setTextColor(Color.RED);
                    view = errTv;
                }}
            }} else {{
                final FrameLayout boxView = new FrameLayout(this);
                if ("ROOT".equals(widget)) {{
                    final String bgRaw = getUiString(args, "bg", 4, "#F8FAFC");
                    Runnable applyRoot = () -> boxView.setBackgroundColor(parseColorSafe(resolveColor(bgRaw, "#F8FAFC"), Color.WHITE));
                    styleUpdaters.add(applyRoot);
                    applyRoot.run();
                }} else if ("NAV".equals(widget)) {{
                    final String bgRaw = getUiString(args, "bg", 2, "#0F172A");
                    Runnable applyNav = () -> boxView.setBackgroundColor(parseColorSafe(resolveColor(bgRaw, "#0F172A"), Color.DKGRAY));
                    styleUpdaters.add(applyNav);
                    applyNav.run();
                }} else if ("MODAL".equals(widget)) {{
                    boxView.setBackgroundColor(Color.argb(140, 15, 23, 42));
                    boxView.setClickable(true);
                }} else if ("FLEX".equals(widget)) {{
                    final String bgRaw = getUiString(args, "bg", -1, null);
                    final String borderRaw = getUiString(args, "border", -1, null);
                    final float radius = getUiFloat(args, "r", -1, 0f) * scale;
                    if (bgRaw != null || borderRaw != null || radius > 0f) {{
                        Runnable applyFlex = () -> boxView.setBackground(makeBoxDrawable(
                            bgRaw != null ? resolveColor(bgRaw, "#00000000") : null,
                            radius,
                            borderRaw != null ? resolveColor(borderRaw, null) : null,
                            strokePx
                        ));
                        styleUpdaters.add(applyFlex);
                        applyFlex.run();
                        if (radius > 0f && Build.VERSION.SDK_INT >= 21) boxView.setClipToOutline(true);
                    }}
                    if (findEvent(ui.optJSONArray("events"), "tap") != null) {{
                        boxView.setOnClickListener(v -> handleNodeClick(ui));
                    }}
                }}
                view = boxView;
            }}

            int w = Math.max(1, Math.round((float) box.getDouble("width") * scale));
            int h = Math.max(1, Math.round((float) box.getDouble("height") * scale));
            int x = Math.round((float) box.getDouble("x") * scale);
            int y = Math.round((float) box.getDouble("y") * scale);
            String pId = box.optString("parent", null);
            if (pId != null && !pId.isEmpty() && !"null".equals(pId)) parentMap.put(id, pId);
            viewMap.put(id, view);
            FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(w, h);
            lp.leftMargin = x;
            lp.topMargin = y;
            stage.addView(view, lp);
        }}

        if (Build.VERSION.SDK_INT >= 21) {{
            for (Map.Entry<String, View> e : viewMap.entrySet()) {{
                float elevDp = effectiveElevationDp(e.getKey());
                if (elevDp > 0f) e.getValue().setElevation(elevDp * scale);
            }}
        }}
        applyRouterVisibility();
        return stage;
    }}

    private float shadowElevationDp(String shadow) {{
        if (shadow == null) return 0f;
        String s = shadow.trim().toLowerCase(Locale.US);
        if ("sm".equals(s)) return 2f;
        if ("md".equals(s)) return 6f;
        if ("lg".equals(s)) return 14f;
        return 0f;
    }}

    private float effectiveElevationDp(String id) {{
        float total = 0f;
        String cur = id;
        while (cur != null) {{
            JSONObject ui = nodeMap.get(cur);
            if (ui != null) {{
                String w = ui.optString("widget");
                if ("MODAL".equals(w)) total += 16f;
                total += shadowElevationDp(getUiString(ui.optJSONArray("args"), "shadow", -1, null));
            }}
            cur = parentMap.get(cur);
        }}
        return total;
    }}

    private String getDynamicListSig(JSONObject ui) {{
        if (ui == null || !"LIST".equals(ui.optString("widget"))) return null;
        JSONArray args = ui.optJSONArray("args");
        if (args == null) return null;
        JSONObject namedBind = getUiArgObj(args, "bind", -1);
        if (namedBind != null && "node_ref".equals(namedBind.optString("arg_kind"))) {{
            return namedBind.optString("value", null);
        }}
        for (int i = 0; i < args.length(); i++) {{
            JSONObject a = args.optJSONObject(i);
            if (a != null && "node_ref".equals(a.optString("arg_kind"))) return a.optString("value", null);
        }}
        return null;
    }}

    private View buildDynamicRow(String tplId, Object item, int index) {{
        JSONObject ui = nodeMap.get(tplId);
        if (ui == null || !isSingleNodeVisibleProp(ui)) return null;
        String w = ui.optString("widget");
        JSONArray args = ui.optJSONArray("args");
        JSONObject body = ui.optJSONObject("body");
        int strokePx = Math.max(1, Math.round(1.5f * currentScale));
        if ("TXT".equals(w)) {{
            TextView tv = new TextView(this);
            tv.setTextSize(TypedValue.COMPLEX_UNIT_PX, getUiFloat(args, "size", 0, 14f) * currentScale);
            int weight = Math.round(getUiFloat(args, "weight", 1, 400f));
            if (weight >= 600) tv.setTypeface(null, Typeface.BOLD);
            String colorHex = resolveColor(getUiString(args, "color", 2, "#0F172A"), "#0F172A");
            tv.setTextColor(parseColorSafe(colorHex, Color.BLACK));
            JSONObject bodyVal = body != null ? body.optJSONObject("value") : null;
            String tpl = bodyVal != null ? bodyVal.optString("template", "") : "";
            tv.setText(resolveText(tpl, item));
            return tv;
        }}
        if ("ICON".equals(w)) {{
            int sz = Math.max(12, Math.round(getUiFloat(args, "size", 0, 18f) * currentScale));
            String colorRaw = getUiString(args, "color", 1, "#0F172A");
            JSONObject bodyVal = body != null ? body.optJSONObject("value") : null;
            String tpl = bodyVal != null ? resolveText(bodyVal.optString("template", ""), item) : "";
            IconView ic = new IconView(tpl, colorRaw);
            ic.setLayoutParams(new LinearLayout.LayoutParams(sz, sz));
            return ic;
        }}
        if ("BTN".equals(w)) {{
            Button b = new Button(this);
            b.setAllCaps(false);
            if (Build.VERSION.SDK_INT >= 21) b.setStateListAnimator(null);
            String bgHex = resolveColor(getUiString(args, "bg", 3, "#2563EB"), "#2563EB");
            String bdRaw = getUiString(args, "border", -1, null);
            String bdHex = bdRaw != null ? resolveColor(bdRaw, null) : null;
            b.setBackground(makeBoxDrawable(bgHex, getUiFloat(args, "r", 2, 6f) * currentScale, bdHex, strokePx));
            b.setTextColor(Color.WHITE);
            if (body != null && "children".equals(body.optString("body_kind"))) {{
                JSONArray ch = body.optJSONArray("value");
                if (ch != null && ch.length() > 0) {{
                    JSONObject lbl = nodeMap.get(ch.optString(0));
                    if (lbl != null) {{
                        String lblCol = resolveColor(getUiString(lbl.optJSONArray("args"), "color", 2, "#FFFFFF"), "#FFFFFF");
                        b.setTextColor(parseColorSafe(lblCol, Color.WHITE));
                        JSONObject lblBody = lbl.optJSONObject("body");
                        JSONObject lblVal = lblBody != null ? lblBody.optJSONObject("value") : null;
                        if (lblVal != null) {{
                            b.setText(resolveText(lblVal.optString("template", ""), item));
                        }}
                    }}
                }}
            }}
            b.setOnClickListener(v -> runNodeEvent(ui, "tap", item, index));
            return b;
        }}
        LinearLayout row = new LinearLayout(this);
        String dir = getUiString(args, "dir", 0, "row");
        boolean isCol = "v".equals(dir) || "col".equals(dir);
        row.setOrientation(isCol ? LinearLayout.VERTICAL : LinearLayout.HORIZONTAL);
        row.setGravity(isCol ? Gravity.START : Gravity.CENTER_VERTICAL);
        int pad = Math.round(getUiFloat(args, "pad", -1, 8f) * currentScale);
        row.setPadding(pad, pad, pad, pad);
        String bgRaw = getUiString(args, "bg", -1, null);
        String bdRaw = getUiString(args, "border", -1, null);
        float rPx = getUiFloat(args, "r", -1, 0f) * currentScale;
        if (bgRaw != null || bdRaw != null || rPx > 0f) {{
            row.setBackground(makeBoxDrawable(
                bgRaw != null ? resolveColor(bgRaw, "#00000000") : null,
                rPx,
                bdRaw != null ? resolveColor(bdRaw, null) : null,
                strokePx
            ));
        }}
        if (body != null && "children".equals(body.optString("body_kind"))) {{
            JSONArray ch = body.optJSONArray("value");
            if (ch != null) {{
                for (int i = 0; i < ch.length(); i++) {{
                    View childView = buildDynamicRow(ch.optString(i), item, index);
                    if (childView != null) {{
                        LinearLayout.LayoutParams lp = isCol
                            ? new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT)
                            : new LinearLayout.LayoutParams(
                                i == 0 ? 0 : LinearLayout.LayoutParams.WRAP_CONTENT,
                                LinearLayout.LayoutParams.WRAP_CONTENT,
                                i == 0 ? 1f : 0f
                            );
                        row.addView(childView, lp);
                    }}
                }}
            }}
        }}
        return row;
    }}

    private void savePersistedSignals() {{
        SharedPreferences.Editor ed = getSharedPreferences("aion_persist", MODE_PRIVATE).edit();
        for (String id : persistedSignals) {{
            Object val = signals.get(id);
            if (val == null) continue;
            ed.putString(id, (val instanceof String) ? JSONObject.quote((String) val) : String.valueOf(val));
        }}
        ed.apply();
    }}

    private Object coerceSignal(String sigId, String raw) {{
        String ty = signalTypes.get(sigId);
        try {{
            if ("I32".equals(ty)) return Integer.parseInt(raw.trim());
            if ("F64".equals(ty)) return Double.parseDouble(raw.trim());
            if ("Bool".equals(ty)) return truthy(raw);
            if ("Str".equals(ty)) return raw;
        }} catch (Exception e) {{
            return "I32".equals(ty) ? (Object) Integer.valueOf(0) : (Object) Double.valueOf(0.0);
        }}
        return raw;
    }}

    private Object coerceSignalObj(String sigId, Object raw) {{
        String ty = signalTypes.get(sigId);
        if ("I32".equals(ty)) {{
            if (raw instanceof Integer) return raw;
            if (raw instanceof Number) return (int) Math.round(((Number) raw).doubleValue());
            try {{ return Integer.parseInt(String.valueOf(raw).trim()); }} catch (Exception e) {{ return 0; }}
        }}
        if ("F64".equals(ty)) {{
            if (raw instanceof Double) return raw;
            if (raw instanceof Number) return ((Number) raw).doubleValue();
            try {{ return Double.parseDouble(String.valueOf(raw).trim()); }} catch (Exception e) {{ return 0.0; }}
        }}
        if ("Bool".equals(ty)) return truthy(raw);
        if ("Str".equals(ty)) return raw == null ? "" : formatSignalScalar(raw);
        return raw;
    }}

    private List<String[]> extractSelectOptions(JSONObject ui) {{
        List<String[]> out = new ArrayList<>();
        JSONArray args = ui.optJSONArray("args");
        String optSig = getUiString(args, "options", -1, null);
        if (optSig != null && signals.get(optSig) instanceof JSONArray) {{
            String valField = getUiString(args, "value_field", -1, null);
            String lblField = getUiString(args, "label_field", -1, null);
            JSONArray dynArr = (JSONArray) signals.get(optSig);
            for (int i = 0; i < dynArr.length(); i++) {{
                Object item = dynArr.opt(i);
                if (item instanceof JSONObject) {{
                    JSONObject obj = (JSONObject) item;
                    String vf = valField != null ? valField : (obj.has("id") ? "id" : (obj.has("value") ? "value" : ""));
                    String lf = lblField != null ? lblField : (obj.has("name") ? "name" : (obj.has("label") ? "label" : vf));
                    String v = vf.isEmpty() ? "" : formatSignalScalar(obj.opt(vf));
                    String l = lf.isEmpty() ? v : formatSignalScalar(obj.opt(lf));
                    out.add(new String[]{{v, l}});
                }} else {{
                    String entry = formatSignalScalar(item);
                    int bar = entry.indexOf('|');
                    out.add(bar >= 0 ? new String[]{{entry.substring(0, bar), entry.substring(bar + 1)}} : new String[]{{entry, entry}});
                }}
            }}
            return out;
        }}
        JSONObject body = ui.optJSONObject("body");
        List<String> raw = new ArrayList<>();
        if (body != null) {{
            String bk = body.optString("body_kind");
            if ("options".equals(bk)) {{
                JSONArray arr = body.optJSONArray("value");
                if (arr != null) for (int i = 0; i < arr.length(); i++) raw.add(arr.optString(i));
            }} else if ("text".equals(bk)) {{
                JSONObject v = body.optJSONObject("value");
                String tpl = v != null ? v.optString("template", "") : "";
                for (String s : tpl.split(",")) if (!s.trim().isEmpty()) raw.add(s.trim());
            }}
        }}
        for (String entry : raw) {{
            int bar = entry.indexOf('|');
            out.add(bar >= 0 ? new String[]{{entry.substring(0, bar), entry.substring(bar + 1)}} : new String[]{{entry, entry}});
        }}
        return out;
    }}

    private boolean isSingleNodeVisibleProp(JSONObject mu) {{
        if (mu == null) return true;
        JSONObject visObj = getUiArgObj(mu.optJSONArray("args"), "visible", -1);
        if (visObj == null) return true;
        String ak = visObj.optString("arg_kind", "");
        if ("bool".equals(ak)) return visObj.optBoolean("value", true);
        if ("node_ref".equals(ak)) return truthy(signals.get(visObj.optString("value", "")));
        String sv = visObj.optString("value", "");
        if (sv.startsWith("#S") || sv.startsWith("#C")) return truthy(signals.get(sv));
        return truthy(visObj.opt("value"));
    }}

    private boolean isNodeVisible(String id) {{
        String mc = id;
        while (mc != null) {{
            JSONObject mu = nodeMap.get(mc);
            if (mu != null) {{
                if ("MODAL".equals(mu.optString("widget"))) {{
                    String ms = getUiString(mu.optJSONArray("args"), "open", 0, null);
                    if (ms != null) {{
                        Object mv = (ms.startsWith("#S") || ms.startsWith("#C")) ? signals.get(ms) : ms;
                        if (!truthy(mv)) return false;
                    }}
                }}
                if (!isSingleNodeVisibleProp(mu)) return false;
            }}
            mc = parentMap.get(mc);
        }}
        String cur = id;
        while (cur != null) {{
            String p = parentMap.get(cur);
            if (p == null) break;
            JSONObject pUi = nodeMap.get(p);
            if (pUi != null) {{
                if (getDynamicListSig(pUi) != null) return false;
                if ("ROUTER".equals(pUi.optString("widget"))) {{
                    String active = activeScreens.get(p);
                    if (active != null && !active.equals(cur)) return false;
                }}
            }}
            cur = p;
        }}
        return true;
    }}

    private void applyRouterVisibility() {{
        for (Map.Entry<String, View> e : viewMap.entrySet()) {{
            e.getValue().setVisibility(isNodeVisible(e.getKey()) ? View.VISIBLE : View.GONE);
        }}
    }}

    private void navigateTo(String targetId) {{
        for (Map.Entry<String, JSONObject> e : nodeMap.entrySet()) {{
            JSONObject ui = e.getValue();
            if ("ui".equals(ui.optString("node_type")) && "ROUTER".equals(ui.optString("widget"))) {{
                JSONObject body = ui.optJSONObject("body");
                if (body != null && "children".equals(body.optString("body_kind"))) {{
                    JSONArray ch = body.optJSONArray("value");
                    if (ch != null) {{
                        for (int i = 0; i < ch.length(); i++) {{
                            if (targetId.equals(ch.optString(i))) {{
                                activeScreens.put(e.getKey(), targetId);
                                applyRouterVisibility();
                                JSONObject screenUi = nodeMap.get(targetId);
                                if (screenUi != null) runNodeEvent(screenUi, "init", null, -1);
                                return;
                            }}
                        }}
                    }}
                }}
            }}
        }}
    }}

    private void handleNodeClick(JSONObject ui) {{
        runNodeEvent(ui, "tap", null, -1);
    }}

    private void expandActionList(JSONObject act, int depth, List<JSONObject> out) {{
        if (act == null || depth > 8) return;
        String actKind = act.optString("action_kind");
        if ("block".equals(actKind)) {{
            JSONArray acts = act.optJSONArray("actions");
            if (acts != null) {{
                for (int i = 0; i < acts.length(); i++) {{
                    expandActionList(acts.optJSONObject(i), depth + 1, out);
                }}
            }}
            return;
        }}
        if ("run".equals(actKind)) {{
            String actId = act.optString("action", act.optString("id", act.optString("target", "")));
            JSONObject actNode = !actId.isEmpty() ? nodeMap.get(actId) : null;
            if (actNode != null && "action".equals(actNode.optString("node_type"))) {{
                JSONArray acts = actNode.optJSONArray("actions");
                if (acts != null) {{
                    for (int i = 0; i < acts.length(); i++) {{
                        expandActionList(acts.optJSONObject(i), depth + 1, out);
                    }}
                }}
            }}
            return;
        }}
        if ("generic".equals(actKind) && "RUN".equals(act.optString("name"))) {{
            JSONArray gArgs = act.optJSONArray("args");
            JSONObject first = (gArgs != null && gArgs.length() > 0) ? gArgs.optJSONObject(0) : null;
            JSONObject fk = first != null ? first.optJSONObject("kind") : null;
            String actId = fk != null ? fk.optString("value", null) : null;
            JSONObject actNode = actId != null ? nodeMap.get(actId) : null;
            if (actNode != null && "action".equals(actNode.optString("node_type"))) {{
                JSONArray acts = actNode.optJSONArray("actions");
                if (acts != null) {{
                    for (int i = 0; i < acts.length(); i++) {{
                        expandActionList(acts.optJSONObject(i), depth + 1, out);
                    }}
                }}
            }}
            return;
        }}
        out.add(act);
    }}

    private void runNodeEvent(JSONObject ui, String eventName, Object itemCtx, int indexCtx) {{
        JSONArray events = ui.optJSONArray("events");
        if (events == null) return;
        List<JSONObject> chain = new ArrayList<>();
        for (int ei = 0; ei < events.length(); ei++) {{
            JSONObject handler = events.optJSONObject(ei);
            if (handler == null || !eventName.equals(handler.optString("event"))) continue;
            JSONObject hAct = handler.optJSONObject("action");
            if (hAct == null) continue;
            JSONObject guardExpr = handler.optJSONObject("guard");
            if (guardExpr != null && !truthy(evalExpr(guardExpr, null, itemCtx, indexCtx))) continue;
            expandActionList(hAct, 0, chain);
        }}
        if (!chain.isEmpty()) {{
            runActionChain(ui, events, chain, 0, itemCtx, indexCtx, !"err".equals(eventName) && !"loading".equals(eventName));
        }}
    }}

    private void runActionChain(JSONObject ui, JSONArray events, List<JSONObject> chain, int startIdx, Object itemCtx, int indexCtx, boolean allowLoading) {{
        for (int idx = startIdx; idx < chain.size(); idx++) {{
            JSONObject act = chain.get(idx);
            if (act == null) continue;
            String actKind = act.optString("action_kind");
            if ("generic".equals(actKind)) {{
                String gName = act.optString("name");
                JSONArray gArgs = act.optJSONArray("args");
                int dotIdx = gName.indexOf('.');
                if (dotIdx > 0) {{
                    String alias = gName.substring(0, dotIdx);
                    String method = gName.substring(dotIdx + 1);
                    invokeSqlite(alias, method, gArgs, null, itemCtx, indexCtx);
                    continue;
                }}
                if ("NAV".equals(gName) && gArgs != null && gArgs.length() > 0) {{
                    JSONObject first = gArgs.optJSONObject(0);
                    JSONObject fk = first != null ? first.optJSONObject("kind") : null;
                    if (fk != null) {{
                        String target = fk.optString("value", null);
                        if (target != null) navigateTo(target);
                    }}
                    continue;
                }}
                if ("BEEP".equals(gName)) {{
                    aionBeep();
                    continue;
                }}
                if ("CLIPBOARD".equals(gName) && gArgs != null && gArgs.length() > 0) {{
                    Object txt = evalExpr(gArgs.optJSONObject(0), null, itemCtx, indexCtx);
                    aionClipboard(txt == null ? "" : String.valueOf(txt));
                    continue;
                }}
                if ("NOTIFY".equals(gName) && gArgs != null && gArgs.length() >= 2) {{
                    Object t = evalExpr(gArgs.optJSONObject(0), null, itemCtx, indexCtx);
                    Object b = evalExpr(gArgs.optJSONObject(1), null, itemCtx, indexCtx);
                    aionNotify(
                        resolveText(t == null ? "" : String.valueOf(t), itemCtx),
                        resolveText(b == null ? "" : String.valueOf(b), itemCtx)
                    );
                    continue;
                }}
                if ("SETAT".equals(gName) && gArgs != null && gArgs.length() >= 3) {{
                    JSONObject a0 = gArgs.optJSONObject(0);
                    JSONObject k0 = a0 != null ? a0.optJSONObject("kind") : null;
                    String sigId = k0 != null ? k0.optString("value", null) : null;
                    int at = (int) toNum(evalExpr(gArgs.optJSONObject(1), null, itemCtx, indexCtx));
                    Object val = evalExpr(gArgs.optJSONObject(2), null, itemCtx, indexCtx);
                    if (sigId != null && signals.get(sigId) instanceof JSONArray) {{
                        JSONArray cur = (JSONArray) signals.get(sigId);
                        if (at >= 0 && at < cur.length()) {{
                            JSONArray next = new JSONArray();
                            for (int i = 0; i < cur.length(); i++) next.put(i == at ? val : cur.opt(i));
                            signals.put(sigId, next);
                            recomputeComputedSignals();
                            savePersistedSignals();
                            updateTexts();
                        }}
                    }}
                    continue;
                }}
                if ("PUSH".equals(gName) && gArgs != null && gArgs.length() >= 2) {{
                    JSONObject a0 = gArgs.optJSONObject(0);
                    JSONObject k0 = a0 != null ? a0.optJSONObject("kind") : null;
                    String sigId = k0 != null ? k0.optString("value", null) : null;
                    Object elem = evalExpr(gArgs.optJSONObject(1), null, itemCtx, indexCtx);
                    if (sigId != null) {{
                        JSONArray cur = (signals.get(sigId) instanceof JSONArray) ? (JSONArray) signals.get(sigId) : new JSONArray();
                        cur.put(elem);
                        signals.put(sigId, cur);
                        recomputeComputedSignals();
                        savePersistedSignals();
                        updateTexts();
                    }}
                    continue;
                }}
                if ("REMOVE".equals(gName) && gArgs != null && gArgs.length() >= 2) {{
                    JSONObject a0 = gArgs.optJSONObject(0);
                    JSONObject k0 = a0 != null ? a0.optJSONObject("kind") : null;
                    String sigId = k0 != null ? k0.optString("value", null) : null;
                    Object idxObj = evalExpr(gArgs.optJSONObject(1), null, itemCtx, indexCtx);
                    if (sigId != null && signals.get(sigId) instanceof JSONArray) {{
                        JSONArray cur = (JSONArray) signals.get(sigId);
                        JSONArray next = new JSONArray();
                        if (idxObj instanceof Number) {{
                            int rmIdx = ((Number) idxObj).intValue();
                            for (int i = 0; i < cur.length(); i++) if (i != rmIdx) next.put(cur.opt(i));
                        }} else if (indexCtx >= 0) {{
                            for (int i = 0; i < cur.length(); i++) if (i != indexCtx) next.put(cur.opt(i));
                        }} else {{
                            String match = String.valueOf(idxObj);
                            boolean removed = false;
                            for (int i = 0; i < cur.length(); i++) {{
                                if (!removed && match.equals(String.valueOf(cur.opt(i)))) {{
                                    removed = true;
                                }} else {{
                                    next.put(cur.opt(i));
                                }}
                            }}
                        }}
                        signals.put(sigId, next);
                        recomputeComputedSignals();
                        savePersistedSignals();
                        updateTexts();
                    }}
                    continue;
                }}
                if ("UPDATE_WHERE".equals(gName) && gArgs != null && gArgs.length() >= 4) {{
                    JSONObject a0 = gArgs.optJSONObject(0);
                    JSONObject k0 = a0 != null ? a0.optJSONObject("kind") : null;
                    String sigId = k0 != null ? k0.optString("value", null) : null;
                    Object fieldObj = evalExpr(gArgs.optJSONObject(1), null, itemCtx, indexCtx);
                    String fieldName = fieldObj == null ? "" : String.valueOf(fieldObj);
                    Object matchVal = evalExpr(gArgs.optJSONObject(2), null, itemCtx, indexCtx);
                    Object patchObj = evalExpr(gArgs.optJSONObject(3), null, itemCtx, indexCtx);
                    if (sigId != null && signals.get(sigId) instanceof JSONArray && patchObj instanceof JSONObject) {{
                        JSONArray cur = (JSONArray) signals.get(sigId);
                        JSONObject patch = (JSONObject) patchObj;
                        JSONArray next = new JSONArray();
                        for (int i = 0; i < cur.length(); i++) {{
                            Object el = cur.opt(i);
                            if (el instanceof JSONObject) {{
                                JSONObject obj = (JSONObject) el;
                                Object curVal = obj.opt(fieldName);
                                if (valuesEqual(curVal, matchVal)) {{
                                    JSONObject copy = new JSONObject();
                                    java.util.Iterator<String> it = obj.keys();
                                    while (it.hasNext()) {{
                                        String k = it.next();
                                        try {{ copy.put(k, obj.opt(k)); }} catch (Exception ignored) {{}}
                                    }}
                                    java.util.Iterator<String> pit = patch.keys();
                                    while (pit.hasNext()) {{
                                        String pk = pit.next();
                                        try {{ copy.put(pk, patch.opt(pk)); }} catch (Exception ignored) {{}}
                                    }}
                                    next.put(copy);
                                }} else {{
                                    next.put(obj);
                                }}
                            }} else {{
                                next.put(el);
                            }}
                        }}
                        signals.put(sigId, next);
                        recomputeComputedSignals();
                        savePersistedSignals();
                        updateTexts();
                    }}
                    continue;
                }}
                if ("REMOVE_WHERE".equals(gName) && gArgs != null && gArgs.length() >= 3) {{
                    JSONObject a0 = gArgs.optJSONObject(0);
                    JSONObject k0 = a0 != null ? a0.optJSONObject("kind") : null;
                    String sigId = k0 != null ? k0.optString("value", null) : null;
                    Object fieldObj = evalExpr(gArgs.optJSONObject(1), null, itemCtx, indexCtx);
                    String fieldName = fieldObj == null ? "" : String.valueOf(fieldObj);
                    Object matchVal = evalExpr(gArgs.optJSONObject(2), null, itemCtx, indexCtx);
                    if (sigId != null && signals.get(sigId) instanceof JSONArray) {{
                        JSONArray cur = (JSONArray) signals.get(sigId);
                        JSONArray next = new JSONArray();
                        for (int i = 0; i < cur.length(); i++) {{
                            Object el = cur.opt(i);
                            if (el instanceof JSONObject) {{
                                Object curVal = ((JSONObject) el).opt(fieldName);
                                if (!valuesEqual(curVal, matchVal)) {{
                                    next.put(el);
                                }}
                            }} else {{
                                next.put(el);
                            }}
                        }}
                        signals.put(sigId, next);
                        recomputeComputedSignals();
                        savePersistedSignals();
                        updateTexts();
                    }}
                    continue;
                }}
                continue;
            }}
            if ("set".equals(actKind)) {{
                String sigId = act.optString("signal");
                signals.put(sigId, coerceSignalObj(sigId, evalExpr(act.optJSONObject("value"), null, itemCtx, indexCtx)));
                recomputeComputedSignals();
                savePersistedSignals();
                updateTexts();
                continue;
            }}
            if ("toast".equals(actKind)) {{
                Object msg = evalExpr(act.optJSONObject("message"), null, itemCtx, indexCtx);
                String text = resolveText(msg == null ? "" : String.valueOf(msg), itemCtx);
                Toast.makeText(this, text, Toast.LENGTH_SHORT).show();
                continue;
            }}
            if (!"call".equals(actKind)) continue;

            String apiId = act.optString("api");
            JSONObject apiNode = nodeMap.get(apiId);
            if (apiNode == null) continue;

            if (allowLoading && findEvent(events, "loading") != null) {{
                runNodeEvent(ui, "loading", itemCtx, indexCtx);
            }}

            final String method = apiNode.optString("method", "POST").toUpperCase(Locale.US);
            String rawPath = apiNode.optString("path", "/");
            String srvRef = apiNode.optString("srv_ref", "");
            JSONObject srvNode = !srvRef.isEmpty() ? nodeMap.get(srvRef) : null;
            String base = apiBaseUrl.replaceAll("/+$", "");
            String authHeader = null;
            if (srvNode != null && "srv".equals(srvNode.optString("node_type"))
                    && "REMOTE".equalsIgnoreCase(srvNode.optString("protocol", ""))) {{
                String remoteUrl = getSrvProp(srvNode, "url");
                if (remoteUrl != null && !remoteUrl.isEmpty()) base = remoteUrl.replaceAll("/+$", "");
                String authProp = getSrvProp(srvNode, "auth");
                if (authProp != null && !authProp.isEmpty()) {{
                    if (authProp.startsWith("#S") || authProp.startsWith("#C")) {{
                        Object tok = signals.get(authProp);
                        if (tok != null && !String.valueOf(tok).isEmpty()) authHeader = "Bearer " + tok;
                    }} else {{
                        String resolvedAuth = resolveText(authProp, itemCtx);
                        if (!resolvedAuth.isEmpty()) authHeader = resolvedAuth;
                    }}
                }}
            }}

            Object payloadObj = evalExpr(act.optJSONObject("payload"), null, itemCtx, indexCtx);
            JSONObject remaining = new JSONObject();
            if (payloadObj instanceof JSONObject) {{
                JSONObject src = (JSONObject) payloadObj;
                Iterator<String> pk = src.keys();
                while (pk.hasNext()) {{
                    String k = pk.next();
                    try {{ remaining.put(k, src.opt(k)); }} catch (Exception ignored) {{}}
                }}
            }}
            String resolvedPath = substituteRouteParams(rawPath, remaining);
            String finalUrlStr = base + resolvedPath;
            if (("GET".equals(method) || "DELETE".equals(method)) && remaining.length() > 0) {{
                StringBuilder qs = new StringBuilder();
                Iterator<String> qk = remaining.keys();
                while (qk.hasNext()) {{
                    String k = qk.next();
                    Object v = remaining.opt(k);
                    if (v == null || v == JSONObject.NULL) continue;
                    if (qs.length() > 0) qs.append('&');
                    try {{
                        qs.append(URLEncoder.encode(k, "UTF-8")).append('=').append(URLEncoder.encode(String.valueOf(v), "UTF-8"));
                    }} catch (Exception ignored) {{}}
                }}
                if (qs.length() > 0) {{
                    finalUrlStr += (finalUrlStr.contains("?") ? "&" : "?") + qs;
                }}
            }}

            final String reqUrl = finalUrlStr;
            final String reqAuth = authHeader;
            final String bodyJson = remaining.toString();
            final int nextIdx = idx + 1;

            executor.execute(() -> {{
                try {{
                    URL url = new URL(reqUrl);
                    HttpURLConnection conn = (HttpURLConnection) url.openConnection();
                    conn.setRequestMethod(method);
                    conn.setConnectTimeout(8000);
                    conn.setReadTimeout(8000);
                    conn.setRequestProperty("Content-Type", "application/json");
                    conn.setRequestProperty("Accept", "application/json");
                    if (reqAuth != null) conn.setRequestProperty("Authorization", reqAuth);
                    if (!"GET".equals(method) && !"DELETE".equals(method)) {{
                        conn.setDoOutput(true);
                        try (OutputStream os = conn.getOutputStream()) {{
                            os.write(bodyJson.getBytes(StandardCharsets.UTF_8));
                        }}
                    }}
                    int status = conn.getResponseCode();
                    InputStream is = status >= 400 ? conn.getErrorStream() : conn.getInputStream();
                    String respText = is != null ? readStream(is) : "{{}}";
                    if (status < 200 || status >= 300) {{
                        throw new RuntimeException("HTTP " + status);
                    }}
                    Object data = new JSONTokener(respText).nextValue();
                    mainHandler.post(() -> {{
                        JSONObject bind = act.optJSONObject("bind");
                        if (bind != null) {{
                            String sigId = bind.optString("signal");
                            Object val = evalExpr(bind.optJSONObject("value"), data, itemCtx, indexCtx);
                            signals.put(sigId, val);
                            recomputeComputedSignals();
                            savePersistedSignals();
                            updateTexts();
                        }}
                        if (nextIdx < chain.size()) {{
                            runActionChain(ui, events, chain, nextIdx, itemCtx, indexCtx, allowLoading);
                        }}
                    }});
                }} catch (Exception ex) {{
                    mainHandler.post(() -> {{
                        if (findEvent(events, "err") != null) {{
                            runNodeEvent(ui, "err", itemCtx, indexCtx);
                        }} else {{
                            Toast.makeText(MainActivity.this, "Error: " + ex.getMessage(), Toast.LENGTH_SHORT).show();
                        }}
                    }});
                }}
            }});
            return;
        }}
    }}

    private String getSrvProp(JSONObject srvNode, String key) {{
        JSONArray props = srvNode.optJSONArray("props");
        if (props == null) return null;
        for (int i = 0; i < props.length(); i++) {{
            JSONObject p = props.optJSONObject(i);
            if (p != null && key.equals(p.optString("key"))) {{
                JSONObject valObj = p.optJSONObject("value");
                if (valObj != null && valObj.has("value")) return String.valueOf(valObj.opt("value"));
                Object direct = p.opt("value");
                return direct != null ? String.valueOf(direct) : null;
            }}
        }}
        return null;
    }}

    private String substituteRouteParams(String path, JSONObject remaining) {{
        if (path == null || remaining == null || remaining.length() == 0) return path == null ? "/" : path;
        String out = path;
        List<String> matched = new ArrayList<>();
        Iterator<String> keys = remaining.keys();
        while (keys.hasNext()) {{
            String k = keys.next();
            String tokColon = ":" + k;
            String tokBrace = "{{" + k + "}}";
            if (out.contains(tokColon) || out.contains(tokBrace)) {{
                String enc = String.valueOf(remaining.opt(k));
                try {{ enc = URLEncoder.encode(enc, "UTF-8"); }} catch (Exception ignored) {{}}
                out = out.replace(tokColon, enc).replace(tokBrace, enc);
                matched.add(k);
            }}
        }}
        for (String k : matched) remaining.remove(k);
        return out;
    }}

    private JSONObject findEvent(JSONArray events, String name) {{
        for (int i = 0; i < events.length(); i++) {{
            JSONObject ev = events.optJSONObject(i);
            if (ev != null && name.equals(ev.optString("event"))) return ev;
        }}
        return null;
    }}

    private Object invokeSqlite(String alias, String method, JSONArray argExprs, Object resObj, Object itemCtx, int indexCtx) {{
        try {{
            if ("open".equals(method)) {{
                String rawPath = String.valueOf(argExprs != null && argExprs.length() > 0 ? evalExpr(argExprs.optJSONObject(0), resObj, itemCtx, indexCtx) : "aion.db");
                SQLiteDatabase db = ":memory:".equals(rawPath)
                    ? SQLiteDatabase.create(null)
                    : SQLiteDatabase.openOrCreateDatabase(getDatabasePath(rawPath), null);
                SQLiteDatabase prev = sqliteDbs.put(alias, db);
                if (prev != null && prev != db && prev.isOpen()) prev.close();
                return null;
            }}
            SQLiteDatabase db = sqliteDbs.get(alias);
            if (db == null || !db.isOpen()) return null;
            if ("tx_begin".equals(method)) {{ db.beginTransaction(); return null; }}
            if ("tx_commit".equals(method)) {{ db.setTransactionSuccessful(); db.endTransaction(); return null; }}
            if ("tx_rollback".equals(method)) {{ if (db.inTransaction()) db.endTransaction(); return null; }}
            if ("raw_exec".equals(method)) {{
                String sql = String.valueOf(argExprs != null && argExprs.length() > 0 ? evalExpr(argExprs.optJSONObject(0), resObj, itemCtx, indexCtx) : "");
                for (String stmt : sql.split(";")) {{
                    String trimmed = stmt.trim();
                    if (!trimmed.isEmpty()) db.execSQL(trimmed);
                }}
                return null;
            }}
            if ("exec".equals(method)) {{
                String sql = String.valueOf(argExprs != null && argExprs.length() > 0 ? evalExpr(argExprs.optJSONObject(0), resObj, itemCtx, indexCtx) : "");
                Object paramsO = (argExprs != null && argExprs.length() > 1) ? evalExpr(argExprs.optJSONObject(1), resObj, itemCtx, indexCtx) : null;
                SQLiteStatement st = db.compileStatement(sql);
                try {{
                    if (paramsO instanceof JSONArray) {{
                        JSONArray pa = (JSONArray) paramsO;
                        for (int i = 0; i < pa.length(); i++) {{
                            Object pv = pa.opt(i);
                            if (pv == null || pv == JSONObject.NULL) st.bindNull(i + 1);
                            else if (pv instanceof Boolean) st.bindLong(i + 1, ((Boolean) pv) ? 1L : 0L);
                            else if (pv instanceof Integer || pv instanceof Long) st.bindLong(i + 1, ((Number) pv).longValue());
                            else if (pv instanceof Number) st.bindDouble(i + 1, ((Number) pv).doubleValue());
                            else st.bindString(i + 1, String.valueOf(pv));
                        }}
                    }}
                    return st.executeUpdateDelete();
                }} finally {{
                    st.close();
                }}
            }}
            if ("query".equals(method) || "query_one".equals(method)) {{
                String sql = String.valueOf(argExprs != null && argExprs.length() > 0 ? evalExpr(argExprs.optJSONObject(0), resObj, itemCtx, indexCtx) : "");
                Object paramsO = (argExprs != null && argExprs.length() > 1) ? evalExpr(argExprs.optJSONObject(1), resObj, itemCtx, indexCtx) : null;
                String[] bindArgs = null;
                if (paramsO instanceof JSONArray) {{
                    JSONArray pa = (JSONArray) paramsO;
                    bindArgs = new String[pa.length()];
                    for (int i = 0; i < pa.length(); i++) {{
                        Object pv = pa.opt(i);
                        bindArgs[i] = (pv == null || pv == JSONObject.NULL) ? "" : String.valueOf(pv);
                    }}
                }}
                JSONArray rows = new JSONArray();
                Cursor c = db.rawQuery(sql, bindArgs);
                try {{
                    String[] cols = c.getColumnNames();
                    while (c.moveToNext()) {{
                        JSONObject row = new JSONObject();
                        for (int i = 0; i < cols.length; i++) {{
                            int t = c.getType(i);
                            if (t == Cursor.FIELD_TYPE_INTEGER) row.put(cols[i], c.getLong(i));
                            else if (t == Cursor.FIELD_TYPE_FLOAT) row.put(cols[i], c.getDouble(i));
                            else if (t == Cursor.FIELD_TYPE_STRING) row.put(cols[i], c.getString(i));
                            else row.put(cols[i], JSONObject.NULL);
                        }}
                        rows.put(row);
                    }}
                }} finally {{
                    c.close();
                }}
                if ("query_one".equals(method)) return rows.length() > 0 ? rows.opt(0) : null;
                return rows;
            }}
        }} catch (Exception e) {{
            Toast.makeText(this, "SQLite error: " + e.getMessage(), Toast.LENGTH_SHORT).show();
        }}
        return null;
    }}

    private Object evalExpr(JSONObject expr, Object resObj, Object itemCtx, int indexCtx) {{
        if (expr == null) return null;
        JSONObject kind = expr.optJSONObject("kind");
        if (kind == null) return null;
        String k = kind.optString("expr_kind");
        if ("int".equals(k) || "float".equals(k) || "str".equals(k) || "bool".equals(k)) {{
            return kind.opt("value");
        }}
        if ("node_ref".equals(k)) {{
            return signals.get(kind.optString("value"));
        }}
        if ("ident".equals(k)) {{
            String idName = kind.optString("value");
            if ("res".equals(idName)) return resObj;
            if ("item".equals(idName)) return itemCtx;
            if ("index".equals(idName)) return indexCtx;
            return null;
        }}
        if ("member".equals(k)) {{
            JSONObject v = kind.optJSONObject("value");
            Object obj = evalExpr(v.optJSONObject("object"), resObj, itemCtx, indexCtx);
            if (obj instanceof JSONObject) {{
                return ((JSONObject) obj).opt(v.optString("field"));
            }}
            return null;
        }}
        if ("object".equals(k)) {{
            JSONArray pairs = kind.optJSONArray("value");
            JSONObject out = new JSONObject();
            if (pairs != null) {{
                for (int i = 0; i < pairs.length(); i++) {{
                    JSONArray pair = pairs.optJSONArray(i);
                    if (pair != null && pair.length() == 2) {{
                        try {{
                            out.put(pair.getString(0), evalExpr(pair.getJSONObject(1), resObj, itemCtx, indexCtx));
                        }} catch (Exception ignored) {{}}
                    }}
                }}
            }}
            return out;
        }}
        if ("list".equals(k)) {{
            JSONArray items = kind.optJSONArray("value");
            JSONArray out = new JSONArray();
            if (items != null) {{
                for (int i = 0; i < items.length(); i++) {{
                    out.put(evalExpr(items.optJSONObject(i), resObj, itemCtx, indexCtx));
                }}
            }}
            return out;
        }}
        if ("call".equals(k)) {{
            JSONObject cv = kind.optJSONObject("value");
            JSONObject callee = cv != null ? cv.optJSONObject("callee") : null;
            JSONObject ck = callee != null ? callee.optJSONObject("kind") : null;
            JSONArray cargs = cv != null ? cv.optJSONArray("args") : null;
            if (ck != null && "member".equals(ck.optString("expr_kind"))) {{
                JSONObject mv = ck.optJSONObject("value");
                JSONObject obj = mv != null ? mv.optJSONObject("object") : null;
                JSONObject ok = obj != null ? obj.optJSONObject("kind") : null;
                String alias = ok != null ? ok.optString("value") : "";
                String method = mv != null ? mv.optString("field") : "";
                return invokeSqlite(alias, method, cargs, resObj, itemCtx, indexCtx);
            }}
            String cn = ck != null ? ck.optString("value") : "";
            if ("UID".equals(cn)) return UUID.randomUUID().toString();
            if ("NOW".equals(cn)) return (double) System.currentTimeMillis();
            if ("FMT_TIME".equals(cn)) {{
                long s = Math.max(0L, (long) Math.floor(toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0)));
                long h = s / 3600L, m = (s % 3600L) / 60L, r = s % 60L;
                return h > 0 ? String.format(Locale.US, "%02d:%02d:%02d", h, m, r) : String.format(Locale.US, "%02d:%02d", m, r);
            }}
            if ("FMT_MONEY".equals(cn)) {{
                double amt = toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0);
                Object symO = (cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : "$";
                return String.valueOf(symO == null ? "$" : symO) + String.format(Locale.US, "%,.2f", amt);
            }}
            if ("SUM".equals(cn)) {{
                Object arrO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                Object fldO = (cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : null;
                String fld = fldO != null ? String.valueOf(fldO) : null;
                double sum = 0.0;
                if (arrO instanceof JSONArray) {{
                    JSONArray ja = (JSONArray) arrO;
                    for (int i = 0; i < ja.length(); i++) {{
                        Object el = ja.opt(i);
                        sum += toNum(fld != null && el instanceof JSONObject ? ((JSONObject) el).opt(fld) : el);
                    }}
                }}
                return sum;
            }}
            if ("SUM_WHERE".equals(cn)) {{
                Object arrO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                String sf = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : "");
                String wf = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(2), resObj, itemCtx, indexCtx) : "");
                String mv = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(3), resObj, itemCtx, indexCtx) : "");
                double sum = 0.0;
                if (arrO instanceof JSONArray) {{
                    JSONArray ja = (JSONArray) arrO;
                    for (int i = 0; i < ja.length(); i++) {{
                        Object el = ja.opt(i);
                        if (el instanceof JSONObject) {{
                            JSONObject jo = (JSONObject) el;
                            if (mv.equals(String.valueOf(jo.opt(wf)))) sum += toNum(jo.opt(sf));
                        }}
                    }}
                }}
                return sum;
            }}
            if ("COUNT".equals(cn)) {{
                Object arrO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                return (arrO instanceof JSONArray) ? ((JSONArray) arrO).length() : 0;
            }}
            if ("COUNT_WHERE".equals(cn)) {{
                Object arrO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                String wf = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : "");
                String mv = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(2), resObj, itemCtx, indexCtx) : "");
                int count = 0;
                if (arrO instanceof JSONArray) {{
                    JSONArray ja = (JSONArray) arrO;
                    for (int i = 0; i < ja.length(); i++) {{
                        Object el = ja.opt(i);
                        if (el instanceof JSONObject && mv.equals(String.valueOf(((JSONObject) el).opt(wf)))) count++;
                    }}
                }}
                return count;
            }}
            if ("MIN".equals(cn)) {{
                double a = toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0);
                double b = toNum((cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : 0);
                return Math.min(a, b);
            }}
            if ("MAX".equals(cn)) {{
                double a = toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0);
                double b = toNum((cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : 0);
                return Math.max(a, b);
            }}
            if ("CLAMP".equals(cn)) {{
                double v = toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0);
                double lo = toNum((cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : 0);
                double hi = toNum((cargs != null && cargs.length() > 2) ? evalExpr(cargs.optJSONObject(2), resObj, itemCtx, indexCtx) : lo);
                return Math.min(Math.max(v, Math.min(lo, hi)), Math.max(lo, hi));
            }}
            if ("MAP_GET".equals(cn)) {{
                Object obj = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                String key = String.valueOf((cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : "");
                Object def = (cargs != null && cargs.length() > 2) ? evalExpr(cargs.optJSONObject(2), resObj, itemCtx, indexCtx) : null;
                if (obj instanceof JSONObject && ((JSONObject) obj).has(key)) return ((JSONObject) obj).opt(key);
                return def;
            }}
            if ("FILTER".equals(cn)) {{
                Object arrO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                String wf = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : "");
                String mv = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(2), resObj, itemCtx, indexCtx) : "");
                JSONArray out = new JSONArray();
                if (arrO instanceof JSONArray) {{
                    JSONArray ja = (JSONArray) arrO;
                    for (int i = 0; i < ja.length(); i++) {{
                        Object el = ja.opt(i);
                        if (el instanceof JSONObject && mv.equals(String.valueOf(((JSONObject) el).opt(wf)))) out.put(el);
                    }}
                }}
                return out;
            }}
            if ("FILTER_CONTAINS".equals(cn)) {{
                Object arrO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                String fld = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : "");
                String q = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(2), resObj, itemCtx, indexCtx) : "").trim().toLowerCase(Locale.US);
                JSONArray out = new JSONArray();
                if (arrO instanceof JSONArray) {{
                    JSONArray ja = (JSONArray) arrO;
                    for (int i = 0; i < ja.length(); i++) {{
                        Object el = ja.opt(i);
                        if (q.isEmpty()) {{ out.put(el); continue; }}
                        Object val = (el instanceof JSONObject) ? ((JSONObject) el).opt(fld) : el;
                        if (String.valueOf(val == null ? "" : val).toLowerCase(Locale.US).contains(q)) out.put(el);
                    }}
                }}
                return out;
            }}
            if ("SORT_BY".equals(cn)) {{
                Object arrO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                final String fld = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : "");
                final boolean desc = "desc".equalsIgnoreCase(String.valueOf((cargs != null && cargs.length() > 2) ? evalExpr(cargs.optJSONObject(2), resObj, itemCtx, indexCtx) : "asc"));
                List<Object> list = new ArrayList<>();
                if (arrO instanceof JSONArray) {{
                    JSONArray ja = (JSONArray) arrO;
                    for (int i = 0; i < ja.length(); i++) list.add(ja.opt(i));
                }}
                java.util.Collections.sort(list, (a, b) -> {{
                    Object av = (a instanceof JSONObject) ? ((JSONObject) a).opt(fld) : a;
                    Object bv = (b instanceof JSONObject) ? ((JSONObject) b).opt(fld) : b;
                    int cmp = (av instanceof Number && bv instanceof Number)
                        ? Double.compare(((Number) av).doubleValue(), ((Number) bv).doubleValue())
                        : String.valueOf(av == null ? "" : av).compareTo(String.valueOf(bv == null ? "" : bv));
                    return desc ? -cmp : cmp;
                }});
                JSONArray out = new JSONArray();
                for (Object el : list) out.put(el);
                return out;
            }}
            if ("ABS".equals(cn)) return Math.abs(toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0));
            if ("FLOOR".equals(cn)) return Math.floor(toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0));
            if ("CEIL".equals(cn)) return Math.ceil(toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0));
            if ("TO_INT".equals(cn)) return (int) toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0);
            if ("TO_FLOAT".equals(cn)) return toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0);
            if ("TO_STR".equals(cn)) {{ Object v = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : ""; return v == null ? "" : String.valueOf(v); }}
            if ("TRIM".equals(cn)) {{ Object v = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : ""; return v == null ? "" : String.valueOf(v).trim(); }}
            if ("LOWER".equals(cn)) {{ Object v = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : ""; return v == null ? "" : String.valueOf(v).toLowerCase(Locale.US); }}
            if ("UPPER".equals(cn)) {{ Object v = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : ""; return v == null ? "" : String.valueOf(v).toUpperCase(Locale.US); }}
            if ("LEN".equals(cn)) {{
                Object v = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                if (v instanceof JSONArray) return ((JSONArray) v).length();
                if (v instanceof JSONObject) return ((JSONObject) v).length();
                return v == null ? 0 : String.valueOf(v).length();
            }}
            if ("CONTAINS".equals(cn)) {{
                Object h = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                String n = String.valueOf((cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : "");
                if (h instanceof JSONObject) return ((JSONObject) h).has(n);
                if (h instanceof JSONArray) {{
                    JSONArray ja = (JSONArray) h;
                    for (int i = 0; i < ja.length(); i++) if (n.equals(String.valueOf(ja.opt(i)))) return true;
                    return false;
                }}
                return h != null && String.valueOf(h).contains(n);
            }}
            if ("ROUND".equals(cn)) {{
                double v = toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0);
                int dec = (int) toNum((cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : 0);
                double f = Math.pow(10.0, dec);
                return Math.round(v * f) / f;
            }}
            if ("FMT_DATE".equals(cn)) {{
                Object rawO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                Object fmtO = (cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : null;
                return aionFmtDate(rawO, fmtO);
            }}
            if ("CLIPBOARD".equals(cn)) {{
                Object txtO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : "";
                aionClipboard(txtO == null ? "" : String.valueOf(txtO));
                return "";
            }}
            return null;
        }}
        if ("null".equals(k)) {{
            return null;
        }}
        if ("not".equals(k)) {{
            return !truthy(evalExpr(kind.optJSONObject("value"), resObj, itemCtx, indexCtx));
        }}
        if ("ternary".equals(k)) {{
            JSONObject tv = kind.optJSONObject("value");
            if (tv == null) return null;
            return truthy(evalExpr(tv.optJSONObject("cond"), resObj, itemCtx, indexCtx))
                ? evalExpr(tv.optJSONObject("then_expr"), resObj, itemCtx, indexCtx)
                : evalExpr(tv.optJSONObject("else_expr"), resObj, itemCtx, indexCtx);
        }}
        if ("binary".equals(k)) {{
            JSONObject v = kind.optJSONObject("value");
            if (v == null) return null;
            String op = v.optString("op");
            Object l = evalExpr(v.optJSONObject("left"), resObj, itemCtx, indexCtx);
            Object r = evalExpr(v.optJSONObject("right"), resObj, itemCtx, indexCtx);
            double ln = toNum(l), rn = toNum(r);
            switch (op) {{
                case "Add":
                    if (l instanceof String || r instanceof String) return String.valueOf(l == null ? "" : l) + String.valueOf(r == null ? "" : r);
                    return numOut(ln + rn, l, r);
                case "Sub": return numOut(ln - rn, l, r);
                case "Mul": return numOut(ln * rn, l, r);
                case "Div": return rn != 0 ? numOut(ln / rn, l, r) : (Object) Integer.valueOf(0);
                case "Eq":
                    if (l instanceof Boolean && r instanceof Boolean) return ((Boolean) l).equals(r);
                    return (l instanceof Number && r instanceof Number) ? ln == rn : String.valueOf(l).equals(String.valueOf(r));
                case "Ne":
                    if (l instanceof Boolean && r instanceof Boolean) return !((Boolean) l).equals(r);
                    return (l instanceof Number && r instanceof Number) ? ln != rn : !String.valueOf(l).equals(String.valueOf(r));
                case "Lt": return ln < rn;
                case "Le": return ln <= rn;
                case "Gt": return ln > rn;
                case "Ge": return ln >= rn;
                case "And": return truthy(l) && truthy(r);
                case "Or": return truthy(l) || truthy(r);
                default: return null;
            }}
        }}
        return null;
    }}

    private void recomputeComputedSignals() {{
        if (computedNodes.isEmpty()) return;
        int maxPasses = Math.min(computedNodes.size() + 1, 8);
        for (int pass = 0; pass < maxPasses; pass++) {{
            boolean changed = false;
            for (JSONObject cn : computedNodes) {{
                String cid = cn.optString("id", "");
                JSONObject kind = cn.optJSONObject("kind");
                JSONObject expr = kind != null ? kind.optJSONObject("expr") : null;
                if (cid.isEmpty() || expr == null) continue;
                Object next = evalExpr(expr, null, null, -1);
                Object prev = signals.get(cid);
                if (!valuesEqual(prev, next)) {{
                    signals.put(cid, next);
                    changed = true;
                }}
            }}
            if (!changed) break;
        }}
    }}

    private static boolean valuesEqual(Object a, Object b) {{
        if (Objects.equals(a, b)) return true;
        if ((a instanceof JSONArray && b instanceof JSONArray) || (a instanceof JSONObject && b instanceof JSONObject)) {{
            return a.toString().equals(b.toString());
        }}
        if (a instanceof Number && b instanceof Number) {{
            return Double.compare(((Number) a).doubleValue(), ((Number) b).doubleValue()) == 0;
        }}
        return false;
    }}

    private void aionClipboard(String text) {{
        try {{
            ClipboardManager cm = (ClipboardManager) getSystemService(CLIPBOARD_SERVICE);
            if (cm != null) cm.setPrimaryClip(ClipData.newPlainText("AION", text == null ? "" : text));
        }} catch (Exception ignored) {{}}
    }}

    private static String aionFmtDate(Object rawObj, Object fmtObj) {{
        if (rawObj == null) return "";
        String s = String.valueOf(rawObj).trim();
        if (s.isEmpty()) return "";
        String fmt = (fmtObj != null && !String.valueOf(fmtObj).isEmpty()) ? String.valueOf(fmtObj) : "YYYY-MM-DD HH:mm";
        Matcher m = Pattern.compile("^(\\d{{4}})-(\\d{{2}})-(\\d{{2}})(?:[T ](\\d{{2}}):(\\d{{2}})(?::(\\d{{2}}))?)?").matcher(s);
        if (m.find()) {{
            return fmt
                .replace("YYYY", m.group(1))
                .replace("MM", m.group(2))
                .replace("DD", m.group(3))
                .replace("HH", m.group(4) != null ? m.group(4) : "00")
                .replace("mm", m.group(5) != null ? m.group(5) : "00")
                .replace("ss", m.group(6) != null ? m.group(6) : "00");
        }}
        Date date = null;
        try {{
            long ms = (long) Double.parseDouble(s);
            date = new Date(ms);
        }} catch (Exception ignored) {{}}
        if (date == null) return s;
        String javaFmt = fmt.replace("YYYY", "yyyy").replace("DD", "dd");
        try {{
            SimpleDateFormat sdf = new SimpleDateFormat(javaFmt, Locale.US);
            sdf.setTimeZone(java.util.TimeZone.getTimeZone("UTC"));
            return sdf.format(date);
        }} catch (Exception e) {{
            return s;
        }}
    }}

    private static double toNum(Object o) {{
        if (o instanceof Number) return ((Number) o).doubleValue();
        try {{ return Double.parseDouble(String.valueOf(o)); }} catch (Exception e) {{ return 0.0; }}
    }}

    private static Object numOut(double d, Object l, Object r) {{
        boolean li = (l instanceof Integer || l instanceof Long);
        boolean ri = (r instanceof Integer || r instanceof Long);
        if (li && ri && d == Math.rint(d) && Math.abs(d) < 2147483647.0) return (int) d;
        return d;
    }}

    private static boolean truthy(Object v) {{
        if (v == null || v == JSONObject.NULL) return false;
        if (v instanceof Boolean) return (Boolean) v;
        if (v instanceof Number) return ((Number) v).doubleValue() != 0.0;
        String s = String.valueOf(v);
        return !(s.isEmpty() || "false".equals(s) || "null".equals(s));
    }}

    private class ShapeView extends View {{
        final boolean ring;
        final String sigId;
        final String trackRaw, fillRaw;
        final float thick, radius;
        final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);

        ShapeView(boolean ring, String sigId, String trackRaw, String fillRaw, float thick, float radius) {{
            super(MainActivity.this);
            this.ring = ring;
            this.sigId = sigId;
            this.trackRaw = trackRaw;
            this.fillRaw = fillRaw;
            this.thick = thick;
            this.radius = radius;
        }}

        @Override
        protected void onDraw(Canvas c) {{
            float pct = (float) Math.max(0.0, Math.min(100.0, toNum(sigId == null ? 0 : signals.get(sigId))));
            float w = getWidth(), h = getHeight();
            int track = parseColorSafe(resolveColor(trackRaw, "#E2E8F0"), Color.LTGRAY);
            int fill = parseColorSafe(resolveColor(fillRaw, "#2563EB"), Color.BLUE);
            if (ring) {{
                float t = Math.max(1f, thick);
                paint.setStyle(Paint.Style.STROKE);
                paint.setStrokeWidth(t);
                RectF r = new RectF(t / 2f, t / 2f, w - t / 2f, h - t / 2f);
                paint.setColor(track);
                c.drawArc(r, 0f, 360f, false, paint);
                paint.setColor(fill);
                c.drawArc(r, -90f, 360f * pct / 100f, false, paint);
            }} else {{
                paint.setStyle(Paint.Style.FILL);
                paint.setColor(track);
                c.drawRoundRect(new RectF(0f, 0f, w, h), radius, radius, paint);
                paint.setColor(fill);
                c.drawRoundRect(new RectF(0f, 0f, w * pct / 100f, h), radius, radius, paint);
            }}
        }}
    }}

    private void aionBeep() {{
        try {{
            ToneGenerator tg = new ToneGenerator(AudioManager.STREAM_ALARM, 100);
            tg.startTone(ToneGenerator.TONE_CDMA_ALERT_CALL_GUARD, 1500);
        }} catch (Exception ignored) {{}}
        try {{
            Vibrator vib = (Vibrator) getSystemService(VIBRATOR_SERVICE);
            if (vib != null) vib.vibrate(600);
        }} catch (Exception ignored) {{}}
    }}

    private void aionNotify(String title, String body) {{
        try {{
            if (Build.VERSION.SDK_INT >= 33
                    && checkSelfPermission("android.permission.POST_NOTIFICATIONS") != PackageManager.PERMISSION_GRANTED) {{
                requestPermissions(new String[]{{"android.permission.POST_NOTIFICATIONS"}}, 77);
                Toast.makeText(this, title + (body.isEmpty() ? "" : ": " + body), Toast.LENGTH_LONG).show();
                return;
            }}
            NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
            Notification.Builder nb;
            if (Build.VERSION.SDK_INT >= 26) {{
                nm.createNotificationChannel(new NotificationChannel("aion_alerts", "AION", NotificationManager.IMPORTANCE_HIGH));
                nb = new Notification.Builder(this, "aion_alerts");
            }} else {{
                nb = new Notification.Builder(this);
            }}
            nb.setSmallIcon(android.R.drawable.ic_dialog_info).setContentTitle(title).setContentText(body).setAutoCancel(true);
            nm.notify((int) (System.currentTimeMillis() % Integer.MAX_VALUE), nb.build());
        }} catch (Exception e) {{
            Toast.makeText(this, title + (body.isEmpty() ? "" : ": " + body), Toast.LENGTH_LONG).show();
        }}
    }}

    private void startTicks() {{
        for (Map.Entry<String, JSONObject> entry : nodeMap.entrySet()) {{
            JSONObject ui = entry.getValue();
            if (!"ui".equals(ui.optString("node_type"))) continue;
            JSONArray evs = ui.optJSONArray("events");
            if (evs == null) continue;
            Set<String> seen = new HashSet<>();
            for (int i = 0; i < evs.length(); i++) {{
                JSONObject ev = evs.optJSONObject(i);
                if (ev == null) continue;
                String name = ev.optString("event");
                if (!name.matches("tick\\d*") || !seen.add(name)) continue;
                long ms = "tick".equals(name) ? 1000L : Math.max(50L, Long.parseLong(name.substring(4)));
                Runnable r = new Runnable() {{
                    @Override public void run() {{
                        runNodeEvent(ui, name, null, -1);
                        mainHandler.postDelayed(this, ms);
                    }}
                }};
                mainHandler.postDelayed(r, ms);
            }}
        }}
    }}

    @Override
    protected void onDestroy() {{
        devReloadRunning = false;
        mainHandler.removeCallbacksAndMessages(null);
        super.onDestroy();
    }}

    private void requestExtPermission(String permission, Runnable onGranted, Runnable onDenied) {{
        if (Build.VERSION.SDK_INT < 23 || checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED) {{
            if (onGranted != null) mainHandler.post(onGranted);
            return;
        }}
        int code = nextPermReqCode++;
        pendingPerms.put(code, new Runnable[]{{onGranted, onDenied}});
        requestPermissions(new String[]{{permission}}, code);
    }}

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {{
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        Runnable[] cbs = pendingPerms.remove(requestCode);
        if (cbs != null) {{
            boolean granted = grantResults != null && grantResults.length > 0
                && grantResults[0] == PackageManager.PERMISSION_GRANTED;
            Runnable cb = granted ? cbs[0] : cbs[1];
            if (cb != null) mainHandler.post(cb);
        }}
    }}

    private void updateTexts() {{
        recomputeComputedSignals();
        applyRouterVisibility();
        for (Runnable r : styleUpdaters) r.run();
        for (View sv : shapeViews) sv.invalidate();
        for (TextBinding b : textBindings) {{
            b.view.setText(resolveText(b.template, null));
            b.view.setTextColor(parseColorSafe(resolveColor(b.colorRaw, "#0F172A"), Color.BLACK));
        }}
        for (Runnable r : listUpdaters) r.run();
        for (Runnable r : extSignalListeners) r.run();
    }}

    private static String formatSignalScalar(Object v) {{
        if (v == null || v == JSONObject.NULL) return "";
        if (v instanceof Double || v instanceof Float) {{
            double d = ((Number) v).doubleValue();
            if (d == Math.rint(d) && !Double.isInfinite(d) && Math.abs(d) < 9e15) {{
                return String.valueOf((long) d);
            }}
        }}
        return String.valueOf(v);
    }}

    private String resolveText(String template, Object item) {{
        if (template == null || template.isEmpty()) return "";
        Matcher m = INTERP_PATTERN.matcher(template);
        StringBuffer sb = new StringBuffer();
        while (m.find()) {{
            String sigId = m.group(1);
            String path = m.group(2);
            if (!signals.containsKey(sigId)) {{
                m.appendReplacement(sb, Matcher.quoteReplacement(m.group(0)));
                continue;
            }}
            Object cur = signals.get(sigId);
            if (path != null && !path.isEmpty()) {{
                for (String part : path.split("\\.")) {{
                    if (cur instanceof JSONObject && ((JSONObject) cur).has(part)) {{
                        cur = ((JSONObject) cur).opt(part);
                    }} else {{
                        cur = null;
                        break;
                    }}
                }}
            }}
            String repl = (cur == null || cur == JSONObject.NULL) ? "" : formatSignalScalar(cur);
            m.appendReplacement(sb, Matcher.quoteReplacement(repl));
        }}
        m.appendTail(sb);
        String out = sb.toString();
        if (item instanceof JSONObject) {{
            JSONObject jo = (JSONObject) item;
            Iterator<String> keys = jo.keys();
            while (keys.hasNext()) {{
                String fk = keys.next();
                Object fv = jo.opt(fk);
                out = out.replace("{{item." + fk + "}}", fv == null || fv == JSONObject.NULL ? "" : formatSignalScalar(fv));
            }}
        }} else if (item != null) {{
            out = out.replace("{{item}}", formatSignalScalar(item));
        }}
        return out;
    }}

    private String resolveColor(String raw, String fallback) {{
        if (raw == null) return fallback;
        String s = raw.trim();
        if (s.isEmpty()) return fallback;
        if (s.startsWith("#S") || s.startsWith("#C")) {{
            Object v = signals.get(s);
            if (v != null && v != JSONObject.NULL) {{
                String rs = String.valueOf(v).trim();
                if (!rs.isEmpty()) return rs;
            }}
            return fallback;
        }}
        return s;
    }}

    private static JSONObject getUiArgObj(JSONArray args, String key, int posIdx) {{
        if (args == null) return null;
        if (key != null && !key.isEmpty()) {{
            for (int i = 0; i < args.length(); i++) {{
                JSONObject a = args.optJSONObject(i);
                if (a != null && "named".equals(a.optString("arg_kind"))) {{
                    JSONObject nv = a.optJSONObject("value");
                    if (nv != null && key.equals(nv.optString("key"))) {{
                        return nv.optJSONObject("value");
                    }}
                }}
            }}
        }}
        if (posIdx >= 0) {{
            int pi = 0;
            for (int i = 0; i < args.length(); i++) {{
                JSONObject a = args.optJSONObject(i);
                if (a != null && "named".equals(a.optString("arg_kind"))) continue;
                if (pi == posIdx) {{
                    if (a == null || "default".equals(a.optString("arg_kind"))) return null;
                    return a;
                }}
                pi++;
            }}
        }}
        return null;
    }}

    private static float getUiFloat(JSONArray args, String key, int posIdx, float fallback) {{
        JSONObject a = getUiArgObj(args, key, posIdx);
        if (a == null || !a.has("value")) return fallback;
        return (float) a.optDouble("value", fallback);
    }}

    private static String getUiString(JSONArray args, String key, int posIdx, String fallback) {{
        JSONObject a = getUiArgObj(args, key, posIdx);
        if (a == null || !a.has("value")) return fallback;
        Object v = a.opt("value");
        return v == null || v == JSONObject.NULL ? fallback : String.valueOf(v);
    }}

    private static boolean hasUiFlag(JSONArray args, String name) {{
        if (args == null || name == null) return false;
        for (int i = 0; i < args.length(); i++) {{
            JSONObject a = args.optJSONObject(i);
            if (a == null) continue;
            String ak = a.optString("arg_kind", "");
            if ("ident".equals(ak) && name.equals(a.optString("value"))) return true;
            if ("named".equals(ak)) {{
                JSONObject nv = a.optJSONObject("value");
                if (nv != null && name.equals(nv.optString("key"))) {{
                    JSONObject inner = nv.optJSONObject("value");
                    if (inner == null) return true;
                    String iak = inner.optString("arg_kind", "");
                    if ("bool".equals(iak)) return inner.optBoolean("value", false);
                    if ("ident".equals(iak)) {{
                        String s = inner.optString("value", "");
                        return "true".equals(s) || "on".equals(s);
                    }}
                    if ("int".equals(iak)) return inner.optInt("value", 0) != 0;
                    return true;
                }}
            }}
        }}
        return false;
    }}

    private static int parseColorSafe(String hex, int fallback) {{
        try {{ return Color.parseColor(hex); }} catch (Exception e) {{ return fallback; }}
    }}

    private static GradientDrawable makeBoxDrawable(String bgHex, float radius, String borderHex, int strokePx) {{
        GradientDrawable d = new GradientDrawable();
        d.setColor(bgHex != null ? parseColorSafe(bgHex, Color.TRANSPARENT) : Color.TRANSPARENT);
        if (radius > 0f) d.setCornerRadius(radius);
        if (borderHex != null && !borderHex.trim().isEmpty()) {{
            d.setStroke(Math.max(1, strokePx), parseColorSafe(borderHex.trim(), Color.TRANSPARENT));
        }}
        return d;
    }}

    private String readAsset(String name) throws Exception {{
        try (InputStream is = getAssets().open(name)) {{
            return readStream(is);
        }}
    }}

    private class CanvasView extends View {{
        private final JSONObject uiNode;
        private final String bgRaw;
        private final String cmdSig;
        private final float scale;
        private final Paint fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint strokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint textPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Path tmpPath = new Path();
        private final RectF tmpRect = new RectF();

        CanvasView(JSONObject uiNode, String bgRaw, String cmdSig, float scale) {{
            super(MainActivity.this);
            this.uiNode = uiNode;
            this.bgRaw = bgRaw;
            this.cmdSig = cmdSig;
            this.scale = scale;
            fillPaint.setStyle(Paint.Style.FILL);
            strokePaint.setStyle(Paint.Style.STROKE);
            strokePaint.setStrokeCap(Paint.Cap.ROUND);
            strokePaint.setStrokeJoin(Paint.Join.ROUND);
        }}

        @Override
        public boolean onHoverEvent(MotionEvent e) {{
            if (e.getActionMasked() == MotionEvent.ACTION_HOVER_MOVE
                    && findEvent(uiNode.optJSONArray("events"), "hover") != null) {{
                try {{
                    JSONObject pt = new JSONObject();
                    pt.put("x", Math.round(e.getX() / scale));
                    pt.put("y", Math.round(e.getY() / scale));
                    runNodeEvent(uiNode, "hover", pt, 0);
                    updateTexts();
                }} catch (Exception ignored) {{}}
                return true;
            }}
            return super.onHoverEvent(e);
        }}

        @Override
        public boolean onTouchEvent(MotionEvent e) {{
            JSONArray evs = uiNode.optJSONArray("events");
            if (evs == null || evs.length() == 0) return false;
            int action = e.getActionMasked();
            if (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_MOVE) {{
                try {{
                    JSONObject pt = new JSONObject();
                    pt.put("x", Math.round(e.getX() / scale));
                    pt.put("y", Math.round(e.getY() / scale));
                    runNodeEvent(uiNode, action == MotionEvent.ACTION_DOWN ? "tap" : "drag", pt, 0);
                    updateTexts();
                }} catch (Exception ignored) {{}}
                return true;
            }}
            return super.onTouchEvent(e);
        }}

        @Override
        protected void onDraw(Canvas canvas) {{
            super.onDraw(canvas);
            canvas.drawColor(parseColorSafe(resolveColor(bgRaw, "#0F172A"), Color.BLACK));
            if (cmdSig == null) return;
            Object raw = signals.get(cmdSig);
            if (!(raw instanceof JSONArray)) return;
            JSONArray cmds = (JSONArray) raw;
            for (int i = 0; i < cmds.length(); i++) {{
                JSONObject c = cmds.optJSONObject(i);
                if (c == null) continue;
                String op = c.optString("op", "");
                if ("rect".equals(op)) {{
                    float x = (float) c.optDouble("x", 0) * scale;
                    float y = (float) c.optDouble("y", 0) * scale;
                    float w = (float) c.optDouble("w", 0) * scale;
                    float h = (float) c.optDouble("h", 0) * scale;
                    float r = (float) c.optDouble("r", 0) * scale;
                    tmpRect.set(x, y, x + w, y + h);
                    String f = resolveColor(c.optString("fill", ""), "");
                    if (!f.isEmpty()) {{ fillPaint.setColor(parseColorSafe(f, Color.WHITE)); canvas.drawRoundRect(tmpRect, r, r, fillPaint); }}
                    String st = resolveColor(c.optString("stroke", ""), "");
                    if (!st.isEmpty()) {{ strokePaint.setColor(parseColorSafe(st, Color.WHITE)); strokePaint.setStrokeWidth((float) c.optDouble("sw", 2) * scale); canvas.drawRoundRect(tmpRect, r, r, strokePaint); }}
                }} else if ("circle".equals(op)) {{
                    float cx = (float) c.optDouble("cx", 0) * scale;
                    float cy = (float) c.optDouble("cy", 0) * scale;
                    float r = Math.max(0f, (float) c.optDouble("r", 0) * scale);
                    String f = resolveColor(c.optString("fill", ""), "");
                    if (!f.isEmpty()) {{ fillPaint.setColor(parseColorSafe(f, Color.WHITE)); canvas.drawCircle(cx, cy, r, fillPaint); }}
                    String st = resolveColor(c.optString("stroke", ""), "");
                    if (!st.isEmpty()) {{ strokePaint.setColor(parseColorSafe(st, Color.WHITE)); strokePaint.setStrokeWidth((float) c.optDouble("sw", 2) * scale); canvas.drawCircle(cx, cy, r, strokePaint); }}
                }} else if ("arc".equals(op)) {{
                    float cx = (float) c.optDouble("cx", 0) * scale;
                    float cy = (float) c.optDouble("cy", 0) * scale;
                    float r = Math.max(0f, (float) c.optDouble("r", 0) * scale);
                    float start = (float) c.optDouble("start", 0);
                    float sweep = (float) c.optDouble("sweep", 90);
                    tmpRect.set(cx - r, cy - r, cx + r, cy + r);
                    strokePaint.setColor(parseColorSafe(resolveColor(c.optString("stroke", "#2563EB"), "#2563EB"), Color.BLUE));
                    strokePaint.setStrokeWidth((float) c.optDouble("sw", 2) * scale);
                    canvas.drawArc(tmpRect, start, sweep, false, strokePaint);
                }} else if ("line".equals(op)) {{
                    strokePaint.setColor(parseColorSafe(resolveColor(c.optString("stroke", "#FFFFFF"), "#FFFFFF"), Color.WHITE));
                    strokePaint.setStrokeWidth((float) c.optDouble("sw", 2) * scale);
                    canvas.drawLine(
                        (float) c.optDouble("x1", 0) * scale,
                        (float) c.optDouble("y1", 0) * scale,
                        (float) c.optDouble("x2", 0) * scale,
                        (float) c.optDouble("y2", 0) * scale,
                        strokePaint
                    );
                }} else if ("path".equals(op)) {{
                    String d = c.optString("d", "");
                    if (!d.isEmpty()) {{
                        tmpPath.reset();
                        parseSvgPath(d, scale, tmpPath);
                        String f = resolveColor(c.optString("fill", ""), "");
                        if (!f.isEmpty()) {{ fillPaint.setColor(parseColorSafe(f, Color.WHITE)); canvas.drawPath(tmpPath, fillPaint); }}
                        String st = resolveColor(c.optString("stroke", ""), "");
                        if (!st.isEmpty()) {{ strokePaint.setColor(parseColorSafe(st, Color.WHITE)); strokePaint.setStrokeWidth((float) c.optDouble("sw", 2) * scale); canvas.drawPath(tmpPath, strokePaint); }}
                    }}
                }} else if ("text".equals(op)) {{
                    textPaint.setColor(parseColorSafe(resolveColor(c.optString("color", "#FFFFFF"), "#FFFFFF"), Color.WHITE));
                    textPaint.setTextSize((float) c.optDouble("size", 14) * scale);
                    canvas.drawText(c.optString("text", ""), (float) c.optDouble("x", 0) * scale, (float) c.optDouble("y", 0) * scale, textPaint);
                }} else if ("pixel".equals(op)) {{
                    float x = (float) c.optDouble("x", 0) * scale;
                    float y = (float) c.optDouble("y", 0) * scale;
                    float sz = Math.max(1f, (float) c.optDouble("size", 1)) * scale;
                    fillPaint.setColor(parseColorSafe(resolveColor(c.optString("color", "#FFFFFF"), "#FFFFFF"), Color.WHITE));
                    canvas.drawRect(x, y, x + sz, y + sz, fillPaint);
                }} else if ("pixels".equals(op)) {{
                    JSONArray pts = c.optJSONArray("pts");
                    float sz = Math.max(1f, (float) c.optDouble("size", 1)) * scale;
                    String defC = resolveColor(c.optString("color", "#FFFFFF"), "#FFFFFF");
                    if (pts != null) {{
                        for (int j = 0; j < pts.length(); j++) {{
                            Object item = pts.opt(j);
                            if (item instanceof JSONArray) {{
                                JSONArray pa = (JSONArray) item;
                                float px = (float) pa.optDouble(0, 0) * scale;
                                float py = (float) pa.optDouble(1, 0) * scale;
                                fillPaint.setColor(parseColorSafe(resolveColor(pa.optString(2, defC), defC), Color.WHITE));
                                canvas.drawRect(px, py, px + sz, py + sz, fillPaint);
                            }} else if (item instanceof JSONObject) {{
                                JSONObject po = (JSONObject) item;
                                float px = (float) po.optDouble("x", 0) * scale;
                                float py = (float) po.optDouble("y", 0) * scale;
                                fillPaint.setColor(parseColorSafe(resolveColor(po.optString("color", defC), defC), Color.WHITE));
                                canvas.drawRect(px, py, px + sz, py + sz, fillPaint);
                            }}
                        }}
                    }}
                }}
            }}
        }}
    }}

    private class IconView extends View {{
        private final String template;
        private final String colorRaw;
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Path path = new Path();

        IconView(String template, String colorRaw) {{
            super(MainActivity.this);
            this.template = template;
            this.colorRaw = colorRaw;
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeCap(Paint.Cap.ROUND);
            paint.setStrokeJoin(Paint.Join.ROUND);
        }}

        @Override
        protected void onDraw(Canvas canvas) {{
            super.onDraw(canvas);
            String name = resolveText(template, null).trim();
            String d = icons.get(name);
            if (d == null || d.isEmpty()) return;
            float s = Math.min(getWidth(), getHeight()) / 24f;
            if (s <= 0f) return;
            paint.setColor(parseColorSafe(resolveColor(colorRaw, "#0F172A"), Color.BLACK));
            paint.setStrokeWidth(Math.max(1.5f, 2f * s));
            path.reset();
            parseSvgPath(d, s, path);
            canvas.drawPath(path, paint);
        }}
    }}

    private static void parseSvgPath(String d, float s, Path out) {{
        int i = 0;
        int n = d.length();
        char cmd = 0;
        float cx = 0f, cy = 0f, sx = 0f, sy = 0f;
        while (i < n) {{
            while (i < n && (d.charAt(i) <= ' ' || d.charAt(i) == ',')) i++;
            if (i >= n) break;
            char ch = d.charAt(i);
            if ((ch >= 'A' && ch <= 'Z') || (ch >= 'a' && ch <= 'z')) {{
                cmd = ch;
                i++;
                if (cmd == 'Z' || cmd == 'z') {{
                    out.close();
                    cx = sx;
                    cy = sy;
                    continue;
                }}
            }}
            if (cmd == 0) break;
            float[] p = new float[6];
            int need = (cmd == 'H' || cmd == 'h' || cmd == 'V' || cmd == 'v') ? 1
                : (cmd == 'C' || cmd == 'c') ? 6
                : (cmd == 'Q' || cmd == 'q') ? 4 : 2;
            int got = 0;
            while (got < need) {{
                while (i < n && (d.charAt(i) <= ' ' || d.charAt(i) == ',')) i++;
                int start = i;
                if (i < n && (d.charAt(i) == '-' || d.charAt(i) == '+')) i++;
                boolean dot = false;
                while (i < n) {{
                    char c = d.charAt(i);
                    if (c >= '0' && c <= '9') {{ i++; }}
                    else if (c == '.' && !dot) {{ dot = true; i++; }}
                    else break;
                }}
                if (i == start) break;
                try {{ p[got++] = Float.parseFloat(d.substring(start, i)); }} catch (Exception e) {{ break; }}
            }}
            if (got < need) break;
            switch (cmd) {{
                case 'M': cx = p[0]; cy = p[1]; sx = cx; sy = cy; out.moveTo(cx * s, cy * s); cmd = 'L'; break;
                case 'm': cx += p[0]; cy += p[1]; sx = cx; sy = cy; out.moveTo(cx * s, cy * s); cmd = 'l'; break;
                case 'L': cx = p[0]; cy = p[1]; out.lineTo(cx * s, cy * s); break;
                case 'l': cx += p[0]; cy += p[1]; out.lineTo(cx * s, cy * s); break;
                case 'H': cx = p[0]; out.lineTo(cx * s, cy * s); break;
                case 'h': cx += p[0]; out.lineTo(cx * s, cy * s); break;
                case 'V': cy = p[0]; out.lineTo(cx * s, cy * s); break;
                case 'v': cy += p[0]; out.lineTo(cx * s, cy * s); break;
                case 'C': out.cubicTo(p[0] * s, p[1] * s, p[2] * s, p[3] * s, p[4] * s, p[5] * s); cx = p[4]; cy = p[5]; break;
                case 'c': out.cubicTo((cx + p[0]) * s, (cy + p[1]) * s, (cx + p[2]) * s, (cy + p[3]) * s, (cx + p[4]) * s, (cy + p[5]) * s); cx += p[4]; cy += p[5]; break;
                case 'Q': out.quadTo(p[0] * s, p[1] * s, p[2] * s, p[3] * s); cx = p[2]; cy = p[3]; break;
                case 'q': out.quadTo((cx + p[0]) * s, (cy + p[1]) * s, (cx + p[2]) * s, (cy + p[3]) * s); cx += p[2]; cy += p[3]; break;
                default: break;
            }}
        }}
    }}

    private static String readStream(InputStream is) throws Exception {{
        StringBuilder sb = new StringBuilder();
        try (BufferedReader br = new BufferedReader(new InputStreamReader(is, StandardCharsets.UTF_8))) {{
            String line;
            while ((line = br.readLine()) != null) sb.append(line).append('\n');
        }}
        return sb.toString();
    }}
}}
"##
    )
}
=======
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aion_ast::{NodeKind, Program, PropValue};
use aion_ext::ExtRegistry;
use aion_runtime_net::generate_proto3;
use aion_runtime_ui::{compute_layout, SignalStore, Viewport};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Default)]
struct AndroidPluginBundle {
    min_sdk: u32,
    permissions: Vec<String>,
    features: Vec<(String, bool)>,
    dependencies: Vec<String>,
    widget_classes: BTreeMap<String, String>,
    source_files: Vec<PathBuf>,
}

fn collect_android_ext_plugins(
    program: &Program,
    reg: &ExtRegistry,
) -> Result<AndroidPluginBundle, String> {
    let mut out = AndroidPluginBundle {
        min_sdk: 24,
        ..Default::default()
    };
    let mut seen_perms: BTreeSet<String> = [
        "android.permission.INTERNET".to_string(),
        "android.permission.VIBRATE".to_string(),
        "android.permission.POST_NOTIFICATIONS".to_string(),
    ]
    .into_iter()
    .collect();
    let mut seen_features: BTreeSet<String> = BTreeSet::new();
    let mut seen_deps: BTreeSet<String> = BTreeSet::new();

    for node in &program.nodes {
        if let NodeKind::Ext(ext) = &node.kind {
            if let Some(entry) = reg.resolve_entry(&ext.module_id, &ext.version_req) {
                if let Some(android) = &entry.manifest.android {
                    if let Some(msdk) = android.min_sdk {
                        out.min_sdk = out.min_sdk.max(msdk);
                    }
                    for perm in &android.permissions {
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
                    for (wname, class_name) in &android.widget_classes {
                        out.widget_classes
                            .insert(format!("{}.{wname}", ext.alias), class_name.clone());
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
    let plugin_bundle = collect_android_ext_plugins(program, &reg)?;
    build_android_bundle_payload_with_plugins(
        program,
        api_base_url,
        dev_server_url,
        &reg,
        &plugin_bundle,
    )
}

fn build_android_bundle_payload_with_plugins(
    program: &Program,
    api_base_url: Option<&str>,
    dev_server_url: Option<&str>,
    reg: &ExtRegistry,
    plugin_bundle: &AndroidPluginBundle,
) -> Result<serde_json::Value, String> {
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
    let layout = compute_layout(program, Viewport::MOBILE, Some(&signal_store))
        .map_err(|e| format!("layout error: {e}"))?;
    let proto = generate_proto3(program);
    let default_port = extract_port(program).unwrap_or(8080);
    let api_base_url = api_base_url
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("http://10.0.2.2:{default_port}"));
    let icons = aion_ext::collect_program_icons(program, reg);
    let native_program = crate::native_args::native_program_json(program);
    let mut obj = json!({
        "apiBaseUrl": api_base_url,
        "program": native_program,
        "signals": initial_signals,
        "icons": icons,
        "extWidgets": plugin_bundle.widget_classes,
        "layout": layout,
        "proto": proto,
    });
    if let Some(dev_url) = dev_server_url {
        obj["devServerUrl"] = json!(dev_url);
    }
    Ok(obj)
}

/// Generates a self-contained native Android project for `program` and compiles an
/// Android App Bundle (`.aab`) via Gradle (`:app:bundleRelease` or `:app:bundleDebug`).
pub fn build_android_aab(
    program: &Program,
    opts: &AndroidBuildOptions,
) -> Result<AndroidBuildResult, String> {
    validate_app_id(&opts.app_id)?;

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
    let plugin_bundle = collect_android_ext_plugins(program, &reg)?;
    let bundle_payload = build_android_bundle_payload_with_plugins(
        program,
        opts.api_base_url.as_deref(),
        opts.dev_server_url.as_deref(),
        &reg,
        &plugin_bundle,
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
        generate_settings_gradle(&opts.app_name),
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
        app_dir.join("src/main/AndroidManifest.xml"),
        generate_manifest(&opts.app_name, &plugin_bundle),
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

    let output = Command::new(&gradle_bin)
        .current_dir(project_dir)
        .env("JAVA_HOME", &java_home)
        .env("ANDROID_HOME", &sdk)
        .env("ANDROID_SDK_ROOT", &sdk)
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

fn generate_settings_gradle(app_name: &str) -> String {
    let safe_name = app_name.replace('"', "");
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
}}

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
        (Some(ks), Some(kp), Some(alias), Some(keyp)) => {
            let ks_escaped = ks.display().to_string().replace('\\', "\\\\");
            format!(
                r#"
    signingConfigs {{
        create("release") {{
            storeFile = file("{ks_escaped}")
            storePassword = "{kp}"
            keyAlias = "{alias}"
            keyPassword = "{keyp}"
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
            lines.push_str(&format!("    implementation(\"{dep}\")\n"));
        }
        lines.push_str("}\n");
        lines
    };

    format!(
        r#"plugins {{
    id("com.android.application")
}}

android {{
    namespace = "{app_id}"
    compileSdk = 35

    defaultConfig {{
        applicationId = "{app_id}"
        minSdk = {min_sdk}
        targetSdk = 35
        versionCode = {version_code}
        versionName = "{version_name}"
    }}
{signing_block}

    buildTypes {{
        release {{
            isMinifyEnabled = false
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
{deps_block}"#,
        app_id = opts.app_id,
        min_sdk = plugins.min_sdk,
        version_code = opts.version_code,
        version_name = opts.version_name,
        signing_block = signing_block,
        release_signing = release_signing,
        deps_block = deps_block,
    )
}

fn generate_manifest(app_name: &str, plugins: &AndroidPluginBundle) -> String {
    let safe_name = app_name
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    let mut extra_perms = String::new();
    for perm in &plugins.permissions {
        extra_perms.push_str(&format!("    <uses-permission android:name=\"{perm}\" />\n"));
    }
    let mut extra_features = String::new();
    for (feat, req) in &plugins.features {
        let req_str = if *req { "true" } else { "false" };
        extra_features.push_str(&format!(
            "    <uses-feature android:name=\"{feat}\" android:required=\"{req_str}\" />\n"
        ));
    }
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android">
    <uses-permission android:name="android.permission.INTERNET" />
    <uses-permission android:name="android.permission.VIBRATE" />
    <uses-permission android:name="android.permission.POST_NOTIFICATIONS" />
{extra_perms}{extra_features}
    <application
        android:label="{safe_name}"
        android:usesCleartextTraffic="true"
        android:theme="@android:style/Theme.Material.Light.NoActionBar">
        <activity
            android:name=".MainActivity"
            android:exported="true">
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
    </application>
</manifest>
"#
    )
}

fn generate_main_activity_java(package_name: &str) -> String {
    format!(
        r##"package {package_name};

import android.app.Activity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.pm.PackageManager;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;
import android.media.AudioManager;
import android.media.ToneGenerator;
import android.os.Build;
import android.os.Vibrator;
import java.util.UUID;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.Editable;
import android.text.InputType;
import android.text.TextUtils;
import android.text.TextWatcher;
import android.util.DisplayMetrics;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.widget.AdapterView;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Spinner;
import android.widget.Switch;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import java.util.Locale;
import android.widget.TextView;
import android.widget.Toast;

import org.json.JSONArray;
import org.json.JSONObject;
import org.json.JSONTokener;
import dev.aion.ext.AionExtHost;

import java.io.BufferedReader;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Date;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Iterator;
import java.util.List;
import java.util.Objects;
import android.database.Cursor;
import android.database.sqlite.SQLiteDatabase;
import android.database.sqlite.SQLiteStatement;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Native Android runtime generated by AION.
 * Renders flat #N nodes using precomputed Taffy coordinates, manages #S/#C reactive signals,
 * #ACT actions, atomic blocks, named UI props, FLEX card styles, visible:#S_bool, and CALL(#API...).
 */
public class MainActivity extends Activity {{
    private static final Pattern INTERP_PATTERN = Pattern.compile("\\{{(#(?:S|C)[A-Za-z0-9_]*)(?:\\.([A-Za-z0-9_.]+))?\\}}");

    private JSONObject bundle;
    private String apiBaseUrl = "http://10.0.2.2:8080";
    private final Map<String, Object> signals = new HashMap<>();
    private final Map<String, String> icons = new HashMap<>();
    private final Set<String> persistedSignals = new HashSet<>();
    private final Map<String, String> signalTypes = new HashMap<>();
    private final List<JSONObject> computedNodes = new ArrayList<>();
    private final Map<String, JSONObject> nodeMap = new HashMap<>();
    private final Map<String, String> parentMap = new HashMap<>();
    private final Map<String, String> activeScreens = new HashMap<>();
    private final Map<String, View> viewMap = new HashMap<>();
    private final List<TextBinding> textBindings = new ArrayList<>();
    private final List<Runnable> styleUpdaters = new ArrayList<>();
    private final List<Runnable> listUpdaters = new ArrayList<>();
    private boolean updatingWidgets = false;
    private float currentScale = 1f;
    private final ExecutorService executor = Executors.newFixedThreadPool(
        Math.max(4, Runtime.getRuntime().availableProcessors())
    );
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final List<View> shapeViews = new ArrayList<>();
    private final Map<String, String> extWidgetClasses = new HashMap<>();
    private final Map<String, SQLiteDatabase> sqliteDbs = new HashMap<>();
    private final List<Runnable> extSignalListeners = new ArrayList<>();
    private final Map<Integer, Runnable[]> pendingPerms = new HashMap<>();
    private int nextPermReqCode = 7000;
    private boolean ticking = false;
    private String devServerUrl = "";
    private volatile boolean devReloadRunning = false;
    private long devReloadVersion = 0L;

    private static class TextBinding {{
        final TextView view;
        final String template;
        final String colorRaw;
        TextBinding(TextView view, String template, String colorRaw) {{
            this.view = view;
            this.template = template;
            this.colorRaw = colorRaw;
        }}
    }}

    @Override
    protected void onCreate(Bundle savedInstanceState) {{
        super.onCreate(savedInstanceState);
        try {{
            String jsonText = readAsset("aion_bundle.json");
            JSONObject initialBundle = new JSONObject(jsonText);
            devServerUrl = initialBundle.optString("devServerUrl", "");
            applyBundle(initialBundle, false, false);
            startDevHotReload();
        }} catch (Exception e) {{
            TextView err = new TextView(this);
            err.setText("AION runtime error: " + e.getMessage());
            err.setPadding(32, 64, 32, 32);
            setContentView(err);
        }}
    }}

    private void applyBundle(JSONObject newBundle, boolean preserveSignals, boolean clearPersisted) throws Exception {{
        mainHandler.removeCallbacksAndMessages(null);
        Map<String, Object> prevSignals = preserveSignals ? new HashMap<>(signals) : null;
        Map<String, String> prevScreens = preserveSignals ? new HashMap<>(activeScreens) : null;

        bundle = newBundle;
        apiBaseUrl = bundle.optString("apiBaseUrl", apiBaseUrl);

        signals.clear();
        icons.clear();
        persistedSignals.clear();
        signalTypes.clear();
        computedNodes.clear();
        nodeMap.clear();
        parentMap.clear();
        activeScreens.clear();
        viewMap.clear();
        textBindings.clear();
        styleUpdaters.clear();
        listUpdaters.clear();
        shapeViews.clear();
        extWidgetClasses.clear();
        extSignalListeners.clear();

        SharedPreferences prefs = getSharedPreferences("aion_persist", MODE_PRIVATE);
        if (clearPersisted) {{
            prefs.edit().clear().apply();
        }}

        JSONObject sigObj = bundle.optJSONObject("signals");
        if (sigObj != null) {{
            Iterator<String> keys = sigObj.keys();
            while (keys.hasNext()) {{
                String k = keys.next();
                if (prevSignals != null && prevSignals.containsKey(k)) {{
                    signals.put(k, prevSignals.get(k));
                }} else {{
                    signals.put(k, sigObj.opt(k));
                }}
            }}
        }}
        JSONObject extObj = bundle.optJSONObject("extWidgets");
        if (extObj != null) {{
            Iterator<String> keys = extObj.keys();
            while (keys.hasNext()) {{
                String k = keys.next();
                extWidgetClasses.put(k, extObj.optString(k));
            }}
        }}

        JSONObject iconObj = bundle.optJSONObject("icons");
        if (iconObj != null) {{
            Iterator<String> ik = iconObj.keys();
            while (ik.hasNext()) {{
                String k = ik.next();
                icons.put(k, iconObj.optString(k, ""));
            }}
        }}

        JSONArray nodes = bundle.getJSONObject("program").getJSONArray("nodes");
        for (int i = 0; i < nodes.length(); i++) {{
            JSONObject n = nodes.getJSONObject(i);
            String nid = n.getString("id");
            JSONObject kind = n.getJSONObject("kind");
            nodeMap.put(nid, kind);
            if ("signal".equals(kind.optString("node_type"))) {{
                signalTypes.put(nid, kind.optString("ty", ""));
                boolean isSensitive = kind.optBoolean("sensitive", false);
                boolean isPersisted = kind.optBoolean("persist", false) && !isSensitive;
                if (isPersisted) {{
                    persistedSignals.add(nid);
                    if (!preserveSignals && !clearPersisted) {{
                        String saved = prefs.getString(nid, null);
                        if (saved != null) {{
                            try {{ signals.put(nid, new JSONTokener(saved).nextValue()); }} catch (Exception ignored) {{}}
                        }}
                    }}
                }}
            }} else if ("computed".equals(kind.optString("node_type"))) {{
                computedNodes.add(n);
            }}
            if ("ui".equals(kind.optString("node_type")) && "ROUTER".equals(kind.optString("widget"))) {{
                JSONArray args = kind.optJSONArray("args");
                String initial = getUiString(args, "initial", 0, null);
                if (initial == null) {{
                    JSONObject body = kind.optJSONObject("body");
                    if (body != null && "children".equals(body.optString("body_kind"))) {{
                        JSONArray ch = body.optJSONArray("value");
                        if (ch != null && ch.length() > 0) initial = ch.optString(0, null);
                    }}
                }}
                if (prevScreens != null && prevScreens.containsKey(nid)) {{
                    activeScreens.put(nid, prevScreens.get(nid));
                }} else if (initial != null) {{
                    activeScreens.put(nid, initial);
                }}
            }}
        }}

        // Ensure preserved activeScreens still point to valid nodes in the new bundle.
        if (prevScreens != null) {{
            for (Map.Entry<String, String> entry : new HashMap<>(activeScreens).entrySet()) {{
                if (!nodeMap.containsKey(entry.getValue())) {{
                    JSONObject routerKind = nodeMap.get(entry.getKey());
                    if (routerKind != null) {{
                        String fallback = getUiString(routerKind.optJSONArray("args"), "initial", 0, null);
                        if (fallback != null) activeScreens.put(entry.getKey(), fallback);
                    }}
                }}
            }}
        }}

        recomputeComputedSignals();
        setContentView(renderStage());
        if (!preserveSignals) {{
            Set<String> inactiveScreens = new HashSet<>();
            for (int i = 0; i < nodes.length(); i++) {{
                JSONObject n = nodes.getJSONObject(i);
                JSONObject k = n.getJSONObject("kind");
                if ("ui".equals(k.optString("node_type")) && "ROUTER".equals(k.optString("widget"))) {{
                    String active = activeScreens.get(n.getString("id"));
                    JSONObject body = k.optJSONObject("body");
                    if (body != null && "children".equals(body.optString("body_kind"))) {{
                        JSONArray ch = body.optJSONArray("value");
                        if (ch != null) {{
                            for (int ci = 0; ci < ch.length(); ci++) {{
                                String cid = ch.optString(ci, null);
                                if (cid != null && active != null && !active.equals(cid)) inactiveScreens.add(cid);
                            }}
                        }}
                    }}
                }}
            }}
            for (int i = 0; i < nodes.length(); i++) {{
                JSONObject n = nodes.getJSONObject(i);
                JSONObject k = n.getJSONObject("kind");
                if ("ui".equals(k.optString("node_type")) && !inactiveScreens.contains(n.getString("id"))) {{
                    runNodeEvent(k, "init", null, -1);
                }}
            }}
            updateTexts();
        }}
        startTicks();
    }}

    private void startDevHotReload() {{
        if (devServerUrl == null || devServerUrl.isEmpty() || devReloadRunning) return;
        devReloadRunning = true;
        Thread t = new Thread(() -> {{
            while (devReloadRunning) {{
                HttpURLConnection conn = null;
                try {{
                    URL url = new URL(devServerUrl + "/__aion/dev/poll?since=" + devReloadVersion);
                    conn = (HttpURLConnection) url.openConnection();
                    conn.setRequestMethod("GET");
                    conn.setConnectTimeout(4000);
                    conn.setReadTimeout(20000);
                    int code = conn.getResponseCode();
                    if (code == 200) {{
                        String body = readStream(conn.getInputStream());
                        JSONObject msg = new JSONObject(body);
                        long ver = msg.optLong("version", devReloadVersion);
                        if (ver > devReloadVersion) {{
                            devReloadVersion = ver;
                            String errMsg = msg.optString("error", "");
                            if (!errMsg.isEmpty()) {{
                                mainHandler.post(() -> Toast.makeText(
                                    MainActivity.this,
                                    "AION check error: " + errMsg,
                                    Toast.LENGTH_LONG
                                ).show());
                            }} else {{
                                JSONObject nextBundle = msg.optJSONObject("bundle");
                                String mode = msg.optString("mode", "reload");
                                if (nextBundle != null) {{
                                    boolean isRestart = "restart".equals(mode);
                                    mainHandler.post(() -> {{
                                        try {{
                                            applyBundle(nextBundle, !isRestart, isRestart);
                                            Toast.makeText(
                                                MainActivity.this,
                                                isRestart ? "AION Hot Restart" : "AION Hot Reload",
                                                Toast.LENGTH_SHORT
                                            ).show();
                                        }} catch (Exception ex) {{
                                            Toast.makeText(
                                                MainActivity.this,
                                                "Hot reload error: " + ex.getMessage(),
                                                Toast.LENGTH_LONG
                                            ).show();
                                        }}
                                    }});
                                }}
                            }}
                        }}
                    }} else if (code != 204) {{
                        Thread.sleep(1000);
                    }}
                }} catch (Exception ignored) {{
                    try {{ Thread.sleep(1000); }} catch (InterruptedException ie) {{ break; }}
                }} finally {{
                    if (conn != null) conn.disconnect();
                }}
            }}
        }}, "aion-dev-hot-reload");
        t.setDaemon(true);
        t.start();
    }}

    private View renderStage() throws Exception {{
        FrameLayout stage = new FrameLayout(this);
        JSONObject layout = bundle.getJSONObject("layout");
        JSONObject vp = layout.getJSONObject("viewport");
        JSONObject boxes = layout.getJSONObject("boxes");
        JSONArray paintOrder = layout.getJSONArray("paint_order");

        DisplayMetrics dm = getResources().getDisplayMetrics();
        float scaleX = dm.widthPixels / (float) vp.getDouble("width");
        float scaleY = dm.heightPixels / (float) vp.getDouble("height");
        float scale = Math.min(scaleX, scaleY);
        currentScale = scale;

        for (int i = 0; i < paintOrder.length(); i++) {{
            String id = paintOrder.getString(i);
            JSONObject box = boxes.optJSONObject(id);
            JSONObject ui = nodeMap.get(id);
            if (box == null || ui == null || !"ui".equals(ui.optString("node_type"))) continue;

            String widget = ui.optString("widget");
            JSONArray args = ui.optJSONArray("args");
            JSONObject body = ui.optJSONObject("body");

            View view;
            int strokePx = Math.max(1, Math.round(1.5f * scale));
            if ("BTN".equals(widget)) {{
                Button btn = new Button(this);
                btn.setAllCaps(false);
                if (Build.VERSION.SDK_INT >= 21) btn.setStateListAnimator(null);
                final float radius = getUiFloat(args, "r", 2, 8f) * scale;
                final String bgRaw = getUiString(args, "bg", 3, "#2563EB");
                final String borderRaw = getUiString(args, "border", -1, null);
                Runnable applyStyle = () -> btn.setBackground(makeBoxDrawable(
                    resolveColor(bgRaw, "#2563EB"),
                    radius,
                    borderRaw != null ? resolveColor(borderRaw, null) : null,
                    strokePx
                ));
                styleUpdaters.add(applyStyle);
                applyStyle.run();
                btn.setOnClickListener(v -> handleNodeClick(ui));
                view = btn;
            }} else if ("INP".equals(widget)) {{
                EditText inp = new EditText(this);
                final float radius = getUiFloat(args, "r", 2, 8f) * scale;
                final String bgRaw = getUiString(args, "bg", 3, "#FFFFFF");
                final String boundSig = getUiString(args, "bind", 4, null);
                final String borderRaw = getUiString(args, "border", -1, "#CBD5E1");
                final String colorRaw = getUiString(args, "color", -1, "#0F172A");
                final String phColorRaw = getUiString(args, "placeholder_color", -1, "#94A3B8");
                String inpType = getUiString(args, "type", -1, "text");
                boolean multiline = hasUiFlag(args, "multiline");
                if (multiline) {{
                    inp.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE);
                    inp.setSingleLine(false);
                    inp.setGravity(Gravity.TOP | Gravity.START);
                }} else if ("password".equalsIgnoreCase(inpType)) {{
                    inp.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
                }} else if ("email".equalsIgnoreCase(inpType)) {{
                    inp.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS);
                }} else if ("number".equalsIgnoreCase(inpType)) {{
                    inp.setInputType(InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL | InputType.TYPE_NUMBER_FLAG_SIGNED);
                }} else {{
                    inp.setInputType(InputType.TYPE_CLASS_TEXT);
                }}
                inp.setTextSize(TypedValue.COMPLEX_UNIT_PX, 14f * scale);
                int padX = Math.round(12f * scale);
                int padY = multiline ? Math.round(10f * scale) : 0;
                inp.setPadding(padX, padY, padX, padY);
                if (body != null && "text".equals(body.optString("body_kind"))) {{
                    inp.setHint(resolveText(body.getJSONObject("value").optString("template", ""), null));
                }}
                Runnable applyInpStyle = () -> {{
                    inp.setBackground(makeBoxDrawable(
                        resolveColor(bgRaw, "#FFFFFF"),
                        radius,
                        borderRaw != null ? resolveColor(borderRaw, "#CBD5E1") : null,
                        strokePx
                    ));
                    inp.setTextColor(parseColorSafe(resolveColor(colorRaw, "#0F172A"), Color.BLACK));
                    inp.setHintTextColor(parseColorSafe(resolveColor(phColorRaw, "#94A3B8"), Color.GRAY));
                    if (boundSig != null) {{
                        Object cur = signals.get(boundSig);
                        String nextStr = cur == null ? "" : formatSignalScalar(cur);
                        if (!inp.getText().toString().equals(nextStr)) {{
                            boolean prev = updatingWidgets;
                            updatingWidgets = true;
                            try {{ inp.setText(nextStr); }} finally {{ updatingWidgets = prev; }}
                        }}
                    }}
                }};
                styleUpdaters.add(applyInpStyle);
                applyInpStyle.run();
                if (boundSig != null) {{
                    inp.addTextChangedListener(new TextWatcher() {{
                        @Override public void beforeTextChanged(CharSequence s, int a, int b, int c) {{}}
                        @Override public void onTextChanged(CharSequence s, int a, int b, int c) {{
                            if (updatingWidgets) return;
                            signals.put(boundSig, coerceSignal(boundSig, s.toString()));
                            recomputeComputedSignals();
                            savePersistedSignals();
                            updateTexts();
                        }}
                        @Override public void afterTextChanged(Editable s) {{}}
                    }});
                }}
                view = inp;
            }} else if ("SEL".equals(widget) || "SELECT".equals(widget)) {{
                Spinner spinner = new Spinner(this);
                final float radius = getUiFloat(args, "r", 2, 8f) * scale;
                final String bgRaw = getUiString(args, "bg", 3, "#FFFFFF");
                final String boundSig = getUiString(args, "bind", 4, null);
                final String borderRaw = getUiString(args, "border", -1, "#CBD5E1");
                final List<String[]> opts = extractSelectOptions(ui);
                List<String> labels = new ArrayList<>();
                int selIdx = 0;
                String curVal = boundSig != null && signals.get(boundSig) != null ? formatSignalScalar(signals.get(boundSig)) : "";
                for (int oi = 0; oi < opts.size(); oi++) {{
                    labels.add(resolveText(opts.get(oi)[1], null));
                    if (opts.get(oi)[0].equals(curVal)) selIdx = oi;
                }}
                spinner.setAdapter(new ArrayAdapter<>(this, android.R.layout.simple_spinner_dropdown_item, labels));
                spinner.setSelection(selIdx, false);
                Runnable applySelStyle = () -> {{
                    spinner.setBackground(makeBoxDrawable(
                        resolveColor(bgRaw, "#FFFFFF"),
                        radius,
                        borderRaw != null ? resolveColor(borderRaw, "#CBD5E1") : null,
                        strokePx
                    ));
                    if (boundSig != null && !opts.isEmpty()) {{
                        String v = signals.get(boundSig) != null ? formatSignalScalar(signals.get(boundSig)) : "";
                        for (int oi = 0; oi < opts.size(); oi++) {{
                            if (opts.get(oi)[0].equals(v) && spinner.getSelectedItemPosition() != oi) {{
                                boolean prev = updatingWidgets;
                                updatingWidgets = true;
                                try {{ spinner.setSelection(oi, false); }} finally {{ updatingWidgets = prev; }}
                                break;
                            }}
                        }}
                    }}
                }};
                styleUpdaters.add(applySelStyle);
                applySelStyle.run();
                spinner.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener() {{
                    @Override public void onItemSelected(AdapterView<?> parent, View v, int pos, long id) {{
                        if (updatingWidgets || pos < 0 || pos >= opts.size()) return;
                        String newVal = opts.get(pos)[0];
                        String prev = boundSig != null && signals.get(boundSig) != null ? formatSignalScalar(signals.get(boundSig)) : "";
                        if (newVal.equals(prev)) return;
                        if (boundSig != null) {{
                            signals.put(boundSig, coerceSignal(boundSig, newVal));
                            recomputeComputedSignals();
                            savePersistedSignals();
                        }}
                        runNodeEvent(ui, "change", null, -1);
                        runNodeEvent(ui, "tap", null, -1);
                        updateTexts();
                    }}
                    @Override public void onNothingSelected(AdapterView<?> parent) {{}}
                }});
                view = spinner;
            }} else if ("SW".equals(widget) || "SWITCH".equals(widget)) {{
                Switch sw = new Switch(this);
                final String boundSig = getUiString(args, "bind", 4, null);
                sw.setChecked(boundSig != null && truthy(signals.get(boundSig)));
                Runnable syncSw = () -> {{
                    if (boundSig != null) {{
                        boolean target = truthy(signals.get(boundSig));
                        if (sw.isChecked() != target) {{
                            boolean prev = updatingWidgets;
                            updatingWidgets = true;
                            try {{ sw.setChecked(target); }} finally {{ updatingWidgets = prev; }}
                        }}
                    }}
                }};
                styleUpdaters.add(syncSw);
                sw.setOnCheckedChangeListener((btn, isChecked) -> {{
                    if (updatingWidgets) return;
                    if (boundSig != null) {{
                        signals.put(boundSig, isChecked);
                        recomputeComputedSignals();
                        savePersistedSignals();
                    }}
                    runNodeEvent(ui, "change", null, -1);
                    runNodeEvent(ui, "tap", null, -1);
                    updateTexts();
                }});
                view = sw;
            }} else if ("IMG".equals(widget)) {{
                ImageView iv = new ImageView(this);
                float radius = getUiFloat(args, "r", 2, 0f) * scale;
                iv.setScaleType("contain".equals(getUiString(args, "fit", 3, "cover"))
                    ? ImageView.ScaleType.FIT_CENTER : ImageView.ScaleType.CENTER_CROP);
                iv.setBackground(makeBoxDrawable("#E2E8F0", radius, null, 0));
                if (radius > 0f && Build.VERSION.SDK_INT >= 21) iv.setClipToOutline(true);
                JSONObject bVal = body != null ? body.optJSONObject("value") : null;
                String rawUrl = bVal != null ? resolveText(bVal.optString("template", ""), null) : "";
                if (!rawUrl.isEmpty()) {{
                    executor.execute(() -> {{
                        try (InputStream is = new URL(rawUrl).openStream()) {{
                            Bitmap bmp = BitmapFactory.decodeStream(is);
                            if (bmp != null) mainHandler.post(() -> iv.setImageBitmap(bmp));
                        }} catch (Exception ignored) {{}}
                    }});
                }}
                view = iv;
            }} else if ("ICON".equals(widget)) {{
                String colorRaw = getUiString(args, "color", 1, "#0F172A");
                JSONObject bVal = body != null ? body.optJSONObject("value") : null;
                String tpl = bVal != null ? bVal.optString("template", "") : "";
                IconView ic = new IconView(tpl, colorRaw);
                shapeViews.add(ic);
                view = ic;
            }} else if ("CANVAS".equals(widget)) {{
                String bgRaw = getUiString(args, "bg", 2, "#0F172A");
                String cmdSig = getUiString(args, "bind", 3, null);
                CanvasView cv = new CanvasView(ui, bgRaw, cmdSig, scale);
                shapeViews.add(cv);
                view = cv;
            }} else if ("PROG".equals(widget) || "RING".equals(widget)) {{
                boolean isRing = "RING".equals(widget);
                ShapeView sh = isRing
                    ? new ShapeView(true, getUiString(args, "bind", 4, null),
                        getUiString(args, "track", 2, "#E2E8F0"),
                        getUiString(args, "fill", 3, "#2563EB"),
                        getUiFloat(args, "thickness", 1, 10f) * scale, 0f)
                    : new ShapeView(false, getUiString(args, "bind", 5, null),
                        getUiString(args, "track", 3, "#E2E8F0"),
                        getUiString(args, "fill", 4, "#2563EB"),
                        0f, getUiFloat(args, "r", 2, 6f) * scale);
                shapeViews.add(sh);
                view = sh;
            }} else if ("TXT".equals(widget)) {{
                TextView txt = new TextView(this);
                float fontSize = getUiFloat(args, "size", 0, 16f);
                int weight = Math.round(getUiFloat(args, "weight", 1, 400f));
                String colorRaw = getUiString(args, "color", 2, "#0F172A");
                txt.setTextSize(TypedValue.COMPLEX_UNIT_PX, fontSize * scale);
                txt.setTextColor(parseColorSafe(resolveColor(colorRaw, "#0F172A"), Color.BLACK));
                if (hasUiFlag(args, "wrap")) {{
                    txt.setSingleLine(false);
                    txt.setGravity(Gravity.TOP | Gravity.START);
                }} else if (hasUiFlag(args, "ellipsis")) {{
                    txt.setSingleLine(true);
                    txt.setEllipsize(TextUtils.TruncateAt.END);
                    txt.setGravity(Gravity.CENTER_VERTICAL);
                }} else {{
                    txt.setGravity(Gravity.CENTER_VERTICAL);
                }}
                if (weight >= 600) txt.setTypeface(null, Typeface.BOLD);
                String tpl = (body != null && "text".equals(body.optString("body_kind")))
                    ? body.getJSONObject("value").optString("template", "") : "";
                textBindings.add(new TextBinding(txt, tpl, colorRaw));
                txt.setText(resolveText(tpl, null));
                view = txt;
            }} else if ("LIST".equals(widget) && getDynamicListSig(ui) != null) {{
                String listSig = getDynamicListSig(ui);
                ScrollView sv = new ScrollView(this);
                LinearLayout ll = new LinearLayout(this);
                boolean isHoriz = "h".equals(getUiString(args, "dir", 0, "col"))
                    || "row".equals(getUiString(args, "dir", 0, "col"));
                ll.setOrientation(isHoriz ? LinearLayout.HORIZONTAL : LinearLayout.VERTICAL);
                sv.addView(ll);
                String tplId = null;
                if (body != null && "children".equals(body.optString("body_kind"))) {{
                    JSONArray ch = body.optJSONArray("value");
                    if (ch != null && ch.length() > 0) tplId = ch.optString(0, null);
                }}
                final String finalTplId = tplId;
                Runnable populate = () -> {{
                    ll.removeAllViews();
                    Object raw = signals.get(listSig);
                    if (raw instanceof JSONArray && finalTplId != null) {{
                        JSONArray arr = (JSONArray) raw;
                        for (int idx = 0; idx < arr.length(); idx++) {{
                            Object elem = arr.opt(idx);
                            View row = buildDynamicRow(finalTplId, elem, idx);
                            if (row != null) ll.addView(row);
                        }}
                    }}
                }};
                listUpdaters.add(populate);
                populate.run();
                view = sv;
            }} else if (widget.contains(".") && extWidgetClasses.containsKey(widget)) {{
                String clsName = extWidgetClasses.get(widget);
                final JSONObject finalUi = ui;
                final JSONArray finalArgs = args;
                final float finalScale = scale;
                AionExtHost host = new AionExtHost() {{
                    @Override public Activity getActivity() {{ return MainActivity.this; }}
                    @Override public void emitEvent(String eventName, JSONObject payload) {{
                        mainHandler.post(() -> {{
                            runNodeEvent(finalUi, eventName, payload, -1);
                            updateTexts();
                        }});
                    }}
                    @Override public Object getSignal(String signalId) {{ return signals.get(signalId); }}
                    @Override public void setSignal(String signalId, Object value) {{
                        mainHandler.post(() -> {{
                            signals.put(signalId, value);
                            recomputeComputedSignals();
                            savePersistedSignals();
                            updateTexts();
                        }});
                    }}
                    @Override public void addSignalListener(Runnable listener) {{
                        if (listener != null) extSignalListeners.add(listener);
                    }}
                    @Override public void requestPermission(String permission, Runnable onGranted, Runnable onDenied) {{
                        requestExtPermission(permission, onGranted, onDenied);
                    }}
                    @Override public void showToast(String message) {{
                        mainHandler.post(() -> Toast.makeText(MainActivity.this, message == null ? "" : message, Toast.LENGTH_SHORT).show());
                    }}
                    @Override public float getScale() {{ return finalScale; }}
                    @Override public JSONArray getArgs() {{ return finalArgs; }}
                    @Override public JSONObject getUiNode() {{ return finalUi; }}
                }};
                try {{
                    Class<?> cls = Class.forName(clsName);
                    Object created = cls.getMethod("create", AionExtHost.class).invoke(null, host);
                    view = (View) created;
                }} catch (Throwable t) {{
                    TextView errTv = new TextView(this);
                    errTv.setText("EXT widget error (" + widget + "): " + t.getMessage());
                    errTv.setTextColor(Color.RED);
                    view = errTv;
                }}
            }} else {{
                final FrameLayout boxView = new FrameLayout(this);
                if ("ROOT".equals(widget)) {{
                    final String bgRaw = getUiString(args, "bg", 4, "#F8FAFC");
                    Runnable applyRoot = () -> boxView.setBackgroundColor(parseColorSafe(resolveColor(bgRaw, "#F8FAFC"), Color.WHITE));
                    styleUpdaters.add(applyRoot);
                    applyRoot.run();
                }} else if ("NAV".equals(widget)) {{
                    final String bgRaw = getUiString(args, "bg", 2, "#0F172A");
                    Runnable applyNav = () -> boxView.setBackgroundColor(parseColorSafe(resolveColor(bgRaw, "#0F172A"), Color.DKGRAY));
                    styleUpdaters.add(applyNav);
                    applyNav.run();
                }} else if ("MODAL".equals(widget)) {{
                    boxView.setBackgroundColor(Color.argb(140, 15, 23, 42));
                    boxView.setClickable(true);
                }} else if ("FLEX".equals(widget)) {{
                    final String bgRaw = getUiString(args, "bg", -1, null);
                    final String borderRaw = getUiString(args, "border", -1, null);
                    final float radius = getUiFloat(args, "r", -1, 0f) * scale;
                    if (bgRaw != null || borderRaw != null || radius > 0f) {{
                        Runnable applyFlex = () -> boxView.setBackground(makeBoxDrawable(
                            bgRaw != null ? resolveColor(bgRaw, "#00000000") : null,
                            radius,
                            borderRaw != null ? resolveColor(borderRaw, null) : null,
                            strokePx
                        ));
                        styleUpdaters.add(applyFlex);
                        applyFlex.run();
                        if (radius > 0f && Build.VERSION.SDK_INT >= 21) boxView.setClipToOutline(true);
                    }}
                    if (findEvent(ui.optJSONArray("events"), "tap") != null) {{
                        boxView.setOnClickListener(v -> handleNodeClick(ui));
                    }}
                }}
                view = boxView;
            }}

            int w = Math.max(1, Math.round((float) box.getDouble("width") * scale));
            int h = Math.max(1, Math.round((float) box.getDouble("height") * scale));
            int x = Math.round((float) box.getDouble("x") * scale);
            int y = Math.round((float) box.getDouble("y") * scale);
            String pId = box.optString("parent", null);
            if (pId != null && !pId.isEmpty() && !"null".equals(pId)) parentMap.put(id, pId);
            viewMap.put(id, view);
            FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(w, h);
            lp.leftMargin = x;
            lp.topMargin = y;
            stage.addView(view, lp);
        }}

        if (Build.VERSION.SDK_INT >= 21) {{
            for (Map.Entry<String, View> e : viewMap.entrySet()) {{
                float elevDp = effectiveElevationDp(e.getKey());
                if (elevDp > 0f) e.getValue().setElevation(elevDp * scale);
            }}
        }}
        applyRouterVisibility();
        return stage;
    }}

    private float shadowElevationDp(String shadow) {{
        if (shadow == null) return 0f;
        String s = shadow.trim().toLowerCase(Locale.US);
        if ("sm".equals(s)) return 2f;
        if ("md".equals(s)) return 6f;
        if ("lg".equals(s)) return 14f;
        return 0f;
    }}

    private float effectiveElevationDp(String id) {{
        float total = 0f;
        String cur = id;
        while (cur != null) {{
            JSONObject ui = nodeMap.get(cur);
            if (ui != null) {{
                String w = ui.optString("widget");
                if ("MODAL".equals(w)) total += 16f;
                total += shadowElevationDp(getUiString(ui.optJSONArray("args"), "shadow", -1, null));
            }}
            cur = parentMap.get(cur);
        }}
        return total;
    }}

    private String getDynamicListSig(JSONObject ui) {{
        if (ui == null || !"LIST".equals(ui.optString("widget"))) return null;
        JSONArray args = ui.optJSONArray("args");
        if (args == null) return null;
        JSONObject namedBind = getUiArgObj(args, "bind", -1);
        if (namedBind != null && "node_ref".equals(namedBind.optString("arg_kind"))) {{
            return namedBind.optString("value", null);
        }}
        for (int i = 0; i < args.length(); i++) {{
            JSONObject a = args.optJSONObject(i);
            if (a != null && "node_ref".equals(a.optString("arg_kind"))) return a.optString("value", null);
        }}
        return null;
    }}

    private View buildDynamicRow(String tplId, Object item, int index) {{
        JSONObject ui = nodeMap.get(tplId);
        if (ui == null || !isSingleNodeVisibleProp(ui)) return null;
        String w = ui.optString("widget");
        JSONArray args = ui.optJSONArray("args");
        JSONObject body = ui.optJSONObject("body");
        int strokePx = Math.max(1, Math.round(1.5f * currentScale));
        if ("TXT".equals(w)) {{
            TextView tv = new TextView(this);
            tv.setTextSize(TypedValue.COMPLEX_UNIT_PX, getUiFloat(args, "size", 0, 14f) * currentScale);
            int weight = Math.round(getUiFloat(args, "weight", 1, 400f));
            if (weight >= 600) tv.setTypeface(null, Typeface.BOLD);
            String colorHex = resolveColor(getUiString(args, "color", 2, "#0F172A"), "#0F172A");
            tv.setTextColor(parseColorSafe(colorHex, Color.BLACK));
            JSONObject bodyVal = body != null ? body.optJSONObject("value") : null;
            String tpl = bodyVal != null ? bodyVal.optString("template", "") : "";
            tv.setText(resolveText(tpl, item));
            return tv;
        }}
        if ("ICON".equals(w)) {{
            int sz = Math.max(12, Math.round(getUiFloat(args, "size", 0, 18f) * currentScale));
            String colorRaw = getUiString(args, "color", 1, "#0F172A");
            JSONObject bodyVal = body != null ? body.optJSONObject("value") : null;
            String tpl = bodyVal != null ? resolveText(bodyVal.optString("template", ""), item) : "";
            IconView ic = new IconView(tpl, colorRaw);
            ic.setLayoutParams(new LinearLayout.LayoutParams(sz, sz));
            return ic;
        }}
        if ("BTN".equals(w)) {{
            Button b = new Button(this);
            b.setAllCaps(false);
            if (Build.VERSION.SDK_INT >= 21) b.setStateListAnimator(null);
            String bgHex = resolveColor(getUiString(args, "bg", 3, "#2563EB"), "#2563EB");
            String bdRaw = getUiString(args, "border", -1, null);
            String bdHex = bdRaw != null ? resolveColor(bdRaw, null) : null;
            b.setBackground(makeBoxDrawable(bgHex, getUiFloat(args, "r", 2, 6f) * currentScale, bdHex, strokePx));
            b.setTextColor(Color.WHITE);
            if (body != null && "children".equals(body.optString("body_kind"))) {{
                JSONArray ch = body.optJSONArray("value");
                if (ch != null && ch.length() > 0) {{
                    JSONObject lbl = nodeMap.get(ch.optString(0));
                    if (lbl != null) {{
                        String lblCol = resolveColor(getUiString(lbl.optJSONArray("args"), "color", 2, "#FFFFFF"), "#FFFFFF");
                        b.setTextColor(parseColorSafe(lblCol, Color.WHITE));
                        JSONObject lblBody = lbl.optJSONObject("body");
                        JSONObject lblVal = lblBody != null ? lblBody.optJSONObject("value") : null;
                        if (lblVal != null) {{
                            b.setText(resolveText(lblVal.optString("template", ""), item));
                        }}
                    }}
                }}
            }}
            b.setOnClickListener(v -> runNodeEvent(ui, "tap", item, index));
            return b;
        }}
        LinearLayout row = new LinearLayout(this);
        String dir = getUiString(args, "dir", 0, "row");
        boolean isCol = "v".equals(dir) || "col".equals(dir);
        row.setOrientation(isCol ? LinearLayout.VERTICAL : LinearLayout.HORIZONTAL);
        row.setGravity(isCol ? Gravity.START : Gravity.CENTER_VERTICAL);
        int pad = Math.round(getUiFloat(args, "pad", -1, 8f) * currentScale);
        row.setPadding(pad, pad, pad, pad);
        String bgRaw = getUiString(args, "bg", -1, null);
        String bdRaw = getUiString(args, "border", -1, null);
        float rPx = getUiFloat(args, "r", -1, 0f) * currentScale;
        if (bgRaw != null || bdRaw != null || rPx > 0f) {{
            row.setBackground(makeBoxDrawable(
                bgRaw != null ? resolveColor(bgRaw, "#00000000") : null,
                rPx,
                bdRaw != null ? resolveColor(bdRaw, null) : null,
                strokePx
            ));
        }}
        if (body != null && "children".equals(body.optString("body_kind"))) {{
            JSONArray ch = body.optJSONArray("value");
            if (ch != null) {{
                for (int i = 0; i < ch.length(); i++) {{
                    View childView = buildDynamicRow(ch.optString(i), item, index);
                    if (childView != null) {{
                        LinearLayout.LayoutParams lp = isCol
                            ? new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT)
                            : new LinearLayout.LayoutParams(
                                i == 0 ? 0 : LinearLayout.LayoutParams.WRAP_CONTENT,
                                LinearLayout.LayoutParams.WRAP_CONTENT,
                                i == 0 ? 1f : 0f
                            );
                        row.addView(childView, lp);
                    }}
                }}
            }}
        }}
        return row;
    }}

    private void savePersistedSignals() {{
        SharedPreferences.Editor ed = getSharedPreferences("aion_persist", MODE_PRIVATE).edit();
        for (String id : persistedSignals) {{
            Object val = signals.get(id);
            if (val == null) continue;
            ed.putString(id, (val instanceof String) ? JSONObject.quote((String) val) : String.valueOf(val));
        }}
        ed.apply();
    }}

    private Object coerceSignal(String sigId, String raw) {{
        String ty = signalTypes.get(sigId);
        try {{
            if ("I32".equals(ty)) return Integer.parseInt(raw.trim());
            if ("F64".equals(ty)) return Double.parseDouble(raw.trim());
            if ("Bool".equals(ty)) return truthy(raw);
            if ("Str".equals(ty)) return raw;
        }} catch (Exception e) {{
            return "I32".equals(ty) ? (Object) Integer.valueOf(0) : (Object) Double.valueOf(0.0);
        }}
        return raw;
    }}

    private Object coerceSignalObj(String sigId, Object raw) {{
        String ty = signalTypes.get(sigId);
        if ("I32".equals(ty)) {{
            if (raw instanceof Integer) return raw;
            if (raw instanceof Number) return (int) Math.round(((Number) raw).doubleValue());
            try {{ return Integer.parseInt(String.valueOf(raw).trim()); }} catch (Exception e) {{ return 0; }}
        }}
        if ("F64".equals(ty)) {{
            if (raw instanceof Double) return raw;
            if (raw instanceof Number) return ((Number) raw).doubleValue();
            try {{ return Double.parseDouble(String.valueOf(raw).trim()); }} catch (Exception e) {{ return 0.0; }}
        }}
        if ("Bool".equals(ty)) return truthy(raw);
        if ("Str".equals(ty)) return raw == null ? "" : formatSignalScalar(raw);
        return raw;
    }}

    private List<String[]> extractSelectOptions(JSONObject ui) {{
        List<String[]> out = new ArrayList<>();
        JSONObject body = ui.optJSONObject("body");
        List<String> raw = new ArrayList<>();
        if (body != null) {{
            String bk = body.optString("body_kind");
            if ("options".equals(bk)) {{
                JSONArray arr = body.optJSONArray("value");
                if (arr != null) for (int i = 0; i < arr.length(); i++) raw.add(arr.optString(i));
            }} else if ("text".equals(bk)) {{
                JSONObject v = body.optJSONObject("value");
                String tpl = v != null ? v.optString("template", "") : "";
                for (String s : tpl.split(",")) if (!s.trim().isEmpty()) raw.add(s.trim());
            }}
        }}
        for (String entry : raw) {{
            int bar = entry.indexOf('|');
            out.add(bar >= 0 ? new String[]{{entry.substring(0, bar), entry.substring(bar + 1)}} : new String[]{{entry, entry}});
        }}
        return out;
    }}

    private boolean isSingleNodeVisibleProp(JSONObject mu) {{
        if (mu == null) return true;
        JSONObject visObj = getUiArgObj(mu.optJSONArray("args"), "visible", -1);
        if (visObj == null) return true;
        String ak = visObj.optString("arg_kind", "");
        if ("bool".equals(ak)) return visObj.optBoolean("value", true);
        if ("node_ref".equals(ak)) return truthy(signals.get(visObj.optString("value", "")));
        String sv = visObj.optString("value", "");
        if (sv.startsWith("#S") || sv.startsWith("#C")) return truthy(signals.get(sv));
        return truthy(visObj.opt("value"));
    }}

    private boolean isNodeVisible(String id) {{
        String mc = id;
        while (mc != null) {{
            JSONObject mu = nodeMap.get(mc);
            if (mu != null) {{
                if ("MODAL".equals(mu.optString("widget"))) {{
                    String ms = getUiString(mu.optJSONArray("args"), "open", 0, null);
                    if (ms != null) {{
                        Object mv = (ms.startsWith("#S") || ms.startsWith("#C")) ? signals.get(ms) : ms;
                        if (!truthy(mv)) return false;
                    }}
                }}
                if (!isSingleNodeVisibleProp(mu)) return false;
            }}
            mc = parentMap.get(mc);
        }}
        String cur = id;
        while (cur != null) {{
            String p = parentMap.get(cur);
            if (p == null) break;
            JSONObject pUi = nodeMap.get(p);
            if (pUi != null) {{
                if (getDynamicListSig(pUi) != null) return false;
                if ("ROUTER".equals(pUi.optString("widget"))) {{
                    String active = activeScreens.get(p);
                    if (active != null && !active.equals(cur)) return false;
                }}
            }}
            cur = p;
        }}
        return true;
    }}

    private void applyRouterVisibility() {{
        for (Map.Entry<String, View> e : viewMap.entrySet()) {{
            e.getValue().setVisibility(isNodeVisible(e.getKey()) ? View.VISIBLE : View.GONE);
        }}
    }}

    private void navigateTo(String targetId) {{
        for (Map.Entry<String, JSONObject> e : nodeMap.entrySet()) {{
            JSONObject ui = e.getValue();
            if ("ui".equals(ui.optString("node_type")) && "ROUTER".equals(ui.optString("widget"))) {{
                JSONObject body = ui.optJSONObject("body");
                if (body != null && "children".equals(body.optString("body_kind"))) {{
                    JSONArray ch = body.optJSONArray("value");
                    if (ch != null) {{
                        for (int i = 0; i < ch.length(); i++) {{
                            if (targetId.equals(ch.optString(i))) {{
                                activeScreens.put(e.getKey(), targetId);
                                applyRouterVisibility();
                                JSONObject screenUi = nodeMap.get(targetId);
                                if (screenUi != null) runNodeEvent(screenUi, "init", null, -1);
                                return;
                            }}
                        }}
                    }}
                }}
            }}
        }}
    }}

    private void handleNodeClick(JSONObject ui) {{
        runNodeEvent(ui, "tap", null, -1);
    }}

    private void expandActionList(JSONObject act, int depth, List<JSONObject> out) {{
        if (act == null || depth > 8) return;
        String actKind = act.optString("action_kind");
        if ("block".equals(actKind)) {{
            JSONArray acts = act.optJSONArray("actions");
            if (acts != null) {{
                for (int i = 0; i < acts.length(); i++) {{
                    expandActionList(acts.optJSONObject(i), depth + 1, out);
                }}
            }}
            return;
        }}
        if ("run".equals(actKind)) {{
            String actId = act.optString("action", act.optString("id", act.optString("target", "")));
            JSONObject actNode = !actId.isEmpty() ? nodeMap.get(actId) : null;
            if (actNode != null && "action".equals(actNode.optString("node_type"))) {{
                JSONArray acts = actNode.optJSONArray("actions");
                if (acts != null) {{
                    for (int i = 0; i < acts.length(); i++) {{
                        expandActionList(acts.optJSONObject(i), depth + 1, out);
                    }}
                }}
            }}
            return;
        }}
        if ("generic".equals(actKind) && "RUN".equals(act.optString("name"))) {{
            JSONArray gArgs = act.optJSONArray("args");
            JSONObject first = (gArgs != null && gArgs.length() > 0) ? gArgs.optJSONObject(0) : null;
            JSONObject fk = first != null ? first.optJSONObject("kind") : null;
            String actId = fk != null ? fk.optString("value", null) : null;
            JSONObject actNode = actId != null ? nodeMap.get(actId) : null;
            if (actNode != null && "action".equals(actNode.optString("node_type"))) {{
                JSONArray acts = actNode.optJSONArray("actions");
                if (acts != null) {{
                    for (int i = 0; i < acts.length(); i++) {{
                        expandActionList(acts.optJSONObject(i), depth + 1, out);
                    }}
                }}
            }}
            return;
        }}
        out.add(act);
    }}

    private void runNodeEvent(JSONObject ui, String eventName, Object itemCtx, int indexCtx) {{
        JSONArray events = ui.optJSONArray("events");
        if (events == null) return;
        List<JSONObject> chain = new ArrayList<>();
        for (int ei = 0; ei < events.length(); ei++) {{
            JSONObject handler = events.optJSONObject(ei);
            if (handler == null || !eventName.equals(handler.optString("event"))) continue;
            JSONObject hAct = handler.optJSONObject("action");
            if (hAct == null) continue;
            JSONObject guardExpr = handler.optJSONObject("guard");
            if (guardExpr != null && !truthy(evalExpr(guardExpr, null, itemCtx, indexCtx))) continue;
            expandActionList(hAct, 0, chain);
        }}
        if (!chain.isEmpty()) {{
            runActionChain(ui, events, chain, 0, itemCtx, indexCtx, !"err".equals(eventName) && !"loading".equals(eventName));
        }}
    }}

    private void runActionChain(JSONObject ui, JSONArray events, List<JSONObject> chain, int startIdx, Object itemCtx, int indexCtx, boolean allowLoading) {{
        for (int idx = startIdx; idx < chain.size(); idx++) {{
            JSONObject act = chain.get(idx);
            if (act == null) continue;
            String actKind = act.optString("action_kind");
            if ("generic".equals(actKind)) {{
                String gName = act.optString("name");
                JSONArray gArgs = act.optJSONArray("args");
                int dotIdx = gName.indexOf('.');
                if (dotIdx > 0) {{
                    String alias = gName.substring(0, dotIdx);
                    String method = gName.substring(dotIdx + 1);
                    invokeSqlite(alias, method, gArgs, null, itemCtx, indexCtx);
                    continue;
                }}
                if ("NAV".equals(gName) && gArgs != null && gArgs.length() > 0) {{
                    JSONObject first = gArgs.optJSONObject(0);
                    JSONObject fk = first != null ? first.optJSONObject("kind") : null;
                    if (fk != null) {{
                        String target = fk.optString("value", null);
                        if (target != null) navigateTo(target);
                    }}
                    continue;
                }}
                if ("BEEP".equals(gName)) {{
                    aionBeep();
                    continue;
                }}
                if ("CLIPBOARD".equals(gName) && gArgs != null && gArgs.length() > 0) {{
                    Object txt = evalExpr(gArgs.optJSONObject(0), null, itemCtx, indexCtx);
                    aionClipboard(txt == null ? "" : String.valueOf(txt));
                    continue;
                }}
                if ("NOTIFY".equals(gName) && gArgs != null && gArgs.length() >= 2) {{
                    Object t = evalExpr(gArgs.optJSONObject(0), null, itemCtx, indexCtx);
                    Object b = evalExpr(gArgs.optJSONObject(1), null, itemCtx, indexCtx);
                    aionNotify(
                        resolveText(t == null ? "" : String.valueOf(t), itemCtx),
                        resolveText(b == null ? "" : String.valueOf(b), itemCtx)
                    );
                    continue;
                }}
                if ("SETAT".equals(gName) && gArgs != null && gArgs.length() >= 3) {{
                    JSONObject a0 = gArgs.optJSONObject(0);
                    JSONObject k0 = a0 != null ? a0.optJSONObject("kind") : null;
                    String sigId = k0 != null ? k0.optString("value", null) : null;
                    int at = (int) toNum(evalExpr(gArgs.optJSONObject(1), null, itemCtx, indexCtx));
                    Object val = evalExpr(gArgs.optJSONObject(2), null, itemCtx, indexCtx);
                    if (sigId != null && signals.get(sigId) instanceof JSONArray) {{
                        JSONArray cur = (JSONArray) signals.get(sigId);
                        if (at >= 0 && at < cur.length()) {{
                            JSONArray next = new JSONArray();
                            for (int i = 0; i < cur.length(); i++) next.put(i == at ? val : cur.opt(i));
                            signals.put(sigId, next);
                            recomputeComputedSignals();
                            savePersistedSignals();
                            updateTexts();
                        }}
                    }}
                    continue;
                }}
                if ("PUSH".equals(gName) && gArgs != null && gArgs.length() >= 2) {{
                    JSONObject a0 = gArgs.optJSONObject(0);
                    JSONObject k0 = a0 != null ? a0.optJSONObject("kind") : null;
                    String sigId = k0 != null ? k0.optString("value", null) : null;
                    Object elem = evalExpr(gArgs.optJSONObject(1), null, itemCtx, indexCtx);
                    if (sigId != null) {{
                        JSONArray cur = (signals.get(sigId) instanceof JSONArray) ? (JSONArray) signals.get(sigId) : new JSONArray();
                        cur.put(elem);
                        signals.put(sigId, cur);
                        recomputeComputedSignals();
                        savePersistedSignals();
                        updateTexts();
                    }}
                    continue;
                }}
                if ("REMOVE".equals(gName) && gArgs != null && gArgs.length() >= 2) {{
                    JSONObject a0 = gArgs.optJSONObject(0);
                    JSONObject k0 = a0 != null ? a0.optJSONObject("kind") : null;
                    String sigId = k0 != null ? k0.optString("value", null) : null;
                    Object idxObj = evalExpr(gArgs.optJSONObject(1), null, itemCtx, indexCtx);
                    if (sigId != null && signals.get(sigId) instanceof JSONArray) {{
                        JSONArray cur = (JSONArray) signals.get(sigId);
                        JSONArray next = new JSONArray();
                        if (idxObj instanceof Number) {{
                            int rmIdx = ((Number) idxObj).intValue();
                            for (int i = 0; i < cur.length(); i++) if (i != rmIdx) next.put(cur.opt(i));
                        }} else if (indexCtx >= 0) {{
                            for (int i = 0; i < cur.length(); i++) if (i != indexCtx) next.put(cur.opt(i));
                        }} else {{
                            String match = String.valueOf(idxObj);
                            boolean removed = false;
                            for (int i = 0; i < cur.length(); i++) {{
                                if (!removed && match.equals(String.valueOf(cur.opt(i)))) {{
                                    removed = true;
                                }} else {{
                                    next.put(cur.opt(i));
                                }}
                            }}
                        }}
                        signals.put(sigId, next);
                        recomputeComputedSignals();
                        savePersistedSignals();
                        updateTexts();
                    }}
                    continue;
                }}
                if ("UPDATE_WHERE".equals(gName) && gArgs != null && gArgs.length() >= 4) {{
                    JSONObject a0 = gArgs.optJSONObject(0);
                    JSONObject k0 = a0 != null ? a0.optJSONObject("kind") : null;
                    String sigId = k0 != null ? k0.optString("value", null) : null;
                    Object fieldObj = evalExpr(gArgs.optJSONObject(1), null, itemCtx, indexCtx);
                    String fieldName = fieldObj == null ? "" : String.valueOf(fieldObj);
                    Object matchVal = evalExpr(gArgs.optJSONObject(2), null, itemCtx, indexCtx);
                    Object patchObj = evalExpr(gArgs.optJSONObject(3), null, itemCtx, indexCtx);
                    if (sigId != null && signals.get(sigId) instanceof JSONArray && patchObj instanceof JSONObject) {{
                        JSONArray cur = (JSONArray) signals.get(sigId);
                        JSONObject patch = (JSONObject) patchObj;
                        JSONArray next = new JSONArray();
                        for (int i = 0; i < cur.length(); i++) {{
                            Object el = cur.opt(i);
                            if (el instanceof JSONObject) {{
                                JSONObject obj = (JSONObject) el;
                                Object curVal = obj.opt(fieldName);
                                if (valuesEqual(curVal, matchVal)) {{
                                    JSONObject copy = new JSONObject();
                                    java.util.Iterator<String> it = obj.keys();
                                    while (it.hasNext()) {{
                                        String k = it.next();
                                        try {{ copy.put(k, obj.opt(k)); }} catch (Exception ignored) {{}}
                                    }}
                                    java.util.Iterator<String> pit = patch.keys();
                                    while (pit.hasNext()) {{
                                        String pk = pit.next();
                                        try {{ copy.put(pk, patch.opt(pk)); }} catch (Exception ignored) {{}}
                                    }}
                                    next.put(copy);
                                }} else {{
                                    next.put(obj);
                                }}
                            }} else {{
                                next.put(el);
                            }}
                        }}
                        signals.put(sigId, next);
                        recomputeComputedSignals();
                        savePersistedSignals();
                        updateTexts();
                    }}
                    continue;
                }}
                if ("REMOVE_WHERE".equals(gName) && gArgs != null && gArgs.length() >= 3) {{
                    JSONObject a0 = gArgs.optJSONObject(0);
                    JSONObject k0 = a0 != null ? a0.optJSONObject("kind") : null;
                    String sigId = k0 != null ? k0.optString("value", null) : null;
                    Object fieldObj = evalExpr(gArgs.optJSONObject(1), null, itemCtx, indexCtx);
                    String fieldName = fieldObj == null ? "" : String.valueOf(fieldObj);
                    Object matchVal = evalExpr(gArgs.optJSONObject(2), null, itemCtx, indexCtx);
                    if (sigId != null && signals.get(sigId) instanceof JSONArray) {{
                        JSONArray cur = (JSONArray) signals.get(sigId);
                        JSONArray next = new JSONArray();
                        for (int i = 0; i < cur.length(); i++) {{
                            Object el = cur.opt(i);
                            if (el instanceof JSONObject) {{
                                Object curVal = ((JSONObject) el).opt(fieldName);
                                if (!valuesEqual(curVal, matchVal)) {{
                                    next.put(el);
                                }}
                            }} else {{
                                next.put(el);
                            }}
                        }}
                        signals.put(sigId, next);
                        recomputeComputedSignals();
                        savePersistedSignals();
                        updateTexts();
                    }}
                    continue;
                }}
                continue;
            }}
            if ("set".equals(actKind)) {{
                String sigId = act.optString("signal");
                signals.put(sigId, coerceSignalObj(sigId, evalExpr(act.optJSONObject("value"), null, itemCtx, indexCtx)));
                recomputeComputedSignals();
                savePersistedSignals();
                updateTexts();
                continue;
            }}
            if ("toast".equals(actKind)) {{
                Object msg = evalExpr(act.optJSONObject("message"), null, itemCtx, indexCtx);
                String text = resolveText(msg == null ? "" : String.valueOf(msg), itemCtx);
                Toast.makeText(this, text, Toast.LENGTH_SHORT).show();
                continue;
            }}
            if (!"call".equals(actKind)) continue;

            String apiId = act.optString("api");
            JSONObject apiNode = nodeMap.get(apiId);
            if (apiNode == null) continue;

            if (allowLoading && findEvent(events, "loading") != null) {{
                runNodeEvent(ui, "loading", itemCtx, indexCtx);
            }}

            final String method = apiNode.optString("method", "POST").toUpperCase(Locale.US);
            String rawPath = apiNode.optString("path", "/");
            String srvRef = apiNode.optString("srv_ref", "");
            JSONObject srvNode = !srvRef.isEmpty() ? nodeMap.get(srvRef) : null;
            String base = apiBaseUrl.replaceAll("/+$", "");
            String authHeader = null;
            if (srvNode != null && "srv".equals(srvNode.optString("node_type"))
                    && "REMOTE".equalsIgnoreCase(srvNode.optString("protocol", ""))) {{
                String remoteUrl = getSrvProp(srvNode, "url");
                if (remoteUrl != null && !remoteUrl.isEmpty()) base = remoteUrl.replaceAll("/+$", "");
                String authProp = getSrvProp(srvNode, "auth");
                if (authProp != null && !authProp.isEmpty()) {{
                    if (authProp.startsWith("#S") || authProp.startsWith("#C")) {{
                        Object tok = signals.get(authProp);
                        if (tok != null && !String.valueOf(tok).isEmpty()) authHeader = "Bearer " + tok;
                    }} else {{
                        String resolvedAuth = resolveText(authProp, itemCtx);
                        if (!resolvedAuth.isEmpty()) authHeader = resolvedAuth;
                    }}
                }}
            }}

            Object payloadObj = evalExpr(act.optJSONObject("payload"), null, itemCtx, indexCtx);
            JSONObject remaining = new JSONObject();
            if (payloadObj instanceof JSONObject) {{
                JSONObject src = (JSONObject) payloadObj;
                Iterator<String> pk = src.keys();
                while (pk.hasNext()) {{
                    String k = pk.next();
                    try {{ remaining.put(k, src.opt(k)); }} catch (Exception ignored) {{}}
                }}
            }}
            String resolvedPath = substituteRouteParams(rawPath, remaining);
            String finalUrlStr = base + resolvedPath;
            if (("GET".equals(method) || "DELETE".equals(method)) && remaining.length() > 0) {{
                StringBuilder qs = new StringBuilder();
                Iterator<String> qk = remaining.keys();
                while (qk.hasNext()) {{
                    String k = qk.next();
                    Object v = remaining.opt(k);
                    if (v == null || v == JSONObject.NULL) continue;
                    if (qs.length() > 0) qs.append('&');
                    try {{
                        qs.append(URLEncoder.encode(k, "UTF-8")).append('=').append(URLEncoder.encode(String.valueOf(v), "UTF-8"));
                    }} catch (Exception ignored) {{}}
                }}
                if (qs.length() > 0) {{
                    finalUrlStr += (finalUrlStr.contains("?") ? "&" : "?") + qs;
                }}
            }}

            final String reqUrl = finalUrlStr;
            final String reqAuth = authHeader;
            final String bodyJson = remaining.toString();
            final int nextIdx = idx + 1;

            executor.execute(() -> {{
                try {{
                    URL url = new URL(reqUrl);
                    HttpURLConnection conn = (HttpURLConnection) url.openConnection();
                    conn.setRequestMethod(method);
                    conn.setConnectTimeout(8000);
                    conn.setReadTimeout(8000);
                    conn.setRequestProperty("Content-Type", "application/json");
                    conn.setRequestProperty("Accept", "application/json");
                    if (reqAuth != null) conn.setRequestProperty("Authorization", reqAuth);
                    if (!"GET".equals(method) && !"DELETE".equals(method)) {{
                        conn.setDoOutput(true);
                        try (OutputStream os = conn.getOutputStream()) {{
                            os.write(bodyJson.getBytes(StandardCharsets.UTF_8));
                        }}
                    }}
                    int status = conn.getResponseCode();
                    InputStream is = status >= 400 ? conn.getErrorStream() : conn.getInputStream();
                    String respText = is != null ? readStream(is) : "{{}}";
                    if (status < 200 || status >= 300) {{
                        throw new RuntimeException("HTTP " + status);
                    }}
                    Object data = new JSONTokener(respText).nextValue();
                    mainHandler.post(() -> {{
                        JSONObject bind = act.optJSONObject("bind");
                        if (bind != null) {{
                            String sigId = bind.optString("signal");
                            Object val = evalExpr(bind.optJSONObject("value"), data, itemCtx, indexCtx);
                            signals.put(sigId, val);
                            recomputeComputedSignals();
                            savePersistedSignals();
                            updateTexts();
                        }}
                        if (nextIdx < chain.size()) {{
                            runActionChain(ui, events, chain, nextIdx, itemCtx, indexCtx, allowLoading);
                        }}
                    }});
                }} catch (Exception ex) {{
                    mainHandler.post(() -> {{
                        if (findEvent(events, "err") != null) {{
                            runNodeEvent(ui, "err", itemCtx, indexCtx);
                        }} else {{
                            Toast.makeText(MainActivity.this, "Error: " + ex.getMessage(), Toast.LENGTH_SHORT).show();
                        }}
                    }});
                }}
            }});
            return;
        }}
    }}

    private String getSrvProp(JSONObject srvNode, String key) {{
        JSONArray props = srvNode.optJSONArray("props");
        if (props == null) return null;
        for (int i = 0; i < props.length(); i++) {{
            JSONObject p = props.optJSONObject(i);
            if (p != null && key.equals(p.optString("key"))) {{
                JSONObject valObj = p.optJSONObject("value");
                if (valObj != null && valObj.has("value")) return String.valueOf(valObj.opt("value"));
                Object direct = p.opt("value");
                return direct != null ? String.valueOf(direct) : null;
            }}
        }}
        return null;
    }}

    private String substituteRouteParams(String path, JSONObject remaining) {{
        if (path == null || remaining == null || remaining.length() == 0) return path == null ? "/" : path;
        String out = path;
        List<String> matched = new ArrayList<>();
        Iterator<String> keys = remaining.keys();
        while (keys.hasNext()) {{
            String k = keys.next();
            String tokColon = ":" + k;
            String tokBrace = "{{" + k + "}}";
            if (out.contains(tokColon) || out.contains(tokBrace)) {{
                String enc = String.valueOf(remaining.opt(k));
                try {{ enc = URLEncoder.encode(enc, "UTF-8"); }} catch (Exception ignored) {{}}
                out = out.replace(tokColon, enc).replace(tokBrace, enc);
                matched.add(k);
            }}
        }}
        for (String k : matched) remaining.remove(k);
        return out;
    }}

    private JSONObject findEvent(JSONArray events, String name) {{
        for (int i = 0; i < events.length(); i++) {{
            JSONObject ev = events.optJSONObject(i);
            if (ev != null && name.equals(ev.optString("event"))) return ev;
        }}
        return null;
    }}

    private Object invokeSqlite(String alias, String method, JSONArray argExprs, Object resObj, Object itemCtx, int indexCtx) {{
        try {{
            if ("open".equals(method)) {{
                String rawPath = String.valueOf(argExprs != null && argExprs.length() > 0 ? evalExpr(argExprs.optJSONObject(0), resObj, itemCtx, indexCtx) : "aion.db");
                SQLiteDatabase db = ":memory:".equals(rawPath)
                    ? SQLiteDatabase.create(null)
                    : SQLiteDatabase.openOrCreateDatabase(getDatabasePath(rawPath), null);
                SQLiteDatabase prev = sqliteDbs.put(alias, db);
                if (prev != null && prev != db && prev.isOpen()) prev.close();
                return null;
            }}
            SQLiteDatabase db = sqliteDbs.get(alias);
            if (db == null || !db.isOpen()) return null;
            if ("tx_begin".equals(method)) {{ db.beginTransaction(); return null; }}
            if ("tx_commit".equals(method)) {{ db.setTransactionSuccessful(); db.endTransaction(); return null; }}
            if ("tx_rollback".equals(method)) {{ if (db.inTransaction()) db.endTransaction(); return null; }}
            if ("raw_exec".equals(method)) {{
                String sql = String.valueOf(argExprs != null && argExprs.length() > 0 ? evalExpr(argExprs.optJSONObject(0), resObj, itemCtx, indexCtx) : "");
                for (String stmt : sql.split(";")) {{
                    String trimmed = stmt.trim();
                    if (!trimmed.isEmpty()) db.execSQL(trimmed);
                }}
                return null;
            }}
            if ("exec".equals(method)) {{
                String sql = String.valueOf(argExprs != null && argExprs.length() > 0 ? evalExpr(argExprs.optJSONObject(0), resObj, itemCtx, indexCtx) : "");
                Object paramsO = (argExprs != null && argExprs.length() > 1) ? evalExpr(argExprs.optJSONObject(1), resObj, itemCtx, indexCtx) : null;
                SQLiteStatement st = db.compileStatement(sql);
                try {{
                    if (paramsO instanceof JSONArray) {{
                        JSONArray pa = (JSONArray) paramsO;
                        for (int i = 0; i < pa.length(); i++) {{
                            Object pv = pa.opt(i);
                            if (pv == null || pv == JSONObject.NULL) st.bindNull(i + 1);
                            else if (pv instanceof Boolean) st.bindLong(i + 1, ((Boolean) pv) ? 1L : 0L);
                            else if (pv instanceof Integer || pv instanceof Long) st.bindLong(i + 1, ((Number) pv).longValue());
                            else if (pv instanceof Number) st.bindDouble(i + 1, ((Number) pv).doubleValue());
                            else st.bindString(i + 1, String.valueOf(pv));
                        }}
                    }}
                    return st.executeUpdateDelete();
                }} finally {{
                    st.close();
                }}
            }}
            if ("query".equals(method) || "query_one".equals(method)) {{
                String sql = String.valueOf(argExprs != null && argExprs.length() > 0 ? evalExpr(argExprs.optJSONObject(0), resObj, itemCtx, indexCtx) : "");
                Object paramsO = (argExprs != null && argExprs.length() > 1) ? evalExpr(argExprs.optJSONObject(1), resObj, itemCtx, indexCtx) : null;
                String[] bindArgs = null;
                if (paramsO instanceof JSONArray) {{
                    JSONArray pa = (JSONArray) paramsO;
                    bindArgs = new String[pa.length()];
                    for (int i = 0; i < pa.length(); i++) {{
                        Object pv = pa.opt(i);
                        bindArgs[i] = (pv == null || pv == JSONObject.NULL) ? "" : String.valueOf(pv);
                    }}
                }}
                JSONArray rows = new JSONArray();
                Cursor c = db.rawQuery(sql, bindArgs);
                try {{
                    String[] cols = c.getColumnNames();
                    while (c.moveToNext()) {{
                        JSONObject row = new JSONObject();
                        for (int i = 0; i < cols.length; i++) {{
                            int t = c.getType(i);
                            if (t == Cursor.FIELD_TYPE_INTEGER) row.put(cols[i], c.getLong(i));
                            else if (t == Cursor.FIELD_TYPE_FLOAT) row.put(cols[i], c.getDouble(i));
                            else if (t == Cursor.FIELD_TYPE_STRING) row.put(cols[i], c.getString(i));
                            else row.put(cols[i], JSONObject.NULL);
                        }}
                        rows.put(row);
                    }}
                }} finally {{
                    c.close();
                }}
                if ("query_one".equals(method)) return rows.length() > 0 ? rows.opt(0) : null;
                return rows;
            }}
        }} catch (Exception e) {{
            Toast.makeText(this, "SQLite error: " + e.getMessage(), Toast.LENGTH_SHORT).show();
        }}
        return null;
    }}

    private Object evalExpr(JSONObject expr, Object resObj, Object itemCtx, int indexCtx) {{
        if (expr == null) return null;
        JSONObject kind = expr.optJSONObject("kind");
        if (kind == null) return null;
        String k = kind.optString("expr_kind");
        if ("int".equals(k) || "float".equals(k) || "str".equals(k) || "bool".equals(k)) {{
            return kind.opt("value");
        }}
        if ("node_ref".equals(k)) {{
            return signals.get(kind.optString("value"));
        }}
        if ("ident".equals(k)) {{
            String idName = kind.optString("value");
            if ("res".equals(idName)) return resObj;
            if ("item".equals(idName)) return itemCtx;
            if ("index".equals(idName)) return indexCtx;
            return null;
        }}
        if ("member".equals(k)) {{
            JSONObject v = kind.optJSONObject("value");
            Object obj = evalExpr(v.optJSONObject("object"), resObj, itemCtx, indexCtx);
            if (obj instanceof JSONObject) {{
                return ((JSONObject) obj).opt(v.optString("field"));
            }}
            return null;
        }}
        if ("object".equals(k)) {{
            JSONArray pairs = kind.optJSONArray("value");
            JSONObject out = new JSONObject();
            if (pairs != null) {{
                for (int i = 0; i < pairs.length(); i++) {{
                    JSONArray pair = pairs.optJSONArray(i);
                    if (pair != null && pair.length() == 2) {{
                        try {{
                            out.put(pair.getString(0), evalExpr(pair.getJSONObject(1), resObj, itemCtx, indexCtx));
                        }} catch (Exception ignored) {{}}
                    }}
                }}
            }}
            return out;
        }}
        if ("list".equals(k)) {{
            JSONArray items = kind.optJSONArray("value");
            JSONArray out = new JSONArray();
            if (items != null) {{
                for (int i = 0; i < items.length(); i++) {{
                    out.put(evalExpr(items.optJSONObject(i), resObj, itemCtx, indexCtx));
                }}
            }}
            return out;
        }}
        if ("call".equals(k)) {{
            JSONObject cv = kind.optJSONObject("value");
            JSONObject callee = cv != null ? cv.optJSONObject("callee") : null;
            JSONObject ck = callee != null ? callee.optJSONObject("kind") : null;
            JSONArray cargs = cv != null ? cv.optJSONArray("args") : null;
            if (ck != null && "member".equals(ck.optString("expr_kind"))) {{
                JSONObject mv = ck.optJSONObject("value");
                JSONObject obj = mv != null ? mv.optJSONObject("object") : null;
                JSONObject ok = obj != null ? obj.optJSONObject("kind") : null;
                String alias = ok != null ? ok.optString("value") : "";
                String method = mv != null ? mv.optString("field") : "";
                return invokeSqlite(alias, method, cargs, resObj, itemCtx, indexCtx);
            }}
            String cn = ck != null ? ck.optString("value") : "";
            if ("UID".equals(cn)) return UUID.randomUUID().toString();
            if ("NOW".equals(cn)) return (double) System.currentTimeMillis();
            if ("FMT_TIME".equals(cn)) {{
                long s = Math.max(0L, (long) Math.floor(toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0)));
                long h = s / 3600L, m = (s % 3600L) / 60L, r = s % 60L;
                return h > 0 ? String.format(Locale.US, "%02d:%02d:%02d", h, m, r) : String.format(Locale.US, "%02d:%02d", m, r);
            }}
            if ("FMT_MONEY".equals(cn)) {{
                double amt = toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0);
                Object symO = (cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : "$";
                return String.valueOf(symO == null ? "$" : symO) + String.format(Locale.US, "%,.2f", amt);
            }}
            if ("SUM".equals(cn)) {{
                Object arrO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                Object fldO = (cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : null;
                String fld = fldO != null ? String.valueOf(fldO) : null;
                double sum = 0.0;
                if (arrO instanceof JSONArray) {{
                    JSONArray ja = (JSONArray) arrO;
                    for (int i = 0; i < ja.length(); i++) {{
                        Object el = ja.opt(i);
                        sum += toNum(fld != null && el instanceof JSONObject ? ((JSONObject) el).opt(fld) : el);
                    }}
                }}
                return sum;
            }}
            if ("SUM_WHERE".equals(cn)) {{
                Object arrO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                String sf = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : "");
                String wf = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(2), resObj, itemCtx, indexCtx) : "");
                String mv = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(3), resObj, itemCtx, indexCtx) : "");
                double sum = 0.0;
                if (arrO instanceof JSONArray) {{
                    JSONArray ja = (JSONArray) arrO;
                    for (int i = 0; i < ja.length(); i++) {{
                        Object el = ja.opt(i);
                        if (el instanceof JSONObject) {{
                            JSONObject jo = (JSONObject) el;
                            if (mv.equals(String.valueOf(jo.opt(wf)))) sum += toNum(jo.opt(sf));
                        }}
                    }}
                }}
                return sum;
            }}
            if ("COUNT".equals(cn)) {{
                Object arrO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                return (arrO instanceof JSONArray) ? ((JSONArray) arrO).length() : 0;
            }}
            if ("COUNT_WHERE".equals(cn)) {{
                Object arrO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                String wf = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : "");
                String mv = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(2), resObj, itemCtx, indexCtx) : "");
                int count = 0;
                if (arrO instanceof JSONArray) {{
                    JSONArray ja = (JSONArray) arrO;
                    for (int i = 0; i < ja.length(); i++) {{
                        Object el = ja.opt(i);
                        if (el instanceof JSONObject && mv.equals(String.valueOf(((JSONObject) el).opt(wf)))) count++;
                    }}
                }}
                return count;
            }}
            if ("MIN".equals(cn)) {{
                double a = toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0);
                double b = toNum((cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : 0);
                return Math.min(a, b);
            }}
            if ("MAX".equals(cn)) {{
                double a = toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0);
                double b = toNum((cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : 0);
                return Math.max(a, b);
            }}
            if ("CLAMP".equals(cn)) {{
                double v = toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0);
                double lo = toNum((cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : 0);
                double hi = toNum((cargs != null && cargs.length() > 2) ? evalExpr(cargs.optJSONObject(2), resObj, itemCtx, indexCtx) : lo);
                return Math.min(Math.max(v, Math.min(lo, hi)), Math.max(lo, hi));
            }}
            if ("MAP_GET".equals(cn)) {{
                Object obj = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                String key = String.valueOf((cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : "");
                Object def = (cargs != null && cargs.length() > 2) ? evalExpr(cargs.optJSONObject(2), resObj, itemCtx, indexCtx) : null;
                if (obj instanceof JSONObject && ((JSONObject) obj).has(key)) return ((JSONObject) obj).opt(key);
                return def;
            }}
            if ("FILTER".equals(cn)) {{
                Object arrO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                String wf = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : "");
                String mv = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(2), resObj, itemCtx, indexCtx) : "");
                JSONArray out = new JSONArray();
                if (arrO instanceof JSONArray) {{
                    JSONArray ja = (JSONArray) arrO;
                    for (int i = 0; i < ja.length(); i++) {{
                        Object el = ja.opt(i);
                        if (el instanceof JSONObject && mv.equals(String.valueOf(((JSONObject) el).opt(wf)))) out.put(el);
                    }}
                }}
                return out;
            }}
            if ("FILTER_CONTAINS".equals(cn)) {{
                Object arrO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                String fld = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : "");
                String q = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(2), resObj, itemCtx, indexCtx) : "").trim().toLowerCase(Locale.US);
                JSONArray out = new JSONArray();
                if (arrO instanceof JSONArray) {{
                    JSONArray ja = (JSONArray) arrO;
                    for (int i = 0; i < ja.length(); i++) {{
                        Object el = ja.opt(i);
                        if (q.isEmpty()) {{ out.put(el); continue; }}
                        Object val = (el instanceof JSONObject) ? ((JSONObject) el).opt(fld) : el;
                        if (String.valueOf(val == null ? "" : val).toLowerCase(Locale.US).contains(q)) out.put(el);
                    }}
                }}
                return out;
            }}
            if ("SORT_BY".equals(cn)) {{
                Object arrO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                final String fld = String.valueOf(cargs != null ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : "");
                final boolean desc = "desc".equalsIgnoreCase(String.valueOf((cargs != null && cargs.length() > 2) ? evalExpr(cargs.optJSONObject(2), resObj, itemCtx, indexCtx) : "asc"));
                List<Object> list = new ArrayList<>();
                if (arrO instanceof JSONArray) {{
                    JSONArray ja = (JSONArray) arrO;
                    for (int i = 0; i < ja.length(); i++) list.add(ja.opt(i));
                }}
                java.util.Collections.sort(list, (a, b) -> {{
                    Object av = (a instanceof JSONObject) ? ((JSONObject) a).opt(fld) : a;
                    Object bv = (b instanceof JSONObject) ? ((JSONObject) b).opt(fld) : b;
                    int cmp = (av instanceof Number && bv instanceof Number)
                        ? Double.compare(((Number) av).doubleValue(), ((Number) bv).doubleValue())
                        : String.valueOf(av == null ? "" : av).compareTo(String.valueOf(bv == null ? "" : bv));
                    return desc ? -cmp : cmp;
                }});
                JSONArray out = new JSONArray();
                for (Object el : list) out.put(el);
                return out;
            }}
            if ("ABS".equals(cn)) return Math.abs(toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0));
            if ("FLOOR".equals(cn)) return Math.floor(toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0));
            if ("CEIL".equals(cn)) return Math.ceil(toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0));
            if ("TO_INT".equals(cn)) return (int) toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0);
            if ("TO_FLOAT".equals(cn)) return toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0);
            if ("TO_STR".equals(cn)) {{ Object v = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : ""; return v == null ? "" : String.valueOf(v); }}
            if ("TRIM".equals(cn)) {{ Object v = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : ""; return v == null ? "" : String.valueOf(v).trim(); }}
            if ("LOWER".equals(cn)) {{ Object v = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : ""; return v == null ? "" : String.valueOf(v).toLowerCase(Locale.US); }}
            if ("UPPER".equals(cn)) {{ Object v = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : ""; return v == null ? "" : String.valueOf(v).toUpperCase(Locale.US); }}
            if ("LEN".equals(cn)) {{
                Object v = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                if (v instanceof JSONArray) return ((JSONArray) v).length();
                if (v instanceof JSONObject) return ((JSONObject) v).length();
                return v == null ? 0 : String.valueOf(v).length();
            }}
            if ("CONTAINS".equals(cn)) {{
                Object h = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                String n = String.valueOf((cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : "");
                if (h instanceof JSONObject) return ((JSONObject) h).has(n);
                if (h instanceof JSONArray) {{
                    JSONArray ja = (JSONArray) h;
                    for (int i = 0; i < ja.length(); i++) if (n.equals(String.valueOf(ja.opt(i)))) return true;
                    return false;
                }}
                return h != null && String.valueOf(h).contains(n);
            }}
            if ("ROUND".equals(cn)) {{
                double v = toNum(cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : 0);
                int dec = (int) toNum((cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : 0);
                double f = Math.pow(10.0, dec);
                return Math.round(v * f) / f;
            }}
            if ("FMT_DATE".equals(cn)) {{
                Object rawO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : null;
                Object fmtO = (cargs != null && cargs.length() > 1) ? evalExpr(cargs.optJSONObject(1), resObj, itemCtx, indexCtx) : null;
                return aionFmtDate(rawO, fmtO);
            }}
            if ("CLIPBOARD".equals(cn)) {{
                Object txtO = cargs != null ? evalExpr(cargs.optJSONObject(0), resObj, itemCtx, indexCtx) : "";
                aionClipboard(txtO == null ? "" : String.valueOf(txtO));
                return "";
            }}
            return null;
        }}
        if ("null".equals(k)) {{
            return null;
        }}
        if ("not".equals(k)) {{
            return !truthy(evalExpr(kind.optJSONObject("value"), resObj, itemCtx, indexCtx));
        }}
        if ("ternary".equals(k)) {{
            JSONObject tv = kind.optJSONObject("value");
            if (tv == null) return null;
            return truthy(evalExpr(tv.optJSONObject("cond"), resObj, itemCtx, indexCtx))
                ? evalExpr(tv.optJSONObject("then_expr"), resObj, itemCtx, indexCtx)
                : evalExpr(tv.optJSONObject("else_expr"), resObj, itemCtx, indexCtx);
        }}
        if ("binary".equals(k)) {{
            JSONObject v = kind.optJSONObject("value");
            if (v == null) return null;
            String op = v.optString("op");
            Object l = evalExpr(v.optJSONObject("left"), resObj, itemCtx, indexCtx);
            Object r = evalExpr(v.optJSONObject("right"), resObj, itemCtx, indexCtx);
            double ln = toNum(l), rn = toNum(r);
            switch (op) {{
                case "Add":
                    if (l instanceof String || r instanceof String) return String.valueOf(l == null ? "" : l) + String.valueOf(r == null ? "" : r);
                    return numOut(ln + rn, l, r);
                case "Sub": return numOut(ln - rn, l, r);
                case "Mul": return numOut(ln * rn, l, r);
                case "Div": return rn != 0 ? numOut(ln / rn, l, r) : (Object) Integer.valueOf(0);
                case "Eq":
                    if (l instanceof Boolean && r instanceof Boolean) return ((Boolean) l).equals(r);
                    return (l instanceof Number && r instanceof Number) ? ln == rn : String.valueOf(l).equals(String.valueOf(r));
                case "Ne":
                    if (l instanceof Boolean && r instanceof Boolean) return !((Boolean) l).equals(r);
                    return (l instanceof Number && r instanceof Number) ? ln != rn : !String.valueOf(l).equals(String.valueOf(r));
                case "Lt": return ln < rn;
                case "Le": return ln <= rn;
                case "Gt": return ln > rn;
                case "Ge": return ln >= rn;
                case "And": return truthy(l) && truthy(r);
                case "Or": return truthy(l) || truthy(r);
                default: return null;
            }}
        }}
        return null;
    }}

    private void recomputeComputedSignals() {{
        if (computedNodes.isEmpty()) return;
        int maxPasses = Math.min(computedNodes.size() + 1, 8);
        for (int pass = 0; pass < maxPasses; pass++) {{
            boolean changed = false;
            for (JSONObject cn : computedNodes) {{
                String cid = cn.optString("id", "");
                JSONObject kind = cn.optJSONObject("kind");
                JSONObject expr = kind != null ? kind.optJSONObject("expr") : null;
                if (cid.isEmpty() || expr == null) continue;
                Object next = evalExpr(expr, null, null, -1);
                Object prev = signals.get(cid);
                if (!valuesEqual(prev, next)) {{
                    signals.put(cid, next);
                    changed = true;
                }}
            }}
            if (!changed) break;
        }}
    }}

    private static boolean valuesEqual(Object a, Object b) {{
        if (Objects.equals(a, b)) return true;
        if ((a instanceof JSONArray && b instanceof JSONArray) || (a instanceof JSONObject && b instanceof JSONObject)) {{
            return a.toString().equals(b.toString());
        }}
        if (a instanceof Number && b instanceof Number) {{
            return Double.compare(((Number) a).doubleValue(), ((Number) b).doubleValue()) == 0;
        }}
        return false;
    }}

    private void aionClipboard(String text) {{
        try {{
            ClipboardManager cm = (ClipboardManager) getSystemService(CLIPBOARD_SERVICE);
            if (cm != null) cm.setPrimaryClip(ClipData.newPlainText("AION", text == null ? "" : text));
        }} catch (Exception ignored) {{}}
    }}

    private static String aionFmtDate(Object rawObj, Object fmtObj) {{
        if (rawObj == null) return "";
        String s = String.valueOf(rawObj).trim();
        if (s.isEmpty()) return "";
        String fmt = (fmtObj != null && !String.valueOf(fmtObj).isEmpty()) ? String.valueOf(fmtObj) : "YYYY-MM-DD HH:mm";
        Matcher m = Pattern.compile("^(\\d{{4}})-(\\d{{2}})-(\\d{{2}})(?:[T ](\\d{{2}}):(\\d{{2}})(?::(\\d{{2}}))?)?").matcher(s);
        if (m.find()) {{
            return fmt
                .replace("YYYY", m.group(1))
                .replace("MM", m.group(2))
                .replace("DD", m.group(3))
                .replace("HH", m.group(4) != null ? m.group(4) : "00")
                .replace("mm", m.group(5) != null ? m.group(5) : "00")
                .replace("ss", m.group(6) != null ? m.group(6) : "00");
        }}
        Date date = null;
        try {{
            long ms = (long) Double.parseDouble(s);
            date = new Date(ms);
        }} catch (Exception ignored) {{}}
        if (date == null) return s;
        String javaFmt = fmt.replace("YYYY", "yyyy").replace("DD", "dd");
        try {{
            SimpleDateFormat sdf = new SimpleDateFormat(javaFmt, Locale.US);
            sdf.setTimeZone(java.util.TimeZone.getTimeZone("UTC"));
            return sdf.format(date);
        }} catch (Exception e) {{
            return s;
        }}
    }}

    private static double toNum(Object o) {{
        if (o instanceof Number) return ((Number) o).doubleValue();
        try {{ return Double.parseDouble(String.valueOf(o)); }} catch (Exception e) {{ return 0.0; }}
    }}

    private static Object numOut(double d, Object l, Object r) {{
        boolean li = (l instanceof Integer || l instanceof Long);
        boolean ri = (r instanceof Integer || r instanceof Long);
        if (li && ri && d == Math.rint(d) && Math.abs(d) < 2147483647.0) return (int) d;
        return d;
    }}

    private static boolean truthy(Object v) {{
        if (v == null || v == JSONObject.NULL) return false;
        if (v instanceof Boolean) return (Boolean) v;
        if (v instanceof Number) return ((Number) v).doubleValue() != 0.0;
        String s = String.valueOf(v);
        return !(s.isEmpty() || "false".equals(s) || "null".equals(s));
    }}

    private class ShapeView extends View {{
        final boolean ring;
        final String sigId;
        final String trackRaw, fillRaw;
        final float thick, radius;
        final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);

        ShapeView(boolean ring, String sigId, String trackRaw, String fillRaw, float thick, float radius) {{
            super(MainActivity.this);
            this.ring = ring;
            this.sigId = sigId;
            this.trackRaw = trackRaw;
            this.fillRaw = fillRaw;
            this.thick = thick;
            this.radius = radius;
        }}

        @Override
        protected void onDraw(Canvas c) {{
            float pct = (float) Math.max(0.0, Math.min(100.0, toNum(sigId == null ? 0 : signals.get(sigId))));
            float w = getWidth(), h = getHeight();
            int track = parseColorSafe(resolveColor(trackRaw, "#E2E8F0"), Color.LTGRAY);
            int fill = parseColorSafe(resolveColor(fillRaw, "#2563EB"), Color.BLUE);
            if (ring) {{
                float t = Math.max(1f, thick);
                paint.setStyle(Paint.Style.STROKE);
                paint.setStrokeWidth(t);
                RectF r = new RectF(t / 2f, t / 2f, w - t / 2f, h - t / 2f);
                paint.setColor(track);
                c.drawArc(r, 0f, 360f, false, paint);
                paint.setColor(fill);
                c.drawArc(r, -90f, 360f * pct / 100f, false, paint);
            }} else {{
                paint.setStyle(Paint.Style.FILL);
                paint.setColor(track);
                c.drawRoundRect(new RectF(0f, 0f, w, h), radius, radius, paint);
                paint.setColor(fill);
                c.drawRoundRect(new RectF(0f, 0f, w * pct / 100f, h), radius, radius, paint);
            }}
        }}
    }}

    private void aionBeep() {{
        try {{
            ToneGenerator tg = new ToneGenerator(AudioManager.STREAM_ALARM, 100);
            tg.startTone(ToneGenerator.TONE_CDMA_ALERT_CALL_GUARD, 1500);
        }} catch (Exception ignored) {{}}
        try {{
            Vibrator vib = (Vibrator) getSystemService(VIBRATOR_SERVICE);
            if (vib != null) vib.vibrate(600);
        }} catch (Exception ignored) {{}}
    }}

    private void aionNotify(String title, String body) {{
        try {{
            if (Build.VERSION.SDK_INT >= 33
                    && checkSelfPermission("android.permission.POST_NOTIFICATIONS") != PackageManager.PERMISSION_GRANTED) {{
                requestPermissions(new String[]{{"android.permission.POST_NOTIFICATIONS"}}, 77);
                Toast.makeText(this, title + (body.isEmpty() ? "" : ": " + body), Toast.LENGTH_LONG).show();
                return;
            }}
            NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
            Notification.Builder nb;
            if (Build.VERSION.SDK_INT >= 26) {{
                nm.createNotificationChannel(new NotificationChannel("aion_alerts", "AION", NotificationManager.IMPORTANCE_HIGH));
                nb = new Notification.Builder(this, "aion_alerts");
            }} else {{
                nb = new Notification.Builder(this);
            }}
            nb.setSmallIcon(android.R.drawable.ic_dialog_info).setContentTitle(title).setContentText(body).setAutoCancel(true);
            nm.notify((int) (System.currentTimeMillis() % Integer.MAX_VALUE), nb.build());
        }} catch (Exception e) {{
            Toast.makeText(this, title + (body.isEmpty() ? "" : ": " + body), Toast.LENGTH_LONG).show();
        }}
    }}

    private void startTicks() {{
        for (Map.Entry<String, JSONObject> entry : nodeMap.entrySet()) {{
            JSONObject ui = entry.getValue();
            if (!"ui".equals(ui.optString("node_type"))) continue;
            JSONArray evs = ui.optJSONArray("events");
            if (evs == null) continue;
            Set<String> seen = new HashSet<>();
            for (int i = 0; i < evs.length(); i++) {{
                JSONObject ev = evs.optJSONObject(i);
                if (ev == null) continue;
                String name = ev.optString("event");
                if (!name.matches("tick\\d*") || !seen.add(name)) continue;
                long ms = "tick".equals(name) ? 1000L : Math.max(50L, Long.parseLong(name.substring(4)));
                Runnable r = new Runnable() {{
                    @Override public void run() {{
                        runNodeEvent(ui, name, null, -1);
                        mainHandler.postDelayed(this, ms);
                    }}
                }};
                mainHandler.postDelayed(r, ms);
            }}
        }}
    }}

    @Override
    protected void onDestroy() {{
        devReloadRunning = false;
        mainHandler.removeCallbacksAndMessages(null);
        super.onDestroy();
    }}

    private void requestExtPermission(String permission, Runnable onGranted, Runnable onDenied) {{
        if (Build.VERSION.SDK_INT < 23 || checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED) {{
            if (onGranted != null) mainHandler.post(onGranted);
            return;
        }}
        int code = nextPermReqCode++;
        pendingPerms.put(code, new Runnable[]{{onGranted, onDenied}});
        requestPermissions(new String[]{{permission}}, code);
    }}

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {{
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        Runnable[] cbs = pendingPerms.remove(requestCode);
        if (cbs != null) {{
            boolean granted = grantResults != null && grantResults.length > 0
                && grantResults[0] == PackageManager.PERMISSION_GRANTED;
            Runnable cb = granted ? cbs[0] : cbs[1];
            if (cb != null) mainHandler.post(cb);
        }}
    }}

    private void updateTexts() {{
        recomputeComputedSignals();
        applyRouterVisibility();
        for (Runnable r : styleUpdaters) r.run();
        for (View sv : shapeViews) sv.invalidate();
        for (TextBinding b : textBindings) {{
            b.view.setText(resolveText(b.template, null));
            b.view.setTextColor(parseColorSafe(resolveColor(b.colorRaw, "#0F172A"), Color.BLACK));
        }}
        for (Runnable r : listUpdaters) r.run();
        for (Runnable r : extSignalListeners) r.run();
    }}

    private static String formatSignalScalar(Object v) {{
        if (v == null || v == JSONObject.NULL) return "";
        if (v instanceof Double || v instanceof Float) {{
            double d = ((Number) v).doubleValue();
            if (d == Math.rint(d) && !Double.isInfinite(d) && Math.abs(d) < 9e15) {{
                return String.valueOf((long) d);
            }}
        }}
        return String.valueOf(v);
    }}

    private String resolveText(String template, Object item) {{
        if (template == null || template.isEmpty()) return "";
        Matcher m = INTERP_PATTERN.matcher(template);
        StringBuffer sb = new StringBuffer();
        while (m.find()) {{
            String sigId = m.group(1);
            String path = m.group(2);
            if (!signals.containsKey(sigId)) {{
                m.appendReplacement(sb, Matcher.quoteReplacement(m.group(0)));
                continue;
            }}
            Object cur = signals.get(sigId);
            if (path != null && !path.isEmpty()) {{
                for (String part : path.split("\\.")) {{
                    if (cur instanceof JSONObject && ((JSONObject) cur).has(part)) {{
                        cur = ((JSONObject) cur).opt(part);
                    }} else {{
                        cur = null;
                        break;
                    }}
                }}
            }}
            String repl = (cur == null || cur == JSONObject.NULL) ? "" : formatSignalScalar(cur);
            m.appendReplacement(sb, Matcher.quoteReplacement(repl));
        }}
        m.appendTail(sb);
        String out = sb.toString();
        if (item instanceof JSONObject) {{
            JSONObject jo = (JSONObject) item;
            Iterator<String> keys = jo.keys();
            while (keys.hasNext()) {{
                String fk = keys.next();
                Object fv = jo.opt(fk);
                out = out.replace("{{item." + fk + "}}", fv == null || fv == JSONObject.NULL ? "" : formatSignalScalar(fv));
            }}
        }} else if (item != null) {{
            out = out.replace("{{item}}", formatSignalScalar(item));
        }}
        return out;
    }}

    private String resolveColor(String raw, String fallback) {{
        if (raw == null) return fallback;
        String s = raw.trim();
        if (s.isEmpty()) return fallback;
        if (s.startsWith("#S") || s.startsWith("#C")) {{
            Object v = signals.get(s);
            if (v != null && v != JSONObject.NULL) {{
                String rs = String.valueOf(v).trim();
                if (!rs.isEmpty()) return rs;
            }}
            return fallback;
        }}
        return s;
    }}

    private static JSONObject getUiArgObj(JSONArray args, String key, int posIdx) {{
        if (args == null) return null;
        if (key != null && !key.isEmpty()) {{
            for (int i = 0; i < args.length(); i++) {{
                JSONObject a = args.optJSONObject(i);
                if (a != null && "named".equals(a.optString("arg_kind"))) {{
                    JSONObject nv = a.optJSONObject("value");
                    if (nv != null && key.equals(nv.optString("key"))) {{
                        return nv.optJSONObject("value");
                    }}
                }}
            }}
        }}
        if (posIdx >= 0) {{
            int pi = 0;
            for (int i = 0; i < args.length(); i++) {{
                JSONObject a = args.optJSONObject(i);
                if (a != null && "named".equals(a.optString("arg_kind"))) continue;
                if (pi == posIdx) {{
                    if (a == null || "default".equals(a.optString("arg_kind"))) return null;
                    return a;
                }}
                pi++;
            }}
        }}
        return null;
    }}

    private static float getUiFloat(JSONArray args, String key, int posIdx, float fallback) {{
        JSONObject a = getUiArgObj(args, key, posIdx);
        if (a == null || !a.has("value")) return fallback;
        return (float) a.optDouble("value", fallback);
    }}

    private static String getUiString(JSONArray args, String key, int posIdx, String fallback) {{
        JSONObject a = getUiArgObj(args, key, posIdx);
        if (a == null || !a.has("value")) return fallback;
        Object v = a.opt("value");
        return v == null || v == JSONObject.NULL ? fallback : String.valueOf(v);
    }}

    private static boolean hasUiFlag(JSONArray args, String name) {{
        if (args == null || name == null) return false;
        for (int i = 0; i < args.length(); i++) {{
            JSONObject a = args.optJSONObject(i);
            if (a == null) continue;
            String ak = a.optString("arg_kind", "");
            if ("ident".equals(ak) && name.equals(a.optString("value"))) return true;
            if ("named".equals(ak)) {{
                JSONObject nv = a.optJSONObject("value");
                if (nv != null && name.equals(nv.optString("key"))) {{
                    JSONObject inner = nv.optJSONObject("value");
                    if (inner == null) return true;
                    String iak = inner.optString("arg_kind", "");
                    if ("bool".equals(iak)) return inner.optBoolean("value", false);
                    if ("ident".equals(iak)) {{
                        String s = inner.optString("value", "");
                        return "true".equals(s) || "on".equals(s);
                    }}
                    if ("int".equals(iak)) return inner.optInt("value", 0) != 0;
                    return true;
                }}
            }}
        }}
        return false;
    }}

    private static int parseColorSafe(String hex, int fallback) {{
        try {{ return Color.parseColor(hex); }} catch (Exception e) {{ return fallback; }}
    }}

    private static GradientDrawable makeBoxDrawable(String bgHex, float radius, String borderHex, int strokePx) {{
        GradientDrawable d = new GradientDrawable();
        d.setColor(bgHex != null ? parseColorSafe(bgHex, Color.TRANSPARENT) : Color.TRANSPARENT);
        if (radius > 0f) d.setCornerRadius(radius);
        if (borderHex != null && !borderHex.trim().isEmpty()) {{
            d.setStroke(Math.max(1, strokePx), parseColorSafe(borderHex.trim(), Color.TRANSPARENT));
        }}
        return d;
    }}

    private String readAsset(String name) throws Exception {{
        try (InputStream is = getAssets().open(name)) {{
            return readStream(is);
        }}
    }}

    private class CanvasView extends View {{
        private final JSONObject uiNode;
        private final String bgRaw;
        private final String cmdSig;
        private final float scale;
        private final Paint fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint strokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint textPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Path tmpPath = new Path();
        private final RectF tmpRect = new RectF();

        CanvasView(JSONObject uiNode, String bgRaw, String cmdSig, float scale) {{
            super(MainActivity.this);
            this.uiNode = uiNode;
            this.bgRaw = bgRaw;
            this.cmdSig = cmdSig;
            this.scale = scale;
            fillPaint.setStyle(Paint.Style.FILL);
            strokePaint.setStyle(Paint.Style.STROKE);
            strokePaint.setStrokeCap(Paint.Cap.ROUND);
            strokePaint.setStrokeJoin(Paint.Join.ROUND);
        }}

        @Override
        public boolean onHoverEvent(MotionEvent e) {{
            if (e.getActionMasked() == MotionEvent.ACTION_HOVER_MOVE
                    && findEvent(uiNode.optJSONArray("events"), "hover") != null) {{
                try {{
                    JSONObject pt = new JSONObject();
                    pt.put("x", Math.round(e.getX() / scale));
                    pt.put("y", Math.round(e.getY() / scale));
                    runNodeEvent(uiNode, "hover", pt, 0);
                    updateTexts();
                }} catch (Exception ignored) {{}}
                return true;
            }}
            return super.onHoverEvent(e);
        }}

        @Override
        public boolean onTouchEvent(MotionEvent e) {{
            JSONArray evs = uiNode.optJSONArray("events");
            if (evs == null || evs.length() == 0) return false;
            int action = e.getActionMasked();
            if (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_MOVE) {{
                try {{
                    JSONObject pt = new JSONObject();
                    pt.put("x", Math.round(e.getX() / scale));
                    pt.put("y", Math.round(e.getY() / scale));
                    runNodeEvent(uiNode, action == MotionEvent.ACTION_DOWN ? "tap" : "drag", pt, 0);
                    updateTexts();
                }} catch (Exception ignored) {{}}
                return true;
            }}
            return super.onTouchEvent(e);
        }}

        @Override
        protected void onDraw(Canvas canvas) {{
            super.onDraw(canvas);
            canvas.drawColor(parseColorSafe(resolveColor(bgRaw, "#0F172A"), Color.BLACK));
            if (cmdSig == null) return;
            Object raw = signals.get(cmdSig);
            if (!(raw instanceof JSONArray)) return;
            JSONArray cmds = (JSONArray) raw;
            for (int i = 0; i < cmds.length(); i++) {{
                JSONObject c = cmds.optJSONObject(i);
                if (c == null) continue;
                String op = c.optString("op", "");
                if ("rect".equals(op)) {{
                    float x = (float) c.optDouble("x", 0) * scale;
                    float y = (float) c.optDouble("y", 0) * scale;
                    float w = (float) c.optDouble("w", 0) * scale;
                    float h = (float) c.optDouble("h", 0) * scale;
                    float r = (float) c.optDouble("r", 0) * scale;
                    tmpRect.set(x, y, x + w, y + h);
                    String f = resolveColor(c.optString("fill", ""), "");
                    if (!f.isEmpty()) {{ fillPaint.setColor(parseColorSafe(f, Color.WHITE)); canvas.drawRoundRect(tmpRect, r, r, fillPaint); }}
                    String st = resolveColor(c.optString("stroke", ""), "");
                    if (!st.isEmpty()) {{ strokePaint.setColor(parseColorSafe(st, Color.WHITE)); strokePaint.setStrokeWidth((float) c.optDouble("sw", 2) * scale); canvas.drawRoundRect(tmpRect, r, r, strokePaint); }}
                }} else if ("circle".equals(op)) {{
                    float cx = (float) c.optDouble("cx", 0) * scale;
                    float cy = (float) c.optDouble("cy", 0) * scale;
                    float r = Math.max(0f, (float) c.optDouble("r", 0) * scale);
                    String f = resolveColor(c.optString("fill", ""), "");
                    if (!f.isEmpty()) {{ fillPaint.setColor(parseColorSafe(f, Color.WHITE)); canvas.drawCircle(cx, cy, r, fillPaint); }}
                    String st = resolveColor(c.optString("stroke", ""), "");
                    if (!st.isEmpty()) {{ strokePaint.setColor(parseColorSafe(st, Color.WHITE)); strokePaint.setStrokeWidth((float) c.optDouble("sw", 2) * scale); canvas.drawCircle(cx, cy, r, strokePaint); }}
                }} else if ("arc".equals(op)) {{
                    float cx = (float) c.optDouble("cx", 0) * scale;
                    float cy = (float) c.optDouble("cy", 0) * scale;
                    float r = Math.max(0f, (float) c.optDouble("r", 0) * scale);
                    float start = (float) c.optDouble("start", 0);
                    float sweep = (float) c.optDouble("sweep", 90);
                    tmpRect.set(cx - r, cy - r, cx + r, cy + r);
                    strokePaint.setColor(parseColorSafe(resolveColor(c.optString("stroke", "#2563EB"), "#2563EB"), Color.BLUE));
                    strokePaint.setStrokeWidth((float) c.optDouble("sw", 2) * scale);
                    canvas.drawArc(tmpRect, start, sweep, false, strokePaint);
                }} else if ("line".equals(op)) {{
                    strokePaint.setColor(parseColorSafe(resolveColor(c.optString("stroke", "#FFFFFF"), "#FFFFFF"), Color.WHITE));
                    strokePaint.setStrokeWidth((float) c.optDouble("sw", 2) * scale);
                    canvas.drawLine(
                        (float) c.optDouble("x1", 0) * scale,
                        (float) c.optDouble("y1", 0) * scale,
                        (float) c.optDouble("x2", 0) * scale,
                        (float) c.optDouble("y2", 0) * scale,
                        strokePaint
                    );
                }} else if ("path".equals(op)) {{
                    String d = c.optString("d", "");
                    if (!d.isEmpty()) {{
                        tmpPath.reset();
                        parseSvgPath(d, scale, tmpPath);
                        String f = resolveColor(c.optString("fill", ""), "");
                        if (!f.isEmpty()) {{ fillPaint.setColor(parseColorSafe(f, Color.WHITE)); canvas.drawPath(tmpPath, fillPaint); }}
                        String st = resolveColor(c.optString("stroke", ""), "");
                        if (!st.isEmpty()) {{ strokePaint.setColor(parseColorSafe(st, Color.WHITE)); strokePaint.setStrokeWidth((float) c.optDouble("sw", 2) * scale); canvas.drawPath(tmpPath, strokePaint); }}
                    }}
                }} else if ("text".equals(op)) {{
                    textPaint.setColor(parseColorSafe(resolveColor(c.optString("color", "#FFFFFF"), "#FFFFFF"), Color.WHITE));
                    textPaint.setTextSize((float) c.optDouble("size", 14) * scale);
                    canvas.drawText(c.optString("text", ""), (float) c.optDouble("x", 0) * scale, (float) c.optDouble("y", 0) * scale, textPaint);
                }} else if ("pixel".equals(op)) {{
                    float x = (float) c.optDouble("x", 0) * scale;
                    float y = (float) c.optDouble("y", 0) * scale;
                    float sz = Math.max(1f, (float) c.optDouble("size", 1)) * scale;
                    fillPaint.setColor(parseColorSafe(resolveColor(c.optString("color", "#FFFFFF"), "#FFFFFF"), Color.WHITE));
                    canvas.drawRect(x, y, x + sz, y + sz, fillPaint);
                }} else if ("pixels".equals(op)) {{
                    JSONArray pts = c.optJSONArray("pts");
                    float sz = Math.max(1f, (float) c.optDouble("size", 1)) * scale;
                    String defC = resolveColor(c.optString("color", "#FFFFFF"), "#FFFFFF");
                    if (pts != null) {{
                        for (int j = 0; j < pts.length(); j++) {{
                            Object item = pts.opt(j);
                            if (item instanceof JSONArray) {{
                                JSONArray pa = (JSONArray) item;
                                float px = (float) pa.optDouble(0, 0) * scale;
                                float py = (float) pa.optDouble(1, 0) * scale;
                                fillPaint.setColor(parseColorSafe(resolveColor(pa.optString(2, defC), defC), Color.WHITE));
                                canvas.drawRect(px, py, px + sz, py + sz, fillPaint);
                            }} else if (item instanceof JSONObject) {{
                                JSONObject po = (JSONObject) item;
                                float px = (float) po.optDouble("x", 0) * scale;
                                float py = (float) po.optDouble("y", 0) * scale;
                                fillPaint.setColor(parseColorSafe(resolveColor(po.optString("color", defC), defC), Color.WHITE));
                                canvas.drawRect(px, py, px + sz, py + sz, fillPaint);
                            }}
                        }}
                    }}
                }}
            }}
        }}
    }}

    private class IconView extends View {{
        private final String template;
        private final String colorRaw;
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Path path = new Path();

        IconView(String template, String colorRaw) {{
            super(MainActivity.this);
            this.template = template;
            this.colorRaw = colorRaw;
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeCap(Paint.Cap.ROUND);
            paint.setStrokeJoin(Paint.Join.ROUND);
        }}

        @Override
        protected void onDraw(Canvas canvas) {{
            super.onDraw(canvas);
            String name = resolveText(template, null).trim();
            String d = icons.get(name);
            if (d == null || d.isEmpty()) return;
            float s = Math.min(getWidth(), getHeight()) / 24f;
            if (s <= 0f) return;
            paint.setColor(parseColorSafe(resolveColor(colorRaw, "#0F172A"), Color.BLACK));
            paint.setStrokeWidth(Math.max(1.5f, 2f * s));
            path.reset();
            parseSvgPath(d, s, path);
            canvas.drawPath(path, paint);
        }}
    }}

    private static void parseSvgPath(String d, float s, Path out) {{
        int i = 0;
        int n = d.length();
        char cmd = 0;
        float cx = 0f, cy = 0f, sx = 0f, sy = 0f;
        while (i < n) {{
            while (i < n && (d.charAt(i) <= ' ' || d.charAt(i) == ',')) i++;
            if (i >= n) break;
            char ch = d.charAt(i);
            if ((ch >= 'A' && ch <= 'Z') || (ch >= 'a' && ch <= 'z')) {{
                cmd = ch;
                i++;
                if (cmd == 'Z' || cmd == 'z') {{
                    out.close();
                    cx = sx;
                    cy = sy;
                    continue;
                }}
            }}
            if (cmd == 0) break;
            float[] p = new float[6];
            int need = (cmd == 'H' || cmd == 'h' || cmd == 'V' || cmd == 'v') ? 1
                : (cmd == 'C' || cmd == 'c') ? 6
                : (cmd == 'Q' || cmd == 'q') ? 4 : 2;
            int got = 0;
            while (got < need) {{
                while (i < n && (d.charAt(i) <= ' ' || d.charAt(i) == ',')) i++;
                int start = i;
                if (i < n && (d.charAt(i) == '-' || d.charAt(i) == '+')) i++;
                boolean dot = false;
                while (i < n) {{
                    char c = d.charAt(i);
                    if (c >= '0' && c <= '9') {{ i++; }}
                    else if (c == '.' && !dot) {{ dot = true; i++; }}
                    else break;
                }}
                if (i == start) break;
                try {{ p[got++] = Float.parseFloat(d.substring(start, i)); }} catch (Exception e) {{ break; }}
            }}
            if (got < need) break;
            switch (cmd) {{
                case 'M': cx = p[0]; cy = p[1]; sx = cx; sy = cy; out.moveTo(cx * s, cy * s); cmd = 'L'; break;
                case 'm': cx += p[0]; cy += p[1]; sx = cx; sy = cy; out.moveTo(cx * s, cy * s); cmd = 'l'; break;
                case 'L': cx = p[0]; cy = p[1]; out.lineTo(cx * s, cy * s); break;
                case 'l': cx += p[0]; cy += p[1]; out.lineTo(cx * s, cy * s); break;
                case 'H': cx = p[0]; out.lineTo(cx * s, cy * s); break;
                case 'h': cx += p[0]; out.lineTo(cx * s, cy * s); break;
                case 'V': cy = p[0]; out.lineTo(cx * s, cy * s); break;
                case 'v': cy += p[0]; out.lineTo(cx * s, cy * s); break;
                case 'C': out.cubicTo(p[0] * s, p[1] * s, p[2] * s, p[3] * s, p[4] * s, p[5] * s); cx = p[4]; cy = p[5]; break;
                case 'c': out.cubicTo((cx + p[0]) * s, (cy + p[1]) * s, (cx + p[2]) * s, (cy + p[3]) * s, (cx + p[4]) * s, (cy + p[5]) * s); cx += p[4]; cy += p[5]; break;
                case 'Q': out.quadTo(p[0] * s, p[1] * s, p[2] * s, p[3] * s); cx = p[2]; cy = p[3]; break;
                case 'q': out.quadTo((cx + p[0]) * s, (cy + p[1]) * s, (cx + p[2]) * s, (cy + p[3]) * s); cx += p[2]; cy += p[3]; break;
                default: break;
            }}
        }}
    }}

    private static String readStream(InputStream is) throws Exception {{
        StringBuilder sb = new StringBuilder();
        try (BufferedReader br = new BufferedReader(new InputStreamReader(is, StandardCharsets.UTF_8))) {{
            String line;
            while ((line = br.readLine()) != null) sb.append(line).append('\n');
        }}
        return sb.toString();
    }}
}}
"##
    )
}
>>>>>>> 5f1bc0f21ce799cb0f8afc52593a55ca128324b2
