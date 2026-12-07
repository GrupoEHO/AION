# Task 03: Persistent File-Backed Audit Log REST API

Build an HTTP REST API listening on port `18083` reading env var `AUDIT_FILE` with:

1. `GET /v1/health`
   - Returns `200 OK` JSON: `{"status":"ok","service":"audit-log"}`.

2. `POST /v1/events`
   - Request JSON body: `{ "level": string, "service": string, "message": string }`.
   - Normalize `level` (`trim` + `upper`), `service` (`trim`), `message` (`trim`).
   - Validate: `level` must be `"INFO"`, `"WARN"`, or `"ERROR"`, and `service` and `message` must be non-empty; otherwise return `400` JSON error.
   - Append the line `"{level}|{service}|{message}"` to `AUDIT_FILE`.
   - Return `200 OK` JSON: `{ "stored": true, "level": string, "service": string }`.

3. `GET /v1/events` (optional query parameter `?level=ERROR`)
   - If `AUDIT_FILE` does not exist yet, return `200 OK` JSON: `{ "count": 0, "items": [] }`.
   - Otherwise read non-empty lines from `AUDIT_FILE`. If `level` query param is non-empty, keep only lines starting with `UPPER(level) + "|"`.
   - Return `200 OK` JSON: `{ "count": int, "items": list<string> }`.
