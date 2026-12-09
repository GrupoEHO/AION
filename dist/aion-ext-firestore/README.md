# aion/firestore (`1.0.0`)

Hybrid `#EXT` plugin for **Cloud Firestore** document CRUD and queries — works both **directly from frontend clients (Web, Android, iOS)** without needing an intermediate Cloud Run server, and inside **server backends (`#API` / `#MW`)** via `plugin.wasm`.

## Installation

```bash
aion ext install dist/aion-ext-firestore
```

## Client Usage (Zero-Backend: Web / Android / iOS)

Import `"aion/firestore"` in your app and call it directly from `#SCR` / `#CMP` / `#ACT` event handlers (or combine with `"aion/firebase-auth"` to pass the user's `id_token` so Firestore Security Rules apply):

```aion
#EXT db FROM "aion/firestore"

#SCR NotesScreen {
  @on_mount -> {
    SET items = db.list_docs(FIREBASE_PROJECT_ID, "notes", 20, id_token)
  } @err -> SET error_msg = "Failed to load notes"
}
```

### Platform Runtimes

- **Web (`web/firestore.js`)**: Executes Firestore REST API v1 calls directly from the browser / PWA runtime, with optional `[client_env]` fallback for `FIRESTORE_API_URL`, `FIRESTORE_DATABASE_ID`, and `FIRESTORE_AUTH_TOKEN`. Also ships `plugin.wasm` (`client_wasm: true`).
- **Android (`android/AionFirestoreService.java`)**: Uses the native `com.google.firebase:firebase-firestore:25.1.1` Android SDK when `google-services.json` is present (and no custom token / emulator URL overrides it), with automatic Firestore REST API v1 fallback when an explicit `token` or `FIRESTORE_API_URL` is used.
- **iOS (`ios/AionFirestoreService.swift`)**: Uses the native `FirebaseFirestore` Swift Package (`firebase-ios-sdk` `11.0.0`) when `GoogleService-Info.plist` is bundled, with automatic Firestore REST API v1 fallback when an explicit `token` or `FIRESTORE_API_URL` is used.

> **Note:** Async `#EXT` calls from client code require an explicit `@err` handler on the triggering event or action (`E_MISSING_ERR_HANDLER`).

## Configuration (`aion.toml`)

```toml
[client_env]
FIRESTORE_DATABASE_ID = "(default)"
# Optional emulator / custom REST endpoint:
# FIRESTORE_API_URL = "http://127.0.0.1:8080/v1"
```

For server-side (`#API` / `#MW`) execution via `plugin.wasm`, export:
- `FIRESTORE_AUTH_TOKEN` (optional default Bearer token when `token` arg is omitted)
- `FIRESTORE_DATABASE_ID` (defaults to `(default)`)
- `FIRESTORE_API_URL` (defaults to `https://firestore.googleapis.com/v1`)

## Exported Functions (`scope: ["client", "server"]`)

- `get_doc(project_id: str, collection: str, doc_id: str, token?: str) -> map<str, any>`
- `set_doc(project_id: str, collection: str, doc_id: str, data: map<str, any>, token?: str) -> map<str, any>`
- `add_doc(project_id: str, collection: str, data: map<str, any>, token?: str) -> map<str, any>`
- `update_doc(project_id: str, collection: str, doc_id: str, data: map<str, any>, token?: str) -> map<str, any>`
- `delete_doc(project_id: str, collection: str, doc_id: str, token?: str) -> void`
- `list_docs(project_id: str, collection: str, limit?: i32, token?: str) -> list<any>`
- `query_eq(project_id: str, collection: str, field: str, value: any, limit?: i32, token?: str) -> list<any>`

All returned document maps include `"_id"` set to the Firestore document ID.
