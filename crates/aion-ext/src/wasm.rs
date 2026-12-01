use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Method};
use serde_json::{json, Value};
use wasmi::{Caller, Config, Engine, Linker, Module, Store};

use crate::manifest::{ExtCapability, ExtManifest, ManifestError};
use crate::registry::{ExtPlugin, ExtRuntimeError, ExtValue};

const DEFAULT_FUEL_PER_CALL: u64 = 10_000_000;
static WASM_ENV_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone)]
struct HostState {
    caps: BTreeSet<ExtCapability>,
}

/// WebAssembly `#EXT` plugin loaded dynamically from a `.wasm` binary + ABI v1 `ExtManifest`.
///
/// ## AION WASM Plugin ABI v1
/// - Guest exports required:
///   - `memory`: linear WASM memory
///   - `aion_alloc(len: i32) -> i32`: allocates `len` bytes in guest memory
///   - `aion_invoke(req_ptr: i32, req_len: i32) -> i64`: receives UTF-8 JSON
///     `{"fn": "<name>", "args": [...]}` and returns packed `(ptr << 32) | len`
///     pointing to UTF-8 JSON `{"ok": <value>}` or `{"err": "<message>"}`.
/// - Optional capability-gated host imports (module `"aion_host"`):
///   - `env_get(key_ptr: i32, key_len: i32) -> i64` (`caps: ["env"]`)
///   - `env_set(key_ptr: i32, key_len: i32, val_ptr: i32, val_len: i32, overwrite: i32) -> i32` (`caps: ["env"]`)
///   - `fs_read(path_ptr: i32, path_len: i32) -> i64` (`caps: ["fs_read"]`)
///   - `fs_write(path_ptr: i32, path_len: i32, data_ptr: i32, data_len: i32) -> i32` (`caps: ["fs_write"]`)
///   - `clock_now_ms() -> i64` (`caps: ["clock"]`)
///   - `http_request(req_ptr: i32, req_len: i32) -> i64` (`caps: ["net"]`):
///     guest passes JSON `{"method":"GET","url":"https://...","headers":{},"body":"...","timeout_ms":15000}`
///     and receives JSON `{"status":200,"body":"...","headers":{}}` or `{"error":"..."}`.
pub struct WasmExtPlugin {
    manifest: ExtManifest,
    engine: Engine,
    module: Module,
    source_path: Option<PathBuf>,
}

impl WasmExtPlugin {
    /// Compiles and validates a WASM plugin from raw `.wasm` bytes and its ABI manifest.
    pub fn from_bytes(
        manifest: ExtManifest,
        wasm_bytes: &[u8],
        source_path: Option<PathBuf>,
    ) -> Result<Self, String> {
        manifest.validate().map_err(|e| e.to_string())?;

        let mut cfg = Config::default();
        cfg.consume_fuel(true);
        let engine = Engine::new(&cfg);
        let module = Module::new(&engine, wasm_bytes)
            .map_err(|e| format!("failed to compile wasm module `{}`: {e}", manifest.id))?;

        // Validate required ABI v1 exports at load time.
        let mut has_memory = false;
        let mut has_alloc = false;
        let mut has_invoke = false;
        for export in module.exports() {
            match export.name() {
                "memory" => has_memory = true,
                "aion_alloc" => has_alloc = true,
                "aion_invoke" => has_invoke = true,
                _ => {}
            }
        }
        if !has_memory || !has_alloc || !has_invoke {
            return Err(format!(
                "wasm module `{}` does not conform to AION WASM ABI v1 (missing exports: memory={}, aion_alloc={}, aion_invoke={})",
                manifest.id, has_memory, has_alloc, has_invoke
            ));
        }

        Ok(Self {
            manifest,
            engine,
            module,
            source_path,
        })
    }

