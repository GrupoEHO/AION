use axum::{http::StatusCode, routing::{get, post}, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Serialize)]
struct HealthResp {
    status: &'static str,
    service: &'static str,
}

#[derive(Deserialize)]
struct QuoteReq {
    sku: String,
    qty: i32,
    unit_price: f64,
    tax_rate: f64,
}

#[derive(Serialize)]
struct QuoteResp {
    sku: String,
    qty: i32,
    subtotal: f64,
    tax: f64,
    total: f64,
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

async fn health() -> Json<HealthResp> {
    Json(HealthResp { status: "ok", service: "quote-api" })
}

async fn quote(Json(req): Json<QuoteReq>) -> Result<Json<QuoteResp>, (StatusCode, Json<Value>)> {
    let sku = req.sku.trim().to_uppercase();
    if sku.is_empty() || req.qty <= 0 || req.unit_price < 0.0 || req.tax_rate < 0.0 {
        return Err((StatusCode::BAD_REQUEST, Json(json!({"error": "invalid_quote_input"}))));
    }
    let subtotal = round2(req.qty as f64 * req.unit_price);
    let tax = round2(subtotal * req.tax_rate);
    let total = round2(subtotal + tax);
    Ok(Json(QuoteResp { sku, qty: req.qty, subtotal, tax, total }))
}

#[tokio::main]
async fn main() {
    let app = Router::new()
        .route("/v1/health", get(health))
        .route("/v1/quote", post(quote));
    let listener = tokio::net::TcpListener::bind("0.0.0.0:18081").await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
