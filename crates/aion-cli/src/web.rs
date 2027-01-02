use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, SystemTime};

use aion_ast::{DiagnosticReport, NodeKind, Program};
use aion_checker::check_program;
use aion_ext::ExtRegistry;
use aion_parser::parse_file_with_includes;
use aion_runtime_net::{build_router, generate_proto3, RuntimeConfig};
use aion_runtime_ui::{compute_layout, SignalStore, Viewport};
use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use serde_json::json;
use tokio::sync::broadcast;
use tower::ServiceExt;

const WEB_SHELL_HTML: &str = include_str!("templates/web_shell.html");
const ADAPTER_DEV_JS: &str = include_str!("templates/web_runtime/adapter_dev.js");

pub fn render_dev_shell_html() -> String {
    WEB_SHELL_HTML
        .replace("/*__AION_FAVICON__*/", crate::web_build::AION_FAVICON_DATA_URI)
        .replace("/*__AION_CORE_CSS__*/", crate::web_build::web_runtime_core_css())
        .replace("/*__AION_CORE_JS__*/", crate::web_build::web_runtime_core_js())
        .replace("/*__AION_CLIENT_EXT_JS__*/", crate::web_build::client_ext_runtime_js())
        .replace("/*__AION_ADAPTER_JS__*/", ADAPTER_DEV_JS)
}

#[derive(Clone)]
pub struct LiveApp {
    pub revision: u64,
    pub program: Program,
    pub proto: String,
    pub api_router: Router,
    pub last_error: Option<DiagnosticReport>,
}

#[derive(Clone)]
pub struct WebState {
    pub file_path: Option<PathBuf>,
    pub registry: Arc<ExtRegistry>,
    pub config: RuntimeConfig,
    pub live: Arc<RwLock<LiveApp>>,
    pub events_tx: broadcast::Sender<String>,
    pub agent_state: Arc<RwLock<Option<serde_json::Value>>>,
    pub shutdown_notify: Arc<tokio::sync::Notify>,
}

impl WebState {
    pub fn new(
        file_path: Option<PathBuf>,
        program: Program,
        registry: Arc<ExtRegistry>,
        config: RuntimeConfig,
    ) -> Result<Self, String> {
        let api_router = build_router(program.clone(), registry.clone(), config.clone())
            .map_err(|e| e.to_string())?;
        let proto = generate_proto3(&program);
        let (events_tx, _) = broadcast::channel(64);
        Ok(Self {
            file_path,
            registry,
            config,
            live: Arc::new(RwLock::new(LiveApp {
                revision: 1,
                program,
                proto,
                api_router,
                last_error: None,
            })),
            events_tx,
            agent_state: Arc::new(RwLock::new(None)),
            shutdown_notify: Arc::new(tokio::sync::Notify::new()),
        })
    }

    /// Re-reads and validates `file_path` from disk.
    /// When `restart` is `false`, emits `hot_reload` (preserving `#S` signals).
    /// When `restart` is `true`, emits `hot_restart` (resetting `#S` signals).
    pub fn reload_from_disk(&self, restart: bool) -> Result<u64, DiagnosticReport> {
        let Some(ref path) = self.file_path else {
            let rev = self.live.read().unwrap_or_else(|e| e.into_inner()).revision;
            let ev = if restart { "hot_restart" } else { "hot_reload" };
            let _ = self
                .events_tx
                .send(json!({ "type": ev, "revision": rev }).to_string());
            return Ok(rev);
        };

        let prog = match parse_file_with_includes(path) {
            Ok(p) => p,
            Err(diags) => {
                let report = DiagnosticReport::from_diagnostics(diags);
                self.live.write().unwrap_or_else(|e| e.into_inner()).last_error = Some(report.clone());
                let _ = self
                    .events_tx
                    .send(json!({ "type": "check_error", "report": report }).to_string());
                return Err(report);
            }
        };

        let check = check_program(&prog, &self.registry);
        if !check.ok {
            self.live.write().unwrap_or_else(|e| e.into_inner()).last_error = Some(check.clone());
            let _ = self
                .events_tx
                .send(json!({ "type": "check_error", "report": check }).to_string());
            return Err(check);
        }

        let api_router = match build_router(
            prog.clone(),
            self.registry.clone(),
            self.config.clone(),
        ) {
            Ok(r) => r,
            Err(e) => {
                let diag = aion_ast::Diagnostic::error(
                    "E_RUNTIME",
                    aion_ast::Phase::Checker,
                    e.to_string(),
                    aion_ast::Span::default(),
                );
                let report = DiagnosticReport::from_diagnostics(vec![diag]);
                self.live.write().unwrap_or_else(|e| e.into_inner()).last_error = Some(report.clone());
                let _ = self
                    .events_tx
                    .send(json!({ "type": "check_error", "report": report }).to_string());
                return Err(report);
            }
        };

        let proto = generate_proto3(&prog);
        let new_rev = {
            let mut guard = self.live.write().unwrap_or_else(|e| e.into_inner());
            guard.revision += 1;
            guard.program = prog;
            guard.proto = proto;
            guard.api_router = api_router;
            guard.last_error = None;
            guard.revision
        };

        let ev_type = if restart { "hot_restart" } else { "hot_reload" };
        let _ = self
            .events_tx
            .send(json!({ "type": ev_type, "revision": new_rev }).to_string());
        Ok(new_rev)
    }
}

