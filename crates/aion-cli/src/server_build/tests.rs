    use super::*;
    use aion_parser::parse_program;

    #[test]
    fn generates_native_rust_server_for_api_mw_fn_and_models() {
        let src = r#"
#CFG:ENV{API_SECRET}
#EXT:crypto = "aion/crypto@1.0"
#SRV_main:HTTP[port:18082, mode:prod]
#M_Me:Me{user:str, verified:bool}
#MW_auth:PIPE(ctx) {
  let user = ctx.hdr("X-User")
  if LEN(user) == 0 {
    -> ERR(401, "missing")
  }
  ctx.set("user", user) -> NEXT
}
#API_me:#SRV_main.GET["/v1/me", #MW_auth] OUT{#M_Me} {
  {user:ctx.get("user"), verified:true} -> RET
}
"#;
        let prog = parse_program(src).expect("parse");
        let (cargo_toml, main_rs, routes) = generate_server_rust_source(&prog).expect("codegen");
        assert_eq!(routes, 1);
        assert!(cargo_toml.contains("hmac = \"0.12\""));
        assert!(main_rs.contains("struct Me {"));
        assert!(main_rs.contains("fn mw_MW_auth("));
        assert!(main_rs.contains("async fn api_API_me("));
    }

    #[test]
    fn builds_standalone_server_binary_without_cargo_and_embeds_web_opt_in() {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp = std::env::temp_dir().join(format!("aion_standalone_srv_{uniq}"));
        fs::create_dir_all(&tmp).unwrap();
        let fake_stub = tmp.join("fake-stub");
        fs::write(&fake_stub, b"STUB_BYTES_FOR_UNIT_TEST").unwrap();

        let src = r#"
#SRV_main:HTTP[port:18099, mode:prod]
#API_ping:#SRV_main.GET["/v1/ping"] OUT{ok:bool} {
  {ok:true} -> RET
}
#TASK_sync:CLI[flag:"--sync", desc:"One-shot sync"] {
  {synced:true} -> RET
}
#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:#F8FAFC]{#N_txt}
#N_txt:TXT[size:18, weight:700, color:#0F172A]{"Hola"}
"#;
        let prog = parse_program(src).expect("parse");

        // 1. Default: embed_web is false (opt-in).
        let opts_no_web = ServerBuildOptions {
            app_name: "demo_api".to_string(),
            app_version: "1.2.3+4".to_string(),
            out_dir: tmp.join("out_no_web"),
            stub_path: Some(fake_stub.clone()),
            target: Some("x86_64-unknown-linux-musl".to_string()),
            ..ServerBuildOptions::default()
        };
        let res1 = build_server(&prog, &opts_no_web).expect("build standalone without web");
        assert!(res1.ok);
        assert_eq!(res1.strategy, "standalone-bundle");
        assert_eq!(res1.web_asset_count, 0);
        assert_eq!(res1.generated_routes, 1);
        let bin1 = PathBuf::from(res1.binary_path.as_ref().unwrap());
        let loaded1 = aion_runtime_net::read_bundle_from_path(&bin1)
            .unwrap()
            .expect("bundle readable");
        assert_eq!(loaded1.manifest.app_name, "demo_api");
        assert!(loaded1.web_assets.is_empty());

        // 2. Opt-in --embed-web embeds index.html & aion_bundle.json in memory.
        let opts_web = ServerBuildOptions {
            embed_web: true,
            out_dir: tmp.join("out_with_web"),
            ..opts_no_web
        };
        let res2 = build_server(&prog, &opts_web).expect("build standalone with web");
        assert!(res2.ok);
        assert!(res2.web_asset_count >= 2);
        let bin2 = PathBuf::from(res2.binary_path.as_ref().unwrap());
        let loaded2 = aion_runtime_net::read_bundle_from_path(&bin2)
            .unwrap()
            .expect("bundle readable");
        assert!(loaded2.web_assets.contains_key("index.html"));
        assert!(loaded2.web_assets.contains_key("aion_bundle.json"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn generates_http_sqlite_and_native_rust_ext_plugin() {
        let tmp = std::env::temp_dir().join(format!(
            "aion_server_rust_ext_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let plugin_dir = tmp.join("ext/mi-org/sat-cfdi/1.0.0");
        fs::create_dir_all(plugin_dir.join("rust")).unwrap();
        fs::write(
            plugin_dir.join("manifest.json"),
            r#"{
              "abi": 1,
              "id": "mi-org/sat-cfdi",
              "ver": "1.0.0",
              "caps": ["crypto"],
              "errs": ["seal_failed"],
              "fns": {
                "sellar": {
                  "args": [{ "n": "xml", "t": "str" }],
                  "ret": "str",
                  "async": false,
                  "errs": ["seal_failed"]
                }
              },
              "rust": {
                "dependencies": { "quick-xml": "0.36" },
                "sources": ["rust/sat.rs"],
                "module": "sat_cfdi"
              }
            }"#,
        )
        .unwrap();
        fs::write(
            plugin_dir.join("rust/sat.rs"),
            "pub fn sellar(xml: String) -> Result<String, &'static str> { Ok(format!(\"<signed>{xml}</signed>\")) }\n",
        )
        .unwrap();

        let src = r#"
#EXT:db = "aion/sqlite@1.0"
#EXT:http = "aion/http@1.0"
#EXT:sat = "mi-org/sat-cfdi@1.0"
#SRV_main:HTTP[port:18090, mode:prod]
#M_Out:Out{sealed:str, status:i32}
#API_seal:#SRV_main.POST["/v1/seal"] IN{xml:str} OUT{#M_Out} {
  db.open(":memory:") ? ERR(500, "db_err")
  let resp = http.get("https://example.com", {}, 3000) ? ERR(502, "http_err")
  let s = sat.sellar(in.xml) ? ERR(500, "seal_failed")
  {sealed:s, status:resp.status} -> RET
}
"#;
        let prog = parse_program(src).expect("parse");
        let opts = ServerBuildOptions {
            app_name: "sat_api".to_string(),
            out_dir: tmp.join("out"),
            generate_only: true,
            ext_dir: Some(tmp.join("ext")),
            ..Default::default()
        };
        let res = build_server_native(&prog, &opts).expect("build_server_native");
        assert!(res.ok);
        let cargo = fs::read_to_string(tmp.join("out/Cargo.toml")).unwrap();
        let main_rs = fs::read_to_string(tmp.join("out/src/main.rs")).unwrap();
        let ext_rs = fs::read_to_string(tmp.join("out/src/sat_cfdi.rs")).unwrap();
        assert!(cargo.contains("reqwest ="));
        assert!(cargo.contains("rusqlite ="));
        assert!(cargo.contains("quick-xml = \"0.36\""));
        assert!(main_rs.contains("mod sat_cfdi;"));
        assert!(main_rs.contains("sat_cfdi::sellar("));
        assert!(main_rs.contains("aion_http_send("));
        assert!(main_rs.contains("aion_sqlite_open("));
        assert!(ext_rs.contains("pub fn sellar("));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn aot_server_prunes_unused_extractors_caches_cors_and_borrows_in_loops() {
        let quote_src = r#"
#SRV_main:HTTP[port:18081, mode:prod]
#M_Quote:Quote{sku:str, qty:i32, total:f64}
#FN_calc(sku:str, qty:i32, price:f64) -> #M_Quote {
  let tot = ROUND(qty * price, 2)
  {sku:sku, qty:qty, total:tot} -> RET
}
#API_quote:#SRV_main.POST["/v1/quote"] IN{sku:str, qty:i32, price:f64} OUT{#M_Quote} {
  let clean = UPPER(TRIM(in.sku))
  if LEN(clean) == 0 {
    -> ERR(400, "invalid")
  }
  #FN_calc(clean, in.qty, in.price) -> RET
}
"#;
        let prog = parse_program(quote_src).expect("parse quote");
        let (cargo_toml, main_rs, routes) = generate_server_rust_source(&prog).expect("codegen quote");
        assert_eq!(routes, 1);
        assert!(cargo_toml.contains("lto = \"thin\""));
        assert!(cargo_toml.contains("codegen-units = 1"));
        assert!(cargo_toml.contains("panic = \"abort\""));
        assert!(main_rs.contains("async fn api_API_quote(\n    Json(input): Json<In_API_quote>,\n)"));
        assert!(!main_rs.contains("let mut ctx = AionCtx"));
        assert!(!main_rs.contains("State(state): State<AppState>"));
        assert!(!main_rs.contains("Path(params): Path<HashMap<String, String>>"));
        assert!(!main_rs.contains("Query(query): Query<HashMap<String, String>>"));
        assert!(main_rs.contains("static AION_CORS_POLICY:"));
        assert!(main_rs.contains("async fn aion_run_with_lazy_timeout("));
        assert!(main_rs.contains("(input.sku.as_str()).trim()).to_uppercase()"));

        let order_src = r#"
#SRV_main:HTTP[port:18084, mode:prod]
#M_LineItem:LineItem{sku:str, qty:i32, price:f64}
#M_Out:Out{accepted:i32, skus:list<str>}
#API_process:#SRV_main.POST["/v1/orders/process"] IN{items:list<#M_LineItem>} OUT{#M_Out} {
  let mut accepted = 0
  let mut skus = []
  for item in in.items {
    let sku = UPPER(TRIM(item.sku))
    if REGEX_MATCH(sku, "^[A-Z]{2,4}-[0-9]{3,5}$") && item.qty > 0 {
      accepted = accepted + 1
      skus = LIST_PUSH(skus, sku)
    }
  }
  {accepted:accepted, skus:skus} -> RET
}
"#;
        let order_prog = parse_program(order_src).expect("parse order");
        let (_, order_rs, _) = generate_server_rust_source(&order_prog).expect("codegen order");
        assert!(order_rs.contains("for item in &input.items {"));
        assert!(order_rs.contains("skus.push(sku.clone());"));
        assert!(order_rs.contains("aion_re_0().is_match(sku.as_str())"));
    }
