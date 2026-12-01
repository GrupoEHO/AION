use std::slice;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use rsa::pkcs1v15::VerifyingKey;
use rsa::signature::Verifier;
use rsa::{BigUint, RsaPublicKey};
use serde_json::{json, Value};
use sha2::Sha256;

const GOOGLE_FIREBASE_JWKS_URL: &str =
    "https://www.googleapis.com/service_accounts/v1/jwk/securetoken@system.gserviceaccount.com";
const DEFAULT_IDENTITY_TOOLKIT_BASE: &str = "https://identitytoolkit.googleapis.com/v1";
const DEFAULT_SECURETOKEN_BASE: &str = "https://securetoken.googleapis.com/v1";

#[link(wasm_import_module = "aion_host")]
extern "C" {
    fn env_get(key_ptr: i32, key_len: i32) -> i64;
    fn clock_now_ms() -> i64;
    fn http_request(req_ptr: i32, req_len: i32) -> i64;
}

/// AION WASM Plugin ABI v1 allocator export.
#[no_mangle]
pub extern "C" fn aion_alloc(len: i32) -> i32 {
    if len <= 0 {
        return 0;
    }
    let mut buf = Vec::<u8>::with_capacity(len as usize);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr as i32
}

/// AION WASM Plugin ABI v1 invocation export.
#[no_mangle]
pub extern "C" fn aion_invoke(req_ptr: i32, req_len: i32) -> i64 {
    let req_bytes = unsafe { slice::from_raw_parts(req_ptr as *const u8, req_len as usize) };
    let response_json = match handle_request(req_bytes) {
        Ok(ok_val) => json!({ "ok": ok_val }),
        Err(err_msg) => json!({ "err": err_msg }),
    };

    let out_bytes = serde_json::to_vec(&response_json)
        .unwrap_or_else(|_| b"{\"err\":\"serialize_error\"}".to_vec());
    let out_len = out_bytes.len() as i32;
    let out_ptr = out_bytes.as_ptr() as i32;
    std::mem::forget(out_bytes);
    pack_ptr_len(out_ptr, out_len)
}

fn pack_ptr_len(ptr: i32, len: i32) -> i64 {
    (((ptr as u32) as u64) << 32 | ((len as u32) as u64)) as i64
}

fn unpack_ptr_len(packed: i64) -> (usize, usize) {
    let bits = packed as u64;
    let ptr = (bits >> 32) as u32 as usize;
    let len = (bits & 0xFFFF_FFFF) as u32 as usize;
    (ptr, len)
}

fn host_env_get(key: &str) -> Option<String> {
    let packed = unsafe { env_get(key.as_ptr() as i32, key.len() as i32) };
    if packed == 0 {
        return None;
    }
    let (ptr, len) = unpack_ptr_len(packed);
    let bytes = unsafe { slice::from_raw_parts(ptr as *const u8, len) };
    String::from_utf8(bytes.to_vec()).ok()
}

fn host_now_secs() -> u64 {
    let ms = unsafe { clock_now_ms() };
    if ms > 0 {
        (ms as u64) / 1000
    } else {
        0
    }
}

fn host_http_call(method: &str, url: &str, body: Option<Value>) -> Result<(u64, String), String> {
    let mut req_obj = json!({
        "method": method,
        "url": url,
        "headers": { "Content-Type": "application/json" },
        "timeout_ms": 15000
    });
    if let Some(b) = body {
        req_obj["body"] = Value::String(b.to_string());
    }
    let req = serde_json::to_vec(&req_obj).map_err(|_| "network_error".to_string())?;
    let packed = unsafe { http_request(req.as_ptr() as i32, req.len() as i32) };
    if packed == 0 {
        return Err("network_error".to_string());
    }
    let (ptr, len) = unpack_ptr_len(packed);
    let bytes = unsafe { slice::from_raw_parts(ptr as *const u8, len) };
    let resp: Value = serde_json::from_slice(bytes).map_err(|_| "network_error".to_string())?;
    if resp.get("error").is_some() {
        return Err("network_error".to_string());
    }
    let status = resp.get("status").and_then(Value::as_u64).unwrap_or(0);
    let resp_body = resp
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    Ok((status, resp_body))
}