pub fn build_web_router(state: WebState) -> Router {
    Router::new()
        .route("/", get(serve_index))
        .route("/__aion/bundle.json", get(serve_bundle))
        .route("/__aion/modules/{module}", get(serve_deferred_module_chunk))
        .route("/__aion/events", get(serve_sse_events))
        .route("/__aion/reload", post(handle_hot_reload))
        .route("/__aion/restart", post(handle_hot_restart))
        .route("/__aion/agent/command", post(handle_agent_command))
        .route(
            "/__aion/agent/state",
            get(get_agent_state).post(post_agent_state),
        )
        .route(
            "/__aion/rt_shm",
            get(get_rt_shm_telem).post(post_rt_shm_set),
        )
        .route("/__aion/shutdown", post(handle_shutdown))
        .route("/ext/{*path}", get(serve_ext_asset))
        .fallback(forward_to_live_api)
        .with_state(state)
}

pub async fn serve_web(
    file_path: Option<PathBuf>,
    program: Program,
    registry: Arc<ExtRegistry>,
    config: RuntimeConfig,
    open_browser: bool,
) -> Result<(), String> {
    let port = extract_port(&program).unwrap_or(8080);
    let state = WebState::new(file_path.clone(), program, registry, config)?;
    let shutdown_notify = state.shutdown_notify.clone();

    // Spawn live file watcher for automatic Hot Reload on save.
    if let Some(watch_path) = file_path {
        let watcher_state = state.clone();
        tokio::spawn(async move {
            let mut last_mtime: Option<SystemTime> = fs::metadata(&watch_path)
                .and_then(|m| m.modified())
                .ok();
            let mut ticker = tokio::time::interval(Duration::from_millis(300));
            loop {
                ticker.tick().await;
                let cur_mtime = fs::metadata(&watch_path)
                    .and_then(|m| m.modified())
                    .ok();
                if cur_mtime != last_mtime && cur_mtime.is_some() {
                    last_mtime = cur_mtime;
                    match watcher_state.reload_from_disk(false) {
                        Ok(rev) => eprintln!("⚡ AION Hot Reload -> rev #{rev}"),
                        Err(report) => eprintln!(
                            "AION Hot Reload error ({} issue(s))",
                            report.error_count
                        ),
                    }
                }
            }
        });
    }

    let router = build_web_router(state);
    let addr = format!("127.0.0.1:{port}");
    let url = format!("http://{addr}");
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("failed to bind {addr}: {e}"))?;

    eprintln!("AION Web Preview (Hot Reload enabled) running at {url}");
    eprintln!("Press Ctrl+C to stop the server.");

    if open_browser {
        open_url_in_browser(&url);
    }

    // Race axum::serve against OS termination signals (SIGINT/SIGTERM/SIGHUP) and UI shutdown button.
    // Dropping the serve future immediately closes open SSE connections and frees the port.
    tokio::select! {
        res = axum::serve(listener, router) => {
            res.map_err(|e| format!("server error: {e}"))
        }
        _ = wait_for_termination_signal() => {
            eprintln!("\nAION Web Preview stopped.");
            Ok(())
        }
        _ = shutdown_notify.notified() => {
            // Brief flush so the HTTP response to /__aion/shutdown reaches the browser.
            tokio::time::sleep(Duration::from_millis(80)).await;
            eprintln!("\nAION Web Preview stopped from browser.");
            Ok(())
        }
    }
}

fn open_url_in_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();

    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();

    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
}

