# `aion-ext-firebase` (Hybrid Client + Server `#EXT` Plugin for AION)

Full **Firebase Auth** plugin (`aion/firebase-auth@2.1.0`) supporting **zero-backend client flows** (Web ESM + WASM Worker, Android `FirebaseAuth`, iOS `FirebaseAuth` via SPM) AND **server-side JWT RS256 verification** (`plugin.wasm` in `aion-runtime-net` / `aion build server`).

## Install from GitHub (Go-style)

```bash
aion ext install github.com/GrupoEHO/aion-ext-firebase
# Or globally:
aion ext install github.com/GrupoEHO/aion-ext-firebase --global
```

## Functions (`aion/firebase-auth@2.1.0`)

### Client + Server Auth Flows (`scope: ["client", "server"]`)
- `auth.sign_in_email(email: str, password: str, api_key: str) -> @AuthSession`
- `auth.sign_up_email(email: str, password: str, api_key: str) -> @AuthSession`
- `auth.refresh_token(refresh_token: str, api_key: str) -> @AuthSession`
- `auth.send_password_reset(email: str, api_key: str) -> void`
- `auth.get_user(id_token: str, api_key: str) -> @UserProfile`
- `auth.update_profile(id_token: str, display_name: str, photo_url: str, api_key: str) -> @UserProfile`
- `auth.delete_account(id_token: str, api_key: str) -> void`

### Server-Only Verification (`scope: ["server"]`)
- `auth.verify(token: str, project_id: str) -> @AuthUser`
- `auth.revoke(uid: str) -> void`

## Types
- `@AuthUser`: `{ uid: str, email: str, verified: bool }`
- `@AuthSession`: `{ uid: str, email: str, id_token: str, refresh_token: str, expires_in: i32 }`
- `@UserProfile`: `{ uid: str, email: str, display_name: str, photo_url: str, verified: bool }`

## Zero-Backend Client Usage (Web / Android / iOS)

Put public client config in `aion.toml` (or pass `api_key` directly; on Android/iOS you can also drop `google-services.json` / `GoogleService-Info.plist` in the project root):

```toml
[client_env]
FIREBASE_API_KEY = "AIzaSy..."
```

```aion
#EXT:auth = "aion/firebase-auth@2.1"

#S_email:str = ""
#S_pass:str = "" @sensitive
#S_sess:map<str, any> = {}
#S_uid:str = "" @persist

#ACT_login {
  #S_sess = auth.sign_in_email(#S_email, #S_pass, "");
  #S_uid = #S_sess.uid;
  NAV(#N_home)
}

#N_btn_login:BTN[w:180, h:44, r:8, bg:#2563EB]{#N_lbl}
  @tap->RUN(#ACT_login)
  @err->TOAST("Credenciales inválidas")
```

## Server / Middleware Usage (Optional)

```aion
#CFG:ENV{FB_API_KEY, FB_PROJ_ID}
#EXT:auth = "aion/firebase-auth@2.1"

#SRV0:HTTP[port:8080, proto:on]

#MW_auth:PIPE(ctx) {
  let tok = ctx.hdr("Authorization")
  let usr = auth.verify(tok, CFG.FB_PROJ_ID) ? ERR(401, "invalid_token")
  ctx.set("uid", usr.uid) -> NEXT
}
```

## Emulator / Custom Endpoint Overrides (optional env vars / `[client_env]`)
- `FIREBASE_IDENTITY_TOOLKIT_URL` (default `https://identitytoolkit.googleapis.com/v1`)
- `FIREBASE_SECURETOKEN_URL` (default `https://securetoken.googleapis.com/v1`)
- `FIREBASE_JWKS_URL` (default Google's Firebase JWKS endpoint)
