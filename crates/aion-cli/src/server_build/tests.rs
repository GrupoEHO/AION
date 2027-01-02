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

    #[test]
    fn verify_stub_sha256_fails_closed_by_default_and_honors_explicit_bypass() {
        use sha2::{Digest, Sha256};

        let payload = b"aion-stub-binary-bytes";
        let digest = Sha256::digest(payload);
        let good_hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let sums = format!("{good_hex}  aion-server-stub-aarch64-apple-darwin\n");

        // 1. Valid checksum passes.
        assert!(verify_stub_sha256(
            payload,
            "aion-server-stub-aarch64-apple-darwin",
            Some(&sums),
            "https://example.test/SHA256SUMS.txt",
            false,
        )
        .is_ok());

        // 2. Checksum mismatch ALWAYS fails even when allow_unverified is true.
        let bad_sums = format!("{}  aion-server-stub-aarch64-apple-darwin\n", "0".repeat(64));
        let err_mismatch = verify_stub_sha256(
            payload,
            "aion-server-stub-aarch64-apple-darwin",
            Some(&bad_sums),
            "https://example.test/SHA256SUMS.txt",
            true,
        )
        .unwrap_err();
        assert!(err_mismatch.contains("E_STUB_HASH_MISMATCH"));

        // 3. Missing SHA256SUMS.txt fails closed unless explicitly bypassed.
        let err_unavail = verify_stub_sha256(
            payload,
            "aion-server-stub-aarch64-apple-darwin",
            None,
            "https://example.test/SHA256SUMS.txt",
            false,
        )
        .unwrap_err();
        assert!(err_unavail.contains("E_STUB_SUMS_UNAVAILABLE"));
        assert!(verify_stub_sha256(
            payload,
            "aion-server-stub-aarch64-apple-darwin",
            None,
            "https://example.test/SHA256SUMS.txt",
            true,
        )
        .is_ok());

        // 4. Missing filename entry in SHA256SUMS.txt fails closed unless explicitly bypassed.
        let err_missing = verify_stub_sha256(
            payload,
            "aion-server-stub-x86_64-unknown-linux-gnu",
            Some(&sums),
            "https://example.test/SHA256SUMS.txt",
            false,
        )
        .unwrap_err();
        assert!(err_missing.contains("E_STUB_HASH_MISSING"));
        assert!(verify_stub_sha256(
            payload,
            "aion-server-stub-x86_64-unknown-linux-gnu",
            Some(&sums),
            "https://example.test/SHA256SUMS.txt",
            true,
        )
        .is_ok());
    }

    #[test]
    fn codegen_supports_all_aion_crypto_manifest_functions() {
        let src = r#"
#CFG:ENV{ENC_SECRET}
#EXT:crypto = "aion/crypto@1.0"
#SRV_main:HTTP[port:18085, mode:prod]
#M_EncOut:EncOut{sig_b64:str, encrypted:str, plain:str}
#API_seal:#SRV_main.POST["/v1/seal"] IN{secret:str} OUT{#M_EncOut} {
  let salt = crypto.generate_random_bytes(16) ? ERR(500, "rng_failed")
  let key = crypto.derive_key_pbkdf2_sha256(CFG.ENC_SECRET, salt, 10000, 32) ? ERR(500, "kdf_failed")
  let encrypted = crypto.encrypt_aes_256_gcm(in.secret, key) ? ERR(500, "enc_failed")
  let plain = crypto.decrypt_aes_256_gcm(encrypted, key) ? ERR(500, "dec_failed")
  let sig_b64 = crypto.hmac_sha256_b64(plain, CFG.ENC_SECRET)
  {sig_b64:sig_b64, encrypted:encrypted, plain:plain} -> RET
}
"#;
        let prog = parse_program(src).expect("parse crypto program");
        let (cargo_toml, main_rs, routes) =
            generate_server_rust_source(&prog).expect("codegen all aion/crypto functions");
        assert_eq!(routes, 1);
        assert!(cargo_toml.contains("aes-gcm = \"0.10\""));
        assert!(cargo_toml.contains("pbkdf2 = \"0.12\""));
        assert!(cargo_toml.contains("base64 = \"0.22\""));
        assert!(cargo_toml.contains("getrandom = \"0.2\""));
        assert!(main_rs.contains("aion_crypto_generate_random_bytes("));
        assert!(main_rs.contains("aion_crypto_derive_key_pbkdf2_sha256("));
        assert!(main_rs.contains("aion_crypto_encrypt_aes_256_gcm("));
        assert!(main_rs.contains("aion_crypto_decrypt_aes_256_gcm("));
        assert!(main_rs.contains("aion_crypto_hmac_b64("));
    }

    #[test]
    fn codegen_jails_aion_fs_by_default_with_explicit_opt_out() {
        let src = r#"
#EXT:fs = "aion/fs@1.0"
#SRV_main:HTTP[port:18086, mode:prod]
#M_CheckOut:CheckOut{ok:bool}
#API_check:#SRV_main.GET["/check"] OUT{#M_CheckOut} {
  let ok = fs.exists("notes.txt") ? ERR(500, "fs_failed")
  {ok:ok} -> RET
}
"#;
        let prog = parse_program(src).expect("parse fs program");
        let (_cargo, main_rs, routes) =
            generate_server_rust_source(&prog).expect("codegen aion/fs");
        assert_eq!(routes, 1);
        assert!(main_rs.contains("AION_FS_ALLOW_UNJAILED"));
        assert!(main_rs.contains("std::env::current_dir()"));
        assert!(main_rs.contains("if p.is_absolute()"));
        assert!(main_rs.contains("if !check.starts_with(&canon_root)"));
    }

    #[test]
    fn codegen_propagates_err_in_fn_without_panic() {
        let src = r#"
#SRV_main:HTTP[port:18087, mode:prod]
#M_CalcOut:CalcOut{result:i32}
#FN_validate(x:i32) -> i32 {
  if x < 0 {
    -> ERR(400, "negative_not_allowed")
  }
  x * 2 -> RET
}
#FN_outer(x:i32) -> i32 {
  let v = #FN_validate(x)
  v + 1 -> RET
}
#FN_pure(x:i32) -> i32 {
  x + 1 -> RET
}
#API_calc:#SRV_main.POST["/calc"] IN{x:i32} OUT{#M_CalcOut} {
  let a = #FN_outer(in.x)
  let b = #FN_pure(a)
  {result:b} -> RET
}
"#;
        let prog = parse_program(src).expect("parse fn err program");
        let (_cargo, main_rs, routes) =
            generate_server_rust_source(&prog).expect("codegen fn err");
        assert_eq!(routes, 1);
        assert!(!main_rs.contains("panic!(\"ERR("), "must not emit panic! for ERR in #FN");
        assert!(main_rs.contains("fn fn_FN_validate(x: i32) -> AionResult<i32>"));
        assert!(main_rs.contains("fn fn_FN_outer(x: i32) -> AionResult<i32>"));
        assert!(main_rs.contains("fn fn_FN_pure(x: i32) -> i32"));
        assert!(main_rs.contains("return Err(aion_err(400,"));
        assert!(main_rs.contains("fn_FN_validate(x)?"));
        assert!(main_rs.contains("fn_FN_outer(input.x)?") || main_rs.contains("fn_FN_outer("));
    }
