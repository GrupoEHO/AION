use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aion_ast::{NodeKind, Program, PropValue};
use aion_ext::{ExtRegistry, IosPackageSpec};
use aion_runtime_net::generate_proto3;
use aion_runtime_ui::{compute_layout, SignalStore, Viewport};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Default)]
struct IosPluginBundle {
    min_ios: String,
    spm_packages: Vec<IosPackageSpec>,
    frameworks: Vec<String>,
    source_files: Vec<PathBuf>,
    resource_files: Vec<PathBuf>,
    info_plist: BTreeMap<String, String>,
    service_classes: BTreeMap<String, String>,
    sqlite_aliases: Vec<String>,
}

fn collect_ios_ext_plugins(program: &Program, reg: &ExtRegistry) -> Result<IosPluginBundle, String> {
    let mut out = IosPluginBundle {
        min_ios: "16.0".to_string(),
        ..Default::default()
    };
    let mut seen_pkgs: BTreeSet<String> = BTreeSet::new();
    let mut seen_frameworks: BTreeSet<String> = BTreeSet::new();
    let mut seen_resources: BTreeSet<String> = BTreeSet::new();

    for node in &program.nodes {
        let NodeKind::Ext(ext) = &node.kind else {
            continue;
        };
        if ext.module_id == "aion/sqlite" {
            out.sqlite_aliases.push(ext.alias.clone());
        }
        let Some(entry) = reg.resolve_entry(&ext.module_id, &ext.version_req) else {
            continue;
        };
        let Some(ios) = &entry.manifest.ios else {
            continue;
        };
        if let Some(ref min_ver) = ios.min_ios {
            if min_ver.as_str() > out.min_ios.as_str() {
                out.min_ios = min_ver.clone();
            }
        }
        for pkg in &ios.spm_packages {
            if seen_pkgs.insert(format!("{}@{}", pkg.url, pkg.version)) {
                out.spm_packages.push(pkg.clone());
            }
        }
        for fw in &ios.frameworks {
            if seen_frameworks.insert(fw.clone()) {
                out.frameworks.push(fw.clone());
            }
        }
        for (plist_key, plist_val) in &ios.info_plist {
            out.info_plist
                .entry(plist_key.clone())
                .or_insert_with(|| plist_val.clone());
        }
        for (key, cls_name) in &ios.service_classes {
            if key == "default" {
                out.service_classes.insert(ext.alias.clone(), cls_name.clone());
            } else {
                out.service_classes
                    .insert(format!("{}.{key}", ext.alias), cls_name.clone());
            }
        }
        if let Some(root_dir) = entry.backend.plugin_root_dir() {
            for rel in &ios.sources {
                let full = root_dir.join(rel);
                if !full.is_file() {
                    return Err(format!(
                        "ios plugin `{}` is missing source file `{}`",
                        entry.manifest.id,
                        full.display()
                    ));
                }
                out.source_files.push(full);
            }
        }
        for res_rel in &ios.resources {
            if seen_resources.insert(res_rel.clone()) {
                let local_res = PathBuf::from(res_rel);
                if local_res.is_file() {
                    out.resource_files.push(local_res);
                } else if let Some(root_dir) = entry.backend.plugin_root_dir() {
                    let plugin_res = root_dir.join(res_rel);
                    if plugin_res.is_file() {
                        out.resource_files.push(plugin_res);
                    }
                }
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IosBuildOptions {
    pub bundle_id: String,
    pub app_name: String,
    pub version_name: String,
    pub build_number: u32,
    pub api_base_url: Option<String>,
    pub out_dir: PathBuf,
    pub debug: bool,
    pub simulator: bool,
    pub ipa: bool,
    pub no_codesign: bool,
    pub team_id: Option<String>,
    pub export_method: String,
    pub generate_only: bool,
    #[serde(default)]
    pub ext_dir: Option<PathBuf>,
}

impl Default for IosBuildOptions {
    fn default() -> Self {
        Self {
            bundle_id: "com.aion.app".to_string(),
            app_name: "AION App".to_string(),
            version_name: "0.1.0".to_string(),
            build_number: 1,
            api_base_url: None,
            out_dir: PathBuf::from("build/ios"),
            debug: false,
            simulator: false,
            ipa: false,
            no_codesign: false,
            team_id: None,
            export_method: "app-store-connect".to_string(),
            generate_only: false,
            ext_dir: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct IosBuildResult {
    pub ok: bool,
    pub bundle_id: String,
    pub app_name: String,
    pub version_name: String,
    pub build_number: u32,
    pub project_dir: String,
    pub xcodeproj_path: String,
    pub bundle_json_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xcarchive_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ipa_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact_size_bytes: Option<u64>,
    pub mode: String,
    pub signed: bool,
}

/// Generates a self-contained native SwiftUI Xcode project for `program` and compiles
/// either an iOS `.app` (Simulator or Device) or an `.xcarchive` + `.ipa` via `xcodebuild`.
pub fn build_ios_app(
    program: &Program,
    opts: &IosBuildOptions,
) -> Result<IosBuildResult, String> {
    validate_bundle_id(&opts.bundle_id)?;

    let project_dir = &opts.out_dir;
    let src_dir = project_dir.join("AionApp");
    let xcodeproj_dir = project_dir.join("AionApp.xcodeproj");
    let schemes_dir = xcodeproj_dir.join("xcshareddata/xcschemes");

    fs::create_dir_all(&src_dir)
        .map_err(|e| format!("failed to create {}: {e}", src_dir.display()))?;
    fs::create_dir_all(&schemes_dir)
        .map_err(|e| format!("failed to create {}: {e}", schemes_dir.display()))?;

    // 1. Precompute mobile (390x844) Taffy layout + Signals + AST + .proto bundle.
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
    let api_base_url = opts
        .api_base_url
        .clone()
        .unwrap_or_else(|| format!("http://127.0.0.1:{default_port}"));

    let reg = crate::build_registry_with_ext_dir(None, opts.ext_dir.as_deref()).unwrap_or_default();
    let plugin_bundle = collect_ios_ext_plugins(program, &reg)?;
    let icons = aion_ext::collect_program_icons(program, &reg);
    let native_program = crate::native_args::native_program_json(program);
    let project_meta = crate::web_build::ProjectMeta::load_from_dir(Path::new("."));
    let bundle_payload = json!({
        "apiBaseUrl": api_base_url,
        "program": native_program,
        "signals": initial_signals,
        "icons": icons,
        "extServices": plugin_bundle.service_classes,
        "sqliteAliases": plugin_bundle.sqlite_aliases,
        "clientEnv": project_meta.client_env,
        "layout": layout,
        "proto": proto,
    });
    let bundle_json_path = src_dir.join("aion_bundle.json");
    fs::write(
        &bundle_json_path,
        serde_json::to_string_pretty(&bundle_payload).unwrap(),
    )
    .map_err(|e| format!("write aion_bundle.json: {e}"))?;

    // 2. Write native SwiftUI runtime, plugin sources/resources, Info.plist, project.pbxproj, and shared scheme.
    let mut extra_swift_files = vec!["AionExtBridge.swift".to_string()];
    for src_path in &plugin_bundle.source_files {
        let fname = src_path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("invalid ios plugin source {}", src_path.display()))?
            .to_string();
        fs::copy(src_path, src_dir.join(&fname))
            .map_err(|e| format!("copy ios plugin source {}: {e}", src_path.display()))?;
        extra_swift_files.push(fname);
    }
    let mut extra_resource_files = Vec::new();
    for res_path in &plugin_bundle.resource_files {
        let fname = res_path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("invalid ios plugin resource {}", res_path.display()))?
            .to_string();
        fs::copy(res_path, src_dir.join(&fname))
            .map_err(|e| format!("copy ios plugin resource {}: {e}", res_path.display()))?;
        extra_resource_files.push(fname);
    }

    fs::write(src_dir.join("AionApp.swift"), generate_swiftui_app())
        .map_err(|e| format!("write AionApp.swift: {e}"))?;
    fs::write(
        src_dir.join("AionExtBridge.swift"),
        generate_ios_ext_bridge_swift(&plugin_bundle),
    )
    .map_err(|e| format!("write AionExtBridge.swift: {e}"))?;
    let appicon_dir = src_dir.join("Assets.xcassets/AppIcon.appiconset");
    fs::create_dir_all(&appicon_dir).map_err(|e| format!("mkdir AppIcon.appiconset: {e}"))?;
    fs::write(
        src_dir.join("Assets.xcassets/Contents.json"),
        "{\n  \"info\" : {\n    \"author\" : \"xcode\",\n    \"version\" : 1\n  }\n}\n",
    )
    .map_err(|e| format!("write Assets.xcassets/Contents.json: {e}"))?;
    fs::write(
        appicon_dir.join("Contents.json"),
        "{\n  \"images\" : [\n    {\n      \"filename\" : \"AppIcon-1024.png\",\n      \"idiom\" : \"universal\",\n      \"platform\" : \"ios\",\n      \"size\" : \"1024x1024\"\n    }\n  ],\n  \"info\" : {\n    \"author\" : \"xcode\",\n    \"version\" : 1\n  }\n}\n",
    )
    .map_err(|e| format!("write AppIcon.appiconset/Contents.json: {e}"))?;
    let custom_icon = [
        Path::new("assets/icons/AppIcon-1024.png"),
        Path::new("assets/icons/icon-1024.png"),
        Path::new("assets/icons/ios/AppIcon-1024.png"),
    ]
    .into_iter()
    .find(|p| p.is_file());
    if let Some(icon_src) = custom_icon {
        fs::copy(icon_src, appicon_dir.join("AppIcon-1024.png"))
            .map_err(|e| format!("copy AppIcon-1024.png from {}: {e}", icon_src.display()))?;
    } else {
        fs::write(
            appicon_dir.join("AppIcon-1024.png"),
            include_bytes!("../../../assets/icons/ios/AppIcon-1024.png").as_slice(),
        )
        .map_err(|e| format!("write AppIcon-1024.png: {e}"))?;
    }

    fs::write(src_dir.join("Info.plist"), generate_info_plist(opts, &plugin_bundle))
        .map_err(|e| format!("write Info.plist: {e}"))?;
    fs::write(
        xcodeproj_dir.join("project.pbxproj"),
        generate_pbxproj(opts, &plugin_bundle, &extra_swift_files, &extra_resource_files),
    )
    .map_err(|e| format!("write project.pbxproj: {e}"))?;
    fs::write(
        schemes_dir.join("AionApp.xcscheme"),
        generate_xcscheme(),
    )
    .map_err(|e| format!("write AionApp.xcscheme: {e}"))?;

    let signed = opts.team_id.is_some() && !opts.no_codesign && !opts.simulator;
    let config = if opts.debug { "Debug" } else { "Release" };

    if opts.generate_only {
        return Ok(IosBuildResult {
            ok: true,
            bundle_id: opts.bundle_id.clone(),
            app_name: opts.app_name.clone(),
            version_name: opts.version_name.clone(),
            build_number: opts.build_number,
            project_dir: project_dir.display().to_string(),
            xcodeproj_path: xcodeproj_dir.display().to_string(),
            bundle_json_path: bundle_json_path.display().to_string(),
            app_path: None,
            xcarchive_path: None,
            ipa_path: None,
            artifact_size_bytes: None,
            mode: "generate-only".to_string(),
            signed,
        });
    }

    // 3. Verify xcodebuild is available (macOS + Xcode).
    let xcodebuild_bin = detect_xcodebuild().ok_or_else(|| {
        "xcodebuild not found. iOS builds require macOS with Xcode installed (`xcode-select --install` / Xcode.app)."
            .to_string()
    })?;

    let abs_project_dir = fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.clone());
    let abs_xcodeproj = abs_project_dir.join("AionApp.xcodeproj");
    let derived_data = abs_project_dir.join("DerivedData");

    if opts.ipa {
        let archive_path = abs_project_dir.join("build/AionApp.xcarchive");
        if let Some(parent) = archive_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create archive dir: {e}"))?;
        }
        if archive_path.exists() {
            let _ = fs::remove_dir_all(&archive_path);
        }

        let mut cmd = Command::new(&xcodebuild_bin);
        cmd.arg("-project")
            .arg(&abs_xcodeproj)
            .arg("-scheme")
            .arg("AionApp")
            .arg("-configuration")
            .arg(config)
            .arg("-sdk")
            .arg("iphoneos")
            .arg("-destination")
            .arg("generic/platform=iOS")
            .arg("-derivedDataPath")
            .arg(&derived_data)
            .arg("-archivePath")
            .arg(&archive_path)
            .arg("archive");

        if !signed {
            cmd.arg("CODE_SIGNING_ALLOWED=NO")
                .arg("CODE_SIGNING_REQUIRED=NO")
                .arg("CODE_SIGN_IDENTITY=");
        } else if let Some(ref team) = opts.team_id {
            cmd.arg(format!("DEVELOPMENT_TEAM={team}"))
                .arg("-allowProvisioningUpdates");
        }

        let output = cmd
            .output()
            .map_err(|e| format!("failed to run xcodebuild archive: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            return Err(format!(
                "xcodebuild archive failed (exit {:?}):\n{stdout}\n{stderr}",
                output.status.code()
            ));
        }

        let ipa_dir = abs_project_dir.join("build/ipa");
        fs::create_dir_all(&ipa_dir).map_err(|e| format!("create ipa dir: {e}"))?;

        let ipa_path = if signed {
            let export_plist = abs_project_dir.join("build/ExportOptions.plist");
            fs::write(&export_plist, generate_export_options_plist(opts))
                .map_err(|e| format!("write ExportOptions.plist: {e}"))?;
            let exp_out = Command::new(&xcodebuild_bin)
                .arg("-exportArchive")
                .arg("-archivePath")
                .arg(&archive_path)
                .arg("-exportOptionsPlist")
                .arg(&export_plist)
                .arg("-exportPath")
                .arg(&ipa_dir)
                .arg("-allowProvisioningUpdates")
                .output()
                .map_err(|e| format!("failed to run xcodebuild -exportArchive: {e}"))?;
            if !exp_out.status.success() {
                let stderr = String::from_utf8_lossy(&exp_out.stderr);
                let stdout = String::from_utf8_lossy(&exp_out.stdout);
                return Err(format!(
                    "xcodebuild -exportArchive failed (exit {:?}):\n{stdout}\n{stderr}",
                    exp_out.status.code()
                ));
            }
            ipa_dir.join("AionApp.ipa")
        } else {
            // Package unsigned Payload/AionApp.app -> AionApp.ipa
            let archived_app = archive_path.join("Products/Applications/AionApp.app");
            if !archived_app.is_dir() {
                return Err(format!(
                    "xcarchive succeeded but AionApp.app not found at {}",
                    archived_app.display()
                ));
            }
            let stage_dir = abs_project_dir.join("build/ipa_stage");
            let payload_dir = stage_dir.join("Payload");
            if stage_dir.exists() {
                let _ = fs::remove_dir_all(&stage_dir);
            }
            fs::create_dir_all(&payload_dir)
                .map_err(|e| format!("create Payload dir: {e}"))?;
            let dst_app = payload_dir.join("AionApp.app");
            copy_dir_recursive(&archived_app, &dst_app)?;

            let out_ipa = ipa_dir.join("AionApp.ipa");
            if out_ipa.exists() {
                let _ = fs::remove_file(&out_ipa);
            }
            let zip_out = Command::new("/usr/bin/zip")
                .current_dir(&stage_dir)
                .arg("-r")
                .arg("-y")
                .arg("-q")
                .arg(&out_ipa)
                .arg("Payload")
                .output()
                .map_err(|e| format!("failed to run /usr/bin/zip: {e}"))?;
            if !zip_out.status.success() {
                let stderr = String::from_utf8_lossy(&zip_out.stderr);
                return Err(format!("zip failed packaging .ipa: {stderr}"));
            }
            out_ipa
        };

        let size_bytes = fs::metadata(&ipa_path).map(|m| m.len()).ok();
        let mode = format!(
            "ipa-{}-{}",
            config.to_ascii_lowercase(),
            if signed { "signed" } else { "unsigned" }
        );

        return Ok(IosBuildResult {
            ok: true,
            bundle_id: opts.bundle_id.clone(),
            app_name: opts.app_name.clone(),
            version_name: opts.version_name.clone(),
            build_number: opts.build_number,
            project_dir: project_dir.display().to_string(),
            xcodeproj_path: xcodeproj_dir.display().to_string(),
            bundle_json_path: bundle_json_path.display().to_string(),
            app_path: Some(
                archive_path
                    .join("Products/Applications/AionApp.app")
                    .display()
                    .to_string(),
            ),
            xcarchive_path: Some(archive_path.display().to_string()),
            ipa_path: Some(ipa_path.display().to_string()),
            artifact_size_bytes: size_bytes,
            mode,
            signed,
        });
    }

    // Standard `aion build ios`: compile .app for Simulator or Device.
    let (sdk, destination, products_sub) = if opts.simulator {
        (
            "iphonesimulator",
            "generic/platform=iOS Simulator",
            format!("{config}-iphonesimulator"),
        )
    } else {
        (
            "iphoneos",
            "generic/platform=iOS",
            format!("{config}-iphoneos"),
        )
    };

    let mut cmd = Command::new(&xcodebuild_bin);
    cmd.arg("-project")
        .arg(&abs_xcodeproj)
        .arg("-scheme")
        .arg("AionApp")
        .arg("-configuration")
        .arg(config)
        .arg("-sdk")
        .arg(sdk)
        .arg("-destination")
        .arg(destination)
        .arg("-derivedDataPath")
        .arg(&derived_data)
        .arg("build");

    if !signed {
        cmd.arg("CODE_SIGNING_ALLOWED=NO")
            .arg("CODE_SIGNING_REQUIRED=NO")
            .arg("CODE_SIGN_IDENTITY=");
    } else if let Some(ref team) = opts.team_id {
        cmd.arg(format!("DEVELOPMENT_TEAM={team}"))
            .arg("-allowProvisioningUpdates");
    }

    let output = cmd
        .output()
        .map_err(|e| format!("failed to run xcodebuild build: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!(
            "xcodebuild build failed (exit {:?}):\n{stdout}\n{stderr}",
            output.status.code()
        ));
    }

    let app_path = derived_data
        .join("Build/Products")
        .join(&products_sub)
        .join("AionApp.app");
    if !app_path.is_dir() {
        return Err(format!(
            "xcodebuild succeeded but AionApp.app not found at {}",
            app_path.display()
        ));
    }

    let binary_size = fs::metadata(app_path.join("AionApp"))
        .map(|m| m.len())
        .ok();
    let mode = format!(
        "ios-{}-{}",
        if opts.simulator { "simulator" } else { "device" },
        config.to_ascii_lowercase()
    );

    Ok(IosBuildResult {
        ok: true,
        bundle_id: opts.bundle_id.clone(),
        app_name: opts.app_name.clone(),
        version_name: opts.version_name.clone(),
        build_number: opts.build_number,
        project_dir: project_dir.display().to_string(),
        xcodeproj_path: xcodeproj_dir.display().to_string(),
        bundle_json_path: bundle_json_path.display().to_string(),
        app_path: Some(app_path.display().to_string()),
        xcarchive_path: None,
        ipa_path: None,
        artifact_size_bytes: binary_size,
        mode,
        signed,
    })
}

fn validate_bundle_id(bundle_id: &str) -> Result<(), String> {
    let parts: Vec<&str> = bundle_id.split('.').collect();
    if parts.len() < 2
        || parts.iter().any(|p| {
            p.is_empty()
                || !p.chars().next().unwrap().is_ascii_alphabetic()
                || !p
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
    {
        return Err(format!(
            "invalid iOS bundle identifier `{bundle_id}` (expected e.g. `com.aion.myapp`)"
        ));
    }
    Ok(())
}

fn extract_port(program: &Program) -> Option<u16> {
    for node in &program.nodes {
        if let NodeKind::Srv(srv) = &node.kind {
            for prop in &srv.props {
                if prop.key == "port" {
                    if let PropValue::Int(p) = prop.value {
                        return Some(p as u16);
                    }
                }
            }
        }
    }
    None
}

fn detect_xcodebuild() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from("/usr/bin/xcodebuild"),
        PathBuf::from("/Applications/Xcode.app/Contents/Developer/usr/bin/xcodebuild"),
    ];
    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
    }
    None
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("mkdir {}: {e}", dst.display()))?;
    for entry in fs::read_dir(src).map_err(|e| format!("read_dir {}: {e}", src.display()))? {
        let entry = entry.map_err(|e| format!("entry: {e}"))?;
        let ty = entry.file_type().map_err(|e| format!("file_type: {e}"))?;
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path)?;
        } else {
            fs::copy(entry.path(), &dst_path)
                .map_err(|e| format!("copy {} -> {}: {e}", entry.path().display(), dst_path.display()))?;
        }
    }
    Ok(())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn generate_info_plist(opts: &IosBuildOptions, plugins: &IosPluginBundle) -> String {
    let display_name = xml_escape(&opts.app_name);
    let version = xml_escape(&opts.version_name);
    let build = opts.build_number;
    let mut extra_entries = String::new();
    for (k, v) in &plugins.info_plist {
        extra_entries.push_str(&format!(
            "\t<key>{}</key>\n\t<string>{}</string>\n",
            xml_escape(k),
            xml_escape(v)
        ));
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleDisplayName</key>
	<string>{display_name}</string>
	<key>CFBundleExecutable</key>
	<string>$(EXECUTABLE_NAME)</string>
	<key>CFBundleIdentifier</key>
	<string>$(PRODUCT_BUNDLE_IDENTIFIER)</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>{display_name}</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>{version}</string>
	<key>CFBundleVersion</key>
	<string>{build}</string>
	<key>LSRequiresIPhoneOS</key>
	<true/>
{extra_entries}	<key>NSAppTransportSecurity</key>
	<dict>
		<key>NSAllowsArbitraryLoads</key>
		<true/>
	</dict>
	<key>UIApplicationSceneManifest</key>
	<dict>
		<key>UIApplicationSupportsMultipleScenes</key>
		<false/>
	</dict>
	<key>UILaunchScreen</key>
	<dict/>
	<key>CFBundleIconName</key>
	<string>AppIcon</string>
	<key>UISupportedInterfaceOrientations</key>
	<array>
		<string>UIInterfaceOrientationPortrait</string>
		<string>UIInterfaceOrientationPortraitUpsideDown</string>
		<string>UIInterfaceOrientationLandscapeLeft</string>
		<string>UIInterfaceOrientationLandscapeRight</string>
	</array>
	<key>UISupportedInterfaceOrientations~ipad</key>
	<array>
		<string>UIInterfaceOrientationPortrait</string>
		<string>UIInterfaceOrientationPortraitUpsideDown</string>
		<string>UIInterfaceOrientationLandscapeLeft</string>
		<string>UIInterfaceOrientationLandscapeRight</string>
	</array>
</dict>
</plist>
"#
    )
}

fn generate_export_options_plist(opts: &IosBuildOptions) -> String {
    let method = xml_escape(&opts.export_method);
    let team = opts.team_id.as_deref().unwrap_or("");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>method</key>
	<string>{method}</string>
	<key>signingStyle</key>
	<string>automatic</string>
	<key>teamID</key>
	<string>{team}</string>
	<key>stripSwiftSymbols</key>
	<true/>
	<key>compileBitcode</key>
	<false/>
</dict>
</plist>
"#
    )
}

fn generate_xcscheme() -> String {
    r#"<?xml version="1.0" encoding="UTF-8"?>
<Scheme
   LastUpgradeVersion = "1600"
   version = "1.7">
   <BuildAction
      parallelizeBuildables = "YES"
      buildImplicitDependencies = "YES">
      <BuildActionEntries>
         <BuildActionEntry
            buildForTesting = "YES"
            buildForRunning = "YES"
            buildForProfiling = "YES"
            buildForArchiving = "YES"
            buildForAnalyzing = "YES">
            <BuildableReference
               BuildableIdentifier = "primary"
               BlueprintIdentifier = "A10000000000000000000050"
               BuildableName = "AionApp.app"
               BlueprintName = "AionApp"
               ReferencedContainer = "container:AionApp.xcodeproj">
            </BuildableReference>
         </BuildActionEntry>
      </BuildActionEntries>
   </BuildAction>
   <LaunchAction
      buildConfiguration = "Debug"
      selectedDebuggerIdentifier = "Xcode.DebuggerFoundation.Debugger.LLDB"
      selectedLauncherIdentifier = "Xcode.DebuggerFoundation.Launcher.LLDB"
      launchStyle = "0"
      useCustomWorkingDirectory = "NO"
      ignoresPersistentStateOnLaunch = "NO"
      debugDocumentVersioning = "YES"
      allowLocationSimulation = "YES">
      <BuildableProductRunnable
         runnableDebuggingMode = "0">
         <BuildableReference
            BuildableIdentifier = "primary"
            BlueprintIdentifier = "A10000000000000000000050"
            BuildableName = "AionApp.app"
            BlueprintName = "AionApp"
            ReferencedContainer = "container:AionApp.xcodeproj">
         </BuildableReference>
      </BuildableProductRunnable>
   </LaunchAction>
   <ArchiveAction
      buildConfiguration = "Release"
      revealArchiveInOrganizer = "YES">
   </ArchiveAction>
</Scheme>
"#
    .to_string()
}

fn generate_ios_ext_bridge_swift(plugins: &IosPluginBundle) -> String {
    let mut reg_lines = String::new();
    let mut seen_classes = BTreeSet::new();
    for cls_name in plugins.service_classes.values() {
        if seen_classes.insert(cls_name.clone()) {
            reg_lines.push_str(&format!(
                "    AionExtRegistry.shared.register(\"{cls_name}\", {cls_name}.self)\n"
            ));
        }
    }
    format!(
        r#"import Foundation

func registerAionExtServices() {{
{reg_lines}}}
"#
    )
}

