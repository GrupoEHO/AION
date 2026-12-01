use std::collections::BTreeMap;
use std::slice;

use serde_json::{json, Value};

const DEFAULT_ENV_PATH: &str = ".env";

#[link(wasm_import_module = "aion_host")]
extern "C" {
    fn env_get(key_ptr: i32, key_len: i32) -> i64;
    fn env_set(key_ptr: i32, key_len: i32, val_ptr: i32, val_len: i32, overwrite: i32) -> i32;
    fn fs_read(path_ptr: i32, path_len: i32) -> i64;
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

    let out_bytes = serde_json::to_vec(&response_json).unwrap_or_else(|_| b"{\"err\":\"serialize_error\"}".to_vec());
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

fn host_env_set(key: &str, val: &str, overwrite: bool) {
    unsafe {
        env_set(
            key.as_ptr() as i32,
            key.len() as i32,
            val.as_ptr() as i32,
            val.len() as i32,
            if overwrite { 1 } else { 0 },
        );
    }
}

fn host_fs_read(path: &str) -> Result<String, String> {
    if path.split(&['/', '\\'][..]).any(|seg| seg == "..") {
        return Err("path_traversal".to_string());
    }
    let packed = unsafe { fs_read(path.as_ptr() as i32, path.len() as i32) };
    if packed == -1 {
        return Err(format!("not_found: {path}"));
    }
    if packed == 0 {
        return Ok(String::new());
    }
    let (ptr, len) = unpack_ptr_len(packed);
    let bytes = unsafe { slice::from_raw_parts(ptr as *const u8, len) };
    String::from_utf8(bytes.to_vec()).map_err(|e| format!("io_error: {e}"))
}

fn handle_request(req_bytes: &[u8]) -> Result<Value, String> {
    let req: Value = serde_json::from_slice(req_bytes).map_err(|e| format!("bad_request: {e}"))?;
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
        "load" => {
            let path = opt_arg_str(&args, 0)?.unwrap_or_else(|| DEFAULT_ENV_PATH.to_string());
            let content = host_fs_read(&path)?;
            let vars = parse_dotenv(&content)?;
            for (k, v) in &vars {
                host_env_set(k, v, false);
            }
            Ok(map_to_json(vars))
        }
        "load_optional" => {
            let path = opt_arg_str(&args, 0)?.unwrap_or_else(|| DEFAULT_ENV_PATH.to_string());
            if path.split(&['/', '\\'][..]).any(|seg| seg == "..") {
                return Err("path_traversal".to_string());
            }
            let content = match host_fs_read(&path) {
                Ok(c) => c,
                Err(e) if e.starts_with("not_found") => return Ok(json!({})),
                Err(e) => return Err(e),
            };
            let vars = parse_dotenv(&content)?;
            for (k, v) in &vars {
                host_env_set(k, v, false);
            }
            Ok(map_to_json(vars))
        }
        "overload" => {
            let path = opt_arg_str(&args, 0)?.unwrap_or_else(|| DEFAULT_ENV_PATH.to_string());
            let content = host_fs_read(&path)?;
            let vars = parse_dotenv(&content)?;
            for (k, v) in &vars {
                host_env_set(k, v, true);
            }
            Ok(map_to_json(vars))
        }
        "read" => {
            let path = opt_arg_str(&args, 0)?.unwrap_or_else(|| DEFAULT_ENV_PATH.to_string());
            let content = host_fs_read(&path)?;
            let vars = parse_dotenv(&content)?;
            Ok(map_to_json(vars))
        }
        "parse" => {
            let content = req_arg_str(&args, 0)?;
            let vars = parse_dotenv(&content)?;
            Ok(map_to_json(vars))
        }
        "get" => {
            let key = req_arg_str(&args, 0)?;
            let default_val = opt_arg_str(&args, 1)?;
            match host_env_get(&key) {
                Some(v) => Ok(Value::String(v)),
                None => match default_val {
                    Some(d) => Ok(Value::String(d)),
                    None => Err(format!("missing_var: {key}")),
                },
            }
        }
        other => Err(format!("unknown function `{other}`")),
    }
}

fn req_arg_str(args: &[Value], idx: usize) -> Result<String, String> {
    match args.get(idx) {
        Some(Value::String(s)) => Ok(s.clone()),
        _ => Err(format!("missing string argument at index {idx}")),
    }
}

fn opt_arg_str(args: &[Value], idx: usize) -> Result<Option<String>, String> {
    match args.get(idx) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        _ => Err(format!("expected string argument at index {idx}")),
    }
}

fn map_to_json(vars: BTreeMap<String, String>) -> Value {
    let mut obj = serde_json::Map::new();
    for (k, v) in vars {
        obj.insert(k, Value::String(v));
    }
    Value::Object(obj)
}

