use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use aion_ast::NodeId;
use aion_ext::{ExtManifest, ExtPlugin, ExtRegistry, ExtRuntimeError, ExtValue};
use aion_parser::parse_program;
use aion_runtime_net::{
    build_router, dynamic_msg_to_ext_value, ProtoSchema, RuntimeConfig, JSON_MIME, PROTOBUF_MIME,
};
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use prost::Message as _;
use prost_reflect::{DynamicMessage, Value as ReflectValue};
use tower::ServiceExt;

const BACKEND_EXAMPLE: &str = r#"
#CFG:ENV{MONGO_URI, FB_PROJ_ID}
#EXT:db = "aion/mongo@1.2"
#EXT:auth = "aion/firebase-auth@2.0"

#SRV0:HTTP[port:8080, proto:on]

#MW0:PIPE(ctx) {
  let tok = ctx.hdr("Authorization")
  let usr = auth.verify(tok, CFG.FB_PROJ_ID) ? ERR(401, "invalid_token")
  ctx.set("uid", usr.uid) -> NEXT
}

#M0:User{id:str, uid:str, pts:i32}

#API0:#SRV0.POST["/v1/pts", #MW0] IN{delta:i32} OUT{#M0} {
  db.connect(CFG.MONGO_URI)
  db.upd("users", {uid:ctx.get("uid")}, {$inc:{pts:in.delta}}) -> RET
}
"#;

struct MockAuthPlugin {
    manifest: ExtManifest,
}

impl ExtPlugin for MockAuthPlugin {
    fn manifest(&self) -> &ExtManifest {
        &self.manifest
    }

    fn invoke(&self, fn_name: &str, args: Vec<ExtValue>) -> Result<ExtValue, ExtRuntimeError> {
        match fn_name {
            "verify" => {
                let token = match args.first() {
                    Some(ExtValue::Str(s)) => s.as_str(),
                    _ => "",
                };
                if token == "Bearer valid-jwt" {
                    let mut user = BTreeMap::new();
                    user.insert("uid".to_string(), ExtValue::Str("user-123".to_string()));
                    user.insert(
                        "email".to_string(),
                        ExtValue::Str("dev@aion.lang".to_string()),
                    );
                    user.insert("verified".to_string(), ExtValue::Bool(true));
                    Ok(ExtValue::Map(user))
                } else {
                    Err(ExtRuntimeError::InvocationFailed {
                        module_id: self.manifest.id.clone(),
                        fn_name: fn_name.to_string(),
                        message: "invalid_token".to_string(),
                    })
                }
            }
            other => Err(ExtRuntimeError::InvocationFailed {
                module_id: self.manifest.id.clone(),
                fn_name: other.to_string(),
                message: "unknown function".to_string(),
            }),
        }
    }
}

struct MockMongoPlugin {
    manifest: ExtManifest,
    pts_store: Mutex<BTreeMap<String, i32>>,
}

impl ExtPlugin for MockMongoPlugin {
    fn manifest(&self) -> &ExtManifest {
        &self.manifest
    }

    fn invoke(&self, fn_name: &str, args: Vec<ExtValue>) -> Result<ExtValue, ExtRuntimeError> {
        match fn_name {
            "connect" => Ok(ExtValue::Void),
            "upd" => {
                // args: [collection, filter {uid}, update {$inc: {pts}}]
                let uid = match args.get(1) {
                    Some(ExtValue::Map(filter)) => match filter.get("uid") {
                        Some(ExtValue::Str(u)) => u.clone(),
                        _ => "unknown".to_string(),
                    },
                    _ => "unknown".to_string(),
                };
                let delta = match args.get(2) {
                    Some(ExtValue::Map(upd)) => match upd.get("$inc") {
                        Some(ExtValue::Map(inc)) => match inc.get("pts") {
                            Some(ExtValue::I32(d)) => *d,
                            _ => 0,
                        },
                        _ => 0,
                    },
                    _ => 0,
                };

                let mut store = self.pts_store.lock().unwrap();
                let entry = store.entry(uid.clone()).or_insert(0);
                *entry += delta;
                let total_pts = *entry;

                let mut user = BTreeMap::new();
                user.insert("id".to_string(), ExtValue::Str(format!("doc_{uid}")));
                user.insert("uid".to_string(), ExtValue::Str(uid));
                user.insert("pts".to_string(), ExtValue::I32(total_pts));
                Ok(ExtValue::Map(user))
            }
            other => Err(ExtRuntimeError::InvocationFailed {
                module_id: self.manifest.id.clone(),
                fn_name: other.to_string(),
                message: "not mocked".to_string(),
            }),
        }
    }
}