async fn wait_for_termination_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        let mut sighup = signal(SignalKind::hangup()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
            _ = async {
                if let Some(ref mut s) = sighup {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn get_rt_shm_telem(State(state): State<WebState>) -> Response {
    let prog = { state.live.read().unwrap_or_else(|e| e.into_inner()).program.clone() };
    let app_name = state
        .file_path
        .as_ref()
        .and_then(|p| p.parent())
        .and_then(|d| crate::web_build::ProjectMeta::load_from_dir(d).name)
        .unwrap_or_else(|| "aion_rt_controller".to_string());
    match crate::rt_build::run_rt_monitor(&prog, &app_name, None, 1, 1) {
        Ok(snaps) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            serde_json::to_string(&json!({ "ok": true, "telemetry": snaps.into_iter().next() }))
                .unwrap_or_else(|_| "{}".to_string()),
        )
            .into_response(),
        Err(err) => (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::CONTENT_TYPE, "application/json")],
            serde_json::to_string(&json!({ "ok": false, "error": err }))
                .unwrap_or_else(|_| "{}".to_string()),
        )
            .into_response(),
    }
}

async fn post_rt_shm_set(
    State(state): State<WebState>,
    body: axum::body::Bytes,
) -> Response {
    let payload: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                [(header::CONTENT_TYPE, "application/json")],
                serde_json::to_string(&json!({ "ok": false, "error": e.to_string() }))
                    .unwrap_or_else(|_| "{}".to_string()),
            )
                .into_response();
        }
    };
    let prog = { state.live.read().unwrap_or_else(|e| e.into_inner()).program.clone() };
    let app_name = payload
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .or_else(|| {
            state
                .file_path
                .as_ref()
                .and_then(|p| p.parent())
                .and_then(|d| crate::web_build::ProjectMeta::load_from_dir(d).name)
        })
        .unwrap_or_else(|| "aion_rt_controller".to_string());
    let job = payload.get("job").and_then(|v| v.as_str());
    let mut assignments: Vec<(String, String)> = Vec::new();
    if let Some(map) = payload.get("set").and_then(|v| v.as_object()) {
        for (k, v) in map {
            let s = match v {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            assignments.push((k.clone(), s));
        }
    }
    match crate::rt_build::run_rt_set(&prog, &app_name, job, &assignments) {
        Ok(res) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            serde_json::to_string(&res).unwrap_or_else(|_| "{}".to_string()),
        )
            .into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, "application/json")],
            serde_json::to_string(&json!({ "ok": false, "error": err }))
                .unwrap_or_else(|_| "{}".to_string()),
        )
            .into_response(),
    }
}

async fn handle_shutdown(State(state): State<WebState>) -> Response {
    state.shutdown_notify.notify_waiters();
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        r#"{"ok":true,"stopped":true}"#,
    )
        .into_response()
}

fn extract_port(program: &Program) -> Option<u16> {
    crate::codegen_util::extract_srv_port(program)
}

async fn serve_index() -> Html<&'static str> {
    static SHELL: OnceLock<String> = OnceLock::new();
    let html = SHELL.get_or_init(render_dev_shell_html);
    Html(html.as_str())
}

async fn serve_ext_asset(
    State(state): State<WebState>,
    AxumPath(rel_path): AxumPath<String>,
) -> Response {
    let parts: Vec<&str> = rel_path.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() < 4 || parts.iter().any(|p| *p == ".." || p.contains('\\')) {
        return (StatusCode::BAD_REQUEST, "invalid ext asset path").into_response();
    }
    let module_id = format!("{}/{}", parts[0], parts[1]);
    let ver = parts[2];
    let file_rel = parts[3..].join("/");
    let Some(entry) = state.registry.resolve_entry(&module_id, ver) else {
        return (StatusCode::NOT_FOUND, "ext module not found").into_response();
    };
    let Some(root_dir) = entry.backend.plugin_root_dir() else {
        return (StatusCode::NOT_FOUND, "ext module has no local root").into_response();
    };
    let candidate = root_dir.join(&file_rel);
    let Ok(bytes) = fs::read(&candidate) else {
        return (StatusCode::NOT_FOUND, "ext asset not found").into_response();
    };
    let mime = if file_rel.ends_with(".wasm") {
        "application/wasm"
    } else if file_rel.ends_with(".js") || file_rel.ends_with(".mjs") {
        "application/javascript; charset=utf-8"
    } else if file_rel.ends_with(".json") {
        "application/json; charset=utf-8"
    } else {
        "application/octet-stream"
    };
    (StatusCode::OK, [(header::CONTENT_TYPE, mime)], bytes).into_response()
}

