# Task 02: HMAC-SHA256 Auth Middleware & Gateway API

Build an HTTP REST API listening on port `18082` reading env var `API_SECRET` with:

1. `GET /v1/health`
   - Returns `200 OK` JSON: `{"status":"ok","service":"hmac-gateway"}`.

2. `POST /v1/sign`
   - Request JSON body: `{ "user": string, "ts": string }`.
   - Computes lowercase hex HMAC-SHA256 of `user + ":" + ts` using `API_SECRET`.
   - Returns `200 OK` JSON: `{ "user": string, "ts": string, "signature": string }`.

3. Auth middleware protecting `GET /v1/me`:
   - Reads headers `X-User`, `X-Timestamp`, `X-Signature`.
   - If any header is empty or `X-Signature` does not match lowercase hex HMAC-SHA256 of `X-User + ":" + X-Timestamp` with `API_SECRET`, returns HTTP `401` JSON error.
   - Otherwise passes the verified `user` to `GET /v1/me`, which returns `200 OK` JSON: `{ "user": string, "verified": true }`.
