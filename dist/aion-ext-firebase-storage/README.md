# `aion-ext-firebase-storage` (WebAssembly `#EXT` Plugin for AION)

Portable **Firebase Storage / Cloud Storage REST** plugin (`aion/firebase-storage@1.0.0`) compiled to WebAssembly (`AION WASM Plugin ABI v1`).

## Install from GitHub (Go-style)

```bash
aion ext install github.com/GrupoEHO/aion-ext-firebase-storage
# Or globally:
aion ext install github.com/GrupoEHO/aion-ext-firebase-storage --global
```

## Functions (`aion/firebase-storage@1.0.0`)
- `storage.upload_text(bucket, object_path, content, content_type?, token?) -> @StorageObject`
- `storage.upload_bytes(bucket, object_path, data, content_type?, token?) -> @StorageObject`
- `storage.download_text(bucket, object_path, token?) -> str`
- `storage.get_metadata(bucket, object_path, token?) -> @StorageObject`
- `storage.delete_object(bucket, object_path, token?) -> void`
- `storage.list_objects(bucket, prefix?, limit?, token?) -> list<any>`
- `storage.public_url(bucket, object_path, download_token?) -> str`

## Types
- `@StorageObject`: `{ name: str, bucket: str, content_type: str, size: i32, download_url: str }`

## Usage in `.aion`

```aion
#CFG:ENV{FB_BUCKET}
#EXT:storage = "aion/firebase-storage@1.0"

#SRV0:HTTP[port:8080, proto:on]

#API_upload:#SRV0.POST["/v1/files"] IN{path:str, content:str} OUT{name:str, download_url:str} {
  let obj = storage.upload_text(CFG.FB_BUCKET, in.path, in.content, "text/plain", ctx.hdr("Authorization")) ? ERR(502, "upload_failed")
  {name: obj.name, download_url: obj.download_url} -> RET
}
```

## Optional Env Vars
- `FIREBASE_STORAGE_TOKEN` (Bearer token fallback when `token` arg is omitted)
- `FIREBASE_STORAGE_API_URL` (default `https://firebasestorage.googleapis.com/v0`; override for Firebase Storage Emulator)