    /// Loads a WASM plugin from a `manifest.json` + `plugin.wasm` file pair.
    pub fn from_files(manifest_path: &Path, wasm_path: &Path) -> Result<Self, String> {
        let manifest = ExtManifest::from_file(manifest_path)
            .map_err(|e: ManifestError| format!("{}: {e}", manifest_path.display()))?;
        let wasm_bytes = fs::read(wasm_path)
            .map_err(|e| format!("failed to read {}: {e}", wasm_path.display()))?;
        Self::from_bytes(manifest, &wasm_bytes, Some(wasm_path.to_path_buf()))
    }

    pub fn source_path(&self) -> Option<&Path> {
        self.source_path.as_deref()
    }
}

impl ExtPlugin for WasmExtPlugin {
    fn manifest(&self) -> &ExtManifest {
        &self.manifest
    }

    fn invoke(&self, fn_name: &str, args: Vec<ExtValue>) -> Result<ExtValue, ExtRuntimeError> {
        let err = |msg: String| ExtRuntimeError::InvocationFailed {
            module_id: self.manifest.id.clone(),
            fn_name: fn_name.to_string(),
            message: msg,
        };

        let caps: BTreeSet<ExtCapability> = self.manifest.caps.iter().copied().collect();
        let mut store = Store::new(&self.engine, HostState { caps });
        store
            .set_fuel(DEFAULT_FUEL_PER_CALL)
            .map_err(|e| err(format!("wasm fuel setup failed: {e}")))?;

        let mut linker = Linker::<HostState>::new(&self.engine);
        register_host_functions(&mut linker).map_err(|e| err(format!("linker error: {e}")))?;

        let instance = linker
            .instantiate(&mut store, &self.module)
            .map_err(|e| err(format!("wasm instantiation failed: {e}")))?
            .start(&mut store)
            .map_err(|e| err(format!("wasm start failed: {e}")))?;

        let memory = instance
            .get_memory(&store, "memory")
            .ok_or_else(|| err("missing exported `memory`".to_string()))?;
        let alloc_fn = instance
            .get_typed_func::<i32, i32>(&store, "aion_alloc")
            .map_err(|e| err(format!("invalid `aion_alloc` signature: {e}")))?;
        let invoke_fn = instance
            .get_typed_func::<(i32, i32), i64>(&store, "aion_invoke")
            .map_err(|e| err(format!("invalid `aion_invoke` signature: {e}")))?;

        // Serialize request JSON into guest linear memory.
        let req_payload = serde_json::to_vec(&json!({
            "fn": fn_name,
            "args": args.iter().map(ext_value_to_json).collect::<Vec<_>>(),
        }))
        .map_err(|e| err(format!("failed to serialize args: {e}")))?;

        let req_len = req_payload.len() as i32;
        let req_ptr = alloc_fn
            .call(&mut store, req_len)
            .map_err(|e| err(format!("guest aion_alloc failed: {e}")))?;
        memory
            .write(&mut store, req_ptr as usize, &req_payload)
            .map_err(|e| err(format!("failed to write request to guest memory: {e}")))?;

        let packed = invoke_fn
            .call(&mut store, (req_ptr, req_len))
            .map_err(|e| err(format!("wasm trap: {e}")))?;

        let (res_ptr, res_len) = unpack_ptr_len(packed);
        if res_len == 0 {
            return Ok(ExtValue::Void);
        }

        let mut res_bytes = vec![0u8; res_len];
        memory
            .read(&store, res_ptr, &mut res_bytes)
            .map_err(|e| err(format!("failed to read response from guest memory: {e}")))?;

        let resp_json: Value = serde_json::from_slice(&res_bytes)
            .map_err(|e| err(format!("invalid JSON returned by wasm plugin: {e}")))?;

        if let Some(err_msg) = resp_json.get("err") {
            let msg = err_msg
                .as_str()
                .map(ToString::to_string)
                .unwrap_or_else(|| err_msg.to_string());
            return Err(err(msg));
        }

        if let Some(ok_val) = resp_json.get("ok") {
            return Ok(json_to_ext_value(ok_val));
        }

        Err(err(
            "wasm plugin response JSON must contain either `ok` or `err`".to_string(),
        ))
    }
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

fn sanitize_host_path(raw: &str) -> Result<PathBuf, String> {
    let p = Path::new(raw);
    for comp in p.components() {
        if matches!(comp, Component::ParentDir) {
            return Err("path_traversal".to_string());
        }
    }
    Ok(p.to_path_buf())
}

fn read_guest_str(caller: &Caller<'_, HostState>, ptr: i32, len: i32) -> Result<String, wasmi::Error> {
    if ptr < 0 || len < 0 {
        return Err(wasmi::Error::new("invalid negative guest pointer/length"));
    }
    let mem = caller
        .get_export("memory")
        .and_then(|e| e.into_memory())
        .ok_or_else(|| wasmi::Error::new("guest missing exported `memory`"))?;
    let mut buf = vec![0u8; len as usize];
    mem.read(caller, ptr as usize, &mut buf)
        .map_err(|e| wasmi::Error::new(format!("guest memory read error: {e}")))?;
    String::from_utf8(buf).map_err(|e| wasmi::Error::new(format!("invalid UTF-8 from guest: {e}")))
}

fn write_guest_bytes(caller: &mut Caller<'_, HostState>, bytes: &[u8]) -> Result<i64, wasmi::Error> {
    if bytes.is_empty() {
        return Ok(0);
    }
    let alloc = caller
        .get_export("aion_alloc")
        .and_then(|e| e.into_func())
        .ok_or_else(|| wasmi::Error::new("guest missing exported `aion_alloc`"))?
        .typed::<i32, i32>(&*caller)
        .map_err(|e| wasmi::Error::new(format!("invalid `aion_alloc` signature: {e}")))?;
    let ptr = alloc
        .call(&mut *caller, bytes.len() as i32)
        .map_err(|e| wasmi::Error::new(format!("guest `aion_alloc` trap: {e}")))?;
    let mem = caller
        .get_export("memory")
        .and_then(|e| e.into_memory())
        .ok_or_else(|| wasmi::Error::new("guest missing exported `memory`"))?;
    mem.write(&mut *caller, ptr as usize, bytes)
        .map_err(|e| wasmi::Error::new(format!("guest memory write error: {e}")))?;
    Ok(pack_ptr_len(ptr, bytes.len() as i32))
}

fn require_cap(caller: &Caller<'_, HostState>, cap: ExtCapability) -> Result<(), wasmi::Error> {
    if caller.data().caps.contains(&cap) {
        Ok(())
    } else {
        Err(wasmi::Error::new(format!(
            "capability_denied: manifest does not declare `{cap:?}`"
        )))
    }
}

fn register_host_functions(linker: &mut Linker<HostState>) -> Result<(), wasmi::Error> {
    linker.func_wrap(
        "aion_host",
        "env_get",
        |mut caller: Caller<'_, HostState>, key_ptr: i32, key_len: i32| -> Result<i64, wasmi::Error> {
            require_cap(&caller, ExtCapability::Env)?;
            let key = read_guest_str(&caller, key_ptr, key_len)?;
            match env::var(&key) {
                Ok(val) => write_guest_bytes(&mut caller, val.as_bytes()),
                Err(_) => Ok(0),
            }
        },
    )?;

