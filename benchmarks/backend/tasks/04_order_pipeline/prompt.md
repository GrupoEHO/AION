# Task 04: Batch Order Normalizer & Pricing Pipeline API

Build an HTTP REST API listening on port `18084` with:

1. `GET /v1/health`
   - Returns `200 OK` JSON: `{"status":"ok","service":"order-pipeline"}`.

2. `POST /v1/orders/process`
   - Request JSON body: `{ "currency": string, "items": [ { "sku": string, "qty": int, "price": float } ] }`.
   - Normalize `currency` (`trim` + `upper`). If empty, return HTTP `400` JSON error.
   - Iterate through `items`:
     - Normalize `sku` (`trim` + `upper`).
     - An item is valid iff `sku` matches regex `^[A-Z]{2,4}-[0-9]{3,5}$`, `qty > 0`, and `price >= 0`.
     - If valid: increment `accepted`, add `qty * price` to `subtotal`, append normalized `sku` to `skus`.
     - Otherwise: increment `rejected`.
   - Round `subtotal` to 2 decimals, `tax = round(subtotal * 0.16, 2)`, `total = round(subtotal + tax, 2)`.
   - Return `200 OK` JSON: `{ "currency": string, "accepted": int, "rejected": int, "subtotal": float, "tax": float, "total": float, "skus": list<string> }`.