fn parse_dotenv(raw: &str) -> Result<BTreeMap<String, String>, String> {
    let input = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let bytes = normalized.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut out = BTreeMap::new();

    while i < len {
        while i < len && (bytes[i] == b' ' || bytes[i] == b'\t') {
            i += 1;
        }
        if i >= len {
            break;
        }
        if bytes[i] == b'\n' {
            i += 1;
            line += 1;
            continue;
        }
        if bytes[i] == b'#' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        if normalized[i..].starts_with("export")
            && i + 6 < len
            && (bytes[i + 6] == b' ' || bytes[i + 6] == b'\t')
        {
            i += 6;
            while i < len && (bytes[i] == b' ' || bytes[i] == b'\t') {
                i += 1;
            }
        }

        let key_start = i;
        while i < len && bytes[i] != b'=' && bytes[i] != b'\n' {
            i += 1;
        }
        if i >= len || bytes[i] != b'=' {
            return Err(format!("parse_error: line {line}: missing `=` in assignment"));
        }
        let key = normalized[key_start..i].trim();
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
        {
            return Err(format!(
                "parse_error: line {line}: invalid variable name `{key}`"
            ));
        }

        i += 1;
        while i < len && (bytes[i] == b' ' || bytes[i] == b'\t') {
            i += 1;
        }

        let value = if i < len && bytes[i] == b'\'' {
            i += 1;
            let start = i;
            let start_line = line;
            let mut closed = false;
            while i < len {
                if bytes[i] == b'\'' {
                    closed = true;
                    break;
                }
                if bytes[i] == b'\n' {
                    line += 1;
                }
                i += 1;
            }
            if !closed {
                return Err(format!(
                    "parse_error: line {start_line}: unterminated single-quoted value for `{key}`"
                ));
            }
            let val = normalized[start..i].to_string();
            i += 1;
            skip_trailing_after_quote(&normalized, &mut i, line)?;
            val
        } else if i < len && bytes[i] == b'"' {
            i += 1;
            let start_line = line;
            let mut buf = String::new();
            let mut closed = false;
            while i < len {
                let ch = normalized[i..].chars().next().unwrap();
                if ch == '"' {
                    closed = true;
                    i += 1;
                    break;
                }
                if ch == '\\' && i + 1 < len {
                    let next = normalized[i + 1..].chars().next().unwrap();
                    match next {
                        'n' => {
                            buf.push('\n');
                            i += 2;
                        }
                        'r' => {
                            buf.push('\r');
                            i += 2;
                        }
                        't' => {
                            buf.push('\t');
                            i += 2;
                        }
                        '"' => {
                            buf.push('"');
                            i += 2;
                        }
                        '\\' => {
                            buf.push('\\');
                            i += 2;
                        }
                        '$' => {
                            buf.push('\u{0000}');
                            i += 2;
                        }
                        _ => {
                            buf.push('\\');
                            buf.push(next);
                            i += 1 + next.len_utf8();
                        }
                    }
                    continue;
                }
                if ch == '\n' {
                    line += 1;
                }
                buf.push(ch);
                i += ch.len_utf8();
            }
            if !closed {
                return Err(format!(
                    "parse_error: line {start_line}: unterminated double-quoted value for `{key}`"
                ));
            }
            skip_trailing_after_quote(&normalized, &mut i, line)?;
            expand_vars(&buf, &out).replace('\u{0000}', "$")
        } else {
            let start = i;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            let raw_val = &normalized[start..i];
            let stripped = strip_inline_comment(raw_val).trim();
            expand_vars(stripped, &out)
        };

        out.insert(key.to_string(), value);

        if i < len && bytes[i] == b'\n' {
            i += 1;
            line += 1;
        }
    }

    Ok(out)
}

fn skip_trailing_after_quote(src: &str, i: &mut usize, line: usize) -> Result<(), String> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    while *i < len && (bytes[*i] == b' ' || bytes[*i] == b'\t') {
        *i += 1;
    }
    if *i < len && bytes[*i] == b'#' {
        while *i < len && bytes[*i] != b'\n' {
            *i += 1;
        }
    }
    if *i < len && bytes[*i] != b'\n' {
        return Err(format!(
            "parse_error: line {line}: unexpected trailing characters after closing quote"
        ));
    }
    Ok(())
}

fn strip_inline_comment(val: &str) -> &str {
    let mut prev_ws = false;
    for (idx, ch) in val.char_indices() {
        if ch == '#' && prev_ws {
            return &val[..idx];
        }
        prev_ws = ch == ' ' || ch == '\t';
    }
    val
}

fn expand_vars(input: &str, parsed: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '$' {
            if i + 1 < chars.len() && chars[i + 1] == '{' {
                if let Some(rel_end) = chars[i + 2..].iter().position(|&c| c == '}') {
                    let var_name: String = chars[i + 2..i + 2 + rel_end].iter().collect();
                    if !var_name.is_empty()
                        && var_name
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '_')
                    {
                        let resolved = parsed
                            .get(&var_name)
                            .cloned()
                            .or_else(|| host_env_get(&var_name))
                            .unwrap_or_default();
                        out.push_str(&resolved);
                        i = i + 2 + rel_end + 1;
                        continue;
                    }
                }
            } else if i + 1 < chars.len()
                && (chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_')
            {
                let start = i + 1;
                let mut end = start;
                while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_')
                {
                    end += 1;
                }
                let var_name: String = chars[start..end].iter().collect();
                let resolved = parsed
                    .get(&var_name)
                    .cloned()
                    .or_else(|| host_env_get(&var_name))
                    .unwrap_or_default();
                out.push_str(&resolved);
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}
