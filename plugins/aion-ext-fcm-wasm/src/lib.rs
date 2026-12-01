use std::slice;

use serde_json::{json, Map, Value};

const DEFAULT_FCM_API: &str = "https://fcm.googleapis.com/v1";

#[link(wasm_import_module = "aion_host")]
extern "C" {
    fn env_get(key_ptr: i32, key_len: i32) -> i64;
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

fn fcm_send_url(project_id: &str) -> String {
    let base = host_env_get("FCM_API_URL")
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .unwrap_or_else(|| DEFAULT_FCM_API.to_string());
    format!("{base}/projects/{project_id}/messages:send")
}

fn resolve_access_token(opt_token: Option<&str>) -> Result<String, String> {
    opt_token
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.strip_prefix("Bearer ")
                .or_else(|| s.strip_prefix("bearer "))
                .unwrap_or(s)
                .to_string()
        })
        .or_else(|| {
            host_env_get("FCM_ACCESS_TOKEN")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .ok_or_else(|| "unauthorized".to_string())
}

fn normalize_data_map(val: Option<&Value>) -> Option<Map<String, Value>> {
    let obj = val.and_then(Value::as_object)?;
    if obj.is_empty() {
        return None;
    }
    let mut out = Map::new();
    for (k, v) in obj {
        let s = match v {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        };
        out.insert(k.clone(), Value::String(s));
    }
    Some(out)
}

fn send_fcm_message(
    project_id: &str,
    message: Map<String, Value>,
    opt_access_token: Option<&str>,
) -> Result<Value, String> {
    let access_token = resolve_access_token(opt_access_token)?;
    let url = fcm_send_url(project_id);

    let payload = json!({ "message": Value::Object(message) });
    let req = serde_json::to_vec(&json!({
        "method": "POST",
        "url": url,
        "headers": {
            "Content-Type": "application/json",
            "Authorization": format!("Bearer {access_token}")
        },
        "body": payload.to_string(),
        "timeout_ms": 15000
    }))
    .map_err(|_| "network_error".to_string())?;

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
    let body_str = resp.get("body").and_then(Value::as_str).unwrap_or_default();

    match status {
        200..=299 => {
            let parsed: Value = serde_json::from_str(body_str).unwrap_or_else(|_| json!({}));
            let message_id = parsed
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            Ok(json!({
                "message_id": message_id,
                "ok": true
            }))
        }
        401 | 403 => Err("unauthorized".to_string()),
        404 => Err("unregistered_token".to_string()),
        400 => {
            if body_str.contains("UNREGISTERED") {
                Err("unregistered_token".to_string())
            } else {
                Err("invalid_argument".to_string())
            }
        }
        _ => Err(format!("network_error: HTTP {status}")),
    }
}

fn req_str<'a>(args: &'a [Value], idx: usize) -> Result<&'a str, String> {
    args.get(idx)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "invalid_argument".to_string())
}

fn opt_str<'a>(args: &'a [Value], idx: usize) -> Option<&'a str> {
    args.get(idx)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn handle_request(req_bytes: &[u8]) -> Result<Value, String> {
    let req: Value =
        serde_json::from_slice(req_bytes).map_err(|_| "invalid_argument".to_string())?;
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
        "send_to_token" => {
            let project_id = req_str(&args, 0)?;
            let device_token = req_str(&args, 1)?;
            let title = req_str(&args, 2)?;
            let body = req_str(&args, 3)?;
            let data = normalize_data_map(args.get(4));
            let access_token = opt_str(&args, 5);

            let mut msg = Map::new();
            msg.insert("token".to_string(), json!(device_token));
            msg.insert(
                "notification".to_string(),
                json!({ "title": title, "body": body }),
            );
            if let Some(d) = data {
                msg.insert("data".to_string(), Value::Object(d));
            }
            send_fcm_message(project_id, msg, access_token)
        }
        "send_to_topic" => {
            let project_id = req_str(&args, 0)?;
            let topic = req_str(&args, 1)?;
            let title = req_str(&args, 2)?;
            let body = req_str(&args, 3)?;
            let data = normalize_data_map(args.get(4));
            let access_token = opt_str(&args, 5);

            let mut msg = Map::new();
            msg.insert("topic".to_string(), json!(topic));
            msg.insert(
                "notification".to_string(),
                json!({ "title": title, "body": body }),
            );
            if let Some(d) = data {
                msg.insert("data".to_string(), Value::Object(d));
            }
            send_fcm_message(project_id, msg, access_token)
        }
        "send_data" => {
            let project_id = req_str(&args, 0)?;
            let device_token = req_str(&args, 1)?;
            let data = normalize_data_map(args.get(2))
                .ok_or_else(|| "invalid_argument".to_string())?;
            let access_token = opt_str(&args, 3);

            let mut msg = Map::new();
            msg.insert("token".to_string(), json!(device_token));
            msg.insert("data".to_string(), Value::Object(data));
            send_fcm_message(project_id, msg, access_token)
        }
        other => Err(format!("unknown function `{other}`")),
    }
}