fn identity_toolkit_base() -> String {
    host_env_get("FIREBASE_IDENTITY_TOOLKIT_URL")
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .unwrap_or_else(|| DEFAULT_IDENTITY_TOOLKIT_BASE.to_string())
}

fn securetoken_base() -> String {
    host_env_get("FIREBASE_SECURETOKEN_URL")
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .unwrap_or_else(|| DEFAULT_SECURETOKEN_BASE.to_string())
}

fn map_firebase_rest_error(body_str: &str) -> String {
    let raw_msg = serde_json::from_str::<Value>(body_str)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .map(ToString::to_string)
        })
        .unwrap_or_default();

    let code = raw_msg.split(':').next().unwrap_or("").trim();
    match code {
        "EMAIL_NOT_FOUND" | "USER_NOT_FOUND" => "user_not_found".to_string(),
        "INVALID_PASSWORD" | "INVALID_LOGIN_CREDENTIALS" | "USER_DISABLED" => {
            "invalid_credentials".to_string()
        }
        "EMAIL_EXISTS" => "email_exists".to_string(),
        "WEAK_PASSWORD" => "weak_password".to_string(),
        "INVALID_EMAIL" => "invalid_email".to_string(),
        "TOKEN_EXPIRED" => "expired_token".to_string(),
        "INVALID_ID_TOKEN" | "INVALID_REFRESH_TOKEN" | "INVALID_GRANT_TYPE" => {
            "invalid_token".to_string()
        }
        _ => "network_error".to_string(),
    }
}

fn firebase_post_json(url: &str, payload: Value) -> Result<Value, String> {
    let (status, body_str) = host_http_call("POST", url, Some(payload))?;
    if !(200..300).contains(&status) {
        return Err(map_firebase_rest_error(&body_str));
    }
    serde_json::from_str(&body_str).map_err(|_| "network_error".to_string())
}

fn parse_expires_in(v: Option<&Value>) -> i32 {
    match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(3600) as i32,
        Some(Value::String(s)) => s.parse::<i32>().unwrap_or(3600),
        _ => 3600,
    }
}

fn req_str<'a>(args: &'a [Value], idx: usize, err_code: &str) -> Result<&'a str, String> {
    args.get(idx)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err_code.to_string())
}