fn setup_test_router() -> (axum::Router, ProtoSchema) {
    let manifests_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../manifests");
    let mongo_manifest =
        ExtManifest::from_file(&manifests_dir.join("aion-mongo-1.2.0.json")).unwrap();
    let auth_manifest =
        ExtManifest::from_file(&manifests_dir.join("aion-firebase-auth-2.0.0.json")).unwrap();

    let mut reg = ExtRegistry::new();
    reg.register_plugin(Arc::new(MockAuthPlugin {
        manifest: auth_manifest,
    }))
    .unwrap();
    reg.register_plugin(Arc::new(MockMongoPlugin {
        manifest: mongo_manifest,
        pts_store: Mutex::new(BTreeMap::new()),
    }))
    .unwrap();

    let program = parse_program(BACKEND_EXAMPLE).expect("example program should parse");
    let schema = ProtoSchema::from_program(&program).unwrap();
    let config = RuntimeConfig::new()
        .with_env("MONGO_URI", "mongodb://localhost:27017/aion")
        .with_env("FB_PROJ_ID", "aion-demo-proj");

    let router = build_router(program, Arc::new(reg), config).unwrap();
    (router, schema)
}

#[tokio::test]
async fn middleware_rejects_missing_authorization_with_401() {
    let (router, _) = setup_test_router();

    let req = Request::builder()
        .method("POST")
        .uri("/v1/pts")
        .header(header::CONTENT_TYPE, JSON_MIME)
        .body(Body::from(r#"{"delta": 10}"#))
        .unwrap();

    let resp = router.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["status"], 401);
    assert_eq!(json["error"], "invalid_token");
}

#[tokio::test]
async fn api_succeeds_with_json_and_binary_protobuf() {
    let (router, schema) = setup_test_router();

    // 1. JSON request/response
    let json_req = Request::builder()
        .method("POST")
        .uri("/v1/pts")
        .header(header::AUTHORIZATION, "Bearer valid-jwt")
        .header(header::CONTENT_TYPE, JSON_MIME)
        .header(header::ACCEPT, JSON_MIME)
        .body(Body::from(r#"{"delta": 10}"#))
        .unwrap();

    let json_resp = router.clone().oneshot(json_req).await.unwrap();
    assert_eq!(json_resp.status(), StatusCode::OK);
    assert_eq!(
        json_resp.headers().get(header::CONTENT_TYPE).unwrap(),
        JSON_MIME
    );
    let json_bytes = json_resp.into_body().collect().await.unwrap().to_bytes();
    let json_val: serde_json::Value = serde_json::from_slice(&json_bytes).unwrap();
    assert_eq!(json_val["id"], "doc_user-123");
    assert_eq!(json_val["uid"], "user-123");
    assert_eq!(json_val["pts"], 10);

    // 2. Binary Protobuf request/response (increments pts by 15 -> 25)
    let in_desc_name = schema.api_in_msg.get(&NodeId::new("#API0")).unwrap();
    let in_desc = schema.message_descriptor(in_desc_name).unwrap();
    let mut in_msg = DynamicMessage::new(in_desc);
    in_msg.set_field_by_name("delta", ReflectValue::I32(15));
    let proto_req_bytes = in_msg.encode_to_vec();

    let proto_req = Request::builder()
        .method("POST")
        .uri("/v1/pts")
        .header(header::AUTHORIZATION, "Bearer valid-jwt")
        .header(header::CONTENT_TYPE, PROTOBUF_MIME)
        .header(header::ACCEPT, PROTOBUF_MIME)
        .body(Body::from(proto_req_bytes))
        .unwrap();

    let proto_resp = router.clone().oneshot(proto_req).await.unwrap();
    assert_eq!(proto_resp.status(), StatusCode::OK);
    assert_eq!(
        proto_resp.headers().get(header::CONTENT_TYPE).unwrap(),
        PROTOBUF_MIME
    );
    let proto_resp_bytes = proto_resp.into_body().collect().await.unwrap().to_bytes();

    let out_desc_name = schema.api_out_msg.get(&NodeId::new("#API0")).unwrap();
    let out_desc = schema.message_descriptor(out_desc_name).unwrap();
    let decoded_msg = DynamicMessage::decode(out_desc, proto_resp_bytes).unwrap();
    let ExtValue::Map(decoded_map) = dynamic_msg_to_ext_value(&decoded_msg) else {
        panic!("expected decoded map");
    };
    assert_eq!(
        decoded_map.get("id"),
        Some(&ExtValue::Str("doc_user-123".to_string()))
    );
    assert_eq!(
        decoded_map.get("uid"),
        Some(&ExtValue::Str("user-123".to_string()))
    );
    assert_eq!(decoded_map.get("pts"), Some(&ExtValue::I32(25)));

    // 3. Schema inspection endpoint `GET /__aion/schema.proto`
    let schema_req = Request::builder()
        .method("GET")
        .uri("/__aion/schema.proto")
        .body(Body::empty())
        .unwrap();
    let schema_resp = router.oneshot(schema_req).await.unwrap();
    assert_eq!(schema_resp.status(), StatusCode::OK);
    let schema_text = String::from_utf8(
        schema_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(schema_text.contains("message User {"));
    assert!(schema_text.contains("message Api0In {"));
}

#[tokio::test]
async fn supports_route_params_and_query_strings() {
    let src = r#"
#SRV0:HTTP[port:8080, proto:on]
#M0:FeedbackItem{id:str, status:str}
#API0:#SRV0.GET["/v1/feedback/:id"] OUT{#M0} {
  {id: ctx.param("id"), status: ctx.query("status")} -> RET
}
"#;
    let prog = parse_program(src).unwrap();
    let router = build_router(prog, Arc::new(ExtRegistry::new()), RuntimeConfig::new()).unwrap();

    let req = Request::builder()
        .method("GET")
        .uri("/v1/feedback/fb-42?status=open")
        .header(header::ACCEPT, JSON_MIME)
        .body(Body::empty())
        .unwrap();

    let resp = router.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["id"], "fb-42");
    assert_eq!(json["status"], "open");
}

#[tokio::test]
async fn executes_fn_loops_if_mut_std_jobs_cancellation_and_cli_tasks() {
    use aion_runtime_net::{list_cli_tasks, run_job_once, run_task_by_flag, EvalOutcome};
    use std::sync::atomic::AtomicBool;

    let src = r#"
#SRV0:HTTP[port:8080, proto:on]
#M_Summary:Summary{processed:i32, skipped:i32, raw_len:i32}

#FN_clean_name(s:str) -> str {
  UPPER(TRIM(s)) -> RET
}

#API_batch:#SRV0.POST["/v1/batch"] IN{items:list<any>} OUT{#M_Summary} {
  let mut processed = 0
  let mut skipped = 0
  for item in in.items {
    if item.price <= 0 {
      skipped = skipped + 1
      continue
    }
    let clean = #FN_clean_name(item.name)
    if LEN(clean) > 0 {
      processed = processed + 1
    }
  }
  {processed: processed, skipped: skipped, raw_len: LEN(ctx.raw_body_str())} -> RET
}

#JOB_cancellable:EVERY[interval:"10s", overlap:cancel_prev] {
  let mut count = 0
  for x in [1, 2, 3, 4, 5] {
    if ctx.is_cancelled() {
      break
    }
    count = count + x
  }
  count -> RET
}

