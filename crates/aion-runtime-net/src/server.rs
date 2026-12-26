use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::path::{Component, Path as StdPath, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aion_ast::{
    ApiNode, Expr, ExprKind, FlowControl, HttpMethod, MwNode, NodeId, NodeKind, Program, PropValue,
    Stmt,
};
use aion_ext::{ExtRegistry, ExtValue};
use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::Router;

use crate::eval::{
    eval_api_indexed, eval_middleware_indexed, EvalOutcome, ProgramIndex, RequestContext,
};
use crate::proto::{ext_value_to_json_bytes, json_bytes_to_input_map, ProtoSchema};
use crate::{RuntimeConfig, RuntimeNetError};

pub const PROTOBUF_MIME: &str = "application/x-protobuf";
pub const JSON_MIME: &str = "application/json";

const HDR_X_CONTENT_TYPE_OPTIONS: header::HeaderName =
    header::HeaderName::from_static("x-content-type-options");
const HDR_X_FRAME_OPTIONS: header::HeaderName = header::HeaderName::from_static("x-frame-options");
const HDR_REFERRER_POLICY: header::HeaderName = header::HeaderName::from_static("referrer-policy");
const HDR_X_RATELIMIT_LIMIT: header::HeaderName =
    header::HeaderName::from_static("x-ratelimit-limit");
const HDR_X_RATELIMIT_REMAINING: header::HeaderName =
    header::HeaderName::from_static("x-ratelimit-remaining");

/// Execution mode for the HTTP server (Gin-style request logging toggle).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerMode {
    /// Logs every HTTP request (date, time, status, latency, IP, method, path) to stdout.
    Debug,
    /// Disables per-request terminal logging for production deployments.
    Prod,
}

