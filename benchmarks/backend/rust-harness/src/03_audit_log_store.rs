use axum::{
    extract::{Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    sync::{Arc, Mutex},
};

#[derive(Clone)]
struct AppState {
    path: Arc<String>,
    lock: Arc<Mutex<()>>,
}

#[derive(Deserialize)]
struct EventReq {
    level: String,
    service: String,
    message: String,
}

#[derive(Serialize)]
struct EventsOut {
    count: usize,
    items: Vec<String>,
}

async fn health() -> Json<Value> {
    Json(json!({"status": "ok", "service": "audit-log"}))
}

async fn add_event(
    State(state): State<AppState>,
    Json(req): Json<EventReq>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let lvl = req.level.trim().to_uppercase();
    let svc = req.service.trim().to_string();
    let msg = req.message.trim().to_string();
    if !matches!(lvl.as_str(), "INFO" | "WARN" | "ERROR") || svc.is_empty() || msg.is_empty() {
        return Err((StatusCode::BAD_REQUEST, Json(json!({"error": "invalid_event"}))));
    }
    let _g = state.lock.lock().unwrap();
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(state.path.as_str())
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": "write_failed"}))))?;
    writeln!(f, "{lvl}|{svc}|{msg}")
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": "write_failed"}))))?;
    Ok(Json(json!({"stored": true, "level": lvl, "service": svc})))
}

async fn list_events(
    State(state): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<EventsOut>, (StatusCode, Json<Value>)> {
    let _g = state.lock.lock().unwrap();
    if !Path::new(state.path.as_str()).exists() {
        return Ok(Json(EventsOut { count: 0, items: vec![] }));
    }
    let raw = fs::read_to_string(state.path.as_str())
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": "read_failed"}))))?;
    let filter = q.get("level").map(|s| s.trim().to_uppercase()).unwrap_or_default();
    let prefix = format!("{filter}|");
    let items: Vec<String> = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && (filter.is_empty() || l.starts_with(&prefix)))
        .map(str::to_string)
        .collect();
    let count = items.len();
    Ok(Json(EventsOut { count, items }))
}

#[tokio::main]
async fn main() {
    let path = std::env::var("AUDIT_FILE").unwrap_or_else(|_| "audit.log".to_string());
    let state = AppState { path: Arc::new(path), lock: Arc::new(Mutex::new(())) };
    let app = Router::new()
        .route("/v1/health", get(health))
        .route("/v1/events", post(add_event).get(list_events))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("0.0.0.0:18083").await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
