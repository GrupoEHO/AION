use std::slice;

use serde_json::{json, Map, Value};

const DEFAULT_STORAGE_API: &str = "https://firebasestorage.googleapis.com/v0";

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

fn storage_api_base() -> String {
    host_env_get("FIREBASE_STORAGE_API_URL")
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .unwrap_or_else(|| DEFAULT_STORAGE_API.to_string())
}

fn resolve_token(opt_token: Option<&str>) -> Option<String> {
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
            host_env_get("FIREBASE_STORAGE_TOKEN")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            let hi = b >> 4;
            let lo = b & 0x0F;
            out.push(hex_digit(hi));
            out.push(hex_digit(lo));
        }
    }
    out
}

fn hex_digit(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'A' + (n - 10)) as char,
        _ => '0',
    }
}

fn build_download_url(bucket: &str, object_path: &str, download_token: Option<&str>) -> String {
    let base = storage_api_base();
    let encoded = percent_encode(object_path.trim_start_matches('/'));
    match download_token.filter(|s| !s.trim().is_empty()) {
        Some(tok) => format!("{base}/b/{bucket}/o/{encoded}?alt=media&token={tok}"),
        None => format!("{base}/b/{bucket}/o/{encoded}?alt=media"),
    }
}

enum HttpBody<'a> {
    None,
    Text(&'a str),
    Bytes(&'a [u8]),
}

fn host_http_call(
    method: &str,
    url: &str,
    content_type: Option<&str>,
    token: Option<&str>,
    body: Option<&str>,
) -> Result<(u64, String), String> {
    let payload = match body {
        Some(b) => HttpBody::Text(b),
        None => HttpBody::None,
    };
    host_http_call_body(method, url, content_type, token, payload)
}

fn host_http_call_body(
    method: &str,
    url: &str,
    content_type: Option<&str>,
    token: Option<&str>,
    body: HttpBody<'_>,
) -> Result<(u64, String), String> {
    let mut headers = Map::new();
    if let Some(ct) = content_type {
        headers.insert("Content-Type".to_string(), json!(ct));
    }
    if let Some(tok) = resolve_token(token) {
        headers.insert("Authorization".to_string(), json!(format!("Bearer {tok}")));
    }

    let mut req_obj = json!({
        "method": method,
        "url": url,
        "headers": headers,
        "timeout_ms": 30000
    });
    match body {
        HttpBody::None => {}
        HttpBody::Text(b) => {
            req_obj["body"] = Value::String(b.to_string());
        }
        HttpBody::Bytes(bytes) => {
            req_obj["body_bytes"] = json!(bytes);
        }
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

fn map_status_err(status: u64) -> String {
    match status {
        401 | 403 => "unauthorized".to_string(),
        404 => "not_found".to_string(),
        400 => "invalid_argument".to_string(),
        _ => format!("network_error: HTTP {status}"),
    }
}

fn parse_storage_object(bucket: &str, fallback_path: &str, raw: &Value) -> Value {
    let name = raw
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(fallback_path);
    let out_bucket = raw.get("bucket").and_then(Value::as_str).unwrap_or(bucket);
    let content_type = raw
        .get("contentType")
        .and_then(Value::as_str)
        .unwrap_or("application/octet-stream");
    let size = match raw.get("size") {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) as i32,
        Some(Value::String(s)) => s.parse::<i32>().unwrap_or(0),
        _ => 0,
    };
    let dl_token = raw
        .get("downloadTokens")
        .and_then(Value::as_str)
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let download_url = build_download_url(out_bucket, name, dl_token);

    json!({
        "name": name,
        "bucket": out_bucket,
        "content_type": content_type,
        "size": size,
        "download_url": download_url
    })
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

fn parse_byte_array(arr: &[Value]) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(n) = item.as_u64() else {
            return Err("invalid_argument".to_string());
        };
        if n > 255 {
            return Err("invalid_argument".to_string());
        }
        out.push(n as u8);
    }
    Ok(out)
}

fn req_arg_bytes(args: &[Value], idx: usize) -> Result<Vec<u8>, String> {
    match args.get(idx) {
        Some(Value::Object(obj)) => {
            if let Some(Value::Array(arr)) = obj.get("$bytes") {
                parse_byte_array(arr)
            } else {
                Err("invalid_argument".to_string())
            }
        }
        Some(Value::Array(arr)) => parse_byte_array(arr),
        Some(Value::String(s)) => Ok(s.as_bytes().to_vec()),
        _ => Err("invalid_argument".to_string()),
    }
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
        "upload_text" => {
            let bucket = req_str(&args, 0)?;
            let object_path = req_str(&args, 1)?.trim_start_matches('/');
            let content = args
                .get(2)
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_argument".to_string())?;
            let content_type = opt_str(&args, 3).unwrap_or("text/plain; charset=utf-8");
            let token = opt_str(&args, 4);

            let url = format!(
                "{}/b/{bucket}/o?uploadType=media&name={}",
                storage_api_base(),
                percent_encode(object_path)
            );
            let (status, body) =
                host_http_call("POST", &url, Some(content_type), token, Some(content))?;
            if !(200..300).contains(&status) {
                return Err(map_status_err(status));
            }
            let parsed: Value =
                serde_json::from_str(&body).map_err(|_| "network_error".to_string())?;
            Ok(parse_storage_object(bucket, object_path, &parsed))
        }
        "upload_bytes" => {
            let bucket = req_str(&args, 0)?;
            let object_path = req_str(&args, 1)?.trim_start_matches('/');
            let data = req_arg_bytes(&args, 2)?;
            let content_type = opt_str(&args, 3).unwrap_or("application/octet-stream");
            let token = opt_str(&args, 4);

            let url = format!(
                "{}/b/{bucket}/o?uploadType=media&name={}",
                storage_api_base(),
                percent_encode(object_path)
            );
            let (status, body) = host_http_call_body(
                "POST",
                &url,
                Some(content_type),
                token,
                HttpBody::Bytes(&data),
            )?;
            if !(200..300).contains(&status) {
                return Err(map_status_err(status));
            }
            let parsed: Value =
                serde_json::from_str(&body).map_err(|_| "network_error".to_string())?;
            Ok(parse_storage_object(bucket, object_path, &parsed))
        }
        "download_text" => {
            let bucket = req_str(&args, 0)?;
            let object_path = req_str(&args, 1)?;
            let token = opt_str(&args, 2);
            let url = build_download_url(bucket, object_path, None);
            let (status, body) = host_http_call("GET", &url, None, token, None)?;
            if !(200..300).contains(&status) {
                return Err(map_status_err(status));
            }
            Ok(Value::String(body))
        }
        "get_metadata" => {
            let bucket = req_str(&args, 0)?;
            let object_path = req_str(&args, 1)?.trim_start_matches('/');
            let token = opt_str(&args, 2);
            let url = format!(
                "{}/b/{bucket}/o/{}",
                storage_api_base(),
                percent_encode(object_path)
            );
            let (status, body) = host_http_call("GET", &url, None, token, None)?;
            if !(200..300).contains(&status) {
                return Err(map_status_err(status));
            }
            let parsed: Value =
                serde_json::from_str(&body).map_err(|_| "network_error".to_string())?;
            Ok(parse_storage_object(bucket, object_path, &parsed))
        }
        "delete_object" => {
            let bucket = req_str(&args, 0)?;
            let object_path = req_str(&args, 1)?.trim_start_matches('/');
            let token = opt_str(&args, 2);
            let url = format!(
                "{}/b/{bucket}/o/{}",
                storage_api_base(),
                percent_encode(object_path)
            );
            let (status, _) = host_http_call("DELETE", &url, None, token, None)?;
            if !(200..300).contains(&status) {
                return Err(map_status_err(status));
            }
            Ok(Value::Null)
        }
        "list_objects" => {
            let bucket = req_str(&args, 0)?;
            let prefix = opt_str(&args, 1).unwrap_or("");
            let limit = args
                .get(2)
                .and_then(Value::as_i64)
                .filter(|&n| n > 0)
                .unwrap_or(100);
            let token = opt_str(&args, 3);
            let url = format!(
                "{}/b/{bucket}/o?prefix={}&maxResults={limit}",
                storage_api_base(),
                percent_encode(prefix)
            );
            let (status, body) = host_http_call("GET", &url, None, token, None)?;
            if !(200..300).contains(&status) {
                return Err(map_status_err(status));
            }
            let parsed: Value =
                serde_json::from_str(&body).map_err(|_| "network_error".to_string())?;
            let items = parsed
                .get("items")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            Ok(Value::Array(items))
        }
        "public_url" => {
            let bucket = req_str(&args, 0)?;
            let object_path = req_str(&args, 1)?;
            let dl_token = opt_str(&args, 2);
            Ok(Value::String(build_download_url(bucket, object_path, dl_token)))
        }
        other => Err(format!("unknown function `{other}`")),
    }
}