/// Resolves the effective [`ServerMode`] with precedence:
/// 1. `AION_MODE` env/config (`prod` | `release` | `production` vs `debug` | `dev`)
/// 2. `#SRV` `mode:prod` / `mode:debug` property
/// 3. Default: [`ServerMode::Debug`]
pub fn resolve_server_mode(program: &Program, config: &RuntimeConfig) -> ServerMode {
    if let Some(raw) = config.get_env("AION_MODE") {
        match raw.trim().to_ascii_lowercase().as_str() {
            "prod" | "release" | "production" => return ServerMode::Prod,
            "debug" | "dev" | "development" => return ServerMode::Debug,
            _ => {}
        }
    }
    for node in &program.nodes {
        if let NodeKind::Srv(srv) = &node.kind {
            for prop in &srv.props {
                if prop.key == "mode" {
                    if let PropValue::Str(s) | PropValue::Ident(s) = &prop.value {
                        match s.trim().to_ascii_lowercase().as_str() {
                            "prod" | "release" | "production" => return ServerMode::Prod,
                            "debug" | "dev" | "development" => return ServerMode::Debug,
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    ServerMode::Debug
}

/// Resolves the static Web UI directory from `AION_WEB_DIR` (in [`RuntimeConfig`] or process env).
///
/// Returns `Some(canonical_dir)` when `AION_WEB_DIR` points to an existing directory containing
/// `index.html`. Returns `None` when unset, empty, or explicitly disabled (`none`, `off`, `false`, `0`).
pub fn resolve_web_dir(config: &RuntimeConfig) -> Option<PathBuf> {
    let raw = config.get_env("AION_WEB_DIR")?;
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "none" | "off" | "false" | "0"
        )
    {
        return None;
    }
    let canonical = std::fs::canonicalize(trimmed).ok()?;
    if canonical.is_dir() && canonical.join("index.html").is_file() {
        Some(canonical)
    } else {
        None
    }
}

#[derive(Clone, Debug)]
struct CorsPolicy {
    origins: Vec<String>,
    credentials: bool,
    allow_headers: HeaderValue,
}

impl CorsPolicy {
    fn resolve_origin(&self, req_origin: Option<&str>) -> Option<HeaderValue> {
        if self.origins.is_empty() {
            return None;
        }
        for pattern in &self.origins {
            if pattern == "*" {
                if self.credentials {
                    if let Some(orig) = req_origin {
                        if let Ok(hv) = HeaderValue::from_str(orig) {
                            return Some(hv);
                        }
                    }
                    return None;
                }
                return Some(HeaderValue::from_static("*"));
            }
        }
        let req_orig = req_origin?;
        for pattern in &self.origins {
            if origin_matches(pattern, req_orig) {
                if let Ok(hv) = HeaderValue::from_str(req_orig) {
                    return Some(hv);
                }
            }
        }
        None
    }

    fn is_wildcard_only(&self) -> bool {
        self.origins.len() == 1 && self.origins[0] == "*" && !self.credentials
    }
}

fn origin_matches(pattern: &str, origin: &str) -> bool {
    if pattern == origin {
        return true;
    }
    if let Some((prefix, suffix)) = pattern.split_once('*') {
        return origin.starts_with(prefix)
            && origin.ends_with(suffix)
            && origin.len() >= prefix.len() + suffix.len();
    }
    false
}

#[derive(Clone)]
struct RateLimiter {
    max_requests: u32,
    window: Duration,
    buckets: Arc<std::sync::Mutex<HashMap<String, (u32, Instant)>>>,
}

impl RateLimiter {
    fn new(max_requests: u32, window_ms: u64) -> Self {
        Self {
            max_requests,
            window: Duration::from_millis(window_ms.max(1)),
            buckets: Arc::new(std::sync::Mutex::new(HashMap::new())),
        }
    }

    /// Returns `(allowed, remaining, retry_after_secs)`.
    fn check(&self, key: &str) -> (bool, u32, u64) {
        let now = Instant::now();
        let mut guard = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() > 4096 {
            guard.retain(|_, (_, started)| now.duration_since(*started) < self.window);
        }
        let entry = guard.entry(key.to_string()).or_insert((0, now));
        if now.duration_since(entry.1) >= self.window {
            entry.0 = 0;
            entry.1 = now;
        }
        if entry.0 >= self.max_requests {
            let elapsed = now.duration_since(entry.1);
            let remaining_dur = self.window.saturating_sub(elapsed);
            let retry_after = remaining_dur.as_secs().max(1);
            return (false, 0, retry_after);
        }
        entry.0 += 1;
        let remaining = self.max_requests.saturating_sub(entry.0);
        (true, remaining, 0)
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct RouteNeeds {
    has_path_params: bool,
    needs_query: bool,
    needs_headers: bool,
    needs_raw_body: bool,
}

fn scan_route_needs_in_stmts(stmts: &[Stmt], ctx_ident: &str, needs: &mut RouteNeeds) {
    for s in stmts {
        match s {
            Stmt::Let {
                value,
                fallback_err,
                ..
            } => {
                scan_route_needs_in_expr(value, ctx_ident, needs);
                if let Some(err) = fallback_err {
                    scan_route_needs_in_expr(&err.message, ctx_ident, needs);
                }
            }
            Stmt::Assign { value, .. } => scan_route_needs_in_expr(value, ctx_ident, needs),
            Stmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                scan_route_needs_in_expr(cond, ctx_ident, needs);
                scan_route_needs_in_stmts(then_body, ctx_ident, needs);
                if let Some(eb) = else_body {
                    scan_route_needs_in_stmts(eb, ctx_ident, needs);
                }
            }
            Stmt::For { iter, body, .. } => {
                scan_route_needs_in_expr(iter, ctx_ident, needs);
                scan_route_needs_in_stmts(body, ctx_ident, needs);
            }
            Stmt::Expr {
                expr,
                fallback_err,
                flow,
                ..
            } => {
                scan_route_needs_in_expr(expr, ctx_ident, needs);
                if let Some(err) = fallback_err {
                    scan_route_needs_in_expr(&err.message, ctx_ident, needs);
                }
                if let Some(FlowControl::Err(err)) = flow {
                    scan_route_needs_in_expr(&err.message, ctx_ident, needs);
                }
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }
}

fn scan_route_needs_in_expr(expr: &Expr, ctx_ident: &str, needs: &mut RouteNeeds) {
    match &expr.kind {
        ExprKind::Call { callee, args } => {
            if let ExprKind::Member { object, field } = &callee.kind {
                if let ExprKind::Ident(target) = &object.kind {
                    if target == ctx_ident || target == "ctx" {
                        match field.as_str() {
                            "hdr" => needs.needs_headers = true,
                            "query" => needs.needs_query = true,
                            "raw_body" | "raw_body_str" => needs.needs_raw_body = true,
                            "form_field" | "file_bytes" | "file_name" | "file_content_type"
                            | "has_file" => {
                                needs.needs_headers = true;
                                needs.needs_raw_body = true;
                            }
                            _ => {}
                        }
                    }
                }
            }
            scan_route_needs_in_expr(callee, ctx_ident, needs);
            for a in args {
                scan_route_needs_in_expr(a, ctx_ident, needs);
            }
        }
        ExprKind::Member { object, .. } | ExprKind::Not(object) => {
            scan_route_needs_in_expr(object, ctx_ident, needs);
        }
        ExprKind::Binary { left, right, .. } => {
            scan_route_needs_in_expr(left, ctx_ident, needs);
            scan_route_needs_in_expr(right, ctx_ident, needs);
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            scan_route_needs_in_expr(cond, ctx_ident, needs);
            scan_route_needs_in_expr(then_expr, ctx_ident, needs);
            scan_route_needs_in_expr(else_expr, ctx_ident, needs);
        }
        ExprKind::List(items) => {
            for i in items {
                scan_route_needs_in_expr(i, ctx_ident, needs);
            }
        }
        ExprKind::Object(entries) => {
            for (_, v) in entries {
                scan_route_needs_in_expr(v, ctx_ident, needs);
            }
        }
        _ => {}
    }
}

struct ServerMetrics {
    started_at: Instant,
    requests_total: AtomicU64,
    requests_2xx: AtomicU64,
    requests_4xx: AtomicU64,
    requests_5xx: AtomicU64,
    duration_us_total: AtomicU64,
    trace_seq: AtomicU64,
}

impl ServerMetrics {
    fn new() -> Self {
        Self {
            started_at: Instant::now(),
            requests_total: AtomicU64::new(0),
            requests_2xx: AtomicU64::new(0),
            requests_4xx: AtomicU64::new(0),
            requests_5xx: AtomicU64::new(0),
            duration_us_total: AtomicU64::new(0),
            trace_seq: AtomicU64::new(1),
        }
    }

    fn next_trace_id(&self) -> String {
        let seq = self.trace_seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        format!("{nanos:016x}{seq:016x}")
    }

    fn record(&self, status: u16, elapsed: Duration) {
        self.requests_total.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.duration_us_total.fetch_add(
            elapsed.as_micros().min(u64::MAX as u128) as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        match status {
            200..=299 => {
                self.requests_2xx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            400..=499 => {
                self.requests_4xx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            500..=599 => {
                self.requests_5xx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            _ => {}
        }
    }
}

#[derive(Clone)]
struct AppState {
    index: Arc<ProgramIndex>,
    registry: Arc<ExtRegistry>,
    config: Arc<RuntimeConfig>,
    schema: Arc<ProtoSchema>,
    middlewares: Arc<HashMap<NodeId, MwNode>>,
    apis: Arc<HashMap<NodeId, ApiNode>>,
    route_needs: Arc<HashMap<NodeId, RouteNeeds>>,
    never_cancelled: Arc<AtomicBool>,
    metrics: Arc<ServerMetrics>,
    mode: ServerMode,
    timeout_ms: u64,
    cors_policy: Option<CorsPolicy>,
    rate_limiter: Option<RateLimiter>,
    web_dir: Option<PathBuf>,
    embedded_web: Option<Arc<HashMap<String, Vec<u8>>>>,
}

struct SrvSecurityConfig {
    max_body: usize,
    timeout_ms: u64,
    cors_policy: Option<CorsPolicy>,
    rate_limiter: Option<RateLimiter>,
}

fn extract_srv_security(program: &Program, config: &RuntimeConfig) -> SrvSecurityConfig {
    let mut max_body: usize = 2 * 1024 * 1024;
    let mut timeout_ms: u64 = 30_000;
    let mut cors_raw: Option<String> = None;
    let mut cors_env: Option<String> = None;
    let mut cors_credentials = false;
    let mut cors_headers_raw: Option<String> = None;
    let mut rate_limit: Option<u32> = None;
    let mut rate_window_ms: u64 = 60_000;

    for node in &program.nodes {
        if let NodeKind::Srv(srv) = &node.kind {
            if !srv.protocol.eq_ignore_ascii_case("REMOTE") {
                for prop in &srv.props {
                    match prop.key.as_str() {
                        "max_body" => {
                            if let PropValue::Int(n) = prop.value {
                                if n > 0 {
                                    max_body = n as usize;
                                }
                            }
                        }
                        "timeout_ms" => {
                            if let PropValue::Int(n) = prop.value {
                                if n >= 0 {
                                    timeout_ms = n as u64;
                                }
                            }
                        }
                        "cors" => {
                            if let PropValue::Str(ref s) = prop.value {
                                cors_raw = Some(s.trim().to_string());
                            }
                        }
                        "cors_env" => {
                            if let PropValue::Str(ref s) = prop.value {
                                cors_env = Some(s.trim().to_string());
                            }
                        }
                        "cors_credentials" => {
                            if let PropValue::Bool(b) = prop.value {
                                cors_credentials = b;
                            }
                        }
                        "cors_headers" => {
                            if let PropValue::Str(ref s) = prop.value {
                                cors_headers_raw = Some(s.trim().to_string());
                            }
                        }
                        "rate_limit" => {
                            if let PropValue::Int(n) = prop.value {
                                if n > 0 {
                                    rate_limit = Some(n as u32);
                                }
                            }
                        }
                        "rate_window_ms" => {
                            if let PropValue::Int(n) = prop.value {
                                if n > 0 {
                                    rate_window_ms = n as u64;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                break;
            }
        }
    }

    let env_origins = cors_env
        .as_deref()
        .and_then(|var| config.get_env(var))
        .or_else(|| config.get_env("AION_CORS_ORIGINS"));
    let effective_cors = env_origins.or(cors_raw);
    let cors_policy = effective_cors.and_then(|raw| {
        let origins: Vec<String> = raw
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if origins.is_empty() {
            return None;
        }
        let allow_headers = cors_headers_raw
            .as_deref()
            .and_then(|h| HeaderValue::from_str(h).ok())
            .unwrap_or_else(|| {
                HeaderValue::from_static(
                    "Content-Type, Authorization, X-User, X-Timestamp, X-Signature",
                )
            });
        Some(CorsPolicy {
            origins,
            credentials: cors_credentials,
            allow_headers,
        })
    });

    let rate_limiter = rate_limit.map(|max| RateLimiter::new(max, rate_window_ms));

    SrvSecurityConfig {
        max_body,
        timeout_ms,
        cors_policy,
        rate_limiter,
    }
}

/// Builds a dynamic `axum::Router` from the `#SRV`, `#MW`, `#M`, and `#API` nodes of `program`.
pub fn build_router(
    program: Program,
    registry: Arc<ExtRegistry>,
    config: RuntimeConfig,
) -> Result<Router, RuntimeNetError> {
    let schema = Arc::new(ProtoSchema::from_program(&program)?);

    let remote_srvs: std::collections::HashSet<NodeId> = program
        .nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Srv(srv) if srv.protocol.eq_ignore_ascii_case("REMOTE") => Some(n.id.clone()),
            _ => None,
        })
        .collect();

    let mut middlewares = HashMap::new();
    let mut apis = HashMap::new();
    let mut routes: Vec<(NodeId, HttpMethod, String)> = Vec::new();

    for node in &program.nodes {
        match &node.kind {
            NodeKind::Mw(mw) => {
                middlewares.insert(node.id.clone(), mw.clone());
            }
            NodeKind::Api(api) => {
                if remote_srvs.contains(&api.srv_ref) {
                    continue;
                }
                routes.push((node.id.clone(), api.method, api.path.clone()));
                apis.insert(node.id.clone(), api.clone());
            }
            _ => {}
        }
    }

    let mut route_needs = HashMap::with_capacity(apis.len());
    for (api_id, api) in &apis {
        let mut needs = RouteNeeds {
            has_path_params: api.path.split('/').any(|seg| seg.starts_with(':') || (seg.starts_with('{') && seg.ends_with('}'))),
            ..RouteNeeds::default()
        };
        for mw_id in &api.middlewares {
            if let Some(mw) = middlewares.get(mw_id) {
                scan_route_needs_in_stmts(&mw.body, &mw.ctx_param, &mut needs);
            }
        }
        scan_route_needs_in_stmts(&api.body, "ctx", &mut needs);
        route_needs.insert(api_id.clone(), needs);
    }

    let mode = resolve_server_mode(&program, &config);
    let web_dir = resolve_web_dir(&config);
    let embedded_web = config.embedded_web.clone();
    let has_static_web = web_dir.is_some() || embedded_web.is_some();
    let sec = extract_srv_security(&program, &config);
    let max_body = sec.max_body;
    let index = Arc::new(ProgramIndex::from_program(&program));
    let route_needs_arc = Arc::new(route_needs);
    let state = AppState {
        index,
        registry,
        config: Arc::new(config),
        schema,
        middlewares: Arc::new(middlewares),
        apis: Arc::new(apis),
        route_needs: Arc::clone(&route_needs_arc),
        never_cancelled: Arc::new(AtomicBool::new(false)),
        metrics: Arc::new(ServerMetrics::new()),
        mode,
        timeout_ms: sec.timeout_ms,
        cors_policy: sec.cors_policy,
        rate_limiter: sec.rate_limiter,
        web_dir,
        embedded_web,
    };

    let mut router = Router::new()
        .route("/__aion/schema.proto", get(serve_proto_schema))
        .route("/healthz", get(serve_healthz))
        .route("/readyz", get(serve_healthz))
        .route("/metrics", get(serve_metrics));

    for (api_id, method, path) in routes {
        let axum_path = normalize_axum_path(&path);
        let needs = route_needs_arc
            .get(&api_id)
            .copied()
            .unwrap_or_default();

        let method_router = match (needs.has_path_params, needs.needs_query) {
            (false, false) => {
                let handler = move |state: State<AppState>, headers: HeaderMap, body: Bytes| {
                    let api_id = api_id.clone();
                    async move {
                        handle_api_request(
                            state,
                            api_id,
                            HashMap::new(),
                            HashMap::new(),
                            headers,
                            body,
                        )
                        .await
                    }
                };
                match method {
                    HttpMethod::Get => get(handler),
                    HttpMethod::Post => post(handler),
                    HttpMethod::Put => put(handler),
                    HttpMethod::Patch => patch(handler),
                    HttpMethod::Delete => delete(handler),
                }
            }
            (true, false) => {
                let handler = move |state: State<AppState>,
                                    params: Path<HashMap<String, String>>,
                                    headers: HeaderMap,
                                    body: Bytes| {
                    let api_id = api_id.clone();
                    async move {
                        handle_api_request(state, api_id, params.0, HashMap::new(), headers, body)
                            .await
                    }
                };
                match method {
                    HttpMethod::Get => get(handler),
                    HttpMethod::Post => post(handler),
                    HttpMethod::Put => put(handler),
                    HttpMethod::Patch => patch(handler),
                    HttpMethod::Delete => delete(handler),
                }
            }
            (false, true) => {
                let handler = move |state: State<AppState>,
                                    query: Query<HashMap<String, String>>,
                                    headers: HeaderMap,
                                    body: Bytes| {
                    let api_id = api_id.clone();
                    async move {
                        handle_api_request(state, api_id, HashMap::new(), query.0, headers, body)
                            .await
                    }
                };
                match method {
                    HttpMethod::Get => get(handler),
                    HttpMethod::Post => post(handler),
                    HttpMethod::Put => put(handler),
                    HttpMethod::Patch => patch(handler),
                    HttpMethod::Delete => delete(handler),
                }
            }
            (true, true) => {
                let handler = move |state: State<AppState>,
                                    params: Path<HashMap<String, String>>,
                                    query: Query<HashMap<String, String>>,
                                    headers: HeaderMap,
                                    body: Bytes| {
                    let api_id = api_id.clone();
                    async move {
                        handle_api_request(state, api_id, params.0, query.0, headers, body).await
                    }
                };
                match method {
                    HttpMethod::Get => get(handler),
                    HttpMethod::Post => post(handler),
                    HttpMethod::Put => put(handler),
                    HttpMethod::Patch => patch(handler),
                    HttpMethod::Delete => delete(handler),
                }
            }
        };
        router = router.route(&axum_path, method_router);
    }

    if has_static_web {
        router = router.fallback(serve_static_fallback);
    }

    let router = router
        .layer(DefaultBodyLimit::max(max_body))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            request_logger_middleware,
        ))
        .with_state(state);

    Ok(router)
}

/// Extracts the configured port from the first `#SRV` node (defaulting to `8080`)
/// and runs the `axum` HTTP server with `tokio`.
pub async fn serve(
    program: Program,
    registry: Arc<ExtRegistry>,
    config: RuntimeConfig,
) -> Result<(), RuntimeNetError> {
    let port = config
        .get_env("AION_PORT")
        .or_else(|| config.get_env("PORT"))
        .and_then(|raw| raw.trim().parse::<u16>().ok())
        .or_else(|| extract_server_port(&program))
        .unwrap_or(8080);
    let mode = resolve_server_mode(&program, &config);
    let web_dir = resolve_web_dir(&config);
    let router = build_router(program, registry, config)?;
    let addr = format!("0.0.0.0:{port}");
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| RuntimeNetError::Io(format!("failed to bind {addr}: {e}")))?;
    if mode == ServerMode::Debug {
        println!(
            "[AION-debug] Listening and serving HTTP on {addr} (set AION_MODE=prod or --prod to disable request logs)"
        );
        if let Some(ref dir) = web_dir {
            println!(
                "[AION-debug] Serving static Web UI from {}",
                dir.display()
            );
        }
    }
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .map_err(|e| RuntimeNetError::Io(format!("server error: {e}")))
}

#[inline]
fn apply_base_security_headers(resp: &mut Response) {
    let hdrs = resp.headers_mut();
    hdrs.insert(HDR_X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    hdrs.insert(HDR_X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    hdrs.insert(HDR_REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
}

fn apply_security_headers(
    resp: &mut Response,
    cors_policy: &Option<CorsPolicy>,
    req_origin: Option<&str>,
) {
    apply_base_security_headers(resp);
    if let Some(policy) = cors_policy {
        if let Some(allowed_origin) = policy.resolve_origin(req_origin) {
            let hdrs = resp.headers_mut();
            hdrs.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, allowed_origin);
            hdrs.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"),
            );
            hdrs.insert(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                policy.allow_headers.clone(),
            );
            if policy.credentials {
                hdrs.insert(
                    header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
                    HeaderValue::from_static("true"),
                );
            }
            if !policy.is_wildcard_only() {
                hdrs.append(header::VARY, HeaderValue::from_static("Origin"));
            }
        }
    }
}

/// Polls `next.run(req)` eagerly and only arms a Tokio sleep timer if the handler yields (`Poll::Pending`).
#[inline]
async fn run_with_lazy_timeout(req: Request, next: Next, timeout_ms: u64) -> Result<Response, ()> {
    if timeout_ms == 0 {
        return Ok(next.run(req).await);
    }
    let fut = next.run(req);
    tokio::pin!(fut);
    let mut sleep: Option<std::pin::Pin<Box<tokio::time::Sleep>>> = None;
    std::future::poll_fn(|cx| {
        if let Poll::Ready(resp) = Future::poll(fut.as_mut(), cx) {
            return Poll::Ready(Ok(resp));
        }
        let sl = sleep.get_or_insert_with(|| {
            Box::pin(tokio::time::sleep(Duration::from_millis(timeout_ms)))
        });
        if Future::poll(sl.as_mut(), cx).is_ready() {
            return Poll::Ready(Err(()));
        }
        Poll::Pending
    })
    .await
}

async fn request_logger_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    if state.mode == ServerMode::Prod
        && state.cors_policy.is_none()
        && state.rate_limiter.is_none()
    {
        let mut resp = match run_with_lazy_timeout(req, next, state.timeout_ms).await {
            Ok(r) => r,
            Err(_) => (
                StatusCode::REQUEST_TIMEOUT,
                [(header::CONTENT_TYPE, HeaderValue::from_static(JSON_MIME))],
                r#"{"status":408,"error":"request_timeout"}"#,
            )
                .into_response(),
        };
        apply_base_security_headers(&mut resp);
        return resp;
    }

    let req_origin = if state.cors_policy.is_some() {
        req.headers()
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string())
    } else {
        None
    };

    if req.method() == Method::OPTIONS && state.cors_policy.is_some() {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        apply_security_headers(&mut resp, &state.cors_policy, req_origin.as_deref());
        return resp;
    }

    let rate_limit_headers: Option<(u32, u32)> = if let Some(ref limiter) = state.rate_limiter {
        let ip = extract_client_ip(&req);
        let (allowed, remaining, retry_after) = limiter.check(&ip);
        if !allowed {
            let mut resp = (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::CONTENT_TYPE, HeaderValue::from_static(JSON_MIME))],
                r#"{"status":429,"error":"rate_limit_exceeded"}"#,
            )
                .into_response();
            if let Ok(hv) = HeaderValue::from_str(&retry_after.to_string()) {
                resp.headers_mut().insert(header::RETRY_AFTER, hv);
            }
            if let Ok(hv) = HeaderValue::from_str(&limiter.max_requests.to_string()) {
                resp.headers_mut().insert(HDR_X_RATELIMIT_LIMIT, hv);
            }
            resp.headers_mut().insert(
                HDR_X_RATELIMIT_REMAINING,
                HeaderValue::from_static("0"),
            );
            apply_security_headers(&mut resp, &state.cors_policy, req_origin.as_deref());
            return resp;
        }
        Some((limiter.max_requests, remaining))
    } else {
        None
    };

    let is_prod = state.mode == ServerMode::Prod;
    let (method, path, client_ip, started) = if is_prod {
        (String::new(), String::new(), String::new(), None)
    } else {
        let method = req.method().as_str().to_string();
        let path = req
            .uri()
            .path_and_query()
            .map(|pq| pq.as_str().to_string())
            .unwrap_or_else(|| req.uri().path().to_string());
        let client_ip = extract_client_ip(&req);
        (method, path, client_ip, Some(Instant::now()))
    };

    let mut resp = match run_with_lazy_timeout(req, next, state.timeout_ms).await {
        Ok(r) => r,
        Err(_) => (
            StatusCode::REQUEST_TIMEOUT,
            [(header::CONTENT_TYPE, HeaderValue::from_static(JSON_MIME))],
            r#"{"status":408,"error":"request_timeout"}"#,
        )
            .into_response(),
    };

    if let Some((limit, remaining)) = rate_limit_headers {
        if let Ok(hv) = HeaderValue::from_str(&limit.to_string()) {
            resp.headers_mut().insert(HDR_X_RATELIMIT_LIMIT, hv);
        }
        if let Ok(hv) = HeaderValue::from_str(&remaining.to_string()) {
            resp.headers_mut().insert(HDR_X_RATELIMIT_REMAINING, hv);
        }
    }

    apply_security_headers(&mut resp, &state.cors_policy, req_origin.as_deref());

    if let Some(started) = started {
        let status = resp.status().as_u16();
        let elapsed = started.elapsed();
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        println!(
            "{}",
            format_request_log(now_secs, status, elapsed, &client_ip, &method, &path)
        );
    }
    resp
}

fn extract_client_ip(req: &Request) -> String {
    if let Some(xff) = req
        .headers()
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
    {
        if let Some(first) = xff.split(',').next().map(str::trim).filter(|s| !s.is_empty()) {
            return first.to_string();
        }
    }
    if let Some(real_ip) = req
        .headers()
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return real_ip.to_string();
    }
    if let Some(ConnectInfo(addr)) = req.extensions().get::<ConnectInfo<SocketAddr>>() {
        return addr.ip().to_string();
    }
    "-".to_string()
}

/// Formats a Gin-style HTTP access log line in UTC (`YYYY/MM/DD - HH:MM:SS`).
pub fn format_request_log(
    unix_secs: u64,
    status: u16,
    latency: Duration,
    client_ip: &str,
    method: &str,
    path: &str,
) -> String {
    let (year, month, day, hour, minute, second) = unix_secs_to_utc_ymdhms(unix_secs);
    let lat_str = if latency.as_millis() >= 1 {
        format!("{:.2}ms", latency.as_secs_f64() * 1_000.0)
    } else {
        format!("{}µs", latency.as_micros())
    };
    format!(
        "[AION] {year:04}/{month:02}/{day:02} - {hour:02}:{minute:02}:{second:02} | {status:3} | {lat_str:>9} | {client_ip:<15} | {method:<7} \"{path}\""
    )
}

fn unix_secs_to_utc_ymdhms(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = (rem / 3600) as u32;
    let minute = ((rem % 3600) / 60) as u32;
    let second = (rem % 60) as u32;
    // Howard Hinnant's civil_from_days algorithm
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    (year, month, day, hour, minute, second)
}

fn extract_server_port(program: &Program) -> Option<u16> {
    for node in &program.nodes {
        if let NodeKind::Srv(srv) = &node.kind {
            for prop in &srv.props {
                if prop.key == "port" {
                    if let PropValue::Int(p) = prop.value {
                        return u16::try_from(p).ok();
                    }
                }
            }
        }
    }
    None
}

async fn serve_proto_schema(State(state): State<AppState>) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        state.schema.proto_text.clone(),
    )
        .into_response()
}

async fn serve_healthz(State(state): State<AppState>) -> Response {
    let uptime = state.metrics.started_at.elapsed().as_secs();
    let body = serde_json::json!({
        "ok": true,
        "status": "healthy",
        "uptime_secs": uptime,
        "routes": state.apis.len(),
    })
    .to_string();
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, HeaderValue::from_static(JSON_MIME))],
        body,
    )
        .into_response()
}

async fn serve_metrics(State(state): State<AppState>) -> Response {
    let m = &state.metrics;
    let total = m.requests_total.load(std::sync::atomic::Ordering::Relaxed);
    let r2 = m.requests_2xx.load(std::sync::atomic::Ordering::Relaxed);
    let r4 = m.requests_4xx.load(std::sync::atomic::Ordering::Relaxed);
    let r5 = m.requests_5xx.load(std::sync::atomic::Ordering::Relaxed);
    let dur_us = m.duration_us_total.load(std::sync::atomic::Ordering::Relaxed);
    let uptime = m.started_at.elapsed().as_secs();
    let body = format!(
        "# HELP aion_http_requests_total Total HTTP requests handled by AION.\n\
# TYPE aion_http_requests_total counter\n\
aion_http_requests_total {total}\n\
# HELP aion_http_requests_status_total HTTP requests by status class.\n\
# TYPE aion_http_requests_status_total counter\n\
aion_http_requests_status_total{{class=\"2xx\"}} {r2}\n\
aion_http_requests_status_total{{class=\"4xx\"}} {r4}\n\
aion_http_requests_status_total{{class=\"5xx\"}} {r5}\n\
# HELP aion_http_request_duration_microseconds_total Cumulative request duration in microseconds.\n\
# TYPE aion_http_request_duration_microseconds_total counter\n\
aion_http_request_duration_microseconds_total {dur_us}\n\
# HELP aion_process_uptime_seconds Server uptime in seconds.\n\
# TYPE aion_process_uptime_seconds gauge\n\
aion_process_uptime_seconds {uptime}\n"
    );
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")],
        body,
    )
        .into_response()
}

fn encode_sse_response(val: &ExtValue, trace_id: &str) -> Response {
    let json_bytes = ext_value_to_json_bytes(val);
    let json_val: serde_json::Value =
        serde_json::from_slice(&json_bytes).unwrap_or(serde_json::Value::Null);
    let mut body = String::new();
    match json_val {
        serde_json::Value::Array(items) => {
            for item in items {
                let s = serde_json::to_string(&item).unwrap_or_else(|_| "null".to_string());
                body.push_str("data: ");
                body.push_str(&s);
                body.push_str("\n\n");
            }
        }
        other => {
            let s = serde_json::to_string(&other).unwrap_or_else(|_| "null".to_string());
            body.push_str("data: ");
            body.push_str(&s);
            body.push_str("\n\n");
        }
    }
    body.push_str("event: done\ndata: {}\n\n");
    let mut resp = (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream; charset=utf-8")),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
        ],
        body,
    )
        .into_response();
    if let Ok(hv) = HeaderValue::from_str(trace_id) {
        resp.headers_mut().insert(header::HeaderName::from_static("x-trace-id"), hv);
    }
    resp
}

fn static_not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(header::CONTENT_TYPE, HeaderValue::from_static(JSON_MIME))],
        r#"{"status":404,"error":"not_found"}"#,
    )
        .into_response()
}

