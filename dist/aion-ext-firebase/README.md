# `aion-ext-firebase` (WebAssembly `#EXT` Plugin for AION)

Full **Firebase Auth** plugin (`aion/firebase-auth@2.1.0`) compiled to portable WebAssembly (`AION WASM Plugin ABI v1`) — combines **user authentication flows** (sign-in, sign-up, refresh token, password reset, profile lookup/update, delete account via Firebase Identity Toolkit REST API) AND **server-side JWT RS256 verification** (against Google's JWKS).

## Install from GitHub (Go-style)

```bash
aion ext install github.com/GrupoEHO/aion-ext-firebase
# Or globally:
aion ext install github.com/GrupoEHO/aion-ext-firebase --global
```

## Functions (`aion/firebase-auth@2.1.0`)

### Client / User Auth Flows (Firebase Identity Toolkit REST API)
- `auth.sign_in_email(email: str, password: str, api_key: str) -> @AuthSession`
- `auth.sign_up_email(email: str, password: str, api_key: str) -> @AuthSession`
- `auth.refresh_token(refresh_token: str, api_key: str) -> @AuthSession`
- `auth.send_password_reset(email: str, api_key: str) -> void`
- `auth.get_user(id_token: str, api_key: str) -> @UserProfile`
- `auth.update_profile(id_token: str, display_name: str, photo_url: str, api_key: str) -> @UserProfile`
- `auth.delete_account(id_token: str, api_key: str) -> void`

### Server / Middleware Verification
- `auth.verify(token: str, project_id: str) -> @AuthUser`
- `auth.revoke(uid: str) -> void`

## Types
- `@AuthUser`: `{ uid: str, email: str, verified: bool }`
- `@AuthSession`: `{ uid: str, email: str, id_token: str, refresh_token: str, expires_in: i32 }`
- `@UserProfile`: `{ uid: str, email: str, display_name: str, photo_url: str, verified: bool }`

## Usage in `.aion`

```aion
#CFG:ENV{FB_API_KEY, FB_PROJ_ID}
#EXT:auth = "aion/firebase-auth@2.1"

#SRV0:HTTP[port:8080, proto:on]

#MW_auth:PIPE(ctx) {
  let tok = ctx.hdr("Authorization")
  let usr = auth.verify(tok, CFG.FB_PROJ_ID) ? ERR(401, "invalid_token")
  ctx.set("uid", usr.uid) -> NEXT
}

#API_login:#SRV0.POST["/v1/auth/login"] IN{email:str, password:str} OUT{uid:str, id_token:str, refresh_token:str} {
  let sess = auth.sign_in_email(in.email, in.password, CFG.FB_API_KEY) ? ERR(401, "invalid_credentials")
  {uid: sess.uid, id_token: sess.id_token, refresh_token: sess.refresh_token} -> RET
}

#API_me:#SRV0.GET["/v1/auth/me", #MW_auth] OUT{uid:str, email:str, display_name:str} {
  let prof = auth.get_user(ctx.hdr("Authorization"), CFG.FB_API_KEY) ? ERR(401, "invalid_token")
  {uid: prof.uid, email: prof.email, display_name: prof.display_name} -> RET
}
```

## Emulator / Custom Endpoint Overrides (optional env vars)
- `FIREBASE_IDENTITY_TOOLKIT_URL` (default `https://identitytoolkit.googleapis.com/v1`)
- `FIREBASE_SECURETOKEN_URL` (default `https://securetoken.googleapis.com/v1`)
- `FIREBASE_JWKS_URL` (default Google's Firebase JWKS endpoint)