    linker.func_wrap(
        "aion_host",
        "env_set",
        |caller: Caller<'_, HostState>,
         key_ptr: i32,
         key_len: i32,
         val_ptr: i32,
         val_len: i32,
         overwrite: i32|
         -> Result<i32, wasmi::Error> {
            require_cap(&caller, ExtCapability::Env)?;
            let key = read_guest_str(&caller, key_ptr, key_len)?;
            let val = read_guest_str(&caller, val_ptr, val_len)?;
            let _guard = WASM_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            if overwrite != 0 || env::var_os(&key).is_none() {
                env::set_var(&key, &val);
                Ok(1)
            } else {
                Ok(0)
            }
        },
    )?;

    linker.func_wrap(
        "aion_host",
        "fs_read",
        |mut caller: Caller<'_, HostState>, path_ptr: i32, path_len: i32| -> Result<i64, wasmi::Error> {
            require_cap(&caller, ExtCapability::FsRead)?;
            let raw_path = read_guest_str(&caller, path_ptr, path_len)?;
            let path = sanitize_host_path(&raw_path).map_err(wasmi::Error::new)?;
            match fs::read(&path) {
                Ok(bytes) => write_guest_bytes(&mut caller, &bytes),
                Err(_) => Ok(-1),
            }
        },
    )?;

    linker.func_wrap(
        "aion_host",
        "fs_write",
        |caller: Caller<'_, HostState>,
         path_ptr: i32,
         path_len: i32,
         data_ptr: i32,
         data_len: i32|
         -> Result<i32, wasmi::Error> {
            require_cap(&caller, ExtCapability::FsWrite)?;
            let raw_path = read_guest_str(&caller, path_ptr, path_len)?;
            let path = sanitize_host_path(&raw_path).map_err(wasmi::Error::new)?;
            if data_ptr < 0 || data_len < 0 {
                return Ok(-1);
            }
            let mem = caller
                .get_export("memory")
                .and_then(|e| e.into_memory())
                .ok_or_else(|| wasmi::Error::new("guest missing exported `memory`"))?;
            let mut data = vec![0u8; data_len as usize];
            mem.read(&caller, data_ptr as usize, &mut data)
                .map_err(|e| wasmi::Error::new(format!("guest memory read error: {e}")))?;
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(parent);
                }
            }
            match fs::write(&path, &data) {
                Ok(()) => Ok(0),
                Err(_) => Ok(-1),
            }
        },
    )?;

    linker.func_wrap(
        "aion_host",
        "clock_now_ms",
        |caller: Caller<'_, HostState>| -> Result<i64, wasmi::Error> {
            require_cap(&caller, ExtCapability::Clock)?;
            let ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            Ok(ms)
        },
    )?;

    linker.func_wrap(
        "aion_host",
        "http_request",
        |mut caller: Caller<'_, HostState>, req_ptr: i32, req_len: i32| -> Result<i64, wasmi::Error> {
            require_cap(&caller, ExtCapability::Net)?;
            let req_str = read_guest_str(&caller, req_ptr, req_len)?;
            let resp_json = execute_host_http_request(&req_str);
            let resp_bytes = serde_json::to_vec(&resp_json)
                .map_err(|e| wasmi::Error::new(format!("serialize http response: {e}")))?;
            write_guest_bytes(&mut caller, &resp_bytes)
        },
    )?;

    Ok(())
}