fn mime_type_for_path(path: &StdPath) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("proto" | "txt") => "text/plain; charset=utf-8",
        Some("xml") => "application/xml; charset=utf-8",
        Some("map") => "application/json; charset=utf-8",
        _ => "application/octet-stream",
    }
}

async fn serve_file_response(file_path: &StdPath, is_head: bool) -> Response {
    let bytes = match tokio::fs::read(file_path).await {
        Ok(b) => b,
        Err(_) => return static_not_found(),
    };
    let mime = mime_type_for_path(file_path);
    let file_name = file_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let cache_control = if matches!(file_name, "index.html" | "version.json") {
        "no-cache, no-store, must-revalidate"
    } else {
        "public, max-age=3600"
    };
    let len = bytes.len();
    let mut resp = if is_head {
        StatusCode::OK.into_response()
    } else {
        (StatusCode::OK, bytes).into_response()
    };
    let hdrs = resp.headers_mut();
    hdrs.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    hdrs.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    if let Ok(cl) = HeaderValue::from_str(&len.to_string()) {
        hdrs.insert(header::CONTENT_LENGTH, cl);
    }
    resp
}

fn serve_embedded_bytes_response(rel_path: &str, bytes: &[u8], is_head: bool) -> Response {
    let path = StdPath::new(rel_path);
    let mime = mime_type_for_path(path);
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let cache_control = if matches!(file_name, "index.html" | "version.json") {
        "no-cache, no-store, must-revalidate"
    } else {
        "public, max-age=3600"
    };
    let len = bytes.len();
    let mut resp = if is_head {
        StatusCode::OK.into_response()
    } else {
        (StatusCode::OK, bytes.to_vec()).into_response()
    };
    let hdrs = resp.headers_mut();
    hdrs.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    hdrs.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    if let Ok(cl) = HeaderValue::from_str(&len.to_string()) {
        hdrs.insert(header::CONTENT_LENGTH, cl);
    }
    resp
}

