use std::slice;

use serde_json::{json, Map, Value};

const ENV_MONGO_URL: &str = "__AION_MONGO_DATA_API_URL";
const DEFAULT_TIMEOUT_MS: u64 = 15_000;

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
        .unwrap_or_else(|_| b"{\"err\":\"invalid_query\"}".to_vec());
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

fn resolve_timeout_ms(opts: Option<&Value>) -> u64 {
    if let Some(t) = opts
        .and_then(|o| o.get("timeout_ms"))
        .and_then(Value::as_u64)
        .filter(|&v| v > 0)
    {
        return t;
    }
    host_env_get("MONGO_TIMEOUT_MS")
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_TIMEOUT_MS)
}

fn is_valid_oid_hex(s: &str) -> bool {
    s.len() == 24 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Validates queries/updates/pipelines to prevent operator injection:
/// - Forbids server-side JavaScript operators (`$where`, `$function`, `$accumulator`).
/// - Forbids string-valued `$expr` (which could hide injected expressions).
/// - Validates `{"$oid": "..."}` ExtJSON literals are valid 24-char hex strings.
/// - Preserves real BSON ExtJSON v2 values (`$oid`, `$date`, `$numberLong`, `$numberInt`,
///   `$numberDouble`, `$numberDecimal`, arrays, nested objects, primitives).
fn sanitize_query_value(val: &Value) -> Result<(), String> {
    match val {
        Value::Object(map) => {
            for (k, v) in map {
                match k.as_str() {
                    "$where" | "$function" | "$accumulator" => {
                        return Err(format!("invalid_query: forbidden operator `{k}`"));
                    }
                    "$expr" => {
                        if v.is_string() {
                            return Err(
                                "invalid_query: `$expr` must be a structured object, not a string"
                                    .to_string(),
                            );
                        }
                        sanitize_query_value(v)?;
                    }
                    "$oid" => {
                        let s = v
                            .as_str()
                            .ok_or_else(|| "invalid_query: `$oid` must be a 24-char hex string".to_string())?;
                        if !is_valid_oid_hex(s) {
                            return Err(format!("invalid_query: invalid ObjectId `{s}`"));
                        }
                    }
                    _ => {
                        sanitize_query_value(v)?;
                    }
                }
            }
            Ok(())
        }
        Value::Array(items) => {
            for item in items {
                sanitize_query_value(item)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn attach_tx_id(body: &mut Map<String, Value>, tx_id: Option<&str>) {
    if let Some(id) = tx_id.map(str::trim).filter(|s| !s.is_empty()) {
        body.insert("txId".to_string(), json!(id));
    }
}

fn optional_str_arg(args: &[Value], idx: usize) -> Option<&str> {
    args.get(idx)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn classify_http_error(status: u64, body_str: &str) -> String {
    let lower = body_str.to_ascii_lowercase();
    if status == 404 {
        return "not_found".to_string();
    }
    if lower.contains("writeconflict")
        || lower.contains("tx_conflict")
        || lower.contains("transienttransactionerror")
        || lower.contains("code\":112")
        || lower.contains("code\": 112")
    {
        return "tx_conflict".to_string();
    }
    if let Ok(v) = serde_json::from_str::<Value>(body_str) {
        if let Some(err_code) = v.get("errorCode").or_else(|| v.get("code")).and_then(Value::as_str) {
            match err_code {
                "DuplicateKey" | "duplicate_key" | "E11000" => return "duplicate_key".to_string(),
                "WriteConflict" | "tx_conflict" | "TransientTransactionError" => {
                    return "tx_conflict".to_string()
                }
                "NotFound" | "not_found" => return "not_found".to_string(),
                "Timeout" | "timeout" => return "timeout".to_string(),
                _ => {}
            }
        }
        if let Some(code_num) = v.get("code").and_then(Value::as_i64) {
            match code_num {
                11000 => return "duplicate_key".to_string(),
                112 | 251 => return "tx_conflict".to_string(),
                50 => return "timeout".to_string(),
                _ => {}
            }
        }
    }
    if status == 409
        || lower.contains("e11000")
        || lower.contains("duplicate_key")
        || lower.contains("duplicatekey")
        || lower.contains("duplicate key")
    {
        return "duplicate_key".to_string();
    }
    if status == 408 || status == 504 || lower.contains("timed out") || lower.contains("timeout") {
        return "timeout".to_string();
    }
    format!("invalid_query: HTTP {status}: {body_str}")
}

fn data_api_call(
    action: &str,
    collection: Option<&str>,
    mut body_fields: Map<String, Value>,
    timeout_ms: u64,
) -> Result<Value, String> {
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
    if let Some(coll) = collection {
        body_fields.insert("collection".to_string(), json!(coll));
    }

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
        "timeout_ms": timeout_ms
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
        let lower = err.to_ascii_lowercase();
        if lower.contains("timed out") || lower.contains("timeout") {
            return Err("timeout".to_string());
        }
        return Err(format!("connection_failed: {err}"));
    }

    let status = resp.get("status").and_then(Value::as_u64).unwrap_or(0);
    let body_str = resp.get("body").and_then(Value::as_str).unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(classify_http_error(status, body_str));
    }

    if body_str.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(body_str).map_err(|_| "invalid_query".to_string())
}

fn format_inserted_id(val: Option<&Value>) -> String {
    match val {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(map)) => {
            if let Some(Value::String(oid)) = map.get("$oid") {
                oid.clone()
            } else {
                Value::Object(map.clone()).to_string()
            }
        }
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

fn normalize_index_keys(keys_val: &Value) -> Result<Value, String> {
    let arr = keys_val
        .as_array()
        .ok_or_else(|| "invalid_query: `keys` must be a list".to_string())?;
    let mut normalized = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(obj) = item.as_object() {
            let field = obj
                .get("field")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "invalid_query: index key object requires `field`".to_string())?;
            let dir = obj
                .get("dir")
                .and_then(Value::as_i64)
                .filter(|&d| d == 1 || d == -1)
                .ok_or_else(|| "invalid_query: index key `dir` must be 1 or -1".to_string())?;
            normalized.push(json!({ "field": field, "dir": dir }));
        } else if let Some(pair) = item.as_array() {
            if pair.len() != 2 {
                return Err("invalid_query: index key pair must have [field, dir]".to_string());
            }
            let field = pair[0]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "invalid_query: index key field must be string".to_string())?;
            let dir = pair[1]
                .as_i64()
                .filter(|&d| d == 1 || d == -1)
                .ok_or_else(|| "invalid_query: index key dir must be 1 or -1".to_string())?;
            normalized.push(json!({ "field": field, "dir": dir }));
        } else {
            return Err("invalid_query: index key must be {field, dir} or [field, dir]".to_string());
        }
    }
    Ok(Value::Array(normalized))
}

fn handle_request(req_bytes: &[u8]) -> Result<Value, String> {
    let req: Value =
        serde_json::from_slice(req_bytes).map_err(|_| "invalid_query".to_string())?;
    let fn_name = req
        .get("fn")
        .and_then(Value::as_str)
        .ok_or_else(|| "invalid_query: missing `fn`".to_string())?;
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
            sanitize_query_value(&filter)?;
            let tx_id = optional_str_arg(&args, 2);
            let mut body = Map::new();
            body.insert("filter".to_string(), filter);
            attach_tx_id(&mut body, tx_id);
            let res = data_api_call("findOne", Some(coll), body, resolve_timeout_ms(None))?;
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
            sanitize_query_value(&filter)?;
            let tx_id = optional_str_arg(&args, 2);
            let mut body = Map::new();
            body.insert("filter".to_string(), filter);
            attach_tx_id(&mut body, tx_id);
            let res = data_api_call("find", Some(coll), body, resolve_timeout_ms(None))?;
            Ok(res
                .get("documents")
                .cloned()
                .unwrap_or_else(|| Value::Array(vec![])))
        }
        "find_many_opts" => {
            let coll = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_query".to_string())?;
            let filter = args.get(1).cloned().unwrap_or_else(|| json!({}));
            let opts = args.get(2).cloned().unwrap_or_else(|| json!({}));
            let tx_id = optional_str_arg(&args, 3);
            sanitize_query_value(&filter)?;
            sanitize_query_value(&opts)?;

            let mut body = Map::new();
            body.insert("filter".to_string(), filter);
            if let Some(sort) = opts.get("sort").filter(|v| !v.is_null()) {
                body.insert("sort".to_string(), sort.clone());
            }
            if let Some(limit) = opts.get("limit").and_then(Value::as_i64) {
                if limit < 0 {
                    return Err("invalid_query: `limit` must be >= 0".to_string());
                }
                body.insert("limit".to_string(), json!(limit));
            }
            if let Some(skip) = opts.get("skip").and_then(Value::as_i64) {
                if skip < 0 {
                    return Err("invalid_query: `skip` must be >= 0".to_string());
                }
                body.insert("skip".to_string(), json!(skip));
            }
            if let Some(proj) = opts.get("projection").filter(|v| !v.is_null()) {
                body.insert("projection".to_string(), proj.clone());
            }
            attach_tx_id(&mut body, tx_id);

            let res = data_api_call("find", Some(coll), body, resolve_timeout_ms(Some(&opts)))?;
            Ok(res
                .get("documents")
                .cloned()
                .unwrap_or_else(|| Value::Array(vec![])))
        }
        "count" => {
            let coll = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_query".to_string())?;
            let filter = args.get(1).cloned().unwrap_or_else(|| json!({}));
            sanitize_query_value(&filter)?;
            let tx_id = optional_str_arg(&args, 2);
            let mut body = Map::new();
            body.insert("filter".to_string(), filter);
            attach_tx_id(&mut body, tx_id);
            let res = data_api_call("count", Some(coll), body, resolve_timeout_ms(None))?;
            let count = res.get("count").and_then(Value::as_i64).unwrap_or(0);
            Ok(json!(count))
        }
        "ins" => {
            let coll = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_query".to_string())?;
            let doc = args.get(1).cloned().unwrap_or_else(|| json!({}));
            sanitize_query_value(&doc)?;
            let tx_id = optional_str_arg(&args, 2);
            let mut body = Map::new();
            body.insert("document".to_string(), doc);
            attach_tx_id(&mut body, tx_id);
            let res = data_api_call("insertOne", Some(coll), body, resolve_timeout_ms(None))?;
            let id = format_inserted_id(res.get("insertedId"));
            Ok(json!({ "id": id }))
        }
        "upd" => {
            let coll = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_query".to_string())?;
            let filter = args.get(1).cloned().unwrap_or_else(|| json!({}));
            let update = args.get(2).cloned().unwrap_or_else(|| json!({}));
            sanitize_query_value(&filter)?;
            sanitize_query_value(&update)?;
            let tx_id = optional_str_arg(&args, 3);
            let mut body = Map::new();
            body.insert("filter".to_string(), filter);
            body.insert("update".to_string(), update);
            attach_tx_id(&mut body, tx_id);
            let res = data_api_call("updateOne", Some(coll), body, resolve_timeout_ms(None))?;
            let matched = res
                .get("matchedCount")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            let modified = res
                .get("modifiedCount")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            let upserted_id = format_inserted_id(res.get("upsertedId"));
            if matched == 0 && upserted_id.is_empty() {
                return Err("not_found".to_string());
            }
            let mut out = json!({ "matched": matched, "modified": modified });
            if !upserted_id.is_empty() {
                out["upserted_id"] = json!(upserted_id);
            }
            Ok(out)
        }
        "del" => {
            let coll = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_query".to_string())?;
            let filter = args.get(1).cloned().unwrap_or_else(|| json!({}));
            sanitize_query_value(&filter)?;
            let tx_id = optional_str_arg(&args, 2);
            let mut body = Map::new();
            body.insert("filter".to_string(), filter);
            attach_tx_id(&mut body, tx_id);
            let res = data_api_call("deleteMany", Some(coll), body, resolve_timeout_ms(None))?;
            let deleted = res
                .get("deletedCount")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            Ok(json!(deleted))
        }
        "find_one_and_update" => {
            let coll = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_query".to_string())?;
            let filter = args.get(1).cloned().unwrap_or_else(|| json!({}));
            let update = args.get(2).cloned().unwrap_or_else(|| json!({}));
            let opts = args.get(3).cloned().unwrap_or_else(|| json!({}));
            let tx_id = optional_str_arg(&args, 4);
            sanitize_query_value(&filter)?;
            sanitize_query_value(&update)?;
            sanitize_query_value(&opts)?;

            let mut body = Map::new();
            body.insert("filter".to_string(), filter);
            body.insert("update".to_string(), update);
            if let Some(upsert) = opts.get("upsert").and_then(Value::as_bool) {
                body.insert("upsert".to_string(), json!(upsert));
            }
            if let Some(ret_doc) = opts.get("return_document").and_then(Value::as_str) {
                match ret_doc {
                    "before" | "after" => {
                        body.insert("returnDocument".to_string(), json!(ret_doc));
                    }
                    other => {
                        return Err(format!(
                            "invalid_query: return_document must be \"before\" or \"after\", got `{other}`"
                        ));
                    }
                }
            }
            if let Some(proj) = opts.get("projection").filter(|v| !v.is_null()) {
                body.insert("projection".to_string(), proj.clone());
            }
            if let Some(sort) = opts.get("sort").filter(|v| !v.is_null()) {
                body.insert("sort".to_string(), sort.clone());
            }
            attach_tx_id(&mut body, tx_id);

            let res = data_api_call(
                "findOneAndUpdate",
                Some(coll),
                body,
                resolve_timeout_ms(Some(&opts)),
            )?;
            match res.get("document") {
                Some(doc) if !doc.is_null() => Ok(doc.clone()),
                _ => Err("not_found".to_string()),
            }
        }
        "bulk_write" => {
            let coll = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_query".to_string())?;
            let ops = args
                .get(1)
                .cloned()
                .unwrap_or_else(|| Value::Array(vec![]));
            if !ops.is_array() {
                return Err("invalid_query: `ops` must be a list".to_string());
            }
            sanitize_query_value(&ops)?;
            let ordered = args.get(2).and_then(Value::as_bool).unwrap_or(true);
            let tx_id = optional_str_arg(&args, 3);

            // Validate supported bulk operation types.
            for op in ops.as_array().unwrap() {
                let obj = op
                    .as_object()
                    .ok_or_else(|| "invalid_query: bulk op must be an object".to_string())?;
                if let Some(op_type) = obj.get("op").and_then(Value::as_str) {
                    if !matches!(op_type, "insert_one" | "update_one" | "delete_one") {
                        return Err(format!("invalid_query: unsupported bulk op `{op_type}`"));
                    }
                } else if !(obj.contains_key("insert_one")
                    || obj.contains_key("update_one")
                    || obj.contains_key("delete_one"))
                {
                    return Err(
                        "invalid_query: bulk op must specify insert_one, update_one, or delete_one"
                            .to_string(),
                    );
                }
            }

            let mut body = Map::new();
            body.insert("ops".to_string(), ops);
            body.insert("ordered".to_string(), json!(ordered));
            attach_tx_id(&mut body, tx_id);
            let res = data_api_call("bulkWrite", Some(coll), body, resolve_timeout_ms(None))?;
            Ok(json!({
                "inserted": res.get("insertedCount").or_else(|| res.get("inserted")).and_then(Value::as_i64).unwrap_or(0) as i32,
                "matched": res.get("matchedCount").or_else(|| res.get("matched")).and_then(Value::as_i64).unwrap_or(0) as i32,
                "modified": res.get("modifiedCount").or_else(|| res.get("modified")).and_then(Value::as_i64).unwrap_or(0) as i32,
                "deleted": res.get("deletedCount").or_else(|| res.get("deleted")).and_then(Value::as_i64).unwrap_or(0) as i32,
                "upserted": res.get("upsertedCount").or_else(|| res.get("upserted")).and_then(Value::as_i64).unwrap_or(0) as i32,
            }))
        }
        "aggregate" => {
            let coll = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_query".to_string())?;
            let pipeline = args
                .get(1)
                .cloned()
                .unwrap_or_else(|| Value::Array(vec![]));
            if !pipeline.is_array() {
                return Err("invalid_query: `pipeline` must be a list".to_string());
            }
            sanitize_query_value(&pipeline)?;
            let tx_id = optional_str_arg(&args, 2);
            let mut body = Map::new();
            body.insert("pipeline".to_string(), pipeline);
            attach_tx_id(&mut body, tx_id);
            let res = data_api_call("aggregate", Some(coll), body, resolve_timeout_ms(None))?;
            Ok(res
                .get("documents")
                .cloned()
                .unwrap_or_else(|| Value::Array(vec![])))
        }
        "ensure_index" => {
            let coll = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "invalid_query".to_string())?;
            let raw_keys = args
                .get(1)
                .ok_or_else(|| "invalid_query: missing `keys`".to_string())?;
            let keys = normalize_index_keys(raw_keys)?;
            let opts = args.get(2).cloned().unwrap_or_else(|| json!({}));
            sanitize_query_value(&opts)?;

            let mut body = Map::new();
            body.insert("keys".to_string(), keys);
            if let Some(name) = opts.get("name").and_then(Value::as_str) {
                body.insert("name".to_string(), json!(name));
            }
            if let Some(unique) = opts.get("unique").and_then(Value::as_bool) {
                body.insert("unique".to_string(), json!(unique));
            }
            if let Some(pfe) = opts
                .get("partial_filter_expression")
                .filter(|v| !v.is_null())
            {
                body.insert("partialFilterExpression".to_string(), pfe.clone());
            }
            let res = data_api_call(
                "ensureIndex",
                Some(coll),
                body,
                resolve_timeout_ms(Some(&opts)),
            )?;
            let name = res
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            Ok(json!(name))
        }
        "tx_begin" => {
            let opts = args.first();
            if let Some(o) = opts {
                sanitize_query_value(o)?;
            }
            let mut body = Map::new();
            if let Some(o) = opts.and_then(Value::as_object) {
                for (k, v) in o {
                    if k != "timeout_ms" {
                        body.insert(k.clone(), v.clone());
                    }
                }
            }
            let res = data_api_call("txBegin", None, body, resolve_timeout_ms(opts))?;
            let tx_id = res
                .get("txId")
                .or_else(|| res.get("tx_id"))
                .and_then(Value::as_str)
                .ok_or_else(|| "tx_conflict: missing txId from backend".to_string())?;
            Ok(json!(tx_id))
        }
        "tx_commit" => {
            let tx_id = args
                .first()
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| "invalid_query: missing tx_id".to_string())?;
            let mut body = Map::new();
            body.insert("txId".to_string(), json!(tx_id));
            let _ = data_api_call("txCommit", None, body, resolve_timeout_ms(None))?;
            Ok(Value::Null)
        }
        "tx_rollback" => {
            let tx_id = args
                .first()
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| "invalid_query: missing tx_id".to_string())?;
            let mut body = Map::new();
            body.insert("txId".to_string(), json!(tx_id));
            let _ = data_api_call("txRollback", None, body, resolve_timeout_ms(None))?;
            Ok(Value::Null)
        }
        other => Err(format!("invalid_query: unknown function `{other}`")),
    }
}