#TASK_sync:CLI[flag:"--manual-sync", desc:"Sync catalog"] {
  let name = #FN_clean_name("  camara ip  ")
  {synced: name, total: ROUND(12.345, 2)} -> RET
}
"#;

    let prog = parse_program(src).unwrap();
    let reg = Arc::new(ExtRegistry::new());
    let cfg = RuntimeConfig::new();

    // 1. Test #API with #FN, for, if, let mut, continue, ctx.raw_body_str()
    let router = build_router(prog.clone(), Arc::clone(&reg), cfg.clone()).unwrap();
    let payload = r#"{"items":[{"name":"  cam  ","price":100},{"name":"free","price":0},{"name":"dvr","price":250}]}"#;
    let req = Request::builder()
        .method("POST")
        .uri("/v1/batch")
        .header(header::CONTENT_TYPE, JSON_MIME)
        .header(header::ACCEPT, JSON_MIME)
        .body(Body::from(payload))
        .unwrap();
    let resp = router.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["processed"], 2);
    assert_eq!(json["skipped"], 1);
    assert_eq!(json["raw_len"], payload.len());

    // 2. Test #JOB cooperative cancellation (not cancelled -> 15, pre-cancelled -> 0)
    let res_ok = run_job_once(
        &prog,
        &reg,
        &cfg,
        "#JOB_cancellable",
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    assert_eq!(res_ok, EvalOutcome::Ret(ExtValue::I32(15)));

    let res_cancelled = run_job_once(
        &prog,
        &reg,
        &cfg,
        "#JOB_cancellable",
        Arc::new(AtomicBool::new(true)),
    )
    .unwrap();
    assert_eq!(res_cancelled, EvalOutcome::Ret(ExtValue::I32(0)));

    // 3. Test #TASK:CLI listing & execution
    let tasks = list_cli_tasks(&prog);
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].1, "--manual-sync");

    let task_out = run_task_by_flag(
        &prog,
        &reg,
        &cfg,
        "--manual-sync",
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    let EvalOutcome::Ret(ExtValue::Map(tmap)) = task_out else {
        panic!("expected map return from #TASK_sync");
    };
    assert_eq!(tmap.get("synced"), Some(&ExtValue::Str("CAMARA IP".into())));
    assert_eq!(tmap.get("total"), Some(&ExtValue::F64(12.35)));
}