async fn serve_static_fallback(
    State(state): State<AppState>,
    method: Method,
    uri: Uri,
) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return static_not_found();
    }
    let is_head = method == Method::HEAD;

    let raw_path = uri.path();
    if raw_path.contains('\0') || raw_path.contains('\\') {
        return static_not_found();
    }
    let rel = raw_path.trim_start_matches('/');

    if let Some(ref web_dir) = state.web_dir {
        if rel.is_empty() {
            let index = web_dir.join("index.html");
            if let Ok(canonical) = std::fs::canonicalize(&index) {
                if canonical.starts_with(web_dir) && canonical.is_file() {
                    return serve_file_response(&canonical, is_head).await;
                }
            }
            return static_not_found();
        }
    } else if let Some(ref embedded) = state.embedded_web {
        let key = if rel.is_empty() { "index.html" } else { rel };
        if key.split('/').any(|seg| seg == ".." || seg.is_empty()) {
            return static_not_found();
        }
        if let Some(bytes) = embedded.get(key) {
            return serve_embedded_bytes_response(key, bytes, is_head);
        }
        if let Some(bytes) = embedded.get("index.html") {
            return serve_embedded_bytes_response("index.html", bytes, is_head);
        }
        return static_not_found();
    } else {
        return static_not_found();
    }

    let web_dir = state.web_dir.as_ref().unwrap();

    let mut safe_rel = PathBuf::new();
    for comp in StdPath::new(rel).components() {
        match comp {
            Component::Normal(seg) => safe_rel.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return static_not_found();
            }
        }
    }

    let candidate = web_dir.join(&safe_rel);
    if let Ok(canonical) = std::fs::canonicalize(&candidate) {
        if !canonical.starts_with(web_dir) {
            return static_not_found();
        }
        if canonical.is_file() {
            return serve_file_response(&canonical, is_head).await;
        }
        if canonical.is_dir() {
            let dir_index = canonical.join("index.html");
            if let Ok(idx_canonical) = std::fs::canonicalize(&dir_index) {
                if idx_canonical.starts_with(web_dir) && idx_canonical.is_file() {
                    return serve_file_response(&idx_canonical, is_head).await;
                }
            }
        }
    }

    // SPA fallback for extensionless client-side paths (excluding internal `/__aion/...`).
    if !rel.starts_with("__aion/") && safe_rel.extension().is_none() {
        let index = web_dir.join("index.html");
        if let Ok(canonical) = std::fs::canonicalize(&index) {
            if canonical.starts_with(web_dir) && canonical.is_file() {
                return serve_file_response(&canonical, is_head).await;
            }
        }
    }

    static_not_found()
}

