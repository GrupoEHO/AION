use std::slice;

use serde_json::{json, Map, Value};

const ENV_SQLITE_URL: &str = "__AION_SQLITE_URL";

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
    host_env_get(ENV_SQLITE_URL)
        .or_else(|| host_env_get("TURSO_DATABASE_URL"))
        .or_else(|| host_env_get("LIBSQL_URL"))
        .filter(|s| !s.trim().is_empty())
        .map(|s| normalize_libsql_url(&s))
        .ok_or_else(|| "not_connected".to_string())
}

fn normalize_libsql_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("libsql://") {
        format!("https://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("wss://") {
        format!("https://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("ws://") {
        format!("http://{rest}")
    } else {
        trimmed.to_string()
    }
}

fn to_hrana_arg(v: &Value) -> Value {
    match v {
        Value::Null => json!({ "type": "null" }),
        Value::Bool(b) => json!({ "type": "integer", "value": if *b { "1" } else { "0" } }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                json!({ "type": "integer", "value": i.to_string() })
            } else {
                json!({ "type": "float", "value": n.as_f64().unwrap_or(0.0) })
            }
        }
        Value::String(s) => json!({ "type": "text", "value": s }),
        other => json!({ "type": "text", "value": other.to_string() }),
    }
}

fn from_hrana_cell(cell: &Value) -> Value {
    let ty = cell.get("type").and_then(Value::as_str).unwrap_or("null");
    let val = cell.get("value");
    match ty {
        "null" => Value::Null,
        "integer" => {
            if let Some(s) = val.and_then(Value::as_str) {
                if let Ok(i) = s.parse::<i64>() {
                    return json!(i);
                }
            }
            val.cloned().unwrap_or(Value::Null)
        }
        "float" => val.cloned().unwrap_or(Value::Null),
        "text" => val.cloned().unwrap_or(Value::String(String::new())),
        _ => val.cloned().unwrap_or(Value::Null),
    }
}

fn hrana_execute(sql: &str, params: &[Value]) -> Result<Value, String> {
    let base_url = resolve_base_url()?;
    let endpoint = format!("{base_url}/v2/pipeline");

    let mut headers = Map::new();
    headers.insert("Content-Type".to_string(), json!("application/json"));
    if let Some(token) = host_env_get("TURSO_AUTH_TOKEN")
        .or_else(|| host_env_get("LIBSQL_AUTH_TOKEN"))
        .filter(|s| !s.trim().is_empty())
    {
        headers.insert("Authorization".to_string(), json!(format!("Bearer {token}")));
    }

    let hrana_args: Vec<Value> = params.iter().map(to_hrana_arg).collect();
    let payload = json!({
        "requests": [
            {
                "type": "execute",
                "stmt": {
                    "sql": sql,
                    "args": hrana_args
                }
            },
            { "type": "close" }
        ]
    });

    let req_bytes = serde_json::to_vec(&json!({
        "method": "POST",
        "url": endpoint,
        "headers": headers,
        "body": payload.to_string(),
        "timeout_ms": 15000
    }))
    .map_err(|e| format!("sql_error: {e}"))?;

    let packed = unsafe { http_request(req_bytes.as_ptr() as i32, req_bytes.len() as i32) };
    if packed == 0 {
        return Err("sql_error: empty host response".to_string());
    }
    let (ptr, len) = unpack_ptr_len(packed);
    let resp_bytes = unsafe { slice::from_raw_parts(ptr as *const u8, len) };
    let resp: Value =
        serde_json::from_slice(resp_bytes).map_err(|e| format!("sql_error: invalid response: {e}"))?;
    if let Some(err) = resp.get("error") {
        return Err(format!("sql_error: {err}"));
    }
    let status = resp.get("status").and_then(Value::as_u64).unwrap_or(0);
    let body_str = resp.get("body").and_then(Value::as_str).unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(format!("sql_error: HTTP {status}: {body_str}"));
    }

    let body: Value =
        serde_json::from_str(body_str).map_err(|e| format!("sql_error: bad hrana json: {e}"))?;
    let first = body
        .get("results")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .ok_or_else(|| "sql_error: missing results[0]".to_string())?;

    if first.get("type").and_then(Value::as_str) == Some("error") {
        let msg = first
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("unknown hrana error");
        return Err(format!("sql_error: {msg}"));
    }

    first
        .get("response")
        .and_then(|r| r.get("result"))
        .cloned()
        .ok_or_else(|| "sql_error: missing response.result".to_string())
}

fn rows_from_hrana(result: &Value) -> Vec<Value> {
    let cols: Vec<String> = result
        .get("cols")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .enumerate()
                .map(|(idx, c)| {
                    c.get("name")
                        .and_then(Value::as_str)
                        .map(ToString::to_string)
                        .unwrap_or_else(|| format!("col_{idx}"))
                })
                .collect()
        })
        .unwrap_or_default();

    let rows = result
        .get("rows")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    rows.into_iter()
        .map(|row| {
            let mut obj = Map::new();
            if let Some(cells) = row.as_array() {
                for (idx, cell) in cells.iter().enumerate() {
                    let key = cols
                        .get(idx)
                        .cloned()
                        .unwrap_or_else(|| format!("col_{idx}"));
                    obj.insert(key, from_hrana_cell(cell));
                }
            }
            Value::Object(obj)
        })
        .collect()
}

fn handle_request(req_bytes: &[u8]) -> Result<Value, String> {
    let req: Value = serde_json::from_slice(req_bytes).map_err(|e| format!("sql_error: {e}"))?;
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
        "open" => {
            let raw = args
                .first()
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "open_failed: empty database URL".to_string())?;
            let url = normalize_libsql_url(raw);
            if !url.starts_with("http://") && !url.starts_with("https://") {
                return Err(format!(
                    "open_failed: WASM sqlite requires an HTTP/libSQL URL (e.g. http://127.0.0.1:8080 or libsql://...), got `{raw}`"
                ));
            }
            host_env_set(ENV_SQLITE_URL, &url);
            Ok(Value::Null)
        }
        "exec" => {
            let sql = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "sql_error: missing sql".to_string())?;
            let params = args
                .get(1)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let res = hrana_execute(sql, &params)?;
            let affected = res
                .get("affected_row_count")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            Ok(json!(affected))
        }
        "query" => {
            let sql = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "sql_error: missing sql".to_string())?;
            let params = args
                .get(1)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let res = hrana_execute(sql, &params)?;
            Ok(Value::Array(rows_from_hrana(&res)))
        }
        "query_one" => {
            let sql = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "sql_error: missing sql".to_string())?;
            let params = args
                .get(1)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let res = hrana_execute(sql, &params)?;
            let rows = rows_from_hrana(&res);
            rows.into_iter()
                .next()
                .ok_or_else(|| "not_found".to_string())
        }
        "tx_begin" => {
            hrana_execute("BEGIN TRANSACTION", &[])?;
            Ok(Value::Null)
        }
        "tx_commit" => {
            hrana_execute("COMMIT", &[])?;
            Ok(Value::Null)
        }
        "tx_rollback" => {
            hrana_execute("ROLLBACK", &[])?;
            Ok(Value::Null)
        }
        other => Err(format!("unknown function `{other}`")),
    }
}