async fn handle_hot_reload(State(state): State<WebState>) -> Response {
    match state.reload_from_disk(false) {
        Ok(rev) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            json!({ "ok": true, "type": "hot_reload", "revision": rev }).to_string(),
        )
            .into_response(),
        Err(report) => (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, "application/json")],
            report.to_json_pretty().unwrap_or_default(),
        )
            .into_response(),
    }
}

async fn handle_hot_restart(State(state): State<WebState>) -> Response {
    match state.reload_from_disk(true) {
        Ok(rev) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            json!({ "ok": true, "type": "hot_restart", "revision": rev }).to_string(),
        )
            .into_response(),
        Err(report) => (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, "application/json")],
            report.to_json_pretty().unwrap_or_default(),
        )
            .into_response(),
    }
}

async fn handle_agent_command(
    State(state): State<WebState>,
    axum::Json(command): axum::Json<serde_json::Value>,
) -> Response {
    let receivers = state.events_tx.receiver_count();
    let _ = state
        .events_tx
        .send(json!({ "type": "agent_command", "command": command }).to_string());
    (
        StatusCode::OK,
        axum::Json(json!({
            "ok": true,
            "delivered_to": receivers,
            "command": command,
        })),
    )
        .into_response()
}

async fn post_agent_state(
    State(state): State<WebState>,
    axum::Json(snapshot): axum::Json<serde_json::Value>,
) -> Response {
    *state.agent_state.write().unwrap_or_else(|e| e.into_inner()) = Some(snapshot);
    (StatusCode::OK, axum::Json(json!({ "ok": true }))).into_response()
}

async fn get_agent_state(State(state): State<WebState>) -> Response {
    let snap = state.agent_state.read().unwrap_or_else(|e| e.into_inner()).clone();
    match snap {
        Some(val) => (StatusCode::OK, axum::Json(json!({ "ok": true, "state": val }))).into_response(),
        None => (
            StatusCode::OK,
            axum::Json(json!({ "ok": true, "state": null })),
        )
            .into_response(),
    }
}

async fn serve_sse_events(State(state): State<WebState>) -> Response {
    let mut rx = state.events_tx.subscribe();
    let (tx, body_rx) = tokio::sync::mpsc::channel::<Result<String, std::io::Error>>(16);
    tokio::spawn(async move {
        let _ = tx.send(Ok(": connected\n\n".to_string())).await;
        while let Ok(msg) = rx.recv().await {
            if tx.send(Ok(format!("data: {msg}\n\n"))).await.is_err() {
                break;
            }
        }
    });

    let stream = ReceiverStream(body_rx);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

struct ReceiverStream(tokio::sync::mpsc::Receiver<Result<String, std::io::Error>>);

impl futures_core::Stream for ReceiverStream {
    type Item = Result<String, std::io::Error>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.0.poll_recv(cx)
    }
}

async fn forward_to_live_api(State(state): State<WebState>, req: Request) -> Response {
    let router = state.live.read().unwrap_or_else(|e| e.into_inner()).api_router.clone();
    match router.oneshot(req).await {
        Ok(resp) => resp,
        Err(infallible) => match infallible {},
    }
}