#[tokio::test]
async fn executes_regex_helpers_and_cancellation_aware_sleep() {
    use aion_runtime_net::{run_job_once, EvalOutcome};
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;

    let src = r#"
#SRV0:HTTP[port:8080]
#FN_clean_desc(html:str) -> str {
  let step1 = REGEX_REPLACE(html, "<iframe[^>]*>.*?</iframe>", "")
  let step2 = REGEX_REPLACE(step1, "<[^>]+>", " ")
  let step3 = REGEX_REPLACE(step2, "[a-zA-Z0-9._%+-]+@syscom\\.mx", "")
  TRIM(REGEX_REPLACE(step3, "\\s+", " ")) -> RET
}

#FN_handle(title:str) -> str {
  let low = LOWER(TRIM(title))
  REGEX_REPLACE(REGEX_REPLACE(low, "[^a-z0-9]+", "-"), "^-|-$", "") -> RET
}

#JOB_rx:EVERY[interval:"10s"] {
  LOG("Procesando regex")
  LOG("Nivel personalizado", "WARN")
  let cleaned = #FN_clean_desc("<p>Camara HD</p><iframe src=\"yt\">x</iframe> contacto: ventas@syscom.mx")
  let handle = #FN_handle("  Cámara IP 4MP / Hikvision! ")
  let matched = REGEX_MATCH(cleaned, "Camara HD")
  let nums = REGEX_FIND("SKU 1042 y 9981", "[0-9]+")
  SLEEP(5000)
  {cleaned: cleaned, handle: handle, matched: matched, nums_len: LEN(nums)} -> RET
}
"#;
    let prog = parse_program(src).unwrap();
    let reg = Arc::new(ExtRegistry::new());
    let cfg = RuntimeConfig::new();

    // Pre-cancelled job should abort SLEEP(5000) immediately (< 200ms) while still returning computed values
    let started = Instant::now();
    let out = run_job_once(
        &prog,
        &reg,
        &cfg,
        "#JOB_rx",
        Arc::new(AtomicBool::new(true)),
    )
    .unwrap();
    assert!(
        started.elapsed().as_millis() < 500,
        "SLEEP(5000) should abort immediately when cancelled, took {:?}",
        started.elapsed()
    );
    let EvalOutcome::Ret(ExtValue::Map(map)) = out else {
        panic!("expected map return from #JOB_rx");
    };
    assert_eq!(map.get("cleaned"), Some(&ExtValue::Str("Camara HD contacto:".into())));
    assert_eq!(map.get("handle"), Some(&ExtValue::Str("c-mara-ip-4mp-hikvision".into())));
    assert_eq!(map.get("matched"), Some(&ExtValue::Bool(true)));
    assert_eq!(map.get("nums_len"), Some(&ExtValue::I32(2)));
}