fn execute_host_http_request(req_json_str: &str) -> Value {
    let parsed: Value = match serde_json::from_str(req_json_str) {
        Ok(v) => v,
        Err(e) => return json!({ "error": format!("invalid_request_json: {e}") }),
    };
    let method_str = parsed
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("GET");
    let method = match Method::from_bytes(method_str.trim().to_ascii_uppercase().as_bytes()) {
        Ok(m) => m,
        Err(_) => return json!({ "error": format!("invalid_method: {method_str}") }),
    };
    let Some(url) = parsed.get("url").and_then(Value::as_str) else {
        return json!({ "error": "missing_url" });
    };
    if reqwest::Url::parse(url).is_err() {
        return json!({ "error": format!("invalid_url: {url}") });
    }
    let mut header_map = HeaderMap::new();
    if let Some(hdrs) = parsed.get("headers").and_then(Value::as_object) {
        for (k, v) in hdrs {
            if let Some(vs) = v.as_str() {
                if let (Ok(name), Ok(val)) = (
                    HeaderName::from_bytes(k.as_bytes()),
                    HeaderValue::from_str(vs),
                ) {
                    header_map.insert(name, val);
                }
            }
        }
    }
    let body_opt = parsed.get("body").and_then(Value::as_str).map(ToString::to_string);
    let timeout_ms = parsed
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(15_000);
    let url_owned = url.to_string();

    let run = move || -> Value {
        let rt = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => return json!({ "error": format!("runtime_error: {e}") }),
        };
        rt.block_on(async move {
            let client = match Client::builder()
                .timeout(Duration::from_millis(timeout_ms))
                .build()
            {
                Ok(c) => c,
                Err(e) => return json!({ "error": format!("client_error: {e}") }),
            };
            let mut req = client.request(method, &url_owned).headers(header_map);
            if let Some(body) = body_opt {
                req = req.body(body);
            }
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let mut resp_headers = serde_json::Map::new();
                    for (k, v) in resp.headers() {
                        if let Ok(s) = v.to_str() {
                            resp_headers.insert(k.to_string(), json!(s));
                        }
                    }
                    let body = resp.text().await.unwrap_or_default();
                    json!({
                        "status": status,
                        "body": body,
                        "headers": resp_headers
                    })
                }
                Err(e) => json!({ "error": format!("network_error: {e}") }),
            }
        })
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::spawn(run)
            .join()
            .unwrap_or_else(|_| json!({ "error": "http_worker_panicked" }))
    } else {
        run()
    }
}