async fn serve_bundle(
    State(state): State<WebState>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let viewport = match query.get("viewport").map(String::as_str) {
        Some("desktop") => Viewport::DESKTOP,
        _ => Viewport::MOBILE,
    };

    let (revision, program, proto, last_error) = {
        let guard = state.live.read().unwrap_or_else(|e| e.into_inner());
        (
            guard.revision,
            guard.program.clone(),
            guard.proto.clone(),
            guard.last_error.clone(),
        )
    };

    let program = aion_ir::LoweredProgram::for_ui_target(&program)
        .map(|ir| ir.into_program())
        .unwrap_or(program);
    let signal_store = SignalStore::from_program(&program);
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

    match (
        compute_layout(&program, Viewport::MOBILE, Some(&signal_store)),
        compute_layout(&program, Viewport::DESKTOP, Some(&signal_store)),
    ) {
        (Ok(mobile_layout), Ok(desktop_layout)) => {
            let layout = if viewport.name == "desktop" {
                desktop_layout.clone()
            } else {
                mobile_layout.clone()
            };
            let overflows = layout.detect_overflows();
            let project_meta = crate::web_build::ProjectMeta::load_from_dir(Path::new("."));
            let is_deferred = crate::web_build::chunks::has_deferred_modules(&program);

            let payload = if is_deferred {
                let rev_ver = format!("dev+{revision}");
                match crate::web_build::chunks::split_lowered_program(
                    &program,
                    &signal_store,
                    &mobile_layout,
                    &desktop_layout,
                    &state.registry,
                    None,
                    &rev_ver,
                    false,
                ) {
                    Ok(split) => {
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
                        let core_icons =
                            aion_ext::collect_program_icons(&split.core_program, &state.registry);
                        let core_ext = crate::web_build::collect_web_ext_plugins_inner(
                            &split.core_program,
                            &state.registry,
                            None,
                        )
                        .unwrap_or_default();
                        let core_mobile = crate::web_build::chunks::filter_layout_tree(
                            &mobile_layout,
                            &split.core_ids,
                        );
                        let core_desktop = crate::web_build::chunks::filter_layout_tree(
                            &desktop_layout,
                            &split.core_ids,
                        );
                        let core_layout = if viewport.name == "desktop" {
                            core_desktop.clone()
                        } else {
                            core_mobile.clone()
                        };
                        let manifest = crate::web_build::chunks::build_deferred_manifest(
                            project_meta.name.as_deref().unwrap_or("AION Dev"),
                            &rev_ver,
                            &split.build_hash,
                            "/__aion/bundle.json",
                            "",
                            &project_meta,
                            &split.chunks,
                            Some("/__aion/modules/{module}"),
                        );
                        json!({
                            "revision": revision,
                            "buildHash": split.build_hash,
                            "program": split.core_program,
                            "signals": core_signals,
                            "icons": core_icons,
                            "extPlugins": core_ext,
                            "clientEnv": project_meta.client_env,
                            "layout": core_layout,
                            "layouts": { "mobile": core_mobile, "desktop": core_desktop },
                            "deferred": manifest,
                            "overflows": overflows,
                            "proto": proto,
                            "last_error": last_error,
                        })
                    }
                    Err(e) => {
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            [(header::CONTENT_TYPE, "application/json")],
                            json!({ "ok": false, "error": e }).to_string(),
                        )
                            .into_response();
                    }
                }
            } else {
                let icons = aion_ext::collect_program_icons(&program, &state.registry);
                let ext_plugins =
                    crate::web_build::collect_web_ext_plugins_inner(&program, &state.registry, None)
                        .unwrap_or_default();
                json!({
                    "revision": revision,
                    "program": program,
                    "signals": initial_signals,
                    "icons": icons,
                    "extPlugins": ext_plugins,
                    "clientEnv": project_meta.client_env,
                    "layout": layout,
                    "overflows": overflows,
                    "proto": proto,
                    "last_error": last_error,
                })
            };
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json")],
                serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string()),
            )
                .into_response()
        }
        (Err(err), _) | (_, Err(err)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            [(header::CONTENT_TYPE, "application/json")],
            json!({ "ok": false, "error": err.to_string() }).to_string(),
        )
            .into_response(),
    }
}

async fn serve_deferred_module_chunk(
    State(state): State<WebState>,
    AxumPath(module_name): AxumPath<String>,
) -> Response {
    let (revision, program) = {
        let guard = state.live.read().unwrap_or_else(|e| e.into_inner());
        (guard.revision, guard.program.clone())
    };
    let program = aion_ir::LoweredProgram::for_ui_target(&program)
        .map(|ir| ir.into_program())
        .unwrap_or(program);
    let signal_store = SignalStore::from_program(&program);
    let (Ok(mobile_layout), Ok(desktop_layout)) = (
        compute_layout(&program, Viewport::MOBILE, Some(&signal_store)),
        compute_layout(&program, Viewport::DESKTOP, Some(&signal_store)),
    ) else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "layout error").into_response();
    };
    let rev_ver = format!("dev+{revision}");
    let Ok(split) = crate::web_build::chunks::split_lowered_program(
        &program,
        &signal_store,
        &mobile_layout,
        &desktop_layout,
        &state.registry,
        None,
        &rev_ver,
        false,
    ) else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "chunk split error").into_response();
    };
    let Some(chunk) = split.chunks.get(&module_name) else {
        return (
            StatusCode::NOT_FOUND,
            [(header::CONTENT_TYPE, "application/json")],
            json!({ "ok": false, "code": "E_UNKNOWN_MODULE", "module": module_name }).to_string(),
        )
            .into_response();
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::CACHE_CONTROL, "private, no-cache")
        .header(header::ETAG, format!("\"{}\"", chunk.sha256))
        .body(Body::from(chunk.payload_json.clone()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
