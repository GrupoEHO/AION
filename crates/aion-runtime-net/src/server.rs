use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aion_ast::{ApiNode, HttpMethod, MwNode, NodeId, NodeKind, Program, PropValue};
use aion_ext::{ExtRegistry, ExtValue};
use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::Router;

use crate::eval::{eval_api, eval_middleware, EvalOutcome, RequestContext};
use crate::proto::{
    ext_value_to_json, json_bytes_to_input_map, ProtoSchema,
};
use crate::{RuntimeConfig, RuntimeNetError};

pub const PROTOBUF_MIME: &str = "application/x-protobuf";
pub const JSON_MIME: &str = "application/json";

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

#[derive(Clone)]
struct AppState {
    program: Arc<Program>,
    registry: Arc<ExtRegistry>,
    config: Arc<RuntimeConfig>,
    schema: Arc<ProtoSchema>,
    middlewares: Arc<HashMap<NodeId, MwNode>>,
    apis: Arc<HashMap<NodeId, ApiNode>>,
    mode: ServerMode,
    timeout_ms: u64,
    cors_origin: Option<HeaderValue>,
}

fn extract_srv_security(program: &Program) -> (usize, u64, Option<HeaderValue>) {
    let mut max_body: usize = 2 * 1024 * 1024;
    let mut timeout_ms: u64 = 30_000;
    let mut cors: Option<HeaderValue> = None;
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
                                if n > 0 {
                                    timeout_ms = n as u64;
                                }
                            }
                        }
                        "cors" => {
                            if let PropValue::Str(ref s) = prop.value {
                                if let Ok(hv) = HeaderValue::from_str(s.trim()) {
                                    cors = Some(hv);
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
    (max_body, timeout_ms, cors)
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

    let mode = resolve_server_mode(&program, &config);
    let (max_body, timeout_ms, cors_origin) = extract_srv_security(&program);
    let state = AppState {
        program: Arc::new(program),
        registry,
        config: Arc::new(config),
        schema,
        middlewares: Arc::new(middlewares),
        apis: Arc::new(apis),
        mode,
        timeout_ms,
        cors_origin,
    };

    let mut router = Router::new().route("/__aion/schema.proto", get(serve_proto_schema));

    for (api_id, method, path) in routes {
        let axum_path = normalize_axum_path(&path);
        let handler = move |state: State<AppState>,
                            params: Path<HashMap<String, String>>,
                            query: Query<HashMap<String, String>>,
                            headers: HeaderMap,
                            body: Bytes| {
            let api_id = api_id.clone();
            async move { handle_api_request(state, api_id, params.0, query.0, headers, body).await }
        };

        let method_router = match method {
            HttpMethod::Get => get(handler),
            HttpMethod::Post => post(handler),
            HttpMethod::Put => put(handler),
            HttpMethod::Patch => patch(handler),
            HttpMethod::Delete => delete(handler),
        };
        router = router.route(&axum_path, method_router);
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
    let port = extract_server_port(&program).unwrap_or(8080);
    let mode = resolve_server_mode(&program, &config);
    let router = build_router(program, registry, config)?;
    let addr = format!("0.0.0.0:{port}");
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| RuntimeNetError::Io(format!("failed to bind {addr}: {e}")))?;
    if mode == ServerMode::Debug {
        println!(
            "[AION-debug] Listening and serving HTTP on {addr} (set AION_MODE=prod or --prod to disable request logs)"
        );
    }
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .map_err(|e| RuntimeNetError::Io(format!("server error: {e}")))
}

fn apply_security_headers(resp: &mut Response, cors_origin: &Option<HeaderValue>) {
    let hdrs = resp.headers_mut();
    hdrs.insert(
        header::HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    hdrs.insert(
        header::HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    hdrs.insert(
        header::HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("no-referrer"),
    );
    if let Some(origin) = cors_origin {
        hdrs.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin.clone());
        hdrs.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"),
        );
        hdrs.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("Content-Type, Authorization, X-User, X-Timestamp, X-Signature"),
        );
    }
}

async fn request_logger_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    if req.method() == Method::OPTIONS && state.cors_origin.is_some() {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        apply_security_headers(&mut resp, &state.cors_origin);
        return resp;
    }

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

    let mut resp = match tokio::time::timeout(
        Duration::from_millis(state.timeout_ms),
        next.run(req),
    )
    .await
    {
        Ok(r) => r,
        Err(_) => (
            StatusCode::REQUEST_TIMEOUT,
            [(header::CONTENT_TYPE, HeaderValue::from_static(JSON_MIME))],
            r#"{"status":408,"error":"request_timeout"}"#,
        )
            .into_response(),
    };

    apply_security_headers(&mut resp, &state.cors_origin);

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

    let mut ctx = RequestContext::from_request(&headers, params, query).with_raw_body(body.to_vec());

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
        match eval_middleware(
            &state.program,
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
    let input_map = if req_is_proto {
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

    // 3. Evaluate `#API` body.
    match eval_api(
        &state.program,
        &state.registry,
        &state.config,
        &api.body,
        &mut ctx,
        &input_map,
    ) {
        Ok(EvalOutcome::Ret(val)) => {
            encode_success_response(&state.schema, &api_id, wants_proto, &val)
        }
        Ok(EvalOutcome::Next) => {
            encode_success_response(&state.schema, &api_id, wants_proto, &ExtValue::Void)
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
    }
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
        let json = ext_value_to_json(val);
        let body = serde_json::to_vec(&json).unwrap_or_else(|_| b"null".to_vec());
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
}