pub fn ext_value_to_json(v: &ExtValue) -> Value {
    match v {
        ExtValue::I32(n) => json!(n),
        ExtValue::F64(f) => json!(f),
        ExtValue::Str(s) => json!(s),
        ExtValue::Bool(b) => json!(b),
        ExtValue::Bytes(b) => json!({ "$bytes": b }),
        ExtValue::Ts(t) => json!(t),
        ExtValue::List(items) => Value::Array(items.iter().map(ext_value_to_json).collect()),
        ExtValue::Map(map) => {
            let mut obj = serde_json::Map::new();
            for (k, val) in map {
                obj.insert(k.clone(), ext_value_to_json(val));
            }
            Value::Object(obj)
        }
        ExtValue::Void => Value::Null,
    }
}

pub fn json_to_ext_value(v: &Value) -> ExtValue {
    match v {
        Value::Null => ExtValue::Void,
        Value::Bool(b) => ExtValue::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if i >= i32::MIN as i64 && i <= i32::MAX as i64 {
                    ExtValue::I32(i as i32)
                } else {
                    ExtValue::Ts(i)
                }
            } else {
                ExtValue::F64(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => ExtValue::Str(s.clone()),
        Value::Array(arr) => ExtValue::List(arr.iter().map(json_to_ext_value).collect()),
        Value::Object(obj) => {
            if obj.len() == 1 {
                if let Some(Value::Array(byte_vals)) = obj.get("$bytes") {
                    let bytes: Vec<u8> = byte_vals
                        .iter()
                        .filter_map(|x| x.as_u64().map(|n| n as u8))
                        .collect();
                    return ExtValue::Bytes(bytes);
                }
            }
            let mut map = BTreeMap::new();
            for (k, val) in obj {
                map.insert(k.clone(), json_to_ext_value(val));
            }
            ExtValue::Map(map)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest(caps: &str) -> ExtManifest {
        ExtManifest::from_json_str(&format!(
            r#"{{
                "abi": 1,
                "id": "acme/wasm-demo",
                "ver": "1.0.0",
                "caps": [{caps}],
                "types": {{}},
                "errs": ["bad_input"],
                "fns": {{
                    "greet": {{
                        "args": [{{ "n": "name", "t": "str" }}],
                        "ret": "str",
                        "async": false,
                        "errs": []
                    }},
                    "now": {{
                        "args": [],
                        "ret": "ts",
                        "async": false,
                        "errs": []
                    }}
                }}
            }}"#
        ))
        .unwrap()
    }

    #[test]
    fn executes_wasm_plugin_and_enforces_host_capabilities() {
        // Minimal WAT plugin implementing AION WASM ABI v1:
        // - memory (1 page)
        // - bump allocator `aion_alloc` starting at offset 1024
        // - `aion_invoke`: calls `aion_host.clock_now_ms()` and returns static JSON `{"ok":"hello-from-wasm"}`
        let wat_src = r#"
        (module
          (import "aion_host" "clock_now_ms" (func $clock_now_ms (result i64)))
          (memory (export "memory") 1)
          (global $heap (mut i32) (i32.const 1024))
          (data (i32.const 64) "{\"ok\":\"hello-from-wasm\"}")

          (func (export "aion_alloc") (param $len i32) (result i32)
            (local $ptr i32)
            (local.set $ptr (global.get $heap))
            (global.set $heap (i32.add (global.get $heap) (local.get $len)))
            (local.get $ptr)
          )

          (func (export "aion_invoke") (param $req_ptr i32) (param $req_len i32) (result i64)
            (drop (call $clock_now_ms))
            ;; return packed (ptr=64 << 32) | len=24
            (i64.or
              (i64.shl (i64.const 64) (i64.const 32))
              (i64.const 24)
            )
          )
        )
        "#;

        let wasm_bytes = wat::parse_str(wat_src).unwrap();

        // 1. With `clock` capability declared -> succeeds!
        let plugin_ok = WasmExtPlugin::from_bytes(sample_manifest("\"clock\""), &wasm_bytes, None).unwrap();
        let res = plugin_ok
            .invoke("greet", vec![ExtValue::Str("AION".into())])
            .unwrap();
        assert_eq!(res, ExtValue::Str("hello-from-wasm".into()));

        // 2. Without `clock` capability declared -> denied by sandbox!
        let plugin_denied = WasmExtPlugin::from_bytes(sample_manifest(""), &wasm_bytes, None).unwrap();
        let err = plugin_denied
            .invoke("greet", vec![ExtValue::Str("AION".into())])
            .unwrap_err();
        assert!(
            err.to_string().contains("capability_denied"),
            "expected capability_denied, got: {err}"
        );
    }

    #[test]
    fn rejects_wasm_missing_required_abi_exports() {
        let bad_wasm = wat::parse_str("(module (memory (export \"memory\") 1))").unwrap();
        let err = WasmExtPlugin::from_bytes(sample_manifest(""), &bad_wasm, None)
            .err()
            .expect("should fail");
        assert!(err.contains("AION WASM ABI v1"));
    }

    #[test]
    fn host_http_request_enforces_net_cap_and_returns_response() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let resp = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 4\r\nConnection: close\r\n\r\npong";
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let req_json = format!(r#"{{"method":"GET","url":"http://{addr}/ping"}}"#);
        let req_len = req_json.len();
        let escaped = req_json.replace('\\', "\\\\").replace('"', "\\\"");

        // Plugin calls `aion_host.http_request`, receives `{"status":200,"body":"pong",...}`
        // and wraps it into `{"ok":"http-ok"}` if non-zero ptr returned.
        let wat_src = format!(
            r#"
        (module
          (import "aion_host" "http_request" (func $http_request (param i32 i32) (result i64)))
          (memory (export "memory") 1)
          (global $heap (mut i32) (i32.const 2048))
          (data (i32.const 64) "{escaped}")
          (data (i32.const 512) "{{\"ok\":\"http-ok\"}}")

          (func (export "aion_alloc") (param $len i32) (result i32)
            (local $ptr i32)
            (local.set $ptr (global.get $heap))
            (global.set $heap (i32.add (global.get $heap) (local.get $len)))
            (local.get $ptr)
          )

          (func (export "aion_invoke") (param $req_ptr i32) (param $req_len i32) (result i64)
            (drop (call $http_request (i32.const 64) (i32.const {req_len})))
            (i64.or
              (i64.shl (i64.const 512) (i64.const 32))
              (i64.const 16)
            )
          )
        )
        "#
        );

        let wasm_bytes = wat::parse_str(&wat_src).unwrap();

        // 1. Without `net` cap -> denied
        let denied = WasmExtPlugin::from_bytes(sample_manifest(""), &wasm_bytes, None).unwrap();
        let err = denied.invoke("greet", vec![ExtValue::Str("x".into())]).unwrap_err();
        assert!(err.to_string().contains("capability_denied"));

        // 2. With `net` cap -> executes HTTP GET against local server
        let allowed =
            WasmExtPlugin::from_bytes(sample_manifest("\"net\""), &wasm_bytes, None).unwrap();
        let ok = allowed.invoke("greet", vec![ExtValue::Str("x".into())]).unwrap();
        assert_eq!(ok, ExtValue::Str("http-ok".into()));

        let _ = server.join();
    }
}
