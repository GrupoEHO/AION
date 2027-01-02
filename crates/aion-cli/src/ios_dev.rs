use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use aion_ast::{NodeKind, Program};
use aion_checker::check_program;
use aion_ext::ExtRegistry;
use aion_parser::parse_file_with_includes;
use aion_runtime_net::generate_proto3;
use aion_runtime_ui::{compute_layout, SignalStore, Viewport};
use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::ios::{build_ios_app, IosBuildOptions};
use crate::web_build::ProjectMeta;

#[derive(Debug, Clone)]
pub struct IosDevOptions {
    pub file_path: PathBuf,
    pub dev_port: u16,
    pub bundle_id: String,
    pub app_name: String,
    pub api_base_url: Option<String>,
    pub out_dir: PathBuf,
    pub ext_dir: Option<PathBuf>,
    pub generate_only: bool,
}

impl Default for IosDevOptions {
    fn default() -> Self {
        Self {
            file_path: PathBuf::from("app.aion"),
            dev_port: 8788,
            bundle_id: "com.aion.app".to_string(),
            app_name: "AION App".to_string(),
            api_base_url: None,
            out_dir: PathBuf::from("build/ios-dev"),
            ext_dir: None,
            generate_only: false,
        }
    }
}

#[derive(Clone)]
pub struct IosDevState {
    pub file_path: PathBuf,
    pub registry: Arc<ExtRegistry>,
    pub api_base_url: Option<String>,
    pub version: Arc<RwLock<(u64, bool, Value)>>,
}

#[derive(Deserialize)]
struct PollParams {
    #[serde(default)]
    since: u64,
}

pub fn build_ios_dev_bundle_payload(
    program: &Program,
    api_base_url: Option<&str>,
    dev_server_url: &str,
) -> Result<Value, String> {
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
                    serde_json::to_value(val).unwrap_or(Value::Null),
                );
            }
        }
    }
    let layout = compute_layout(program, Viewport::MOBILE, Some(&signal_store))
        .map_err(|e| format!("layout error: {e}"))?;
    let proto = generate_proto3(program);
    let default_port = crate::codegen_util::extract_srv_port(program).unwrap_or(8080);
    let api_base = api_base_url
        .map(String::from)
        .unwrap_or_else(|| format!("http://127.0.0.1:{default_port}"));
    let reg = crate::build_registry_with_ext_dir(None, None).unwrap_or_default();
    let icons = aion_ext::collect_program_icons(program, &reg);
    let native_program = crate::native_args::native_program_json(program);
    let meta = ProjectMeta::load_from_dir(Path::new("."));
    Ok(json!({
        "apiBaseUrl": api_base,
        "devServerUrl": dev_server_url,
        "program": native_program,
        "signals": initial_signals,
        "icons": icons,
        "clientEnv": meta.client_env,
        "lang": meta.lang.unwrap_or_else(|| "en".to_string()),
        "i18n": meta.i18n,
        "layout": layout,
        "proto": proto,
    }))
}

pub fn build_ios_dev_router(state: IosDevState) -> Router {
    Router::new()
        .route("/__aion/dev/poll", get(handle_poll))
        .route("/__aion/dev/bundle.json", get(handle_bundle))
        .with_state(state)
}

async fn handle_poll(State(state): State<IosDevState>, Query(q): Query<PollParams>) -> Response {
    let (ver, restart, _) = state.version.read().unwrap_or_else(|e| e.into_inner()).clone();
    let changed = ver > q.since;
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        json!({ "changed": changed, "version": ver, "restart": restart }).to_string(),
    )
        .into_response()
}

async fn handle_bundle(State(state): State<IosDevState>) -> Response {
    let body = {
        let guard = state.version.read().unwrap_or_else(|e| e.into_inner());
        serde_json::to_string(&guard.2).unwrap_or_else(|_| "{}".to_string())
    };
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        body,
    )
        .into_response()
}

pub async fn run_ios_dev(opts: IosDevOptions) -> Result<(), String> {
    let reg = Arc::new(
        crate::build_registry_with_ext_dir(None, opts.ext_dir.as_deref()).unwrap_or_default(),
    );
    let program = parse_file_with_includes(&opts.file_path)
        .map_err(|diags| serde_json::to_string_pretty(&diags).unwrap_or_default())?;
    let check = check_program(&program, &reg);
    if !check.ok {
        return Err(serde_json::to_string_pretty(&check).unwrap_or_default());
    }

    let dev_url = format!("http://127.0.0.1:{}", opts.dev_port);
    let initial_bundle =
        build_ios_dev_bundle_payload(&program, opts.api_base_url.as_deref(), &dev_url)?;

    let ios_opts = IosBuildOptions {
        bundle_id: opts.bundle_id.clone(),
        app_name: opts.app_name.clone(),
        api_base_url: opts.api_base_url.clone(),
        dev_server_url: Some(dev_url.clone()),
        out_dir: opts.out_dir.clone(),
        debug: true,
        simulator: true,
        no_codesign: true,
        generate_only: opts.generate_only,
        ext_dir: opts.ext_dir.clone(),
        ..Default::default()
    };
    let build_res = build_ios_app(&program, &ios_opts)?;
    eprintln!(
        "AION iOS Dev project ready at {} (Hot Reload server: {dev_url})",
        build_res.project_dir
    );
    if opts.generate_only {
        println!("{}", serde_json::to_string_pretty(&build_res).map_err(|e| format!("failed to serialize iOS dev build result: {e}"))?);
        return Ok(());
    }

    let state = IosDevState {
        file_path: opts.file_path.clone(),
        registry: reg.clone(),
        api_base_url: opts.api_base_url.clone(),
        version: Arc::new(RwLock::new((1, false, initial_bundle))),
    };

    let watch_state = state.clone();
    let watch_url = dev_url.clone();
    tokio::spawn(async move {
        let mut last_mtime: Option<SystemTime> = fs::metadata(&watch_state.file_path)
            .and_then(|m| m.modified())
            .ok();
        let mut ticker = tokio::time::interval(Duration::from_millis(300));
        loop {
            ticker.tick().await;
            let cur = fs::metadata(&watch_state.file_path)
                .and_then(|m| m.modified())
                .ok();
            if cur == last_mtime || cur.is_none() {
                continue;
            }
            last_mtime = cur;
            let Ok(prog) = parse_file_with_includes(&watch_state.file_path) else {
                eprintln!("AION iOS Hot Reload: parse error");
                continue;
            };
            let rep = check_program(&prog, &watch_state.registry);
            if !rep.ok {
                eprintln!("AION iOS Hot Reload: {} check error(s)", rep.error_count);
                continue;
            }
            if let Ok(payload) =
                build_ios_dev_bundle_payload(&prog, watch_state.api_base_url.as_deref(), &watch_url)
            {
                let mut g = watch_state.version.write().unwrap_or_else(|e| e.into_inner());
                g.0 += 1;
                g.1 = false;
                g.2 = payload;
                eprintln!("⚡ AION iOS Hot Reload -> rev #{}", g.0);
            }
        }
    });

    let router = build_ios_dev_router(state);
    let addr = format!("127.0.0.1:{}", opts.dev_port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("failed to bind {addr}: {e}"))?;
    eprintln!("Press Ctrl+C to stop AION iOS Dev server.");
    axum::serve(listener, router)
        .await
        .map_err(|e| format!("iOS dev server error: {e}"))
}