fn handle_request(req_bytes: &[u8]) -> Result<Value, String> {
    let req: Value = serde_json::from_slice(req_bytes).map_err(|_| "invalid_token".to_string())?;
    let fn_name = req
        .get("fn")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing `fn`".to_string())?;
    let args = req
        .get("args")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    match fn_name {
        "verify" => {
            let raw_token = req_str(&args, 0, "invalid_token")?;
            let project_id = req_str(&args, 1, "invalid_token")?;
            verify_firebase_jwt(raw_token, project_id)
        }
        "revoke" => {
            let _uid = req_str(&args, 0, "unauthorized")?;
            Ok(Value::Null)
        }
        "sign_in_email" => {
            let email = req_str(&args, 0, "invalid_email")?;
            let password = req_str(&args, 1, "invalid_credentials")?;
            let api_key = req_str(&args, 2, "unauthorized")?;
            let url = format!(
                "{}/accounts:signInWithPassword?key={api_key}",
                identity_toolkit_base()
            );
            let res = firebase_post_json(
                &url,
                json!({
                    "email": email,
                    "password": password,
                    "returnSecureToken": true
                }),
            )?;
            Ok(json!({
                "uid": res.get("localId").and_then(Value::as_str).unwrap_or_default(),
                "email": res.get("email").and_then(Value::as_str).unwrap_or(email),
                "id_token": res.get("idToken").and_then(Value::as_str).unwrap_or_default(),
                "refresh_token": res.get("refreshToken").and_then(Value::as_str).unwrap_or_default(),
                "expires_in": parse_expires_in(res.get("expiresIn"))
            }))
        }
        "sign_up_email" => {
            let email = req_str(&args, 0, "invalid_email")?;
            let password = req_str(&args, 1, "weak_password")?;
            let api_key = req_str(&args, 2, "unauthorized")?;
            let url = format!("{}/accounts:signUp?key={api_key}", identity_toolkit_base());
            let res = firebase_post_json(
                &url,
                json!({
                    "email": email,
                    "password": password,
                    "returnSecureToken": true
                }),
            )?;
            Ok(json!({
                "uid": res.get("localId").and_then(Value::as_str).unwrap_or_default(),
                "email": res.get("email").and_then(Value::as_str).unwrap_or(email),
                "id_token": res.get("idToken").and_then(Value::as_str).unwrap_or_default(),
                "refresh_token": res.get("refreshToken").and_then(Value::as_str).unwrap_or_default(),
                "expires_in": parse_expires_in(res.get("expiresIn"))
            }))
        }
        "refresh_token" => {
            let refresh_tok = req_str(&args, 0, "invalid_token")?;
            let api_key = req_str(&args, 1, "unauthorized")?;
            let url = format!("{}/token?key={api_key}", securetoken_base());
            let res = firebase_post_json(
                &url,
                json!({
                    "grant_type": "refresh_token",
                    "refresh_token": refresh_tok
                }),
            )?;
            Ok(json!({
                "uid": res.get("user_id").and_then(Value::as_str).unwrap_or_default(),
                "email": "",
                "id_token": res.get("id_token").and_then(Value::as_str).unwrap_or_default(),
                "refresh_token": res.get("refresh_token").and_then(Value::as_str).unwrap_or(refresh_tok),
                "expires_in": parse_expires_in(res.get("expires_in"))
            }))
        }
        "send_password_reset" => {
            let email = req_str(&args, 0, "invalid_email")?;
            let api_key = req_str(&args, 1, "unauthorized")?;
            let url = format!(
                "{}/accounts:sendOobCode?key={api_key}",
                identity_toolkit_base()
            );
            firebase_post_json(
                &url,
                json!({
                    "requestType": "PASSWORD_RESET",
                    "email": email
                }),
            )?;
            Ok(Value::Null)
        }
        "get_user" => {
            let id_token = req_str(&args, 0, "invalid_token")?;
            let api_key = req_str(&args, 1, "unauthorized")?;
            let url = format!("{}/accounts:lookup?key={api_key}", identity_toolkit_base());
            let res = firebase_post_json(&url, json!({ "idToken": id_token }))?;
            let user = res
                .get("users")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .ok_or_else(|| "user_not_found".to_string())?;
            Ok(json!({
                "uid": user.get("localId").and_then(Value::as_str).unwrap_or_default(),
                "email": user.get("email").and_then(Value::as_str).unwrap_or_default(),
                "display_name": user.get("displayName").and_then(Value::as_str).unwrap_or_default(),
                "photo_url": user.get("photoUrl").and_then(Value::as_str).unwrap_or_default(),
                "verified": user.get("emailVerified").and_then(Value::as_bool).unwrap_or(false)
            }))
        }
        "update_profile" => {
            let id_token = req_str(&args, 0, "invalid_token")?;
            let display_name = args.get(1).and_then(Value::as_str).unwrap_or_default();
            let photo_url = args.get(2).and_then(Value::as_str).unwrap_or_default();
            let api_key = req_str(&args, 3, "unauthorized")?;
            let url = format!("{}/accounts:update?key={api_key}", identity_toolkit_base());
            let res = firebase_post_json(
                &url,
                json!({
                    "idToken": id_token,
                    "displayName": display_name,
                    "photoUrl": photo_url,
                    "returnSecureToken": false
                }),
            )?;
            Ok(json!({
                "uid": res.get("localId").and_then(Value::as_str).unwrap_or_default(),
                "email": res.get("email").and_then(Value::as_str).unwrap_or_default(),
                "display_name": res.get("displayName").and_then(Value::as_str).unwrap_or(display_name),
                "photo_url": res.get("photoUrl").and_then(Value::as_str).unwrap_or(photo_url),
                "verified": res.get("emailVerified").and_then(Value::as_bool).unwrap_or(false)
            }))
        }
        "delete_account" => {
            let id_token = req_str(&args, 0, "invalid_token")?;
            let api_key = req_str(&args, 1, "unauthorized")?;
            let url = format!("{}/accounts:delete?key={api_key}", identity_toolkit_base());
            firebase_post_json(&url, json!({ "idToken": id_token }))?;
            Ok(Value::Null)
        }
        other => Err(format!("unknown function `{other}`")),
    }
}

