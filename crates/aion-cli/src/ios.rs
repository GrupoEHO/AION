<<<<<<< HEAD
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aion_ast::{NodeKind, Program, PropValue};
use aion_runtime_net::generate_proto3;
use aion_runtime_ui::{compute_layout, SignalStore, Viewport};
use serde::{Deserialize, Serialize};
use serde_json::json;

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
    let api_base_url = opts
        .api_base_url
        .clone()
        .unwrap_or_else(|| format!("http://127.0.0.1:{default_port}"));

    let reg = crate::build_registry(None).unwrap_or_default();
    let icons = aion_ext::collect_program_icons(program, &reg);
    let native_program = crate::native_args::native_program_json(program);
    let bundle_payload = json!({
        "apiBaseUrl": api_base_url,
        "program": native_program,
        "signals": initial_signals,
        "icons": icons,
        "layout": layout,
        "proto": proto,
    });
    let bundle_json_path = src_dir.join("aion_bundle.json");
    fs::write(
        &bundle_json_path,
        serde_json::to_string_pretty(&bundle_payload).unwrap(),
    )
    .map_err(|e| format!("write aion_bundle.json: {e}"))?;

    // 2. Write native SwiftUI runtime, Info.plist, project.pbxproj, and shared scheme.
    fs::write(src_dir.join("AionApp.swift"), generate_swiftui_app())
        .map_err(|e| format!("write AionApp.swift: {e}"))?;
    fs::write(src_dir.join("Info.plist"), generate_info_plist(opts))
        .map_err(|e| format!("write Info.plist: {e}"))?;
    fs::write(
        xcodeproj_dir.join("project.pbxproj"),
        generate_pbxproj(opts),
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

fn generate_info_plist(opts: &IosBuildOptions) -> String {
    let display_name = xml_escape(&opts.app_name);
    let version = xml_escape(&opts.version_name);
    let build = opts.build_number;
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
	<key>NSAppTransportSecurity</key>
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
	<key>UISupportedInterfaceOrientations</key>
	<array>
		<string>UIInterfaceOrientationPortrait</string>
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

fn generate_pbxproj(opts: &IosBuildOptions) -> String {
    let team_setting = opts
        .team_id
        .as_deref()
        .map(|t| format!("\t\t\t\tDEVELOPMENT_TEAM = \"{t}\";\n"))
        .unwrap_or_default();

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
/* End PBXBuildFile section */

/* Begin PBXFileReference section */
		A10000000000000000000010 /* AionApp.app */ = {{isa = PBXFileReference; explicitFileType = wrapper.application; includeInIndex = 0; path = AionApp.app; sourceTree = BUILT_PRODUCTS_DIR; }};
		A10000000000000000000011 /* AionApp.swift */ = {{isa = PBXFileReference; lastKnownFileType = sourcecode.swift; path = AionApp.swift; sourceTree = "<group>"; }};
		A10000000000000000000012 /* aion_bundle.json */ = {{isa = PBXFileReference; lastKnownFileType = text.json; path = aion_bundle.json; sourceTree = "<group>"; }};
		A10000000000000000000013 /* Info.plist */ = {{isa = PBXFileReference; lastKnownFileType = text.plist.xml; path = Info.plist; sourceTree = "<group>"; }};
/* End PBXFileReference section */

/* Begin PBXFrameworksBuildPhase section */
		A10000000000000000000020 /* Frameworks */ = {{
			isa = PBXFrameworksBuildPhase;
			buildActionMask = 2147483647;
			files = (
			);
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
			);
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
			productName = AionApp;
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
			productRefGroup = A10000000000000000000032 /* Products */;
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
			);
			runOnlyForDeploymentPostprocessing = 0;
		}};
/* End PBXResourcesBuildPhase section */

/* Begin PBXSourcesBuildPhase section */
		A10000000000000000000040 /* Sources */ = {{
			isa = PBXSourcesBuildPhase;
			buildActionMask = 2147483647;
			files = (
				A10000000000000000000001 /* AionApp.swift in Sources */,
			);
			runOnlyForDeploymentPostprocessing = 0;
		}};
/* End PBXSourcesBuildPhase section */

/* Begin XCBuildConfiguration section */
		A10000000000000000000061 /* Debug */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
				CODE_SIGN_STYLE = Automatic;
				CURRENT_PROJECT_VERSION = "{build_number}";
{team_setting}				GENERATE_INFOPLIST_FILE = NO;
				INFOPLIST_FILE = AionApp/Info.plist;
				IPHONEOS_DEPLOYMENT_TARGET = 16.0;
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
				TARGETED_DEVICE_FAMILY = "1,2";
			}};
			name = Debug;
		}};
		A10000000000000000000062 /* Release */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
				CODE_SIGN_STYLE = Automatic;
				CURRENT_PROJECT_VERSION = "{build_number}";
{team_setting}				GENERATE_INFOPLIST_FILE = NO;
				INFOPLIST_FILE = AionApp/Info.plist;
				IPHONEOS_DEPLOYMENT_TARGET = 16.0;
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
				TARGETED_DEVICE_FAMILY = "1,2";
			}};
			name = Release;
		}};
		A10000000000000000000071 /* Debug */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
				ALWAYS_SEARCH_USER_PATHS = NO;
				ENABLE_STRICT_OBJC_MSGSEND = YES;
				IPHONEOS_DEPLOYMENT_TARGET = 16.0;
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
				IPHONEOS_DEPLOYMENT_TARGET = 16.0;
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
    r##"import SwiftUI
