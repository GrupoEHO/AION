use std::slice;

use serde_json::{json, Map, Value};

const ENV_MONGO_URL: &str = "__AION_MONGO_DATA_API_URL";

#[link(wasm_import_module = "aion_host")]
extern "C" {
    fn env_get(key_ptr: i32, key_len: i32) -> i64;
    fn env_set(key_ptr: i32, key_len: i32, val_ptr: i32, val_len: i32, overwrite: i32) -> i32;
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

fn host_env_set(key: &str, val: &str) {
    unsafe {
        env_set(
            key.as_ptr() as i32,
            key.len() as i32,
            val.as_ptr() as i32,
            val.len() as i32,
            1,
        );
    }
}

fn resolve_base_url() -> Result<String, String> {
    host_env_get(ENV_MONGO_URL)
        .or_else(|| host_env_get("MONGO_DATA_API_URL"))
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .ok_or_else(|| "connection_failed".to_string())
}

fn data_api_call(action: &str, collection: &str, mut body_fields: Map<String, Value>) -> Result<Value, String> {
    let base_url = resolve_base_url()?;
    let endpoint = format!("{base_url}/action/{action}");

    let data_source = host_env_get("MONGO_DATA_SOURCE")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Cluster0".to_string());
    let database = host_env_get("MONGO_DATABASE")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "aion".to_string());

    body_fields.insert("dataSource".to_string(), json!(data_source));
    body_fields.insert("database".to_string(), json!(database));
    body_fields.insert("collection".to_string(), json!(collection));

    let mut headers = Map::new();
    headers.insert("Content-Type".to_string(), json!("application/json"));
    if let Some(api_key) = host_env_get("MONGO_API_KEY").filter(|s| !s.trim().is_empty()) {
        headers.insert("api-key".to_string(), json!(api_key));
    }
    if let Some(token) = host_env_get("MONGO_AUTH_TOKEN").filter(|s| !s.trim().is_empty()) {
        headers.insert("Authorization".to_string(), json!(format!("Bearer {token}")));
    }

    let req_bytes = serde_json::to_vec(&json!({
        "method": "POST",
        "url": endpoint,
        "headers": headers,
        "body": Value::Object(body_fields).to_string(),
        "timeout_ms": 15000
    }))
    .map_err(|_| "invalid_query".to_string())?;

    let packed = unsafe { http_request(req_bytes.as_ptr() as i32, req_bytes.len() as i32) };
    if packed == 0 {
        return Err("connection_failed".to_string());
    }
    let (ptr, len) = unpack_ptr_len(packed);
    let resp_bytes = unsafe { slice::from_raw_parts(ptr as *const u8, len) };
    let resp: Value =
        serde_json::from_slice(resp_bytes).map_err(|_| "connection_failed".to_string())?;
    if let Some(err) = resp.get("error").and_then(Value::as_str) {
        if err.contains("timed out") {
            return Err("timeout".to_string());
        }
        return Err(format!("connection_failed: {err}"));
    }

    let status = resp.get("status").and_then(Value::as_u64).unwrap_or(0);
    let body_str = resp.get("body").and_then(Value::as_str).unwrap_or_default();
    if status == 404 {
        return Err("not_found".to_string());
    }
    if !(200..300).contains(&status) {
        return Err(format!("invalid_query: HTTP {status}: {body_str}"));
    }

    serde_json::from_str(body_str).map_err(|_| "invalid_query".to_string())
}

fn handle_request(req_bytes: &[u8]) -> Result<Value, String> {
    let req: Value =
        serde_json::from_slice(req_bytes).map_err(|_| "invalid_query".to_string())?;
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
        "connect" => {
            let uri = args
                .first()
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "connection_failed: empty URI".to_string())?;
            if !uri.starts_with("http://") && !uri.starts_with("https://") {
                return Err(format!(
                    "connection_failed: WASM mongo requires an HTTP(S) Data API / REST bridge URL, got `{uri}`"
                ));
            }
            host_env_set(ENV_MONGO_URL, uri);
            Ok(Value::Null)
        }
        "find_one" => {
            let coll = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_query".to_string())?;
            let filter = args.get(1).cloned().unwrap_or_else(|| json!({}));
            let mut body = Map::new();
            body.insert("filter".to_string(), filter);
            let res = data_api_call("findOne", coll, body)?;
            match res.get("document") {
                Some(doc) if !doc.is_null() => Ok(doc.clone()),
                _ => Err("not_found".to_string()),
            }
        }
        "find_many" => {
            let coll = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_query".to_string())?;
            let filter = args.get(1).cloned().unwrap_or_else(|| json!({}));
            let mut body = Map::new();
            body.insert("filter".to_string(), filter);
            let res = data_api_call("find", coll, body)?;
            Ok(res
                .get("documents")
                .cloned()
                .unwrap_or_else(|| Value::Array(vec![])))
        }
        "ins" => {
            let coll = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_query".to_string())?;
            let doc = args.get(1).cloned().unwrap_or_else(|| json!({}));
            let mut body = Map::new();
            body.insert("document".to_string(), doc);
            let res = data_api_call("insertOne", coll, body)?;
            let id = res
                .get("insertedId")
                .and_then(Value::as_str)
                .map(ToString::to_string)
                .or_else(|| res.get("insertedId").map(ToString::to_string))
                .unwrap_or_default();
            Ok(json!({ "id": id }))
        }
        "upd" => {
            let coll = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_query".to_string())?;
            let filter = args.get(1).cloned().unwrap_or_else(|| json!({}));
            let update = args.get(2).cloned().unwrap_or_else(|| json!({}));
            let mut body = Map::new();
            body.insert("filter".to_string(), filter);
            body.insert("update".to_string(), update);
            let res = data_api_call("updateOne", coll, body)?;
            let matched = res
                .get("matchedCount")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            let modified = res
                .get("modifiedCount")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            if matched == 0 {
                return Err("not_found".to_string());
            }
            Ok(json!({ "matched": matched, "modified": modified }))
        }
        "del" => {
            let coll = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_query".to_string())?;
            let filter = args.get(1).cloned().unwrap_or_else(|| json!({}));
            let mut body = Map::new();
            body.insert("filter".to_string(), filter);
            let res = data_api_call("deleteMany", coll, body)?;
            let deleted = res
                .get("deletedCount")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            Ok(json!(deleted))
        }
        other => Err(format!("unknown function `{other}`")),
    }
}
