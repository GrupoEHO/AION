use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aion_ast::{NodeKind, Program};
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
    offline_aliases: Vec<String>,
}

fn resolve_ios_resource_override(
    ext_cfg: Option<&BTreeMap<String, String>>,
    res_rel: &str,
    project_root: &Path,
) -> Option<PathBuf> {
    let table = ext_cfg?;
    let normalized = res_rel.to_ascii_lowercase().replace(['-', '.'], "_");
    let candidate = table
        .get(&normalized)
        .or_else(|| {
            if res_rel.eq_ignore_ascii_case("GoogleService-Info.plist") {
                table.get("google_service_info_plist")
            } else {
                None
            }
        })
        .or_else(|| table.get("plist"))
        .or_else(|| table.get("resource_file"))?;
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

fn collect_ios_ext_plugins(
    program: &Program,
    reg: &ExtRegistry,
    project_root: &Path,
    project_meta: &crate::web_build::ProjectMeta,
) -> Result<IosPluginBundle, String> {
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
        if ext.module_id == "aion/offline" {
            out.offline_aliases.push(ext.alias.clone());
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
                let ext_cfg = project_meta.ext_config_for(&ext.module_id);
                if let Some(override_res) =
                    resolve_ios_resource_override(ext_cfg, res_rel, project_root)
                {
                    out.resource_files.push(override_res);
                    continue;
                }
                let proj_res = project_root.join(res_rel);
                let local_res = PathBuf::from(res_rel);
                if proj_res.is_file() {
                    out.resource_files.push(proj_res);
                } else if local_res.is_file() {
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
    #[serde(default)]
    pub dev_server_url: Option<String>,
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
    #[serde(default)]
    pub project_dir: Option<PathBuf>,
}

impl Default for IosBuildOptions {
    fn default() -> Self {
        Self {
            bundle_id: "com.aion.app".to_string(),
            app_name: "AION App".to_string(),
            version_name: "0.1.0".to_string(),
            build_number: 1,
            api_base_url: None,
            dev_server_url: None,
            out_dir: PathBuf::from("build/ios"),
            debug: false,
            simulator: false,
            ipa: false,
            no_codesign: false,
            team_id: None,
            export_method: "app-store-connect".to_string(),
            generate_only: false,
            ext_dir: None,
            project_dir: None,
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
    let project_root = opts.project_dir.as_deref().unwrap_or(Path::new("."));
    let project_meta = crate::web_build::ProjectMeta::load_from_dir(project_root);
    let plugin_bundle = collect_ios_ext_plugins(program, &reg, project_root, &project_meta)?;
    let icons = aion_ext::collect_program_icons(program, &reg);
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
                &reg,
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
                opts.dev_server_url
                    .as_deref()
                    .map(|_| "/__aion/modules/{module}"),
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

    let mut bundle_payload = json!({
        "apiBaseUrl": api_base_url,
        "program": final_program_json,
        "signals": final_signals,
        "icons": icons,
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
        bundle_payload["buildHash"] = json!(bh);
    }
    if let Some(dm) = deferred_manifest_opt {
        bundle_payload["deferred"] = dm;
    }
    if let Some(dev_url) = &opts.dev_server_url {
        bundle_payload["devServerUrl"] = json!(dev_url);
    }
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
    let custom_icon = configured_icon.or_else(|| {
        [
            project_root.join("assets/icons/AppIcon-1024.png"),
            project_root.join("assets/icons/icon-1024.png"),
            project_root.join("assets/icons/ios/AppIcon-1024.png"),
        ]
        .into_iter()
        .find(|p| p.is_file())
    });
    let icon_dst = appicon_dir.join("AppIcon-1024.png");
    if let Some(icon_src) = custom_icon {
        let resized = crate::web_build::pwa::resize_png_with_sips(&icon_src, &icon_dst, 1024, true);
        if !resized {
            fs::copy(&icon_src, &icon_dst)
                .map_err(|e| format!("copy AppIcon-1024.png from {}: {e}", icon_src.display()))?;
        }
    } else {
        fs::write(
            &icon_dst,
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
    crate::codegen_util::extract_srv_port(program)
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

use crate::codegen_util::{copy_dir_recursive, xml_escape};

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
    let ats_entries = if opts.debug || opts.simulator {
        "\t\t<key>NSAllowsArbitraryLoads</key>\n\t\t<true/>\n"
    } else {
        "\t\t<key>NSAllowsLocalNetworking</key>\n\t\t<true/>\n"
    };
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
{ats_entries}	</dict>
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
    include_str!("templates/AionApp.swift")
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
