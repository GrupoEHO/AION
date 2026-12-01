# `aion-ext-firestore` (WebAssembly `#EXT` Plugin for AION)

Portable **Cloud Firestore** plugin (`aion/firestore@1.0.0`) compiled to WebAssembly (`AION WASM Plugin ABI v1`) over the official **Firestore REST API v1**, with automatic conversion between plain AION maps/values and Firestore's typed wire format.

## Install from GitHub (Go-style)

```bash
aion ext install github.com/GrupoEHO/aion-ext-firestore
# Or globally:
aion ext install github.com/GrupoEHO/aion-ext-firestore --global
```

## Functions (`aion/firestore@1.0.0`)
- `fsdb.get_doc(project_id, collection, doc_id, token?) -> map<str, any>`
- `fsdb.set_doc(project_id, collection, doc_id, data, token?) -> map<str, any>`
- `fsdb.add_doc(project_id, collection, data, token?) -> map<str, any>`
- `fsdb.update_doc(project_id, collection, doc_id, data, token?) -> map<str, any>`
- `fsdb.delete_doc(project_id, collection, doc_id, token?) -> void`
- `fsdb.list_docs(project_id, collection, limit?, token?) -> list<any>`
- `fsdb.query_eq(project_id, collection, field, value, limit?, token?) -> list<any>`

Every returned document is a plain map with `"_id"` set to the Firestore document ID.

## Usage in `.aion`

```aion
#CFG:ENV{FB_PROJ_ID}
#EXT:fsdb = "aion/firestore@1.0"

#SRV0:HTTP[port:8080, proto:on]

#API_get_user:#SRV0.GET["/v1/users/:id"] OUT{uid:str, name:str} {
  let doc = fsdb.get_doc(CFG.FB_PROJ_ID, "users", ctx.param("id"), ctx.hdr("Authorization")) ? ERR(404, "not_found")
  {uid: doc._id, name: doc.name} -> RET
}
```

## Optional Env Vars (Emulator / Custom DB)
- `FIRESTORE_API_URL` (default `https://firestore.googleapis.com/v1`; set to `http://127.0.0.1:8080/v1` for Firebase Emulator)
- `FIRESTORE_DATABASE_ID` (default `"(default)"`)
- `FIRESTORE_AUTH_TOKEN` (optional fallback Bearer token when `token` arg is omitted)