#[tokio::test]
async fn supports_dynamic_cors_rate_limiting_and_multipart_uploads() {
    let src = r#"
#SRV0:HTTP[port:8080, cors:"https://app.example.com,https://*.preview.example.com", cors_credentials:true, rate_limit:2, rate_window_ms:60000]
#M_UploadRes:UploadRes{ title:str, has_doc:bool, filename:str, content_type:str, size:i32 }
#API_upload:#SRV0.POST["/v1/upload"] OUT{#M_UploadRes} {
  let title = ctx.form_field("title")
  let has_doc = ctx.has_file("doc")
  let filename = ctx.file_name("doc")
  let ct = ctx.file_content_type("doc")
  let data = ctx.file_bytes("doc")
  {title: title, has_doc: has_doc, filename: filename, content_type: ct, size: LEN(data)} -> RET
}
"#;
    let prog = parse_program(src).unwrap();
    let reg = Arc::new(ExtRegistry::new());
    let cfg = RuntimeConfig::new();
    let router = build_router(prog, reg, cfg).unwrap();

    // 1. Allowed wildcard subdomain origin + multipart/form-data upload
    let boundary = "----AionTestBoundary";
    let mut mp_body = Vec::new();
    mp_body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    mp_body.extend_from_slice(b"Content-Disposition: form-data; name=\"title\"\r\n\r\n");
    mp_body.extend_from_slice(b"CFDI 4.0\r\n");
    mp_body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    mp_body.extend_from_slice(
        b"Content-Disposition: form-data; name=\"doc\"; filename=\"factura.pdf\"\r\n",
    );
    mp_body.extend_from_slice(b"Content-Type: application/pdf\r\n\r\n");
    mp_body.extend_from_slice(&[0x25, 0x50, 0x44, 0x46, 0x2D, 0x31]);
    mp_body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let req1 = Request::builder()
        .method("POST")
        .uri("/v1/upload")
        .header("origin", "https://pr-42.preview.example.com")
        .header("x-forwarded-for", "10.0.0.5")
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(mp_body.clone()))
        .unwrap();
    let resp1 = router.clone().oneshot(req1).await.unwrap();
    assert_eq!(resp1.status(), StatusCode::OK);
    assert_eq!(
        resp1.headers().get("access-control-allow-origin").unwrap(),
        "https://pr-42.preview.example.com"
    );
    assert_eq!(
        resp1.headers().get("access-control-allow-credentials").unwrap(),
        "true"
    );
    assert_eq!(resp1.headers().get("x-ratelimit-limit").unwrap(), "2");
    assert_eq!(resp1.headers().get("x-ratelimit-remaining").unwrap(), "1");
    let body1 = resp1.into_body().collect().await.unwrap().to_bytes();
    let json1: serde_json::Value = serde_json::from_slice(&body1).unwrap();
    assert_eq!(json1["title"], "CFDI 4.0");
    assert_eq!(json1["has_doc"], true);
    assert_eq!(json1["filename"], "factura.pdf");
    assert_eq!(json1["content_type"], "application/pdf");
    assert_eq!(json1["size"], 6);

    // 2. Disallowed origin gets no Access-Control-Allow-Origin, consumes 2nd rate-limit slot
    let req2 = Request::builder()
        .method("POST")
        .uri("/v1/upload")
        .header("origin", "https://evil.example.org")
        .header("x-forwarded-for", "10.0.0.5")
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(mp_body.clone()))
        .unwrap();
    let resp2 = router.clone().oneshot(req2).await.unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    assert!(resp2.headers().get("access-control-allow-origin").is_none());
    assert_eq!(resp2.headers().get("x-ratelimit-remaining").unwrap(), "0");

    // 3. Third request from same IP hits rate_limit -> 429 Too Many Requests
    let req3 = Request::builder()
        .method("POST")
        .uri("/v1/upload")
        .header("origin", "https://app.example.com")
        .header("x-forwarded-for", "10.0.0.5")
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(mp_body))
        .unwrap();
    let resp3 = router.oneshot(req3).await.unwrap();
    assert_eq!(resp3.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        resp3.headers().get("access-control-allow-origin").unwrap(),
        "https://app.example.com"
    );
    assert!(resp3.headers().get("retry-after").is_some());
}