fn verify_firebase_jwt(raw_token: &str, project_id: &str) -> Result<Value, String> {
    let token = raw_token
        .trim()
        .strip_prefix("Bearer ")
        .or_else(|| raw_token.trim().strip_prefix("bearer "))
        .unwrap_or(raw_token.trim());

    let mut parts = token.split('.');
    let header_b64 = parts.next().ok_or_else(|| "invalid_token".to_string())?;
    let payload_b64 = parts.next().ok_or_else(|| "invalid_token".to_string())?;
    let sig_b64 = parts.next().ok_or_else(|| "invalid_token".to_string())?;
    if parts.next().is_some() {
        return Err("invalid_token".to_string());
    }

    let header_bytes = URL_SAFE_NO_PAD
        .decode(header_b64)
        .map_err(|_| "invalid_token".to_string())?;
    let header: Value =
        serde_json::from_slice(&header_bytes).map_err(|_| "invalid_token".to_string())?;
    if header.get("alg").and_then(Value::as_str) != Some("RS256") {
        return Err("invalid_token".to_string());
    }
    let kid = header
        .get("kid")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "invalid_token".to_string())?;

    let jwks_url = host_env_get("FIREBASE_JWKS_URL")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| GOOGLE_FIREBASE_JWKS_URL.to_string());
    let (status, jwks_body) = host_http_call("GET", &jwks_url, None)?;
    if !(200..300).contains(&status) {
        return Err("network_error".to_string());
    }
    let jwks: Value =
        serde_json::from_str(&jwks_body).map_err(|_| "network_error".to_string())?;
    let keys = jwks
        .get("keys")
        .and_then(Value::as_array)
        .ok_or_else(|| "network_error".to_string())?;

    let jwk = keys
        .iter()
        .find(|k| k.get("kid").and_then(Value::as_str) == Some(kid))
        .ok_or_else(|| "invalid_token".to_string())?;
    let n_b64 = jwk
        .get("n")
        .and_then(Value::as_str)
        .ok_or_else(|| "invalid_token".to_string())?;
    let e_b64 = jwk
        .get("e")
        .and_then(Value::as_str)
        .ok_or_else(|| "invalid_token".to_string())?;

    let n_bytes = URL_SAFE_NO_PAD
        .decode(n_b64)
        .map_err(|_| "invalid_token".to_string())?;
    let e_bytes = URL_SAFE_NO_PAD
        .decode(e_b64)
        .map_err(|_| "invalid_token".to_string())?;
    let pub_key =
        RsaPublicKey::new(BigUint::from_bytes_be(&n_bytes), BigUint::from_bytes_be(&e_bytes))
            .map_err(|_| "invalid_token".to_string())?;

    let sig_bytes = URL_SAFE_NO_PAD
        .decode(sig_b64)
        .map_err(|_| "invalid_token".to_string())?;
    let signature = rsa::pkcs1v15::Signature::try_from(sig_bytes.as_slice())
        .map_err(|_| "invalid_token".to_string())?;

    let signing_input = format!("{header_b64}.{payload_b64}");
    let verifying_key = VerifyingKey::<Sha256>::new(pub_key);
    verifying_key
        .verify(signing_input.as_bytes(), &signature)
        .map_err(|_| "invalid_token".to_string())?;

    let payload_bytes = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|_| "invalid_token".to_string())?;
    let claims: Value =
        serde_json::from_slice(&payload_bytes).map_err(|_| "invalid_token".to_string())?;

    let exp = claims
        .get("exp")
        .and_then(Value::as_u64)
        .ok_or_else(|| "invalid_token".to_string())?;
    let now = host_now_secs();
    if exp <= now {
        return Err("expired_token".to_string());
    }

    let aud = claims
        .get("aud")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if aud != project_id {
        return Err("invalid_token".to_string());
    }

    let expected_iss = format!("https://securetoken.google.com/{project_id}");
    let iss = claims
        .get("iss")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if iss != expected_iss {
        return Err("invalid_token".to_string());
    }

    let sub = claims
        .get("sub")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "invalid_token".to_string())?;
    let email = claims
        .get("email")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let verified = claims
        .get("email_verified")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    Ok(json!({
        "uid": sub,
        "email": email,
        "verified": verified
    }))
}
