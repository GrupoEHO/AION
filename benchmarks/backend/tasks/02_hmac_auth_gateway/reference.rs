use axum::{
    extract::{Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Extension, Json, Router,
};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;
use std::sync::Arc;
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone)]
struct AppState {
    secret: Arc<String>,
}

#[derive(Deserialize)]
struct SignReq {
    user: String,
    ts: String,
}

#[derive(Serialize)]
struct SignResp {
    user: String,
    ts: String,
    signature: String,
}

fn hmac_hex(data: &str, secret: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(data.as_bytes());
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn hdr(req: &Request, k: &str) -> String {
    req.headers()
        .get(k)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string()
}

async fn auth_mw(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    let user = hdr(&req, "x-user");
    let ts = hdr(&req, "x-timestamp");
    let sig = hdr(&req, "x-signature");
    if user.is_empty() || ts.is_empty() || sig.is_empty() {
        return (StatusCode::UNAUTHORIZED, Json(json!({"error": "missing_auth_headers"}))).into_response();
    }
    let expected = hmac_hex(&format!("{user}:{ts}"), &state.secret);
    if sig.len() != expected.len() || !bool::from(sig.as_bytes().ct_eq(expected.as_bytes())) {
        return (StatusCode::UNAUTHORIZED, Json(json!({"error": "invalid_signature"}))).into_response();
    }
    req.extensions_mut().insert(user);
    next.run(req).await
}

async fn health() -> Json<Value> {
    Json(json!({"status": "ok", "service": "hmac-gateway"}))
}

async fn sign(State(state): State<AppState>, Json(req): Json<SignReq>) -> Json<SignResp> {
    let signature = hmac_hex(&format!("{}:{}", req.user, req.ts), &state.secret);
    Json(SignResp { user: req.user, ts: req.ts, signature })
}

async fn me(Extension(user): Extension<String>) -> Json<Value> {
    Json(json!({"user": user, "verified": true}))
}

#[tokio::main]
async fn main() {
    let secret = std::env::var("API_SECRET").unwrap_or_default();
    let state = AppState { secret: Arc::new(secret) };
    let protected = Router::new()
        .route("/v1/me", get(me))
        .layer(middleware::from_fn_with_state(state.clone(), auth_mw));
    let app = Router::new()
        .route("/v1/health", get(health))
        .route("/v1/sign", post(sign))
        .merge(protected)
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("0.0.0.0:18082").await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
