# Task 01: JSON Quote & Validation REST API

Build an HTTP REST API listening on port `18081` with two endpoints:

1. `GET /v1/health`
   - Returns `200 OK` JSON: `{"status":"ok","service":"quote-api"}`.

2. `POST /v1/quote`
   - Request JSON body: `{ "sku": string, "qty": int, "unit_price": float, "tax_rate": float }`.
   - Normalize `sku` by trimming whitespace and uppercasing it.
   - Validation: if normalized `sku` is empty, `qty <= 0`, `unit_price < 0`, or `tax_rate < 0`, return HTTP `400` JSON error.
   - Compute:
     - `subtotal = round(qty * unit_price, 2)`
     - `tax = round(subtotal * tax_rate, 2)`
     - `total = round(subtotal + tax, 2)`
   - Return `200 OK` JSON: `{ "sku": string, "qty": int, "subtotal": float, "tax": float, "total": float }`.
