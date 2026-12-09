use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::time::Duration;

use aion_ext::{ExtManifest, ExtPlugin, ExtRuntimeError, ExtValue};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Method};

const MANIFEST_JSON: &str = include_str!("../../../manifests/aion-http-1.0.0.json");

/// `ExtPlugin` implementation for `aion/http@1.0.0` backed by `reqwest` (rustls).
pub struct HttpPlugin {
    manifest: ExtManifest,
    rt: OnceLock<tokio::runtime::Runtime>,
    client: Client,
    allow_private_net: bool,
}

fn is_private_or_reserved_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0b1100_0000) == 64) // CGNAT 100.64.0.0/10
        }
        std::net::IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || (v6.segments()[0] & 0xfe00) == 0xfc00 // ULA fc00::/7
                || (v6.segments()[0] & 0xffc0) == 0xfe80 // link-local fe80::/10
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| is_private_or_reserved_ip(std::net::IpAddr::V4(v4)))
        }
    }
}

fn validate_url_ssrf(parsed: &reqwest::Url, allow_private: bool) -> Result<(), String> {
    match parsed.scheme() {
        "http" | "https" => {}
        _ => return Err("invalid_url".to_string()),
    }
    if allow_private
        || std::env::var("AION_HTTP_ALLOW_PRIVATE_NET")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    {
        return Ok(());
    }
    let Some(host) = parsed.host_str() else {
        return Err("invalid_url".to_string());
    };
    let lower = host.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") || lower == "metadata.google.internal" {
        return Err("ssrf_blocked".to_string());
    }
    let clean_host = lower.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = clean_host.parse::<std::net::IpAddr>() {
        if is_private_or_reserved_ip(ip) {
            return Err("ssrf_blocked".to_string());
        }
    } else {
        let port = parsed.port_or_known_default().unwrap_or(80);
        if let Ok(addrs) = std::net::ToSocketAddrs::to_socket_addrs(&(clean_host, port)) {
            for addr in addrs {
                if is_private_or_reserved_ip(addr.ip()) {
                    return Err("ssrf_blocked".to_string());
                }
            }
        }
    }
    Ok(())
}

impl HttpPlugin {
    pub fn new() -> Self {
        Self::with_private_net(false)
    }

    pub fn new_allowing_private_net() -> Self {
        Self::with_private_net(true)
    }

    fn with_private_net(allow_private_net: bool) -> Self {
        let manifest =
            ExtManifest::from_json_str(MANIFEST_JSON).expect("embedded http manifest is valid");
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() >= 10 {
                    return attempt.error("too_many_redirects");
                }
                match validate_url_ssrf(attempt.url(), allow_private_net) {
                    Ok(()) => attempt.follow(),
                    Err(code) => attempt.error(code),
                }
            }))
            .build()
            .expect("create reqwest client");
        Self {
            manifest,
            rt: OnceLock::new(),
            client,
            allow_private_net,
        }
    }

    fn runtime(&self) -> &tokio::runtime::Runtime {
        self.rt.get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("create http tokio runtime")
        })
    }

    fn run_async<F, T>(&self, fut: F) -> T
    where
        F: std::future::Future<Output = T> + Send,
        T: Send,
    {
        let rt = self.runtime();
        if tokio::runtime::Handle::try_current().is_ok() {
            std::thread::scope(|s| {
                s.spawn(|| rt.block_on(fut))
                    .join()
                    .expect("http async worker panicked")
            })
        } else {
            rt.block_on(fut)
        }
    }

    fn execute(
        &self,
        method_str: &str,
        url: &str,
        headers_val: Option<&ExtValue>,
        query_val: Option<&ExtValue>,
        body_val: Option<&ExtValue>,
        timeout_ms: i32,
    ) -> Result<ExtValue, String> {
        let method = Method::from_bytes(method_str.trim().to_ascii_uppercase().as_bytes())
            .map_err(|_| "invalid_method".to_string())?;
        let parsed_url = reqwest::Url::parse(url).map_err(|_| "invalid_url".to_string())?;
        validate_url_ssrf(&parsed_url, self.allow_private_net)?;

        let mut header_map = HeaderMap::new();
        if let Some(ExtValue::Map(map)) = headers_val {
            for (k, v) in map {
                if let (Ok(name), Ok(val)) = (
                    HeaderName::from_bytes(k.as_bytes()),
                    HeaderValue::from_str(&ext_to_string(v)),
                ) {
                    header_map.insert(name, val);
                }
            }
        }

        let mut query_pairs: Vec<(String, String)> = Vec::new();
        if let Some(ExtValue::Map(map)) = query_val {
            for (k, v) in map {
                query_pairs.push((k.clone(), ext_to_string(v)));
            }
        }

        let body_clone = body_val.cloned();
        let timeout = Duration::from_millis(if timeout_ms > 0 {
            timeout_ms as u64
        } else {
            30_000
        });
        let client = self.client.clone();

        self.run_async(async move {
            let mut req = client
                .request(method, parsed_url)
                .headers(header_map)
                .timeout(timeout);
            if !query_pairs.is_empty() {
                req = req.query(&query_pairs);
            }
            if let Some(body) = body_clone {
                match body {
                    ExtValue::Void => {}
                    ExtValue::Str(s) => {
                        req = req.body(s);
                    }
                    ExtValue::Bytes(b) => {
                        req = req.body(b);
                    }
                    other => {
                        req = req.json(&ext_to_json(&other));
                    }
                }
            }

            let resp = req.send().await.map_err(|e| {
                if e.is_timeout() {
                    "timeout".to_string()
                } else {
                    format!("network_error: {e}")
                }
            })?;

            let status = resp.status().as_u16() as i32;
            let ok = resp.status().is_success();
            let mut resp_headers = BTreeMap::new();
            for (k, v) in resp.headers() {
                if let Ok(s) = v.to_str() {
                    resp_headers.insert(k.as_str().to_ascii_lowercase(), ExtValue::Str(s.to_string()));
                }
            }

            let body_text = resp.text().await.map_err(|e| {
                if e.is_timeout() {
                    "timeout".to_string()
                } else {
                    format!("network_error: {e}")
                }
            })?;

            let json_val = serde_json::from_str::<serde_json::Value>(&body_text)
                .map(|v| json_to_ext(&v))
                .unwrap_or(ExtValue::Void);

            let mut out = BTreeMap::new();
            out.insert("status".to_string(), ExtValue::I32(status));
            out.insert("ok".to_string(), ExtValue::Bool(ok));
            out.insert("body".to_string(), ExtValue::Str(body_text));
            out.insert("json".to_string(), json_val);
            out.insert("headers".to_string(), ExtValue::Map(resp_headers));
            Ok(ExtValue::Map(out))
        })
    }
}