/// Converts Gin-style `:id` route parameters to Axum 0.8 `{id}` syntax.
fn normalize_axum_path(path: &str) -> String {
    path.split('/')
        .map(|seg| {
            if let Some(name) = seg.strip_prefix(':') {
                format!("{{{name}}}")
            } else {
                seg.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

async fn handle_api_request(
    State(state): State<AppState>,
    api_id: NodeId,
    params: HashMap<String, String>,
    query: HashMap<String, String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let wants_proto = prefers_protobuf(&headers);
    let req_is_proto = is_protobuf_content_type(&headers);

    let Some(api) = state.apis.get(&api_id) else {
        return error_response(
            &state.schema,
            wants_proto,
            StatusCode::NOT_FOUND,
            "unknown API endpoint",
        );
    };

    let needs = state
        .route_needs
        .get(&api_id)
        .copied()
        .unwrap_or_default();
    let is_multipart = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| {
            let b = s.as_bytes();
            b.len() >= 19 && b[..19].eq_ignore_ascii_case(b"multipart/form-data")
        })
        .unwrap_or(false);

    let req_started = Instant::now();
    let trace_id = headers
        .get("x-trace-id")
        .or_else(|| headers.get("traceparent"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .map(str::to_string)
        .unwrap_or_else(|| state.metrics.next_trace_id());

    let mut ctx = RequestContext::for_http_request(
        &headers,
        params,
        query,
        &body,
        needs.needs_headers,
        needs.needs_raw_body,
        is_multipart,
        Arc::clone(&state.never_cancelled),
    );
    ctx.vars
        .insert("trace_id".to_string(), ExtValue::Str(trace_id.clone()));

    // 1. Run `#MW` middleware pipeline.
    for mw_id in &api.middlewares {
        let Some(mw) = state.middlewares.get(mw_id) else {
            return error_response(
                &state.schema,
                wants_proto,
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("missing middleware `{mw_id}`"),
            );
        };
        match eval_middleware_indexed(
            &state.index,
            &state.registry,
            &state.config,
            &mw.ctx_param,
            &mw.body,
            &mut ctx,
        ) {
            Ok(EvalOutcome::Next) => {}
            Ok(EvalOutcome::Err { status, message }) => {
                let code = StatusCode::from_u16(status)
                    .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                return error_response(&state.schema, wants_proto, code, &message);
            }
            Ok(EvalOutcome::Ret(_)) => break,
            Err(err) => {
                return error_response(
                    &state.schema,
                    wants_proto,
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &err.to_string(),
                );
            }
        }
    }

    // 2. Decode request body (`IN{...}`).
    let mut input_map = if api.input_fields.is_empty() && is_multipart {
        std::collections::BTreeMap::new()
    } else if req_is_proto {
        match state.schema.decode_input(&api_id, &body) {
            Ok(m) => m,
            Err(err) => {
                return error_response(
                    &state.schema,
                    wants_proto,
                    StatusCode::BAD_REQUEST,
                    &err.to_string(),
                );
            }
        }
    } else {
        match json_bytes_to_input_map(&body, &api.input_fields) {
            Ok(m) => m,
            Err(err) => {
                return error_response(
                    &state.schema,
                    wants_proto,
                    StatusCode::BAD_REQUEST,
                    &err.to_string(),
                );
            }
        }
    };

    if let Err(validation_err) =
        apply_and_validate_field_constraints(&mut input_map, &api.input_fields)
    {
        return error_response(
            &state.schema,
            wants_proto,
            StatusCode::BAD_REQUEST,
            &validation_err,
        );
    }

    // 3. Evaluate `#API` body.
    let is_sse = api.props.iter().any(|p| {
        p.key == "stream" && matches!(p.value, PropValue::Bool(true))
    });
    let mut resp = match eval_api_indexed(
        &state.index,
        &state.registry,
        &state.config,
        &api.body,
        &mut ctx,
        &input_map,
    ) {
        Ok(EvalOutcome::Ret(val)) => {
            if is_sse {
                encode_sse_response(&val, &trace_id)
            } else {
                encode_success_response(&state.schema, &api_id, wants_proto, &val)
            }
        }
        Ok(EvalOutcome::Next) => {
            if is_sse {
                encode_sse_response(&ExtValue::Void, &trace_id)
            } else {
                encode_success_response(&state.schema, &api_id, wants_proto, &ExtValue::Void)
            }
        }
        Ok(EvalOutcome::Err { status, message }) => {
            let code =
                StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            error_response(&state.schema, wants_proto, code, &message)
        }
        Err(err) => error_response(
            &state.schema,
            wants_proto,
            StatusCode::INTERNAL_SERVER_ERROR,
            &err.to_string(),
        ),
    };
    if let Ok(hv) = HeaderValue::from_str(&trace_id) {
        resp.headers_mut().insert(header::HeaderName::from_static("x-trace-id"), hv);
    }
    state.metrics.record(resp.status().as_u16(), req_started.elapsed());
    resp
}

fn eval_const_default_expr(expr: &aion_ast::Expr) -> ExtValue {
    match &expr.kind {
        aion_ast::ExprKind::Int(n) => ExtValue::I32(*n as i32),
        aion_ast::ExprKind::Float(f) => ExtValue::F64(*f),
        aion_ast::ExprKind::Str(s) => ExtValue::Str(s.clone()),
        aion_ast::ExprKind::Bool(b) => ExtValue::Bool(*b),
        aion_ast::ExprKind::Null => ExtValue::Void,
        aion_ast::ExprKind::Member { object, field } => {
            if let aion_ast::ExprKind::NodeRef(id) = &object.kind {
                if id.prefix() == Some(aion_ast::NodePrefix::Enum) {
                    return ExtValue::Str(field.clone());
                }
            }
            ExtValue::Void
        }
        aion_ast::ExprKind::List(items) => {
            ExtValue::List(items.iter().map(eval_const_default_expr).collect())
        }
        aion_ast::ExprKind::Object(entries) => ExtValue::Map(
            entries
                .iter()
                .map(|(k, v)| (k.clone(), eval_const_default_expr(v)))
                .collect(),
        ),
        _ => ExtValue::Void,
    }
}

fn apply_and_validate_field_constraints(
    input_map: &mut std::collections::BTreeMap<String, ExtValue>,
    fields: &[aion_ast::FieldDef],
) -> Result<(), String> {
    for field in fields {
        if field.constraints.is_empty() {
            continue;
        }
        let is_missing = match input_map.get(&field.name) {
            None | Some(ExtValue::Void) => true,
            _ => false,
        };
        if is_missing {
            if let Some(def_c) = field.constraints.iter().find(|c| c.key == "default") {
                input_map.insert(field.name.clone(), eval_const_default_expr(&def_c.value));
            }
        }
        let Some(val) = input_map.get(&field.name) else {
            continue;
        };
        if matches!(val, ExtValue::Void) {
            continue;
        }
        for c in &field.constraints {
            match c.key.as_str() {
                "min" => {
                    let bound = match &c.value.kind {
                        aion_ast::ExprKind::Int(n) => Some(*n as f64),
                        aion_ast::ExprKind::Float(f) => Some(*f),
                        _ => None,
                    };
                    let actual = match val {
                        ExtValue::I32(n) => Some(*n as f64),
                        ExtValue::F64(f) => Some(*f),
                        _ => None,
                    };
                    if let (Some(b), Some(a)) = (bound, actual) {
                        if a < b {
                            return Err(format!(
                                "validation failed: field `{}` value {a} is less than min {b}",
                                field.name
                            ));
                        }
                    }
                }
                "max" => {
                    let bound = match &c.value.kind {
                        aion_ast::ExprKind::Int(n) => Some(*n as f64),
                        aion_ast::ExprKind::Float(f) => Some(*f),
                        _ => None,
                    };
                    let actual = match val {
                        ExtValue::I32(n) => Some(*n as f64),
                        ExtValue::F64(f) => Some(*f),
                        _ => None,
                    };
                    if let (Some(b), Some(a)) = (bound, actual) {
                        if a > b {
                            return Err(format!(
                                "validation failed: field `{}` value {a} exceeds max {b}",
                                field.name
                            ));
                        }
                    }
                }
                "min_len" => {
                    if let aion_ast::ExprKind::Int(bound) = c.value.kind {
                        let len = match val {
                            ExtValue::Str(s) => Some(s.chars().count() as i64),
                            ExtValue::List(l) => Some(l.len() as i64),
                            _ => None,
                        };
                        if let Some(l) = len {
                            if l < bound {
                                return Err(format!(
                                    "validation failed: field `{}` length {l} is less than min_len {bound}",
                                    field.name
                                ));
                            }
                        }
                    }
                }
                "max_len" => {
                    if let aion_ast::ExprKind::Int(bound) = c.value.kind {
                        let len = match val {
                            ExtValue::Str(s) => Some(s.chars().count() as i64),
                            ExtValue::List(l) => Some(l.len() as i64),
                            _ => None,
                        };
                        if let Some(l) = len {
                            if l > bound {
                                return Err(format!(
                                    "validation failed: field `{}` length {l} exceeds max_len {bound}",
                                    field.name
                                ));
                            }
                        }
                    }
                }
                "pattern" => {
                    if let (aion_ast::ExprKind::Str(pat), ExtValue::Str(s)) = (&c.value.kind, val) {
                        if let Ok(re) = regex::Regex::new(pat) {
                            if !re.is_match(s) {
                                return Err(format!(
                                    "validation failed: field `{}` does not match pattern `{pat}`",
                                    field.name
                                ));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn encode_success_response(
    schema: &ProtoSchema,
    api_id: &NodeId,
    wants_proto: bool,
    val: &ExtValue,
) -> Response {
    if wants_proto {
        match schema.encode_output(api_id, val) {
            Ok(bytes) => {
                let mut resp = (StatusCode::OK, bytes).into_response();
                resp.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static(PROTOBUF_MIME),
                );
                resp
            }
            Err(err) => error_response(
                schema,
                false,
                StatusCode::INTERNAL_SERVER_ERROR,
                &err.to_string(),
            ),
        }
    } else {
        let body = ext_value_to_json_bytes(val);
        let mut resp = (StatusCode::OK, body).into_response();
        resp.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(JSON_MIME));
        resp
    }
}

fn error_response(
    schema: &ProtoSchema,
    wants_proto: bool,
    status: StatusCode,
    message: &str,
) -> Response {
    if wants_proto {
        if let Ok(bytes) = schema.encode_error(status.as_u16(), message) {
            let mut resp = (status, bytes).into_response();
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(PROTOBUF_MIME),
            );
            return resp;
        }
    }
    let payload = serde_json::json!({
        "status": status.as_u16(),
        "error": message,
    });
    let body = serde_json::to_vec(&payload).unwrap_or_default();
    let mut resp = (status, body).into_response();
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(JSON_MIME));
    resp
}

fn is_protobuf_content_type(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|ct| ct.contains("x-protobuf") || ct.contains("application/protobuf"))
        .unwrap_or(false)
}

fn prefers_protobuf(headers: &HeaderMap) -> bool {
    if let Some(accept) = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()) {
        if accept.contains("x-protobuf") || accept.contains("application/protobuf") {
            return true;
        }
        if accept.contains("application/json") {
            return false;
        }
    }
    is_protobuf_content_type(headers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aion_parser::parse_program;

    #[test]
    fn resolves_server_mode_with_env_override_and_formats_gin_style_log() {
        let debug_prog = parse_program("#SRV0:HTTP[port:8080, proto:on]").unwrap();
        let prod_prog = parse_program("#SRV0:HTTP[port:8080, proto:on, mode:prod]").unwrap();

        // Default is Debug when unspecified
        assert_eq!(
            resolve_server_mode(&debug_prog, &RuntimeConfig::new()),
            ServerMode::Debug
        );
        // `#SRV` mode:prod disables request logging
        assert_eq!(
            resolve_server_mode(&prod_prog, &RuntimeConfig::new()),
            ServerMode::Prod
        );
        // `AION_MODE` overrides `#SRV` prop in both directions
        assert_eq!(
            resolve_server_mode(&debug_prog, &RuntimeConfig::new().with_env("AION_MODE", "prod")),
            ServerMode::Prod
        );
        assert_eq!(
            resolve_server_mode(&prod_prog, &RuntimeConfig::new().with_env("AION_MODE", "debug")),
            ServerMode::Debug
        );

        // 2026-11-30 16:32:59 UTC = 1796056379
        let line = format_request_log(
            1_796_056_379,
            200,
            Duration::from_micros(1240),
            "192.168.1.10",
            "POST",
            "/v1/orders/created",
        );
        assert_eq!(
            line,
            "[AION] 2026/11/30 - 16:32:59 | 200 |    1.24ms | 192.168.1.10    | POST    \"/v1/orders/created\""
        );
    }

    #[tokio::test]
    async fn serves_static_web_ui_behind_api_routes_and_blocks_traversal() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let uniq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("aion_static_web_test_{uniq}"));
        let web_dir = base.join("web");
        std::fs::create_dir_all(web_dir.join("pkg")).unwrap();
        std::fs::write(base.join("secret.txt"), "top-secret").unwrap();
        std::fs::write(web_dir.join("index.html"), "<!doctype html><h1>AION</h1>").unwrap();
        std::fs::write(web_dir.join("aion_bundle.json"), r#"{"version":"1.0.0"}"#).unwrap();
        std::fs::write(web_dir.join("version.json"), r#"{"version":"1.0.0+1"}"#).unwrap();
        std::fs::write(web_dir.join("pkg").join("app.wasm"), b"\0asm\x01\0\0\0").unwrap();

        // `resolve_web_dir` honors disabled values and missing index.html.
        assert!(resolve_web_dir(&RuntimeConfig::new().with_env("AION_WEB_DIR", "none")).is_none());
        assert!(resolve_web_dir(&RuntimeConfig::new().with_env("AION_WEB_DIR", "false")).is_none());
        assert!(resolve_web_dir(
            &RuntimeConfig::new().with_env("AION_WEB_DIR", base.display().to_string())
        )
        .is_none());
        assert!(resolve_web_dir(
            &RuntimeConfig::new().with_env("AION_WEB_DIR", web_dir.display().to_string())
        )
        .is_some());

        let prog = parse_program(
            r#"
            #SRV_main:HTTP[port:6754, proto:on, mode:prod]
            #API_ping:#SRV_main.GET["/api/ping"] OUT{ok:bool} {
              {ok:true} -> RET
            }
            "#,
        )
        .unwrap();
        let reg = Arc::new(ExtRegistry::new());
        let cfg = RuntimeConfig::new().with_env("AION_WEB_DIR", web_dir.display().to_string());
        let router = build_router(prog.clone(), Arc::clone(&reg), cfg).unwrap();

        // 1. GET / serves index.html with no-cache headers.
        let resp = router
            .clone()
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "text/html; charset=utf-8"
        );
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-cache, no-store, must-revalidate"
        );
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body[..], b"<!doctype html><h1>AION</h1>");

        // 2. HEAD / returns 200 with Content-Length and empty body.
        let resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::HEAD)
                    .uri("/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CONTENT_LENGTH).unwrap(),
            &b"<!doctype html><h1>AION</h1>".len().to_string()
        );
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        assert!(body.is_empty());

        // 3. Static assets (JSON & WASM) get accurate Content-Type.
        let resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/aion_bundle.json?v=1.0.0-1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json; charset=utf-8"
        );

        let resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/pkg/app.wasm")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/wasm"
        );

        // 4. Explicit #API route takes precedence over static fallback.
        let resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/ping")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["ok"], serde_json::json!(true));

        // 5. Extensionless client route falls back to index.html (SPA).
        let resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/orders/history")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "text/html; charset=utf-8"
        );

        // 6. Missing asset with extension, non-GET method, and path traversal return 404.
        for (method, uri) in [
            (Method::GET, "/missing.js"),
            (Method::POST, "/unknown"),
            (Method::GET, "/../secret.txt"),
        ] {
            let resp = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::NOT_FOUND, "uri={uri}");
        }

        // 7. Disabled AION_WEB_DIR does not serve /.
        let disabled_router = build_router(
            prog,
            reg,
            RuntimeConfig::new().with_env("AION_WEB_DIR", "none"),
        )
        .unwrap();
        let resp = disabled_router
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn serves_healthz_metrics_trace_id_and_sse_stream() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let src = r#"
#SRV_main:HTTP[port:8080, mode:prod]
#API_events:#SRV_main.GET["/v1/events", stream:true] OUT{list<str>} {
  ["evt1", "evt2"] -> RET
}
#API_ping:#SRV_main.GET["/v1/ping"] OUT{trace:str} {
  {trace: ctx.get("trace_id")} -> RET
}
"#;
        let prog = aion_parser::parse_program(src).unwrap();
        let router = build_router(prog, Arc::new(ExtRegistry::new()), RuntimeConfig::new()).unwrap();

        let hz = router
            .clone()
            .oneshot(Request::builder().uri("/healthz").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(hz.status(), StatusCode::OK);
        let hz_body = hz.into_body().collect().await.unwrap().to_bytes();
        let hz_json: serde_json::Value = serde_json::from_slice(&hz_body).unwrap();
        assert_eq!(hz_json["ok"], true);
        assert_eq!(hz_json["status"], "healthy");

        let ping = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v1/ping")
                    .header("x-trace-id", "tr-abc-123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ping.status(), StatusCode::OK);
        assert_eq!(
            ping.headers().get("x-trace-id").and_then(|v| v.to_str().ok()),
            Some("tr-abc-123")
        );
        let ping_body = ping.into_body().collect().await.unwrap().to_bytes();
        let ping_json: serde_json::Value = serde_json::from_slice(&ping_body).unwrap();
        assert_eq!(ping_json["trace"], "tr-abc-123");

        let sse = router
            .clone()
            .oneshot(Request::builder().uri("/v1/events").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(sse.status(), StatusCode::OK);
        assert_eq!(
            sse.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()),
            Some("text/event-stream; charset=utf-8")
        );
        let sse_text = String::from_utf8(sse.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
        assert!(sse_text.contains("data: \"evt1\"\n\n"));
        assert!(sse_text.contains("data: \"evt2\"\n\n"));
        assert!(sse_text.contains("event: done\ndata: {}\n\n"));

        let metrics = router
            .oneshot(Request::builder().uri("/metrics").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(metrics.status(), StatusCode::OK);
        let metrics_text =
            String::from_utf8(metrics.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
        assert!(metrics_text.contains("aion_http_requests_total 2"));
        assert!(metrics_text.contains("aion_http_requests_status_total{class=\"2xx\"} 2"));
    }
}
