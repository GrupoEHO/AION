use std::slice;

use serde_json::{json, Map, Value};

const DEFAULT_FIRESTORE_API: &str = "https://firestore.googleapis.com/v1";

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

fn firestore_documents_base(project_id: &str) -> String {
    let api_base = host_env_get("FIRESTORE_API_URL")
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .unwrap_or_else(|| DEFAULT_FIRESTORE_API.to_string());
    let db_id = host_env_get("FIRESTORE_DATABASE_ID")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "(default)".to_string());
    format!("{api_base}/projects/{project_id}/databases/{db_id}/documents")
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
            host_env_get("FIRESTORE_AUTH_TOKEN")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
}

fn host_http_json(
    method: &str,
    url: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> Result<Value, String> {
    let mut headers = Map::new();
    headers.insert("Content-Type".to_string(), json!("application/json"));
    if let Some(tok) = resolve_token(token) {
        headers.insert("Authorization".to_string(), json!(format!("Bearer {tok}")));
    }

    let mut req_obj = json!({
        "method": method,
        "url": url,
        "headers": headers,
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
    let resp_body = resp.get("body").and_then(Value::as_str).unwrap_or_default();

    match status {
        200..=299 => {
            if resp_body.trim().is_empty() {
                Ok(Value::Null)
            } else {
                serde_json::from_str(resp_body).map_err(|_| "network_error".to_string())
            }
        }
        401 | 403 => Err("unauthorized".to_string()),
        404 => Err("not_found".to_string()),
        400 => Err("invalid_argument".to_string()),
        _ => Err(format!("network_error: HTTP {status}")),
    }
}

/// Converts a plain JSON value into Firestore REST v1 typed `Value` representation.
fn json_to_fs_value(v: &Value) -> Value {
    match v {
        Value::Null => json!({ "nullValue": null }),
        Value::Bool(b) => json!({ "booleanValue": b }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                json!({ "integerValue": i.to_string() })
            } else {
                json!({ "doubleValue": n.as_f64().unwrap_or(0.0) })
            }
        }
        Value::String(s) => json!({ "stringValue": s }),
        Value::Array(items) => json!({
            "arrayValue": {
                "values": items.iter().map(json_to_fs_value).collect::<Vec<_>>()
            }
        }),
        Value::Object(map) => {
            let mut fields = Map::new();
            for (k, val) in map {
                if k == "_id" {
                    continue;
                }
                fields.insert(k.clone(), json_to_fs_value(val));
            }
            json!({ "mapValue": { "fields": fields } })
        }
    }
}

fn json_map_to_fs_fields(data: &Value) -> Result<Value, String> {
    let Some(map) = data.as_object() else {
        return Err("invalid_argument".to_string());
    };
    let mut fields = Map::new();
    for (k, v) in map {
        if k == "_id" {
            continue;
        }
        fields.insert(k.clone(), json_to_fs_value(v));
    }
    Ok(json!({ "fields": fields }))
}

/// Converts a Firestore REST v1 typed `Value` into a plain JSON value.
fn fs_value_to_json(v: &Value) -> Value {
    let Some(obj) = v.as_object() else {
        return Value::Null;
    };
    if let Some(s) = obj.get("stringValue").and_then(Value::as_str) {
        return Value::String(s.to_string());
    }
    if let Some(i_str) = obj.get("integerValue").and_then(Value::as_str) {
        if let Ok(i) = i_str.parse::<i64>() {
            return json!(i);
        }
    }
    if let Some(i_num) = obj.get("integerValue").and_then(Value::as_i64) {
        return json!(i_num);
    }
    if let Some(d) = obj.get("doubleValue") {
        return d.clone();
    }
    if let Some(b) = obj.get("booleanValue") {
        return b.clone();
    }
    if obj.contains_key("nullValue") {
        return Value::Null;
    }
    if let Some(ts) = obj.get("timestampValue").and_then(Value::as_str) {
        return Value::String(ts.to_string());
    }
    if let Some(arr) = obj.get("arrayValue").and_then(Value::as_object) {
        let vals = arr
            .get("values")
            .and_then(Value::as_array)
            .map(|items| items.iter().map(fs_value_to_json).collect::<Vec<_>>())
            .unwrap_or_default();
        return Value::Array(vals);
    }
    if let Some(m) = obj.get("mapValue").and_then(Value::as_object) {
        let mut out = Map::new();
        if let Some(fields) = m.get("fields").and_then(Value::as_object) {
            for (k, val) in fields {
                out.insert(k.clone(), fs_value_to_json(val));
            }
        }
        return Value::Object(out);
    }
    Value::Null
}

fn fs_doc_to_json(doc: &Value) -> Value {
    let mut out = Map::new();
    if let Some(name) = doc.get("name").and_then(Value::as_str) {
        if let Some(id) = name.rsplit('/').next() {
            out.insert("_id".to_string(), Value::String(id.to_string()));
        }
    }
    if let Some(fields) = doc.get("fields").and_then(Value::as_object) {
        for (k, val) in fields {
            out.insert(k.clone(), fs_value_to_json(val));
        }
    }
    Value::Object(out)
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
        "get_doc" => {
            let project = req_str(&args, 0)?;
            let coll = req_str(&args, 1)?;
            let doc_id = req_str(&args, 2)?;
            let token = opt_str(&args, 3);
            let url = format!("{}/{coll}/{doc_id}", firestore_documents_base(project));
            let doc = host_http_json("GET", &url, token, None)?;
            Ok(fs_doc_to_json(&doc))
        }
        "set_doc" => {
            let project = req_str(&args, 0)?;
            let coll = req_str(&args, 1)?;
            let doc_id = req_str(&args, 2)?;
            let data = args.get(3).ok_or_else(|| "invalid_argument".to_string())?;
            let token = opt_str(&args, 4);
            let body = json_map_to_fs_fields(data)?;
            let url = format!("{}/{coll}/{doc_id}", firestore_documents_base(project));
            let doc = host_http_json("PATCH", &url, token, Some(body))?;
            Ok(fs_doc_to_json(&doc))
        }
        "add_doc" => {
            let project = req_str(&args, 0)?;
            let coll = req_str(&args, 1)?;
            let data = args.get(2).ok_or_else(|| "invalid_argument".to_string())?;
            let token = opt_str(&args, 3);
            let body = json_map_to_fs_fields(data)?;
            let url = format!("{}/{coll}", firestore_documents_base(project));
            let doc = host_http_json("POST", &url, token, Some(body))?;
            Ok(fs_doc_to_json(&doc))
        }
        "update_doc" => {
            let project = req_str(&args, 0)?;
            let coll = req_str(&args, 1)?;
            let doc_id = req_str(&args, 2)?;
            let data = args.get(3).ok_or_else(|| "invalid_argument".to_string())?;
            let token = opt_str(&args, 4);
            let Some(map) = data.as_object() else {
                return Err("invalid_argument".to_string());
            };
            let mask: Vec<String> = map
                .keys()
                .filter(|k| k.as_str() != "_id")
                .map(|k| format!("updateMask.fieldPaths={k}"))
                .collect();
            let body = json_map_to_fs_fields(data)?;
            let query = if mask.is_empty() {
                String::new()
            } else {
                format!("?{}", mask.join("&"))
            };
            let url = format!("{}/{coll}/{doc_id}{query}", firestore_documents_base(project));
            let doc = host_http_json("PATCH", &url, token, Some(body))?;
            Ok(fs_doc_to_json(&doc))
        }
        "delete_doc" => {
            let project = req_str(&args, 0)?;
            let coll = req_str(&args, 1)?;
            let doc_id = req_str(&args, 2)?;
            let token = opt_str(&args, 3);
            let url = format!("{}/{coll}/{doc_id}", firestore_documents_base(project));
            let _ = host_http_json("DELETE", &url, token, None)?;
            Ok(Value::Null)
        }
        "list_docs" => {
            let project = req_str(&args, 0)?;
            let coll = req_str(&args, 1)?;
            let limit = args
                .get(2)
                .and_then(Value::as_i64)
                .filter(|&n| n > 0)
                .unwrap_or(50);
            let token = opt_str(&args, 3);
            let url = format!(
                "{}/{coll}?pageSize={limit}",
                firestore_documents_base(project)
            );
            let res = host_http_json("GET", &url, token, None)?;
            let docs = res
                .get("documents")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().map(fs_doc_to_json).collect::<Vec<_>>())
                .unwrap_or_default();
            Ok(Value::Array(docs))
        }
        "query_eq" => {
            let project = req_str(&args, 0)?;
            let coll = req_str(&args, 1)?;
            let field = req_str(&args, 2)?;
            let value = args.get(3).ok_or_else(|| "invalid_argument".to_string())?;
            let limit = args
                .get(4)
                .and_then(Value::as_i64)
                .filter(|&n| n > 0)
                .unwrap_or(50);
            let token = opt_str(&args, 5);
            let url = format!("{}:runQuery", firestore_documents_base(project));
            let payload = json!({
                "structuredQuery": {
                    "from": [{ "collectionId": coll }],
                    "where": {
                        "fieldFilter": {
                            "field": { "fieldPath": field },
                            "op": "EQUAL",
                            "value": json_to_fs_value(value)
                        }
                    },
                    "limit": limit
                }
            });
            let res = host_http_json("POST", &url, token, Some(payload))?;
            let docs = res
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|entry| entry.get("document").map(fs_doc_to_json))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            Ok(Value::Array(docs))
        }
        other => Err(format!("unknown function `{other}`")),
    }
}