impl Default for HttpPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl ExtPlugin for HttpPlugin {
    fn manifest(&self) -> &ExtManifest {
        &self.manifest
    }

    fn invoke(&self, fn_name: &str, args: Vec<ExtValue>) -> Result<ExtValue, ExtRuntimeError> {
        let err = |msg: String| ExtRuntimeError::InvocationFailed {
            module_id: self.manifest.id.clone(),
            fn_name: fn_name.to_string(),
            message: msg,
        };

        match fn_name {
            "get" => {
                let url = arg_str(&args, 0).map_err(err)?;
                let timeout = arg_i32(&args, 2).unwrap_or(30_000);
                self.execute("GET", &url, args.get(1), None, None, timeout)
                    .map_err(err)
            }
            "delete" => {
                let url = arg_str(&args, 0).map_err(err)?;
                let timeout = arg_i32(&args, 2).unwrap_or(30_000);
                self.execute("DELETE", &url, args.get(1), None, None, timeout)
                    .map_err(err)
            }
            "post" => {
                let url = arg_str(&args, 0).map_err(err)?;
                let timeout = arg_i32(&args, 3).unwrap_or(30_000);
                self.execute("POST", &url, args.get(1), None, args.get(2), timeout)
                    .map_err(err)
            }
            "put" => {
                let url = arg_str(&args, 0).map_err(err)?;
                let timeout = arg_i32(&args, 3).unwrap_or(30_000);
                self.execute("PUT", &url, args.get(1), None, args.get(2), timeout)
                    .map_err(err)
            }
            "patch" => {
                let url = arg_str(&args, 0).map_err(err)?;
                let timeout = arg_i32(&args, 3).unwrap_or(30_000);
                self.execute("PATCH", &url, args.get(1), None, args.get(2), timeout)
                    .map_err(err)
            }
            "request" => {
                let method = arg_str(&args, 0).map_err(err)?;
                let url = arg_str(&args, 1).map_err(err)?;
                let timeout = arg_i32(&args, 5).unwrap_or(30_000);
                self.execute(
                    &method,
                    &url,
                    args.get(2),
                    args.get(3),
                    args.get(4),
                    timeout,
                )
                .map_err(err)
            }
            other => Err(err(format!("unknown function `{other}`"))),
        }
    }
}

fn arg_str(args: &[ExtValue], idx: usize) -> Result<String, String> {
    match args.get(idx) {
        Some(ExtValue::Str(s)) => Ok(s.clone()),
        _ => Err(format!("missing string argument at index {idx}")),
    }
}

fn arg_i32(args: &[ExtValue], idx: usize) -> Option<i32> {
    match args.get(idx) {
        Some(ExtValue::I32(n)) => Some(*n),
        Some(ExtValue::F64(f)) => Some(*f as i32),
        _ => None,
    }
}

fn ext_to_string(v: &ExtValue) -> String {
    match v {
        ExtValue::Str(s) => s.clone(),
        ExtValue::I32(n) => n.to_string(),
        ExtValue::F64(f) => f.to_string(),
        ExtValue::Bool(b) => b.to_string(),
        ExtValue::Ts(t) => t.to_string(),
        ExtValue::Void => String::new(),
        other => serde_json::to_string(&ext_to_json(other)).unwrap_or_default(),
    }
}