fn generate_pbxproj(
    opts: &IosBuildOptions,
    plugins: &IosPluginBundle,
    extra_swift_files: &[String],
    extra_resource_files: &[String],
) -> String {
    let team_setting = opts
        .team_id
        .as_deref()
        .map(|t| format!("\t\t\t\tDEVELOPMENT_TEAM = \"{t}\";\n"))
        .unwrap_or_default();
    let deployment_target = if plugins.min_ios.is_empty() {
        "16.0"
    } else {
        plugins.min_ios.as_str()
    };

    let mut build_files = String::new();
    let mut file_refs = String::new();
    let mut group_children = String::new();
    let mut sources_phase = String::new();
    let mut resources_phase = String::new();

    for (idx, fname) in extra_swift_files.iter().enumerate() {
        let bf_id = format!("B1000000000000000000{:04}", idx + 1);
        let fr_id = format!("B2000000000000000000{:04}", idx + 1);
        build_files.push_str(&format!(
            "\t\t{bf_id} /* {fname} in Sources */ = {{isa = PBXBuildFile; fileRef = {fr_id} /* {fname} */; }};\n"
        ));
        file_refs.push_str(&format!(
            "\t\t{fr_id} /* {fname} */ = {{isa = PBXFileReference; lastKnownFileType = sourcecode.swift; path = {fname}; sourceTree = \"<group>\"; }};\n"
        ));
        group_children.push_str(&format!("\t\t\t\t{fr_id} /* {fname} */,\n"));
        sources_phase.push_str(&format!("\t\t\t\t{bf_id} /* {fname} in Sources */,\n"));
    }

    for (idx, rname) in extra_resource_files.iter().enumerate() {
        let bf_id = format!("C1000000000000000000{:04}", idx + 1);
        let fr_id = format!("C2000000000000000000{:04}", idx + 1);
        let file_type = if rname.ends_with(".plist") {
            "text.plist.xml"
        } else {
            "file"
        };
        build_files.push_str(&format!(
            "\t\t{bf_id} /* {rname} in Resources */ = {{isa = PBXBuildFile; fileRef = {fr_id} /* {rname} */; }};\n"
        ));
        file_refs.push_str(&format!(
            "\t\t{fr_id} /* {rname} */ = {{isa = PBXFileReference; lastKnownFileType = {file_type}; path = {rname}; sourceTree = \"<group>\"; }};\n"
        ));
        group_children.push_str(&format!("\t\t\t\t{fr_id} /* {rname} */,\n"));
        resources_phase.push_str(&format!("\t\t\t\t{bf_id} /* {rname} in Resources */,\n"));
    }

    let mut spm_pkg_refs = String::new();
    let mut spm_pkg_ref_ids = String::new();
    let mut spm_prod_deps = String::new();
    let mut spm_prod_dep_ids = String::new();
    let mut spm_fw_build_files = String::new();
    let mut spm_fw_phase = String::new();

    for (pidx, pkg) in plugins.spm_packages.iter().enumerate() {
        let pkg_id = format!("D1000000000000000000{:04}", pidx + 1);
        spm_pkg_ref_ids.push_str(&format!("\t\t\t\t{pkg_id} /* XCRemoteSwiftPackageReference */,\n"));
        spm_pkg_refs.push_str(&format!(
            "\t\t{pkg_id} /* XCRemoteSwiftPackageReference */ = {{\n\t\t\tisa = XCRemoteSwiftPackageReference;\n\t\t\trepositoryURL = \"{}\";\n\t\t\trequirement = {{\n\t\t\t\tkind = upToNextMajorVersion;\n\t\t\t\tminimumVersion = {};\n\t\t\t}};\n\t\t}};\n",
            pkg.url, pkg.version
        ));
        for (prod_idx, prod) in pkg.products.iter().enumerate() {
            let dep_id = format!("D200000000000000{:04}{:04}", pidx + 1, prod_idx + 1);
            let fw_id = format!("D300000000000000{:04}{:04}", pidx + 1, prod_idx + 1);
            spm_prod_dep_ids.push_str(&format!("\t\t\t\t{dep_id} /* {prod} */,\n"));
            spm_prod_deps.push_str(&format!(
                "\t\t{dep_id} /* {prod} */ = {{\n\t\t\tisa = XCSwiftPackageProductDependency;\n\t\t\tpackage = {pkg_id} /* XCRemoteSwiftPackageReference */;\n\t\t\tproductName = {prod};\n\t\t}};\n"
            ));
            spm_fw_build_files.push_str(&format!(
                "\t\t{fw_id} /* {prod} in Frameworks */ = {{isa = PBXBuildFile; productRef = {dep_id} /* {prod} */; }};\n"
            ));
            spm_fw_phase.push_str(&format!("\t\t\t\t{fw_id} /* {prod} in Frameworks */,\n"));
        }
    }

    let pkg_refs_block = if spm_pkg_ref_ids.is_empty() {
        String::new()
    } else {
        format!("\t\t\tpackageReferences = (\n{spm_pkg_ref_ids}\t\t\t);\n")
    };
    let pkg_deps_block = if spm_prod_dep_ids.is_empty() {
        String::new()
    } else {
        format!("\t\t\tpackageProductDependencies = (\n{spm_prod_dep_ids}\t\t\t);\n")
    };

    format!(
        r#"// !$*UTF8*$!
{{
	archiveVersion = 1;
	classes = {{
	}};
	objectVersion = 56;
	objects = {{

/* Begin PBXBuildFile section */
		A10000000000000000000001 /* AionApp.swift in Sources */ = {{isa = PBXBuildFile; fileRef = A10000000000000000000011 /* AionApp.swift */; }};
		A10000000000000000000002 /* aion_bundle.json in Resources */ = {{isa = PBXBuildFile; fileRef = A10000000000000000000012 /* aion_bundle.json */; }};
		A10000000000000000000003 /* Assets.xcassets in Resources */ = {{isa = PBXBuildFile; fileRef = A10000000000000000000014 /* Assets.xcassets */; }};
{build_files}{spm_fw_build_files}/* End PBXBuildFile section */

/* Begin PBXFileReference section */
		A10000000000000000000010 /* AionApp.app */ = {{isa = PBXFileReference; explicitFileType = wrapper.application; includeInIndex = 0; path = AionApp.app; sourceTree = BUILT_PRODUCTS_DIR; }};
		A10000000000000000000011 /* AionApp.swift */ = {{isa = PBXFileReference; lastKnownFileType = sourcecode.swift; path = AionApp.swift; sourceTree = "<group>"; }};
		A10000000000000000000012 /* aion_bundle.json */ = {{isa = PBXFileReference; lastKnownFileType = text.json; path = aion_bundle.json; sourceTree = "<group>"; }};
		A10000000000000000000013 /* Info.plist */ = {{isa = PBXFileReference; lastKnownFileType = text.plist.xml; path = Info.plist; sourceTree = "<group>"; }};
		A10000000000000000000014 /* Assets.xcassets */ = {{isa = PBXFileReference; lastKnownFileType = folder.assetcatalog; path = Assets.xcassets; sourceTree = "<group>"; }};
{file_refs}/* End PBXFileReference section */

/* Begin PBXFrameworksBuildPhase section */
		A10000000000000000000020 /* Frameworks */ = {{
			isa = PBXFrameworksBuildPhase;
			buildActionMask = 2147483647;
			files = (
{spm_fw_phase}			);
			runOnlyForDeploymentPostprocessing = 0;
		}};
/* End PBXFrameworksBuildPhase section */

/* Begin PBXGroup section */
		A10000000000000000000030 = {{
			isa = PBXGroup;
			children = (
				A10000000000000000000031 /* AionApp */,
				A10000000000000000000032 /* Products */,
			);
			sourceTree = "<group>";
		}};
		A10000000000000000000031 /* AionApp */ = {{
			isa = PBXGroup;
			children = (
				A10000000000000000000011 /* AionApp.swift */,
				A10000000000000000000012 /* aion_bundle.json */,
				A10000000000000000000013 /* Info.plist */,
				A10000000000000000000014 /* Assets.xcassets */,
{group_children}			);
			path = AionApp;
			sourceTree = "<group>";
		}};
		A10000000000000000000032 /* Products */ = {{
			isa = PBXGroup;
			children = (
				A10000000000000000000010 /* AionApp.app */,
			);
			name = Products;
			sourceTree = "<group>";
		}};
/* End PBXGroup section */

/* Begin PBXNativeTarget section */
		A10000000000000000000050 /* AionApp */ = {{
			isa = PBXNativeTarget;
			buildConfigurationList = A10000000000000000000060 /* Build configuration list for PBXNativeTarget "AionApp" */;
			buildPhases = (
				A10000000000000000000040 /* Sources */,
				A10000000000000000000020 /* Frameworks */,
				A10000000000000000000041 /* Resources */,
			);
			buildRules = (
			);
			dependencies = (
			);
			name = AionApp;
{pkg_deps_block}			productName = AionApp;
			productReference = A10000000000000000000010 /* AionApp.app */;
			productType = "com.apple.product-type.application";
		}};
/* End PBXNativeTarget section */

/* Begin PBXProject section */
		A10000000000000000000090 /* Project object */ = {{
			isa = PBXProject;
			attributes = {{
				BuildIndependentTargetsInParallel = 1;
				LastSwiftUpdateCheck = 1600;
				LastUpgradeCheck = 1600;
			}};
			buildConfigurationList = A10000000000000000000070 /* Build configuration list for PBXProject "AionApp" */;
			compatibilityVersion = "Xcode 14.0";
			developmentRegion = en;
			hasScannedForEncodings = 0;
			knownRegions = (
				en,
				Base,
			);
			mainGroup = A10000000000000000000030;
{pkg_refs_block}			productRefGroup = A10000000000000000000032 /* Products */;
			projectDirPath = "";
			projectRoot = "";
			targets = (
				A10000000000000000000050 /* AionApp */,
			);
		}};
/* End PBXProject section */

/* Begin PBXResourcesBuildPhase section */
		A10000000000000000000041 /* Resources */ = {{
			isa = PBXResourcesBuildPhase;
			buildActionMask = 2147483647;
			files = (
				A10000000000000000000002 /* aion_bundle.json in Resources */,
				A10000000000000000000003 /* Assets.xcassets in Resources */,
{resources_phase}			);
			runOnlyForDeploymentPostprocessing = 0;
		}};
/* End PBXResourcesBuildPhase section */

/* Begin PBXSourcesBuildPhase section */
		A10000000000000000000040 /* Sources */ = {{
			isa = PBXSourcesBuildPhase;
			buildActionMask = 2147483647;
			files = (
				A10000000000000000000001 /* AionApp.swift in Sources */,
{sources_phase}			);
			runOnlyForDeploymentPostprocessing = 0;
		}};
/* End PBXSourcesBuildPhase section */

/* Begin XCBuildConfiguration section */
		A10000000000000000000061 /* Debug */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
				ASSETCATALOG_COMPILER_APPICON_NAME = AppIcon;
				CODE_SIGN_STYLE = Automatic;
				CURRENT_PROJECT_VERSION = "{build_number}";
{team_setting}				GENERATE_INFOPLIST_FILE = NO;
				INFOPLIST_FILE = AionApp/Info.plist;
				IPHONEOS_DEPLOYMENT_TARGET = {deployment_target};
				LD_RUNPATH_SEARCH_PATHS = (
					"$(inherited)",
					"@executable_path/Frameworks",
				);
				MARKETING_VERSION = "{version_name}";
				PRODUCT_BUNDLE_IDENTIFIER = "{bundle_id}";
				PRODUCT_NAME = AionApp;
				SDKROOT = iphoneos;
				SWIFT_OPTIMIZATION_LEVEL = "-Onone";
				SWIFT_VERSION = 5.0;
				TARGETED_DEVICE_FAMILY = "1";
			}};
			name = Debug;
		}};
		A10000000000000000000062 /* Release */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
				ASSETCATALOG_COMPILER_APPICON_NAME = AppIcon;
				CODE_SIGN_STYLE = Automatic;
				CURRENT_PROJECT_VERSION = "{build_number}";
{team_setting}				GENERATE_INFOPLIST_FILE = NO;
				INFOPLIST_FILE = AionApp/Info.plist;
				IPHONEOS_DEPLOYMENT_TARGET = {deployment_target};
				LD_RUNPATH_SEARCH_PATHS = (
					"$(inherited)",
					"@executable_path/Frameworks",
				);
				MARKETING_VERSION = "{version_name}";
				PRODUCT_BUNDLE_IDENTIFIER = "{bundle_id}";
				PRODUCT_NAME = AionApp;
				SDKROOT = iphoneos;
				SWIFT_OPTIMIZATION_LEVEL = "-O";
				SWIFT_VERSION = 5.0;
				TARGETED_DEVICE_FAMILY = "1";
			}};
			name = Release;
		}};
		A10000000000000000000071 /* Debug */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
				ALWAYS_SEARCH_USER_PATHS = NO;
				ENABLE_STRICT_OBJC_MSGSEND = YES;
				IPHONEOS_DEPLOYMENT_TARGET = {deployment_target};
				SDKROOT = iphoneos;
				SWIFT_VERSION = 5.0;
			}};
			name = Debug;
		}};
		A10000000000000000000072 /* Release */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
				ALWAYS_SEARCH_USER_PATHS = NO;
				ENABLE_STRICT_OBJC_MSGSEND = YES;
				IPHONEOS_DEPLOYMENT_TARGET = {deployment_target};
				SDKROOT = iphoneos;
				SWIFT_VERSION = 5.0;
				VALIDATE_PRODUCT = YES;
			}};
			name = Release;
		}};
/* End XCBuildConfiguration section */

/* Begin XCConfigurationList section */
		A10000000000000000000060 /* Build configuration list for PBXNativeTarget "AionApp" */ = {{
			isa = XCConfigurationList;
			buildConfigurations = (
				A10000000000000000000061 /* Debug */,
				A10000000000000000000062 /* Release */,
			);
			defaultConfigurationIsVisible = 0;
			defaultConfigurationName = Release;
		}};
		A10000000000000000000070 /* Build configuration list for PBXProject "AionApp" */ = {{
			isa = XCConfigurationList;
			buildConfigurations = (
				A10000000000000000000071 /* Debug */,
				A10000000000000000000072 /* Release */,
			);
			defaultConfigurationIsVisible = 0;
			defaultConfigurationName = Release;
		}};
/* End XCConfigurationList section */

/* Begin XCRemoteSwiftPackageReference section */
{spm_pkg_refs}/* End XCRemoteSwiftPackageReference section */

/* Begin XCSwiftPackageProductDependency section */
{spm_prod_deps}/* End XCSwiftPackageProductDependency section */
	}};
	rootObject = A10000000000000000000090 /* Project object */;
}}
"#,
        bundle_id = opts.bundle_id,
        version_name = opts.version_name,
        build_number = opts.build_number,
        team_setting = team_setting,
    )
}

fn generate_swiftui_app() -> &'static str {
    r##"// DO NOT EDIT THIS FILE — AUTO-GENERATED BY AION.
// Changes here will be overwritten on the next `aion build ios`.
// Fix your `.aion` source instead (or the AION generator in `crates/aion-cli/src/ios.rs` if it is a runtime bug).
import SwiftUI
import Foundation
import UIKit
import AudioToolbox
import UserNotifications
import SQLite3
#if canImport(UniformTypeIdentifiers)
import UniformTypeIdentifiers
#endif

#if canImport(UIKit)
final class AionDocumentPickerDelegate: NSObject, UIDocumentPickerDelegate {
    private let onComplete: ([URL]) -> Void
    init(onComplete: @escaping ([URL]) -> Void) {
        self.onComplete = onComplete
    }
    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        onComplete(urls)
    }
    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
        onComplete([])
    }
}
#endif

final class AionNotificationDelegate: NSObject, UNUserNotificationCenterDelegate {
    static let shared = AionNotificationDelegate()
    func userNotificationCenter(_ center: UNUserNotificationCenter,
                                willPresent notification: UNNotification,
                                withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
        completionHandler([.banner, .sound, .list])
    }
}

/// Native iOS SwiftUI runtime generated by AION.
/// Renders flat #N nodes using precomputed Taffy coordinates, manages #S reactive signals,
/// supports ROUTER + @tap->NAV(#N...) multi-screen switching, and dispatches @tap->CALL(#API...).
@main
struct AionApplication: App {
    @StateObject private var store = AionStore()

    init() {
        registerAionExtServices()
    }

    var body: some Scene {
        WindowGroup {
            AionStageView(store: store)
        }
    }
}

struct AionBox {
    let x: CGFloat
    let y: CGFloat
    let width: CGFloat
    let height: CGFloat
    let parent: String?
}

protocol AionExtService {
    static func invoke(
        method: String,
        args: [Any],
        clientEnv: [String: String],
        completion: @escaping (Result<Any, Error>) -> Void
    )
}

final class AionExtRegistry {
    static let shared = AionExtRegistry()
    private var services: [String: AionExtService.Type] = [:]

    func register(_ className: String, _ service: AionExtService.Type) {
        services[className] = service
    }

    func invoke(
        className: String,
        method: String,
        args: [Any],
        clientEnv: [String: String],
        completion: @escaping (Result<Any, Error>) -> Void
    ) {
        guard let svc = services[className] else {
            completion(.failure(NSError(
                domain: "AionExt",
                code: 404,
                userInfo: [NSLocalizedDescriptionKey: "Client #EXT service `\(className)` not registered"]
            )))
            return
        }
        svc.invoke(method: method, args: args, clientEnv: clientEnv, completion: completion)
    }
}

final class AionStore: ObservableObject {
    @Published var signals: [String: Any] = [:]
    @Published var activeScreens: [String: String] = [:]
    var navHistory: [String] = []
    @Published var toastMessage: String? = nil
    @Published var loadError: String? = nil
    var toastHistory: [String] = []
    var beepCount: Int = 0
    var notificationCount: Int = 0
    var persistenceEnabled: Bool = true

    var signalTypes: [String: String] = [:]
    var computedNodes: [(id: String, expr: [String: Any])] = []
    var icons: [String: String] = [:]
    var persistedSignals: Set<String> = []
    var apiBaseUrl: String = "http://127.0.0.1:8080"
    var viewportWidth: CGFloat = 390
    var viewportHeight: CGFloat = 844
    var paintOrder: [String] = []
    var boxes: [String: AionBox] = [:]
    var nodeMap: [String: [String: Any]] = [:]
    var parentMap: [String: String] = [:]
    var sqliteDbs: [String: OpaquePointer] = [:]
    var extServiceClasses: [String: String] = [:]
    var sqliteAliases: Set<String> = []
    var hasSqliteAliasesList: Bool = false
    var clientEnv: [String: String] = [:]
    var rootBgHex: String = "#F8FAFC"
    #if canImport(UIKit)
    private var activeDocPickerDelegate: AionDocumentPickerDelegate? = nil
    #endif

    private static let interpRegex = try! NSRegularExpression(
        pattern: "\\{(#(?:S|C)[A-Za-z0-9_]*)(?:\\.([A-Za-z0-9_.]+))?\\}"
    )

    init() {
        loadBundle()
    }

    init(bundleData: Data) {
        loadBundleData(bundleData, usePersistence: false, startTimers: false)
    }

    private func loadBundle() {
        guard let url = Bundle.main.url(forResource: "aion_bundle", withExtension: "json"),
              let data = try? Data(contentsOf: url) else {
            loadError = "Failed to load aion_bundle.json from app bundle."
            return
        }
        loadBundleData(data, usePersistence: true, startTimers: true)
    }

    func loadBundleData(_ data: Data, usePersistence: Bool, startTimers: Bool) {
        persistenceEnabled = usePersistence
        guard let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            loadError = "Failed to parse aion_bundle.json."
            return
        }

        if let base = root["apiBaseUrl"] as? String {
            apiBaseUrl = base
        }
        if let sigs = root["signals"] as? [String: Any] {
            signals = sigs
        }
        if let ic = root["icons"] as? [String: String] {
            icons = ic
        }
        if let extSvcs = root["extServices"] as? [String: String] {
            extServiceClasses = extSvcs
        }
        if let sqAliases = root["sqliteAliases"] as? [String] {
            sqliteAliases = Set(sqAliases)
            hasSqliteAliasesList = true
        }
        if let env = root["clientEnv"] as? [String: String] {
            clientEnv = env
        }

        if let program = root["program"] as? [String: Any],
           let nodes = program["nodes"] as? [[String: Any]] {
            for n in nodes {
                guard let nid = n["id"] as? String,
                      let kind = n["kind"] as? [String: Any] else { continue }
                nodeMap[nid] = kind
                let nt = kind["node_type"] as? String ?? ""
                if nt == "signal" {
                    if let tyStr = kind["ty"] as? String {
                        signalTypes[nid] = tyStr
                    }
                    let isSensitive = (kind["sensitive"] as? Bool) ?? false
                    let isPersisted = ((kind["persist"] as? Bool) ?? false) && !isSensitive
                    if isPersisted {
                        persistedSignals.insert(nid)
                        if usePersistence,
                           let savedStr = UserDefaults.standard.string(forKey: "aion_persist:" + nid),
                           let savedData = savedStr.data(using: .utf8),
                           let savedVal = try? JSONSerialization.jsonObject(with: savedData, options: .fragmentsAllowed) {
                            signals[nid] = savedVal
                        }
                    }
                } else if nt == "computed", let expr = kind["expr"] as? [String: Any] {
                    computedNodes.append((id: nid, expr: expr))
                } else if nt == "ui" {
                    let widget = kind["widget"] as? String ?? ""
                    let args = kind["args"] as? [[String: Any]] ?? []
                    if widget == "ROOT" {
                        rootBgHex = uiString(args, "bg", 4, "#F8FAFC")
                    } else if widget == "ROUTER" {
                        var initial = uiStringOpt(args, "initial", 0)
                        if initial == nil,
                           let body = kind["body"] as? [String: Any],
                           (body["body_kind"] as? String) == "children",
                           let ch = body["value"] as? [String],
                           let first = ch.first {
                            initial = first
                        }
                        if let initScreen = initial {
                            activeScreens[nid] = initScreen
                        }
                    }
                }
            }
        }

        recomputeComputedSignals()

        if let layout = root["layout"] as? [String: Any] {
            if let vp = layout["viewport"] as? [String: Any] {
                viewportWidth = CGFloat((vp["width"] as? NSNumber)?.doubleValue ?? 390)
                viewportHeight = CGFloat((vp["height"] as? NSNumber)?.doubleValue ?? 844)
            }
            if let po = layout["paint_order"] as? [String] {
                paintOrder = po
            }
            if let rawBoxes = layout["boxes"] as? [String: [String: Any]] {
                for (id, b) in rawBoxes {
                    let p = b["parent"] as? String
                    let box = AionBox(
                        x: CGFloat((b["x"] as? NSNumber)?.doubleValue ?? 0),
                        y: CGFloat((b["y"] as? NSNumber)?.doubleValue ?? 0),
                        width: max(1, CGFloat((b["width"] as? NSNumber)?.doubleValue ?? 1)),
                        height: max(1, CGFloat((b["height"] as? NSNumber)?.doubleValue ?? 1)),
                        parent: p
                    )
                    boxes[id] = box
                    if let p = p, !p.isEmpty {
                        parentMap[id] = p
                    }
                }
            }
        }

