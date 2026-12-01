# `aion-ext-firebase` (WebAssembly `#EXT` Plugin for AION)

Firebase Auth RS256 JWT + Google JWKS verification compiled to portable WebAssembly (`AION WASM Plugin ABI v1`).

## Install from GitHub (Go-style)

```bash
# Install into the current AION project (records in aion.toml):
aion ext install github.com/GrupoEHO/aion-ext-firebase

# Or install globally for all AION projects:
aion ext install github.com/GrupoEHO/aion-ext-firebase --global
```

## Usage in `.aion`

```aion
#CFG:ENV{FB_PROJ_ID}
#EXT:auth = "aion/firebase-auth@2.0"

#MW_auth:PIPE(ctx) {
  let tok = ctx.hdr("Authorization")
  let usr = auth.verify(tok, CFG.FB_PROJ_ID) ? ERR(401, "invalid_token")
  ctx.set("uid", usr.uid) -> NEXT
}
```

## Functions (`aion/firebase-auth@2.0.0`)

- `auth.verify(token: str, project_id: str) -> @AuthUser { uid, email, verified }` — Verifies RS256 JWT signature against Google's Firebase JWKS (`FIREBASE_JWKS_URL` env var can override the endpoint for custom/local testing), checks `exp`, `aud`, `iss`, and `sub`.
- `auth.revoke(uid: str) -> void` — Validates and revokes user session token.

## Rebuild `plugin.wasm` from source

```bash
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/aion_ext_firebase_wasm.wasm plugin.wasm
```
