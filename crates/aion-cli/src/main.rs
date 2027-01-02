use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::Arc;

use aion_ast::DiagnosticReport;
use aion_checker::check_program;
use aion_cli::android::{build_android_aab, AndroidBuildOptions};
use aion_cli::android_dev::{list_android_devices, run_android_dev, AndroidDevOptions};
use aion_cli::conformance::run_conformance_suite;
use aion_cli::desktop::{build_desktop_app, DesktopBuildOptions, DesktopPlatform};
use aion_cli::embedded::{build_embedded_standalone, EmbeddedBuildOptions};
use aion_cli::esp32::{generate_esp32_project, Esp32BuildOptions, Esp32Chip};
use aion_cli::rt_build::{generate_rt_project, RtBuildOptions, RtTarget};
use aion_cli::ios::{build_ios_app, IosBuildOptions};
use aion_cli::lsp::serve_lsp_stdio;
use aion_cli::mcp::{auto_fix_source, serve_mcp_stdio};
use aion_cli::web::serve_web;
use aion_cli::server_build::{build_server, ServerBuildOptions};
use aion_cli::test_runner::run_program_tests;
use aion_cli::web_build::{build_web_bundle, ProjectMeta, WebBuildOptions};
use aion_cli::windows::{build_windows_exe, WindowsBuildOptions};
use aion_cli::ext_pkg::{
    cmd_ext_build, cmd_ext_catalog, cmd_ext_checkout, cmd_ext_export_repo, cmd_ext_new,
    cmd_ext_unlink, install_ext_smart, sync_ext_from_toml,
};
use aion_cli::{
    build_registry_with_ext_dir, build_sdk_registry, cmd_create, cmd_ext_inspect,
    cmd_ext_list, cmd_ext_remove, cmd_patch, global_ext_dir, local_ext_dir,
};
use aion_parser::{parse_file_with_includes, parse_program};
use aion_runtime_net::{
    ext_value_to_json, list_cli_tasks, read_self_bundle, run_bundled_server_cli, run_task_by_flag,
    serve, spawn_job_scheduler, EvalOutcome, RuntimeConfig,
};

fn find_manifests_dir(args: &[String]) -> PathBuf {
    args.windows(2)
        .find(|w| w[0] == "--manifests-dir")
        .map(|w| PathBuf::from(&w[1]))
        .unwrap_or_else(|| PathBuf::from("manifests"))
}

fn find_ext_dir(args: &[String]) -> Option<PathBuf> {
    args.windows(2)
        .find(|w| w[0] == "--ext-dir")
        .map(|w| PathBuf::from(&w[1]))
}

fn find_flag(args: &[String], flag: &str) -> Option<String> {
    args.windows(2)
        .find(|w| w[0] == flag)
        .map(|w| w[1].clone())
}

fn parse_android_dev_options(
    args: &[String],
    skip: usize,
    manifests_dir: &Path,
    ext_dir: Option<&Path>,
) -> AndroidDevOptions {
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let meta = ProjectMeta::load_from_dir(&cwd);

    // Find optional positional `.aion` file, skipping flag values (e.g. `-d Pixel_8`).
    let mut file_path: Option<PathBuf> = None;
    let mut i = skip;
    while i < args.len() {
        let a = args[i].as_str();
        if matches!(
            a,
            "-d" | "--device"
                | "--dev-port"
                | "--app-id"
                | "--name"
                | "--api-base-url"
                | "--out"
                | "--manifests-dir"
                | "--ext-dir"
        ) {
            i += 2;
            continue;
        }
        if !a.starts_with('-') {
            if a.ends_with(".aion") || file_path.is_none() {
                file_path = Some(PathBuf::from(a));
                if a.ends_with(".aion") {
                    break;
                }
            }
        }
        i += 1;
    }
    let file_path = file_path.unwrap_or_else(|| {
        PathBuf::from(meta.entry.clone().unwrap_or_else(|| "app.aion".to_string()))
    });

    let mut build_opts = AndroidBuildOptions::default();
    if let Some(ref name) = meta.name {
        build_opts.app_name = name.clone();
        let safe_pkg: String = name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if !safe_pkg.is_empty() {
            build_opts.app_id = format!("com.aion.{safe_pkg}");
        }
    }
    if let Some(ref app_id) = meta.app_id {
        build_opts.app_id = app_id.clone();
    }
    if let Some(ref ver) = meta.version {
        build_opts.version_name = ver.clone();
    }
    if let Some(bn) = meta.build_number {
        build_opts.version_code = bn;
    }
    if let Some(v) = find_flag(args, "--app-id") {
        build_opts.app_id = v;
    }
    if let Some(v) = find_flag(args, "--name") {
        build_opts.app_name = v;
    }
    if let Some(v) = find_flag(args, "--api-base-url") {
        build_opts.api_base_url = Some(v);
    }
    if let Some(v) = find_flag(args, "--out") {
        build_opts.out_dir = PathBuf::from(v);
    }
    build_opts.debug = true;
    build_opts.apk = true;

    let device = find_flag(args, "-d").or_else(|| find_flag(args, "--device"));
    let dev_port = find_flag(args, "--dev-port")
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(8081);

    AndroidDevOptions {
        file_path,
        device,
        dev_port,
        build_opts,
        manifests_dir: Some(manifests_dir.to_path_buf()),
        ext_dir: ext_dir.map(Path::to_path_buf),
    }
}

fn read_file_or_exit(path: &Path) -> String {
    match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "{{\"ok\":false,\"error\":\"failed to read {}: {}\"}}",
                path.display(),
                e
            );
            process::exit(1);
        }
    }
}

fn new_tokio_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Runtime::new().unwrap_or_else(|e| {
        let msg = serde_json::to_string(&format!("failed to create tokio runtime: {e}"))
            .unwrap_or_else(|_| "\"failed to create tokio runtime\"".to_string());
        eprintln!("{{\"ok\":false,\"error\":{msg}}}");
        process::exit(1);
    })
}