import Foundation
import UIKit
import AudioToolbox
import UserNotifications
import SQLite3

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

final class AionStore: ObservableObject {
    @Published var signals: [String: Any] = [:]
    @Published var activeScreens: [String: String] = [:]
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
    var rootBgHex: String = "#F8FAFC"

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
                activeScreens[routerId] = targetId
                if let screenUi = nodeMap[targetId] {
                    runNodeEvent(screenUi, eventName: "init", item: nil, index: nil)
                }
                return
            }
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
            if let g = handler["guard"] as? [String: Any],
               !truthy(evalExpr(g, res: nil, item: item, index: index)) { continue }
            chain.append(contentsOf: expandActionList(act, depth: 0))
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
        var idx = startIdx
        while idx < chain.count {
            let act = chain[idx]
            let actKind = act["action_kind"] as? String ?? ""
            if actKind == "generic" {
                let name = act["name"] as? String ?? ""
                let actArgs = act["args"] as? [[String: Any]] ?? []
                if let dot = name.firstIndex(of: ".") {
                    let alias = String(name[..<dot])
                    let method = String(name[name.index(after: dot)...])
                    let evArgs = actArgs.map { evalExpr($0, res: nil, item: item, index: index) }
                    _ = invokeSqlite(alias: alias, method: method, evArgs: evArgs)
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
                    let patchVal = evalExpr(actArgs[3], res: nil, item: item, index: index)
                    if let cur = signals[sigId] as? [Any], let patch = patchVal as? [String: Any] {
                        let next: [Any] = cur.map { el in
                            if var obj = el as? [String: Any], valuesEqual(obj[fieldName] ?? NSNull(), matchVal) {
                                for (k, v) in patch {
                                    obj[k] = v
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
                signals[sigId] = coerceSignalValue(sigId, evalExpr(act["value"] as? [String: Any], res: nil, item: item, index: index))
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

            var req = URLRequest(url: url)
            req.httpMethod = method
            req.timeoutInterval = 8
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            req.setValue("application/json", forHTTPHeaderField: "Accept")
            if let auth = authHeader {
                req.setValue(auth, forHTTPHeaderField: "Authorization")
            }
            if method != "GET" && method != "DELETE",
               let bodyData = try? JSONSerialization.data(withJSONObject: remaining) {
                req.httpBody = bodyData
            }

            let bindDict = act["bind"] as? [String: Any]
            let nextIdx = idx + 1
            URLSession.shared.dataTask(with: req) { [weak self] data, response, error in
                DispatchQueue.main.async {
                    guard let self = self else { return }
                    if let error = error {
                        self.triggerErr(ui: ui, events: events, item: item, index: index, fallback: error.localizedDescription)
                        return
                    }
                    let status = (response as? HTTPURLResponse)?.statusCode ?? 500
                    if status < 200 || status >= 300 {
                        self.triggerErr(ui: ui, events: events, item: item, index: index, fallback: "HTTP \(status)")
                        return
                    }
                    var parsedRes: Any = [:]
                    if let data = data, let json = try? JSONSerialization.jsonObject(with: data) {
                        parsedRes = json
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
            return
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
            if name == "res" { return res ?? [:] }
            if name == "item" { return item ?? [:] }
            if name == "index" { return index ?? 0 }
            return name
        case "member":
            if let val = kind["value"] as? [String: Any],
               let obj = evalExpr(val["object"] as? [String: Any], res: res, item: item, index: index) as? [String: Any],
               let field = val["field"] as? String {
                return obj[field] ?? ""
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
                    let offsetX = (geo.size.width - store.viewportWidth * scale) / 2
                    let offsetY = (geo.size.height - store.viewportHeight * scale) / 2

                    ZStack(alignment: .topLeading) {
                        ForEach(store.paintOrder, id: \.self) { id in
                            if store.isNodeVisible(id),
                               let box = store.boxes[id],
                               let ui = store.nodeMap[id],
                               (ui["node_type"] as? String) == "ui" {
                                AionNodeView(store: store, ui: ui, scale: scale)
                                    .frame(width: box.width * scale, height: box.height * scale)
                                    .position(
                                        x: offsetX + (box.x + box.width / 2) * scale,
                                        y: offsetY + (box.y + box.height / 2) * scale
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
        case "BTN":
            let radius = store.uiFloat(args, "r", 2, 8) * scale
            let bg = store.resolveColor(store.uiString(args, "bg", 3, "#2563EB"), "#2563EB")
            let borderRaw = store.uiStringOpt(args, "border", -1)
            let shadow = store.uiStringOpt(args, "shadow", -1)
            Button(action: { store.handleNodeClick(ui) }) {
                RoundedRectangle(cornerRadius: radius)
                    .fill(Color(aionHex: bg))
                    .overlay(
                        RoundedRectangle(cornerRadius: radius)
                            .stroke(
                                borderRaw != nil ? Color(aionHex: store.resolveColor(borderRaw, "#2563EB")) : Color.clear,
                                lineWidth: borderRaw != nil ? max(1, 1.5 * scale) : 0
                            )
                    )
                    .aionShadow(shadow, scale: scale)
            }
            .buttonStyle(.plain)
        case "INP":
            let radius = store.uiFloat(args, "r", 2, 8) * scale
            let bg = store.resolveColor(store.uiString(args, "bg", 3, "#FFFFFF"), "#FFFFFF")
            let borderHex = store.resolveColor(store.uiString(args, "border", -1, "#CBD5E1"), "#CBD5E1")
            let textCol = store.resolveColor(store.uiString(args, "color", -1, "#0F172A"), "#0F172A")
            let boundSig = store.uiStringOpt(args, "bind", 4)
            let inpType = store.uiString(args, "type", -1, "text").lowercased()
            let multiline = store.hasUiFlag(args, "multiline")
            let placeholder = store.resolveText(((bodyDict?["value"] as? [String: Any])?["template"] as? String) ?? "")
            let binding = Binding(
                get: { boundSig.map { store.signalString($0) } ?? "" },
                set: { newVal in
                    if let sig = boundSig {
                        store.setSignal(sig, value: newVal)
                    }
                }
            )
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
                            .stroke(Color(aionHex: borderHex), lineWidth: max(1, 1.5 * scale))
                    )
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
                        HStack(spacing: store.uiFloat(args, "gap", 1, 8) * scale) {
                            ForEach(Array(items.enumerated()), id: \.offset) { idx, elem in
                                AionDynamicRowView(store: store, tplId: tplId, item: elem, index: idx, scale: scale)
                            }
                        }
                    } else {
                        VStack(spacing: store.uiFloat(args, "gap", 1, 8) * scale) {
                            ForEach(Array(items.enumerated()), id: \.offset) { idx, elem in
                                AionDynamicRowView(store: store, tplId: tplId, item: elem, index: idx, scale: scale)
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
=======
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aion_ast::{NodeKind, Program, PropValue};
use aion_runtime_net::generate_proto3;
use aion_runtime_ui::{compute_layout, SignalStore, Viewport};
use serde::{Deserialize, Serialize};
use serde_json::json;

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
    let api_base_url = opts
        .api_base_url
        .clone()
        .unwrap_or_else(|| format!("http://127.0.0.1:{default_port}"));

    let reg = crate::build_registry(None).unwrap_or_default();
    let icons = aion_ext::collect_program_icons(program, &reg);
    let native_program = crate::native_args::native_program_json(program);
    let bundle_payload = json!({
        "apiBaseUrl": api_base_url,
        "program": native_program,
        "signals": initial_signals,
        "icons": icons,
        "layout": layout,
        "proto": proto,
    });
    let bundle_json_path = src_dir.join("aion_bundle.json");
    fs::write(
        &bundle_json_path,
        serde_json::to_string_pretty(&bundle_payload).unwrap(),
    )
    .map_err(|e| format!("write aion_bundle.json: {e}"))?;

    // 2. Write native SwiftUI runtime, Info.plist, project.pbxproj, and shared scheme.
    fs::write(src_dir.join("AionApp.swift"), generate_swiftui_app())
        .map_err(|e| format!("write AionApp.swift: {e}"))?;
    fs::write(src_dir.join("Info.plist"), generate_info_plist(opts))
        .map_err(|e| format!("write Info.plist: {e}"))?;
    fs::write(
        xcodeproj_dir.join("project.pbxproj"),
        generate_pbxproj(opts),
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

fn generate_info_plist(opts: &IosBuildOptions) -> String {
    let display_name = xml_escape(&opts.app_name);
    let version = xml_escape(&opts.version_name);
    let build = opts.build_number;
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
	<key>NSAppTransportSecurity</key>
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
	<key>UISupportedInterfaceOrientations</key>
	<array>
		<string>UIInterfaceOrientationPortrait</string>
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

fn generate_pbxproj(opts: &IosBuildOptions) -> String {
    let team_setting = opts
        .team_id
        .as_deref()
        .map(|t| format!("\t\t\t\tDEVELOPMENT_TEAM = \"{t}\";\n"))
        .unwrap_or_default();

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
/* End PBXBuildFile section */

/* Begin PBXFileReference section */
		A10000000000000000000010 /* AionApp.app */ = {{isa = PBXFileReference; explicitFileType = wrapper.application; includeInIndex = 0; path = AionApp.app; sourceTree = BUILT_PRODUCTS_DIR; }};
		A10000000000000000000011 /* AionApp.swift */ = {{isa = PBXFileReference; lastKnownFileType = sourcecode.swift; path = AionApp.swift; sourceTree = "<group>"; }};
		A10000000000000000000012 /* aion_bundle.json */ = {{isa = PBXFileReference; lastKnownFileType = text.json; path = aion_bundle.json; sourceTree = "<group>"; }};
		A10000000000000000000013 /* Info.plist */ = {{isa = PBXFileReference; lastKnownFileType = text.plist.xml; path = Info.plist; sourceTree = "<group>"; }};
/* End PBXFileReference section */

/* Begin PBXFrameworksBuildPhase section */
		A10000000000000000000020 /* Frameworks */ = {{
			isa = PBXFrameworksBuildPhase;
			buildActionMask = 2147483647;
			files = (
			);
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
			);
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
			productName = AionApp;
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
			productRefGroup = A10000000000000000000032 /* Products */;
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
			);
			runOnlyForDeploymentPostprocessing = 0;
		}};
/* End PBXResourcesBuildPhase section */

/* Begin PBXSourcesBuildPhase section */
		A10000000000000000000040 /* Sources */ = {{
			isa = PBXSourcesBuildPhase;
			buildActionMask = 2147483647;
			files = (
				A10000000000000000000001 /* AionApp.swift in Sources */,
			);
			runOnlyForDeploymentPostprocessing = 0;
		}};
/* End PBXSourcesBuildPhase section */

/* Begin XCBuildConfiguration section */
		A10000000000000000000061 /* Debug */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
				CODE_SIGN_STYLE = Automatic;
				CURRENT_PROJECT_VERSION = "{build_number}";
{team_setting}				GENERATE_INFOPLIST_FILE = NO;
				INFOPLIST_FILE = AionApp/Info.plist;
				IPHONEOS_DEPLOYMENT_TARGET = 16.0;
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
				TARGETED_DEVICE_FAMILY = "1,2";
			}};
			name = Debug;
		}};
		A10000000000000000000062 /* Release */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
				CODE_SIGN_STYLE = Automatic;
				CURRENT_PROJECT_VERSION = "{build_number}";
{team_setting}				GENERATE_INFOPLIST_FILE = NO;
				INFOPLIST_FILE = AionApp/Info.plist;
				IPHONEOS_DEPLOYMENT_TARGET = 16.0;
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
				TARGETED_DEVICE_FAMILY = "1,2";
			}};
			name = Release;
		}};
		A10000000000000000000071 /* Debug */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
				ALWAYS_SEARCH_USER_PATHS = NO;
				ENABLE_STRICT_OBJC_MSGSEND = YES;
				IPHONEOS_DEPLOYMENT_TARGET = 16.0;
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
				IPHONEOS_DEPLOYMENT_TARGET = 16.0;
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
    r##"import SwiftUI
import Foundation
import UIKit
import AudioToolbox
import UserNotifications
import SQLite3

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

final class AionStore: ObservableObject {
    @Published var signals: [String: Any] = [:]
    @Published var activeScreens: [String: String] = [:]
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
    var rootBgHex: String = "#F8FAFC"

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
                activeScreens[routerId] = targetId
                if let screenUi = nodeMap[targetId] {
                    runNodeEvent(screenUi, eventName: "init", item: nil, index: nil)
                }
                return
            }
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
            if let g = handler["guard"] as? [String: Any],
               !truthy(evalExpr(g, res: nil, item: item, index: index)) { continue }
            chain.append(contentsOf: expandActionList(act, depth: 0))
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
        var idx = startIdx
        while idx < chain.count {
            let act = chain[idx]
            let actKind = act["action_kind"] as? String ?? ""
            if actKind == "generic" {
                let name = act["name"] as? String ?? ""
                let actArgs = act["args"] as? [[String: Any]] ?? []
                if let dot = name.firstIndex(of: ".") {
                    let alias = String(name[..<dot])
                    let method = String(name[name.index(after: dot)...])
                    let evArgs = actArgs.map { evalExpr($0, res: nil, item: item, index: index) }
                    _ = invokeSqlite(alias: alias, method: method, evArgs: evArgs)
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
                    let patchVal = evalExpr(actArgs[3], res: nil, item: item, index: index)
                    if let cur = signals[sigId] as? [Any], let patch = patchVal as? [String: Any] {
                        let next: [Any] = cur.map { el in
                            if var obj = el as? [String: Any], valuesEqual(obj[fieldName] ?? NSNull(), matchVal) {
                                for (k, v) in patch {
                                    obj[k] = v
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
                signals[sigId] = coerceSignalValue(sigId, evalExpr(act["value"] as? [String: Any], res: nil, item: item, index: index))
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

            var req = URLRequest(url: url)
            req.httpMethod = method
            req.timeoutInterval = 8
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            req.setValue("application/json", forHTTPHeaderField: "Accept")
            if let auth = authHeader {
                req.setValue(auth, forHTTPHeaderField: "Authorization")
            }
            if method != "GET" && method != "DELETE",
               let bodyData = try? JSONSerialization.data(withJSONObject: remaining) {
                req.httpBody = bodyData
            }

            let bindDict = act["bind"] as? [String: Any]
            let nextIdx = idx + 1
            URLSession.shared.dataTask(with: req) { [weak self] data, response, error in
                DispatchQueue.main.async {
                    guard let self = self else { return }
                    if let error = error {
                        self.triggerErr(ui: ui, events: events, item: item, index: index, fallback: error.localizedDescription)
                        return
                    }
                    let status = (response as? HTTPURLResponse)?.statusCode ?? 500
                    if status < 200 || status >= 300 {
                        self.triggerErr(ui: ui, events: events, item: item, index: index, fallback: "HTTP \(status)")
                        return
                    }
                    var parsedRes: Any = [:]
                    if let data = data, let json = try? JSONSerialization.jsonObject(with: data) {
                        parsedRes = json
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
            return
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
            if name == "res" { return res ?? [:] }
            if name == "item" { return item ?? [:] }
            if name == "index" { return index ?? 0 }
            return name
        case "member":
            if let val = kind["value"] as? [String: Any],
               let obj = evalExpr(val["object"] as? [String: Any], res: res, item: item, index: index) as? [String: Any],
               let field = val["field"] as? String {
                return obj[field] ?? ""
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
                    let offsetX = (geo.size.width - store.viewportWidth * scale) / 2
                    let offsetY = (geo.size.height - store.viewportHeight * scale) / 2

                    ZStack(alignment: .topLeading) {
                        ForEach(store.paintOrder, id: \.self) { id in
                            if store.isNodeVisible(id),
                               let box = store.boxes[id],
                               let ui = store.nodeMap[id],
                               (ui["node_type"] as? String) == "ui" {
                                AionNodeView(store: store, ui: ui, scale: scale)
                                    .frame(width: box.width * scale, height: box.height * scale)
                                    .position(
                                        x: offsetX + (box.x + box.width / 2) * scale,
                                        y: offsetY + (box.y + box.height / 2) * scale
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
            let options = store.extractSelectOptions(ui)
            let curVal = boundSig.map { store.signalString($0) } ?? ""
            let curLabel = options.first(where: { $0.value == curVal })?.label ?? curVal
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
        case "BTN":
            let radius = store.uiFloat(args, "r", 2, 8) * scale
            let bg = store.resolveColor(store.uiString(args, "bg", 3, "#2563EB"), "#2563EB")
            let borderRaw = store.uiStringOpt(args, "border", -1)
            let shadow = store.uiStringOpt(args, "shadow", -1)
            Button(action: { store.handleNodeClick(ui) }) {
                RoundedRectangle(cornerRadius: radius)
                    .fill(Color(aionHex: bg))
                    .overlay(
                        RoundedRectangle(cornerRadius: radius)
                            .stroke(
                                borderRaw != nil ? Color(aionHex: store.resolveColor(borderRaw, "#2563EB")) : Color.clear,
                                lineWidth: borderRaw != nil ? max(1, 1.5 * scale) : 0
                            )
                    )
                    .aionShadow(shadow, scale: scale)
            }
            .buttonStyle(.plain)
        case "INP":
            let radius = store.uiFloat(args, "r", 2, 8) * scale
            let bg = store.resolveColor(store.uiString(args, "bg", 3, "#FFFFFF"), "#FFFFFF")
            let borderHex = store.resolveColor(store.uiString(args, "border", -1, "#CBD5E1"), "#CBD5E1")
            let textCol = store.resolveColor(store.uiString(args, "color", -1, "#0F172A"), "#0F172A")
            let boundSig = store.uiStringOpt(args, "bind", 4)
            let inpType = store.uiString(args, "type", -1, "text").lowercased()
            let multiline = store.hasUiFlag(args, "multiline")
            let placeholder = store.resolveText(((bodyDict?["value"] as? [String: Any])?["template"] as? String) ?? "")
            let binding = Binding(
                get: { boundSig.map { store.signalString($0) } ?? "" },
                set: { newVal in
                    if let sig = boundSig {
                        store.setSignal(sig, value: newVal)
                    }
                }
            )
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
                            .stroke(Color(aionHex: borderHex), lineWidth: max(1, 1.5 * scale))
                    )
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
                        HStack(spacing: store.uiFloat(args, "gap", 1, 8) * scale) {
                            ForEach(Array(items.enumerated()), id: \.offset) { idx, elem in
                                AionDynamicRowView(store: store, tplId: tplId, item: elem, index: idx, scale: scale)
                            }
                        }
                    } else {
                        VStack(spacing: store.uiFloat(args, "gap", 1, 8) * scale) {
                            ForEach(Array(items.enumerated()), id: \.offset) { idx, elem in
                                AionDynamicRowView(store: store, tplId: tplId, item: elem, index: idx, scale: scale)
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
>>>>>>> 5f1bc0f21ce799cb0f8afc52593a55ca128324b2