fn ext_to_json(v: &ExtValue) -> serde_json::Value {
    match v {
        ExtValue::I32(n) => serde_json::json!(n),
        ExtValue::F64(f) => serde_json::json!(f),
        ExtValue::Str(s) => serde_json::json!(s),
        ExtValue::Bool(b) => serde_json::json!(b),
        ExtValue::Bytes(b) => serde_json::json!(b),
        ExtValue::Ts(t) => serde_json::json!(t),
        ExtValue::List(items) => serde_json::Value::Array(items.iter().map(ext_to_json).collect()),
        ExtValue::Map(map) => {
            let mut obj = serde_json::Map::new();
            for (k, val) in map {
                obj.insert(k.clone(), ext_to_json(val));
            }
            serde_json::Value::Object(obj)
        }
        ExtValue::Void => serde_json::Value::Null,
    }
}

fn json_to_ext(v: &serde_json::Value) -> ExtValue {
    match v {
        serde_json::Value::Null => ExtValue::Void,
        serde_json::Value::Bool(b) => ExtValue::Bool(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if let Ok(i32v) = i32::try_from(i) {
                    return ExtValue::I32(i32v);
                }
            }
            ExtValue::F64(n.as_f64().unwrap_or(0.0))
        }
        serde_json::Value::String(s) => ExtValue::Str(s.clone()),
        serde_json::Value::Array(arr) => ExtValue::List(arr.iter().map(json_to_ext).collect()),
        serde_json::Value::Object(map) => {
            let mut out = BTreeMap::new();
            for (k, val) in map {
                out.insert(k.clone(), json_to_ext(val));
            }
            ExtValue::Map(out)
        }
    }
}

impl Drop for HttpPlugin {
    fn drop(&mut self) {
        if let Some(rt) = self.rt.take() {
            if tokio::runtime::Handle::try_current().is_ok() {
                std::thread::spawn(move || drop(rt));
            } else {
                drop(rt);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn http_get_and_post_against_local_loopback_server() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (addr, handle) = rt.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let handle = tokio::spawn(async move {
                for _ in 0..2 {
                    let (mut sock, _) = listener.accept().await.unwrap();
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap();
                    let req_str = String::from_utf8_lossy(&buf[..n]);
                    let body = if req_str.starts_with("POST") {
                        r#"{"created":true,"id":42}"#
                    } else {
                        r#"{"sku":"ABC-1","price":199.5}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    sock.write_all(resp.as_bytes()).await.unwrap();
                }
            });
            (addr, handle)
        });

        let plugin = HttpPlugin::new_allowing_private_net();
        let url = format!("http://{addr}/products");
        let res = plugin
            .invoke(
                "get",
                vec![
                    ExtValue::Str(url.clone()),
                    ExtValue::Map(BTreeMap::new()),
                    ExtValue::I32(5000),
                ],
            )
            .unwrap();
        let ExtValue::Map(map) = res else {
            panic!("expected map response");
        };
        assert_eq!(map.get("status"), Some(&ExtValue::I32(200)));
        assert_eq!(map.get("ok"), Some(&ExtValue::Bool(true)));
        let Some(ExtValue::Map(json)) = map.get("json") else {
            panic!("expected parsed json map");
        };
        assert_eq!(json.get("sku"), Some(&ExtValue::Str("ABC-1".into())));

        let mut post_body = BTreeMap::new();
        post_body.insert("sku".to_string(), ExtValue::Str("NEW-1".into()));
        let post_res = plugin
            .invoke(
                "post",
                vec![
                    ExtValue::Str(url),
                    ExtValue::Map(BTreeMap::new()),
                    ExtValue::Map(post_body),
                    ExtValue::I32(5000),
                ],
            )
            .unwrap();
        let ExtValue::Map(pmap) = post_res else {
            panic!("expected post map");
        };
        assert_eq!(pmap.get("status"), Some(&ExtValue::I32(200)));

        rt.block_on(async {
            let _ = handle.await;
        });
    }

    #[test]
    fn dropping_http_plugin_inside_tokio_runtime_does_not_panic() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let unused = HttpPlugin::new();
            drop(unused);

            let used = HttpPlugin::new();
            let _ = used.run_async(async { 1 + 1 });
            drop(used);
        });
    }

    #[test]
    fn blocks_ssrf_to_loopback_private_and_cloud_metadata_by_default() {
        let plugin = HttpPlugin::new();
        for bad_url in [
            "http://127.0.0.1:8080/admin",
            "http://169.254.169.254/latest/meta-data/",
            "http://localhost:9000/internal",
            "http://10.0.0.1/secret",
            "http://[::ffff:127.0.0.1]/admin",
            "http://[::ffff:169.254.169.254]/latest/meta-data/",
            "file:///etc/passwd",
        ] {
            let res = plugin.invoke(
                "get",
                vec![
                    ExtValue::Str(bad_url.into()),
                    ExtValue::Map(BTreeMap::new()),
                    ExtValue::I32(1000),
                ],
            );
            assert!(res.is_err(), "expected SSRF block for {bad_url}");
        }
    }
}
