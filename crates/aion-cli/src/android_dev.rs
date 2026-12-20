use std::collections::HashSet;
use std::fs;
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use aion_ast::NodeKind;
use aion_checker::check_program;
use aion_ext::ExtRegistry;
use aion_parser::parse_file_with_includes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::watch;

use crate::android::{
    build_android_aab, build_android_bundle_payload, detect_android_sdk, AndroidBuildOptions,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConnectedAndroidDevice {
    pub serial: String,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub is_emulator: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avd_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AndroidAvdInfo {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running_serial: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AndroidDevicesReport {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sdk_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adb_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emulator_path: Option<String>,
    pub connected: Vec<ConnectedAndroidDevice>,
    pub emulators: Vec<AndroidAvdInfo>,
}

#[derive(Debug, Clone)]
pub struct AndroidDevOptions {
    pub file_path: PathBuf,
    pub device: Option<String>,
    pub dev_port: u16,
    pub build_opts: AndroidBuildOptions,
    pub manifests_dir: Option<PathBuf>,
    pub ext_dir: Option<PathBuf>,
}

/// Locates the `adb` binary via PATH or the detected Android SDK (`platform-tools/adb`).
pub fn detect_adb_bin() -> Option<PathBuf> {
    let bin = if cfg!(windows) { "adb.exe" } else { "adb" };
    if let Some(sdk) = detect_android_sdk() {
        let candidate = sdk.join("platform-tools").join(bin);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if Command::new(bin)
        .arg("version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        return Some(PathBuf::from(bin));
    }
    None
}

/// Locates the Android `emulator` binary via PATH or the detected Android SDK (`emulator/emulator`).
pub fn detect_emulator_bin() -> Option<PathBuf> {
    let bin = if cfg!(windows) {
        "emulator.exe"
    } else {
        "emulator"
    };
    if let Some(sdk) = detect_android_sdk() {
        let candidate = sdk.join("emulator").join(bin);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if Command::new(bin)
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        return Some(PathBuf::from(bin));
    }
    None
}

/// Parses `adb devices -l` output into structured connected devices.
pub fn parse_adb_devices_output(stdout: &str) -> Vec<ConnectedAndroidDevice> {
    let mut devices = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("List of devices")
            || trimmed.starts_with('*')
        {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(serial) = parts.next() else {
            continue;
        };
        let Some(state) = parts.next() else {
            continue;
        };
        let mut model = None;
        for token in parts {
            if let Some(m) = token.strip_prefix("model:") {
                model = Some(m.replace('_', " "));
            }
        }
        let is_emulator = serial.starts_with("emulator-");
        devices.push(ConnectedAndroidDevice {
            serial: serial.to_string(),
            state: state.to_string(),
            model,
            is_emulator,
            avd_name: None,
        });
    }
    devices
}

/// Parses `emulator -list-avds` output into AVD names.
pub fn parse_emulator_avds_output(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("INFO") && !l.starts_with("WARNING"))
        .map(str::to_string)
        .collect()
}

fn query_emulator_avd_name(adb: &Path, serial: &str) -> Option<String> {
    let out = Command::new(adb)
        .args(["-s", serial, "emu", "avd", "name"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && *l != "OK")
        .map(str::to_string)
}

/// Lists all connected Android devices (`adb devices -l`) and configured Android Studio AVDs
/// (`emulator -list-avds`).
pub fn list_android_devices() -> AndroidDevicesReport {
    let sdk_dir = detect_android_sdk();
    let adb_path = detect_adb_bin();
    let emulator_path = detect_emulator_bin();

    let mut connected = Vec::new();
    if let Some(ref adb) = adb_path {
        if let Ok(out) = Command::new(adb).args(["devices", "-l"]).output() {
            if out.status.success() {
                connected = parse_adb_devices_output(&String::from_utf8_lossy(&out.stdout));
                for dev in &mut connected {
                    if dev.is_emulator && dev.state == "device" {
                        dev.avd_name = query_emulator_avd_name(adb, &dev.serial);
                    }
                }
            }
        }
    }

    let mut emulators = Vec::new();
    if let Some(ref emu) = emulator_path {
        if let Ok(out) = Command::new(emu).arg("-list-avds").output() {
            if out.status.success() {
                for name in parse_emulator_avds_output(&String::from_utf8_lossy(&out.stdout)) {
                    let running_serial = connected
                        .iter()
                        .find(|d| d.state == "device" && d.avd_name.as_deref() == Some(name.as_str()))
                        .map(|d| d.serial.clone());
                    emulators.push(AndroidAvdInfo {
                        name,
                        running_serial,
                    });
                }
            }
        }
    }

    AndroidDevicesReport {
        ok: adb_path.is_some(),
        sdk_dir: sdk_dir.map(|p| p.display().to_string()),
        adb_path: adb_path.map(|p| p.display().to_string()),
        emulator_path: emulator_path.map(|p| p.display().to_string()),
        connected,
        emulators,
    }
}

fn wait_for_emulator_boot(adb: &Path, serial: &str, timeout: Duration) -> Result<(), String> {
    let start = Instant::now();
    loop {
        if start.elapsed() > timeout {
            return Err(format!(
                "timed out waiting for Android emulator `{serial}` to finish booting"
            ));
        }
        let out = Command::new(adb)
            .args(["-s", serial, "shell", "getprop", "sys.boot_completed"])
            .output();
        if let Ok(out) = out {
            if out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "1" {
                return Ok(());
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn launch_avd_and_wait(adb: &Path, emulator: &Path, avd_name: &str) -> Result<String, String> {
    let before: HashSet<String> = list_android_devices()
        .connected
        .into_iter()
        .map(|d| d.serial)
        .collect();

    eprintln!("[AION] Arrancando emulador Android `{avd_name}`...");
    Command::new(emulator)
        .args(["-avd", avd_name, "-no-boot-anim"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to launch emulator `{avd_name}`: {e}"))?;

    let start = Instant::now();
    let timeout = Duration::from_secs(120);
    let serial = loop {
        if start.elapsed() > timeout {
            return Err(format!(
                "timed out waiting for emulator `{avd_name}` to register with adb"
            ));
        }
        let current = list_android_devices();
        if let Some(found) = current.connected.iter().find(|d| {
            d.is_emulator
                && d.state == "device"
                && (d.avd_name.as_deref() == Some(avd_name) || !before.contains(&d.serial))
        }) {
            break found.serial.clone();
        }
        std::thread::sleep(Duration::from_secs(1));
    };

    eprintln!("[AION] Esperando arranque completo de `{serial}`...");
    wait_for_emulator_boot(adb, &serial, Duration::from_secs(120))?;
    Ok(serial)
}

/// Resolves a target device serial: reuses an already-connected device/emulator, or automatically
/// boots the requested (or first available) Android Studio AVD.
pub fn ensure_android_device(requested: Option<&str>) -> Result<(PathBuf, String), String> {
    let adb = detect_adb_bin().ok_or_else(|| {
        "adb not found. Set ANDROID_HOME or install Android SDK Platform-Tools in ~/Library/Android/sdk."
            .to_string()
    })?;
    let report = list_android_devices();

    if let Some(target) = requested {
        // 1. Exact connected serial match
        if let Some(dev) = report
            .connected
            .iter()
            .find(|d| d.serial == target && d.state == "device")
        {
            return Ok((adb, dev.serial.clone()));
        }
        // 2. Running emulator matching AVD name
        if let Some(dev) = report
            .connected
            .iter()
            .find(|d| d.state == "device" && d.avd_name.as_deref() == Some(target))
        {
            return Ok((adb, dev.serial.clone()));
        }
        // 3. Offline AVD -> launch it
        if report.emulators.iter().any(|e| e.name == target) {
            let emu = detect_emulator_bin().ok_or_else(|| {
                "Android emulator binary not found in SDK (`emulator/emulator`).".to_string()
            })?;
            let serial = launch_avd_and_wait(&adb, &emu, target)?;
            return Ok((adb, serial));
        }
        let available_serials: Vec<String> = report
            .connected
            .iter()
            .map(|d| d.serial.clone())
            .collect();
        let available_avds: Vec<String> = report.emulators.iter().map(|e| e.name.clone()).collect();
        return Err(format!(
            "Android device or emulator `{target}` not found. Connected: {:?}, AVDs: {:?}",
            available_serials, available_avds
        ));
    }

    // No explicit device requested: prefer any already-online device.
    if let Some(dev) = report.connected.iter().find(|d| d.state == "device") {
        return Ok((adb, dev.serial.clone()));
    }

    // Otherwise auto-launch the first configured AVD.
    if let Some(first_avd) = report.emulators.first() {
        let emu = detect_emulator_bin().ok_or_else(|| {
            "Android emulator binary not found in SDK (`emulator/emulator`).".to_string()
        })?;
        let serial = launch_avd_and_wait(&adb, &emu, &first_avd.name)?;
        return Ok((adb, serial));
    }

    Err(
        "No connected Android devices and no AVD emulators found. Create an emulator in Android Studio (Device Manager) or connect a phone via USB."
            .to_string(),
    )
}

#[derive(Debug, Clone, Serialize)]
struct DevReloadEvent {
    version: u64,
    mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    bundle: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Clone)]
struct AndroidDevState {
    tx: watch::Sender<DevReloadEvent>,
    rx: watch::Receiver<DevReloadEvent>,
}

#[derive(Deserialize)]
struct PollQuery {
    since: Option<u64>,
}

async fn handle_dev_poll(
    State(state): State<Arc<AndroidDevState>>,
    Query(q): Query<PollQuery>,
) -> Response {
    let since = q.since.unwrap_or(0);
    let mut rx = state.rx.clone();
    {
        let current = rx.borrow().clone();
        if current.version > since {
            return (StatusCode::OK, Json(current)).into_response();
        }
    }
    match tokio::time::timeout(Duration::from_secs(15), rx.changed()).await {
        Ok(Ok(())) => {
            let current = rx.borrow().clone();
            (StatusCode::OK, Json(current)).into_response()
        }
        _ => StatusCode::NO_CONTENT.into_response(),
    }
}

async fn handle_dev_bundle(State(state): State<Arc<AndroidDevState>>) -> Response {
    let current = state.rx.borrow().clone();
    (StatusCode::OK, Json(current)).into_response()
}

async fn handle_dev_command(
    State(state): State<Arc<AndroidDevState>>,
    Json(command): Json<Value>,
) -> Response {
    let next_version = state.rx.borrow().version + 1;
    let mode = command
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("command")
        .to_string();
    let prev_bundle = state.rx.borrow().bundle.clone();
    let _ = state.tx.send(DevReloadEvent {
        version: next_version,
        mode,
        bundle: prev_bundle,
        command: Some(command.clone()),
        error: None,
    });
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "version": next_version,
            "command": command,
        })),
    )
        .into_response()
}

/// Captures a PNG screenshot from a connected Android device/emulator via `adb exec-out screencap -p`.
pub fn capture_android_screenshot(device: Option<&str>, output_path: &Path) -> Result<u64, String> {
    let (adb, serial) = ensure_android_device(device)?;
    let out = Command::new(&adb)
        .args(["-s", &serial, "exec-out", "screencap", "-p"])
        .output()
        .map_err(|e| format!("Failed to invoke adb screencap: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("adb screencap failed on {serial}: {stderr}"));
    }
    if out.stdout.is_empty() {
        return Err(format!("adb screencap returned empty output on {serial}"));
    }
    fs::write(output_path, &out.stdout)
        .map_err(|e| format!("Failed to write Android screenshot {}: {e}", output_path.display()))?;
    Ok(out.stdout.len() as u64)
}

/// Sends a low-level input action (`input_tap`, `input_text`, `input_key`, `input_swipe`, `back`)
/// to a connected Android device/emulator via `adb shell input`.
pub fn send_android_input(device: Option<&str>, action: &Value) -> Result<String, String> {
    let (adb, serial) = ensure_android_device(device)?;
    let kind = action
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("");
    match kind {
        "input_tap" => {
            let x = action.get("x").and_then(Value::as_i64).unwrap_or(0).to_string();
            let y = action.get("y").and_then(Value::as_i64).unwrap_or(0).to_string();
            run_adb_checked(&adb, &serial, &["shell", "input", "tap", &x, &y])?;
            Ok(format!("tapped ({x}, {y}) on {serial}"))
        }
        "input_text" => {
            let raw = action.get("text").and_then(Value::as_str).unwrap_or("");
            let escaped = raw.replace(' ', "%s");
            run_adb_checked(&adb, &serial, &["shell", "input", "text", &escaped])?;
            Ok(format!("typed text on {serial}"))
        }
        "input_key" => {
            let code = action
                .get("keycode")
                .and_then(Value::as_str)
                .unwrap_or("KEYCODE_ENTER");
            run_adb_checked(&adb, &serial, &["shell", "input", "keyevent", code])?;
            Ok(format!("sent key {code} on {serial}"))
        }
        "input_swipe" => {
            let x1 = action.get("x1").and_then(Value::as_i64).unwrap_or(0).to_string();
            let y1 = action.get("y1").and_then(Value::as_i64).unwrap_or(0).to_string();
            let x2 = action.get("x2").and_then(Value::as_i64).unwrap_or(0).to_string();
            let y2 = action.get("y2").and_then(Value::as_i64).unwrap_or(0).to_string();
            let ms = action.get("duration_ms").and_then(Value::as_i64).unwrap_or(300).to_string();
            run_adb_checked(&adb, &serial, &["shell", "input", "swipe", &x1, &y1, &x2, &y2, &ms])?;
            Ok(format!("swiped ({x1},{y1})->({x2},{y2}) on {serial}"))
        }
        "back" => {
            run_adb_checked(&adb, &serial, &["shell", "input", "keyevent", "KEYCODE_BACK"])?;
            Ok(format!("pressed BACK on {serial}"))
        }
        other => Err(format!("Unsupported Android input action '{other}'.")),
    }
}

fn compile_checked_bundle(
    file_path: &Path,
    reg: &ExtRegistry,
    api_base_url: Option<&str>,
    dev_server_url: &str,
    ext_dir: Option<&Path>,
) -> Result<Value, String> {
    let program = parse_file_with_includes(file_path).map_err(|diags| {
        diags
            .first()
            .map(|d| format!("{} ({})", d.code, d.message))
            .unwrap_or_else(|| "parse error".to_string())
    })?;
    let report = check_program(&program, reg);
    if !report.ok {
        let summary = report
            .diagnostics
            .first()
            .map(|d| format!("{} ({})", d.code, d.message))
            .unwrap_or_else(|| "check failed".to_string());
        return Err(summary);
    }
    build_android_bundle_payload(&program, api_base_url, Some(dev_server_url), ext_dir)
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

fn extract_srv_port(program: &aion_ast::Program) -> Option<u16> {
    for node in &program.nodes {
        if let NodeKind::Srv(srv) = &node.kind {
            for p in &srv.props {
                if p.key == "port" {
                    if let aion_ast::PropValue::Int(port) = p.value {
                        return u16::try_from(port).ok();
                    }
                }
            }
        }
    }
    None
}

fn run_adb_checked(adb: &Path, serial: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new(adb);
    cmd.args(["-s", serial]);
    cmd.args(args);
    let out = cmd
        .output()
        .map_err(|e| format!("failed to execute adb {:?}: {e}", args))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        return Err(format!(
            "adb {:?} failed (exit {:?}): {stdout}{stderr}",
            args,
            out.status.code()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Runs the Flutter-style Android developer workflow:
/// 1. Resolves or boots an Android emulator / connected device.
/// 2. Builds a debug `.apk` configured with the local Hot Reload dev server.
/// 3. Sets up `adb reverse`, installs the `.apk`, and launches `MainActivity`.
/// 4. Watches the `.aion` source file for instant Hot Reload and supports `r` (Hot Reload),
///    `R` (Hot Restart), and `q` (Quit) from the terminal.
pub async fn run_android_dev(opts: AndroidDevOptions) -> Result<(), String> {
    let reg = Arc::new(crate::build_registry_with_ext_dir(
        opts.manifests_dir.as_deref(),
        opts.ext_dir.as_deref(),
    )?);

    // 1. Parse and check program before touching emulator/Gradle.
    let program = parse_file_with_includes(&opts.file_path).map_err(|diags| {
        serde_json::to_string_pretty(&aion_ast::DiagnosticReport::from_diagnostics(diags))
            .unwrap_or_else(|_| "parse error".to_string())
    })?;
    let report = check_program(&program, &reg);
    if !report.ok {
        return Err(report
            .to_json_pretty()
            .unwrap_or_else(|_| "check failed".to_string()));
    }

    // 2. Ensure target device or boot emulator.
    let (adb, serial) = ensure_android_device(opts.device.as_deref())?;
    eprintln!("[AION] Dispositivo listo: {serial}");

    let dev_server_url = format!("http://127.0.0.1:{}", opts.dev_port);

    // 3. Build debug APK with devServerUrl embedded.
    let mut build_opts = opts.build_opts.clone();
    build_opts.debug = true;
    build_opts.apk = true;
    build_opts.dev_server_url = Some(dev_server_url.clone());
    build_opts.ext_dir = opts.ext_dir.clone();

    eprintln!("[AION] Compilando APK debug ({})...", build_opts.app_id);
    let build_res = build_android_aab(&program, &build_opts)?;
    let apk_path = build_res
        .apk_path
        .ok_or_else(|| "APK build did not produce an apk_path".to_string())?;

    // 4. Configure adb reverse so emulator reaches local Hot Reload server (and optional #SRV port).
    let reverse_spec = format!("tcp:{}", opts.dev_port);
    run_adb_checked(&adb, &serial, &["reverse", &reverse_spec, &reverse_spec])?;
    if let Some(srv_port) = extract_srv_port(&program) {
        let srv_spec = format!("tcp:{srv_port}");
        let _ = run_adb_checked(&adb, &serial, &["reverse", &srv_spec, &srv_spec]);
    }

    // 5. Install and launch the APK.
    eprintln!("[AION] Instalando {apk_path} en {serial}...");
    run_adb_checked(&adb, &serial, &["install", "-r", &apk_path])?;

    let component = format!("{}/.MainActivity", build_opts.app_id);
    eprintln!("[AION] Iniciando {component}...");
    run_adb_checked(&adb, &serial, &["shell", "am", "start", "-n", &component])?;

    // 6. Start Hot Reload HTTP server on 127.0.0.1:<dev_port>.
    let initial_bundle = build_android_bundle_payload(
        &program,
        build_opts.api_base_url.as_deref(),
        Some(&dev_server_url),
        opts.ext_dir.as_deref(),
    )?;
    let (tx, rx) = watch::channel(DevReloadEvent {
        version: 0,
        mode: "reload".to_string(),
        bundle: Some(initial_bundle),
        command: None,
        error: None,
    });
    let dev_state = Arc::new(AndroidDevState { tx, rx });

    let app = Router::new()
        .route("/__aion/dev/poll", get(handle_dev_poll))
        .route("/__aion/dev/bundle", get(handle_dev_bundle))
        .route("/__aion/dev/command", axum::routing::post(handle_dev_command))
        .with_state(Arc::clone(&dev_state));

    let addr = format!("127.0.0.1:{}", opts.dev_port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("failed to bind Android dev server on {addr}: {e}"))?;

    eprintln!(
        "\n[AION] App corriendo en {serial} con Hot Reload activo ({dev_server_url})"
    );
    eprintln!("  Comandos: [r + Enter] Hot Reload | [R + Enter] Hot Restart | [q + Enter] Salir");
    eprintln!(
        "  Vigilando cambios en {}...\n",
        opts.file_path.display()
    );

    // Trigger helper shared by file watcher and keyboard handler.
    let trigger_reload = {
        let file_path = opts.file_path.clone();
        let reg = Arc::clone(&reg);
        let api_base_url = build_opts.api_base_url.clone();
        let dev_server_url = dev_server_url.clone();
        let ext_dir = opts.ext_dir.clone();
        let dev_state = Arc::clone(&dev_state);
        let serial = serial.clone();
        Arc::new(move |mode: &str| {
            let t0 = Instant::now();
            let next_ver = dev_state.rx.borrow().version + 1;
            match compile_checked_bundle(
                &file_path,
                &reg,
                api_base_url.as_deref(),
                &dev_server_url,
                ext_dir.as_deref(),
            ) {
                Ok(bundle) => {
                    let _ = dev_state.tx.send(DevReloadEvent {
                        version: next_ver,
                        mode: mode.to_string(),
                        bundle: Some(bundle),
                        command: None,
                        error: None,
                    });
                    let label = if mode == "restart" {
                        "Hot Restart"
                    } else {
                        "Hot Reload"
                    };
                    eprintln!(
                        "[AION] {label} v{next_ver} enviado a {serial} ({}ms)",
                        t0.elapsed().as_millis()
                    );
                }
                Err(err) => {
                    let _ = dev_state.tx.send(DevReloadEvent {
                        version: next_ver,
                        mode: mode.to_string(),
                        bundle: None,
                        command: None,
                        error: Some(err.clone()),
                    });
                    eprintln!("[AION] Error al recargar: {err}");
                }
            }
        })
    };

    // File watcher task (300ms poll).
    {
        let file_path = opts.file_path.clone();
        let trigger = Arc::clone(&trigger_reload);
        tokio::spawn(async move {
            let mut last_mtime = file_mtime(&file_path);
            loop {
                tokio::time::sleep(Duration::from_millis(300)).await;
                let now_mtime = file_mtime(&file_path);
                if now_mtime.is_some() && now_mtime != last_mtime {
                    last_mtime = now_mtime;
                    trigger("reload");
                }
            }
        });
    }

    // Interactive stdin task (`r` = Hot Reload, `R` = Hot Restart, `q` = Quit).
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    {
        let trigger = Arc::clone(&trigger_reload);
        std::thread::spawn(move || {
            let stdin = io::stdin();
            for line in stdin.lock().lines().map_while(Result::ok) {
                match line.trim() {
                    "r" | "reload" => trigger("reload"),
                    "R" | "restart" => trigger("restart"),
                    "q" | "quit" | "exit" => {
                        let _ = shutdown_tx.send(());
                        break;
                    }
                    _ => {}
                }
            }
        });
    }

    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = &mut shutdown_rx => {},
                _ = tokio::signal::ctrl_c() => {},
            }
        })
        .await
        .map_err(|e| format!("dev server error: {e}"))?;

    let _ = run_adb_checked(&adb, &serial, &["reverse", "--remove", &reverse_spec]);
    eprintln!("[AION] Sesión Android dev finalizada.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_adb_devices_l_output() {
        let sample = "\
List of devices attached
emulator-5554          device product:sdk_gphone64_arm64 model:sdk_gphone64_arm64 device:emu64a transport_id:1
R5CT123456A            device usb:1-1 product:dm1q model:SM_S911B device:dm1q transport_id:2
emulator-5556          offline
";
        let devs = parse_adb_devices_output(sample);
        assert_eq!(devs.len(), 3);
        assert_eq!(devs[0].serial, "emulator-5554");
        assert_eq!(devs[0].state, "device");
        assert!(devs[0].is_emulator);
        assert_eq!(devs[0].model.as_deref(), Some("sdk gphone64 arm64"));

        assert_eq!(devs[1].serial, "R5CT123456A");
        assert!(!devs[1].is_emulator);
        assert_eq!(devs[1].model.as_deref(), Some("SM S911B"));

        assert_eq!(devs[2].serial, "emulator-5556");
        assert_eq!(devs[2].state, "offline");
    }

    #[test]
    fn parses_emulator_list_avds_output() {
        let sample = "\
INFO    | Storing crashdata in: /tmp/android-emu
Pixel_8_API_35
Medium_Phone_API_34

";
        let avds = parse_emulator_avds_output(sample);
        assert_eq!(avds, vec!["Pixel_8_API_35", "Medium_Phone_API_34"]);
    }

    #[test]
    fn generates_android_project_with_hot_reload_dev_server_url() {
        let src = r#"
#S_count:i32 = 0
#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:v, justify:c, align:c, gap:12]{#N_txt}
#N_txt:TXT[size:18, weight:700, color:#0F172A]{"Count: {#S_count}"}
"#;
        let prog = aion_parser::parse_program(src).expect("parse program");
        let tmp = std::env::temp_dir().join(format!(
            "aion_android_dev_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let opts = AndroidBuildOptions {
            app_id: "com.aion.hotreloadtest".to_string(),
            app_name: "HotReloadTest".to_string(),
            out_dir: tmp.clone(),
            debug: true,
            apk: true,
            dev_server_url: Some("http://127.0.0.1:8081".to_string()),
            generate_only: true,
            ..AndroidBuildOptions::default()
        };
        let res = build_android_aab(&prog, &opts).expect("generate android project");
        assert!(res.ok);
        let bundle_str = fs::read_to_string(&res.bundle_json_path).expect("read bundle");
        let bundle_val: Value = serde_json::from_str(&bundle_str).expect("valid json");
        assert_eq!(
            bundle_val.get("devServerUrl").and_then(|v| v.as_str()),
            Some("http://127.0.0.1:8081")
        );
        let main_java = fs::read_to_string(
            tmp.join("app/src/main/java/com/aion/hotreloadtest/MainActivity.java"),
        )
        .expect("read MainActivity.java");
        assert!(main_java.contains("startDevHotReload()"));
        assert!(main_java.contains("/__aion/dev/poll?since="));
        assert!(main_java.contains("applyBundle("));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn android_dev_build_and_bundle_inside_tokio_runtime_do_not_panic() {
        let src = r#"
#S_count:i32 = 0
#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:v, justify:c, align:c, gap:12]{#N_txt}
#N_txt:TXT[size:18, weight:700, color:#0F172A]{"Count: {#S_count}"}
"#;
        let prog = aion_parser::parse_program(src).expect("parse program");
        let tmp = std::env::temp_dir().join(format!(
            "aion_android_dev_tokio_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let opts = AndroidBuildOptions {
            app_id: "com.aion.tokiotest".to_string(),
            app_name: "TokioTest".to_string(),
            out_dir: tmp.clone(),
            debug: true,
            apk: true,
            dev_server_url: Some("http://127.0.0.1:8081".to_string()),
            generate_only: true,
            ..AndroidBuildOptions::default()
        };

        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        rt.block_on(async {
            let res = build_android_aab(&prog, &opts).expect("build_android_aab inside tokio");
            assert!(res.ok);
            let bundle = build_android_bundle_payload(
                &prog,
                None,
                Some("http://127.0.0.1:8081"),
                None,
            )
            .expect("build_android_bundle_payload inside tokio");
            assert_eq!(
                bundle.get("devServerUrl").and_then(|v| v.as_str()),
                Some("http://127.0.0.1:8081")
            );
        });
        let _ = fs::remove_dir_all(&tmp);
    }
}
