use axum::{http::StatusCode, routing::{get, post}, Json, Router};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::OnceLock;

#[derive(Deserialize)]
struct LineItem {
    sku: String,
    qty: i32,
    price: f64,
}

#[derive(Deserialize)]
struct OrderReq {
    currency: String,
    items: Vec<LineItem>,
}

#[derive(Serialize)]
struct OrderSummary {
    currency: String,
    accepted: i32,
    rejected: i32,
    subtotal: f64,
    tax: f64,
    total: f64,
    skus: Vec<String>,
}

fn sku_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Z]{2,4}-[0-9]{3,5}$").unwrap())
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

async fn health() -> Json<Value> {
    Json(json!({"status": "ok", "service": "order-pipeline"}))
}

async fn process_orders(
    Json(req): Json<OrderReq>,
) -> Result<Json<OrderSummary>, (StatusCode, Json<Value>)> {
    let currency = req.currency.trim().to_uppercase();
    if currency.is_empty() {
        return Err((StatusCode::BAD_REQUEST, Json(json!({"error": "invalid_currency"}))));
    }
    let re = sku_regex();
    let mut accepted = 0;
    let mut rejected = 0;
    let mut raw_sub = 0.0;
    let mut skus = Vec::with_capacity(req.items.len());
    for item in req.items {
        let sku = item.sku.trim().to_uppercase();
        if re.is_match(&sku) && item.qty > 0 && item.price >= 0.0 {
            accepted += 1;
            raw_sub += item.qty as f64 * item.price;
            skus.push(sku);
        } else {
            rejected += 1;
        }
    }
    let subtotal = round2(raw_sub);
    let tax = round2(subtotal * 0.16);
    let total = round2(subtotal + tax);
    Ok(Json(OrderSummary { currency, accepted, rejected, subtotal, tax, total, skus }))
}

#[tokio::main]
async fn main() {
    let app = Router::new()
        .route("/v1/health", get(health))
        .route("/v1/orders/process", post(process_orders));
    let listener = tokio::net::TcpListener::bind("0.0.0.0:18084").await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