        if let program = root["program"] as? [String: Any],
           let nodes = program["nodes"] as? [[String: Any]] {
            var inactiveScreens = Set<String>()
            for n in nodes {
                if let nid = n["id"] as? String,
                   let kind = n["kind"] as? [String: Any],
                   (kind["node_type"] as? String) == "ui",
                   (kind["widget"] as? String) == "ROUTER",
                   let active = activeScreens[nid],
                   let body = kind["body"] as? [String: Any],
                   (body["body_kind"] as? String) == "children",
                   let ch = body["value"] as? [String] {
                    for cid in ch where cid != active {
                        inactiveScreens.insert(cid)
                    }
                }
            }
            for n in nodes {
                if let nid = n["id"] as? String,
                   !inactiveScreens.contains(nid),
                   let kind = n["kind"] as? [String: Any],
                   (kind["node_type"] as? String) == "ui" {
                    runNodeEvent(kind, eventName: "init", item: nil, index: nil)
                }
            }
        }
        recomputeComputedSignals()
        if startTimers {
            if Bundle.main.bundleIdentifier != nil {
                UNUserNotificationCenter.current().delegate = AionNotificationDelegate.shared
            }
            startTicks()
        }
    }

    var timers: [Timer] = []

    func numOut(_ d: Double, _ l: Any, _ r: Any) -> Any {
        func isInt(_ v: Any) -> Bool {
            if let n = v as? NSNumber {
                return !CFNumberIsFloatType(n) && CFGetTypeID(n) != CFBooleanGetTypeID()
            }
            return v is Int
        }
        if isInt(l) && isInt(r) && d == d.rounded() && abs(d) < 2147483647 { return Int(d) }
        return d
    }

    func truthy(_ v: Any?) -> Bool {
        guard let v = v else { return false }
        if v is NSNull { return false }
        if let n = v as? NSNumber {
            if CFGetTypeID(n) == CFBooleanGetTypeID() { return n.boolValue }
            return n.doubleValue != 0
        }
        if let b = v as? Bool { return b }
        if let s = v as? String { return !(s.isEmpty || s == "false" || s == "null") }
        return true
    }

    func recomputeComputedSignals() {
        guard !computedNodes.isEmpty else { return }
        let maxPasses = min(computedNodes.count + 1, 8)
        for _ in 0..<maxPasses {
            var changed = false
            for item in computedNodes {
                let nextVal = evalExpr(item.expr, res: nil, item: nil, index: nil)
                if !valuesEqual(signals[item.id], nextVal) {
                    signals[item.id] = nextVal
                    changed = true
                }
            }
            if !changed { break }
        }
    }

    private func isStrictBool(_ v: Any) -> Bool? {
        if let n = v as? NSNumber, CFGetTypeID(n) == CFBooleanGetTypeID() {
            return n.boolValue
        }
        if type(of: v) == Bool.self, let b = v as? Bool {
            return b
        }
        return nil
    }

    private func valuesEqual(_ a: Any?, _ b: Any?) -> Bool {
        if a == nil && b == nil { return true }
        guard let a = a, let b = b else { return false }
        if a is NSNull && b is NSNull { return true }
        if let ab = isStrictBool(a), let bb = isStrictBool(b) { return ab == bb }
        if isStrictBool(a) == nil, isStrictBool(b) == nil,
           let an = (a as? NSNumber)?.doubleValue, let bn = (b as? NSNumber)?.doubleValue {
            return an == bn
        }
        if let sa = a as? String, let sb = b as? String { return sa == sb }
        if (a is [Any] && b is [Any]) || (a is [String: Any] && b is [String: Any]) {
            let da = try? JSONSerialization.data(withJSONObject: a, options: [.sortedKeys])
            let db = try? JSONSerialization.data(withJSONObject: b, options: [.sortedKeys])
            return da != nil && da == db
        }
        return stringifyValue(a) == stringifyValue(b)
    }

    func pct(_ id: String?) -> Double {
        guard let id = id, let v = signals[id] else { return 0 }
        let n = (v as? NSNumber)?.doubleValue ?? Double("\(v)") ?? 0
        return max(0, min(100, n))
    }

    func startTicks() {
        timers.forEach { $0.invalidate() }
        timers = []
        for (_, kind) in nodeMap where (kind["node_type"] as? String) == "ui" {
            guard let evs = kind["events"] as? [[String: Any]] else { continue }
            var seen = Set<String>()
            for e in evs {
                guard let name = e["event"] as? String, name.hasPrefix("tick"),
                      seen.insert(name).inserted else { continue }
                let suffix = String(name.dropFirst(4))
                if !suffix.isEmpty && Int(suffix) == nil { continue }
                let ms = suffix.isEmpty ? 1000 : max(50, Int(suffix) ?? 1000)
                let t = Timer.scheduledTimer(withTimeInterval: Double(ms) / 1000.0, repeats: true) { [weak self] _ in
                    self?.runNodeEvent(kind, eventName: name, item: nil, index: nil)
                }
                timers.append(t)
            }
        }
    }

    func aionBeep() {
        beepCount += 1
        guard Bundle.main.bundleIdentifier != nil else { return }
        for i in 0..<3 {
            DispatchQueue.main.asyncAfter(deadline: .now() + Double(i) * 0.45) {
                AudioServicesPlayAlertSound(SystemSoundID(1005))
                UINotificationFeedbackGenerator().notificationOccurred(.warning)
            }
        }
    }

    func aionCanvasToPng(_ nodeId: String) -> [Int] {
        #if canImport(UIKit)
        var w: CGFloat = 320
        var h: CGFloat = 160
        var bgHex = "#FFFFFF"
        var cmds: [[String: Any]] = []
        if let ui = nodeMap[nodeId], (ui["widget"] as? String) == "CANVAS" {
            let cArgs = (ui["args"] as? [[String: Any]]) ?? []
            w = max(1, min(2048, uiFloat(cArgs, "w", 0, 320.0)))
            h = max(1, min(2048, uiFloat(cArgs, "h", 1, 160.0)))
            bgHex = uiString(cArgs, "bg", 2, "#FFFFFF")
            if let bindSig = uiStringOpt(cArgs, "bind", 3),
               let arr = signals[bindSig] as? [[String: Any]] {
                cmds = arr
            }
        }
        func uiColor(_ hex: String, fallback: UIColor = .black) -> UIColor {
            let s = hex.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "#", with: "")
            guard s.count == 6, let val = UInt64(s, radix: 16) else { return fallback }
            return UIColor(
                red: CGFloat((val >> 16) & 0xFF) / 255.0,
                green: CGFloat((val >> 8) & 0xFF) / 255.0,
                blue: CGFloat(val & 0xFF) / 255.0,
                alpha: 1.0
            )
        }
        let renderer = UIGraphicsImageRenderer(size: CGSize(width: w, height: h))
        let img = renderer.image { ctx in
            let cg = ctx.cgContext
            uiColor(bgHex, fallback: .white).setFill()
            cg.fill(CGRect(x: 0, y: 0, width: w, height: h))
            for c in cmds {
                let op = c["op"] as? String ?? ""
                if op == "rect" {
                    let rx = CGFloat((c["x"] as? NSNumber)?.doubleValue ?? 0)
                    let ry = CGFloat((c["y"] as? NSNumber)?.doubleValue ?? 0)
                    let rw = CGFloat((c["w"] as? NSNumber)?.doubleValue ?? 0)
                    let rh = CGFloat((c["h"] as? NSNumber)?.doubleValue ?? 0)
                    let r = CGRect(x: rx, y: ry, width: rw, height: rh)
                    if let fill = c["fill"] as? String { uiColor(fill).setFill(); cg.fill(r) }
                    if let stroke = c["stroke"] as? String {
                        uiColor(stroke).setStroke()
                        cg.setLineWidth(CGFloat((c["sw"] as? NSNumber)?.doubleValue ?? 1))
                        cg.stroke(r)
                    }
                } else if op == "circle" {
                    let cx = CGFloat((c["cx"] as? NSNumber)?.doubleValue ?? 0)
                    let cy = CGFloat((c["cy"] as? NSNumber)?.doubleValue ?? 0)
                    let cr = CGFloat((c["r"] as? NSNumber)?.doubleValue ?? 0)
                    let r = CGRect(x: cx - cr, y: cy - cr, width: cr * 2, height: cr * 2)
                    if let fill = c["fill"] as? String { uiColor(fill).setFill(); cg.fillEllipse(in: r) }
                    if let stroke = c["stroke"] as? String {
                        uiColor(stroke).setStroke()
                        cg.setLineWidth(CGFloat((c["sw"] as? NSNumber)?.doubleValue ?? 1))
                        cg.strokeEllipse(in: r)
                    }
                } else if op == "line" {
                    let x1 = CGFloat((c["x1"] as? NSNumber)?.doubleValue ?? 0)
                    let y1 = CGFloat((c["y1"] as? NSNumber)?.doubleValue ?? 0)
                    let x2 = CGFloat((c["x2"] as? NSNumber)?.doubleValue ?? 0)
                    let y2 = CGFloat((c["y2"] as? NSNumber)?.doubleValue ?? 0)
                    uiColor((c["stroke"] as? String) ?? "#0F172A").setStroke()
                    cg.setLineWidth(CGFloat((c["sw"] as? NSNumber)?.doubleValue ?? 2))
                    cg.setLineCap(.round)
                    cg.move(to: CGPoint(x: x1, y: y1))
                    cg.addLine(to: CGPoint(x: x2, y: y2))
                    cg.strokePath()
                } else if op == "path", let pts = c["pts"] as? [[Any]], pts.count >= 2 {
                    cg.beginPath()
                    for (pi, pt) in pts.enumerated() where pt.count >= 2 {
                        let px = CGFloat((pt[0] as? NSNumber)?.doubleValue ?? 0)
                        let py = CGFloat((pt[1] as? NSNumber)?.doubleValue ?? 0)
                        if pi == 0 { cg.move(to: CGPoint(x: px, y: py)) } else { cg.addLine(to: CGPoint(x: px, y: py)) }
                    }
                    if (c["closed"] as? Bool) == true { cg.closePath() }
                    if let fill = c["fill"] as? String { uiColor(fill).setFill(); cg.fillPath() }
                    else {
                        uiColor((c["stroke"] as? String) ?? "#0F172A").setStroke()
                        cg.setLineWidth(CGFloat((c["sw"] as? NSNumber)?.doubleValue ?? 2))
                        cg.setLineCap(.round)
                        cg.setLineJoin(.round)
                        cg.strokePath()
                    }
                } else if op == "pixel" {
                    let px = CGFloat((c["x"] as? NSNumber)?.doubleValue ?? 0)
                    let py = CGFloat((c["y"] as? NSNumber)?.doubleValue ?? 0)
                    let sz = CGFloat((c["size"] as? NSNumber)?.doubleValue ?? 1)
                    uiColor((c["color"] as? String) ?? "#0F172A").setFill()
                    cg.fill(CGRect(x: px, y: py, width: sz, height: sz))
                }
            }
        }
        if let png = img.pngData() {
            return png.map { Int($0) }
        }
        #endif
        return [137, 80, 78, 71, 13, 10, 26, 10]
    }

    func aionSaveBlob(_ rawData: Any?, filename: String) {
        var bytes = Data()
        var outName = filename.isEmpty ? "download" : filename
        if let dict = rawData as? [String: Any] {
            if let n = dict["name"] as? String, !n.isEmpty, outName == "download" { outName = n }
            if let arr = dict["bytes"] as? [Int] {
                bytes = Data(arr.map { UInt8(truncatingIfNeeded: $0) })
            } else if let arr = dict["bytes"] as? [NSNumber] {
                bytes = Data(arr.map { $0.uint8Value })
            }
        } else if let arr = rawData as? [Int] {
            bytes = Data(arr.map { UInt8(truncatingIfNeeded: $0) })
        } else if let s = rawData as? String {
            bytes = Data(s.utf8)
        }
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(outName)
        do {
            try bytes.write(to: url)
            showToast("Guardado: \(outName)")
        } catch {
            showToast("Error al guardar archivo")
        }
    }

    private func buildMultipartBody(_ obj: [String: Any], boundary: String) -> Data {
        var data = Data()
        for (k, v) in obj {
            if v is NSNull { continue }
            if let fObj = v as? [String: Any], let barr = fObj["bytes"] {
                let fname = (fObj["name"] as? String) ?? k
                let mime = (fObj["mime"] as? String) ?? "application/octet-stream"
                data.append(Data("--\(boundary)\r\n".utf8))
                data.append(Data("Content-Disposition: form-data; name=\"\(k)\"; filename=\"\(fname)\"\r\n".utf8))
                data.append(Data("Content-Type: \(mime)\r\n\r\n".utf8))
                if let ints = barr as? [Int] {
                    data.append(Data(ints.map { UInt8(truncatingIfNeeded: $0) }))
                } else if let nums = barr as? [NSNumber] {
                    data.append(Data(nums.map { $0.uint8Value }))
                }
                data.append(Data("\r\n".utf8))
            } else {
                data.append(Data("--\(boundary)\r\n".utf8))
                data.append(Data("Content-Disposition: form-data; name=\"\(k)\"\r\n\r\n".utf8))
                data.append(Data(stringifyValue(v).utf8))
                data.append(Data("\r\n".utf8))
            }
        }
        data.append(Data("--\(boundary)--\r\n".utf8))
        return data
    }

    private func pbWriteVarint(_ out: inout Data, _ val: UInt64) {
        var v = val
        while v >= 0x80 {
            out.append(UInt8((v & 0x7F) | 0x80))
            v >>= 7
        }
        out.append(UInt8(v))
    }

    private func pbReadVarint(_ bytes: [UInt8], _ startPos: Int) -> (UInt64, Int) {
        var res: UInt64 = 0
        var shift: UInt64 = 0
        var pos = startPos
        while pos < bytes.count && shift < 64 {
            let b = UInt64(bytes[pos])
            pos += 1
            res |= (b & 0x7F) << shift
            if (b & 0x80) == 0 { break }
            shift += 7
        }
        return (res, pos)
    }

    private func pbUnwrapOpt(_ ty: Any?) -> Any? {
        var cur = ty
        while let dict = cur as? [String: Any] {
            if let inner = dict["opt"] ?? dict["Opt"] { cur = inner } else { break }
        }
        return cur
    }

    private func pbPrim(_ ty: Any?) -> String {
        return (pbUnwrapOpt(ty) as? String)?.lowercased() ?? ""
    }

    private func pbModelRef(_ ty: Any?) -> String? {
        if let dict = pbUnwrapOpt(ty) as? [String: Any] {
            return (dict["model_ref"] as? String) ?? (dict["ModelRef"] as? String)
        }
        return nil
    }

    private func pbListType(_ ty: Any?) -> Any? {
        if let dict = pbUnwrapOpt(ty) as? [String: Any] {
            return dict["list"] ?? dict["List"]
        }
        return nil
    }

    private func pbMapType(_ ty: Any?) -> [Any]? {
        if let dict = pbUnwrapOpt(ty) as? [String: Any],
           let m = (dict["map"] as? [Any]) ?? (dict["Map"] as? [Any]),
           m.count == 2 {
            return m
        }
        return nil
    }

    private func pbFieldTag(_ f: [String: Any], _ idx: Int) -> Int {
        if let cs = f["constraints"] as? [[String: Any]] {
            for c in cs where (c["key"] as? String) == "tag" {
                if let val = c["value"] as? [String: Any],
                   let kind = val["kind"] as? [String: Any],
                   let n = (kind["Int"] as? NSNumber)?.intValue ?? (kind["value"] as? NSNumber)?.intValue,
                   n > 0 {
                    return n
                }
            }
        }
        return idx + 1
    }

    private func pbResolveFields(_ typeRef: Any?) -> [[String: Any]] {
        if let arr = typeRef as? [[String: Any]] { return arr }
        if let dict = typeRef as? [String: Any] {
            let ok = dict["out_kind"] as? String ?? ""
            if ok == "fields", let arr = dict["value"] as? [[String: Any]] { return arr }
            if ok == "model_ref", let mid = dict["value"] as? String,
               let m = nodeMap[mid], let flds = m["fields"] as? [[String: Any]] { return flds }
        }
        if let mid = typeRef as? String, let m = nodeMap[mid], let flds = m["fields"] as? [[String: Any]] {
            return flds
        }
        return []
    }

    private func pbEncodeField(_ out: inout Data, tag: Int, ty: Any?, val: Any) {
        if val is NSNull { return }
        let prim = pbPrim(ty)
        if prim == "i32" || prim == "i64" || prim == "u64" || prim == "bool" {
            pbWriteVarint(&out, (UInt64(tag) << 3) | 0)
            if prim == "bool" {
                pbWriteVarint(&out, truthy(val) ? 1 : 0)
            } else if prim == "u64" {
                let u = (val as? NSNumber)?.uint64Value ?? UInt64(stringifyValue(val)) ?? 0
                pbWriteVarint(&out, u)
            } else {
                let i = (val as? NSNumber)?.int64Value ?? Int64(stringifyValue(val)) ?? 0
                pbWriteVarint(&out, UInt64(bitPattern: i))
            }
        } else if prim == "f64" {
            pbWriteVarint(&out, (UInt64(tag) << 3) | 1)
            let d = (val as? NSNumber)?.doubleValue ?? Double(stringifyValue(val)) ?? 0.0
            var bits = d.bitPattern.littleEndian
            withUnsafeBytes(of: &bits) { out.append(contentsOf: $0) }
        } else if prim == "bytes" {
            var raw = Data()
            if let ints = val as? [Int] { raw = Data(ints.map { UInt8(truncatingIfNeeded: $0) }) }
            else if let nums = val as? [NSNumber] { raw = Data(nums.map { $0.uint8Value }) }
            else { raw = Data(stringifyValue(val).utf8) }
            pbWriteVarint(&out, (UInt64(tag) << 3) | 2)
            pbWriteVarint(&out, UInt64(raw.count))
            out.append(raw)
        } else if prim == "str" || prim == "ts" {
            let raw = Data(stringifyValue(val).utf8)
            pbWriteVarint(&out, (UInt64(tag) << 3) | 2)
            pbWriteVarint(&out, UInt64(raw.count))
            out.append(raw)
        } else if let modelRef = pbModelRef(ty), let subObj = val as? [String: Any] {
            let sub = encodeProtoMessage(subObj, fieldsRef: modelRef)
            pbWriteVarint(&out, (UInt64(tag) << 3) | 2)
            pbWriteVarint(&out, UInt64(sub.count))
            out.append(sub)
        } else if let mapTy = pbMapType(ty), let mObj = val as? [String: Any] {
            for (k, v) in mObj {
                var entry = Data()
                pbEncodeField(&entry, tag: 1, ty: mapTy[0], val: k)
                pbEncodeField(&entry, tag: 2, ty: mapTy[1], val: v)
                pbWriteVarint(&out, (UInt64(tag) << 3) | 2)
                pbWriteVarint(&out, UInt64(entry.count))
                out.append(entry)
            }
        } else if let listTy = pbListType(ty), let arr = val as? [Any] {
            for el in arr {
                pbEncodeField(&out, tag: tag, ty: listTy, val: el)
            }
        }
    }

    func encodeProtoMessage(_ obj: [String: Any], fieldsRef: Any?) -> Data {
        var out = Data()
        let flds = pbResolveFields(fieldsRef)
        for (idx, f) in flds.enumerated() {
            guard let name = f["name"] as? String, let val = obj[name] else { continue }
            pbEncodeField(&out, tag: pbFieldTag(f, idx), ty: f["ty"], val: val)
        }
        return out
    }

    private func pbDecodeVarintVal(_ ty: Any?, _ raw: UInt64) -> Any {
        let prim = pbPrim(ty)
        if prim == "bool" { return raw != 0 }
        if prim == "u64" { return NSNumber(value: raw) }
        if prim == "i64" || prim == "ts" { return NSNumber(value: Int64(bitPattern: raw)) }
        return Int(Int32(truncatingIfNeeded: Int64(bitPattern: raw)))
    }

    func decodeProtoMessage(_ data: Data, fieldsRef: Any?) -> [String: Any] {
        let bytes = [UInt8](data)
        let flds = pbResolveFields(fieldsRef)
        var res: [String: Any] = [:]
        var byTag: [Int: [String: Any]] = [:]
        for (idx, f) in flds.enumerated() {
            byTag[pbFieldTag(f, idx)] = f
            if let fname = f["name"] as? String {
                if pbListType(f["ty"]) != nil { res[fname] = [Any]() }
                else if pbMapType(f["ty"]) != nil { res[fname] = [String: Any]() }
            }
        }
        var pos = 0
        while pos < bytes.count {
            let (key, nextPos) = pbReadVarint(bytes, pos)
            pos = nextPos
            let fieldNum = Int(key >> 3)
            let wireType = Int(key & 7)
            let f = byTag[fieldNum]
            if wireType == 0 {
                let (v, np) = pbReadVarint(bytes, pos)
                pos = np
                if let f = f, let fname = f["name"] as? String {
                    if let listTy = pbListType(f["ty"]) {
                        var arr = (res[fname] as? [Any]) ?? []
                        arr.append(pbDecodeVarintVal(listTy, v))
                        res[fname] = arr
                    } else {
                        res[fname] = pbDecodeVarintVal(f["ty"], v)
                    }
                }
            } else if wireType == 1 {
                if pos + 8 > bytes.count { break }
                var bits: UInt64 = 0
                for j in 0..<8 { bits |= UInt64(bytes[pos + j]) << UInt64(j * 8) }
                pos += 8
                let dv = Double(bitPattern: bits)
                if let f = f, let fname = f["name"] as? String {
                    if pbListType(f["ty"]) != nil {
                        var arr = (res[fname] as? [Any]) ?? []
                        arr.append(dv)
                        res[fname] = arr
                    } else {
                        res[fname] = dv
                    }
                }
            } else if wireType == 2 {
                let (len64, np) = pbReadVarint(bytes, pos)
                let len = Int(len64)
                pos = np
                if len < 0 || pos + len > bytes.count { break }
                let slice = Data(bytes[pos..<(pos + len)])
                pos += len
                if let f = f, let fname = f["name"] as? String {
                    let fty = f["ty"]
                    if let mapTy = pbMapType(fty) {
                        let entryFlds: [[String: Any]] = [
                            ["name": "key", "ty": mapTy[0]],
                            ["name": "value", "ty": mapTy[1]]
                        ]
                        let entry = decodeProtoMessage(slice, fieldsRef: entryFlds)
                        var mObj = (res[fname] as? [String: Any]) ?? [:]
                        mObj[stringifyValue(entry["key"] ?? "")] = entry["value"] ?? ""
                        res[fname] = mObj
                    } else if let listTy = pbListType(fty) {
                        var arr = (res[fname] as? [Any]) ?? []
                        if let elModel = pbModelRef(listTy) {
                            arr.append(decodeProtoMessage(slice, fieldsRef: elModel))
                        } else {
                            arr.append(String(data: slice, encoding: .utf8) ?? "")
                        }
                        res[fname] = arr
                    } else if let modelRef = pbModelRef(fty) {
                        res[fname] = decodeProtoMessage(slice, fieldsRef: modelRef)
                    } else if pbPrim(fty) == "bytes" {
                        res[fname] = slice.map { Int($0) }
                    } else {
                        res[fname] = String(data: slice, encoding: .utf8) ?? ""
                    }
                }
            } else if wireType == 5 {
                if pos + 4 > bytes.count { break }
                let bits: UInt32 = UInt32(bytes[pos]) | (UInt32(bytes[pos + 1]) << 8)
                    | (UInt32(bytes[pos + 2]) << 16) | (UInt32(bytes[pos + 3]) << 24)
                pos += 4
                let fv = Double(Float(bitPattern: bits))
                if let f = f, let fname = f["name"] as? String { res[fname] = fv }
            } else {
                break
            }
        }
        return res
    }

    func aionNotify(_ title: String, _ body: String) {
        notificationCount += 1
        guard Bundle.main.bundleIdentifier != nil else { return }
        let center = UNUserNotificationCenter.current()
        center.requestAuthorization(options: [.alert, .sound, .badge]) { [weak self] granted, _ in
            DispatchQueue.main.async {
                guard granted else {
                    self?.showToast(title + (body.isEmpty ? "" : ": " + body))
                    return
                }
                let content = UNMutableNotificationContent()
                content.title = title
                content.body = body
                content.sound = .default
                let trigger = UNTimeIntervalNotificationTrigger(timeInterval: 1, repeats: false)
                center.add(UNNotificationRequest(identifier: UUID().uuidString, content: content, trigger: trigger))
            }
        }
    }

    func savePersistedSignals() {
        guard persistenceEnabled else { return }
        for id in persistedSignals {
            guard let val = signals[id] else { continue }
            if let data = try? JSONSerialization.data(withJSONObject: val, options: .fragmentsAllowed),
               let str = String(data: data, encoding: .utf8) {
                UserDefaults.standard.set(str, forKey: "aion_persist:" + id)
            }
        }
    }

    func dynamicListSignal(_ ui: [String: Any]) -> String? {
        guard (ui["widget"] as? String) == "LIST",
              let args = ui["args"] as? [[String: Any]] else { return nil }
        if let namedBind = uiArgObj(args, "bind", -1),
           (namedBind["arg_kind"] as? String) == "node_ref" {
            return namedBind["value"] as? String
        }
        for a in args where (a["arg_kind"] as? String) == "node_ref" {
            return a["value"] as? String
        }
        return nil
    }

    func isSingleNodeVisibleProp(_ mu: [String: Any]) -> Bool {
        let margs = mu["args"] as? [[String: Any]] ?? []
        guard let visObj = uiArgObj(margs, "visible", -1) else { return true }
        let ak = visObj["arg_kind"] as? String ?? ""
        if ak == "bool" { return truthy(visObj["value"]) }
        if ak == "node_ref", let sigId = visObj["value"] as? String {
            return truthy(signals[sigId])
        }
        if let sv = visObj["value"] as? String, (sv.hasPrefix("#S") || sv.hasPrefix("#C")) {
            return truthy(signals[sv])
        }
        return truthy(visObj["value"])
    }

    func isNodeVisible(_ id: String) -> Bool {
        var mc: String? = id
        while let m = mc {
            if let mu = nodeMap[m] {
                if (mu["widget"] as? String) == "MODAL" {
                    let margs = mu["args"] as? [[String: Any]] ?? []
                    if let ms = uiStringOpt(margs, "open", 0) {
                        let mv: Any? = (ms.hasPrefix("#S") || ms.hasPrefix("#C")) ? signals[ms] : ms
                        if !truthy(mv) { return false }
                    }
                }
                if !isSingleNodeVisibleProp(mu) { return false }
            }
            mc = parentMap[m]
        }
        var cur: String? = id
        while let c = cur, let p = parentMap[c] {
            if let pUi = nodeMap[p] {
                if dynamicListSignal(pUi) != nil {
                    return false
                }
                if (pUi["widget"] as? String) == "ROUTER",
                   let active = activeScreens[p], active != c {
                    return false
                }
            }
            cur = p
        }
        return true
    }

    func navigateTo(_ targetId: String) {
        for (routerId, ui) in nodeMap {
            guard (ui["node_type"] as? String) == "ui",
                  (ui["widget"] as? String) == "ROUTER",
                  let body = ui["body"] as? [String: Any],
                  (body["body_kind"] as? String) == "children",
                  let children = body["value"] as? [String] else { continue }
            if children.contains(targetId) {
                if let prev = activeScreens[routerId], prev != targetId {
                    navHistory.append(prev)
                }
                activeScreens[routerId] = targetId
                if let screenUi = nodeMap[targetId] {
                    runNodeEvent(screenUi, eventName: "init", item: nil, index: nil)
                }
                return
            }
        }
    }

    func goBack() -> Bool {
        guard let prev = navHistory.popLast() else { return false }
        for (routerId, ui) in nodeMap {
            guard (ui["node_type"] as? String) == "ui",
                  (ui["widget"] as? String) == "ROUTER",
                  let body = ui["body"] as? [String: Any],
                  (body["body_kind"] as? String) == "children",
                  let children = body["value"] as? [String],
                  children.contains(prev) else { continue }
            activeScreens[routerId] = prev
            return true
        }
        return false
    }

    func handleDeepLink(_ url: URL) {
        let candidate = url.pathComponents.last(where: { $0 != "/" }) ?? url.host ?? ""
        let trimmed = candidate.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let target = trimmed.hasPrefix("#N") ? trimmed : "#N_\(trimmed)"
        if nodeMap[target] != nil {
            navigateTo(target)
        } else if nodeMap["#N\(trimmed)"] != nil {
            navigateTo("#N\(trimmed)")
        }
    }

    func resolveText(_ template: String, item: Any? = nil) -> String {
        guard !template.isEmpty else { return "" }
        let ns = template as NSString
        let matches = Self.interpRegex.matches(in: template, range: NSRange(location: 0, length: ns.length))
        var out = ""
        var lastIdx = 0
        for m in matches {
            out += ns.substring(with: NSRange(location: lastIdx, length: m.range.location - lastIdx))
            let sigId = ns.substring(with: m.range(at: 1))
            if let rootVal = signals[sigId] {
                var cur: Any? = rootVal
                if m.range(at: 2).location != NSNotFound {
                    let path = ns.substring(with: m.range(at: 2))
                    for part in path.split(separator: ".").map(String.init) {
                        if let dict = cur as? [String: Any], let next = dict[part] {
                            cur = next
                        } else {
                            cur = nil
                            break
                        }
                    }
                }
                out += cur.map { stringifyValue($0) } ?? ""
            } else {
                out += ns.substring(with: m.range)
            }
            lastIdx = m.range.location + m.range.length
        }
        out += ns.substring(from: lastIdx)

        if let dict = item as? [String: Any] {
            for (fk, fv) in dict {
                out = out.replacingOccurrences(of: "{item.\(fk)}", with: stringifyValue(fv))
            }
        } else if let item = item {
            out = out.replacingOccurrences(of: "{item}", with: stringifyValue(item))
        }
        return out
    }

    func resolveColor(_ raw: String?, _ fallback: String) -> String {
        guard let s = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !s.isEmpty else {
            return fallback
        }
        if s.hasPrefix("#S") || s.hasPrefix("#C") {
            if let v = signals[s] {
                let rs = stringifyValue(v).trimmingCharacters(in: .whitespacesAndNewlines)
                if !rs.isEmpty { return rs }
            }
            return fallback
        }
        return s
    }

    func signalString(_ id: String) -> String {
        guard let v = signals[id] else { return "" }
        return stringifyValue(v)
    }

    private func coerceSignalValue(_ id: String, _ value: Any) -> Any {
        let ty = signalTypes[id] ?? ""
        if ty == "I32" {
            if let b = isStrictBool(value) { return b ? 1 : 0 }
            if let n = value as? NSNumber { return Int(n.doubleValue.rounded()) }
            if let s = value as? String { return Int(s.trimmingCharacters(in: .whitespacesAndNewlines)) ?? 0 }
            return 0
        }
        if ty == "F64" {
            if let b = isStrictBool(value) { return b ? 1.0 : 0.0 }
            if let n = value as? NSNumber { return n.doubleValue }
            if let s = value as? String { return Double(s.trimmingCharacters(in: .whitespacesAndNewlines)) ?? 0.0 }
            return 0.0
        }
        if ty == "Bool" { return truthy(value) }
        if ty == "Str" { return stringifyValue(value) }
        return value
    }

    func setSignal(_ id: String, value: Any) {
        signals[id] = coerceSignalValue(id, value)
        recomputeComputedSignals()
        savePersistedSignals()
    }

    func extractSelectOptions(_ ui: [String: Any]) -> [(value: String, label: String)] {
        let args = (ui["args"] as? [[String: Any]]) ?? []
        if let optSig = uiStringOpt(args, "options", -1), let dynArr = signals[optSig] as? [Any] {
            let valField = uiStringOpt(args, "value_field", -1)
            let lblField = uiStringOpt(args, "label_field", -1)
            return dynArr.map { entry in
                if let obj = entry as? [String: Any] {
                    let vf = valField ?? (obj["id"] != nil ? "id" : (obj["value"] != nil ? "value" : (obj.keys.first ?? "")))
                    let lf = lblField ?? (obj["name"] != nil ? "name" : (obj["label"] != nil ? "label" : vf))
                    let v = stringifyValue(obj[vf] ?? "")
                    let l = stringifyValue(obj[lf] ?? v)
                    return (v, l)
                }
                let s = stringifyValue(entry)
                if let idx = s.firstIndex(of: "|") {
                    return (String(s[..<idx]), String(s[s.index(after: idx)...]))
                }
                return (s, s)
            }
        }
        var raw: [String] = []
        if let body = ui["body"] as? [String: Any] {
            let bk = body["body_kind"] as? String ?? ""
            if bk == "options", let opts = body["value"] as? [String] {
                raw = opts
            } else if bk == "text",
                      let v = body["value"] as? [String: Any],
                      let tpl = v["template"] as? String {
                raw = tpl.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
            }
        }
        return raw.map { entry in
            if let idx = entry.firstIndex(of: "|") {
                return (String(entry[..<idx]), String(entry[entry.index(after: idx)...]))
            }
            return (entry, entry)
        }
    }

    func handleNodeClick(_ ui: [String: Any]) {
        runNodeEvent(ui, eventName: "tap", item: nil, index: nil)
    }

    private func expandActionList(_ act: [String: Any], depth: Int) -> [[String: Any]] {
        guard depth <= 8 else { return [] }
        let actKind = act["action_kind"] as? String ?? ""
        if actKind == "block" {
            let acts = (act["actions"] as? [[String: Any]]) ?? []
            return acts.flatMap { expandActionList($0, depth: depth + 1) }
        }
        if actKind == "run" {
            let actId = (act["action"] as? String) ?? (act["id"] as? String) ?? (act["target"] as? String) ?? ""
            if let actNode = nodeMap[actId],
               (actNode["node_type"] as? String) == "action",
               let acts = actNode["actions"] as? [[String: Any]] {
                return acts.flatMap { expandActionList($0, depth: depth + 1) }
            }
            return []
        }
        if actKind == "generic", (act["name"] as? String) == "RUN" {
            let actArgs = (act["args"] as? [[String: Any]]) ?? []
            if actArgs.count > 1 {
                return [act]
            }
            if let first = actArgs.first,
               let kind = first["kind"] as? [String: Any],
               let actId = kind["value"] as? String,
               let actNode = nodeMap[actId],
               (actNode["node_type"] as? String) == "action",
               let acts = actNode["actions"] as? [[String: Any]] {
                return acts.flatMap { expandActionList($0, depth: depth + 1) }
            }
            return []
        }
        return [act]
    }

    func runNodeEvent(_ ui: [String: Any], eventName: String, item: Any?, index: Int?) {
        guard let events = ui["events"] as? [[String: Any]] else { return }
        var chain: [[String: Any]] = []
        for handler in events where (handler["event"] as? String) == eventName {
            guard let act = handler["action"] as? [String: Any] else { continue }
            if let g = handler["guard"] as? [String: Any] {
                chain.append(["action_kind": "__guarded_handler", "guard": g, "action": act])
            } else {
                chain.append(contentsOf: expandActionList(act, depth: 0))
            }
        }
        if !chain.isEmpty {
            runActionChain(ui: ui, events: events, chain: chain, startIdx: 0, item: item, index: index, allowLoading: eventName != "err" && eventName != "loading")
        }
    }

    private func invokeSqlite(alias: String, method: String, evArgs: [Any]) -> Any {
        let SQLITE_TRANSIENT = unsafeBitCast(-1, to: sqlite3_destructor_type.self)
        if method == "open" {
            let rawPath = evArgs.first.map { stringifyValue($0) } ?? "aion.db"
            let fullPath: String
            if rawPath == ":memory:" || rawPath.hasPrefix("/") {
                fullPath = rawPath
            } else {
                let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first!
                fullPath = docs.appendingPathComponent(rawPath).path
            }
            if let prev = sqliteDbs[alias] {
                sqlite3_close(prev)
            }
            var dbPtr: OpaquePointer? = nil
            if sqlite3_open(fullPath, &dbPtr) == SQLITE_OK, let ptr = dbPtr {
                sqliteDbs[alias] = ptr
            } else {
                showToast("SQLite open failed: \(rawPath)")
            }
            return ""
        }
        guard let db = sqliteDbs[alias] else { return method == "query" ? [Any]() : "" }
        if method == "tx_begin" { sqlite3_exec(db, "BEGIN TRANSACTION;", nil, nil, nil); return "" }
        if method == "tx_commit" { sqlite3_exec(db, "COMMIT;", nil, nil, nil); return "" }
        if method == "tx_rollback" { sqlite3_exec(db, "ROLLBACK;", nil, nil, nil); return "" }
        if method == "raw_exec" {
            let sql = evArgs.first.map { stringifyValue($0) } ?? ""
            var errPtr: UnsafeMutablePointer<CChar>? = nil
            if sqlite3_exec(db, sql, nil, nil, &errPtr) != SQLITE_OK, let ep = errPtr {
                showToast("SQLite error: \(String(cString: ep))")
                sqlite3_free(ep)
            }
            return ""
        }
        let sql = evArgs.first.map { stringifyValue($0) } ?? ""
        let params = evArgs.count > 1 ? ((evArgs[1] as? [Any]) ?? []) : []
        var stmt: OpaquePointer? = nil
        guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK, let st = stmt else {
            let msg = String(cString: sqlite3_errmsg(db))
            showToast("SQLite prepare error: \(msg)")
            return method == "query" ? [Any]() : ""
        }
        defer { sqlite3_finalize(st) }
        for (idx, pv) in params.enumerated() {
            let bindIdx = Int32(idx + 1)
            if pv is NSNull {
                sqlite3_bind_null(st, bindIdx)
            } else if let b = pv as? Bool {
                sqlite3_bind_int64(st, bindIdx, b ? 1 : 0)
            } else if let i = pv as? Int {
                sqlite3_bind_int64(st, bindIdx, Int64(i))
            } else if let d = pv as? Double {
                sqlite3_bind_double(st, bindIdx, d)
            } else if let n = pv as? NSNumber {
                sqlite3_bind_double(st, bindIdx, n.doubleValue)
            } else {
                let s = stringifyValue(pv)
                sqlite3_bind_text(st, bindIdx, s, -1, SQLITE_TRANSIENT)
            }
        }
        if method == "exec" {
            let rc = sqlite3_step(st)
            if rc != SQLITE_DONE && rc != SQLITE_ROW {
                showToast("SQLite exec error: \(String(cString: sqlite3_errmsg(db)))")
                return 0
            }
            return Int(sqlite3_changes(db))
        }
        if method == "query" || method == "query_one" {
            var rows: [[String: Any]] = []
            let colCount = sqlite3_column_count(st)
            while sqlite3_step(st) == SQLITE_ROW {
                var row: [String: Any] = [:]
                for c in 0..<colCount {
                    guard let cnamePtr = sqlite3_column_name(st, c) else { continue }
                    let cname = String(cString: cnamePtr)
                    switch sqlite3_column_type(st, c) {
                    case SQLITE_INTEGER:
                        row[cname] = Int(sqlite3_column_int64(st, c))
                    case SQLITE_FLOAT:
                        row[cname] = sqlite3_column_double(st, c)
                    case SQLITE_TEXT:
                        if let tptr = sqlite3_column_text(st, c) {
                            row[cname] = String(cString: tptr)
                        } else {
                            row[cname] = ""
                        }
                    default:
                        row[cname] = NSNull()
                    }
                }
                rows.append(row)
            }
            if method == "query_one" {
                return rows.first ?? [String: Any]()
            }
            return rows
        }
        return ""
    }

    private func runActionChain(ui: [String: Any], events: [[String: Any]], chain: [[String: Any]], startIdx: Int, item: Any?, index: Int?, allowLoading: Bool) {
        var mutChain = chain
        var idx = startIdx
        while idx < mutChain.count {
            let act = mutChain[idx]
            let actKind = act["action_kind"] as? String ?? ""
            if actKind == "__pop_frame" {
                if !localFrames.isEmpty { localFrames.removeLast() }
                idx += 1
                continue
            }
            if actKind == "__set_frame" {
                let frame = act["frame"] as? [String: Any] ?? [:]
                localFrames.append(frame)
                idx += 1
                continue
            }
            if actKind == "let" || actKind == "assign_local" {
                let lName = act["name"] as? String ?? ""
                let lVal = evalExpr(act["value"] as? [String: Any], res: nil, item: item, index: index)
                if localFrames.isEmpty { localFrames.append([:]) }
                localFrames[localFrames.count - 1][lName] = lVal
                idx += 1
                continue
            }
            if actKind == "if" {
                let cond = truthy(evalExpr(act["cond"] as? [String: Any], res: nil, item: item, index: index))
                let branch = (cond ? act["then_actions"] : act["else_actions"]) as? [[String: Any]] ?? []
                let expanded = branch.flatMap { expandActionList($0, depth: 0) }
                if !expanded.isEmpty { mutChain.insert(contentsOf: expanded, at: idx + 1) }
                idx += 1
                continue
            }
            if actKind == "for" {
                let iterVal = evalExpr(act["iter"] as? [String: Any], res: nil, item: item, index: index)
                let body = act["actions"] as? [[String: Any]] ?? []
                let itemVar = act["item"] as? String ?? "item"
                let idxVar = act["index"] as? String
                if let arr = iterVal as? [Any] {
                    var expanded: [[String: Any]] = []
                    for (fi, elem) in arr.enumerated() {
                        var frame: [String: Any] = [itemVar: elem]
                        if let iv = idxVar { frame[iv] = fi }
                        expanded.append(["action_kind": "__set_frame", "frame": frame])
                        expanded.append(contentsOf: body.flatMap { expandActionList($0, depth: 0) })
                        expanded.append(["action_kind": "__pop_frame"])
                    }
                    if !expanded.isEmpty { mutChain.insert(contentsOf: expanded, at: idx + 1) }
                }
                idx += 1
                continue
            }
            if actKind == "__guarded_handler" {
                let g = act["guard"] as? [String: Any]
                if g == nil || truthy(evalExpr(g!, res: nil, item: item, index: index)) {
                    if let hAct = act["action"] as? [String: Any] {
                        let expanded = expandActionList(hAct, depth: 0)
                        if !expanded.isEmpty {
                            mutChain.insert(contentsOf: expanded, at: idx + 1)
                        }
                    }
                }
                idx += 1
                continue
            }
            if actKind == "generic" {
                let name = act["name"] as? String ?? ""
                let actArgs = act["args"] as? [[String: Any]] ?? []
                if let dot = name.firstIndex(of: ".") {
                    let alias = String(name[..<dot])
                    let method = String(name[name.index(after: dot)...])
                    let evArgs = actArgs.map { evalExpr($0, res: nil, item: item, index: index) }
                    if isSqliteAlias(alias) {
                        _ = invokeSqlite(alias: alias, method: method, evArgs: evArgs)
                        idx += 1
                        continue
                    }
                    dispatchExtServiceCall(
                        ui: ui, events: events, chain: mutChain, idx: idx,
                        targetSigId: nil, alias: alias, method: method, evArgs: evArgs,
                        item: item, index: index, allowLoading: allowLoading
                    )
                    return
                }
                if name == "RUN", let first = actArgs.first,
                   let kind = first["kind"] as? [String: Any],
                   let actId = kind["value"] as? String,
                   let actNode = nodeMap[actId],
                   (actNode["node_type"] as? String) == "action" {
                    let params = (actNode["params"] as? [[String: Any]]) ?? []
                    var frame: [String: Any] = [:]
                    for (pi, pObj) in params.enumerated() {
                        if let pName = pObj["name"] as? String {
                            let argVal = (pi + 1 < actArgs.count)
                                ? evalExpr(actArgs[pi + 1], res: nil, item: item, index: index)
                                : ""
                            frame[pName] = argVal
                        }
                    }
                    localFrames.append(frame)
                    let acts = (actNode["actions"] as? [[String: Any]]) ?? []
                    var expanded = acts.flatMap { expandActionList($0, depth: 0) }
                    expanded.append(["action_kind": "__pop_frame"])
                    mutChain.insert(contentsOf: expanded, at: idx + 1)
                    idx += 1
                    continue
                }
                if name == "NAV", let first = actArgs.first,
                   let kind = first["kind"] as? [String: Any],
                   let target = kind["value"] as? String {
                    navigateTo(target)
                    idx += 1
                    continue
                }
                if name == "BEEP" {
                    aionBeep()
                    idx += 1
                    continue
                }
                if name == "CLIPBOARD", let first = actArgs.first {
                    UIPasteboard.general.string = stringifyValue(evalExpr(first, res: nil, item: item, index: index))
                    idx += 1
                    continue
                }
                if name == "DOWNLOAD", let first = actArgs.first {
                    let rawData = evalExpr(first, res: nil, item: item, index: index)
                    let fname = actArgs.count > 1 ? stringifyValue(evalExpr(actArgs[1], res: nil, item: item, index: index)) : "download"
                    aionSaveBlob(rawData, filename: fname)
                    idx += 1
                    continue
                }
                if name == "NOTIFY", actArgs.count >= 2 {
                    let t = resolveText(stringifyValue(evalExpr(actArgs[0], res: nil, item: item, index: index)), item: item)
                    let b = resolveText(stringifyValue(evalExpr(actArgs[1], res: nil, item: item, index: index)), item: item)
                    aionNotify(t, b)
                    idx += 1
                    continue
                }
                if name == "SETAT", actArgs.count >= 3,
                   let firstKind = actArgs[0]["kind"] as? [String: Any],
                   let sigId = firstKind["value"] as? String {
                    var cur = (signals[sigId] as? [Any]) ?? []
                    let atVal = evalExpr(actArgs[1], res: nil, item: item, index: index)
                    let at = Int((atVal as? NSNumber)?.doubleValue ?? Double("\(atVal)") ?? -1)
                    if at >= 0 && at < cur.count {
                        cur[at] = evalExpr(actArgs[2], res: nil, item: item, index: index)
                        signals[sigId] = cur
                        recomputeComputedSignals()
                        savePersistedSignals()
                    }
                    idx += 1
                    continue
                }
                if name == "PUSH", actArgs.count >= 2,
                   let firstKind = actArgs[0]["kind"] as? [String: Any],
                   let sigId = firstKind["value"] as? String {
                    var cur = (signals[sigId] as? [Any]) ?? []
                    cur.append(evalExpr(actArgs[1], res: nil, item: item, index: index))
                    signals[sigId] = cur
                    recomputeComputedSignals()
                    savePersistedSignals()
                    idx += 1
                    continue
                }
                if name == "REMOVE", actArgs.count >= 2,
                   let firstKind = actArgs[0]["kind"] as? [String: Any],
                   let sigId = firstKind["value"] as? String {
                    var cur = (signals[sigId] as? [Any]) ?? []
                    let targetVal = evalExpr(actArgs[1], res: nil, item: item, index: index)
                    if isStrictBool(targetVal) == nil, let rmIdx = (targetVal as? NSNumber)?.intValue, rmIdx >= 0, rmIdx < cur.count {
                        cur.remove(at: rmIdx)
                    } else if let i = index, i >= 0, i < cur.count {
                        cur.remove(at: i)
                    } else {
                        let match = stringifyValue(targetVal)
                        if let foundIdx = cur.firstIndex(where: { stringifyValue($0) == match }) {
                            cur.remove(at: foundIdx)
                        }
                    }
                    signals[sigId] = cur
                    recomputeComputedSignals()
                    savePersistedSignals()
                    idx += 1
                    continue
                }
                if name == "UPDATE_WHERE", actArgs.count >= 4,
                   let firstKind = actArgs[0]["kind"] as? [String: Any],
                   let sigId = firstKind["value"] as? String {
                    let fieldName = stringifyValue(evalExpr(actArgs[1], res: nil, item: item, index: index))
                    let matchVal = evalExpr(actArgs[2], res: nil, item: item, index: index)
                    if let cur = signals[sigId] as? [Any] {
                        let next: [Any] = cur.map { el in
                            if var obj = el as? [String: Any], valuesEqual(obj[fieldName] ?? NSNull(), matchVal) {
                                let prevCur = self.currentUpdateItem
                                self.currentUpdateItem = obj
                                let patchVal = evalExpr(actArgs[3], res: nil, item: item, index: index)
                                self.currentUpdateItem = prevCur
                                if let patch = patchVal as? [String: Any] {
                                    for (k, v) in patch {
                                        obj[k] = v
                                    }
                                }
                                return obj
                            }
                            return el
                        }
                        signals[sigId] = next
                        recomputeComputedSignals()
                        savePersistedSignals()
                    }
                    idx += 1
                    continue
                }
                if name == "REMOVE_WHERE", actArgs.count >= 3,
                   let firstKind = actArgs[0]["kind"] as? [String: Any],
                   let sigId = firstKind["value"] as? String {
                    let fieldName = stringifyValue(evalExpr(actArgs[1], res: nil, item: item, index: index))
                    let matchVal = evalExpr(actArgs[2], res: nil, item: item, index: index)
                    if let cur = signals[sigId] as? [Any] {
                        let next: [Any] = cur.filter { el in
                            if let obj = el as? [String: Any] {
                                return !valuesEqual(obj[fieldName] ?? NSNull(), matchVal)
                            }
                            return true
                        }
                        signals[sigId] = next
                        recomputeComputedSignals()
                        savePersistedSignals()
                    }
                    idx += 1
                    continue
                }
                idx += 1
                continue
            }
            if actKind == "set", let sigId = act["signal"] as? String {
                let valExpr = act["value"] as? [String: Any]
                if let vk = valExpr?["kind"] as? [String: Any],
                   (vk["expr_kind"] as? String) == "call",
                   let cv = vk["value"] as? [String: Any],
                   let callee = cv["callee"] as? [String: Any],
                   let ck = callee["kind"] as? [String: Any],
                   let fn = ck["value"] as? String,
                   (fn == "PICK_FILE" || fn == "PICK_FILES") {
                    let isMulti = (fn == "PICK_FILES")
                    let nextIdx = idx + 1
                    #if canImport(UIKit)
                    if let scene = UIApplication.shared.connectedScenes.first as? UIWindowScene,
                       let rootVC = scene.windows.first(where: { $0.isKeyWindow })?.rootViewController ?? scene.windows.first?.rootViewController {
                        var topVC = rootVC
                        while let p = topVC.presentedViewController { topVC = p }
                        let picker: UIDocumentPickerViewController
                        if #available(iOS 14.0, *) {
                            #if canImport(UniformTypeIdentifiers)
                            picker = UIDocumentPickerViewController(forOpeningContentTypes: [UTType.item], asCopy: true)
                            #else
                            picker = UIDocumentPickerViewController(documentTypes: ["public.item"], in: .import)
                            #endif
                        } else {
                            picker = UIDocumentPickerViewController(documentTypes: ["public.item"], in: .import)
                        }
                        picker.allowsMultipleSelection = isMulti
                        let del = AionDocumentPickerDelegate { [weak self] urls in
                            DispatchQueue.main.async {
                                guard let self = self else { return }
                                var picked: [[String: Any]] = []
                                for u in urls {
                                    let granted = u.startAccessingSecurityScopedResource()
                                    defer { if granted { u.stopAccessingSecurityScopedResource() } }
                                    if let d = try? Data(contentsOf: u) {
                                        let ext = u.pathExtension.lowercased()
                                        let mime: String
                                        switch ext {
                                        case "pdf": mime = "application/pdf"
                                        case "xml": mime = "application/xml"
                                        case "zip": mime = "application/zip"
                                        case "csv": mime = "text/csv"
                                        case "png": mime = "image/png"
                                        case "jpg", "jpeg": mime = "image/jpeg"
                                        default: mime = "application/octet-stream"
                                        }
                                        picked.append([
                                            "name": u.lastPathComponent,
                                            "mime": mime,
                                            "bytes": d.map { Int($0) },
                                            "size": d.count
                                        ])
                                    }
                                }
                                self.signals[sigId] = isMulti ? picked : (picked.first ?? NSNull())
                                self.recomputeComputedSignals()
                                self.savePersistedSignals()
                                self.activeDocPickerDelegate = nil
                                if nextIdx < mutChain.count {
                                    self.runActionChain(ui: ui, events: events, chain: mutChain, startIdx: nextIdx, item: item, index: index, allowLoading: allowLoading)
                                }
                            }
                        }
                        self.activeDocPickerDelegate = del
                        picker.delegate = del
                        topVC.present(picker, animated: true)
                        return
                    }
                    #endif
                    signals[sigId] = isMulti ? [[String: Any]]() : ["name": "", "mime": "application/octet-stream", "bytes": [Int]()]
                    recomputeComputedSignals()
                    savePersistedSignals()
                    idx += 1
                    continue
                }
                if let extCall = extractExtMemberCall(valExpr), !isSqliteAlias(extCall.alias) {
                    let evArgs = extCall.args.map { evalExpr($0, res: nil, item: item, index: index) }
                    dispatchExtServiceCall(
                        ui: ui, events: events, chain: mutChain, idx: idx,
                        targetSigId: sigId, alias: extCall.alias, method: extCall.method, evArgs: evArgs,
                        item: item, index: index, allowLoading: allowLoading
                    )
                    return
                }
                signals[sigId] = coerceSignalValue(sigId, evalExpr(valExpr, res: nil, item: item, index: index))
                recomputeComputedSignals()
                savePersistedSignals()
                idx += 1
                continue
            }
            if actKind == "toast" {
                let rawMsg = stringifyValue(evalExpr(act["message"] as? [String: Any], res: nil, item: item, index: index))
                showToast(resolveText(rawMsg, item: item))
                idx += 1
                continue
            }
            guard actKind == "call",
                  let apiId = act["api"] as? String,
                  let apiNode = nodeMap[apiId] else {
                idx += 1
                continue
            }

            if allowLoading && events.contains(where: { ($0["event"] as? String) == "loading" }) {
                runNodeEvent(ui, eventName: "loading", item: item, index: index)
            }

            let method = (apiNode["method"] as? String ?? "POST").uppercased()
            let rawPath = apiNode["path"] as? String ?? "/"
            var base = apiBaseUrl.hasSuffix("/") ? String(apiBaseUrl.dropLast()) : apiBaseUrl
            var authHeader: String? = nil
            var extraHeaders: [String: String] = [:]
            if let srvRef = apiNode["srv_ref"] as? String,
               let srvNode = nodeMap[srvRef],
               (srvNode["node_type"] as? String) == "srv",
               (srvNode["protocol"] as? String)?.uppercased() == "REMOTE" {
                if let remoteUrl = getSrvProp(srvNode, "url"), !remoteUrl.isEmpty {
                    base = remoteUrl.hasSuffix("/") ? String(remoteUrl.dropLast()) : remoteUrl
                }
                if let authProp = getSrvProp(srvNode, "auth"), !authProp.isEmpty {
                    if authProp.hasPrefix("#S") || authProp.hasPrefix("#C") {
                        let tok = signalString(authProp)
                        if !tok.isEmpty { authHeader = "Bearer " + tok }
                    } else {
                        let resolved = resolveText(authProp, item: item)
                        if !resolved.isEmpty { authHeader = resolved }
                    }
                }
                if let srvProps = srvNode["props"] as? [[String: Any]] {
                    for p in srvProps where (p["key"] as? String) == "headers" {
                        if let hm = p["value"] as? [String: Any] {
                            for (hk, hv) in hm {
                                if let s = hv as? String, (s.hasPrefix("#S") || s.hasPrefix("#C")) {
                                    let sv = signalString(s)
                                    if !sv.isEmpty { extraHeaders[hk] = sv }
                                } else if let s = hv as? String {
                                    extraHeaders[hk] = resolveText(s, item: item)
                                } else {
                                    extraHeaders[hk] = stringifyValue(hv)
                                }
                            }
                        }
                    }
                }
            }
            var acceptStatuses: Set<Int> = []
            var apiProtoFlag = false
            var apiProtoSet = false
            var apiMultipart = false
            var apiRespMode = ""
            var srvProtoFlag = false
            var srvOn401Act: String? = nil
            var srvAuthProp: String? = nil
            if let srvRef = apiNode["srv_ref"] as? String,
               let srvNode = nodeMap[srvRef],
               (srvNode["node_type"] as? String) == "srv",
               (srvNode["protocol"] as? String)?.uppercased() == "REMOTE" {
                srvAuthProp = getSrvProp(srvNode, "auth")
                if let srvProps = srvNode["props"] as? [[String: Any]] {
                    for p in srvProps {
                        let pk = p["key"] as? String ?? ""
                        if pk == "proto", let b = p["value"] as? Bool {
                            srvProtoFlag = b
                        } else if (pk == "on_401" || pk == "refresh"), let actStr = p["value"] as? String, actStr.hasPrefix("#ACT") {
                            srvOn401Act = actStr
                        }
                    }
                }
            }
            if let apiProps = apiNode["props"] as? [[String: Any]] {
                for p in apiProps {
                    let pk = p["key"] as? String ?? ""
                    if pk == "headers", let hm = p["value"] as? [String: Any] {
                        for (hk, hv) in hm {
                            if let s = hv as? String, (s.hasPrefix("#S") || s.hasPrefix("#C")) {
                                let sv = signalString(s)
                                if !sv.isEmpty { extraHeaders[hk] = sv }
                            } else if let s = hv as? String {
                                extraHeaders[hk] = resolveText(s, item: item)
                            } else {
                                extraHeaders[hk] = stringifyValue(hv)
                            }
                        }
                    } else if pk == "accept_status", let arr = p["value"] as? [Any] {
                        for el in arr {
                            if let n = (el as? NSNumber)?.intValue {
                                acceptStatuses.insert(n)
                            }
                        }
                    } else if pk == "proto", let b = p["value"] as? Bool {
                        apiProtoSet = true
                        apiProtoFlag = b
                    } else if pk == "multipart", let b = p["value"] as? Bool {
                        apiMultipart = b
                    } else if pk == "response", let s = p["value"] as? String {
                        apiRespMode = s.lowercased()
                    }
                }
            }

            let payloadVal = evalExpr(act["payload"] as? [String: Any], res: nil, item: item, index: index)
            var remaining = (payloadVal as? [String: Any]) ?? [:]
            var resolvedPath = rawPath
            for (k, v) in remaining {
                let tokColon = ":" + k
                let tokBrace = "{\(k)}"
                if resolvedPath.contains(tokColon) || resolvedPath.contains(tokBrace) {
                    let enc = stringifyValue(v).addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? stringifyValue(v)
                    resolvedPath = resolvedPath.replacingOccurrences(of: tokColon, with: enc)
                        .replacingOccurrences(of: tokBrace, with: enc)
                    remaining.removeValue(forKey: k)
                }
            }

            var finalUrlStr = base + resolvedPath
            if (method == "GET" || method == "DELETE") && !remaining.isEmpty {
                var comps = URLComponents()
                comps.queryItems = remaining.compactMap { k, v in
                    if v is NSNull { return nil }
                    return URLQueryItem(name: k, value: stringifyValue(v))
                }
                if let q = comps.percentEncodedQuery, !q.isEmpty {
                    finalUrlStr += (finalUrlStr.contains("?") ? "&" : "?") + q
                }
            }

            guard let url = URL(string: finalUrlStr) else {
                triggerErr(ui: ui, events: events, item: item, index: index, fallback: "Invalid URL")
                return
            }

            if !apiMultipart {
                for (_, v) in remaining {
                    if let d = v as? [String: Any], d["bytes"] != nil, d["name"] != nil {
                        apiMultipart = true
                        break
                    }
                }
            }
            let isMultipart = apiMultipart
            let isProto = !isMultipart && (apiProtoSet ? apiProtoFlag : srvProtoFlag)
            let mpBoundary = "----AionBoundary\(Int(Date().timeIntervalSince1970 * 1000))"
            let reqBodyData: Data?
            if method == "GET" || method == "DELETE" {
                reqBodyData = nil
            } else if isMultipart {
                reqBodyData = buildMultipartBody(remaining, boundary: mpBoundary)
            } else if isProto {
                reqBodyData = encodeProtoMessage(remaining, fieldsRef: apiNode["input_fields"])
            } else {
                reqBodyData = try? JSONSerialization.data(withJSONObject: remaining)
            }

            func makeRequest(auth: String?) -> URLRequest {
                var r = URLRequest(url: url)
                r.httpMethod = method
                r.timeoutInterval = 8
                if isMultipart {
                    r.setValue("multipart/form-data; boundary=\(mpBoundary)", forHTTPHeaderField: "Content-Type")
                    r.setValue("application/json", forHTTPHeaderField: "Accept")
                } else if isProto {
                    r.setValue("application/x-protobuf", forHTTPHeaderField: "Content-Type")
                    r.setValue("application/x-protobuf", forHTTPHeaderField: "Accept")
                } else {
                    r.setValue("application/json", forHTTPHeaderField: "Content-Type")
                    r.setValue("application/json", forHTTPHeaderField: "Accept")
                }
                if let a = auth {
                    r.setValue(a, forHTTPHeaderField: "Authorization")
                }
                for (hk, hv) in extraHeaders {
                    r.setValue(hv, forHTTPHeaderField: hk)
                }
                r.httpBody = reqBodyData
                return r
            }

            let bindDict = act["bind"] as? [String: Any]
            let nextIdx = idx + 1
            func performTask(auth: String?, retried401: Bool) {
                let req = makeRequest(auth: auth)
                URLSession.shared.dataTask(with: req) { [weak self] data, response, error in
                    DispatchQueue.main.async {
                        guard let self = self else { return }
                        if let error = error {
                            let prevErr = self.currentErrObj
                            self.currentErrObj = ["status": 0, "body": [:], "message": error.localizedDescription]
                            self.triggerErr(ui: ui, events: events, item: item, index: index, fallback: error.localizedDescription)
                            self.currentErrObj = prevErr
                            return
                        }
                        let httpResp = response as? HTTPURLResponse
                        let status = httpResp?.statusCode ?? 500
                        if status == 401 && !retried401, let on401 = srvOn401Act,
                           let actNode = self.nodeMap[on401],
                           (actNode["node_type"] as? String) == "action",
                           let actList = actNode["actions"] as? [[String: Any]] {
                            let expanded = actList.flatMap { self.expandActionList($0, depth: 0) }
                            self.runActionChain(ui: ui, events: events, chain: expanded, startIdx: 0, item: item, index: index, allowLoading: false)
                            var newAuth = auth
                            if let ap = srvAuthProp, (ap.hasPrefix("#S") || ap.hasPrefix("#C")) {
                                let tok = self.signalString(ap)
                                if !tok.isEmpty { newAuth = "Bearer " + tok }
                            }
                            performTask(auth: newAuth, retried401: true)
                            return
                        }
                        let ct = (httpResp?.value(forHTTPHeaderField: "Content-Type") ?? "").lowercased()
                        let isBin = apiRespMode == "blob" || apiRespMode == "bytes"
                            || ct.contains("application/pdf") || ct.contains("application/xml")
                            || ct.contains("text/xml") || ct.contains("application/zip")
                            || ct.contains("text/csv") || ct.contains("application/octet-stream")
                            || ct.hasPrefix("image/")
                        var parsedRes: Any = [:]
                        if isProto && ct.contains("protobuf"), let data = data {
                            parsedRes = self.decodeProtoMessage(data, fieldsRef: apiNode["output"])
                        } else if status >= 200 && status < 300 && isBin, let data = data {
                            parsedRes = [
                                "bytes": data.map { Int($0) },
                                "mime": ct.split(separator: ";").first.map(String.init) ?? "application/octet-stream",
                                "name": "download"
                            ]
                        } else if let data = data, let json = try? JSONSerialization.jsonObject(with: data) {
                            parsedRes = json
                        }
                        let isAccepted = (status >= 200 && status < 300) || acceptStatuses.contains(status)
                        if !isAccepted {
                            let prevErr = self.currentErrObj
                            self.currentErrObj = ["status": status, "body": parsedRes, "message": "HTTP \(status)"]
                            self.triggerErr(ui: ui, events: events, item: item, index: index, fallback: "HTTP \(status)")
                            self.currentErrObj = prevErr
                            return
                        }
                        if let bind = bindDict,
                           let target = bind["signal"] as? String,
                           let expr = bind["value"] as? [String: Any] {
                            self.signals[target] = self.evalExpr(expr, res: parsedRes, item: item, index: index)
                            self.recomputeComputedSignals()
                            self.savePersistedSignals()
                        }
                        if nextIdx < chain.count {
                            self.runActionChain(ui: ui, events: events, chain: chain, startIdx: nextIdx, item: item, index: index, allowLoading: allowLoading)
                        }
                    }
                }.resume()
            }
            performTask(auth: authHeader, retried401: false)
            return
        }
    }

    private func isSqliteAlias(_ alias: String) -> Bool {
        guard !alias.isEmpty else { return false }
        if sqliteAliases.contains(alias) || sqliteDbs[alias] != nil { return true }
        if hasSqliteAliasesList { return false }
        return extServiceClasses[alias] == nil
    }

    private func extractExtMemberCall(_ expr: [String: Any]?) -> (alias: String, method: String, args: [[String: Any]])? {
        guard let kind = expr?["kind"] as? [String: Any],
              (kind["expr_kind"] as? String) == "call",
              let cv = kind["value"] as? [String: Any],
              let callee = cv["callee"] as? [String: Any],
              let ck = callee["kind"] as? [String: Any],
              (ck["expr_kind"] as? String) == "member",
              let mv = ck["value"] as? [String: Any],
              let obj = mv["object"] as? [String: Any],
              let ok = obj["kind"] as? [String: Any],
              (ok["expr_kind"] as? String) == "ident",
              let alias = ok["value"] as? String,
              let method = mv["field"] as? String else {
            return nil
        }
        let args = (cv["args"] as? [[String: Any]]) ?? []
        return (alias: alias, method: method, args: args)
    }

    private func dispatchExtServiceCall(
        ui: [String: Any],
        events: [[String: Any]],
        chain: [[String: Any]],
        idx: Int,
        targetSigId: String?,
        alias: String,
        method: String,
        evArgs: [Any],
        item: Any?,
        index: Int?,
        allowLoading: Bool
    ) {
        if allowLoading && events.contains(where: { ($0["event"] as? String) == "loading" }) {
            runNodeEvent(ui, eventName: "loading", item: item, index: index)
        }
        let clsName = extServiceClasses["\(alias).\(method)"] ?? extServiceClasses[alias]
        guard let resolvedCls = clsName, !resolvedCls.isEmpty else {
            triggerErr(ui: ui, events: events, item: item, index: index, fallback: "Client #EXT `\(alias)` has no iOS service class")
            return
        }
        let nextIdx = idx + 1
        AionExtRegistry.shared.invoke(
            className: resolvedCls,
            method: method,
            args: evArgs,
            clientEnv: clientEnv
        ) { [weak self] result in
            DispatchQueue.main.async {
                guard let self = self else { return }
                switch result {
                case .success(let val):
                    if let sigId = targetSigId, !sigId.isEmpty {
                        self.signals[sigId] = self.coerceSignalValue(sigId, val)
                        self.recomputeComputedSignals()
                        self.savePersistedSignals()
                    }
                    if nextIdx < chain.count {
                        self.runActionChain(ui: ui, events: events, chain: chain, startIdx: nextIdx, item: item, index: index, allowLoading: allowLoading)
                    }
                case .failure(let err):
                    self.triggerErr(ui: ui, events: events, item: item, index: index, fallback: "Error: \(err.localizedDescription)")
                }
            }
        }
    }

    private func getSrvProp(_ srvNode: [String: Any], _ key: String) -> String? {
        guard let props = srvNode["props"] as? [[String: Any]] else { return nil }
        for p in props where (p["key"] as? String) == key {
            if let vo = p["value"] as? [String: Any], let v = vo["value"] {
                return stringifyValue(v)
            }
            if let v = p["value"] {
                return stringifyValue(v)
            }
        }
        return nil
    }

    private func triggerErr(ui: [String: Any], events: [[String: Any]], item: Any?, index: Int?, fallback: String) {
        if events.contains(where: { ($0["event"] as? String) == "err" }) {
            runNodeEvent(ui, eventName: "err", item: item, index: index)
        } else {
            showToast(fallback)
        }
    }

    private func showToast(_ msg: String) {
        toastMessage = msg
        toastHistory.append(msg)
        guard Bundle.main.bundleIdentifier != nil else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 2.5) { [weak self] in
            if self?.toastMessage == msg {
                self?.toastMessage = nil
            }
        }
    }

    private var currentUpdateItem: Any? = nil
    private var localFrames: [[String: Any]] = []
    private var currentErrObj: Any? = nil

    private func evalExpr(_ expr: [String: Any]?, res: Any?, item: Any?, index: Int?) -> Any {
        guard let expr = expr, let kind = expr["kind"] as? [String: Any] else { return "" }
        let ek = kind["expr_kind"] as? String ?? ""
        switch ek {
        case "int", "float", "str", "bool":
            return kind["value"] ?? ""
        case "node_ref":
            if let refId = kind["value"] as? String {
                return signals[refId] ?? ""
            }
            return ""
        case "ident":
            let name = kind["value"] as? String ?? ""
            for frame in localFrames.reversed() {
                if let v = frame[name] { return v }
            }
            if name == "res" { return res ?? [:] }
            if name == "item" { return item ?? [:] }
            if name == "index" { return index ?? 0 }
            if name == "cur" { return currentUpdateItem ?? [:] }
            if name == "err" { return currentErrObj ?? [:] }
            return name
        case "member":
            if let val = kind["value"] as? [String: Any],
               let field = val["field"] as? String {
                if let objExpr = val["object"] as? [String: Any],
                   let objKind = objExpr["kind"] as? [String: Any],
                   (objKind["expr_kind"] as? String) == "node_ref",
                   let nid = objKind["value"] as? String,
                   nid.hasPrefix("#E"), !nid.hasPrefix("#EXT"), nid.count >= 3 {
                    return field
                }
                if let obj = evalExpr(val["object"] as? [String: Any], res: res, item: item, index: index) as? [String: Any] {
                    return obj[field] ?? ""
                }
            }
            return ""
        case "object":
            var out: [String: Any] = [:]
            if let pairs = kind["value"] as? [[Any]] {
                for pair in pairs where pair.count == 2 {
                    if let k = pair[0] as? String, let v = pair[1] as? [String: Any] {
                        out[k] = evalExpr(v, res: res, item: item, index: index)
                    }
                }
            }
            return out
        case "list":
            let items = (kind["value"] as? [[String: Any]]) ?? []
            return items.map { evalExpr($0, res: res, item: item, index: index) }
        case "call":
            if let cv = kind["value"] as? [String: Any],
               let callee = cv["callee"] as? [String: Any],
               let ck = callee["kind"] as? [String: Any] {
                let rawArgs = (cv["args"] as? [[String: Any]]) ?? []
                let evArgs = rawArgs.map { evalExpr($0, res: res, item: item, index: index) }
                if (ck["expr_kind"] as? String) == "member",
                   let mv = ck["value"] as? [String: Any],
                   let obj = mv["object"] as? [String: Any],
                   let ok = obj["kind"] as? [String: Any],
                   let alias = ok["value"] as? String,
                   let method = mv["field"] as? String {
                    return invokeSqlite(alias: alias, method: method, evArgs: evArgs)
                }
                let cn = ck["value"] as? String ?? ""
                if cn == "UID" { return UUID().uuidString }
                if cn == "NOW" { return Date().timeIntervalSince1970 * 1000.0 }
                if cn == "FMT_TIME" {
                    let s = max(0, Int((evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0))
                    let h = s / 3600, m = (s % 3600) / 60, r = s % 60
                    return h > 0 ? String(format: "%02d:%02d:%02d", h, m, r) : String(format: "%02d:%02d", m, r)
                }
                if cn == "FMT_MONEY" {
                    let amt = (evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0
                    let sym = evArgs.count > 1 ? stringifyValue(evArgs[1]) : "$"
                    let nf = NumberFormatter()
                    nf.locale = Locale(identifier: "en_US")
                    nf.numberStyle = .decimal
                    nf.minimumFractionDigits = 2
                    nf.maximumFractionDigits = 2
                    return sym + (nf.string(from: NSNumber(value: amt)) ?? String(format: "%.2f", amt))
                }
                if cn == "SUM" {
                    let arr = (evArgs.first as? [Any]) ?? []
                    let fld = evArgs.count > 1 ? stringifyValue(evArgs[1]) : nil
                    var total = 0.0
                    for el in arr {
                        let v: Any? = (fld != nil && el is [String: Any]) ? (el as? [String: Any])?[fld!] : el
                        total += (v as? NSNumber)?.doubleValue ?? Double("\(v ?? 0)") ?? 0
                    }
                    return total
                }
                if cn == "SUM_WHERE" {
                    let arr = (evArgs.first as? [Any]) ?? []
                    let sf = evArgs.count > 1 ? stringifyValue(evArgs[1]) : ""
                    let wf = evArgs.count > 2 ? stringifyValue(evArgs[2]) : ""
                    let mv = evArgs.count > 3 ? stringifyValue(evArgs[3]) : ""
                    var total = 0.0
                    for el in arr {
                        if let dict = el as? [String: Any], let wv = dict[wf], stringifyValue(wv) == mv {
                            let v = dict[sf]
                            total += (v as? NSNumber)?.doubleValue ?? Double("\(v ?? 0)") ?? 0
                        }
                    }
                    return total
                }
                if cn == "COUNT" {
                    return (evArgs.first as? [Any])?.count ?? 0
                }
                if cn == "COUNT_WHERE" {
                    let arr = (evArgs.first as? [Any]) ?? []
                    let wf = evArgs.count > 1 ? stringifyValue(evArgs[1]) : ""
                    let mv = evArgs.count > 2 ? stringifyValue(evArgs[2]) : ""
                    var count = 0
                    for el in arr {
                        if let dict = el as? [String: Any], let wv = dict[wf], stringifyValue(wv) == mv {
                            count += 1
                        }
                    }
                    return count
                }
                if cn == "MIN" {
                    let a = (evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0
                    let b = evArgs.count > 1 ? ((evArgs[1] as? NSNumber)?.doubleValue ?? Double("\(evArgs[1])") ?? 0) : 0
                    return min(a, b)
                }
                if cn == "MAX" {
                    let a = (evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0
                    let b = evArgs.count > 1 ? ((evArgs[1] as? NSNumber)?.doubleValue ?? Double("\(evArgs[1])") ?? 0) : 0
                    return max(a, b)
                }
                if cn == "CLAMP" {
                    let v = (evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0
                    let lo = evArgs.count > 1 ? ((evArgs[1] as? NSNumber)?.doubleValue ?? Double("\(evArgs[1])") ?? 0) : 0
                    let hi = evArgs.count > 2 ? ((evArgs[2] as? NSNumber)?.doubleValue ?? Double("\(evArgs[2])") ?? lo) : lo
                    return min(max(v, min(lo, hi)), max(lo, hi))
                }
                if cn == "CANVAS_TO_PNG" {
                    let rawArg = (rawArgs.first?["kind"] as? [String: Any])
                    let targetId = ((rawArg?["expr_kind"] as? String) == "node_ref")
                        ? (rawArg?["value"] as? String ?? "")
                        : stringifyValue(evArgs.first ?? "")
                    return aionCanvasToPng(targetId)
                }
                if cn == "PICK_FILE" {
                    return ["name": "", "mime": "application/octet-stream", "bytes": [Int]()] as [String: Any]
                }
                if cn == "PICK_FILES" {
                    return [[String: Any]]()
                }
                if cn == "MAP_GET" {
                    let key = evArgs.count > 1 ? stringifyValue(evArgs[1]) : ""
                    let def: Any = evArgs.count > 2 ? evArgs[2] : ""
                    if let dict = evArgs.first as? [String: Any], let found = dict[key] {
                        return found
                    }
                    return def
                }
                if cn == "FILTER" {
                    let arr = (evArgs.first as? [Any]) ?? []
                    let wf = evArgs.count > 1 ? stringifyValue(evArgs[1]) : ""
                    let mv = evArgs.count > 2 ? stringifyValue(evArgs[2]) : ""
                    return arr.filter { el in
                        if let dict = el as? [String: Any], let wv = dict[wf] { return stringifyValue(wv) == mv }
                        return false
                    }
                }
                if cn == "FIND" {
                    let arr = (evArgs.first as? [Any]) ?? []
                    let wf = evArgs.count > 1 ? stringifyValue(evArgs[1]) : ""
                    let mv = evArgs.count > 2 ? stringifyValue(evArgs[2]) : ""
                    for el in arr {
                        if let dict = el as? [String: Any], let wv = dict[wf], stringifyValue(wv) == mv {
                            return el
                        }
                    }
                    return NSNull()
                }
                if cn == "AT" {
                    let arr = (evArgs.first as? [Any]) ?? []
                    let idx = evArgs.count > 1 ? ((evArgs[1] as? NSNumber)?.intValue ?? Int(stringifyValue(evArgs[1])) ?? -1) : -1
                    if idx >= 0 && idx < arr.count {
                        return arr[idx]
                    }
                    return NSNull()
                }
                if cn == "FILTER_CONTAINS" {
                    let arr = (evArgs.first as? [Any]) ?? []
                    let fld = evArgs.count > 1 ? stringifyValue(evArgs[1]) : ""
                    let q = (evArgs.count > 2 ? stringifyValue(evArgs[2]) : "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                    if q.isEmpty { return arr }
                    return arr.filter { el in
                        let val: Any = (el as? [String: Any])?[fld] ?? el
                        return stringifyValue(val).lowercased().contains(q)
                    }
                }
                if cn == "SORT_BY" {
                    let arr = (evArgs.first as? [Any]) ?? []
                    let fld = evArgs.count > 1 ? stringifyValue(evArgs[1]) : ""
                    let desc = (evArgs.count > 2 ? stringifyValue(evArgs[2]) : "asc").lowercased() == "desc"
                    return arr.sorted { a, b in
                        let av: Any = (a as? [String: Any])?[fld] ?? a
                        let bv: Any = (b as? [String: Any])?[fld] ?? b
                        let ord: Bool
                        if let an = (av as? NSNumber)?.doubleValue, let bn = (bv as? NSNumber)?.doubleValue {
                            ord = desc ? (an > bn) : (an < bn)
                        } else {
                            let as_ = stringifyValue(av), bs_ = stringifyValue(bv)
                            ord = desc ? (as_ > bs_) : (as_ < bs_)
                        }
                        return ord
                    }
                }
                if cn == "ABS" { return abs((evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0) }
                if cn == "FLOOR" { return floor((evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0) }
                if cn == "CEIL" { return ceil((evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0) }
                if cn == "SQRT" { return sqrt((evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0) }
                if cn == "POW" {
                    let a = (evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0
                    let b = evArgs.count > 1 ? ((evArgs[1] as? NSNumber)?.doubleValue ?? Double("\(evArgs[1])") ?? 0) : 0
                    return pow(a, b)
                }
                if cn == "HYPOT" {
                    let a = (evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0
                    let b = evArgs.count > 1 ? ((evArgs[1] as? NSNumber)?.doubleValue ?? Double("\(evArgs[1])") ?? 0) : 0
                    return hypot(a, b)
                }
                if cn == "SIN" { return sin((evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0) }
                if cn == "COS" { return cos((evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0) }
                if cn == "TAN" { return tan((evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0) }
                if cn == "ASIN" { return asin((evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0) }
                if cn == "ACOS" { return acos((evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0) }
                if cn == "ATAN" { return atan((evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0) }
                if cn == "ATAN2" {
                    let y = (evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0
                    let x = evArgs.count > 1 ? ((evArgs[1] as? NSNumber)?.doubleValue ?? Double("\(evArgs[1])") ?? 0) : 0
                    return atan2(y, x)
                }
                if cn == "LN" { return log((evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0) }
                if cn == "LOG10" { return log10((evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0) }
                if cn == "EXP" { return exp((evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0) }
                if cn == "LERP" {
                    let a = (evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0
                    let b = evArgs.count > 1 ? ((evArgs[1] as? NSNumber)?.doubleValue ?? Double("\(evArgs[1])") ?? 0) : 0
                    let t = evArgs.count > 2 ? ((evArgs[2] as? NSNumber)?.doubleValue ?? Double("\(evArgs[2])") ?? 0) : 0
                    return a + (b - a) * t
                }
                if cn == "SIGN" {
                    let x = (evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0
                    return x > 0 ? 1.0 : (x < 0 ? -1.0 : 0.0)
                }
                if cn == "RAD" { return ((evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0) * Double.pi / 180.0 }
                if cn == "DEG" { return ((evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0) * 180.0 / Double.pi }
                if cn == "PI" { return Double.pi }
                if cn == "AVG" {
                    let arr = evArgs.first as? [Any] ?? []
                    if arr.isEmpty { return 0.0 }
                    let fld = evArgs.count > 1 ? stringifyValue(evArgs[1]) : nil
                    var tot = 0.0
                    for it in arr {
                        let raw = (fld != nil && it is [String: Any]) ? (it as! [String: Any])[fld!] : it
                        tot += (raw as? NSNumber)?.doubleValue ?? Double("\(raw ?? 0)") ?? 0
                    }
                    return tot / Double(arr.count)
                }
                if cn == "STARTS_WITH" { return stringifyValue(evArgs.first ?? "").hasPrefix(stringifyValue(evArgs.count > 1 ? evArgs[1] : "")) }
                if cn == "ENDS_WITH" { return stringifyValue(evArgs.first ?? "").hasSuffix(stringifyValue(evArgs.count > 1 ? evArgs[1] : "")) }
                if cn == "SUBSTR" {
                    let chars = Array(stringifyValue(evArgs.first ?? ""))
                    var s = Int((evArgs.count > 1 ? (evArgs[1] as? NSNumber)?.doubleValue : 0) ?? 0)
                    if s < 0 { s = max(0, chars.count + s) }
                    s = min(s, chars.count)
                    let len = evArgs.count > 2 ? max(0, Int((evArgs[2] as? NSNumber)?.doubleValue ?? 0)) : (chars.count - s)
                    return String(chars[s..<min(chars.count, s + len)])
                }
                if cn == "PAD_LEFT" || cn == "PAD_RIGHT" {
                    let s = stringifyValue(evArgs.first ?? "")
                    let w = max(0, Int((evArgs.count > 1 ? (evArgs[1] as? NSNumber)?.doubleValue : 0) ?? 0))
                    let ch = (evArgs.count > 2 ? stringifyValue(evArgs[2]).first : nil) ?? Character(" ")
                    if s.count >= w { return s }
                    let pad = String(repeating: ch, count: w - s.count)
                    return cn == "PAD_LEFT" ? (pad + s) : (s + pad)
                }
                if cn == "URL_ENCODE" { return stringifyValue(evArgs.first ?? "").addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? "" }
                if cn == "URL_DECODE" { return stringifyValue(evArgs.first ?? "").replacingOccurrences(of: "+", with: " ").removingPercentEncoding ?? stringifyValue(evArgs.first ?? "") }
                if cn == "BASE64_ENCODE" { return Data(stringifyValue(evArgs.first ?? "").utf8).base64EncodedString() }
                if cn == "BASE64_DECODE" { return Data(base64Encoded: stringifyValue(evArgs.first ?? "").trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { String(data: $0, encoding: .utf8) } ?? "" }
                if cn == "SLICE" {
                    let arr = evArgs.first as? [Any] ?? []
                    var s = Int((evArgs.count > 1 ? (evArgs[1] as? NSNumber)?.doubleValue : 0) ?? 0)
                    var e = evArgs.count > 2 ? Int((evArgs[2] as? NSNumber)?.doubleValue ?? Double(arr.count)) : arr.count
                    if s < 0 { s = max(0, arr.count + s) }
                    if e < 0 { e = max(0, arr.count + e) }
                    s = min(s, arr.count); e = min(arr.count, max(s, e))
                    return Array(arr[s..<e])
                }
                if cn == "REVERSE" { return Array((evArgs.first as? [Any] ?? []).reversed()) }
                if cn == "UNIQUE" {
                    let arr = evArgs.first as? [Any] ?? []
                    let fld = evArgs.count > 1 ? stringifyValue(evArgs[1]) : nil
                    var seen = Set<String>(); var out: [Any] = []
                    for it in arr {
                        let k = (fld != nil && it is [String: Any]) ? stringifyValue((it as! [String: Any])[fld!] ?? "") : stringifyValue(it)
                        if seen.insert(k).inserted { out.append(it) }
                    }
                    return out
                }
                if cn == "PLUCK" {
                    let arr = evArgs.first as? [Any] ?? []
                    let fld = evArgs.count > 1 ? stringifyValue(evArgs[1]) : ""
                    return arr.map { ($0 as? [String: Any])?[fld] ?? NSNull() }
                }
                if cn == "GROUP_BY" {
                    let arr = evArgs.first as? [Any] ?? []
                    let fld = evArgs.count > 1 ? stringifyValue(evArgs[1]) : ""
                    var out: [String: [Any]] = [:]
                    for it in arr {
                        let k = (it as? [String: Any]).map { stringifyValue($0[fld] ?? "") } ?? stringifyValue(it)
                        out[k, default: []].append(it)
                    }
                    return out
                }
                if cn == "KEYS" { return Array((evArgs.first as? [String: Any] ?? [:]).keys).sorted() }
                if cn == "MERGE" {
                    var out = (evArgs.first as? [String: Any]) ?? [:]
                    if let m2 = (evArgs.count > 1 ? evArgs[1] as? [String: Any] : nil) {
                        for (k, v) in m2 { out[k] = v }
                    }
                    return out
                }
                if cn == "DATE_PARSE" {
                    let raw = stringifyValue(evArgs.first ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                    if let n = Double(raw) { return n }
                    let f = ISO8601DateFormatter()
                    f.formatOptions = [.withInternetDateTime]
                    let norm = raw.contains("T") ? (raw.hasSuffix("Z") ? raw : raw + "Z") : (raw + "T00:00:00Z")
                    return (f.date(from: norm)?.timeIntervalSince1970 ?? 0) * 1000.0
                }
                if cn == "DATE_ADD" {
                    let ts = (evArgs.first as? NSNumber)?.doubleValue ?? 0
                    let amt = Int((evArgs.count > 1 ? (evArgs[1] as? NSNumber)?.doubleValue : 0) ?? 0)
                    let u = (evArgs.count > 2 ? stringifyValue(evArgs[2]) : "days").lowercased()
                    if u.hasPrefix("ms") { return ts + Double(amt) }
                    if u.hasPrefix("s") { return ts + Double(amt) * 1000.0 }
                    if u == "m" || u.hasPrefix("min") { return ts + Double(amt) * 60000.0 }
                    if u.hasPrefix("h") { return ts + Double(amt) * 3600000.0 }
                    if u.hasPrefix("d") { return ts + Double(amt) * 86400000.0 }
                    if u.hasPrefix("w") { return ts + Double(amt) * 604800000.0 }
                    var cal = Calendar(identifier: .gregorian); cal.timeZone = TimeZone(secondsFromGMT: 0)!
                    let dt = Date(timeIntervalSince1970: ts / 1000.0)
                    let comp: Calendar.Component = u.hasPrefix("y") ? .year : .month
                    return (cal.date(byAdding: comp, value: amt, to: dt)?.timeIntervalSince1970 ?? (ts / 1000.0)) * 1000.0
                }
                if cn == "DATE_DIFF" {
                    let diff = ((evArgs.first as? NSNumber)?.doubleValue ?? 0) - ((evArgs.count > 1 ? (evArgs[1] as? NSNumber)?.doubleValue : 0) ?? 0)
                    let u = (evArgs.count > 2 ? stringifyValue(evArgs[2]) : "days").lowercased()
                    if u.hasPrefix("ms") { return diff }
                    if u.hasPrefix("s") { return diff / 1000.0 }
                    if u == "m" || u.hasPrefix("min") { return diff / 60000.0 }
                    if u.hasPrefix("h") { return diff / 3600000.0 }
                    if u.hasPrefix("w") { return diff / 604800000.0 }
                    return diff / 86400000.0
                }
                if cn == "DATE_PARTS" {
                    let ts = (evArgs.first as? NSNumber)?.doubleValue ?? 0
                    var cal = Calendar(identifier: .gregorian); cal.timeZone = TimeZone(secondsFromGMT: 0)!
                    let c = cal.dateComponents([.year, .month, .day, .hour, .minute, .second, .weekday], from: Date(timeIntervalSince1970: ts / 1000.0))
                    return ["year": c.year ?? 1970, "month": c.month ?? 1, "day": c.day ?? 1, "hour": c.hour ?? 0, "minute": c.minute ?? 0, "second": c.second ?? 0, "weekday": ((c.weekday ?? 1) - 1)]
                }
                if cn == "RAND" { return Double.random(in: 0.0..<1.0) }
                if cn == "RAND_INT" {
                    let a = Int((evArgs.first as? NSNumber)?.doubleValue ?? 0)
                    let b = Int((evArgs.count > 1 ? (evArgs[1] as? NSNumber)?.doubleValue : 100) ?? 100)
                    return Int.random(in: min(a, b)...max(a, b))
                }
                if cn == "TO_INT" { return Int((evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0) }
                if cn == "TO_FLOAT" { return (evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0 }
                if cn == "TO_STR" { return evArgs.first.map { stringifyValue($0) } ?? "" }
                if cn == "TRIM" { return (evArgs.first.map { stringifyValue($0) } ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }
                if cn == "LOWER" { return (evArgs.first.map { stringifyValue($0) } ?? "").lowercased() }
                if cn == "UPPER" { return (evArgs.first.map { stringifyValue($0) } ?? "").uppercased() }
                if cn == "LEN" {
                    if let arr = evArgs.first as? [Any] { return arr.count }
                    if let dict = evArgs.first as? [String: Any] { return dict.count }
                    return (evArgs.first.map { stringifyValue($0) } ?? "").count
                }
                if cn == "CONTAINS" {
                    let n = evArgs.count > 1 ? stringifyValue(evArgs[1]) : ""
                    if let arr = evArgs.first as? [Any] { return arr.contains { stringifyValue($0) == n } }
                    if let dict = evArgs.first as? [String: Any] { return dict[n] != nil }
                    return (evArgs.first.map { stringifyValue($0) } ?? "").contains(n)
                }
                if cn == "ROUND" {
                    let v = (evArgs.first as? NSNumber)?.doubleValue ?? Double("\(evArgs.first ?? 0)") ?? 0
                    let dec = evArgs.count > 1 ? Int((evArgs[1] as? NSNumber)?.doubleValue ?? 0) : 0
                    let f = pow(10.0, Double(dec))
                    return (v * f).rounded() / f
                }
                if cn == "FMT_DATE" {
                    let raw = evArgs.first.map { stringifyValue($0) } ?? ""
                    let fmt = evArgs.count > 1 ? stringifyValue(evArgs[1]) : "YYYY-MM-DD HH:mm"
                    return aionFmtDate(raw, fmt)
                }
                if cn == "CLIPBOARD" {
                    UIPasteboard.general.string = evArgs.first.map { stringifyValue($0) } ?? ""
                    return ""
                }
            }
            return ""
        case "null":
            return NSNull()
        case "not":
            return !truthy(evalExpr(kind["value"] as? [String: Any], res: res, item: item, index: index))
        case "ternary":
            if let tv = kind["value"] as? [String: Any] {
                if truthy(evalExpr(tv["cond"] as? [String: Any], res: res, item: item, index: index)) {
                    return evalExpr(tv["then_expr"] as? [String: Any], res: res, item: item, index: index)
                } else {
                    return evalExpr(tv["else_expr"] as? [String: Any], res: res, item: item, index: index)
                }
            }
            return ""
        case "binary":
            if let val = kind["value"] as? [String: Any] {
                let op = val["op"] as? String ?? ""
                if op == "Coalesce" {
                    let l = evalExpr(val["left"] as? [String: Any], res: res, item: item, index: index)
                    if !(l is NSNull) && !((l as? String) == "" && ((val["left"] as? [String: Any])?["kind"] as? [String: Any])?["expr_kind"] as? String == "null") {
                        return l
                    }
                    return evalExpr(val["right"] as? [String: Any], res: res, item: item, index: index)
                }
                let l = evalExpr(val["left"] as? [String: Any], res: res, item: item, index: index)
                let r = evalExpr(val["right"] as? [String: Any], res: res, item: item, index: index)
                let ln = (l as? NSNumber)?.doubleValue ?? Double("\(l)") ?? 0
                let rn = (r as? NSNumber)?.doubleValue ?? Double("\(r)") ?? 0
                switch op {
                case "Add":
                    if l is String || r is String { return "\(stringifyValue(l))\(stringifyValue(r))" }
                    return numOut(ln + rn, l, r)
                case "Sub": return numOut(ln - rn, l, r)
                case "Mul": return numOut(ln * rn, l, r)
                case "Div": return rn != 0 ? numOut(ln / rn, l, r) : 0
                case "Eq":
                    if let lb = isStrictBool(l), let rb = isStrictBool(r) { return lb == rb }
                    if isStrictBool(l) == nil, isStrictBool(r) == nil, l is NSNumber, r is NSNumber { return ln == rn }
                    return stringifyValue(l) == stringifyValue(r)
                case "Ne":
                    if let lb = isStrictBool(l), let rb = isStrictBool(r) { return lb != rb }
                    if isStrictBool(l) == nil, isStrictBool(r) == nil, l is NSNumber, r is NSNumber { return ln != rn }
                    return stringifyValue(l) != stringifyValue(r)
                case "Lt": return ln < rn
                case "Le": return ln <= rn
                case "Gt": return ln > rn
                case "Ge": return ln >= rn
                case "And": return truthy(l) && truthy(r)
                case "Or": return truthy(l) || truthy(r)
                default: return 0
                }
            }
            return ""
        default:
            return ""
        }
    }

    private func aionFmtDate(_ raw: String, _ fmt: String) -> String {
        let s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if s.isEmpty { return "" }
        let pattern = fmt.isEmpty ? "YYYY-MM-DD HH:mm" : fmt
        if let rx = try? NSRegularExpression(pattern: "^(\\d{4})-(\\d{2})-(\\d{2})(?:[T ](\\d{2}):(\\d{2})(?::(\\d{2}))?)?") {
            let ns = s as NSString
            if let m = rx.firstMatch(in: s, range: NSRange(location: 0, length: ns.length)) {
                let g = { (i: Int, def: String) -> String in
                    let r = m.range(at: i)
                    return r.location != NSNotFound ? ns.substring(with: r) : def
                }
                return pattern
                    .replacingOccurrences(of: "YYYY", with: g(1, "0000"))
                    .replacingOccurrences(of: "MM", with: g(2, "01"))
                    .replacingOccurrences(of: "DD", with: g(3, "01"))
                    .replacingOccurrences(of: "HH", with: g(4, "00"))
                    .replacingOccurrences(of: "mm", with: g(5, "00"))
                    .replacingOccurrences(of: "ss", with: g(6, "00"))
            }
        }
        guard let ms = Double(s) else { return s }
        let d = Date(timeIntervalSince1970: ms / 1000.0)
        let outFmt = DateFormatter()
        outFmt.locale = Locale(identifier: "en_US_POSIX")
        outFmt.timeZone = TimeZone(secondsFromGMT: 0)
        outFmt.dateFormat = pattern.replacingOccurrences(of: "YYYY", with: "yyyy").replacingOccurrences(of: "DD", with: "dd")
        return outFmt.string(from: d)
    }

    func uiArgObj(_ args: [[String: Any]], _ key: String?, _ posIdx: Int) -> [String: Any]? {
        if let key = key, !key.isEmpty {
            for a in args where (a["arg_kind"] as? String) == "named" {
                if let nv = a["value"] as? [String: Any],
                   (nv["key"] as? String) == key,
                   let inner = nv["value"] as? [String: Any] {
                    return inner
                }
            }
        }
        if posIdx >= 0 {
            var pi = 0
            for a in args {
                if (a["arg_kind"] as? String) == "named" { continue }
                if pi == posIdx {
                    if (a["arg_kind"] as? String) == "default" { return nil }
                    return a
                }
                pi += 1
            }
        }
        return nil
    }

    func uiFloat(_ args: [[String: Any]], _ key: String?, _ posIdx: Int, _ def: CGFloat) -> CGFloat {
        guard let a = uiArgObj(args, key, posIdx), let n = a["value"] as? NSNumber else { return def }
        return CGFloat(n.doubleValue)
    }

    func uiStringOpt(_ args: [[String: Any]], _ key: String?, _ posIdx: Int) -> String? {
        guard let a = uiArgObj(args, key, posIdx), let v = a["value"], !(v is NSNull) else { return nil }
        return stringifyValue(v)
    }

    func uiString(_ args: [[String: Any]], _ key: String?, _ posIdx: Int, _ def: String) -> String {
        uiStringOpt(args, key, posIdx) ?? def
    }

    func hasUiFlag(_ args: [[String: Any]], _ name: String) -> Bool {
        for a in args {
            let ak = a["arg_kind"] as? String ?? ""
            if ak == "ident", (a["value"] as? String) == name { return true }
            if ak == "named",
               let nv = a["value"] as? [String: Any],
               (nv["key"] as? String) == name {
                guard let inner = nv["value"] as? [String: Any] else { return true }
                let iak = inner["arg_kind"] as? String ?? ""
                if iak == "bool" { return truthy(inner["value"]) }
                if iak == "ident" {
                    let s = inner["value"] as? String ?? ""
                    return s == "true" || s == "on"
                }
                if iak == "int" { return ((inner["value"] as? NSNumber)?.intValue ?? 0) != 0 }
                return true
            }
        }
        return false
    }

    func argFloat(_ args: [[String: Any]], _ idx: Int, _ def: CGFloat) -> CGFloat {
        uiFloat(args, nil, idx, def)
    }

    func argString(_ args: [[String: Any]], _ idx: Int, _ def: String) -> String {
        uiString(args, nil, idx, def)
    }

    func argStringOpt(_ args: [[String: Any]], _ idx: Int) -> String? {
        uiStringOpt(args, nil, idx)
    }

    private func stringifyValue(_ v: Any) -> String {
        if v is NSNull { return "" }
        if let s = v as? String { return s }
        if let b = isStrictBool(v) { return b ? "true" : "false" }
        if let n = v as? NSNumber {
            let d = n.doubleValue
            if CFNumberIsFloatType(n), d == d.rounded(), !d.isInfinite, abs(d) < 9e15 {
                return String(Int64(d))
            }
            return n.stringValue
        }
        return "\(v)"
    }
}

struct AionStageView: View {
    @ObservedObject var store: AionStore

    var body: some View {
        ZStack {
            Color(aionHex: store.resolveColor(store.rootBgHex, "#F8FAFC"))
                .ignoresSafeArea()

            if let err = store.loadError {
                Text(err)
                    .foregroundColor(.red)
                    .padding()
            } else {
                GeometryReader { geo in
                    let scaleX = geo.size.width / max(1, store.viewportWidth)
                    let scaleY = geo.size.height / max(1, store.viewportHeight)
                    let scale = min(scaleX, scaleY)

                    ZStack(alignment: .topLeading) {
                        ForEach(store.paintOrder, id: \.self) { id in
                            if store.isNodeVisible(id),
                               let box = store.boxes[id],
                               let ui = store.nodeMap[id],
                               (ui["node_type"] as? String) == "ui" {
                                AionNodeView(store: store, ui: ui, scale: scale)
                                    .frame(width: box.width * scaleX, height: box.height * scaleY)
                                    .position(
                                        x: (box.x + box.width / 2) * scaleX,
                                        y: (box.y + box.height / 2) * scaleY
                                    )
                            }
                        }
                    }
                }
            }

            if let toast = store.toastMessage {
                VStack {
                    Spacer()
                    Text(toast)
                        .font(.system(size: 14, weight: .medium))
                        .foregroundColor(.white)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 10)
                        .background(Color.black.opacity(0.85))
                        .cornerRadius(10)
                        .padding(.bottom, 28)
                }
                .transition(.opacity)
            }
        }
        .onOpenURL { url in
            store.handleDeepLink(url)
        }
    }
}

struct AionInputView: View {
    let radius: CGFloat
    let bg: String
    let borderHex: String
    let focusBorderHex: String
    let textCol: String
    let phCol: String
    let placeholder: String
    let floatLabel: String?
    let inpType: String
    let multiline: Bool
    let scale: CGFloat
    let binding: Binding<String>
    @FocusState private var isFocused: Bool

    var body: some View {
        let floated = isFocused || !binding.wrappedValue.isEmpty
        ZStack(alignment: multiline ? .topLeading : .leading) {
            Group {
                if multiline {
                    TextField(placeholder, text: binding, axis: .vertical)
                        .lineLimit(1...6)
                } else if inpType == "password" {
                    SecureField(placeholder, text: binding)
                } else if inpType == "email" {
                    TextField(placeholder, text: binding)
                        .keyboardType(.emailAddress)
                        .textInputAutocapitalization(.never)
                } else if inpType == "number" {
                    TextField(placeholder, text: binding)
                        .keyboardType(.decimalPad)
                } else {
                    TextField(placeholder, text: binding)
                }
            }
            .focused($isFocused)
            .font(.system(size: 14 * scale))
            .foregroundColor(Color(aionHex: textCol))
            .padding(.horizontal, 12 * scale)
            .padding(.vertical, multiline ? 10 * scale : 0)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: multiline ? .topLeading : .leading)
            .background(
                RoundedRectangle(cornerRadius: radius)
                    .fill(Color(aionHex: bg))
                    .overlay(
                        RoundedRectangle(cornerRadius: radius)
                            .stroke(
                                Color(aionHex: isFocused ? focusBorderHex : borderHex),
                                lineWidth: isFocused ? max(1.5, 2 * scale) : max(1, 1.5 * scale)
                            )
                    )
            )
            if let lbl = floatLabel, !lbl.isEmpty {
                Text(lbl)
                    .font(.system(size: (floated ? 11 : 14) * scale, weight: floated ? .semibold : .regular))
                    .foregroundColor(Color(aionHex: isFocused ? focusBorderHex : phCol))
                    .padding(.horizontal, 4 * scale)
                    .background(floated ? Color(aionHex: bg) : Color.clear)
                    .offset(
                        x: 10 * scale,
                        y: floated ? (multiline ? -7 * scale : -22 * scale) : (multiline ? 10 * scale : 0)
                    )
                    .allowsHitTesting(false)
                    .animation(.easeOut(duration: 0.16), value: floated)
            }
        }
    }
}

struct AionChartView: View {
    let chartType: String
    let items: [[String: Any]]
    let bgHex: String
    let accentHex: String
    let title: String?
    let showGrid: Bool
    let donut: Bool
    let ticks: Int
    let barRadius: CGFloat
    let dotRadius: CGFloat
    let scale: CGFloat
    var gaugeValue: Double = 0
    var gaugeMax: Double = 100
    var trackHex: String = "#E2E8F0"
    var showTitle: Bool = true
    var showLabels: Bool = true
    var showValues: Bool = true
    var showAxes: Bool = true
    var labelColor: String = "#64748B"
    var labelSize: CGFloat = 10
    private let palette = ["#2563EB", "#10B981", "#F59E0B", "#EF4444", "#8B5CF6", "#06B6D4", "#EC4899"]

    var body: some View {
        ZStack(alignment: .topLeading) {
            RoundedRectangle(cornerRadius: 12 * scale)
                .fill(Color(aionHex: bgHex))
            Canvas { ctx, size in
                let cw = size.width, ch = size.height
                guard cw > 20, ch > 20 else { return }
                let padT: CGFloat = (title?.isEmpty == false) ? 32 * scale : 16 * scale
                let padB: CGFloat = 24 * scale, padL: CGFloat = 28 * scale, padR: CGFloat = 16 * scale
                let pw = max(20, cw - padL - padR), ph = max(20, ch - padT - padB)
                if chartType == "GaugeChart" {
                    let pct = max(0.0, min(1.0, gaugeValue / max(0.001, gaugeMax)))
                    let cx = cw / 2, cy = padT + ph * 0.82
                    let r = max(24 * scale, min(pw * 0.45, ph * 0.72))
                    let lw = max(10 * scale, r * 0.2)
                    var trackP = Path()
                    trackP.addArc(center: CGPoint(x: cx, y: cy), radius: r, startAngle: .radians(.pi), endAngle: .radians(.pi * 2), clockwise: false)
                    ctx.stroke(trackP, with: .color(Color(aionHex: trackHex)), style: StrokeStyle(lineWidth: lw, lineCap: .round))
                    if pct > 0 {
                        var valP = Path()
                        valP.addArc(center: CGPoint(x: cx, y: cy), radius: r, startAngle: .radians(.pi), endAngle: .radians(.pi + .pi * pct), clockwise: false)
                        ctx.stroke(valP, with: .color(Color(aionHex: accentHex)), style: StrokeStyle(lineWidth: lw, lineCap: .round))
                    }
                    return
                }
                if showGrid && (chartType == "LineChart" || chartType == "AreaChart" || chartType == "BarChart" || chartType == "ScatterChart") {
                    for g in 0...4 {
                        let gy = padT + (ph * CGFloat(g)) / 4
                        var p = Path(); p.move(to: CGPoint(x: padL, y: gy)); p.addLine(to: CGPoint(x: padL + pw, y: gy))
                        ctx.stroke(p, with: .color(Color(aionHex: "#E2E8F0")), lineWidth: 1)
                    }
                }
                let n = items.count
                guard n > 0 else { return }
                let num: ([String: Any], String, Double) -> Double = { d, k, def in
                    if let v = d[k] as? Double { return v }
                    if let v = d[k] as? Int { return Double(v) }
                    if let v = d[k] as? NSNumber { return v.doubleValue }
                    return def
                }
                if chartType == "LineChart" || chartType == "AreaChart" || chartType == "SparklineChart" {
                    let ys = items.map { num($0, "y", num($0, "value", 0)) }
                    let isSpark = chartType == "SparklineChart"
                    let maxY = isSpark ? (ys.max() ?? 1.0) : max(1.0, (ys.max() ?? 1.0) * 1.1)
                    let minY = isSpark ? (ys.min() ?? 0.0) : min(0.0, ys.min() ?? 0.0)
                    let lPadL: CGFloat = isSpark ? 6 * scale : padL
                    let lPadT: CGFloat = isSpark ? 6 * scale : padT
                    let lpw: CGFloat = isSpark ? max(10, cw - 12 * scale) : pw
                    let lph: CGFloat = isSpark ? max(10, ch - 12 * scale) : ph
                    var path = Path()
                    for (i, yv) in ys.enumerated() {
                        let x = lPadL + (n == 1 ? lpw / 2 : (lpw * CGFloat(i)) / CGFloat(n - 1))
                        let y = lPadT + lph - CGFloat((yv - minY) / max(0.001, maxY - minY)) * lph
                        if i == 0 { path.move(to: CGPoint(x: x, y: y)) } else { path.addLine(to: CGPoint(x: x, y: y)) }
                    }
                    if chartType == "AreaChart" && n > 1 {
                        var fillP = path
                        fillP.addLine(to: CGPoint(x: lPadL + lpw, y: lPadT + lph))
                        fillP.addLine(to: CGPoint(x: lPadL, y: lPadT + lph))
                        fillP.closeSubpath()
                        ctx.fill(fillP, with: .color(Color(aionHex: accentHex).opacity(0.28)))
                    }
                    ctx.stroke(path, with: .color(Color(aionHex: accentHex)), lineWidth: (isSpark ? 2.0 : 2.5) * scale)
                } else if chartType == "BarChart" {
                    let vals = items.map { num($0, "value", num($0, "y", 0)) }
                    let maxV = max(1.0, (vals.max() ?? 1.0) * 1.15)
                    let slot = pw / CGFloat(n), bw = slot * 0.56
                    for (i, it) in items.enumerated() {
                        let v = vals[i]
                        let bh = max(2, CGFloat(v / maxV) * ph)
                        let bx = padL + slot * CGFloat(i) + (slot - bw) / 2
                        let by = padT + ph - bh
                        let col = (it["color"] as? String) ?? palette[i % palette.count]
                        let rect = CGRect(x: bx, y: by, width: bw, height: bh)
                        ctx.fill(Path(roundedRect: rect, cornerRadius: barRadius), with: .color(Color(aionHex: col)))
                    }
                } else if chartType == "HorizontalBarChart" {
                    let vals = items.map { num($0, "value", num($0, "y", 0)) }
                    let maxV = max(1.0, (vals.max() ?? 1.0) * 1.15)
                    let hPadL: CGFloat = 60 * scale
                    let hpw = max(20, cw - hPadL - 24 * scale)
                    let slot = ph / CGFloat(n), bh = slot * 0.58
                    for (i, it) in items.enumerated() {
                        let v = vals[i]
                        let bw = max(2, CGFloat(v / maxV) * hpw)
                        let by = padT + slot * CGFloat(i) + (slot - bh) / 2
                        let col = (it["color"] as? String) ?? palette[i % palette.count]
                        let rect = CGRect(x: hPadL, y: by, width: bw, height: bh)
                        ctx.fill(Path(roundedRect: rect, cornerRadius: barRadius), with: .color(Color(aionHex: col)))
                    }
                } else if chartType == "PieChart" || chartType == "DonutChart" {
                    let vals = items.map { max(0.0, num($0, "value", 0)) }
                    let total = max(0.001, vals.reduce(0, +))
                    let cx = cw / 2, cy = padT + ph / 2
                    let r = max(20, min(pw, ph) * 0.44)
                    var ang: Double = -.pi / 2
                    for (i, it) in items.enumerated() {
                        let sweep = (vals[i] / total) * .pi * 2
                        var p = Path()
                        p.move(to: CGPoint(x: cx, y: cy))
                        p.addArc(center: CGPoint(x: cx, y: cy), radius: r, startAngle: .radians(ang), endAngle: .radians(ang + sweep), clockwise: false)
                        p.closeSubpath()
                        let col = (it["color"] as? String) ?? palette[i % palette.count]
                        ctx.fill(p, with: .color(Color(aionHex: col)))
                        ang += sweep
                    }
                    if donut || chartType == "DonutChart" {
                        let ir = r * 0.52
                        ctx.fill(Path(ellipseIn: CGRect(x: cx - ir, y: cy - ir, width: ir * 2, height: ir * 2)), with: .color(Color(aionHex: bgHex)))
                    }
                } else if chartType == "ScatterChart" {
                    let maxX = max(1.0, (items.map { num($0, "x", 0) }.max() ?? 1.0) * 1.1)
                    let maxY = max(1.0, (items.map { num($0, "y", 0) }.max() ?? 1.0) * 1.1)
                    for it in items {
                        let px = padL + CGFloat(num(it, "x", 0) / maxX) * pw
                        let py = padT + ph - CGFloat(num(it, "y", 0) / maxY) * ph
                        let col = (it["color"] as? String) ?? accentHex
                        ctx.fill(Path(ellipseIn: CGRect(x: px - dotRadius, y: py - dotRadius, width: dotRadius * 2, height: dotRadius * 2)), with: .color(Color(aionHex: col)))
                    }
                } else if chartType == "RadarChart" && n >= 3 {
                    let cx = cw / 2, cy = padT + ph / 2
                    let r = max(20, min(pw, ph) * 0.42)
                    let maxV = max(1.0, items.map { num($0, "value", 0) }.max() ?? 1.0)
                    for t in 1...max(2, ticks) {
                        var ring = Path()
                        for i in 0..<n {
                            let a = -.pi / 2 + (.pi * 2 * Double(i)) / Double(n)
                            let rr = r * CGFloat(t) / CGFloat(max(2, ticks))
                            let pt = CGPoint(x: cx + CGFloat(cos(a)) * rr, y: cy + CGFloat(sin(a)) * rr)
                            if i == 0 { ring.move(to: pt) } else { ring.addLine(to: pt) }
                        }
                        ring.closeSubpath()
                        ctx.stroke(ring, with: .color(Color(aionHex: "#E2E8F0")), lineWidth: 1)
                    }
                    var poly = Path()
                    for (i, it) in items.enumerated() {
                        let a = -.pi / 2 + (.pi * 2 * Double(i)) / Double(n)
                        let rr = r * CGFloat(num(it, "value", 0) / maxV)
                        let pt = CGPoint(x: cx + CGFloat(cos(a)) * rr, y: cy + CGFloat(sin(a)) * rr)
                        if i == 0 { poly.move(to: pt) } else { poly.addLine(to: pt) }
                    }
                    poly.closeSubpath()
                    ctx.stroke(poly, with: .color(Color(aionHex: accentHex)), lineWidth: 2 * scale)
                }
            }
            if showTitle, let t = title, !t.isEmpty {
                Text(t)
                    .font(.system(size: 13 * scale, weight: .semibold))
                    .foregroundColor(Color(aionHex: "#0F172A"))
                    .padding(.leading, 14 * scale)
                    .padding(.top, 8 * scale)
            }
        }
    }
}

struct AionNodeView: View {
    @ObservedObject var store: AionStore
    let ui: [String: Any]
    let scale: CGFloat

    var body: some View {
        let widget = ui["widget"] as? String ?? ""
        let args = ui["args"] as? [[String: Any]] ?? []
        let bodyDict = ui["body"] as? [String: Any]

        switch widget {
        case "ROOT":
            Color(aionHex: store.resolveColor(store.uiString(args, "bg", 4, "#F8FAFC"), "#F8FAFC"))
                .allowsHitTesting(false)
        case "NAV":
            Color(aionHex: store.resolveColor(store.uiString(args, "bg", 2, "#0F172A"), "#0F172A"))
                .allowsHitTesting(false)
        case "FLEX":
            let bgRaw = store.uiStringOpt(args, "bg", -1)
            let borderRaw = store.uiStringOpt(args, "border", -1)
            let radius = store.uiFloat(args, "r", -1, 0) * scale
            let shadow = store.uiStringOpt(args, "shadow", -1)
            let hasTap = ((ui["events"] as? [[String: Any]]) ?? []).contains { ($0["event"] as? String) == "tap" }
            RoundedRectangle(cornerRadius: radius)
                .fill(bgRaw != nil ? Color(aionHex: store.resolveColor(bgRaw, "#FFFFFF")) : Color.clear)
                .overlay(
                    RoundedRectangle(cornerRadius: radius)
                        .stroke(
                            borderRaw != nil ? Color(aionHex: store.resolveColor(borderRaw, "#E2E8F0")) : Color.clear,
                            lineWidth: borderRaw != nil ? max(1, 1.5 * scale) : 0
                        )
                )
                .aionShadow(shadow, scale: scale)
                .contentShape(RoundedRectangle(cornerRadius: radius))
                .allowsHitTesting(hasTap)
                .onTapGesture {
                    if hasTap { store.handleNodeClick(ui) }
                }
        case "SW", "SWITCH":
            let onHex = store.resolveColor(store.uiString(args, "on", 3, "#2563EB"), "#2563EB")
            let boundSig = store.uiStringOpt(args, "bind", 4)
            Toggle("", isOn: Binding(
                get: { boundSig.map { store.truthy(store.signals[$0]) } ?? false },
                set: { newVal in
                    if let sig = boundSig { store.setSignal(sig, value: newVal) }
                    store.runNodeEvent(ui, eventName: "change", item: nil, index: nil)
                    store.runNodeEvent(ui, eventName: "tap", item: nil, index: nil)
                }
            ))
            .labelsHidden()
            .tint(Color(aionHex: onHex))
        case "IMG":
            let radius = store.uiFloat(args, "r", 2, 0) * scale
            let isContain = store.uiString(args, "fit", 3, "cover") == "contain"
            let rawUrl = ((bodyDict?["value"] as? [String: Any])?["template"] as? String).map { store.resolveText($0) } ?? ""
            AsyncImage(url: URL(string: rawUrl)) { img in
                if isContain {
                    img.resizable().scaledToFit()
                } else {
                    img.resizable().scaledToFill()
                }
            } placeholder: {
                Color(aionHex: "#E2E8F0")
            }
            .clipShape(RoundedRectangle(cornerRadius: radius))
            .allowsHitTesting(false)
        case "ICON":
            let size = store.uiFloat(args, "size", 0, 24) * scale
            let colorHex = store.resolveColor(store.uiString(args, "color", 1, "#0F172A"), "#0F172A")
            let name = (((bodyDict?["value"] as? [String: Any])?["template"] as? String).map { store.resolveText($0) } ?? "")
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let d = store.icons[name] ?? ""
            AionIconShape(pathData: d)
                .stroke(
                    Color(aionHex: colorHex),
                    style: StrokeStyle(lineWidth: max(1.5, 2.0 * (size / 24.0)), lineCap: .round, lineJoin: .round)
                )
                .allowsHitTesting(false)
        case "CANVAS":
            let bgHex = store.resolveColor(store.uiString(args, "bg", 2, "#0F172A"), "#0F172A")
            let cmdSig = store.uiStringOpt(args, "bind", 3)
            let cmds = (cmdSig.flatMap { store.signals[$0] as? [[String: Any]] }) ?? []
            let hasEvents = !((ui["events"] as? [[String: Any]]) ?? []).isEmpty
            Canvas { ctx, size in
                ctx.fill(Path(CGRect(origin: .zero, size: size)), with: .color(Color(aionHex: bgHex)))
                for c in cmds {
                    let op = c["op"] as? String ?? ""
                    func num(_ k: String, _ d: CGFloat = 0) -> CGFloat {
                        if let v = c[k] as? Double { return CGFloat(v) }
                        if let v = c[k] as? Int { return CGFloat(v) }
                        return d
                    }
                    switch op {
                    case "rect":
                        let rect = CGRect(x: num("x") * scale, y: num("y") * scale, width: num("w") * scale, height: num("h") * scale)
                        let r = num("r") * scale
                        let p = Path(roundedRect: rect, cornerRadius: r)
                        if let f = c["fill"] as? String, !f.isEmpty { ctx.fill(p, with: .color(Color(aionHex: store.resolveColor(f, f)))) }
                        if let st = c["stroke"] as? String, !st.isEmpty { ctx.stroke(p, with: .color(Color(aionHex: store.resolveColor(st, st))), lineWidth: num("sw", 2) * scale) }
                    case "circle":
                        let r = max(0, num("r") * scale)
                        let rect = CGRect(x: num("cx") * scale - r, y: num("cy") * scale - r, width: r * 2, height: r * 2)
                        let p = Path(ellipseIn: rect)
                        if let f = c["fill"] as? String, !f.isEmpty { ctx.fill(p, with: .color(Color(aionHex: store.resolveColor(f, f)))) }
                        if let st = c["stroke"] as? String, !st.isEmpty { ctx.stroke(p, with: .color(Color(aionHex: store.resolveColor(st, st))), lineWidth: num("sw", 2) * scale) }
                    case "arc":
                        let r = max(0, num("r") * scale)
                        let stDeg = Double(num("start"))
                        let swDeg = Double(num("sweep", 90))
                        var p = Path()
                        p.addArc(center: CGPoint(x: num("cx") * scale, y: num("cy") * scale), radius: r, startAngle: .degrees(stDeg), endAngle: .degrees(stDeg + swDeg), clockwise: swDeg < 0)
                        let st = store.resolveColor(c["stroke"] as? String, "#2563EB")
                        ctx.stroke(p, with: .color(Color(aionHex: st)), style: StrokeStyle(lineWidth: num("sw", 2) * scale, lineCap: .round))
                    case "line":
                        var p = Path()
                        p.move(to: CGPoint(x: num("x1") * scale, y: num("y1") * scale))
                        p.addLine(to: CGPoint(x: num("x2") * scale, y: num("y2") * scale))
                        let st = store.resolveColor(c["stroke"] as? String, "#FFFFFF")
                        ctx.stroke(p, with: .color(Color(aionHex: st)), style: StrokeStyle(lineWidth: num("sw", 2) * scale, lineCap: .round))
                    case "path":
                        if let d = c["d"] as? String, !d.isEmpty {
                            let p = AionIconShape(pathData: d).path(in: CGRect(x: 0, y: 0, width: 24 * scale, height: 24 * scale))
                            if let f = c["fill"] as? String, !f.isEmpty { ctx.fill(p, with: .color(Color(aionHex: store.resolveColor(f, f)))) }
                            if let st = c["stroke"] as? String, !st.isEmpty { ctx.stroke(p, with: .color(Color(aionHex: store.resolveColor(st, st))), style: StrokeStyle(lineWidth: num("sw", 2) * scale, lineCap: .round, lineJoin: .round)) }
                        }
                    case "text":
                        let txt = c["text"] as? String ?? ""
                        let sz = num("size", 14) * scale
                        let col = store.resolveColor(c["color"] as? String, "#FFFFFF")
                        ctx.draw(Text(txt).font(.system(size: sz)).foregroundColor(Color(aionHex: col)), at: CGPoint(x: num("x") * scale, y: num("y") * scale), anchor: .bottomLeading)
                    case "pixel":
                        let sz = max(1, num("size", 1)) * scale
                        let col = store.resolveColor(c["color"] as? String, "#FFFFFF")
                        ctx.fill(Path(CGRect(x: num("x") * scale, y: num("y") * scale, width: sz, height: sz)), with: .color(Color(aionHex: col)))
                    case "pixels":
                        let sz = max(1, num("size", 1)) * scale
                        let defC = store.resolveColor(c["color"] as? String, "#FFFFFF")
                        if let pts = c["pts"] as? [Any] {
                            for rawPt in pts {
                                if let pa = rawPt as? [Any], pa.count >= 2 {
                                    let px = CGFloat((pa[0] as? Double) ?? Double((pa[0] as? Int) ?? 0)) * scale
                                    let py = CGFloat((pa[1] as? Double) ?? Double((pa[1] as? Int) ?? 0)) * scale
                                    let pc = store.resolveColor(pa.count >= 3 ? (pa[2] as? String) : nil, defC)
                                    ctx.fill(Path(CGRect(x: px, y: py, width: sz, height: sz)), with: .color(Color(aionHex: pc)))
                                } else if let po = rawPt as? [String: Any] {
                                    let px = CGFloat((po["x"] as? Double) ?? Double((po["x"] as? Int) ?? 0)) * scale
                                    let py = CGFloat((po["y"] as? Double) ?? Double((po["y"] as? Int) ?? 0)) * scale
                                    let pc = store.resolveColor(po["color"] as? String, defC)
                                    ctx.fill(Path(CGRect(x: px, y: py, width: sz, height: sz)), with: .color(Color(aionHex: pc)))
                                }
                            }
                        }
                    default:
                        break
                    }
                }
            }
            .allowsHitTesting(hasEvents)
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { v in
                        if !hasEvents { return }
                        let pt: [String: Any] = ["x": Double(round(v.location.x / scale)), "y": Double(round(v.location.y / scale))]
                        let isStart = v.translation.width == 0 && v.translation.height == 0
                        store.runNodeEvent(ui, eventName: isStart ? "tap" : "drag", item: pt, index: 0)
                    }
            )
        case "PROG":
            let radius = store.uiFloat(args, "r", 2, 6) * scale
            let trackHex = store.resolveColor(store.uiString(args, "track", 3, "#E2E8F0"), "#E2E8F0")
            let fillHex = store.resolveColor(store.uiString(args, "fill", 4, "#2563EB"), "#2563EB")
            let pctVal = store.pct(store.uiStringOpt(args, "bind", 5))
            GeometryReader { g in
                ZStack(alignment: .leading) {
                    RoundedRectangle(cornerRadius: radius).fill(Color(aionHex: trackHex))
                    RoundedRectangle(cornerRadius: radius)
                        .fill(Color(aionHex: fillHex))
                        .frame(width: g.size.width * CGFloat(pctVal / 100.0))
                }
            }
            .allowsHitTesting(false)
        case "RING":
            let thick = store.uiFloat(args, "thickness", 1, 10) * scale
            let trackHex = store.resolveColor(store.uiString(args, "track", 2, "#E2E8F0"), "#E2E8F0")
            let fillHex = store.resolveColor(store.uiString(args, "fill", 3, "#2563EB"), "#2563EB")
            let pctVal = store.pct(store.uiStringOpt(args, "bind", 4))
            ZStack {
                Circle().stroke(Color(aionHex: trackHex), lineWidth: thick)
                Circle()
                    .trim(from: 0, to: CGFloat(pctVal / 100.0))
                    .stroke(Color(aionHex: fillHex), style: StrokeStyle(lineWidth: thick))
                    .rotationEffect(.degrees(-90))
            }
            .padding(thick / 2)
            .allowsHitTesting(false)
        case "MODAL":
            Color.black.opacity(0.55)
                .contentShape(Rectangle())
                .onTapGesture {}
        case "SEL", "SELECT":
            let radius = store.uiFloat(args, "r", 2, 8) * scale
            let bg = store.resolveColor(store.uiString(args, "bg", 3, "#FFFFFF"), "#FFFFFF")
            let borderHex = store.resolveColor(store.uiString(args, "border", -1, "#CBD5E1"), "#CBD5E1")
            let textCol = store.resolveColor(store.uiString(args, "color", -1, "#0F172A"), "#0F172A")
            let boundSig = store.uiStringOpt(args, "bind", 4)
            let isSearchable = store.uiString(args, "searchable", -1, "false").lowercased() == "true"
            let placeholder = store.uiString(args, "placeholder", -1, "Buscar...")
            let options = store.extractSelectOptions(ui)
            let curVal = boundSig.map { store.signalString($0) } ?? ""
            let curLabel = options.first(where: { $0.value == curVal })?.label ?? (curVal.isEmpty ? placeholder : curVal)
            if isSearchable {
                AionSearchableSelectView(
                    store: store,
                    ui: ui,
                    boundSig: boundSig,
                    options: options,
                    curVal: curVal,
                    curLabel: curLabel,
                    placeholder: placeholder,
                    radius: radius,
                    bg: bg,
                    borderHex: borderHex,
                    textCol: textCol,
                    scale: scale
                )
            } else {
                Menu {
                    ForEach(Array(options.enumerated()), id: \.offset) { _, opt in
                        Button(store.resolveText(opt.label)) {
                            if let sig = boundSig {
                                store.setSignal(sig, value: opt.value)
                            }
                            store.runNodeEvent(ui, eventName: "change", item: nil, index: nil)
                            store.runNodeEvent(ui, eventName: "tap", item: nil, index: nil)
                        }
                    }
                } label: {
                    HStack {
                        Text(store.resolveText(curLabel))
                            .font(.system(size: 14 * scale))
                            .foregroundColor(Color(aionHex: textCol))
                        Spacer()
                        Text("▾")
                            .font(.system(size: 13 * scale))
                            .foregroundColor(Color(aionHex: "#64748B"))
                    }
                    .padding(.horizontal, 12 * scale)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(
                        RoundedRectangle(cornerRadius: radius)
                            .fill(Color(aionHex: bg))
                            .overlay(
                                RoundedRectangle(cornerRadius: radius)
                                    .stroke(Color(aionHex: borderHex), lineWidth: max(1, 1.5 * scale))
                            )
                    )
                }
            }
        case let w where w.hasSuffix(".LineChart") || w.hasSuffix(".AreaChart") || w.hasSuffix(".BarChart") || w.hasSuffix(".HorizontalBarChart") || w.hasSuffix(".PieChart") || w.hasSuffix(".DonutChart") || w.hasSuffix(".GaugeChart") || w.hasSuffix(".ScatterChart") || w.hasSuffix(".RadarChart") || w.hasSuffix(".SparklineChart"):
            let chartType = String(w.split(separator: ".").last ?? "LineChart")
            let dataSig = store.uiStringOpt(args, "data", 2)
            let rawList = (dataSig.flatMap { store.signals[$0] as? [[String: Any]] }) ?? []
            let bgHex = store.resolveColor(store.uiString(args, "bg", -1, "#FFFFFF"), "#FFFFFF")
            let accentHex = store.resolveColor(store.uiString(args, "color", -1, "#2563EB"), "#2563EB")
            let trackHex = store.resolveColor(store.uiString(args, "track", -1, "#E2E8F0"), "#E2E8F0")
            let title = store.uiStringOpt(args, "title", -1).map { store.resolveText($0) }
            let showGrid = store.uiString(args, "show_grid", -1, "true").lowercased() != "false"
            let showTitle = store.uiString(args, "show_title", -1, "true").lowercased() != "false"
            let showLabels = store.uiString(args, "show_labels", -1, "true").lowercased() != "false"
            let showValues = store.uiString(args, "show_values", -1, "true").lowercased() != "false"
            let showAxes = store.uiString(args, "show_axes", -1, "true").lowercased() != "false"
            let labelColor = store.resolveColor(store.uiString(args, "label_color", -1, "#64748B"), "#64748B")
            let labelSize = store.uiFloat(args, "label_size", -1, 10) * scale
            let donut = chartType == "DonutChart" || store.uiString(args, "donut", -1, "false").lowercased() == "true"
            let ticks = Int(store.uiFloat(args, "ticks", -1, 4))
            let barR = store.uiFloat(args, "radius", -1, 6) * scale
            let dotR = store.uiFloat(args, "dot_radius", -1, 6) * scale
            let gVal = Double(store.uiFloat(args, "value", 2, 0))
            let gMax = Double(store.uiFloat(args, "max", -1, 100))
            AionChartView(
                chartType: chartType,
                items: rawList,
                bgHex: bgHex,
                accentHex: accentHex,
                title: title,
                showGrid: showGrid,
                donut: donut,
                ticks: ticks,
                barRadius: barR,
                dotRadius: dotR,
                scale: scale,
                gaugeValue: gVal,
                gaugeMax: gMax,
                trackHex: trackHex,
                showTitle: showTitle,
                showLabels: showLabels,
                showValues: showValues,
                showAxes: showAxes,
                labelColor: labelColor,
                labelSize: labelSize
            )
        case "BTN":
            let radius = store.uiFloat(args, "r", 2, 8) * scale
            let bg = store.resolveColor(store.uiString(args, "bg", 3, "#2563EB"), "#2563EB")
            let bgEndRaw = store.uiStringOpt(args, "bg_end", -1)
            let bgEnd = bgEndRaw.map { store.resolveColor($0, bg) }
            let gradDir = store.uiString(args, "grad_dir", -1, "diag").lowercased()
            let borderRaw = store.uiStringOpt(args, "border", -1)
            let borderW = store.uiFloat(args, "border_w", -1, 1.5)
            let shadow = store.uiStringOpt(args, "shadow", -1)
            let btnOpacity = Double(store.uiFloat(args, "opacity", -1, 1.0))
            let disabledRaw = store.uiStringOpt(args, "disabled", -1)
            let isDisabled = store.hasUiFlag(args, "disabled") || (disabledRaw.map { ($0.hasPrefix("#S") || $0.hasPrefix("#C")) && store.truthy(store.signals[$0]) } ?? false)
            Button(action: { if !isDisabled { store.handleNodeClick(ui) } }) {
                Group {
                    if let c2 = bgEnd {
                        let startPt: UnitPoint = gradDir == "row" ? .leading : (gradDir == "col" ? .top : .topLeading)
                        let endPt: UnitPoint = gradDir == "row" ? .trailing : (gradDir == "col" ? .bottom : .bottomTrailing)
                        RoundedRectangle(cornerRadius: radius)
                            .fill(LinearGradient(colors: [Color(aionHex: bg), Color(aionHex: c2)], startPoint: startPt, endPoint: endPt))
                    } else {
                        RoundedRectangle(cornerRadius: radius)
                            .fill(Color(aionHex: bg))
                    }
                }
                .overlay(
                    RoundedRectangle(cornerRadius: radius)
                        .stroke(
                            borderRaw != nil ? Color(aionHex: store.resolveColor(borderRaw, "#2563EB")) : Color.clear,
                            lineWidth: borderRaw != nil ? max(1, borderW * scale) : 0
                        )
                )
                .aionShadow(shadow, scale: scale)
            }
            .buttonStyle(.plain)
            .disabled(isDisabled)
            .opacity(isDisabled ? 0.48 : btnOpacity)
        case "INP":
            let radius = store.uiFloat(args, "r", 2, 8) * scale
            let bg = store.resolveColor(store.uiString(args, "bg", 3, "#FFFFFF"), "#FFFFFF")
            let borderHex = store.resolveColor(store.uiString(args, "border", -1, "#CBD5E1"), "#CBD5E1")
            let focusBorderHex = store.resolveColor(store.uiString(args, "focus_border", -1, "#2563EB"), "#2563EB")
            let textCol = store.resolveColor(store.uiString(args, "color", -1, "#0F172A"), "#0F172A")
            let phCol = store.resolveColor(store.uiString(args, "placeholder_color", -1, "#64748B"), "#64748B")
            let floatLabel = store.uiStringOpt(args, "label", -1).map { store.resolveText($0) }
            let boundSig = store.uiStringOpt(args, "bind", 4)
            let inpType = store.uiString(args, "type", -1, "text").lowercased()
            let multiline = store.hasUiFlag(args, "multiline")
            let placeholder = (floatLabel?.isEmpty == false) ? "" : store.resolveText(((bodyDict?["value"] as? [String: Any])?["template"] as? String) ?? "")
            let binding = Binding(
                get: { boundSig.map { store.signalString($0) } ?? "" },
                set: { newVal in
                    if let sig = boundSig {
                        store.setSignal(sig, value: newVal)
                    }
                }
            )
            AionInputView(
                radius: radius,
                bg: bg,
                borderHex: borderHex,
                focusBorderHex: focusBorderHex,
                textCol: textCol,
                phCol: phCol,
                placeholder: placeholder,
                floatLabel: floatLabel,
                inpType: inpType,
                multiline: multiline,
                scale: scale,
                binding: binding
            )
        case "TXT":
            let fontSize = store.uiFloat(args, "size", 0, 16) * scale
            let weightVal = Int(store.uiFloat(args, "weight", 1, 400))
            let colorHex = store.resolveColor(store.uiString(args, "color", 2, "#0F172A"), "#0F172A")
            let isWrap = store.hasUiFlag(args, "wrap")
            let tpl = ((bodyDict?["value"] as? [String: Any])?["template"] as? String) ?? ""
            Text(store.resolveText(tpl))
                .font(.system(size: fontSize, weight: weightVal >= 600 ? .bold : .regular))
                .foregroundColor(Color(aionHex: colorHex))
                .lineLimit(isWrap ? nil : 1)
                .truncationMode(.tail)
                .multilineTextAlignment(.leading)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: isWrap ? .topLeading : .leading)
                .allowsHitTesting(false)
        case "LIST":
            if let sigId = store.dynamicListSignal(ui),
               let items = store.signals[sigId] as? [Any],
               let children = bodyDict?["value"] as? [String],
               let tplId = children.first {
                let dir = store.uiString(args, "dir", 0, "col")
                let isHoriz = (dir == "h" || dir == "row")
                ScrollView(isHoriz ? .horizontal : .vertical) {
                    if isHoriz {
                        LazyHStack(spacing: store.uiFloat(args, "gap", 1, 8) * scale) {
                            ForEach(Array(items.enumerated()), id: \.offset) { idx, elem in
                                AionDynamicRowView(store: store, tplId: tplId, item: elem, index: idx, scale: scale)
                            }
                        }
                    } else {
                        let swipeStart = store.uiStringOpt(args, "swipe_start", -1)
                        let swipeEnd = store.uiStringOpt(args, "swipe_end", -1)
                        LazyVStack(spacing: store.uiFloat(args, "gap", 1, 8) * scale) {
                            ForEach(Array(items.enumerated()), id: \.offset) { idx, elem in
                                if swipeStart != nil || swipeEnd != nil {
                                    AionSwipeRowView(store: store, tplId: tplId, startId: swipeStart, endId: swipeEnd, item: elem, index: idx, scale: scale)
                                } else {
                                    AionDynamicRowView(store: store, tplId: tplId, item: elem, index: idx, scale: scale)
                                }
                            }
                        }
                    }
                }
            } else {
                Color.clear
            }
        default:
            Color.clear
                .allowsHitTesting(false)
        }
    }
}

struct AionSwipeWidthKey: PreferenceKey {
    static var defaultValue: [String: CGFloat] = [:]
    static func reduce(value: inout [String: CGFloat], nextValue: () -> [String: CGFloat]) {
        value.merge(nextValue()) { $1 }
    }
}

/// Dynamic LIST row that reveals `swipe_start` / `swipe_end` action panels on horizontal drag.
struct AionSwipeRowView: View {
    @ObservedObject var store: AionStore
    let tplId: String
    let startId: String?
    let endId: String?
    let item: Any
    let index: Int
    let scale: CGFloat
    @State private var offset: CGFloat = 0
    @State private var base: CGFloat = 0
    @State private var dragging = false
    @State private var startW: CGFloat = 0
    @State private var endW: CGFloat = 0

    private func clamp(_ v: CGFloat) -> CGFloat {
        return max(-endW, min(startW, v))
    }

    private func panel(_ id: String, key: String) -> some View {
        AionDynamicRowView(store: store, tplId: id, item: item, index: index, scale: scale)
            .fixedSize(horizontal: true, vertical: false)
            .background(GeometryReader { g in
                Color.clear.preference(key: AionSwipeWidthKey.self, value: [key: g.size.width])
            })
    }

    var body: some View {
        ZStack {
            HStack(spacing: 0) {
                if let s = startId {
                    panel(s, key: "start")
                        .opacity(offset > 0 ? 1 : 0)
                        .allowsHitTesting(offset > 0)
                }
                Spacer(minLength: 0)
                if let e = endId {
                    panel(e, key: "end")
                        .opacity(offset < 0 ? 1 : 0)
                        .allowsHitTesting(offset < 0)
                }
            }
            AionDynamicRowView(store: store, tplId: tplId, item: item, index: index, scale: scale)
                .background(Color.white)
                .offset(x: offset)
                .simultaneousGesture(
                    DragGesture(minimumDistance: 12)
                        .onChanged { v in
                            if !dragging {
                                if abs(v.translation.width) < abs(v.translation.height) { return }
                                dragging = true
                                base = offset
                            }
                            offset = clamp(base + v.translation.width)
                        }
                        .onEnded { _ in
                            guard dragging else { return }
                            dragging = false
                            withAnimation(.easeOut(duration: 0.18)) {
                                if offset > 0 { offset = offset > startW / 2 ? startW : 0 }
                                else { offset = -offset > endW / 2 ? -endW : 0 }
                            }
                        }
                )
                .simultaneousGesture(
                    TapGesture().onEnded {
                        if offset != 0 { withAnimation(.easeOut(duration: 0.18)) { offset = 0 } }
                    }
                )
        }
        .clipped()
        .onPreferenceChange(AionSwipeWidthKey.self) { w in
            startW = w["start"] ?? 0
            endW = w["end"] ?? 0
        }
    }
}

struct AionDynamicRowView: View {
    @ObservedObject var store: AionStore
    let tplId: String
    let item: Any
    let index: Int
    let scale: CGFloat

    var body: some View {
        let ui = store.nodeMap[tplId] ?? [:]
        let widget = ui["widget"] as? String ?? ""
        let args = ui["args"] as? [[String: Any]] ?? []
        let bodyDict = ui["body"] as? [String: Any]
        let children = (bodyDict?["value"] as? [String]) ?? []

        if !store.isSingleNodeVisibleProp(ui) {
            EmptyView()
        } else if widget == "TXT" {
            let fs = store.uiFloat(args, "size", 0, 14) * scale
            let w = Int(store.uiFloat(args, "weight", 1, 400))
            let hex = store.resolveColor(store.uiString(args, "color", 2, "#0F172A"), "#0F172A")
            let tpl = ((bodyDict?["value"] as? [String: Any])?["template"] as? String) ?? ""
            Text(store.resolveText(tpl, item: item))
                .font(.system(size: fs, weight: w >= 600 ? .bold : .regular))
                .foregroundColor(Color(aionHex: hex))
        } else if widget == "ICON" {
            let sz = store.uiFloat(args, "size", 0, 18) * scale
            let hex = store.resolveColor(store.uiString(args, "color", 1, "#0F172A"), "#0F172A")
            let name = (((bodyDict?["value"] as? [String: Any])?["template"] as? String).map { store.resolveText($0, item: item) } ?? "")
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let d = store.icons[name] ?? ""
            AionIconShape(pathData: d)
                .stroke(
                    Color(aionHex: hex),
                    style: StrokeStyle(lineWidth: max(1.5, 2.0 * (sz / 24.0)), lineCap: .round, lineJoin: .round)
                )
                .frame(width: sz, height: sz)
        } else if widget == "BTN" {
            let bw = store.uiFloat(args, "w", 0, 80) * scale
            let bh = store.uiFloat(args, "h", 1, 32) * scale
            let r = store.uiFloat(args, "r", 2, 6) * scale
            let bg = store.resolveColor(store.uiString(args, "bg", 3, "#2563EB"), "#2563EB")
            let borderRaw = store.uiStringOpt(args, "border", -1)
            Button(action: { store.runNodeEvent(ui, eventName: "tap", item: item, index: index) }) {
                ZStack {
                    RoundedRectangle(cornerRadius: r)
                        .fill(Color(aionHex: bg))
                        .overlay(
                            RoundedRectangle(cornerRadius: r)
                                .stroke(
                                    borderRaw != nil ? Color(aionHex: store.resolveColor(borderRaw, "#2563EB")) : Color.clear,
                                    lineWidth: borderRaw != nil ? max(1, 1.5 * scale) : 0
                                )
                        )
                    if let first = children.first {
                        AionDynamicRowView(store: store, tplId: first, item: item, index: index, scale: scale)
                    }
                }
                .frame(width: bw, height: bh)
            }
            .buttonStyle(.plain)
        } else {
            let dir = store.uiString(args, "dir", 0, "row")
            let isCol = (dir == "v" || dir == "col")
            let bgRaw = store.uiStringOpt(args, "bg", -1)
            let borderRaw = store.uiStringOpt(args, "border", -1)
            let r = store.uiFloat(args, "r", -1, 8) * scale
            let pad = store.uiFloat(args, "pad", -1, 8) * scale
            Group {
                if isCol {
                    VStack(alignment: .leading, spacing: store.uiFloat(args, "gap", 3, 6) * scale) {
                        ForEach(Array(children.enumerated()), id: \.offset) { _, chId in
                            AionDynamicRowView(store: store, tplId: chId, item: item, index: index, scale: scale)
                        }
                    }
                } else {
                    HStack(spacing: store.uiFloat(args, "gap", 3, 8) * scale) {
                        ForEach(Array(children.enumerated()), id: \.offset) { idx, chId in
                            AionDynamicRowView(store: store, tplId: chId, item: item, index: index, scale: scale)
                            if idx == 0 && children.count > 1 { Spacer() }
                        }
                    }
                }
            }
            .padding(pad)
            .background(
                RoundedRectangle(cornerRadius: r)
                    .fill(Color(aionHex: store.resolveColor(bgRaw, "#FFFFFF")))
                    .overlay(
                        RoundedRectangle(cornerRadius: r)
                            .stroke(
                                borderRaw != nil ? Color(aionHex: store.resolveColor(borderRaw, "#E2E8F0")) : Color.clear,
                                lineWidth: borderRaw != nil ? max(1, 1.5 * scale) : 0
                            )
                    )
            )
        }
    }
}

extension View {
    @ViewBuilder
    func aionShadow(_ shadow: String?, scale: CGFloat) -> some View {
        switch (shadow ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "sm":
            self.shadow(color: Color.black.opacity(0.10), radius: 2 * scale, x: 0, y: 1 * scale)
        case "md":
            self.shadow(color: Color.black.opacity(0.14), radius: 6 * scale, x: 0, y: 3 * scale)
        case "lg":
            self.shadow(color: Color.black.opacity(0.20), radius: 14 * scale, x: 0, y: 6 * scale)
        default:
            self
        }
    }
}

struct AionIconShape: Shape {
    let pathData: String

    func path(in rect: CGRect) -> Path {
        var out = Path()
        let s = min(rect.width, rect.height) / 24.0
        guard s > 0, !pathData.isEmpty else { return out }
        let chars = Array(pathData)
        let n = chars.count
        var i = 0
        var cmd: Character = "\0"
        var cx: CGFloat = 0, cy: CGFloat = 0, sx: CGFloat = 0, sy: CGFloat = 0

        func skipSep() {
            while i < n && (chars[i] == " " || chars[i] == "\n" || chars[i] == "\t" || chars[i] == ",") {
                i += 1
            }
        }
        func readNum() -> CGFloat? {
            skipSep()
            let start = i
            if i < n && (chars[i] == "-" || chars[i] == "+") { i += 1 }
            var dot = false
            while i < n {
                let c = chars[i]
                if c >= "0" && c <= "9" { i += 1 }
                else if c == "." && !dot { dot = true; i += 1 }
                else { break }
            }
            if i == start { return nil }
            guard let v = Double(String(chars[start..<i])) else { return nil }
            return CGFloat(v)
        }

        while i < n {
            skipSep()
            if i >= n { break }
            let ch = chars[i]
            if (ch >= "A" && ch <= "Z") || (ch >= "a" && ch <= "z") {
                cmd = ch
                i += 1
                if cmd == "Z" || cmd == "z" {
                    out.closeSubpath()
                    cx = sx; cy = sy
                    continue
                }
            }
            if cmd == "\0" { break }
            switch cmd {
            case "M":
                guard let x = readNum(), let y = readNum() else { return out }
                cx = x; cy = y; sx = cx; sy = cy
                out.move(to: CGPoint(x: cx * s, y: cy * s))
                cmd = "L"
            case "m":
                guard let dx = readNum(), let dy = readNum() else { return out }
                cx += dx; cy += dy; sx = cx; sy = cy
                out.move(to: CGPoint(x: cx * s, y: cy * s))
                cmd = "l"
            case "L":
                guard let x = readNum(), let y = readNum() else { return out }
                cx = x; cy = y
                out.addLine(to: CGPoint(x: cx * s, y: cy * s))
            case "l":
                guard let dx = readNum(), let dy = readNum() else { return out }
                cx += dx; cy += dy
                out.addLine(to: CGPoint(x: cx * s, y: cy * s))
            case "H":
                guard let x = readNum() else { return out }
                cx = x
                out.addLine(to: CGPoint(x: cx * s, y: cy * s))
            case "h":
                guard let dx = readNum() else { return out }
                cx += dx
                out.addLine(to: CGPoint(x: cx * s, y: cy * s))
            case "V":
                guard let y = readNum() else { return out }
                cy = y
                out.addLine(to: CGPoint(x: cx * s, y: cy * s))
            case "v":
                guard let dy = readNum() else { return out }
                cy += dy
                out.addLine(to: CGPoint(x: cx * s, y: cy * s))
            case "C":
                guard let x1 = readNum(), let y1 = readNum(), let x2 = readNum(), let y2 = readNum(), let x = readNum(), let y = readNum() else { return out }
                out.addCurve(to: CGPoint(x: x * s, y: y * s), control1: CGPoint(x: x1 * s, y: y1 * s), control2: CGPoint(x: x2 * s, y: y2 * s))
                cx = x; cy = y
            case "c":
                guard let x1 = readNum(), let y1 = readNum(), let x2 = readNum(), let y2 = readNum(), let dx = readNum(), let dy = readNum() else { return out }
                out.addCurve(to: CGPoint(x: (cx + dx) * s, y: (cy + dy) * s), control1: CGPoint(x: (cx + x1) * s, y: (cy + y1) * s), control2: CGPoint(x: (cx + x2) * s, y: (cy + y2) * s))
                cx += dx; cy += dy
            case "Q":
                guard let x1 = readNum(), let y1 = readNum(), let x = readNum(), let y = readNum() else { return out }
                out.addQuadCurve(to: CGPoint(x: x * s, y: y * s), control: CGPoint(x: x1 * s, y: y1 * s))
                cx = x; cy = y
            case "q":
                guard let x1 = readNum(), let y1 = readNum(), let dx = readNum(), let dy = readNum() else { return out }
                out.addQuadCurve(to: CGPoint(x: (cx + dx) * s, y: (cy + dy) * s), control: CGPoint(x: (cx + x1) * s, y: (cy + y1) * s))
                cx += dx; cy += dy
            default:
                return out
            }
        }
        return out
    }
}

struct AionSearchableSelectView: View {
    @ObservedObject var store: AionStore
    let ui: [String: Any]
    let boundSig: String?
    let options: [(value: String, label: String)]
    let curVal: String
    let curLabel: String
    let placeholder: String
    let radius: CGFloat
    let bg: String
    let borderHex: String
    let textCol: String
    let scale: CGFloat
    @State private var showSheet: Bool = false
    @State private var query: String = ""

    private var filteredOptions: [(value: String, label: String)] {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if q.isEmpty {
            return Array(options.prefix(200))
        }
        return Array(options.filter {
            store.resolveText($0.label).lowercased().contains(q) || $0.value.lowercased().contains(q)
        }.prefix(200))
    }

    var body: some View {
        Button(action: { query = ""; showSheet = true }) {
            HStack {
                Text(store.resolveText(curLabel))
                    .font(.system(size: 14 * scale))
                    .foregroundColor(Color(aionHex: textCol))
                    .lineLimit(1)
                Spacer()
                Text("▾")
                    .font(.system(size: 13 * scale))
                    .foregroundColor(Color(aionHex: "#64748B"))
            }
            .padding(.horizontal, 12 * scale)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(
                RoundedRectangle(cornerRadius: radius)
                    .fill(Color(aionHex: bg))
                    .overlay(
                        RoundedRectangle(cornerRadius: radius)
                            .stroke(Color(aionHex: borderHex), lineWidth: max(1, 1.5 * scale))
                    )
            )
        }
        .sheet(isPresented: $showSheet) {
            VStack(spacing: 12) {
                HStack {
                    TextField(placeholder, text: $query)
                        .textFieldStyle(RoundedBorderTextFieldStyle())
                    Button("Cerrar") { showSheet = false }
                }
                .padding(.horizontal, 16)
                .padding(.top, 16)
                List(Array(filteredOptions.enumerated()), id: \.offset) { _, opt in
                    Button(action: {
                        if let sig = boundSig {
                            store.setSignal(sig, value: opt.value)
                        }
                        store.runNodeEvent(ui, eventName: "change", item: nil, index: nil)
                        store.runNodeEvent(ui, eventName: "tap", item: nil, index: nil)
                        showSheet = false
                    }) {
                        HStack {
                            Text(store.resolveText(opt.label))
                                .foregroundColor(Color(aionHex: "#0F172A"))
                            Spacer()
                            if opt.value == curVal {
                                Text("✓").foregroundColor(Color(aionHex: "#2563EB"))
                            }
                        }
                    }
                }
            }
        }
    }
}

extension Color {
    init(aionHex hex: String) {
        let cleaned = hex.trimmingCharacters(in: CharacterSet.alphanumerics.inverted)
        var int: UInt64 = 0
        Scanner(string: cleaned).scanHexInt64(&int)
        let r, g, b, a: UInt64
        switch cleaned.count {
        case 3:
            let r4 = (int >> 8) & 0xF, g4 = (int >> 4) & 0xF, b4 = int & 0xF
            (r, g, b, a) = (r4 * 17, g4 * 17, b4 * 17, 255)
        case 6:
            (r, g, b, a) = ((int >> 16) & 0xFF, (int >> 8) & 0xFF, int & 0xFF, 255)
        case 8:
            (r, g, b, a) = ((int >> 24) & 0xFF, (int >> 16) & 0xFF, (int >> 8) & 0xFF, int & 0xFF)
        default:
            (r, g, b, a) = (15, 23, 42, 255)
        }
        self.init(
            .sRGB,
            red: Double(r) / 255.0,
            green: Double(g) / 255.0,
            blue: Double(b) / 255.0,
            opacity: Double(a) / 255.0
        )
    }
}
"##
}

/// Lists available iOS Simulator devices via `xcrun simctl list devices available -j`.
pub fn list_ios_simulators() -> serde_json::Value {
    let out = Command::new("xcrun")
        .args(["simctl", "list", "devices", "available", "-j"])
        .output();
    let Ok(output) = out else {
        return serde_json::json!({
            "ok": false,
            "simctl_available": false,
            "devices": [],
            "reason": "xcrun not available on this host."
        });
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return serde_json::json!({
            "ok": false,
            "simctl_available": true,
            "devices": [],
            "reason": stderr
        });
    }
    let parsed: serde_json::Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| serde_json::json!({}));
    let mut devices = Vec::new();
    if let Some(runtimes) = parsed.get("devices").and_then(serde_json::Value::as_object) {
        for (runtime, list) in runtimes {
            if let Some(arr) = list.as_array() {
                for dev in arr {
                    let name = dev.get("name").and_then(serde_json::Value::as_str).unwrap_or("");
                    let udid = dev.get("udid").and_then(serde_json::Value::as_str).unwrap_or("");
                    let state = dev.get("state").and_then(serde_json::Value::as_str).unwrap_or("");
                    devices.push(serde_json::json!({
                        "name": name,
                        "udid": udid,
                        "state": state,
                        "runtime": runtime,
                    }));
                }
            }
        }
    }
    serde_json::json!({
        "ok": true,
        "simctl_available": true,
        "devices": devices,
    })
}

/// Captures a PNG screenshot from a booted iOS Simulator (or explicit UDID) via `xcrun simctl io`.
pub fn capture_ios_screenshot(device: Option<&str>, output_path: &Path) -> Result<u64, String> {
    let target = device.filter(|s| !s.trim().is_empty()).unwrap_or("booted");
    let out = Command::new("xcrun")
        .args([
            "simctl",
            "io",
            target,
            "screenshot",
            &output_path.display().to_string(),
        ])
        .output()
        .map_err(|e| format!("Failed to invoke xcrun simctl: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("xcrun simctl screenshot failed for '{target}': {stderr}"));
    }
    let meta = fs::metadata(output_path)
        .map_err(|e| format!("iOS screenshot missing at {}: {e}", output_path.display()))?;
    Ok(meta.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aion_parser::parse_program;

    #[test]
    fn generates_valid_ios_xcode_project_with_router_and_bundle() {
        let src = r#"
            #SRV0:HTTP[port:8080, proto:on]
            #S0:i32=0
            #N0:ROOT[0,0,100%,100%,#F8FAFC]{#N1}
            #N1:FLEX[v,s,st,0]{#N2,#N3}
            #N2:NAV[100%,56,#0F172A]{#N4,#N5}
            #N4:BTN[100,40,8,#2563EB]{#N6} @tap->NAV(#N7)
            #N5:BTN[100,40,8,#334155]{#N8} @tap->NAV(#N9)
            #N6:TXT[14,600,#FFFFFF]{"Home"}
            #N8:TXT[14,600,#FFFFFF]{"Cards"}
            #N3:ROUTER[#N7]{#N7,#N9}
            #N7:FLEX[v,c,c,12]{#N10}
            #N9:FLEX[v,c,c,12]{#N11}
            #N10:TXT[20,700,#0F172A]{"Budget {#S0}"}
            #N11:TXT[20,700,#0F172A]{"Cards Screen"}
        "#;
        let prog = parse_program(src).expect("parse");
        let tmp = std::env::temp_dir().join("aion_ios_unit_test");
        let _ = fs::remove_dir_all(&tmp);

        let opts = IosBuildOptions {
            bundle_id: "com.aion.budget".to_string(),
            app_name: "Budget AION".to_string(),
            version_name: "1.0.0".to_string(),
            build_number: 3,
            out_dir: tmp.clone(),
            generate_only: true,
            ..Default::default()
        };

        let res = build_ios_app(&prog, &opts).expect("generate ios project");
        assert!(res.ok);
        assert_eq!(res.mode, "generate-only");
        assert!(tmp.join("AionApp.xcodeproj/project.pbxproj").is_file());
        assert!(tmp
            .join("AionApp.xcodeproj/xcshareddata/xcschemes/AionApp.xcscheme")
            .is_file());
        assert!(tmp.join("AionApp/AionApp.swift").is_file());
        assert!(tmp.join("AionApp/Info.plist").is_file());
        assert!(tmp.join("AionApp/aion_bundle.json").is_file());

        let pbx = fs::read_to_string(tmp.join("AionApp.xcodeproj/project.pbxproj")).unwrap();
        assert!(pbx.contains("PRODUCT_BUNDLE_IDENTIFIER = \"com.aion.budget\""));
        assert!(pbx.contains("CURRENT_PROJECT_VERSION = \"3\""));

        let swift = fs::read_to_string(tmp.join("AionApp/AionApp.swift")).unwrap();
        assert!(swift.contains("navigateTo"));
        assert!(swift.contains("ROUTER"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