fn main() {
    // Self-stub fallback: if this `aion` executable carries an appended AIONBIN1 bundle,
    // immediately boot the embedded backend server instead of running CLI subcommands.
    match read_self_bundle() {
        Ok(Some(bundle)) => {
            let cli_args: Vec<String> = env::args().skip(1).collect();
            let reg = match build_sdk_registry() {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
                    process::exit(1);
                }
            };
            if let Err(e) = run_bundled_server_cli(bundle, reg, &cli_args) {
                eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
                process::exit(1);
            }
            return;
        }
        Ok(None) => {}
        Err(e) => {
            eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
            process::exit(1);
        }
    }

    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        eprintln!(
            "Usage:\n  aion create <name> [dir]\n  aion parse <file.aion>\n  aion check <file.aion> [--fix] [--manifests-dir <dir>] [--ext-dir <dir>]\n  aion fmt <file.aion> [--write]\n  aion test <file.aion> [--manifests-dir <dir>] [--ext-dir <dir>]\n  aion preview <file.aion> [--platform web|android|ios] [--mode render|capture|devices|command] [--viewport mobile|tablet|desktop|ipad] [--theme light|dark] [--screen #N_scr] [--seed '{{...}}'] [--steps '[...]'] [--out <path>]\n  aion patch <file.aion> <patch.json> [--write] [--manifests-dir <dir>]\n  aion conformance [--filter <name>]\n  aion ext <catalog|list|install|sync|checkout|build|new|unlink|export-repo|remove|inspect> [args...]\n  aion devices\n  aion dev android [file.aion] [-d|--device <serial|avd>] [--dev-port <port>] [--app-id <id>] [--name <name>] [--out <dir>]\n  aion build appbundle|apk [--release|--debug] [file.aion] [--app-id <id>] [--name <name>] [--out <dir>]\n  aion build ios|ipa [--release|--debug] [--simulator] [--no-codesign] [file.aion] [--bundle-id <id>] [--name <name>] [--team-id <id>] [--out <dir>]\n  aion build web [--release|--debug] [--wasm] [file.aion] [--name <name>] [--api-base-url <url>] [--out <dir>]\n  aion build windows|desktop|macos|linux [--release|--debug] [--generate-only] [--codegen-rust] [file.aion] [--name <name>] [--width <px>] [--height <px>] [--api-base-url <url>] [--out <dir>]\n  aion build server [--release|--debug] [--embed-web] [--codegen-rust] [--generate-only] [--offline] [--target <triple>] [file.aion] [--name <name>] [--out <dir>]\n  aion build esp32 [--chip esp32|esp32c3|esp32c6|esp32s3] [file.aion] [--out <dir>]\n  aion build rt [--target linux-rt|zephyr] [file.aion] [--out <dir>]\n  aion build embedded [--width <px>] [--height <px>] [--fullscreen] [--target <triple>] [--stub <path>] [--offline] [file.aion] [--name <name>] [--out <dir>]\n  aion run <file.aion> [--prod|--debug] [--web-dir <dir>|--no-web] [-d|--device <serial|avd>] [--manifests-dir <dir>] [--ext-dir <dir>]\n  aion web <file.aion> [--manifests-dir <dir>] [--ext-dir <dir>]\n  aion mcp [--manifests-dir <dir>] [--ext-dir <dir>]\n  aion lsp [--manifests-dir <dir>] [--ext-dir <dir>]"
        );
        process::exit(2);
    }

    let cmd = args[1].as_str();
    let manifests_dir = find_manifests_dir(&args);
    let ext_dir = find_ext_dir(&args);

    match cmd {
        "--version" | "-V" | "version" => {
            println!("aion {}", env!("CARGO_PKG_VERSION"));
        }
        "create" => {
            if args.len() < 3 {
                eprintln!("Usage: aion create <name> [dir]");
                process::exit(2);
            }
            let base_dir = args
                .get(3)
                .map(PathBuf::from)
                .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            match cmd_create(&args[2], &base_dir) {
                Ok(payload) => println!("{}", serde_json::to_string_pretty(&payload).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                Err(err) => {
                    println!("{{\"ok\":false,\"error\":\"{err}\"}}");
                    process::exit(1);
                }
            }
        }
        "preview" => {
            let mut file_arg: Option<String> = None;
            let mut platform = "web".to_string();
            let mut mode = "render".to_string();
            let mut viewport: Option<String> = None;
            let mut theme: Option<String> = None;
            let mut screen: Option<String> = None;
            let mut seed_json: Option<String> = None;
            let mut steps_json: Option<String> = None;
            let mut now_override: Option<String> = None;
            let mut output_path: Option<String> = None;
            let mut target_url: Option<String> = None;
            let mut device: Option<String> = None;
            let mut command_json: Option<String> = None;

            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--platform" | "-p" if i + 1 < args.len() => {
                        platform = args[i + 1].clone();
                        i += 2;
                    }
                    "--mode" | "-m" if i + 1 < args.len() => {
                        mode = args[i + 1].clone();
                        i += 2;
                    }
                    "--viewport" | "-v" if i + 1 < args.len() => {
                        viewport = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--theme" if i + 1 < args.len() => {
                        theme = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--screen" if i + 1 < args.len() => {
                        screen = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--seed" if i + 1 < args.len() => {
                        seed_json = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--steps" if i + 1 < args.len() => {
                        steps_json = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--now" if i + 1 < args.len() => {
                        now_override = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--out" | "-o" if i + 1 < args.len() => {
                        output_path = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--url" if i + 1 < args.len() => {
                        target_url = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--device" if i + 1 < args.len() => {
                        device = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--command" if i + 1 < args.len() => {
                        command_json = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--manifests-dir" | "--ext-dir" if i + 1 < args.len() => {
                        i += 2;
                    }
                    a if !a.starts_with('-') && file_arg.is_none() => {
                        file_arg = Some(a.to_string());
                        i += 1;
                    }
                    _ => {
                        i += 1;
                    }
                }
            }

            let mut payload_args = serde_json::json!({
                "platform": platform,
                "mode": mode,
            });
            if let Some(obj) = payload_args.as_object_mut() {
                if let Some(v) = viewport {
                    obj.insert("viewport".to_string(), serde_json::Value::String(v));
                }
                if let Some(v) = theme {
                    obj.insert("theme".to_string(), serde_json::Value::String(v));
                }
                if let Some(v) = screen {
                    obj.insert("screen".to_string(), serde_json::Value::String(v));
                }
                if let Some(v) = output_path {
                    obj.insert("output_path".to_string(), serde_json::Value::String(v));
                }
                if let Some(v) = target_url {
                    obj.insert("target_url".to_string(), serde_json::Value::String(v));
                }
                if let Some(v) = device {
                    obj.insert("device".to_string(), serde_json::Value::String(v));
                }
                if let Some(v) = now_override {
                    if let Ok(n) = v.trim().parse::<f64>() {
                        obj.insert("now".to_string(), serde_json::json!(n));
                    } else {
                        obj.insert("now".to_string(), serde_json::Value::String(v));
                    }
                }
                if let Some(raw) = seed_json {
                    let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap_or_else(|e| {
                        eprintln!("Invalid --seed JSON: {e}");
                        process::exit(2);
                    });
                    obj.insert("seed".to_string(), parsed);
                }
                if let Some(raw) = steps_json {
                    let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap_or_else(|e| {
                        eprintln!("Invalid --steps JSON: {e}");
                        process::exit(2);
                    });
                    obj.insert("steps".to_string(), parsed);
                }
                if let Some(raw) = command_json {
                    let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap_or_else(|e| {
                        eprintln!("Invalid --command JSON: {e}");
                        process::exit(2);
                    });
                    obj.insert("command".to_string(), parsed);
                }
            }

            let file_path = file_arg.as_deref().map(Path::new);
            let prog = if mode == "render" {
                let Some(path) = file_path else {
                    eprintln!("Usage: aion preview <file.aion> [--platform web|android|ios] [--mode render|capture|devices|command] [--viewport mobile|tablet|desktop|ipad] [--theme light|dark] [--screen #N_scr] [--seed '{{...}}'] [--steps '[...]'] [--out path.svg]");
                    process::exit(2);
                };
                match parse_file_with_includes(path) {
                    Ok(p) => Some(p),
                    Err(diags) => {
                        let report = DiagnosticReport::from_diagnostics(diags);
                        println!("{}", report.to_json_pretty().unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                        process::exit(1);
                    }
                }
            } else {
                None
            };

            match aion_cli::preview::run_preview(prog.as_ref(), file_path, &payload_args) {
                Ok((val, is_err)) => {
                    println!("{}", serde_json::to_string_pretty(&val).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                    if is_err {
                        process::exit(1);
                    }
                }
                Err(err) => {
                    println!(
                        "{}",
                        serde_json::json!({ "ok": false, "error": err })
                    );
                    process::exit(1);
                }
            }
        }
        "test" => {
            let file_arg = args
                .iter()
                .skip(2)
                .enumerate()
                .find_map(|(idx, a)| {
                    if a.starts_with('-') {
                        return None;
                    }
                    if idx > 0 {
                        let prev = args[2 + idx - 1].as_str();
                        if matches!(prev, "--manifests-dir" | "--ext-dir") {
                            return None;
                        }
                    }
                    Some(a.as_str())
                });
            let Some(file_arg) = file_arg else {
                eprintln!("Usage: aion test <file.aion> [--manifests-dir <dir>] [--ext-dir <dir>]");
                process::exit(2);
            };
            let prog = match parse_file_with_includes(Path::new(file_arg)) {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    println!("{}", report.to_json_pretty().unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                    process::exit(1);
                }
            };
            let reg = match build_registry_with_ext_dir(Some(manifests_dir.as_path()), ext_dir.as_deref()) {
                Ok(r) => Arc::new(r),
                Err(e) => {
                    println!("{{\"ok\":false,\"error\":\"{e}\"}}");
                    process::exit(1);
                }
            };
            let check_rep = check_program(&prog, &reg);
            if !check_rep.ok {
                println!("{}", check_rep.to_json_pretty().unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                process::exit(1);
            }
            let (report, ok) = run_program_tests(&prog, reg, RuntimeConfig::new());
            println!("{}", serde_json::to_string_pretty(&report).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
            if !ok {
                process::exit(1);
            }
        }
        "lsp" => {
            let reg = match build_registry_with_ext_dir(Some(manifests_dir.as_path()), ext_dir.as_deref()) {
                Ok(r) => Arc::new(r),
                Err(e) => {
                    eprintln!("aion lsp error: {e}");
                    process::exit(1);
                }
            };
            if let Err(e) = serve_lsp_stdio(reg) {
                eprintln!("aion lsp error: {e}");
                process::exit(1);
            }
        }
        "parse" => {
            if args.len() < 3 {
                eprintln!("Usage: aion parse <file.aion>");
                process::exit(2);
            }
            match parse_file_with_includes(Path::new(&args[2])) {
                Ok(prog) => println!("{}", serde_json::to_string_pretty(&prog).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    println!("{}", report.to_json_pretty().unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                    process::exit(1);
                }
            }
        }
        "check" => {
            let fix_mode = args.iter().any(|a| a == "--fix");
            let file_arg = args
                .iter()
                .skip(2)
                .enumerate()
                .find_map(|(idx, a)| {
                    if a.starts_with('-') {
                        return None;
                    }
                    if idx > 0 {
                        let prev = args[2 + idx - 1].as_str();
                        if matches!(prev, "--manifests-dir" | "--ext-dir") {
                            return None;
                        }
                    }
                    Some(a.as_str())
                });
            let Some(file_arg) = file_arg else {
                eprintln!("Usage: aion check <file.aion> [--fix] [--manifests-dir <dir>]");
                process::exit(2);
            };
            let target_path = Path::new(file_arg);
            let reg = build_registry_with_ext_dir(Some(&manifests_dir), ext_dir.as_deref())
                .unwrap_or_else(|e| {
                    eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
                    process::exit(1);
                });
            if fix_mode {
                let src = read_file_or_exit(target_path);
                let res = auto_fix_source(&src, target_path.parent(), &reg);
                if res.applied_fixes > 0 {
                    if let Some(ref formatted) = res.formatted_source {
                        if let Err(e) = fs::write(target_path, formatted) {
                            eprintln!("{{\"ok\":false,\"error\":\"failed to write {}: {e}\"}}", target_path.display());
                            process::exit(1);
                        }
                    }
                }
                let mut val = serde_json::to_value(&res.report).unwrap_or_else(|_| serde_json::json!({"ok": res.report.ok}));
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("applied_fixes".to_string(), serde_json::json!(res.applied_fixes));
                    if res.applied_fixes > 0 {
                        obj.insert(
                            "wrote_file".to_string(),
                            serde_json::json!(target_path.display().to_string()),
                        );
                    }
                }
                println!("{}", serde_json::to_string_pretty(&val).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                if !res.report.ok {
                    process::exit(1);
                }
            } else {
                let prog = match parse_file_with_includes(target_path) {
                    Ok(p) => p,
                    Err(diags) => {
                        let report = DiagnosticReport::from_diagnostics(diags);
                        println!("{}", report.to_json_pretty().unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                        process::exit(1);
                    }
                };
                let report = check_program(&prog, &reg);
                println!("{}", report.to_json_pretty().unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                if !report.ok {
                    process::exit(1);
                }
            }
        }
        "fmt" => {
            if args.len() < 3 {
                eprintln!("Usage: aion fmt <file.aion> [--write]");
                process::exit(2);
            }
            let target_file = Path::new(&args[2]);
            let src = read_file_or_exit(target_file);
            let prog = match parse_program(&src) {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    println!("{}", report.to_json_pretty().unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                    process::exit(1);
                }
            };
            let formatted = aion_ast::format_program(&prog);
            if args.iter().any(|a| a == "--write" || a == "-w") {
                if let Err(e) = fs::write(target_file, &formatted) {
                    eprintln!("{{\"ok\":false,\"error\":\"failed to write {}: {}\"}}", target_file.display(), e);
                    process::exit(1);
                }
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "ok": true,
                        "file": target_file.display().to_string(),
                        "bytes": formatted.len()
                    }))
                    .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                );
            } else {
                print!("{formatted}");
            }
        }
        "patch" => {
            if args.len() < 4 {
                eprintln!("Usage: aion patch <file.aion> <patch.json> [--write] [--manifests-dir <dir>]");
                process::exit(2);
            }
            let target_file = Path::new(&args[2]);
            let src = read_file_or_exit(target_file);
            let patch_json = read_file_or_exit(Path::new(&args[3]));
            let reg = build_registry_with_ext_dir(Some(&manifests_dir), ext_dir.as_deref()).unwrap_or_else(|e| {
                eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
                process::exit(1);
            });
            let (ok, out, patched_prog) = cmd_patch(&src, &patch_json, &reg);
            if ok && args.iter().any(|a| a == "--write" || a == "-w") {
                if let Some(prog) = patched_prog {
                    let formatted = aion_ast::format_program(&prog);
                    if let Err(e) = fs::write(target_file, formatted) {
                        eprintln!("{{\"ok\":false,\"error\":\"failed to write {}: {}\"}}", target_file.display(), e);
                        process::exit(1);
                    }
                }
            }
            println!("{out}");
            if !ok {
                process::exit(1);
            }
        }
        "build" => {
            if args.len() < 3 {
                eprintln!("Usage:\n  aion build appbundle [--release|--debug] [file.aion]\n  aion build web [--release|--debug] [file.aion]");
                process::exit(2);
            }
            let target = args[2].as_str();
            let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let cwd_meta = ProjectMeta::load_from_dir(&cwd);

            // Optional positional `.aion` path anywhere after `aion build <target>`
            // (if omitted, reads `entry` from `aion.toml` or `app.aion`).
            let file_path = args
                .iter()
                .skip(3)
                .find(|a| !a.starts_with('-') && a.ends_with(".aion"))
                .or_else(|| args.get(3).filter(|a| !a.starts_with('-')))
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(cwd_meta.entry.clone().unwrap_or_else(|| "app.aion".to_string()))
                });
            let project_dir = file_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(Path::to_path_buf)
                .unwrap_or_else(|| cwd.clone());
            let meta = if project_dir.join("aion.toml").is_file() {
                ProjectMeta::load_from_dir(&project_dir)
            } else {
                cwd_meta
            };

            let reg = build_registry_with_ext_dir(Some(&manifests_dir), ext_dir.as_deref()).unwrap_or_else(|e| {
                eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
                process::exit(1);
            });
            let prog = match parse_file_with_includes(&file_path) {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    println!("{}", report.to_json_pretty().unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                    process::exit(1);
                }
            };
            let report = check_program(&prog, &reg);
            if !report.ok {
                println!("{}", report.to_json_pretty().unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                process::exit(1);
            }

            let is_debug = args.iter().any(|a| a == "--debug");
            let is_release = args.iter().any(|a| a == "--release") || !is_debug;

            match target {
                "appbundle" | "android" | "apk" => {
                    let mut opts = AndroidBuildOptions::default();
                    opts.apk = target == "apk";
                    if let Some(ref name) = meta.name {
                        opts.app_name = name.clone();
                        let safe_pkg: String = name
                            .chars()
                            .filter(|c| c.is_ascii_alphanumeric())
                            .map(|c| c.to_ascii_lowercase())
                            .collect();
                        if !safe_pkg.is_empty() {
                            opts.app_id = format!("com.aion.{safe_pkg}");
                        }
                    }
                    if let Some(ref app_id) = meta.app_id {
                        opts.app_id = app_id.clone();
                    }
                    if let Some(ref ver) = meta.version {
                        opts.version_name = ver.clone();
                    }
                    if let Some(bn) = meta.build_number {
                        opts.version_code = bn;
                    }
                    if let Some(v) = find_flag(&args, "--app-id") {
                        opts.app_id = v;
                    }
                    if let Some(v) = find_flag(&args, "--name") {
                        opts.app_name = v;
                    }
                    if let Some(v) = find_flag(&args, "--version-code")
                        .or_else(|| find_flag(&args, "--build-number"))
                    {
                        opts.version_code = v.parse().unwrap_or(1);
                    }
                    if let Some(v) = find_flag(&args, "--version-name")
                        .or_else(|| find_flag(&args, "--version"))
                    {
                        opts.version_name = v;
                    }
                    if let Some(v) = find_flag(&args, "--api-base-url") {
                        opts.api_base_url = Some(v);
                    }
                    if let Some(v) = find_flag(&args, "--out") {
                        opts.out_dir = PathBuf::from(v);
                    }
                    if let Some(v) = find_flag(&args, "--keystore") {
                        opts.keystore = Some(PathBuf::from(v));
                    }
                    if let Some(v) = find_flag(&args, "--keystore-pass") {
                        opts.keystore_pass = Some(v);
                    }
                    if let Some(v) = find_flag(&args, "--key-alias") {
                        opts.key_alias = Some(v);
                    }
                    if let Some(v) = find_flag(&args, "--key-pass") {
                        opts.key_pass = Some(v);
                    }
                    opts.debug = is_debug;
                    opts.generate_only = args.iter().any(|a| a == "--generate-only");
                    opts.ext_dir = ext_dir.clone();
                    opts.project_dir = Some(project_dir.clone());

                    match build_android_aab(&prog, &opts) {
                        Ok(res) => println!("{}", serde_json::to_string_pretty(&res).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(err) => {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": false,
                                    "error": err
                                }))
                                .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                            );
                            process::exit(1);
                        }
                    }
                }
                "web" => {
                    let mut opts = WebBuildOptions::default();
                    if let Some(ref name) = meta.name {
                        opts.app_name = name.clone();
                    }
                    if let Some(ref ver) = meta.version {
                        opts.version_name = ver.clone();
                    }
                    if let Some(bn) = meta.build_number {
                        opts.build_number = bn;
                    }
                    if let Some(ref aion_v) = meta.aion_version {
                        opts.aion_version = aion_v.clone();
                    }
                    if let Some(v) = find_flag(&args, "--name") {
                        opts.app_name = v;
                    }
                    if let Some(v) = find_flag(&args, "--version")
                        .or_else(|| find_flag(&args, "--version-name"))
                    {
                        opts.version_name = v;
                    }
                    if let Some(v) = find_flag(&args, "--build-number")
                        .or_else(|| find_flag(&args, "--version-code"))
                    {
                        opts.build_number = v.parse().unwrap_or(1);
                    }
                    if let Some(v) = find_flag(&args, "--api-base-url") {
                        opts.api_base_url = Some(v);
                    }
                    if let Some(v) = find_flag(&args, "--out") {
                        opts.out_dir = PathBuf::from(v);
                    }
                    opts.release = is_release;
                    opts.wasm = args.iter().any(|a| a == "--wasm");
                    opts.ext_dir = ext_dir.clone();
                    opts.project_dir = Some(project_dir.clone());

                    match build_web_bundle(&prog, &opts) {
                        Ok(res) => println!("{}", serde_json::to_string_pretty(&res).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(err) => {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": false,
                                    "error": err
                                }))
                                .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                            );
                            process::exit(1);
                        }
                    }
                }
                "ios" | "ipa" => {
                    let mut opts = IosBuildOptions::default();
                    if let Some(ref name) = meta.name {
                        opts.app_name = name.clone();
                        let safe_pkg: String = name
                            .chars()
                            .filter(|c| c.is_ascii_alphanumeric())
                            .map(|c| c.to_ascii_lowercase())
                            .collect();
                        if !safe_pkg.is_empty() {
                            opts.bundle_id = format!("com.aion.{safe_pkg}");
                        }
                    }
                    if let Some(ref app_id) = meta.app_id {
                        opts.bundle_id = app_id.clone();
                    }
                    if let Some(ref ver) = meta.version {
                        opts.version_name = ver.clone();
                    }
                    if let Some(bn) = meta.build_number {
                        opts.build_number = bn;
                    }
                    if let Some(v) = find_flag(&args, "--bundle-id").or_else(|| find_flag(&args, "--app-id")) {
                        opts.bundle_id = v;
                    }
                    if let Some(v) = find_flag(&args, "--name") {
                        opts.app_name = v;
                    }
                    if let Some(v) = find_flag(&args, "--version").or_else(|| find_flag(&args, "--version-name")) {
                        opts.version_name = v;
                    }
                    if let Some(v) = find_flag(&args, "--build-number") {
                        opts.build_number = v.parse().unwrap_or(1);
                    }
                    if let Some(v) = find_flag(&args, "--team-id") {
                        opts.team_id = Some(v);
                    }
                    if let Some(v) = find_flag(&args, "--export-method") {
                        opts.export_method = v;
                    }
                    if let Some(v) = find_flag(&args, "--api-base-url") {
                        opts.api_base_url = Some(v);
                    }
                    if let Some(v) = find_flag(&args, "--out") {
                        opts.out_dir = PathBuf::from(v);
                    }
                    opts.debug = is_debug;
                    opts.simulator = args.iter().any(|a| a == "--simulator");
                    opts.ext_dir = ext_dir.clone();
                    opts.project_dir = Some(project_dir.clone());
                    opts.ipa = target == "ipa" || args.iter().any(|a| a == "--ipa");
                    opts.no_codesign = args.iter().any(|a| a == "--no-codesign");
                    opts.generate_only = args.iter().any(|a| a == "--generate-only");

                    match build_ios_app(&prog, &opts) {
                        Ok(res) => println!("{}", serde_json::to_string_pretty(&res).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(err) => {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": false,
                                    "error": err
                                }))
                                .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                            );
                            process::exit(1);
                        }
                    }
                }
                "windows" | "win" | "exe" => {
                    let mut opts = WindowsBuildOptions::default();
                    if let Some(ref name) = meta.name {
                        opts.app_name = name.clone();
                    }
                    if let Some(ref ver) = meta.version {
                        opts.version_name = ver.clone();
                    }
                    if let Some(bn) = meta.build_number {
                        opts.build_number = bn;
                    }
                    if let Some(ref aion_v) = meta.aion_version {
                        opts.aion_version = aion_v.clone();
                    }
                    if let Some(ref icon) = meta.icon {
                        opts.icon = Some(PathBuf::from(icon));
                    }
                    if let Some(v) = find_flag(&args, "--icon") {
                        opts.icon = Some(PathBuf::from(v));
                    }
                    if let Some(v) = find_flag(&args, "--name") {
                        opts.app_name = v;
                    }
                    if let Some(v) = find_flag(&args, "--version")
                        .or_else(|| find_flag(&args, "--version-name"))
                    {
                        opts.version_name = v;
                    }
                    if let Some(v) = find_flag(&args, "--build-number")
                        .or_else(|| find_flag(&args, "--version-code"))
                    {
                        opts.build_number = v.parse().unwrap_or(1);
                    }
                    if let Some(v) = find_flag(&args, "--width") {
                        opts.width = v.parse().unwrap_or(1280);
                    }
                    if let Some(v) = find_flag(&args, "--height") {
                        opts.height = v.parse().unwrap_or(820);
                    }
                    if let Some(v) = find_flag(&args, "--api-base-url") {
                        opts.api_base_url = Some(v);
                    }
                    if args.iter().any(|a| a == "--no-embed-backend") {
                        opts.embed_backend = false;
                    }
                    if let Some(v) = find_flag(&args, "--out") {
                        opts.out_dir = PathBuf::from(v);
                    }
                    opts.debug = is_debug;
                    opts.generate_only = args.iter().any(|a| a == "--generate-only");

                    match build_windows_exe(&prog, &opts) {
                        Ok(res) => println!("{}", serde_json::to_string_pretty(&res).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(err) => {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": false,
                                    "error": err
                                }))
                                .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                            );
                            process::exit(1);
                        }
                    }
                }
                "desktop" | "macos" | "mac" | "linux" => {
                    let mut opts = DesktopBuildOptions::default();
                    opts.platform = match target {
                        "macos" | "mac" => DesktopPlatform::Macos,
                        "linux" => DesktopPlatform::Linux,
                        _ => find_flag(&args, "--platform")
                            .map(|p| DesktopPlatform::parse(&p))
                            .transpose()
                            .unwrap_or_else(|err| {
                                println!(
                                    "{}",
                                    serde_json::to_string_pretty(&serde_json::json!({
                                        "ok": false,
                                        "error": err
                                    }))
                                    .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                                );
                                process::exit(1);
                            })
                            .unwrap_or(DesktopPlatform::Auto),
                    };
                    if let Some(ref name) = meta.name {
                        opts.app_name = name.clone();
                    }
                    if let Some(ref ver) = meta.version {
                        opts.version_name = ver.clone();
                    }
                    if let Some(bn) = meta.build_number {
                        opts.build_number = bn;
                    }
                    if let Some(ref aion_v) = meta.aion_version {
                        opts.aion_version = aion_v.clone();
                    }
                    if let Some(ref icon) = meta.icon {
                        opts.icon = Some(PathBuf::from(icon));
                    }
                    if let Some(v) = find_flag(&args, "--icon") {
                        opts.icon = Some(PathBuf::from(v));
                    }
                    if let Some(v) = find_flag(&args, "--name") {
                        opts.app_name = v;
                    }
                    if let Some(v) = find_flag(&args, "--version")
                        .or_else(|| find_flag(&args, "--version-name"))
                    {
                        opts.version_name = v;
                    }
                    if let Some(v) = find_flag(&args, "--build-number")
                        .or_else(|| find_flag(&args, "--version-code"))
                    {
                        opts.build_number = v.parse().unwrap_or(1);
                    }
                    if let Some(v) = find_flag(&args, "--width") {
                        opts.width = v.parse().unwrap_or(1280);
                    }
                    if let Some(v) = find_flag(&args, "--height") {
                        opts.height = v.parse().unwrap_or(820);
                    }
                    if let Some(v) = find_flag(&args, "--min-width") {
                        opts.min_width = v.parse().ok();
                    }
                    if let Some(v) = find_flag(&args, "--min-height") {
                        opts.min_height = v.parse().ok();
                    }
                    if args.iter().any(|a| a == "--no-resize") {
                        opts.resizable = false;
                    }
                    if let Some(v) = find_flag(&args, "--api-base-url") {
                        opts.api_base_url = Some(v);
                    }
                    if args.iter().any(|a| a == "--no-embed-backend") {
                        opts.embed_backend = false;
                    }
                    if let Some(v) = find_flag(&args, "--target") {
                        opts.target = Some(v);
                    }
                    if let Some(v) = find_flag(&args, "--stub") {
                        opts.stub_path = Some(PathBuf::from(v));
                    }
                    if let Some(v) = find_flag(&args, "--out") {
                        opts.out_dir = PathBuf::from(v);
                    } else if target == "macos" || target == "mac" {
                        opts.out_dir = PathBuf::from("build/macos");
                    } else if target == "linux" {
                        opts.out_dir = PathBuf::from("build/linux");
                    }
                    opts.ext_dir = find_ext_dir(&args);
                    opts.debug = is_debug;
                    opts.offline = args.iter().any(|a| a == "--offline");
                    opts.codegen_rust = args.iter().any(|a| a == "--codegen-rust");
                    opts.generate_only = args.iter().any(|a| a == "--generate-only");
                    opts.installer = args.iter().any(|a| a == "--installer");
                    opts.sign_identity = find_flag(&args, "--sign-identity");
                    opts.bundle_id = find_flag(&args, "--bundle-id").or_else(|| meta.app_id.clone());

                    match build_desktop_app(&prog, &opts) {
                        Ok(res) => println!("{}", serde_json::to_string_pretty(&res).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(err) => {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": false,
                                    "error": err
                                }))
                                .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                            );
                            process::exit(1);
                        }
                    }
                }
                "server" | "backend" => {
                    let mut opts = ServerBuildOptions::default();
                    if let Some(ref name) = meta.name {
                        opts.app_name = name.clone();
                    }
                    if let Some(ref ver) = meta.version {
                        opts.app_version = ver.clone();
                    }
                    if let Some(v) = find_flag(&args, "--name") {
                        opts.app_name = v;
                    }
                    if let Some(v) = find_flag(&args, "--out") {
                        opts.out_dir = PathBuf::from(v);
                    }
                    if let Some(v) = find_flag(&args, "--target") {
                        opts.target = Some(v);
                    }
                    if let Some(v) = find_flag(&args, "--stub") {
                        opts.stub_path = Some(PathBuf::from(v));
                    }
                    opts.debug = is_debug;
                    opts.generate_only = args.iter().any(|a| a == "--generate-only");
                    opts.offline = args.iter().any(|a| a == "--offline");
                    opts.embed_web = args.iter().any(|a| a == "--embed-web");
                    opts.codegen_rust = args.iter().any(|a| a == "--codegen-rust");
                    opts.ext_dir = ext_dir.clone();

                    match build_server(&prog, &opts) {
                        Ok(res) => println!("{}", serde_json::to_string_pretty(&res).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(err) => {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": false,
                                    "error": err
                                }))
                                .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                            );
                            process::exit(1);
                        }
                    }
                }
                "esp32" => {
                    let mut opts = Esp32BuildOptions::default();
                    if let Some(ref name) = meta.name {
                        opts.app_name = name.clone();
                    }
                    if let Some(v) = find_flag(&args, "--name") {
                        opts.app_name = v;
                    }
                    if let Some(v) = find_flag(&args, "--chip") {
                        opts.chip = Esp32Chip::parse(&v).unwrap_or_else(|err| {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": false,
                                    "error": err
                                }))
                                .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                            );
                            process::exit(1);
                        });
                    }
                    if let Some(v) = find_flag(&args, "--out") {
                        opts.out_dir = PathBuf::from(v);
                    }
                    if let Some(v) = find_flag(&args, "--port") {
                        opts.port = Some(v);
                    }
                    opts.generate_only = args.iter().any(|a| a == "--generate-only");
                    opts.flash = args.iter().any(|a| a == "--flash");

                    match generate_esp32_project(&prog, &opts) {
                        Ok(res) => println!("{}", serde_json::to_string_pretty(&res).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(err) => {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": false,
                                    "error": err
                                }))
                                .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                            );
                            process::exit(1);
                        }
                    }
                }
                "rt" => {
                    let mut opts = RtBuildOptions::default();
                    if let Some(ref name) = meta.name {
                        opts.app_name = name.clone();
                    }
                    if let Some(v) = find_flag(&args, "--name") {
                        opts.app_name = v;
                    }
                    if let Some(v) = find_flag(&args, "--target") {
                        opts.target = RtTarget::parse(&v).unwrap_or_else(|err| {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": false,
                                    "error": err
                                }))
                                .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                            );
                            process::exit(1);
                        });
                    }
                    if let Some(v) = find_flag(&args, "--out") {
                        opts.out_dir = PathBuf::from(v);
                    }
                    opts.generate_only = args.iter().any(|a| a == "--generate-only");

                    match generate_rt_project(&prog, &opts) {
                        Ok(res) => println!("{}", serde_json::to_string_pretty(&res).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(err) => {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": false,
                                    "error": err
                                }))
                                .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                            );
                            process::exit(1);
                        }
                    }
                }
                "embedded" => {
                    let mut opts = EmbeddedBuildOptions::default();
                    if let Some(ref name) = meta.name {
                        opts.app_name = name.clone();
                    }
                    if let Some(ref ver) = meta.version {
                        opts.app_version = ver.clone();
                    }
                    if let Some(v) = find_flag(&args, "--name") {
                        opts.app_name = v;
                    }
                    if let Some(v) = find_flag(&args, "--width") {
                        opts.width = v.parse().unwrap_or(800);
                    }
                    if let Some(v) = find_flag(&args, "--height") {
                        opts.height = v.parse().unwrap_or(480);
                    }
                    if let Some(v) = find_flag(&args, "--target") {
                        opts.target = Some(v);
                    }
                    if let Some(v) = find_flag(&args, "--stub") {
                        opts.stub_path = Some(PathBuf::from(v));
                    }
                    if let Some(v) = find_flag(&args, "--out") {
                        opts.out_dir = PathBuf::from(v);
                    }
                    opts.fullscreen = args.iter().any(|a| a == "--fullscreen");
                    opts.offline = args.iter().any(|a| a == "--offline");
                    opts.ext_dir = ext_dir.clone();

                    match build_embedded_standalone(&prog, &opts) {
                        Ok(res) => println!("{}", serde_json::to_string_pretty(&res).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(err) => {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": false,
                                    "error": err
                                }))
                                .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                            );
                            process::exit(1);
                        }
                    }
                }
                other => {
                    eprintln!("Unknown build target `{other}`. Expected `appbundle` (or `android`), `apk`, `ios`, `ipa`, `web`, `windows`, or `server`.");
                    process::exit(2);
                }
            }
        }
        "devices" => {
            let report = list_android_devices();
            println!("{}", serde_json::to_string_pretty(&report).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
        }
        "dev" => {
            if args.len() >= 3 && args[2] == "ios" {
                let file_path = args
                    .get(3)
                    .filter(|s| !s.starts_with('-'))
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("app.aion"));
                let dev_port = find_flag(&args, "--dev-port")
                    .and_then(|s| s.parse::<u16>().ok())
                    .unwrap_or(8788);
                let out_dir = find_flag(&args, "--out")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("build/ios-dev"));
                let opts = aion_cli::ios_dev::IosDevOptions {
                    file_path,
                    dev_port,
                    bundle_id: find_flag(&args, "--bundle-id")
                        .unwrap_or_else(|| "com.aion.app".to_string()),
                    app_name: find_flag(&args, "--name")
                        .unwrap_or_else(|| "AION App".to_string()),
                    api_base_url: find_flag(&args, "--api-base-url"),
                    out_dir,
                    ext_dir: ext_dir.clone(),
                    generate_only: args.iter().any(|a| a == "--generate-only"),
                };
                let rt = new_tokio_runtime();
                if let Err(err) = rt.block_on(aion_cli::ios_dev::run_ios_dev(opts)) {
                    eprintln!("{err}");
                    process::exit(1);
                }
            } else if args.len() < 3 || args[2] != "android" {
                eprintln!(
                    "Usage: aion dev <android|ios> [file.aion] [-d|--device <serial|avd>] [--dev-port <port>] [--app-id|--bundle-id <id>] [--name <name>] [--api-base-url <url>] [--out <dir>]"
                );
                process::exit(2);
            } else {
                let dev_opts = parse_android_dev_options(&args, 3, &manifests_dir, ext_dir.as_deref());
                let rt = new_tokio_runtime();
                if let Err(err) = rt.block_on(run_android_dev(dev_opts)) {
                    eprintln!("{err}");
                    process::exit(1);
                }
            }
        }
        "run" => {
            let is_android_device_run = args.get(2).map(String::as_str) == Some("android")
                || find_flag(&args, "-d").is_some()
                || find_flag(&args, "--device").is_some();
            if is_android_device_run {
                let skip = if args.get(2).map(String::as_str) == Some("android") {
                    3
                } else {
                    2
                };
                let dev_opts =
                    parse_android_dev_options(&args, skip, &manifests_dir, ext_dir.as_deref());
                let rt = new_tokio_runtime();
                if let Err(err) = rt.block_on(run_android_dev(dev_opts)) {
                    eprintln!("{err}");
                    process::exit(1);
                }
                return;
            }
            if args.len() < 3 {
                eprintln!("Usage: aion run <file.aion> [-d|--device <serial|avd>] [--prod|--debug] [--web-dir <dir>|--no-web] [--manifests-dir <dir>]");
                process::exit(2);
            }
            let app_file_path = Path::new(&args[2]);
            let src = read_file_or_exit(app_file_path);
            let reg = build_registry_with_ext_dir(Some(&manifests_dir), ext_dir.as_deref()).unwrap_or_else(|e| {
                eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
                process::exit(1);
            });
            let prog = match parse_program(&src) {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    println!("{}", report.to_json_pretty().unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                    process::exit(1);
                }
            };
            let report = check_program(&prog, &reg);
            if !report.ok {
                println!("{}", report.to_json_pretty().unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                process::exit(1);
            }
            let reg = Arc::new(reg);
            let mut config = RuntimeConfig::new();
            if args.iter().skip(3).any(|a| a == "--prod" || a == "--release") {
                config = config.with_env("AION_MODE", "prod");
            } else if args.iter().skip(3).any(|a| a == "--debug") {
                config = config.with_env("AION_MODE", "debug");
            }
            if args.iter().skip(3).any(|a| a == "--no-web") {
                config = config.with_env("AION_WEB_DIR", "none");
            } else if let Some(dir) = find_flag(&args, "--web-dir") {
                config = config.with_env("AION_WEB_DIR", dir);
            } else if config.get_env("AION_WEB_DIR").is_none() {
                let mut candidates = Vec::new();
                if let Some(parent) = app_file_path.parent().filter(|p| !p.as_os_str().is_empty()) {
                    candidates.push(parent.join("build").join("web"));
                }
                candidates.push(PathBuf::from("build").join("web"));
                if let Some(found) = candidates
                    .into_iter()
                    .find(|d| d.is_dir() && d.join("index.html").is_file())
                {
                    config = config.with_env("AION_WEB_DIR", found.display().to_string());
                }
            }
            let cli_tasks = list_cli_tasks(&prog);
            let matched_flags: Vec<String> = args
                .iter()
                .skip(3)
                .filter(|a| cli_tasks.iter().any(|(_, flag, _)| flag == *a))
                .cloned()
                .collect();

            if !matched_flags.is_empty() {
                let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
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
                                .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                            );
                        }
                        Ok(EvalOutcome::Next) => {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": true,
                                    "task": flag
                                }))
                                .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                            );
                        }
                        Ok(EvalOutcome::Err { status, message }) => {
                            eprintln!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": false,
                                    "task": flag,
                                    "status": status,
                                    "error": message
                                }))
                                .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                            );
                            process::exit(1);
                        }
                        Err(e) => {
                            eprintln!("{{\"ok\":false,\"task\":\"{flag}\",\"error\":\"{e}\"}}");
                            process::exit(1);
                        }
                    }
                }
                return;
            }

            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .unwrap_or_else(|e| {
                    eprintln!("{{\"ok\":false,\"error\":\"tokio runtime error: {e}\"}}");
                    process::exit(1);
                });
            let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let prog_arc = Arc::new(prog.clone());
            let reg_jobs = Arc::clone(&reg);
            let cfg_jobs = Arc::new(config.clone());
            let shut_jobs = Arc::clone(&shutdown);
            let res = rt.block_on(async move {
                let _job_handles = spawn_job_scheduler(prog_arc, reg_jobs, cfg_jobs, shut_jobs);
                serve(prog, reg, config).await
            });
            shutdown.store(true, std::sync::atomic::Ordering::SeqCst);
            if let Err(e) = res {
                eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
                process::exit(1);
            }
        }
        "web" => {
            if args.len() < 3 {
                eprintln!("Usage: aion web <file.aion> [--manifests-dir <dir>]");
                process::exit(2);
            }
            let web_file = PathBuf::from(&args[2]);
            let reg = build_registry_with_ext_dir(Some(&manifests_dir), ext_dir.as_deref()).unwrap_or_else(|e| {
                eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
                process::exit(1);
            });
            let prog = match parse_file_with_includes(&web_file) {
                Ok(p) => p,
                Err(diags) => {
                    let report = DiagnosticReport::from_diagnostics(diags);
                    println!("{}", report.to_json_pretty().unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                    process::exit(1);
                }
            };
            let report = check_program(&prog, &reg);
            if !report.ok {
                println!("{}", report.to_json_pretty().unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                process::exit(1);
            }
            let open_browser = !args.iter().any(|a| a == "--no-open");
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .unwrap_or_else(|e| {
                    eprintln!("{{\"ok\":false,\"error\":\"tokio runtime error: {e}\"}}");
                    process::exit(1);
                });
            if let Err(e) = rt.block_on(serve_web(
                Some(web_file),
                prog,
                Arc::new(reg),
                RuntimeConfig::new(),
                open_browser,
            )) {
                eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
                process::exit(1);
            }
        }
        "ext" => {
            if args.len() < 3 {
                eprintln!(
                    "Usage:\n  aion ext catalog [--query <q>]\n  aion ext list [--ext-dir <dir>]\n  aion ext install <org/pkg[@ver] | github.com/owner/repo[@tag] | local-dir> [--global]\n  aion ext sync [--global]\n  aion ext checkout <org/pkg | github.com/owner/repo | local-dir> [--dir <path>]\n  aion ext build <org/pkg | local-dir> [--no-install] [--global]\n  aion ext new <org/pkg> [--template wasm|hybrid|c-rt] [--dir <path>]\n  aion ext unlink <org/pkg>\n  aion ext export-repo <org/pkg> [--out <dir>]\n  aion ext remove <org/pkg> [--global]\n  aion ext inspect <org/pkg> [version]"
                );
                process::exit(2);
            }
            let sub = args[2].as_str();
            let is_global = args.iter().any(|a| a == "--global" || a == "-g");
            let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let resolve_target_root = |global: bool| -> PathBuf {
                if global {
                    global_ext_dir().unwrap_or_else(|| {
                        eprintln!("{{\"ok\":false,\"error\":\"cannot resolve user home directory\"}}");
                        process::exit(1);
                    })
                } else {
                    local_ext_dir()
                }
            };
            match sub {
                "catalog" => {
                    let reg = build_registry_with_ext_dir(Some(&manifests_dir), ext_dir.as_deref())
                        .unwrap_or_else(|e| {
                            eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
                            process::exit(1);
                        });
                    let q = find_flag(&args, "--query").or_else(|| {
                        args.get(3).filter(|a| !a.starts_with('-')).cloned()
                    });
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&cmd_ext_catalog(&reg, q.as_deref(), &cwd))
                            .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                    );
                }
                "list" => {
                    let reg = build_registry_with_ext_dir(Some(&manifests_dir), ext_dir.as_deref())
                        .unwrap_or_else(|e| {
                            eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
                            process::exit(1);
                        });
                    println!("{}", serde_json::to_string_pretty(&cmd_ext_list(&reg)).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                }
                "install" => {
                    if args.len() < 4 {
                        eprintln!("Usage: aion ext install <org/pkg[@ver] | github.com/owner/repo[@tag] | local-dir> [--global]");
                        process::exit(2);
                    }
                    let source = &args[3];
                    let target_root = resolve_target_root(is_global);
                    let toml_path = cwd.join("aion.toml");
                    let project_toml = if !is_global && toml_path.is_file() {
                        Some(toml_path.as_path())
                    } else {
                        None
                    };
                    match install_ext_smart(source, &target_root, project_toml, &cwd) {
                        Ok(out) => println!("{}", serde_json::to_string_pretty(&out).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(e) => {
                            eprintln!("{{\"ok\":false,\"error\":{}}}", serde_json::to_string(&e).unwrap_or_else(|_| "\"error\"".to_string()));
                            process::exit(1);
                        }
                    }
                }
                "sync" => {
                    let target_root = resolve_target_root(is_global);
                    match sync_ext_from_toml(Path::new("aion.toml"), &target_root) {
                        Ok(out) => println!("{}", serde_json::to_string_pretty(&out).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(e) => {
                            eprintln!("{{\"ok\":false,\"error\":{}}}", serde_json::to_string(&e).unwrap_or_else(|_| "\"error\"".to_string()));
                            process::exit(1);
                        }
                    }
                }
                "checkout" => {
                    if args.len() < 4 {
                        eprintln!("Usage: aion ext checkout <org/pkg | github.com/owner/repo | local-dir> [--dir <path>]");
                        process::exit(2);
                    }
                    let custom_dir = find_flag(&args, "--dir").map(PathBuf::from);
                    match cmd_ext_checkout(&args[3], custom_dir.as_deref(), &cwd) {
                        Ok(out) => println!("{}", serde_json::to_string_pretty(&out).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(e) => {
                            eprintln!("{{\"ok\":false,\"error\":{}}}", serde_json::to_string(&e).unwrap_or_else(|_| "\"error\"".to_string()));
                            process::exit(1);
                        }
                    }
                }
                "build" => {
                    if args.len() < 4 {
                        eprintln!("Usage: aion ext build <org/pkg | local-dir> [--no-install] [--global]");
                        process::exit(2);
                    }
                    let install = !args.iter().any(|a| a == "--no-install");
                    let target_root = resolve_target_root(is_global);
                    match cmd_ext_build(&args[3], &cwd, &target_root, install) {
                        Ok(out) => println!("{}", serde_json::to_string_pretty(&out).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(e) => {
                            eprintln!("{{\"ok\":false,\"error\":{}}}", serde_json::to_string(&e).unwrap_or_else(|_| "\"error\"".to_string()));
                            process::exit(1);
                        }
                    }
                }
                "new" => {
                    if args.len() < 4 {
                        eprintln!("Usage: aion ext new <org/pkg> [--template wasm|hybrid|c-rt] [--dir <path>]");
                        process::exit(2);
                    }
                    let module_id = &args[3];
                    let template = find_flag(&args, "--template").unwrap_or_else(|| "wasm".to_string());
                    let default_name = module_id
                        .split_once('/')
                        .map(|(_, pkg)| format!("aion-ext-{pkg}"))
                        .unwrap_or_else(|| "aion-ext-plugin".to_string());
                    let out_dir = find_flag(&args, "--dir")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| cwd.join(&default_name));
                    match cmd_ext_new(module_id, &template, &out_dir, Some(&cwd)) {
                        Ok(out) => println!("{}", serde_json::to_string_pretty(&out).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(e) => {
                            eprintln!("{{\"ok\":false,\"error\":{}}}", serde_json::to_string(&e).unwrap_or_else(|_| "\"error\"".to_string()));
                            process::exit(1);
                        }
                    }
                }
                "unlink" => {
                    if args.len() < 4 {
                        eprintln!("Usage: aion ext unlink <org/pkg>");
                        process::exit(2);
                    }
                    match cmd_ext_unlink(&args[3], &cwd) {
                        Ok(out) => println!("{}", serde_json::to_string_pretty(&out).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(e) => {
                            eprintln!("{{\"ok\":false,\"error\":{}}}", serde_json::to_string(&e).unwrap_or_else(|_| "\"error\"".to_string()));
                            process::exit(1);
                        }
                    }
                }
                "export-repo" => {
                    if args.len() < 4 {
                        eprintln!("Usage: aion ext export-repo <org/pkg> [--out <dir>]");
                        process::exit(2);
                    }
                    let module_id = &args[3];
                    let default_name = module_id
                        .split_once('/')
                        .map(|(_, pkg)| format!("aion-ext-{pkg}"))
                        .unwrap_or_else(|| "aion-ext-export".to_string());
                    let out_dir = find_flag(&args, "--out")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| cwd.join("exports").join(&default_name));
                    match cmd_ext_export_repo(module_id, &cwd, &out_dir) {
                        Ok(out) => println!("{}", serde_json::to_string_pretty(&out).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(e) => {
                            eprintln!("{{\"ok\":false,\"error\":{}}}", serde_json::to_string(&e).unwrap_or_else(|_| "\"error\"".to_string()));
                            process::exit(1);
                        }
                    }
                }
                "remove" => {
                    if args.len() < 4 {
                        eprintln!("Usage: aion ext remove <org/pkg> [--global]");
                        process::exit(2);
                    }
                    let target_root = resolve_target_root(is_global);
                    match cmd_ext_remove(&args[3], &target_root) {
                        Ok(out) => println!("{}", serde_json::to_string_pretty(&out).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(e) => {
                            eprintln!("{{\"ok\":false,\"error\":{}}}", serde_json::to_string(&e).unwrap_or_else(|_| "\"error\"".to_string()));
                            process::exit(1);
                        }
                    }
                }
                "inspect" => {
                    if args.len() < 4 {
                        eprintln!("Usage: aion ext inspect <org/pkg> [version]");
                        process::exit(2);
                    }
                    let reg = build_registry_with_ext_dir(Some(&manifests_dir), ext_dir.as_deref())
                        .unwrap_or_else(|e| {
                            eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
                            process::exit(1);
                        });
                    let ver = args.get(4).filter(|a| !a.starts_with('-')).map(String::as_str);
                    match cmd_ext_inspect(&reg, &args[3], ver) {
                        Ok(out) => println!("{}", serde_json::to_string_pretty(&out).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                        Err(e) => {
                            eprintln!("{{\"ok\":false,\"error\":{}}}", serde_json::to_string(&e).unwrap_or_else(|_| "\"error\"".to_string()));
                            process::exit(1);
                        }
                    }
                }
                other => {
                    eprintln!("Unknown `aion ext` subcommand `{other}`. Expected: catalog | list | install | sync | checkout | build | new | unlink | export-repo | remove | inspect");
                    process::exit(2);
                }
            }
        }
        "rt" => {
            if args.len() < 4 || (args[2] != "bench" && args[2] != "monitor" && args[2] != "set") {
                eprintln!("Usage:\n  aion rt bench <file.aion> [--ticks N]\n  aion rt monitor <file.aion> [--name <app>] [--job #JOB_...] [--samples N] [--interval-ms M]\n  aion rt set <file.aion> #S_k=v [...] [--name <app>] [--job #JOB_...]");
                process::exit(2);
            }
            let sub = args[2].as_str();
            let input_path = PathBuf::from(&args[3]);
            let prog = aion_parser::parse_file_with_includes(&input_path).unwrap_or_else(|e| {
                eprintln!(
                    "{{\"ok\":false,\"error\":{}}}",
                    serde_json::to_string(&format!("{e:?}")).unwrap_or_else(|_| "\"error\"".to_string())
                );
                process::exit(1);
            });
            if sub == "bench" {
                let ticks: u64 = find_flag(&args, "--ticks")
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(500);
                match aion_cli::rt_build::run_rt_bench(&prog, ticks) {
                    Ok(results) => {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "ok": true,
                                "jobs": results
                            }))
                            .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                        );
                    }
                    Err(err) => {
                        eprintln!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "ok": false,
                                "error": err
                            }))
                            .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                        );
                        process::exit(1);
                    }
                }
            } else if sub == "set" {
                let meta = aion_cli::web_build::ProjectMeta::load_from_dir(
                    input_path.parent().unwrap_or_else(|| Path::new(".")),
                );
                let app_name = find_flag(&args, "--name")
                    .or(meta.name)
                    .unwrap_or_else(|| "aion_rt_controller".to_string());
                let job_filter = find_flag(&args, "--job");
                let mut assignments: Vec<(String, String)> = Vec::new();
                for arg in &args[4..] {
                    if arg.starts_with("--") {
                        continue;
                    }
                    if let Some((k, v)) = arg.split_once('=') {
                        if k.starts_with("#S") {
                            assignments.push((k.to_string(), v.to_string()));
                        }
                    }
                }
                match aion_cli::rt_build::run_rt_set(
                    &prog,
                    &app_name,
                    job_filter.as_deref(),
                    &assignments,
                ) {
                    Ok(val) => println!("{}", serde_json::to_string_pretty(&val).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))),
                    Err(err) => {
                        eprintln!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "ok": false,
                                "error": err
                            }))
                            .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                        );
                        process::exit(1);
                    }
                }
            } else {
                let meta = aion_cli::web_build::ProjectMeta::load_from_dir(
                    input_path.parent().unwrap_or_else(|| Path::new(".")),
                );
                let app_name = find_flag(&args, "--name")
                    .or(meta.name)
                    .unwrap_or_else(|| "aion_rt_controller".to_string());
                let job_filter = find_flag(&args, "--job");
                let samples: u64 = find_flag(&args, "--samples")
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(10);
                let interval_ms: u64 = find_flag(&args, "--interval-ms")
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(100);
                match aion_cli::rt_build::run_rt_monitor(
                    &prog,
                    &app_name,
                    job_filter.as_deref(),
                    samples,
                    interval_ms,
                ) {
                    Ok(snaps) => {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "ok": true,
                                "samples": snaps
                            }))
                            .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                        );
                    }
                    Err(err) => {
                        eprintln!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "ok": false,
                                "error": err
                            }))
                            .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}"))
                        );
                        process::exit(1);
                    }
                }
            }
        }
        "migrate" => {
            if args.len() < 3 {
                eprintln!("Usage: aion migrate <file.aion> [--dialect sqlite|postgres] [--from <old.aion>] [--out <file.sql>]");
                process::exit(2);
            }
            let input_path = PathBuf::from(&args[2]);
            let dialect = find_flag(&args, "--dialect")
                .map(|d| aion_cli::migrate::SqlDialect::parse(&d))
                .transpose()
                .unwrap_or_else(|e| {
                    eprintln!("{{\"ok\":false,\"error\":{}}}", serde_json::to_string(&e).unwrap_or_else(|_| "\"error\"".to_string()));
                    process::exit(2);
                })
                .unwrap_or(aion_cli::migrate::SqlDialect::Sqlite);
            let prog = aion_parser::parse_file_with_includes(&input_path).unwrap_or_else(|e| {
                eprintln!("{{\"ok\":false,\"error\":{}}}", serde_json::to_string(&format!("{e:?}")).unwrap_or_else(|_| "\"error\"".to_string()));
                process::exit(1);
            });
            let prev = find_flag(&args, "--from").map(|fp| {
                aion_parser::parse_file_with_includes(&PathBuf::from(fp)).unwrap_or_else(|e| {
                    eprintln!("{{\"ok\":false,\"error\":{}}}", serde_json::to_string(&format!("{e:?}")).unwrap_or_else(|_| "\"error\"".to_string()));
                    process::exit(1);
                })
            });
            let plan = aion_cli::migrate::generate_sql_migration(&prog, dialect, prev.as_ref());
            if let Some(op) = find_flag(&args, "--out").map(PathBuf::from) {
                if let Some(parent) = op.parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = fs::create_dir_all(parent);
                    }
                }
                if let Err(e) = fs::write(&op, &plan.sql) {
                    eprintln!("failed to write `{}`: {e}", op.display());
                    process::exit(1);
                }
                println!("{}", serde_json::to_string_pretty(&plan).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
            } else {
                print!("{}", plan.sql);
            }
        }
        "import" => {
            if args.len() < 4 {
                eprintln!("Usage: aion import <openapi|sql|proto> <input_file_or_dir> [--out <file.aion>] [--url <base_url>]");
                process::exit(2);
            }
            let fmt_kind = args[2].as_str();
            let input_path = PathBuf::from(&args[3]);
            let out_path = find_flag(&args, "--out").map(PathBuf::from);
            let url_override = find_flag(&args, "--url");
            let raw = if fmt_kind == "proto" && input_path.is_dir() {
                let mut combined = String::new();
                let mut entries: Vec<PathBuf> = fs::read_dir(&input_path)
                    .unwrap_or_else(|e| {
                        eprintln!("failed to read dir `{}`: {e}", input_path.display());
                        process::exit(1);
                    })
                    .filter_map(|e| e.ok().map(|x| x.path()))
                    .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("proto"))
                    .collect();
                entries.sort();
                for p in entries {
                    let s = fs::read_to_string(&p).unwrap_or_else(|e| {
                        eprintln!("failed to read `{}`: {e}", p.display());
                        process::exit(1);
                    });
                    combined.push_str(&s);
                    combined.push('\n');
                }
                combined
            } else {
                fs::read_to_string(&input_path).unwrap_or_else(|e| {
                    eprintln!("failed to read `{}`: {e}", input_path.display());
                    process::exit(1);
                })
            };
            let result = match fmt_kind {
                "openapi" => aion_cli::import::import_openapi_json(&raw, url_override.as_deref()),
                "sql" | "sqlite" => aion_cli::import::import_sql_ddl(&raw),
                "proto" => aion_cli::import::import_proto_schema(&raw),
                other => Err(format!("unknown import format `{other}` (expected `openapi`, `sql`, or `proto`)")),
            };
            match result {
                Ok(mut summary) => {
                    if let Some(op) = out_path {
                        if let Some(parent) = op.parent() {
                            if !parent.as_os_str().is_empty() {
                                let _ = fs::create_dir_all(parent);
                            }
                        }
                        if let Err(e) = fs::write(&op, &summary.source) {
                            eprintln!("failed to write `{}`: {e}", op.display());
                            process::exit(1);
                        }
                        summary.output_path = Some(op.display().to_string());
                        println!("{}", serde_json::to_string_pretty(&summary).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                    } else {
                        print!("{}", summary.source);
                    }
                }
                Err(e) => {
                    eprintln!("{{\"ok\":false,\"error\":{}}}", serde_json::to_string(&e).unwrap_or_else(|_| "\"error\"".to_string()));
                    process::exit(1);
                }
            }
        }
        "conformance" => {
            let filter = find_flag(&args, "--filter");
            match run_conformance_suite(filter.as_deref()) {
                Ok(report) => {
                    println!("{}", serde_json::to_string_pretty(&report).unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization failed: {e}\"}}")));
                    if report.get("ok").and_then(|v| v.as_bool()) != Some(true) {
                        process::exit(1);
                    }
                }
                Err(e) => {
                    eprintln!("{{\"ok\":false,\"error\":{}}}", serde_json::to_string(&e).unwrap_or_else(|_| "\"error\"".to_string()));
                    process::exit(1);
                }
            }
        }
        "mcp" => {
            let reg = build_registry_with_ext_dir(Some(&manifests_dir), ext_dir.as_deref())
                .unwrap_or_else(|e| {
                    eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
                    process::exit(1);
                });
            let stdin = io::stdin();
            let stdout = io::stdout();
            if let Err(e) = serve_mcp_stdio(stdin.lock(), stdout.lock(), &reg) {
                eprintln!("MCP stdio error: {e}");
                process::exit(1);
            }
        }
        other => {
            eprintln!("Unknown command `{other}`. Expected: parse | check | patch | run | mcp");
            process::exit(2);
        }
    }
}
