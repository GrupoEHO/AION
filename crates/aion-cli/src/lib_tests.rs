    use super::*;
    use crate::mcp::serve_mcp_stdio;
    use std::io::Cursor;

    const EXAMPLE_AION: &str = r#"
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
#S0:i32=0
#N0:ROOT[0,0,100%,100%,#F8FAFC]{#N1}
#N1:FLEX[v,c,c,16]{#N2,#N3}
#N2:TXT[24,700,#0F172A]{"Puntos: {#S0}"}
#N3:BTN[160,48,8,#2563EB]{#N4} @tap->CALL(#API0,{delta:10})=>#S0=res.pts @err->TOAST("Error")
#N4:TXT[16,600,#FFFFFF]{"Sumar +10"}
"#;

    #[test]
    fn cli_parse_check_and_patch_commands_work() {
        let reg = build_registry(None).unwrap();

        let ast_json = cmd_parse(EXAMPLE_AION).expect("parse should succeed");
        assert!(ast_json.contains("#API0"));

        let (ok, check_json) = cmd_check(EXAMPLE_AION, &reg);
        assert!(ok, "expected check ok, got: {check_json}");

        let patch_op = aion_ast::PatchOp::Patch {
            id: aion_ast::NodeId::new("#S0"),
            delta: aion_ast::PatchDelta::SetSignalInit {
                init: aion_ast::Expr {
                    kind: aion_ast::ExprKind::Int(42),
                    span: aion_ast::Span::default(),
                },
            },
        };
        let patch_json = serde_json::to_string(&patch_op).unwrap();
        let (patch_ok, patch_out, patched_prog) = cmd_patch(EXAMPLE_AION, &patch_json, &reg);
        assert!(patch_ok, "expected patch ok, got: {patch_out}");
        assert!(patched_prog.is_some());
    }

    #[test]
    fn mcp_stdio_exposes_and_executes_all_four_tools() {
        let reg = build_registry(None).unwrap();

        let patch_op = aion_ast::PatchOp::Patch {
            id: aion_ast::NodeId::new("#S0"),
            delta: aion_ast::PatchDelta::SetSignalInit {
                init: aion_ast::Expr {
                    kind: aion_ast::ExprKind::Int(99),
                    span: aion_ast::Span::default(),
                },
            },
        };

        let requests = [
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "aion_check",
                    "arguments": { "source": EXAMPLE_AION }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "aion_patch",
                    "arguments": {
                        "source": EXAMPLE_AION,
                        "patches": [patch_op]
                    }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "aion_inspect_ext",
                    "arguments": { "module_id": "aion/mongo", "version": "1.2" }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "aion_layout_tree",
                    "arguments": {
                        "source": "#N0:ROOT[0,0,100%,100%,#F8FAFC]{#N1}\n#N1:FLEX[v,c,c,16]{#N2}\n#N2:BTN[500,48,8,#2563EB]{}",
                        "viewport": "mobile"
                    }
                }
            }),
        ];

        let input = requests
            .iter()
            .map(|r| serde_json::to_string(r).unwrap())
            .collect::<Vec<_>>()
            .join("\n");

        let mut output = Vec::new();
        serve_mcp_stdio(Cursor::new(input.as_bytes()), &mut output, &reg).unwrap();

        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();

        // 6 responses (notification produces no response)
        assert_eq!(lines.len(), 6);
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], "aion-mcp");

        // tools/list returns all 4 required MCP tools
        let tools = lines[1]["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "aion_check",
                "aion_patch",
                "aion_inspect_ext",
                "aion_ext",
                "aion_layout_tree",
                "aion_query",
                "aion_sim",
                "aion_preview",
                "aion_test",
                "aion_autofix",
                "aion_create",
                "aion_spec",
                "aion_build_android",
                "aion_build_web",
                "aion_build_ios",
                "aion_build_windows",
                "aion_build_desktop",
                "aion_build_server",
                "aion_build_esp32",
                "aion_build_rt",
                "aion_build_embedded"
            ]
        );

        // aion_check succeeds on EXAMPLE_AION
        assert_eq!(lines[2]["result"]["isError"], false);

        // aion_patch succeeds transactionally and validates
        assert_eq!(lines[3]["result"]["isError"], false);
        let patch_text = lines[3]["result"]["content"][0]["text"].as_str().unwrap();
        let patch_body: Value = serde_json::from_str(patch_text).unwrap();
        assert_eq!(patch_body["ok"], true);
        assert_eq!(patch_body["patch_report"]["applied"], 1);

        // aion_inspect_ext returns manifest + WIT for aion/mongo
        assert_eq!(lines[4]["result"]["isError"], false);
        let ext_text = lines[4]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(ext_text.contains("aion/mongo"));
        assert!(ext_text.contains("interface mongo"));

        // aion_layout_tree detects 500px overflow on mobile 390px viewport
        assert_eq!(lines[5]["result"]["isError"], true);
        let layout_text = lines[5]["result"]["content"][0]["text"].as_str().unwrap();
        let layout_body: Value = serde_json::from_str(layout_text).unwrap();
        assert_eq!(layout_body["ok"], false);
        assert_eq!(layout_body["overflows"][0]["child_id"], "#N2");
    }

    #[test]
    fn cmd_create_scaffolds_valid_aion_project() {
        let reg = build_registry(None).unwrap();
        let tmp = std::env::temp_dir().join(format!("aion_create_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let res = cmd_create("xion", &tmp).expect("create should succeed");
        assert_eq!(res["ok"], true);
        let app_src = fs::read_to_string(tmp.join("xion/app.aion")).unwrap();
        let (ok, report_json) = cmd_check(&app_src, &reg);
        assert!(ok, "starter app.aion must pass aion check: {report_json}");
        let report_val: Value = serde_json::from_str(&report_json).unwrap();
        assert_eq!(
            report_val["warning_count"], 0,
            "starter app.aion must emit zero deprecation warnings: {report_json}"
        );
        assert!(tmp.join("xion/aion.toml").is_file());
        assert!(tmp.join("xion/AGENTS.md").is_file());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn android_generate_only_scaffolds_valid_gradle_project() {
        let prog = parse_program(EXAMPLE_AION).unwrap();
        let tmp = std::env::temp_dir().join(format!("aion_android_gen_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);

        let mut opts = crate::android::AndroidBuildOptions::default();
        opts.app_id = "com.grupoeho.nidox".to_string();
        opts.app_name = "Nidox".to_string();
        opts.out_dir = tmp.clone();
        opts.generate_only = true;

        let res = crate::android::build_android_aab(&prog, &opts).unwrap();
        assert!(res.ok);
        assert!(tmp.join("settings.gradle.kts").is_file());
        assert!(tmp.join("app/build.gradle.kts").is_file());
        assert!(tmp.join("app/proguard-rules.pro").is_file());
        let app_gradle = fs::read_to_string(tmp.join("app/build.gradle.kts")).unwrap();
        assert!(app_gradle.contains("isMinifyEnabled = true"));
        assert!(app_gradle.contains("isShrinkResources = true"));
        assert!(app_gradle.contains("getDefaultProguardFile(\"proguard-android-optimize.txt\")"));
        assert!(app_gradle.contains("\"proguard-rules.pro\""));
        let proguard = fs::read_to_string(tmp.join("app/proguard-rules.pro")).unwrap();
        assert!(proguard.contains("-keep interface dev.aion.ext.AionExtHost { *; }"));
        assert!(tmp.join("app/src/main/AndroidManifest.xml").is_file());
        assert!(tmp.join("app/src/main/assets/aion_bundle.json").is_file());
        assert!(tmp
            .join("app/src/main/java/com/grupoeho/nidox/MainActivity.java")
            .is_file());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn web_hot_reload_and_hot_restart_swap_program_and_preserve_on_error() {
        let mut reg = build_registry(None).unwrap();
        reg.register_plugin(Arc::new(aion_ext_sqlite::SqlitePlugin::new()))
            .unwrap();
        let reg = Arc::new(reg);
        let tmp_file = std::env::temp_dir().join(format!("aion_hot_reload_{}.aion", std::process::id()));
        let v1 = r#"
#SRV0:HTTP[port:8080, proto:on]
#S0:i32=0
#N0:ROOT[0,0,100%,100%,#F8FAFC]{#N1}
#N1:TXT[18,600,#0F172A]{"V1: {#S0}"}
"#;
        fs::write(&tmp_file, v1).unwrap();
        let prog1 = parse_program(v1).unwrap();
        let state = crate::web::WebState::new(
            Some(tmp_file.clone()),
            prog1,
            reg,
            aion_runtime_net::RuntimeConfig::new(),
        )
        .unwrap();
        let mut rx = state.events_tx.subscribe();

        // Hot Reload with valid v2 edit
        let v2 = r#"
#SRV0:HTTP[port:8080, proto:on]
#S0:i32=0
#N0:ROOT[0,0,100%,100%,#F8FAFC]{#N1}
#N1:TXT[18,600,#0F172A]{"V2: {#S0}"}
"#;
        fs::write(&tmp_file, v2).unwrap();
        let rev2 = state.reload_from_disk(false).expect("hot reload v2 should succeed");
        assert_eq!(rev2, 2);
        let ev_reload = rx.try_recv().unwrap();
        assert!(ev_reload.contains("\"hot_reload\""));

        // Invalid edit does NOT crash or overwrite revision 2
        fs::write(&tmp_file, "#N0:BTN[500,48,8,#2563EB]{}").unwrap();
        let err_report = state.reload_from_disk(false).unwrap_err();
        assert!(!err_report.ok);
        assert_eq!(state.live.read().unwrap().revision, 2);
        let ev_err = rx.try_recv().unwrap();
        assert!(ev_err.contains("\"check_error\""));

        // Hot Restart after fixing file
        fs::write(&tmp_file, v2).unwrap();
        let rev3 = state.reload_from_disk(true).expect("hot restart should succeed");
        assert_eq!(rev3, 3);
        let ev_restart = rx.try_recv().unwrap();
        assert!(ev_restart.contains("\"hot_restart\""));

        let _ = fs::remove_file(&tmp_file);
    }

    #[test]
    fn web_build_release_emits_static_hosting_bundle() {
        let prog = parse_program(EXAMPLE_AION).unwrap();
        let tmp = std::env::temp_dir().join(format!("aion_web_dist_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);

        let opts = crate::web_build::WebBuildOptions {
            app_name: "Nidox Web".to_string(),
            version_name: "1.2.3".to_string(),
            build_number: 14,
            api_base_url: Some("https://api.nidox.app".to_string()),
            out_dir: tmp.clone(),
            release: true,
            wasm: false,
            ..Default::default()
        };
        let res = crate::web_build::build_web_bundle(&prog, &opts).unwrap();
        assert!(res.ok);
        assert_eq!(res.mode, "release");
        assert!(tmp.join("index.html").is_file());
        assert!(tmp.join("aion_runtime.js").is_file());
        assert!(tmp.join("aion_runtime.css").is_file());
        assert!(tmp.join("aion_bundle.json").is_file());
        assert!(tmp.join("version.json").is_file());
        assert!(tmp.join("manifest.webmanifest").is_file());
        assert!(tmp.join("sw.js").is_file());
        let html_pwa = fs::read_to_string(tmp.join("index.html")).unwrap();
        let rt_js = fs::read_to_string(tmp.join("aion_runtime.js")).unwrap();
        let sw_js = fs::read_to_string(tmp.join("sw.js")).unwrap();
        assert!(html_pwa.contains("./aion_runtime.css?v=1.2.3-14"));
        assert!(html_pwa.contains("./aion_runtime.js?v=1.2.3-14"));
        assert!(sw_js.contains("./aion_runtime.js?v=1.2.3-14"));
        assert!(sw_js.contains("./aion_runtime.css?v=1.2.3-14"));
        assert!(rt_js.contains("aionIdbPut"));
        assert!(rt_js.contains("aionApplyHashQueryParams"));
        assert!(rt_js.contains("aria-modal"));
        assert!(html_pwa.contains("manifest.webmanifest"));
        assert!(html_pwa.contains("navigator.serviceWorker.register"));
        assert!(tmp.join("schema.proto").is_file());

        let html = rt_js;
        assert!(html.contains("aion_bundle.json?v=1.2.3-14"));
        assert!(html.contains("version.json"));

        let meta = crate::web_build::ProjectMeta::parse_toml_str(
            r#"
[project]
name = "BudgetApp"
app_id = "com.aho.budget"
version = "1.2.3+14"
aion_version = "0.1.0"
entry = "app.aion"
"#,
        );
        assert_eq!(meta.version.as_deref(), Some("1.2.3"));
        assert_eq!(meta.build_number, Some(14));
        assert_eq!(meta.aion_version.as_deref(), Some("0.1.0"));
        assert_eq!(meta.full_version(), "1.2.3+14");

        let bundle_raw = fs::read_to_string(tmp.join("aion_bundle.json")).unwrap();
        assert!(bundle_raw.contains("https://api.nidox.app"));
        assert!(bundle_raw.contains("\"mobile\""));
        assert!(bundle_raw.contains("\"desktop\""));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn web_build_resize_preserves_focused_form_controls() {
        let prog = parse_program(EXAMPLE_AION).unwrap();
        let tmp = std::env::temp_dir().join(format!("aion_web_resize_guard_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);

        let opts = crate::web_build::WebBuildOptions {
            out_dir: tmp.clone(),
            wasm: false,
            ..Default::default()
        };
        let res = crate::web_build::build_web_bundle(&prog, &opts).unwrap();
        assert!(res.ok);

        let html = format!("{}\n{}\n{}", fs::read_to_string(tmp.join("index.html")).unwrap(), fs::read_to_string(tmp.join("aion_runtime.css")).unwrap(), fs::read_to_string(tmp.join("aion_runtime.js")).unwrap());
        assert!(
            !html.contains("window.addEventListener('resize', renderStage)"),
            "resize must not unconditionally call renderStage() and wipe focused inputs"
        );
        assert!(html.contains("function isFormControlFocused()"));
        assert!(html.contains("['INPUT', 'TEXTAREA', 'SELECT']"));
        assert!(html.contains("window.addEventListener('resize', handleViewportResize)"));
        assert!(html.contains("document.addEventListener('focusout', handleFocusOutAfterResize)"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn web_build_proto_codec_handles_pascal_case_and_nodemap_scope() {
        let prog = parse_program(EXAMPLE_AION).unwrap();
        let tmp = std::env::temp_dir().join(format!("aion_web_proto_codec_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);

        let opts = crate::web_build::WebBuildOptions {
            out_dir: tmp.clone(),
            wasm: false,
            ..Default::default()
        };
        let res = crate::web_build::build_web_bundle(&prog, &opts).unwrap();
        assert!(res.ok);

        let html = format!("{}\n{}\n{}", fs::read_to_string(tmp.join("index.html")).unwrap(), fs::read_to_string(tmp.join("aion_runtime.css")).unwrap(), fs::read_to_string(tmp.join("aion_runtime.js")).unwrap());
        assert!(html.contains("function _pbPrim(ty)"));
        assert!(html.contains("function _pbModelRef(ty)"));
        assert!(html.contains("function _pbListType(ty)"));
        assert!(html.contains("ty.model_ref || ty.ModelRef || null"));
        assert!(html.contains("ty.list || ty.List || null"));
        assert!(
            html.contains("const nodeMap = isProto")
                && html.contains("? Object.fromEntries(((bundle && bundle.program && bundle.program.nodes) || []).map(n => [n.id, n.kind]))"),
            "runNodeEvent must build nodeMap in scope before calling encodeProtoMessage/decodeProtoMessage"
        );
        assert!(!html.contains("ty.model_ref &&"));
        assert!(!html.contains("f.ty.list.model_ref"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn mcp_ai_first_features_file_path_patches_query_sim_and_spec_parity() {
        let reg = build_registry(None).unwrap();
        let example_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/countdown_ai_first.aion");
        let tmp_file =
            std::env::temp_dir().join(format!("aion_ai_first_patch_{}.aion", std::process::id()));
        fs::copy(&example_path, &tmp_file).unwrap();

        let requests = [
            // 1. aion_spec single source of truth parity
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "aion_spec", "arguments": {} }
            }),
            // 2. aion_check using file_path
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "aion_check",
                    "arguments": { "file_path": tmp_file.display().to_string() }
                }
            }),
            // 3. aion_query summary, refs, subtree, orphans
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "aion_query",
                    "arguments": { "file_path": tmp_file.display().to_string(), "mode": "summary" }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "aion_query",
                    "arguments": { "file_path": tmp_file.display().to_string(), "mode": "refs", "target": "#S_left" }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "aion_query",
                    "arguments": { "file_path": tmp_file.display().to_string(), "mode": "subtree", "root": "#N_controls" }
                }
            }),
            // 4. aion_sim headless deterministic run with #C_pct, #ACT_reset, atomic guard block & assertions
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "aion_sim",
                    "arguments": {
                        "file_path": tmp_file.display().to_string(),
                        "steps": [
                            { "tap": "#N_btn_start" },
                            { "tick": 5 }
                        ],
                        "assert": {
                            "#S_running": true,
                            "#S_left": 5,
                            "#C_pct": 50.0,
                            "#S_alarm": false,
                            "beeps": 0
                        }
                    }
                }
            }),
            // 5. aion_sim reaching 0 triggers atomic guard block (BEEP + NOTIFY + alarm=true + running=false), then reset restores state
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "aion_sim",
                    "arguments": {
                        "file_path": tmp_file.display().to_string(),
                        "steps": [
                            { "tap": "#N_btn_start" },
                            { "tick": 11 }
                        ],
                        "assert": {
                            "#S_left": 0,
                            "#C_pct": 0.0,
                            "#S_alarm": true,
                            "#S_running": false,
                            "beeps": 1,
                            "notifications_count": 1
                        }
                    }
                }
            }),
            // 6. aion_patch using high-level AION syntax UPSERT + SET_PROP + APPEND_EVENT + write:true
            json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/call",
                "params": {
                    "name": "aion_patch",
                    "arguments": {
                        "file_path": tmp_file.display().to_string(),
                        "write": true,
                        "patches": [
                            { "op": "SET_PROP", "id": "#N_btn_start", "prop": "bg", "value": "#15803D" },
                            { "op": "APPEND_EVENT", "id": "#N_btn_pause", "code": "@tap->TOAST(\"Pausado\")" },
                            { "op": "UPSERT", "code": "#N_title:TXT[size:24, weight:700, color:#0F172A]{\"Temporizador V2\"}" }
                        ]
                    }
                }
            }),
        ];

        let input = requests
            .iter()
            .map(|r| serde_json::to_string(r).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        let mut output = Vec::new();
        serve_mcp_stdio(Cursor::new(input.as_bytes()), &mut output, &reg).unwrap();
        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 8);

        // 1. spec parity: 16 frozen widgets
        let spec: Value = serde_json::from_str(lines[0]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(spec["base_widget_count"], 16);
        assert!(spec["canvas_ops"]["rect"].is_object());

        // 2. check ok via file_path
        assert_eq!(lines[1]["result"]["isError"], false);

        // 3. query summary / refs / subtree
        let summary: Value = serde_json::from_str(lines[2]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(summary["computed"].as_array().unwrap().len(), 1);
        assert_eq!(summary["actions"].as_array().unwrap().len(), 1);
        assert_eq!(summary["components"].as_array().unwrap().len(), 1);

        let refs: Value = serde_json::from_str(lines[3]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert!(refs["readers"].as_array().unwrap().iter().any(|v| v == "#C_pct"));
        assert!(refs["writers"].as_array().unwrap().iter().any(|v| v == "#ACT_reset"));

        let subtree: Value = serde_json::from_str(lines[4]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(subtree["node_count"], 7);
        assert!(subtree["referenced_actions"].as_array().unwrap().iter().any(|v| v == "#ACT_reset"));

        // 4 & 5. sim assertions passed
        assert_eq!(lines[5]["result"]["isError"], false, "sim #1 failed: {}", lines[5]);
        assert_eq!(lines[6]["result"]["isError"], false, "sim #2 failed: {}", lines[6]);

        // 6. high-level AION patch succeeded and wrote back to tmp_file
        assert_eq!(lines[7]["result"]["isError"], false, "patch failed: {}", lines[7]);
        let disk_src = fs::read_to_string(&tmp_file).unwrap();
        assert!(disk_src.contains("#15803D"));
        assert!(disk_src.contains("TOAST(\"Pausado\")"));
        assert!(disk_src.contains("Temporizador V2"));

        let _ = fs::remove_file(&tmp_file);
    }

    #[test]
    fn e2e_mini_ehostore_webhook_hmac_sqlite_fs_fn_and_cli_task() {
        use aion_runtime_net::{
            build_router, run_task_by_flag, EvalOutcome, RuntimeConfig, JSON_MIME,
        };
        use axum::body::Body;
        use axum::http::{header, Request, StatusCode};
        use std::sync::atomic::AtomicBool;
        use tower::ServiceExt;

        let tmp_dir =
            std::env::temp_dir().join(format!("aion_ehostore_e2e_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();
        let log_file = tmp_dir
            .join("webhook_debug.log")
            .to_string_lossy()
            .replace('\\', "/");

        let src = format!(
            r#"
#CFG:ENV{{TN_SECRET, DB_PATH}}
#EXT:crypto = "aion/crypto@1.0"
#EXT:db = "aion/sqlite@1.0"
#EXT:fs = "aion/fs@1.0"

#SRV0:HTTP[port:8080, proto:on]
#M_OrderRes:OrderRes{{ok:bool, saved:i32}}

#MW_hmac:PIPE(ctx) {{
  let sig = ctx.hdr("x-linkedstore-hmac-sha256")
  let valid = crypto.verify_hmac_sha256(ctx.raw_body_str(), CFG.TN_SECRET, sig, "hex")
  if !valid {{
    -> ERR(401, "invalid_hmac")
  }}
  ctx.set("verified", true) -> NEXT
}}

#FN_normalize_sku(raw:str) -> str {{
  UPPER(TRIM(raw)) -> RET
}}

#API_order:#SRV0.POST["/orders/created", #MW_hmac] IN{{order_id:str, sku:str, total:f64}} OUT{{#M_OrderRes}} {{
  let sku = #FN_normalize_sku(in.sku)
  db.exec("INSERT INTO orders (id, sku, total) VALUES (?1, ?2, ?3)", [in.order_id, sku, in.total])
  fs.append_line("{log_file}", "order:" + in.order_id + ":" + sku)
  let rows = db.query("SELECT id FROM orders", [])
  {{ok: true, saved: LEN(rows)}} -> RET
}}

#TASK_migrate:CLI[flag:"--migrate", desc:"Create SQLite tables"] {{
  db.open(CFG.DB_PATH)
  db.exec("CREATE TABLE IF NOT EXISTS orders (id TEXT PRIMARY KEY, sku TEXT, total REAL)", [])
  {{migrated: true}} -> RET
}}
"#
        );

        let mut reg = build_registry(None).unwrap();
        reg.register_plugin(Arc::new(aion_ext_sqlite::SqlitePlugin::new()))
            .unwrap();
        let reg = Arc::new(reg);
        let prog = parse_program(&src).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "mini-ehostore check failed: {:?}", rep.diagnostics);

        let cfg = RuntimeConfig::new()
            .with_env("TN_SECRET", "super-secret-key")
            .with_env("DB_PATH", ":memory:");

        // 1. Run `--migrate` CLI task to open SQLite and create table
        let mig = run_task_by_flag(
            &prog,
            &reg,
            &cfg,
            "--migrate",
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        assert!(matches!(mig, EvalOutcome::Ret(_)));

        // 2. Compute real HMAC-SHA256 over raw JSON payload
        let raw_payload = r#"{"order_id":"ORD-900","sku":"  ds-2cd  ","total":1599.9}"#;
        let sig_val = reg
            .invoke(
                "aion/crypto",
                "1.0",
                "hmac_sha256_hex",
                vec![
                    aion_ext::ExtValue::Str(raw_payload.into()),
                    aion_ext::ExtValue::Str("super-secret-key".into()),
                ],
            )
            .unwrap();
        let aion_ext::ExtValue::Str(valid_sig) = sig_val else {
            panic!("expected hex signature");
        };

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let router = build_router(prog, Arc::clone(&reg), cfg).unwrap();

            // 3. Invalid HMAC -> 401
            let bad_req = Request::builder()
                .method("POST")
                .uri("/orders/created")
                .header(header::CONTENT_TYPE, JSON_MIME)
                .header(header::ACCEPT, JSON_MIME)
                .header("x-linkedstore-hmac-sha256", "deadbeef")
                .body(Body::from(raw_payload))
                .unwrap();
            let bad_resp = router.clone().oneshot(bad_req).await.unwrap();
            assert_eq!(bad_resp.status(), StatusCode::UNAUTHORIZED);

            // 4. Valid HMAC -> 200, stored in SQLite, appended to log file
            let ok_req = Request::builder()
                .method("POST")
                .uri("/orders/created")
                .header(header::CONTENT_TYPE, JSON_MIME)
                .header(header::ACCEPT, JSON_MIME)
                .header("x-linkedstore-hmac-sha256", valid_sig)
                .body(Body::from(raw_payload))
                .unwrap();
            let ok_resp = router.oneshot(ok_req).await.unwrap();
            assert_eq!(ok_resp.status(), StatusCode::OK);
        });

        let log_contents = fs::read_to_string(&log_file).unwrap();
        assert!(log_contents.contains("order:ORD-900:DS-2CD"));
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn e2e_dotenv_ext_loads_env_file_for_cfg_and_get() {
        use aion_runtime_net::{run_task_by_flag, EvalOutcome, RuntimeConfig};
        use std::sync::atomic::AtomicBool;

        let pid = std::process::id();
        let tmp_dir = std::env::temp_dir().join(format!("aion_dotenv_e2e_{pid}"));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();

        let env_file = tmp_dir.join(".env");
        let env_path = env_file.to_string_lossy().replace('\\', "/");
        let var_name = format!("AION_E2E_API_TOKEN_{pid}");
        std::env::remove_var(&var_name);
        fs::write(
            &env_file,
            format!("# local secrets\n{var_name}=\"tok_live_12345\"\n"),
        )
        .unwrap();

        let src = format!(
            r#"
#CFG:ENV{{{var_name}}}
#EXT:dotenv = "aion/dotenv@1.0"

#TASK_check_env:CLI[flag:"--check-env", desc:"Verify dotenv loading"] {{
  let loaded = dotenv.load("{env_path}")
  let via_cfg = CFG.{var_name}
  let via_get = dotenv.get("{var_name}", "missing")
  let via_fallback = dotenv.get("AION_NONEXISTENT_{pid}", "default_ok")
  {{cfg: via_cfg, get: via_get, fallback: via_fallback, map_val: loaded.{var_name}}} -> RET
}}
"#
        );

        let dist_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist");
        let reg = Arc::new(build_registry_with_ext_dir(None, Some(&dist_dir)).unwrap());
        let prog = parse_program(&src).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "dotenv e2e check failed: {:?}", rep.diagnostics);

        let outcome = run_task_by_flag(
            &prog,
            &reg,
            &RuntimeConfig::new(),
            "--check-env",
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();

        let EvalOutcome::Ret(aion_ext::ExtValue::Map(res)) = outcome else {
            panic!("expected Ret(Map), got {outcome:?}");
        };
        assert_eq!(
            res.get("cfg"),
            Some(&aion_ext::ExtValue::Str("tok_live_12345".into()))
        );
        assert_eq!(
            res.get("get"),
            Some(&aion_ext::ExtValue::Str("tok_live_12345".into()))
        );
        assert_eq!(
            res.get("fallback"),
            Some(&aion_ext::ExtValue::Str("default_ok".into()))
        );
        assert_eq!(
            res.get("map_val"),
            Some(&aion_ext::ExtValue::Str("tok_live_12345".into()))
        );

        std::env::remove_var(&var_name);
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn e2e_external_wasm_plugin_install_discover_check_and_run() {
        use aion_runtime_net::{run_task_by_flag, EvalOutcome, RuntimeConfig};
        use std::sync::atomic::AtomicBool;

        let pid = std::process::id();
        let tmp_dir = std::env::temp_dir().join(format!("aion_wasm_ext_e2e_{pid}"));
        let _ = fs::remove_dir_all(&tmp_dir);
        let pkg_src = tmp_dir.join("pkg_src");
        let ext_root = tmp_dir.join("ext_installed");
        fs::create_dir_all(&pkg_src).unwrap();

        let manifest_json = r#"{
          "abi": 1,
          "id": "acme/tax-wasm",
          "ver": "1.0.0",
          "caps": ["clock"],
          "types": {},
          "errs": [],
          "fns": {
            "rate_label": {
              "args": [{ "n": "country", "t": "str" }],
              "ret": "str",
              "async": false,
              "errs": []
            }
          }
        }"#;

        let wat_src = r#"
        (module
          (import "aion_host" "clock_now_ms" (func $clock_now_ms (result i64)))
          (memory (export "memory") 1)
          (global $heap (mut i32) (i32.const 1024))
          (data (i32.const 64) "{\"ok\":\"IVA-16-WASM\"}")

          (func (export "aion_alloc") (param $len i32) (result i32)
            (local $ptr i32)
            (local.set $ptr (global.get $heap))
            (global.set $heap (i32.add (global.get $heap) (local.get $len)))
            (local.get $ptr)
          )

          (func (export "aion_invoke") (param $req_ptr i32) (param $req_len i32) (result i64)
            (drop (call $clock_now_ms))
            ;; ptr=64, len=20
            (i64.or
              (i64.shl (i64.const 64) (i64.const 32))
              (i64.const 20)
            )
          )
        )
        "#;

        let wasm_bytes = wat::parse_str(wat_src).unwrap();
        fs::write(pkg_src.join("manifest.json"), manifest_json).unwrap();
        fs::write(pkg_src.join("plugin.wasm"), wasm_bytes).unwrap();

        // 1. Install external WASM plugin into ext_root
        let installed = cmd_ext_install(&pkg_src, &ext_root).unwrap();
        assert_eq!(installed["ok"], true);
        assert_eq!(installed["backend"], "wasm");

        // 2. Auto-discover via build_registry_with_ext_dir
        let reg = Arc::new(build_registry_with_ext_dir(None, Some(&ext_root)).unwrap());
        let listed = cmd_ext_list(&reg);
        let found = listed["modules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "acme/tax-wasm")
            .expect("wasm plugin should be listed");
        assert_eq!(found["backend"], "wasm");

        // 3. Parse, check, and execute an AION program invoking the external .wasm plugin
        let src = r#"
#EXT:tax = "acme/tax-wasm@1.0"

#TASK_tax:CLI[flag:"--tax", desc:"Invoke external WASM plugin"] {
  let label = tax.rate_label("MX")
  {label: label} -> RET
}
"#;
        let prog = parse_program(src).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "wasm e2e check failed: {:?}", rep.diagnostics);

        let outcome = run_task_by_flag(
            &prog,
            &reg,
            &RuntimeConfig::new(),
            "--tax",
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        let EvalOutcome::Ret(aion_ext::ExtValue::Map(res)) = outcome else {
            panic!("expected Ret(Map), got {outcome:?}");
        };
        assert_eq!(
            res.get("label"),
            Some(&aion_ext::ExtValue::Str("IVA-16-WASM".into()))
        );

        // 4. Uninstall cleanly
        let removed = cmd_ext_remove("acme/tax-wasm", &ext_root).unwrap();
        assert_eq!(removed["ok"], true);
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn e2e_remote_http_install_records_aion_toml_and_ext_sync_restores() {
        use crate::ext_pkg::{install_remote_ext, sync_ext_from_toml};
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let pid = std::process::id();
        let tmp_dir = std::env::temp_dir().join(format!("aion_ext_remote_e2e_{pid}"));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();

        let manifest_bytes = br#"{
          "abi": 1,
          "id": "acme/remote-demo",
          "ver": "1.2.0",
          "caps": [],
          "types": {},
          "errs": [],
          "fns": {
            "ping": {
              "args": [],
              "ret": "str",
              "async": false,
              "errs": []
            }
          }
        }"#
        .to_vec();
        let wasm_bytes = wat::parse_str(
            r#"
        (module
          (memory (export "memory") 1)
          (global $heap (mut i32) (i32.const 1024))
          (data (i32.const 64) "{\"ok\":\"remote-pong\"}")
          (func (export "aion_alloc") (param $len i32) (result i32)
            (local $ptr i32)
            (local.set $ptr (global.get $heap))
            (global.set $heap (i32.add (global.get $heap) (local.get $len)))
            (local.get $ptr)
          )
          (func (export "aion_invoke") (param $req_ptr i32) (param $req_len i32) (result i64)
            (i64.or (i64.shl (i64.const 64) (i64.const 32)) (i64.const 20))
          )
        )
        "#,
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let m_clone = manifest_bytes.clone();
        let w_clone = wasm_bytes.clone();
        // Serve 4 HTTP requests: 2 for install_remote_ext + 2 for sync_ext_from_toml
        let server = std::thread::spawn(move || {
            for _ in 0..4 {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut buf = [0u8; 1024];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let (body, ctype) = if req.contains("GET /manifest.json") {
                        (&m_clone[..], "application/json")
                    } else if req.contains("GET /plugin.wasm") {
                        (&w_clone[..], "application/wasm")
                    } else {
                        (&b"not found"[..], "text/plain")
                    };
                    let status = if req.contains("GET /manifest.json") || req.contains("GET /plugin.wasm") {
                        "200 OK"
                    } else {
                        "404 Not Found"
                    };
                    let header = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(body);
                }
            }
        });

        let toml_path = tmp_dir.join("aion.toml");
        fs::write(&toml_path, "[project]\nname = \"demo\"\n\n[ext]\n").unwrap();
        let ext_root = tmp_dir.join(".aion").join("ext");
        let base_url = format!("http://{addr}");

        // 1. Install remote plugin and verify it records into aion.toml
        let res = install_remote_ext(&base_url, &ext_root, Some(&toml_path)).unwrap();
        assert_eq!(res["ok"], true);
        assert_eq!(res["id"], "acme/remote-demo");
        assert_eq!(res["recorded_in_toml"], true);
        assert!(res["sha256"].as_str().unwrap().starts_with("sha256:"));

        let toml_after = fs::read_to_string(&toml_path).unwrap();
        assert!(toml_after.contains(&format!("remote_demo = \"{base_url}\"")));

        // 2. Wipe .aion/ext and restore with `sync_ext_from_toml`
        fs::remove_dir_all(&ext_root).unwrap();
        let sync_res = sync_ext_from_toml(&toml_path, &ext_root).unwrap();
        assert_eq!(sync_res["ok"], true);
        assert_eq!(sync_res["synced_count"], 1);

        // 3. Verify restored WASM plugin executes cleanly
        let reg = build_registry_with_ext_dir(None, Some(&ext_root)).unwrap();
        let out = reg.invoke("acme/remote-demo", "1.2", "ping", vec![]).unwrap();
        assert_eq!(out, aion_ext::ExtValue::Str("remote-pong".into()));

        let _ = server.join();
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn slim_sdk_bundles_only_crypto_fs_http_and_sqlite() {
        let reg = build_registry(None).unwrap();
        let mut builtins: Vec<&str> = reg
            .list_modules_detailed()
            .into_iter()
            .filter(|(_, _, backend, _)| *backend == "builtin")
            .map(|(id, _, _, _)| id)
            .collect();
        builtins.sort();
        assert_eq!(
            builtins,
            vec!["aion/crypto", "aion/fs", "aion/http", "aion/sqlite"]
        );
    }

    #[test]
    fn e2e_native_android_camera_and_barcode_plugins_install_check_and_generate() {
        let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cam_dist = workspace_root.join("dist/aion-ext-camera");
        let bc_dist = workspace_root.join("dist/aion-ext-barcode");

        let tmp_dir = std::env::temp_dir().join(format!(
            "aion_android_ext_e2e_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ext_root = tmp_dir.join(".aion/ext");
        let out_dir = tmp_dir.join("build/android");

        // 1. Install both external native Android plugins into isolated ext_root
        let cam_res = cmd_ext_install(&cam_dist, &ext_root).unwrap();
        assert_eq!(cam_res["ok"], true);
        assert_eq!(cam_res["id"], "aion/camera");
        assert_eq!(cam_res["backend"], "native-platform");

        let bc_res = cmd_ext_install(&bc_dist, &ext_root).unwrap();
        assert_eq!(bc_res["ok"], true);
        assert_eq!(bc_res["id"], "aion/barcode");
        assert_eq!(bc_res["backend"], "native-platform");

        // 2. Check a full AION program using both CameraView and BarcodeScanner
        let src = r#"
#EXT:cam = "aion/camera@1.0"
#EXT:bc = "aion/barcode@1.0"

#S_facing:str = "back"
#S_torch:bool = false
#S_capture_seq:i32 = 0
#S_photo:str = ""
#S_code:str = ""
#S_fmt:str = ""

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#0F172A]{#N_router}
#N_router:ROUTER[#N_scr_scan]{#N_scr_scan, #N_scr_cam}

#N_scr_scan:FLEX[dir:v, justify:s, align:c, gap:12]{#N_scanner, #N_lbl_code}
#N_scanner:bc.BarcodeScanner[w:340, h:300, formats:"QR,EAN13,CODE128", torch:#S_torch]{}
  @scan->{ #S_code = item.code; #S_fmt = item.format }
  @error->TOAST(item.message)
#N_lbl_code:TXT[size:16, weight:700, color:#38BDF8]{"[{#S_fmt}] {#S_code}"}

#N_scr_cam:FLEX[dir:v, justify:s, align:c, gap:12]{#N_cam, #N_lbl_photo}
#N_cam:cam.CameraView[w:340, h:300, facing:#S_facing, torch:#S_torch, capture:#S_capture_seq]{}
  @capture->#S_photo = item.path
  @error->TOAST(item.message)
#N_lbl_photo:TXT[size:14, weight:500, color:#E2E8F0]{"{#S_photo}"}
"#;

        let reg = build_registry_with_ext_dir(None, Some(&ext_root)).unwrap();
        let prog = parse_program(src).expect("parse camera + barcode app");
        let report = check_program(&prog, &reg);
        assert!(report.ok, "{}", report.to_json_pretty().unwrap());

        // 3. Generate native Android Gradle project and verify permissions, deps, and Java sources
        let mut opts = android::AndroidBuildOptions::default();
        opts.app_id = "com.aion.scannerdemo".to_string();
        opts.app_name = "AION Scanner Demo".to_string();
        opts.out_dir = out_dir.clone();
        opts.generate_only = true;
        opts.ext_dir = Some(ext_root.clone());

        let build_res = android::build_android_aab(&prog, &opts).unwrap();
        assert!(build_res.ok);

        let manifest_xml = fs::read_to_string(out_dir.join("app/src/main/AndroidManifest.xml")).unwrap();
        assert!(manifest_xml.contains("android.permission.CAMERA"));
        assert!(manifest_xml.contains("android.hardware.camera.any"));

        let gradle_kts = fs::read_to_string(out_dir.join("app/build.gradle.kts")).unwrap();
        assert!(gradle_kts.contains("androidx.camera:camera-core:1.4.1"));
        assert!(gradle_kts.contains("com.google.mlkit:barcode-scanning:17.3.0"));
        let proguard = fs::read_to_string(out_dir.join("app/proguard-rules.pro")).unwrap();
        assert!(proguard.contains("-keep class dev.aion.ext.camera.AionCameraView"));
        assert!(proguard.contains("-keep class dev.aion.ext.barcode.AionBarcodeScannerView"));

        assert!(out_dir.join("app/src/main/java/dev/aion/ext/AionExtHost.java").is_file());
        assert!(out_dir.join("app/src/main/java/dev/aion/ext/camera/AionCameraView.java").is_file());
        assert!(out_dir.join("app/src/main/java/dev/aion/ext/barcode/AionBarcodeScannerView.java").is_file());

        let bundle_json: Value = serde_json::from_str(
            &fs::read_to_string(out_dir.join("app/src/main/assets/aion_bundle.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            bundle_json["extWidgets"]["cam.CameraView"],
            "dev.aion.ext.camera.AionCameraView"
        );
        assert_eq!(
            bundle_json["extWidgets"]["bc.BarcodeScanner"],
            "dev.aion.ext.barcode.AionBarcodeScannerView"
        );

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn windows_generate_only_scaffolds_valid_webview2_project() {
        let src = r#"
#S_count:i32 = 0
#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:v, justify:c, align:c, gap:12]{#N_title, #N_btn}
#N_title:TXT[size:20, weight:700, color:#0F172A]{"Windows App: {#S_count}"}
#N_btn:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->#S_count=#S_count+1
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Sumar +1"}
"#;
        let prog = parse_program(src).unwrap();
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "unexpected diagnostics: {:?}", rep.diagnostics);

        let out_dir = std::env::temp_dir().join(format!(
            "aion_win_gen_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out_dir);

        let opts = crate::windows::WindowsBuildOptions {
            app_name: "Demo Win".to_string(),
            version_name: "1.2.3".to_string(),
            build_number: 7,
            width: 1024,
            height: 700,
            out_dir: out_dir.clone(),
            generate_only: true,
            ..Default::default()
        };
        let res = crate::windows::build_windows_exe(&prog, &opts).unwrap();
        assert!(res.ok);
        assert!(res.generate_only);
        assert!(out_dir.join("Cargo.toml").is_file());
        assert!(out_dir.join("src/main.rs").is_file());
        assert!(out_dir.join("assets/index.html").is_file());
        assert!(out_dir.join("assets/aion_bundle.json").is_file());

        let cargo_toml = fs::read_to_string(out_dir.join("Cargo.toml")).unwrap();
        assert!(cargo_toml.contains("name = \"demo_win\""));
        assert!(cargo_toml.contains("version = \"1.2.3\""));
        assert!(cargo_toml.contains("wry = \"0.47\""));

        let main_rs = fs::read_to_string(out_dir.join("src/main.rs")).unwrap();
        assert!(main_rs.contains("windows_subsystem = \"windows\""));
        assert!(main_rs.contains("with_title(\"Demo Win\")"));
        assert!(main_rs.contains("http://aion.localhost/index.html"));

        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn p0_scrollable_flex_allows_tall_nested_cards_and_remote_srv_checks() {
        let src = r#"
#SRV_api:REMOTE[url:"https://api.example.com", auth:#S_token]
#M_Dash:Dash{total:i32}
#API_dash:#SRV_api.GET["/v1/dashboard"] OUT{#M_Dash}

#S_token:str = "secret"
#S_total:i32 = 0

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#0F172A]{#N_scroll}
#N_scroll:FLEX[dir:v, justify:s, align:st, gap:16, scroll:true]{#N_c1, #N_c2, #N_c3, #N_c4}
#N_c1:FLEX[dir:v, justify:c, align:c, gap:8, pad:16, bg:#1E293B, r:12, border:#334155, h:300]{#N_t1}
#N_c2:FLEX[dir:v, justify:c, align:c, gap:8, pad:16, bg:#1E293B, r:12, border:#334155, h:300]{#N_t2}
#N_c3:FLEX[dir:v, justify:c, align:c, gap:8, pad:16, bg:#1E293B, r:12, border:#334155, h:300]{#N_t3}
#N_c4:FLEX[dir:v, justify:c, align:c, gap:8, pad:16, bg:#1E293B, r:12, border:#334155, h:300]{#N_btn}
#N_t1:TXT[size:16, weight:600, color:#FFFFFF]{"Card 1 ↓ ↑ — áéíóú"}
#N_t2:TXT[size:16, weight:600, color:#FFFFFF]{"Card 2"}
#N_t3:TXT[size:16, weight:600, color:#FFFFFF]{"Total: {#S_total}"}
#N_btn:BTN[w:180, h:44, r:8, bg:#2563EB, border:#60A5FA]{#N_blbl} @tap->CALL(#API_dash, {})=>#S_total=res.total @err->TOAST("Error")
#N_blbl:TXT[size:14, weight:600, color:#FFFFFF]{"Cargar"}
"#;
        let prog = parse_program(src).unwrap();
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok,
            "expected zero errors for scrollable FLEX + REMOTE #SRV, got: {:?}",
            rep.diagnostics
        );

        let out_dir = std::env::temp_dir().join(format!(
            "aion_p0_web_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out_dir);
        let res = crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: out_dir.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(res.ok);
        let html = format!("{}\n{}\n{}", fs::read_to_string(out_dir.join("index.html")).unwrap(), fs::read_to_string(out_dir.join("aion_runtime.css")).unwrap(), fs::read_to_string(out_dir.join("aion_runtime.js")).unwrap());
        assert!(html.contains("function getUiArg("));
        assert!(html.contains("function hasUiFlag("));
        assert!(html.contains("applyBorderStyle("));
        assert!(html.contains("REMOTE"));
        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn p0_remote_srv_rejects_missing_url_or_unknown_auth_signal() {
        let src = r#"
#SRV_api:REMOTE[auth:#S_missing]
#N0:ROOT[0,0,100%,100%,#FFFFFF]{#N1}
#N1:TXT[16,400,#000000]{"Hi"}
"#;
        let prog = parse_program(src).unwrap();
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(!rep.ok);
        let codes: Vec<&str> = rep.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_MISSING_PROP"), "codes: {codes:?}");
        assert!(codes.contains(&"E_UNKNOWN_NODE"), "codes: {codes:?}");
    }

    #[test]
    fn p1_responsive_flex_wrap_txt_ellipsis_and_cmp_dynamic_colors() {
        let src = r##"
#S_dash:map<str,any> = {}
#S_badge_bg:str = "#16A34A"

#CMP_StatusBadge(label:str, accent:str) {
  #N_box:FLEX[dir:v, justify:c, align:c, gap:4, pad:12, bg:{accent}, r:10, w_mobile:100%, w_desktop:48%, h:72]{#N_lbl}
  #N_lbl:TXT[size:14, weight:700, color:#FFFFFF, ellipsis:true]{"{label}"}
}

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#0F172A]{#N_main}
#N_main:FLEX[dir:v, justify:s, align:st, gap:12, scroll:true]{#N_grid, #N_desc, #N_metric}
#N_grid:FLEX[dir_mobile:v, dir_desktop:h, justify:sb, align:st, gap:12, wrap:true, h:180]{#N_b1, #N_b2}
#N_b1:CMP_StatusBadge[label:"Completado", accent:#16A34A]
#N_b2:CMP_StatusBadge[label:"Dinámico", accent:#S_badge_bg]
#N_desc:TXT[size:14, weight:400, color:#CBD5E1, wrap:true]{"Texto largo multilínea que debe envolverse limpiamente tanto en mobile como en desktop sin disparar overflow."}
#N_metric:TXT[size:18, weight:700, color:#FFFFFF]{"Módulos: {#S_dash.total_active_modules}"}
"##;
        let prog = parse_program(src).unwrap();
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok,
            "expected zero P1 diagnostics, got: {:?}",
            rep.diagnostics
        );

        let out_dir = std::env::temp_dir().join(format!(
            "aion_p1_web_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out_dir);
        let res = crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: out_dir.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(res.ok);
        let html = format!("{}\n{}\n{}", fs::read_to_string(out_dir.join("index.html")).unwrap(), fs::read_to_string(out_dir.join("aion_runtime.css")).unwrap(), fs::read_to_string(out_dir.join("aion_runtime.js")).unwrap());
        assert!(html.contains("function resolveColor("));
        assert!(html.contains("function applyTxtStyle("));
        assert!(html.contains("width: 100%; height: 100%; min-height: 100vh;"));
        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn p2_ternary_visible_inp_sel_dark_props_hover_clipboard_and_fmt_date() {
        let src = r##"
#S_has_err:bool = true
#S_pass:str = ""
#S_notes:str = ""
#S_env:str = "prod"
#S_iso:str = "2026-12-04T15:30:00Z"
#S_cmds:list<map<str,any>> = []
#S_hover_x:i32 = 0

#C_badge_color:str = #S_has_err ? "#EF4444" : "#22C55E"
#C_fmt_dt:str = FMT_DATE(#S_iso, "DD/MM/YYYY HH:mm")

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#0F172A]{#N_col}
#N_col:FLEX[dir:v, justify:s, align:st, gap:12, scroll:true]{#N_err_box, #N_pass, #N_notes, #N_env, #N_chart, #N_copy}
#N_err_box:FLEX[dir:h, justify:c, align:c, gap:8, pad:10, bg:#C_badge_color, r:8, h:44, visible:#S_has_err]{#N_err_txt}
#N_err_txt:TXT[size:14, weight:600, color:#FFFFFF]{"Fecha: {#C_fmt_dt}"}
#N_pass:INP[w:100%, h:44, r:8, bg:#1E293B, color:#F8FAFC, placeholder_color:#94A3B8, border:#334155, type:password, bind:#S_pass]{"Contraseña"}
#N_notes:INP[w:100%, h:90, r:8, bg:#1E293B, color:#F8FAFC, border:#334155, multiline:true, bind:#S_notes]{"Respuesta soporte..."}
#N_env:SEL[w:100%, h:44, r:8, bg:#1E293B, color:#F8FAFC, border:#334155, bind:#S_env]{"prod|Producción", "dev|Desarrollo"}
#N_chart:CANVAS[w:320, h:160, bg:#1E293B, bind:#S_cmds] @hover->#S_hover_x=item.x
#N_copy:BTN[w:180, h:44, r:8, bg:#2563EB]{#N_copy_lbl} @tap->CLIPBOARD(#C_fmt_dt) @tap->TOAST("Copiado")
#N_copy_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Copiar fecha"}
"##;
        let prog = parse_program(src).unwrap();
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok,
            "expected zero P2 diagnostics, got: {:?}",
            rep.diagnostics
        );

        let store = aion_runtime_ui::SignalStore::from_program(&prog);
        assert_eq!(
            store.get(&aion_ast::NodeId::new("#C_badge_color")),
            Some(&aion_runtime_ui::SignalValue::Str("#EF4444".to_string()))
        );
        assert_eq!(
            store.get(&aion_ast::NodeId::new("#C_fmt_dt")),
            Some(&aion_runtime_ui::SignalValue::Str("04/12/2026 15:30".to_string()))
        );

        let out_dir = std::env::temp_dir().join(format!(
            "aion_p2_web_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out_dir);
        let res = crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: out_dir.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(res.ok);
        let html = format!("{}\n{}\n{}", fs::read_to_string(out_dir.join("index.html")).unwrap(), fs::read_to_string(out_dir.join("aion_runtime.css")).unwrap(), fs::read_to_string(out_dir.join("aion_runtime.js")).unwrap());
        assert!(html.contains("function aionFmtDate("));
        assert!(html.contains("function aionClipboard("));
        assert!(html.contains("k === 'ternary'"));
        assert!(html.contains("firePt('hover', ev)"));
        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn std_ui_stdlib_full_catalog_check_layout_and_sim() {
        let src = r#"
#USE "aion/ui"

#S_name:str = ""
#S_country:str = "MX"
#S_notif:bool = false
#S_taps:i32 = 0
#S_dialog_open:bool = false

#N_root:ROOT[pad:0, w:100%, h:100%, bg:#F8FAFC]{#N_shell}
#N_shell:FLEX[dir:v, justify:s, align:st, gap:12, scroll:true]{#N_bar, #N_body, #N_dlg}

#N_bar:UiAppBar[title:"UI Kit Demo"]{#N_badge}
#N_badge:UiBadge[label:"v1"]

#N_body:FLEX[dir:v, justify:s, align:st, gap:12, pad:16, scroll:true]{#N_stats, #N_sp, #N_form, #N_chips, #N_actions, #N_tile}
#N_sp:UiSpacer[h:8]

#N_stats:FLEX[dir:h, justify:s, align:c, gap:12, h:88, wrap:true]{#N_stat1}
#N_stat1:UiStatCard[label:"Taps", value:"{#S_taps}"]

#N_form:UiCard[title:"Preferencias", h:290]{#N_tf, #N_dd, #N_sw}
#N_tf:UiTextField[label:"Nombre", placeholder:"Tu nombre", bind:#S_name] @change->#S_taps=#S_taps+1
#N_dd:UiDropdown[label:"País", bind:#S_country]{"MX|México", "CO|Colombia", "ES|España"} @change->#S_taps=#S_taps+1
#N_sw:UiSwitchTile[title:"Notificaciones", subtitle:"Alertas push", bind:#S_notif] @change->#S_taps=#S_taps+1

#N_chips:FLEX[dir:h, justify:s, align:c, gap:8, h:40, wrap:true]{#N_ch1, #N_ch2}
#N_ch1:UiChip[label:"Filtro"] @tap->#S_taps=#S_taps+1
#N_ch2:UiIconChip[icon:"star", label:"Pro"] @tap->#S_taps=#S_taps+1

#N_actions:FLEX[dir:h, justify:s, align:c, gap:8, h:280, wrap:true]{#N_b1, #N_b2, #N_b3, #N_b4, #N_fab}
#N_b1:UiBtn[label:"Guardar"] @tap->#S_taps=#S_taps+1
#N_b2:UiBtnTonal[label:"Secundario"] @tap->#S_taps=#S_taps+1
#N_b3:UiBtnOutlined[label:"Abrir diálogo"] @tap->#S_dialog_open=true
#N_b4:UiIconBtn[icon:"check", label:"Confirmar"] @tap->#S_taps=#S_taps+1
#N_fab:UiFab[] @tap->#S_taps=#S_taps+1

#N_tile:UiListTile[title:"Cuenta", subtitle:"Configuración general"] @tap->#S_taps=#S_taps+1

#N_dlg:UiDialog[open:#S_dialog_open, title:"Confirmación"]{#N_dlg_close}
#N_dlg_close:UiBtn[label:"Cerrar"] @tap->#S_dialog_open=false
"#;

        // 1. Raw parse + format preserves `#USE "aion/ui"` without inlining
        let raw_prog = parse_program(src).expect("raw parse");
        let formatted = aion_ast::format_program(&raw_prog);
        assert!(formatted.contains("#USE \"aion/ui\""));

        // 2. Full stdlib resolution + static check (types + Taffy mobile/desktop layout)
        let prog = parse_program_with_stdlib(src).expect("resolve aion/ui");
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok,
            "expected zero diagnostics for full aion/ui app, got: {:?}",
            rep.diagnostics
        );

        // 3. Headless simulation verifies @tap and @change forwarding through #CMP wrappers
        let sim_args = json!({
            "steps": [
                { "tap": "#N_b1" },
                { "tap": "#N_ch1" },
                { "tap": "#N_fab" },
                { "tap": "#N_b3" },
                { "change": "#N_N_dd__N_sel", "value": "CO" },
                { "change": "#N_N_sw__N_sw", "value": true },
                { "change": "#N_N_tf__N_inp", "value": "Ada" }
            ],
            "assert": {
                "#S_taps": 6,
                "#S_dialog_open": true,
                "#S_country": "CO",
                "#S_notif": true,
                "#S_name": "Ada"
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim failed: {sim_res}");
        assert_eq!(sim_res["ok"], json!(true), "sim result: {sim_res}");
    }

    #[test]
    fn std_fns_sum_where_count_where_clamp_map_get_shadow_and_mcp_sim_schema() {
        let src = r#"
#M_Mov:Mov{id:str, cat:str, monto:f64}
#S_movs:list<#M_Mov> = []
#S_moneda:str = "EUR"
#S_fijos_on:bool = true
#S_fijos:f64 = 120.0

#C_comida:f64 = SUM_WHERE(#S_movs, "monto", "cat", "Comida")
#C_comida_n:i32 = COUNT_WHERE(#S_movs, "cat", "Comida")
#C_simbolo:str = MAP_GET({MXN:"$", EUR:"€", USD:"$"}, #S_moneda, "$")
#C_fijos_ef:f64 = #S_fijos_on ? #S_fijos : 0.0
#C_pct:f64 = CLAMP(MAX(#C_comida, 0.0) / 100.0 * 100.0, 0.0, 100.0)
#C_tope:f64 = MIN(#C_comida, 50.0)

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_card}
#N_card:FLEX[dir:v, justify:s, align:st, gap:10, pad:16, bg:#FFFFFF, r:12, border:#E2E8F0, shadow:md]{#N_txt, #N_add}
#N_txt:TXT[size:16, weight:700, color:#0F172A]{"{#C_simbolo}{#C_comida} ({#C_comida_n})"}
#N_add:BTN[w:180, h:44, r:10, bg:#2563EB, shadow:sm]{#N_add_lbl} @tap->PUSH(#S_movs, {id:"1", cat:"Comida", monto:40.0}) @tap->PUSH(#S_movs, {id:"2", cat:"Ocio", monto:25.0}) @tap->PUSH(#S_movs, {id:"3", cat:"Comida", monto:35.0})
#N_add_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Agregar"}
"#;
        let prog = parse_program(src).expect("parse");
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "expected 0 diagnostics, got: {:?}", rep.diagnostics);

        let sim_args = json!({
            "steps": [
                { "tap": "#N_add" }
            ],
            "assert": {
                "#C_comida": 75.0,
                "#C_comida_n": 2,
                "#C_simbolo": "€",
                "#C_fijos_ef": 120.0,
                "#C_pct": 75.0,
                "#C_tope": 50.0
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim failed: {sim_res}");
        assert_eq!(sim_res["ok"], json!(true));

        // Verify invalid shadow value is rejected statically
        let bad_shadow = r#"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_card}
#N_card:FLEX[dir:v, justify:s, align:st, gap:8, shadow:huge]{}
"#;
        let bad_prog = parse_program(bad_shadow).unwrap();
        let bad_rep = check_program(&bad_prog, &reg);
        assert!(!bad_rep.ok);
        assert!(bad_rep.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH"));

        // Verify MCP `aion_sim` schema declares `steps.items`
        let tools_req = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{}}\n";
        let mut out_buf = Vec::new();
        crate::mcp::serve_mcp_stdio(std::io::Cursor::new(tools_req.as_bytes()), &mut out_buf, &reg)
            .unwrap();
        let tools_resp = String::from_utf8(out_buf).unwrap();
        let tools_val: Value = serde_json::from_str(tools_resp.trim()).unwrap();
        let sim_tool = tools_val["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "aion_sim")
            .unwrap();
        assert_eq!(
            sim_tool["inputSchema"]["properties"]["steps"]["items"]["type"],
            json!("object")
        );

        // Verify Web bundle expands #CMP / #USE "aion/ui", initializes #C_* in signals,
        // and emits recomputeComputedSignals + block/RUN action support in index.html
        let ui_src = r#"
#USE "aion/ui"
#S_count:i32 = 2
#C_double:i32 = #S_count * 2
#ACT_inc { #S_count = #S_count + 1; TOAST("OK") }
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:v, justify:s, align:st, gap:12]{#N_stat, #N_btn}
#N_stat:UiStatCard[label:"Doble", value:"{#C_double}"]
#N_btn:UiBtn[label:"Sumar"] @tap->RUN(#ACT_inc)
"#;
        let ui_prog = parse_program_with_stdlib(ui_src).unwrap();
        let out_dir = std::env::temp_dir().join(format!(
            "aion_web_cmp_c_act_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out_dir);
        let res = crate::web_build::build_web_bundle(
            &ui_prog,
            &crate::web_build::WebBuildOptions {
                out_dir: out_dir.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(res.ok);
        let bundle_json: Value =
            serde_json::from_str(&fs::read_to_string(out_dir.join("aion_bundle.json")).unwrap())
                .unwrap();
        // #CMP nodes must be expanded (zero raw UiStatCard/UiBtn widgets in bundle)
        let nodes = bundle_json["program"]["nodes"].as_array().unwrap();
        assert!(
            !nodes.iter().any(|n| n["kind"]["node_type"] == "component"),
            "bundle must not contain unexpanded #CMP definitions"
        );
        assert!(
            !nodes.iter().any(|n| n["kind"]["widget"] == "UiStatCard"),
            "bundle must not contain unexpanded UiStatCard instance"
        );
        // Initial #C_double value must be populated in bundle.signals
        assert_eq!(bundle_json["signals"]["#C_double"], json!(4));
        // Generated index.html must support recomputeComputedSignals, block, and RUN
        let html = format!("{}\n{}\n{}", fs::read_to_string(out_dir.join("index.html")).unwrap(), fs::read_to_string(out_dir.join("aion_runtime.css")).unwrap(), fs::read_to_string(out_dir.join("aion_runtime.js")).unwrap());
        assert!(html.contains("function recomputeComputedSignals()"));
        assert!(html.contains("const computedGraph = {"));
        assert!(html.contains("function markDirtyPersist("));
        assert!(html.contains("function flushPersisted()"));
        assert!(html.contains("const rowCache = new Map();"));
        assert!(html.contains("selOptionsCache"));
        assert!(html.contains("focusSnapshot"));
        assert!(html.contains("debounce_ms"));
        assert!(html.contains("act.action_kind === 'block'"));
        assert!(html.contains("act.name === 'RUN'"));
        assert!(html.contains("cn === 'FILTER_CONTAINS'"));
        assert!(html.contains("cn === 'SORT_BY'"));
        let _ = fs::remove_dir_all(&out_dir);

        // Verify FILTER, FILTER_CONTAINS, SORT_BY, ABS/FLOOR/CEIL, TO_*, and UI text parity (TRIM/LOWER/UPPER/LEN/CONTAINS)
        let util_src = r#"
#M_Item:Item{title:str, cat:str, price:f64}
#S_items:list<#M_Item> = []
#S_query:str = "  café  "
#S_num_str:str = "42.7"
#C_clean_q:str = LOWER(TRIM(#S_query))
#C_upper_q:str = UPPER(TRIM(#S_query))
#C_has_q:bool = LEN(TRIM(#S_query)) > 0 && CONTAINS(#C_clean_q, "caf")
#C_filtered:list<#M_Item> = FILTER(#S_items, "cat", "Food")
#C_searched:list<#M_Item> = FILTER_CONTAINS(#S_items, "title", #S_query)
#C_sorted:list<#M_Item> = SORT_BY(#C_filtered, "price", "desc")
#C_filtered_n:i32 = COUNT(#C_filtered)
#C_searched_n:i32 = COUNT(#C_searched)
#C_abs:f64 = ABS(-15.5)
#C_floor:f64 = FLOOR(42.7)
#C_ceil:f64 = CEIL(42.1)
#C_int:i32 = TO_INT(#S_num_str)
#C_flt:f64 = TO_FLOAT(#S_num_str)
#C_str:str = TO_STR(#C_int)

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:v, justify:s, align:st, gap:8]{#N_lbl, #N_add}
#N_lbl:TXT[size:14, weight:600, color:#0F172A]{"{#C_upper_q} {#C_str}"}
#N_add:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_add_t} @tap->PUSH(#S_items, {title:"Café Latte", cat:"Food", price:4.5}) @tap->PUSH(#S_items, {title:"Libro", cat:"Books", price:20.0}) @tap->PUSH(#S_items, {title:"Té Verde", cat:"Food", price:9.0})
#N_add_t:TXT[size:14, weight:600, color:#FFFFFF]{"Cargar"}
"#;
        let util_prog = parse_program(util_src).expect("parse util_src");
        let util_rep = check_program(&util_prog, &reg);
        assert!(util_rep.ok, "expected 0 diagnostics, got: {:?}", util_rep.diagnostics);
        let util_sim = json!({
            "steps": [{ "tap": "#N_add" }],
            "assert": {
                "#C_clean_q": "café",
                "#C_upper_q": "CAFÉ",
                "#C_has_q": true,
                "#C_filtered_n": 2,
                "#C_searched_n": 1,
                "#C_abs": 15.5,
                "#C_floor": 42.0,
                "#C_ceil": 43.0,
                "#C_int": 42,
                "#C_flt": 42.7,
                "#C_str": "42"
            }
        });
        let (u_res, u_err) = crate::sim::run_sim(&util_prog, &util_sim).expect("sim ok");
        assert!(!u_err, "util sim failed: {u_res}");
        assert_eq!(u_res["ok"], json!(true));
        // Verify SORT_BY desc put 9.0 before 4.5
        let sorted_arr = u_res["signals"]["#C_sorted"].as_array().unwrap();
        assert_eq!(sorted_arr[0]["price"], json!(9.0));
        assert_eq!(sorted_arr[1]["price"], json!(4.5));
    }

    #[test]
    fn client_sqlite_works_in_checker_sim_android_and_ios() {
        let src = r#"
#EXT:db = "aion/sqlite@1.0"
#USE "aion/ui"

#M_Mov:Mov{id:i32, cat:str, monto:f64}
#S_movs:list<#M_Mov> = []
#S_cat:str = "Comida"
#S_monto:f64 = 45.5
#C_total:f64 = SUM(#S_movs, "monto")
#C_count:i32 = COUNT(#S_movs)

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col} @init->{ db.open("budget.db"); db.exec("CREATE TABLE IF NOT EXISTS movs (id INTEGER PRIMARY KEY AUTOINCREMENT, cat TEXT, monto REAL)", []); #S_movs = db.query("SELECT id, cat, monto FROM movs ORDER BY id DESC", []) }
#N_col:FLEX[dir:v, justify:s, align:st, gap:12]{#N_lbl, #N_add, #N_del}
#N_lbl:TXT[size:16, weight:700, color:#0F172A]{"Total: {#C_total} ({#C_count})"}
#N_add:UiBtn[label:"Guardar"] @tap->{ db.exec("INSERT INTO movs (cat, monto) VALUES (?, ?)", [#S_cat, #S_monto]); #S_movs = db.query("SELECT id, cat, monto FROM movs ORDER BY id DESC", []) }
#N_del:UiBtnOutlined[label:"Limpiar"] @tap->{ db.exec("DELETE FROM movs WHERE cat = ?", ["Comida"]); #S_movs = db.query("SELECT id, cat, monto FROM movs ORDER BY id DESC", []) }
"#;
        let prog = parse_program_with_stdlib(src).expect("parse client sqlite app");
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "expected 0 diagnostics, got: {:?}", rep.diagnostics);

        // 1. Live in-memory SQLite execution inside aion_sim
        let sim_args = json!({
            "steps": [
                { "event": "init" },
                { "tap": "#N_add" },
                { "set": "#S_monto", "value": 54.5 },
                { "tap": "#N_add" }
            ],
            "assert": {
                "#C_count": 2,
                "#C_total": 100.0
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim failed: {sim_res}");
        assert_eq!(sim_res["ok"], json!(true));

        // 2. Verify DELETE also updates queried rows
        let sim_del = json!({
            "steps": [
                { "event": "init" },
                { "tap": "#N_add" },
                { "tap": "#N_del" }
            ],
            "assert": {
                "#C_count": 0,
                "#C_total": 0.0
            }
        });
        let (del_res, del_err) = crate::sim::run_sim(&prog, &sim_del).expect("sim del ok");
        assert!(!del_err, "sim del failed: {del_res}");
        assert_eq!(del_res["ok"], json!(true));

        // 3. Verify Android native SQLiteDatabase runtime generation
        let android_dir = std::env::temp_dir().join(format!(
            "aion_android_sqlite_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&android_dir);
        let a_res = crate::android::build_android_aab(
            &prog,
            &crate::android::AndroidBuildOptions {
                out_dir: android_dir.clone(),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(a_res.ok);
        let main_java = fs::read_to_string(
            android_dir.join("app/src/main/java/com/aion/app/MainActivity.java"),
        )
        .unwrap();
        assert!(main_java.contains("import android.database.sqlite.SQLiteDatabase;"));
        assert!(main_java.contains("private Object invokeSqlite("));
        let _ = fs::remove_dir_all(&android_dir);

        // 4. Verify iOS native SQLite3 SwiftUI runtime generation
        let ios_dir = std::env::temp_dir().join(format!(
            "aion_ios_sqlite_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&ios_dir);
        let i_res = crate::ios::build_ios_app(
            &prog,
            &crate::ios::IosBuildOptions {
                out_dir: ios_dir.clone(),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(i_res.ok);
        let swift_app =
            fs::read_to_string(ios_dir.join("AionApp/AionApp.swift")).unwrap();
        assert!(swift_app.contains("import SQLite3"));
        assert!(swift_app.contains("private func invokeSqlite("));
        let _ = fs::remove_dir_all(&ios_dir);
    }

    #[test]
    fn android_and_ios_parity_with_web_and_aion_ui_stdlib() {
        let src = r##"
#USE "aion/ui"
#M_Gasto:Gasto{id:str, cat:str, monto:f64}

#S_presupuesto:f64 = 1000.0
#S_moneda:str = "MXN"
#S_bloqueado:bool = false
#S_modal_open:bool = false
#S_gastos:list<#M_Gasto> = [{id:"g1", cat:"comida", monto:250.0}]

#C_gastado:f64 = SUM(#S_gastos, "monto")
#C_disponible:f64 = #S_presupuesto - #C_gastado
#C_simbolo:str = #S_moneda == "MXN" ? "$" : "US$"
#C_alerta:bool = !#S_bloqueado && #C_disponible < 300.0
#C_status_color:str = #C_alerta ? "#DC2626" : "#16A34A"

#ACT_reset {
  #S_gastos = [];
  #S_modal_open = false;
  #S_bloqueado = false
}

#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:#F8FAFC]{#N_shell}
#N_shell:FLEX[dir:col, justify:start, align:stretch, gap:12, scroll:true]{#N_bar, #N_body, #N_dlg}
#N_bar:UiAppBar[title:"Finanzas {#C_simbolo}"]{#N_badge}
#N_badge:UiBadge[label:"Activo", bg:#C_status_color, color:#FFFFFF]
#N_body:FLEX[dir:col, justify:start, align:stretch, gap:12, pad:16, scroll:true]{#N_stats, #N_warn_box, #N_card}
#N_stats:FLEX[dir:row, justify:start, align:center, gap:12, h:88, wrap:true]{#N_stat_disp}
#N_stat_disp:UiStatCard[label:"Disponible", value:"{#C_simbolo}{#C_disponible}", accent:#C_status_color]
#N_warn_box:FLEX[dir:row, justify:center, align:center, gap:8, pad:10, bg:#FEE2E2, border:#C_status_color, r:10, h:44, visible:#C_alerta]{#N_warn_txt}
#N_warn_txt:TXT[size:13, weight:600, color:#C_status_color]{"Saldo bajo"}
#N_card:UiCard[title:"Acciones", h:220]{#N_btn_add, #N_btn_reset}
#N_btn_add:UiBtn[label:"Gastar 600", bg:#C_status_color] @tap if !#S_bloqueado -> { PUSH(#S_gastos, {id:"g2", cat:"comida", monto:600.0}); #S_modal_open = true }
#N_btn_reset:UiBtnOutlined[label:"Reiniciar"] @tap -> RUN(#ACT_reset)
#N_dlg:UiDialog[open:#S_modal_open, title:"Confirmado"]{#N_dlg_ok}
#N_dlg_ok:UiBtn[label:"Cerrar"] @tap -> #S_modal_open = false
"##;
        let prog = parse_program_with_stdlib(src).expect("parse aion/ui parity app");
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "check failed: {}", rep.to_json_pretty().unwrap());
        assert_eq!(rep.warning_count, 0, "expected 0 warnings: {}", rep.to_json_pretty().unwrap());

        // Verify headless simulation of all 6 features
        let sim_args = json!({
            "steps": [
                { "tap": "#N_btn_add" }
            ],
            "assert": {
                "#C_gastado": 850.0,
                "#C_disponible": 150.0,
                "#C_alerta": true,
                "#C_status_color": "#DC2626",
                "#S_modal_open": true
            }
        });
        let (sim_res, sim_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim add");
        assert!(!sim_err, "sim add failed: {sim_res}");

        let sim_reset = json!({
            "steps": [
                { "tap": "#N_btn_add" },
                { "tap": "#N_btn_reset" }
            ],
            "assert": {
                "#C_gastado": 0.0,
                "#C_disponible": 1000.0,
                "#C_alerta": false,
                "#C_status_color": "#16A34A",
                "#S_modal_open": false
            }
        });
        let (rst_res, rst_err) = crate::sim::run_sim(&prog, &sim_reset).expect("sim reset");
        assert!(!rst_err, "sim reset failed: {rst_res}");

        // Generate Android project and verify all 6 parity mechanisms in bundle + MainActivity.java
        let android_dir = std::env::temp_dir().join(format!(
            "aion_android_parity_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&android_dir);
        let a_res = crate::android::build_android_aab(
            &prog,
            &crate::android::AndroidBuildOptions {
                out_dir: android_dir.clone(),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(a_res.ok);
        let a_bundle: Value = serde_json::from_str(
            &fs::read_to_string(&a_res.bundle_json_path).unwrap(),
        )
        .unwrap();
        assert_eq!(a_bundle["signals"]["#C_disponible"], json!(750.0));
        assert_eq!(a_bundle["signals"]["#C_status_color"], json!("#16A34A"));
        let main_java = fs::read_to_string(
            android_dir.join("app/src/main/java/com/aion/app/MainActivity.java"),
        )
        .unwrap();
        for needle in [
            "private void recomputeComputedSignals()",
            "private void expandActionList(",
            "private void runActionChain(",
            "if (\"ternary\".equals(k))",
            "if (\"not\".equals(k))",
            "private boolean isSingleNodeVisibleProp(",
            "private String resolveColor(",
            "private static JSONObject getUiArgObj(",
            "private float effectiveElevationDp(",
        ] {
            assert!(main_java.contains(needle), "MainActivity.java missing `{needle}`");
        }
        let _ = fs::remove_dir_all(&android_dir);

        // Generate iOS project and verify all 6 parity mechanisms in bundle + AionApp.swift
        let ios_dir = std::env::temp_dir().join(format!(
            "aion_ios_parity_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&ios_dir);
        let i_res = crate::ios::build_ios_app(
            &prog,
            &crate::ios::IosBuildOptions {
                out_dir: ios_dir.clone(),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(i_res.ok);
        let i_bundle: Value = serde_json::from_str(
            &fs::read_to_string(&i_res.bundle_json_path).unwrap(),
        )
        .unwrap();
        assert_eq!(i_bundle["signals"]["#C_disponible"], json!(750.0));
        assert_eq!(i_bundle["signals"]["#C_status_color"], json!("#16A34A"));
        let swift_app = fs::read_to_string(ios_dir.join("AionApp/AionApp.swift")).unwrap();
        for needle in [
            "func recomputeComputedSignals()",
            "private func expandActionList(",
            "private func runActionChain(",
            "case \"ternary\":",
            "case \"not\":",
            "func isSingleNodeVisibleProp(",
            "func resolveColor(",
            "func uiArgObj(",
            "case \"FLEX\":",
            "func aionShadow(",
        ] {
            assert!(swift_app.contains(needle), "AionApp.swift missing `{needle}`");
        }
        let _ = fs::remove_dir_all(&ios_dir);
    }

    #[test]
    fn auto_fix_converges_multiple_deterministic_errors_to_clean_program() {
        let reg = ExtRegistry::new();
        let broken = r##"
#CFG:ENV{PORT}
#SRV_api:REMOTE[url:"https://api.example.com"]
#API_ping:#SRV_api.GET["/ping"] OUT{ok:bool}
#FN_count() -> i32 {
  let n = 1
  n = n + 1
  let s = CFG.API_SECRET
  n -> RET
}
#S_ok:bool = false
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_card}
#N_card:FLEX[dir:col, background:#FFFFFF, gap:12, pad:12, r:10]{#N_ico, #N_btn}
#N_ico:ICON[size:24, color:#0F172A]{"serach"}
#N_btn:BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->CALL(#API_ping, {})=>#S_ok=res.ok
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Ping"}
"##;
        let res = crate::mcp::auto_fix_source(broken, None, &reg);
        assert!(
            res.applied_fixes >= 5,
            "expected at least 5 deterministic fixes, got: {}",
            res.applied_fixes
        );
        assert!(
            res.report.ok && res.report.error_count == 0,
            "expected auto_fix to converge to 0 errors, got: {:?}",
            res.report.diagnostics
        );
        let fixed = res.formatted_source.expect("formatted_source");
        assert!(fixed.contains("API_SECRET"), "got:\n{fixed}");
        assert!(fixed.contains("let mut n"), "got:\n{fixed}");
        assert!(fixed.contains("bg:#FFFFFF"), "got:\n{fixed}");
        assert!(fixed.contains("\"search\""), "got:\n{fixed}");
        assert!(fixed.contains("@err->TOAST"), "got:\n{fixed}");
    }

    #[test]
    fn docs_and_spec_stay_in_sync_with_compiler() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert!(root.join("schema.json").exists(), "schema.json must exist at repo root");
        assert!(!root.join("scehma.json").exists(), "obsolete typo scehma.json must not exist");
        assert!(!root.join("arquitecture.md").exists(), "obsolete draft arquitecture.md must not exist");

        let arch = fs::read_to_string(root.join("ARCHITECTURE.md")).expect("read ARCHITECTURE.md");
        // SKILL.md uses progressive disclosure: details live in `references/*.md`, so doc-sync
        // checks run against the router plus all of its references.
        let skill_dir = root.join(".agents/skills/aion-language");
        let mut skill = fs::read_to_string(skill_dir.join("SKILL.md")).expect("read SKILL.md");
        let mut ref_paths: Vec<_> = fs::read_dir(skill_dir.join("references"))
            .expect("read references dir")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().map(|x| x == "md").unwrap_or(false))
            .collect();
        ref_paths.sort();
        for p in ref_paths {
            skill.push('\n');
            skill.push_str(&fs::read_to_string(&p).expect("read skill reference"));
        }
        let readme_es = fs::read_to_string(root.join("README.md")).expect("read README.md");
        let readme_en = fs::read_to_string(root.join("README.en.md")).expect("read README.en.md");
        let schema_json = fs::read_to_string(root.join("schema.json")).expect("read schema.json");

        // All 16 frozen base primitives must be documented in both ARCHITECTURE.md and SKILL.md
        for w in aion_ast::spec::BASE_UI_WIDGETS {
            assert!(
                arch.contains(w.name),
                "ARCHITECTURE.md missing base primitive `{}`",
                w.name
            );
            assert!(
                skill.contains(w.name),
                "SKILL.md missing base primitive `{}`",
                w.name
            );
        }

        // All registered MCP tools must be documented in SKILL.md, README.md, and README.en.md
        let reg = ExtRegistry::new();
        let tools_req = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{}}\n";
        let mut out_buf = Vec::new();
        crate::mcp::serve_mcp_stdio(
            std::io::Cursor::new(tools_req.as_bytes()),
            &mut out_buf,
            &reg,
        )
        .expect("tools/list response");
        let list_resp: Value =
            serde_json::from_str(String::from_utf8(out_buf).unwrap().trim()).unwrap();
        let tools = list_resp["result"]["tools"]
            .as_array()
            .expect("tools array");
        for t in tools {
            let name = t["name"].as_str().expect("tool name");
            assert!(
                skill.contains(name),
                "SKILL.md missing registered MCP tool `{name}`"
            );
            assert!(
                readme_es.contains(name),
                "README.md missing registered MCP tool `{name}`"
            );
            assert!(
                readme_en.contains(name),
                "README.en.md missing registered MCP tool `{name}`"
            );
        }

        // ABI schema.json must stay in sync with ExtCapability::Hw and ExtFnSig::rt_safe
        assert!(
            schema_json.contains("\"hw\"") && schema_json.contains("\"rt_safe\""),
            "schema.json must include `hw` capability and `rt_safe` function property"
        );

        // aion_spec must include pointer hover, infinite-scroll, and list reorder events
        let spec_str = aion_ast::spec::build_spec_json(env!("CARGO_PKG_VERSION")).to_string();
        assert!(
            spec_str.contains("@hover") && spec_str.contains("@end_reached") && spec_str.contains("@reorder"),
            "aion_spec must document @hover, @end_reached, and @reorder"
        );
        assert!(
            spec_str.contains("reorderable") && spec_str.contains("drag_handle"),
            "aion_spec must document LIST reorderable and drag_handle props"
        );

        // Regression guards against previously fixed doc drift
        assert!(
            !arch.contains("persistencia local automática"),
            "ARCHITECTURE.md must document opt-in @persist, not automatic persistence"
        );
        assert!(
            skill.contains("13-scenario") && !skill.contains("12-scenario"),
            "SKILL.md (or its references) must reflect the 13 conformance scenarios"
        );
        assert!(
            skill.contains("UPDATE_WHERE") && skill.contains("REMOVE_WHERE"),
            "SKILL.md must document UPDATE_WHERE and REMOVE_WHERE"
        );
    }

    #[test]
    fn list_reorderable_web_runtime_and_simulator() {
        // Verify single-source web runtime emits drag-and-drop reorder assets
        let js = crate::web_build::build_runtime_js(false, "1.0.0", "1.0.0", false);
        let js_rel = crate::web_build::build_runtime_js(false, "1.0.0", "1.0.0", true);
        let css = crate::web_build::web_runtime_core_css();
        for needle in [
            "createDragHandle",
            "wrapReorderRow",
            "attachListReorder",
            "aion-drag-handle",
            "aion-reorder-row",
            "aion-drop-indicator",
            "aion-drag-ghost",
            "reorderable",
            "drag_handle",
            "autoScrollTick",
            "LONG_PRESS_MS",
            "commitReorder",
        ] {
            assert!(js.contains(needle), "aion_runtime.js missing `{needle}`");
            assert!(js_rel.contains(needle), "minified aion_runtime.js missing `{needle}`");
        }
        assert!(css.contains(".aion-drag-handle") && css.contains("touch-action: none"));
        assert!(css.contains(".aion-drop-indicator") && css.contains(".aion-reorder-row"));
        // Regression guard: MODAL must never be placed inside a flowParent (must mount as fixed overlay on stage)
        assert!(
            js.contains("const flowParent = (ui.widget !== 'MODAL' && parentMap[id] && flowContainers.has(parentMap[id]) && elMap[parentMap[id]]) ? parentMap[id] : null;"),
            "MODAL must be excluded from flowParent so it mounts with position:fixed on stage"
        );
        // Regression guard: SEL popover option rows must not shrink vertically inside flex-column listbox
        assert!(
            js.contains("flex-shrink:0;min-height:32px;line-height:1.35;padding:7px 10px;"),
            "SEL popover option rows must include flex-shrink:0 so listBox scrolls instead of squashing options"
        );
        // Regression guard: sync global --aion-focus-ring CSS variable from theme.accent
        assert!(
            js.contains("function syncThemeCssVars()")
                && js.contains("resolveThemeTokenColor('accent')")
                && js.contains("rootStyle.setProperty('--aion-focus-ring', accent)"),
            "runtime must sync --aion-focus-ring on documentElement from theme.accent"
        );
        // Regression guard: styled theme-aware tooltips across static and dynamic LIST nodes
        for needle in [
            "function applyTooltip(",
            "function showAionTooltip(",
            "function ensureTooltipController()",
            "data-aion-tooltip",
            "data-aion-tooltip-tpl",
            "data-aion-tooltip-sig",
            "--aion-tooltip-bg",
            "--aion-tooltip-fg",
            "aion-tooltip-bottom",
            "aion-tooltip-top",
            "focusin",
            "pointerover",
            "applyTooltip(el, ui, null)",
            "applyTooltip(el, ui, itemCtx)",
            "applyTooltip(btn, ui, itemCtx)",
            "applyTooltip(div, ui, itemCtx)",
        ] {
            assert!(js.contains(needle), "aion_runtime.js missing tooltip `{needle}`");
        }
        assert!(css.contains(".aion-tooltip") && css.contains("var(--aion-tooltip-bg"));

        // 1) Auto-reorder mutates bind:#S_tasks when no @reorder handler is present
        let auto_src = r##"
#M_Task:Task{id:str, title:str}
#S_tasks:list<#M_Task> = [{id:"1", title:"A"}, {id:"2", title:"B"}, {id:"3", title:"C"}]
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:8, bind:#S_tasks, reorderable:true, h:300]{#N_row}
#N_row:TXT[size:14, weight:500, color:#0F172A]{"{item.title}"}
"##;
        let auto_prog = parse_program(auto_src).expect("parse auto reorder");
        let (auto_res, auto_err) = crate::sim::run_sim(
            &auto_prog,
            &serde_json::json!({
                "steps": [
                    { "reorder": "#N_list", "from": 0, "to": 2 }
                ],
                "assert": {
                    "text:#N_row[0]": "B",
                    "text:#N_row[1]": "C",
                    "text:#N_row[2]": "A"
                }
            }),
        )
        .expect("sim auto reorder");
        assert!(!auto_err && auto_res["ok"] == true, "auto reorder simulation failed: {auto_res:?}");

        // 2) Explicit @reorder handler receives from, to, item, and index locals
        let ev_src = r##"
#M_Task:Task{id:str, title:str}
#S_tasks:list<#M_Task> = [{id:"1", title:"A"}, {id:"2", title:"B"}, {id:"3", title:"C"}]
#S_log:str = ""
#ACT_log(from:i32, to:i32) { #S_log = TO_STR(from) + "->" + TO_STR(to) }
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:8, bind:#S_tasks, reorderable:true, drag_handle:true, h:300]{#N_row} @reorder->RUN(#ACT_log, from, to)
#N_row:TXT[size:14, weight:500, color:#0F172A]{"{item.title}"}
"##;
        let ev_prog = parse_program(ev_src).expect("parse event reorder");
        let (ev_res, ev_err) = crate::sim::run_sim(
            &ev_prog,
            &serde_json::json!({
                "steps": [
                    { "reorder": "#N_list", "from": 2, "to": 0 }
                ],
                "assert": {
                    "#S_log": "2->0",
                    "text:#N_row[0]": "A"
                }
            }),
        )
        .expect("sim event reorder");
        assert!(!ev_err && ev_res["ok"] == true, "@reorder handler simulation failed: {ev_res:?}");
    }

    #[test]
    fn client_firebase_ext_checks_and_simulates_success_and_err_with_ext_mocks() {
        let src = r#"
#EXT:auth = "aion/firebase-auth@2.1"
#EXT:db = "aion/firestore@1.0"

#S_email:str = "user@example.com"
#S_pass:str = "secret123" @sensitive
#S_api_key:str = "AIzaSyDemoKey" @sensitive
#S_sess:map<str, any> = {}
#S_uid:str = "" @persist
#S_profile:map<str, any> = {}

#ACT_login {
  #S_sess = auth.sign_in_email(#S_email, #S_pass, #S_api_key);
  #S_uid = #S_sess.uid;
  #S_profile = db.get_doc("demo-proj", "users", #S_uid);
  NAV(#N_home)
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_router}
#N_router:ROUTER[initial:#N_login]{#N_login, #N_home}
#N_login:FLEX[dir:col, gap:12]{#N_btn_login}
#N_btn_login:BTN[w:180, h:44, r:8, bg:#2563EB]{#N_lbl_login} @tap->RUN(#ACT_login) @err->TOAST("Auth failed")
#N_lbl_login:TXT[size:14, weight:600, color:#FFFFFF]{"Entrar"}
#N_home:FLEX[dir:col, gap:12]{#N_lbl_home}
#N_lbl_home:TXT[size:16, weight:600, color:#0F172A]{"Hola {#S_uid}"}
"#;

        let reg = build_registry(None).unwrap();
        let prog = parse_program_with_stdlib(src).expect("parse firebase client app");
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "expected check ok, got: {:?}", rep.diagnostics);

        // 1. Happy path with queued ext_mocks
        let sim_ok = crate::sim::run_sim(
            &prog,
            &json!({
                "ext_mocks": {
                    "auth.sign_in_email": [
                        { "uid": "uid_42", "email": "user@example.com", "id_token": "tok_1", "refresh_token": "ref_1", "expires_in": 3600 }
                    ],
                    "db.get_doc": { "name": "Luis", "plan": "pro" }
                },
                "steps": [
                    { "tap": "#N_btn_login" }
                ],
                "assert": {
                    "#S_uid": "uid_42",
                    "active_route": "#N_home",
                    "toasts_count": 0
                }
            }),
        )
        .expect("sim_ok should run");
        assert!(sim_ok.0["ok"].as_bool().unwrap(), "sim_ok failed: {}", sim_ok.0);
        assert_eq!(sim_ok.0["ext_calls"].as_array().unwrap().len(), 2);

        // 2. Error path triggers @err handler and aborts NAV(#N_home)
        let sim_err = crate::sim::run_sim(
            &prog,
            &json!({
                "ext_mocks": {
                    "auth.sign_in_email": { "$err": "invalid_credentials" }
                },
                "steps": [
                    { "tap": "#N_btn_login" }
                ],
                "assert": {
                    "#S_uid": "",
                    "active_route": "#N_login",
                    "toasts_count": 1
                }
            }),
        )
        .expect("sim_err should handle @err");
        assert!(sim_err.0["ok"].as_bool().unwrap(), "sim_err failed: {}", sim_err.0);
        assert_eq!(sim_err.0["toasts"][0], "Auth failed");
    }

    #[test]
    fn hybrid_client_ext_generates_web_android_and_ios_bundles_end_to_end() {
        let tmp = std::env::temp_dir().join(format!(
            "aion_hybrid_ext_e2e_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let plugin_src = tmp.join("plugin_src");
        let ext_root = tmp.join(".aion/ext");
        fs::create_dir_all(plugin_src.join("web")).unwrap();
        fs::create_dir_all(plugin_src.join("android")).unwrap();
        fs::create_dir_all(plugin_src.join("ios")).unwrap();

        let manifest_json = r#"{
            "abi": 1,
            "id": "aion/fb-hybrid-demo",
            "ver": "1.0.0",
            "caps": ["net", "env"],
            "types": {
                "Session": { "uid": "str", "token": "str" }
            },
            "errs": ["invalid_credentials", "network_error"],
            "fns": {
                "sign_in": {
                    "args": [
                        { "n": "email", "t": "str" },
                        { "n": "password", "t": "str" }
                    ],
                    "ret": "@Session",
                    "async": true,
                    "errs": ["invalid_credentials"],
                    "scope": ["client", "server"]
                },
                "verify_admin": {
                    "args": [{ "n": "token", "t": "str" }],
                    "ret": "bool",
                    "async": true,
                    "errs": [],
                    "scope": ["server"]
                }
            },
            "web": {
                "dependencies": { "firebase": "^11.0.0" },
                "sources": ["web/fb_auth.js"],
                "entry": "web/fb_auth.js",
                "client_wasm": true
            },
            "android": {
                "min_sdk": 24,
                "dependencies": ["com.google.firebase:firebase-auth:23.1.0"],
                "gradle_plugins": ["com.google.gms.google-services"],
                "config_files": ["google-services.json"],
                "sources": ["android/AionFbAuthService.java"],
                "service_classes": { "default": "dev.aion.ext.fb.AionFbAuthService" }
            },
            "ios": {
                "min_ios": "15.0",
                "spm_packages": [
                    {
                        "url": "https://github.com/firebase/firebase-ios-sdk.git",
                        "version": "11.0.0",
                        "products": ["FirebaseAuth"]
                    }
                ],
                "sources": ["ios/AionFbAuthService.swift"],
                "resources": ["ios/GoogleService-Info.plist"],
                "service_classes": { "default": "AionFbAuthService" }
            }
        }"#;
        fs::write(plugin_src.join("manifest.json"), manifest_json).unwrap();
        fs::write(
            plugin_src.join("web/fb_auth.js"),
            "export async function sign_in(email, password) { return { uid: 'u1', token: 't1' }; }\n",
        )
        .unwrap();
        fs::write(
            plugin_src.join("android/AionFbAuthService.java"),
            "package dev.aion.ext.fb;\nimport dev.aion.ext.AionExtHost;\nimport org.json.*;\npublic class AionFbAuthService {\n  public static Object invoke(AionExtHost host, String method, JSONArray args) throws Exception { return new JSONObject(); }\n}\n",
        )
        .unwrap();
        fs::write(
            plugin_src.join("ios/AionFbAuthService.swift"),
            "import Foundation\nfinal class AionFbAuthService: AionExtService {\n  static func invoke(method: String, args: [Any], clientEnv: [String: String], completion: @escaping (Result<Any, Error>) -> Void) { completion(.success([:])) }\n}\n",
        )
        .unwrap();
        fs::write(
            plugin_src.join("ios/GoogleService-Info.plist"),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict/></plist>\n",
        )
        .unwrap();

        let install_res = cmd_ext_install(&plugin_src, &ext_root).unwrap();
        assert_eq!(install_res["ok"], true);

        let src = r#"
#EXT:auth = "aion/fb-hybrid-demo@1.0"

#S_email:str = "demo@aion.dev"
#S_pass:str = "pass1234" @sensitive
#S_sess:map<str, any> = {}
#S_err_msg:str = ""

#ACT_login {
  #S_sess = auth.sign_in(#S_email, #S_pass);
  NAV(#N_home)
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_router}
#N_router:ROUTER[initial:#N_login]{#N_login, #N_home}
#N_login:FLEX[dir:col, gap:12]{#N_btn}
#N_btn:BTN[w:180, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->RUN(#ACT_login) @err->#S_err_msg="Login error"
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Entrar"}
#N_home:FLEX[dir:col, gap:12]{#N_ok}
#N_ok:TXT[size:16, weight:600, color:#0F172A]{"Bienvenido"}
"#;

        let reg = build_registry_with_ext_dir(None, Some(&ext_root)).unwrap();
        let prog = parse_program_with_stdlib(src).expect("parse hybrid app");
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "expected check ok, got: {:?}", rep.diagnostics);

        // Parse [client_env] in aion.toml
        let meta = crate::web_build::ProjectMeta::parse_toml_str(
            "[project]\nname = \"Demo\"\n[client_env]\nFIREBASE_PROJECT_ID = \"demo-123\"\n",
        );
        assert_eq!(
            meta.client_env.get("FIREBASE_PROJECT_ID").map(String::as_str),
            Some("demo-123")
        );

        // 1. Web build
        let web_out = tmp.join("build/web");
        let web_res = crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: web_out.clone(),
                ext_dir: Some(ext_root.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(web_res.ok);
        assert!(web_out.join("ext/aion/fb-hybrid-demo/1.0.0/web/fb_auth.js").is_file());
        let web_bundle: Value =
            serde_json::from_str(&fs::read_to_string(web_out.join("aion_bundle.json")).unwrap())
                .unwrap();
        assert_eq!(
            web_bundle["extPlugins"]["auth"]["entry"],
            "ext/aion/fb-hybrid-demo/1.0.0/web/fb_auth.js"
        );
        let web_html = format!("{}\n{}\n{}", fs::read_to_string(web_out.join("index.html")).unwrap(), fs::read_to_string(web_out.join("aion_runtime.css")).unwrap(), fs::read_to_string(web_out.join("aion_runtime.js")).unwrap());
        assert!(web_html.contains("invokeClientExt("));
        assert!(web_html.contains("invokeWasmClientExt("));
        assert!(web_html.contains("triggerErrHandler("));

        // 2. Android generate-only build
        let android_out = tmp.join("build/android");
        let android_res = crate::android::build_android_aab(
            &prog,
            &crate::android::AndroidBuildOptions {
                out_dir: android_out.clone(),
                ext_dir: Some(ext_root.clone()),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(android_res.ok);
        assert!(android_out
            .join("app/src/main/java/dev/aion/ext/fb/AionFbAuthService.java")
            .is_file());
        let app_gradle =
            fs::read_to_string(android_out.join("app/build.gradle.kts")).unwrap();
        assert!(app_gradle.contains("com.google.gms.google-services"));
        assert!(app_gradle.contains("com.google.firebase:firebase-auth:23.1.0"));
        let proguard =
            fs::read_to_string(android_out.join("app/proguard-rules.pro")).unwrap();
        assert!(proguard.contains("-keep class dev.aion.ext.fb.AionFbAuthService"));
        let settings_gradle =
            fs::read_to_string(android_out.join("settings.gradle.kts")).unwrap();
        assert!(settings_gradle.contains("com.google.gms.google-services"));
        let main_java = fs::read_to_string(
            android_out.join("app/src/main/java/com/aion/app/MainActivity.java"),
        )
        .unwrap();
        assert!(main_java.contains("dispatchExtServiceCall("));
        let android_bundle: Value = serde_json::from_str(
            &fs::read_to_string(android_out.join("app/src/main/assets/aion_bundle.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            android_bundle["extServices"]["auth"],
            "dev.aion.ext.fb.AionFbAuthService"
        );

        // 3. iOS generate-only build
        let ios_out = tmp.join("build/ios");
        let ios_res = crate::ios::build_ios_app(
            &prog,
            &crate::ios::IosBuildOptions {
                out_dir: ios_out.clone(),
                ext_dir: Some(ext_root.clone()),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(ios_res.ok);
        assert!(ios_out.join("AionApp/AionFbAuthService.swift").is_file());
        assert!(ios_out.join("AionApp/GoogleService-Info.plist").is_file());
        let bridge_swift =
            fs::read_to_string(ios_out.join("AionApp/AionExtBridge.swift")).unwrap();
        assert!(bridge_swift.contains("AionExtRegistry.shared.register(\"AionFbAuthService\", AionFbAuthService.self)"));
        let pbxproj =
            fs::read_to_string(ios_out.join("AionApp.xcodeproj/project.pbxproj")).unwrap();
        assert!(pbxproj.contains("XCRemoteSwiftPackageReference"));
        assert!(pbxproj.contains("firebase-ios-sdk.git"));
        assert!(pbxproj.contains("FirebaseAuth"));
        assert!(pbxproj.contains("AionFbAuthService.swift in Sources"));
        assert!(pbxproj.contains("GoogleService-Info.plist in Resources"));
        let ios_swift = fs::read_to_string(ios_out.join("AionApp/AionApp.swift")).unwrap();
        assert!(ios_swift.contains("dispatchExtServiceCall("));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn dist_aion_ext_firebase_installs_checks_and_builds_web_android_ios() {
        let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let fb_dist = workspace_root.join("dist/aion-ext-firebase");

        let tmp = std::env::temp_dir().join(format!(
            "aion_fb_dist_e2e_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ext_root = tmp.join(".aion/ext");

        let install_res = cmd_ext_install(&fb_dist, &ext_root).unwrap();
        assert_eq!(install_res["ok"], true);
        assert_eq!(install_res["id"], "aion/firebase-auth");
        assert_eq!(install_res["backend"], "wasm+native-platform");

        let src = r#"
#EXT:auth = "aion/firebase-auth@2.1"

#S_email:str = "user@aion.dev"
#S_pass:str = "secret123" @sensitive
#S_sess:map<str, any> = {}
#S_uid:str = "" @persist

#ACT_login {
  #S_sess = auth.sign_in_email(#S_email, #S_pass, "");
  #S_uid = #S_sess.uid;
  NAV(#N_home)
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_router}
#N_router:ROUTER[initial:#N_login]{#N_login, #N_home}
#N_login:FLEX[dir:col, gap:12]{#N_btn}
#N_btn:BTN[w:180, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->RUN(#ACT_login) @err->TOAST("Login error")
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Entrar"}
#N_home:FLEX[dir:col, gap:12]{#N_ok}
#N_ok:TXT[size:16, weight:600, color:#0F172A]{"Hola {#S_uid}"}
"#;

        let reg = build_registry_with_ext_dir(None, Some(&ext_root)).unwrap();
        let prog = parse_program_with_stdlib(src).expect("parse firebase client app");
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "expected check ok, got: {:?}", rep.diagnostics);

        let web_out = tmp.join("build/web");
        crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: web_out.clone(),
                ext_dir: Some(ext_root.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(web_out.join("ext/aion/firebase-auth/2.1.0/web/firebase_auth.js").is_file());
        assert!(web_out.join("ext/aion/firebase-auth/2.1.0/plugin.wasm").is_file());

        let android_out = tmp.join("build/android");
        crate::android::build_android_aab(
            &prog,
            &crate::android::AndroidBuildOptions {
                out_dir: android_out.clone(),
                ext_dir: Some(ext_root.clone()),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(android_out
            .join("app/src/main/java/dev/aion/ext/firebase/AionFirebaseAuthService.java")
            .is_file());

        let ios_out = tmp.join("build/ios");
        crate::ios::build_ios_app(
            &prog,
            &crate::ios::IosBuildOptions {
                out_dir: ios_out.clone(),
                ext_dir: Some(ext_root.clone()),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(ios_out.join("AionApp/AionFirebaseAuthService.swift").is_file());
        let pbxproj =
            fs::read_to_string(ios_out.join("AionApp.xcodeproj/project.pbxproj")).unwrap();
        assert!(pbxproj.contains("FirebaseAuth"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn dist_aion_ext_firebase_analytics_build_sim_and_android_ios_web() {
        let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let tmp = std::env::temp_dir().join(format!(
            "aion_fa_dist_e2e_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ext_root = tmp.join(".aion/ext");
        let proj_dir = tmp.join("app");
        let cfg_dir = proj_dir.join("configs");
        fs::create_dir_all(&cfg_dir).unwrap();
        fs::write(
            cfg_dir.join("google-services.json"),
            r#"{"project_info":{"project_id":"demo-aion"}}"#,
        )
        .unwrap();
        fs::write(
            cfg_dir.join("GoogleService-Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>PROJECT_ID</key><string>demo-aion</string></dict></plist>"#,
        )
        .unwrap();
        fs::write(
            proj_dir.join("aion.toml"),
            r#"[project]
name = "AnalyticsDemo"
app_id = "com.aion.analyticsdemo"
version = "1.0.0+1"

[ext.firebase_analytics]
google_services_json = "configs/google-services.json"
google_service_info_plist = "configs/GoogleService-Info.plist"
collect_ad_id = true
measurement_id = "G-TEST12345"
api_secret = "sec_test_abc"
"#,
        )
        .unwrap();

        // 1. Validate `aion ext build aion/firebase-analytics` (using repo dist fallback).
        let build_res = crate::ext_pkg::cmd_ext_build(
            "aion/firebase-analytics",
            &workspace_root,
            &ext_root,
            true,
        )
        .expect("ext build aion/firebase-analytics");
        assert_eq!(build_res["ok"], true);
        assert_eq!(build_res["id"], "aion/firebase-analytics");
        assert_eq!(build_res["ver"], "1.0.0");

        // 2. Check example app.
        let example_path = workspace_root.join("examples/firebase_analytics_demo.aion");
        let src = fs::read_to_string(&example_path).expect("read firebase_analytics_demo.aion");
        let reg = build_registry_with_ext_dir(None, Some(&ext_root)).unwrap();
        let prog = parse_program_with_stdlib(&src).expect("parse firebase_analytics_demo.aion");
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "expected check ok, got: {:?}", rep.diagnostics);
        assert!(
            rep.diagnostics.is_empty(),
            "expected zero warnings/errors, got: {:?}",
            rep.diagnostics
        );

        // 3. Verify deterministic no-op simulation in aion_sim without ext_mocks.
        let (sim_res, sim_is_err) = crate::sim::run_sim(
            &prog,
            &serde_json::json!({
                "steps": [
                    { "event": "init" },
                    { "tap": "#N_btn_login" },
                    { "tap": "#N_btn_screen" },
                    { "tap": "#N_btn_sale" },
                    { "tap": "#N_btn_toggle" }
                ],
                "assert": {
                    "#S_ready": true,
                    "#S_collection_on": false,
                    "#S_last_event": "collection_toggled"
                }
            }),
        )
        .expect("sim firebase analytics");
        assert!(!sim_is_err, "sim returned error: {sim_res}");
        assert_eq!(sim_res["ok"], true, "sim failed: {sim_res}");
        let ext_calls = sim_res["ext_calls"].as_array().unwrap();
        assert!(ext_calls.iter().any(|c| c["call"] == "fa.init"));
        assert!(ext_calls.iter().any(|c| c["call"] == "fa.log_event" && c["args"][0] == "login"));
        assert!(ext_calls.iter().any(|c| c["call"] == "fa.log_screen_view"));
        assert!(ext_calls.iter().any(|c| c["call"] == "fa.log_event" && c["args"][0] == "sale_completed"));
        assert!(ext_calls.iter().any(|c| c["call"] == "fa.set_collection_enabled"));

        // 4. Android build with collect_ad_id = true and google-services.json override.
        let android_out = tmp.join("build/android_on");
        crate::android::build_android_aab(
            &prog,
            &crate::android::AndroidBuildOptions {
                app_id: "com.aion.analyticsdemo".to_string(),
                out_dir: android_out.clone(),
                ext_dir: Some(ext_root.clone()),
                project_dir: Some(proj_dir.clone()),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        let manifest_on =
            fs::read_to_string(android_out.join("app/src/main/AndroidManifest.xml")).unwrap();
        assert!(manifest_on.contains("android.permission.INTERNET"));
        assert!(manifest_on.contains("com.google.android.gms.permission.AD_ID"));
        assert!(!manifest_on.contains("tools:node=\"remove\""));
        assert!(android_out.join("app/google-services.json").is_file());
        let settings_gradle =
            fs::read_to_string(android_out.join("settings.gradle.kts")).unwrap();
        assert!(settings_gradle.contains("id(\"com.google.gms.google-services\") version \"4.4.2\" apply false"));
        let app_gradle = fs::read_to_string(android_out.join("app/build.gradle.kts")).unwrap();
        assert!(app_gradle.contains("implementation(platform(\"com.google.firebase:firebase-bom:33.7.0\"))"));
        assert!(app_gradle.contains("implementation(\"com.google.firebase:firebase-analytics\")"));
        assert!(app_gradle.contains("apply(plugin = \"com.google.gms.google-services\")"));
        assert!(android_out
            .join("app/src/main/java/dev/aion/ext/firebase/AionFirebaseAnalyticsService.java")
            .is_file());

        // 5. Android build with collect_ad_id = false strips AD_ID via tools:node="remove".
        fs::write(
            proj_dir.join("aion.toml"),
            r#"[project]
name = "AnalyticsDemo"
app_id = "com.aion.analyticsdemo"
version = "1.0.0+1"

[ext.firebase_analytics]
google_services_json = "configs/google-services.json"
google_service_info_plist = "configs/GoogleService-Info.plist"
collect_ad_id = false
measurement_id = "G-TEST12345"
api_secret = "sec_test_abc"
"#,
        )
        .unwrap();
        let android_off = tmp.join("build/android_off");
        crate::android::build_android_aab(
            &prog,
            &crate::android::AndroidBuildOptions {
                app_id: "com.aion.analyticsdemo".to_string(),
                out_dir: android_off.clone(),
                ext_dir: Some(ext_root.clone()),
                project_dir: Some(proj_dir.clone()),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        let manifest_off =
            fs::read_to_string(android_off.join("app/src/main/AndroidManifest.xml")).unwrap();
        assert!(manifest_off.contains("xmlns:tools=\"http://schemas.android.com/tools\""));
        assert!(manifest_off.contains(
            "<uses-permission android:name=\"com.google.android.gms.permission.AD_ID\" tools:node=\"remove\" />"
        ));

        // 6. iOS build copies GoogleService-Info.plist + Swift service + SPM package.
        let ios_out = tmp.join("build/ios");
        crate::ios::build_ios_app(
            &prog,
            &crate::ios::IosBuildOptions {
                out_dir: ios_out.clone(),
                ext_dir: Some(ext_root.clone()),
                project_dir: Some(proj_dir.clone()),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(ios_out.join("AionApp/AionFirebaseAnalyticsService.swift").is_file());
        assert!(ios_out.join("AionApp/GoogleService-Info.plist").is_file());
        let pbxproj =
            fs::read_to_string(ios_out.join("AionApp.xcodeproj/project.pbxproj")).unwrap();
        assert!(pbxproj.contains("FirebaseAnalytics"));
        assert!(pbxproj.contains("GoogleService-Info.plist"));

        // 7. Web build bundles JS fallback and merges [ext.firebase_analytics] into clientEnv.
        let web_out = tmp.join("build/web");
        crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: web_out.clone(),
                ext_dir: Some(ext_root.clone()),
                project_dir: Some(proj_dir.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(web_out
            .join("ext/aion/firebase-analytics/1.0.0/web/firebase_analytics.js")
            .is_file());
        let web_bundle: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(web_out.join("aion_bundle.json")).unwrap())
                .unwrap();
        assert_eq!(
            web_bundle["clientEnv"]["FIREBASE_ANALYTICS_MEASUREMENT_ID"],
            "G-TEST12345"
        );
        assert_eq!(
            web_bundle["clientEnv"]["FIREBASE_ANALYTICS_API_SECRET"],
            "sec_test_abc"
        );
        assert_eq!(
            web_bundle["extConfig"]["firebase_analytics"]["measurement_id"],
            "G-TEST12345"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn dist_aion_ext_firestore_installs_checks_simulates_and_builds_web_android_ios() {
        let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let fs_dist = workspace_root.join("dist/aion-ext-firestore");

        let tmp = std::env::temp_dir().join(format!(
            "aion_fs_dist_e2e_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ext_root = tmp.join(".aion/ext");

        let install_res = cmd_ext_install(&fs_dist, &ext_root).unwrap();
        assert_eq!(install_res["ok"], true);
        assert_eq!(install_res["id"], "aion/firestore");
        assert_eq!(install_res["backend"], "wasm+native-platform");

        let src = r#"
#EXT:db = "aion/firestore@1.0"

#S_title:str = "Hola Firestore"
#S_doc:map<str, any> = {}
#S_saved_id:str = ""
#S_items:list<any> = []

#ACT_save {
  #S_doc = db.set_doc("demo-proj", "notes", "n1", { "title": #S_title });
  #S_saved_id = #S_doc._id;
  #S_items = db.list_docs("demo-proj", "notes", 10);
  NAV(#N_list)
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_router}
#N_router:ROUTER[initial:#N_edit]{#N_edit, #N_list}
#N_edit:FLEX[dir:col, gap:12]{#N_btn}
#N_btn:BTN[w:180, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->RUN(#ACT_save) @err->TOAST("Firestore error")
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Guardar"}
#N_list:FLEX[dir:col, gap:12]{#N_ok}
#N_ok:TXT[size:16, weight:600, color:#0F172A]{"Saved {#S_saved_id}"}
"#;

        let reg = build_registry_with_ext_dir(None, Some(&ext_root)).unwrap();
        let prog = parse_program_with_stdlib(src).expect("parse firestore client app");
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "expected check ok, got: {:?}", rep.diagnostics);

        let sim_ok = crate::sim::run_sim(
            &prog,
            &json!({
                "ext_mocks": {
                    "db.set_doc": { "_id": "n1", "title": "Hola Firestore" },
                    "db.list_docs": [
                        { "_id": "n1", "title": "Hola Firestore" }
                    ]
                },
                "steps": [
                    { "tap": "#N_btn" }
                ],
                "assert": {
                    "#S_saved_id": "n1",
                    "active_route": "#N_list",
                    "toasts_count": 0
                }
            }),
        )
        .expect("firestore sim_ok should run");
        assert!(sim_ok.0["ok"].as_bool().unwrap(), "sim_ok failed: {}", sim_ok.0);
        assert_eq!(sim_ok.0["ext_calls"].as_array().unwrap().len(), 2);

        let web_out = tmp.join("build/web");
        crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: web_out.clone(),
                ext_dir: Some(ext_root.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(web_out.join("ext/aion/firestore/1.0.0/web/firestore.js").is_file());
        assert!(web_out.join("ext/aion/firestore/1.0.0/plugin.wasm").is_file());

        let android_out = tmp.join("build/android");
        crate::android::build_android_aab(
            &prog,
            &crate::android::AndroidBuildOptions {
                out_dir: android_out.clone(),
                ext_dir: Some(ext_root.clone()),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(android_out
            .join("app/src/main/java/dev/aion/ext/firestore/AionFirestoreService.java")
            .is_file());
        let gradle =
            fs::read_to_string(android_out.join("app/build.gradle.kts")).unwrap();
        assert!(gradle.contains("com.google.firebase:firebase-firestore:25.1.1"));

        let ios_out = tmp.join("build/ios");
        crate::ios::build_ios_app(
            &prog,
            &crate::ios::IosBuildOptions {
                out_dir: ios_out.clone(),
                ext_dir: Some(ext_root.clone()),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(ios_out.join("AionApp/AionFirestoreService.swift").is_file());
        let pbxproj =
            fs::read_to_string(ios_out.join("AionApp.xcodeproj/project.pbxproj")).unwrap();
        assert!(pbxproj.contains("FirebaseFirestore"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn biometrics_plugin_checks_simulates_and_generates_android_and_ios_bundles() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let example_path = repo_root.join("examples/biometrics_app.aion");
        let plugin_dir = repo_root.join("plugins/aion-ext-biometrics");
        let src = fs::read_to_string(&example_path).expect("read biometrics_app.aion");

        let reg = build_registry_with_ext_dir(None, Some(&plugin_dir)).unwrap();
        let prog = parse_program_with_stdlib(&src).expect("parse biometrics_app.aion");
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "expected biometrics check ok, got: {:?}", rep.diagnostics);

        // 1. Simulate availability check + successful biometric unlock
        let sim_ok = crate::sim::run_sim(
            &prog,
            &json!({
                "ext_mocks": {
                    "bio.is_available": {
                        "available": true,
                        "enrolled": true,
                        "biometry_type": "face_id",
                        "status_code": "ready"
                    },
                    "bio.authenticate": {
                        "authenticated": true,
                        "biometry_type": "face_id"
                    }
                },
                "steps": [
                    { "tap": "#N_btn_check" },
                    { "tap": "#N_btn_unlock" }
                ],
                "assert": {
                    "#S_bio_type": "face_id",
                    "#S_bio_state": "ready",
                    "#S_unlocked": true,
                    "active_route": "#N_vault",
                    "toasts_count": 0
                }
            }),
        )
        .expect("biometrics sim_ok should run");
        assert!(sim_ok.0["ok"].as_bool().unwrap(), "sim_ok failed: {}", sim_ok.0);
        assert_eq!(sim_ok.0["ext_calls"].as_array().unwrap().len(), 2);

        // 2. Simulate user cancellation triggering @err without navigating
        let sim_err = crate::sim::run_sim(
            &prog,
            &json!({
                "ext_mocks": {
                    "bio.authenticate": { "$err": "user_cancelled" }
                },
                "steps": [
                    { "tap": "#N_btn_unlock" }
                ],
                "assert": {
                    "#S_unlocked": false,
                    "active_route": "#N_lock",
                    "toasts_count": 1
                }
            }),
        )
        .expect("biometrics sim_err should run");
        assert!(sim_err.0["ok"].as_bool().unwrap(), "sim_err failed: {}", sim_err.0);

        let tmp = std::env::temp_dir().join(format!(
            "aion_biometrics_e2e_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));

        // 3. Android bundle generation
        let android_out = tmp.join("build/android");
        crate::android::build_android_aab(
            &prog,
            &crate::android::AndroidBuildOptions {
                out_dir: android_out.clone(),
                ext_dir: Some(plugin_dir.clone()),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(android_out
            .join("app/src/main/java/dev/aion/ext/biometrics/AionBiometricsService.java")
            .is_file());
        let manifest_xml =
            fs::read_to_string(android_out.join("app/src/main/AndroidManifest.xml")).unwrap();
        assert!(manifest_xml.contains("android.permission.USE_BIOMETRIC"));
        let android_bundle =
            fs::read_to_string(android_out.join("app/src/main/assets/aion_bundle.json")).unwrap();
        assert!(android_bundle.contains("dev.aion.ext.biometrics.AionBiometricsService"));

        // 4. iOS bundle generation
        let ios_out = tmp.join("build/ios");
        crate::ios::build_ios_app(
            &prog,
            &crate::ios::IosBuildOptions {
                out_dir: ios_out.clone(),
                ext_dir: Some(plugin_dir.clone()),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(ios_out.join("AionApp/AionBiometricsService.swift").is_file());
        let info_plist = fs::read_to_string(ios_out.join("AionApp/Info.plist")).unwrap();
        assert!(info_plist.contains("<key>NSFaceIDUsageDescription</key>"));
        let bridge_swift =
            fs::read_to_string(ios_out.join("AionApp/AionExtBridge.swift")).unwrap();
        assert!(bridge_swift.contains("AionBiometricsService"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn client_ws_ext_checks_simulates_and_builds_web_bundle() {
        let src = r#"
#EXT:ws = "aion/ws@1.0"

#S_conn:str = ""
#S_open:bool = false
#S_msgs:list<str> = []

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, justify:start, align:stretch, gap:12]{#N_btn_conn, #N_btn_send, #N_btn_poll}
#N_btn_conn:BTN[w:180, h:44, r:8, bg:#2563EB]{#N_lbl_conn}
  @tap->{ #S_conn = ws.connect("wss://echo.example.com/ws"); #S_open = ws.is_open(#S_conn) }
  @err->TOAST("WS error")
#N_lbl_conn:TXT[size:14, weight:600, color:#FFFFFF]{"Conectar"}
#N_btn_send:BTN[w:180, h:44, r:8, bg:#0EA5E9]{#N_lbl_send}
  @tap->ws.send(#S_conn, "hola")
#N_lbl_send:TXT[size:14, weight:600, color:#FFFFFF]{"Enviar"}
#N_btn_poll:BTN[w:180, h:44, r:8, bg:#10B981]{#N_lbl_poll}
  @tap->#S_msgs = ws.poll(#S_conn)
#N_lbl_poll:TXT[size:14, weight:600, color:#FFFFFF]{"Leer"}
"#;
        let reg = build_registry(None).unwrap();
        let prog = parse_program(src).expect("parse ws app");
        let report = check_program(&prog, &reg);
        assert!(report.ok, "{}", report.to_json_pretty().unwrap());

        // Verify client-only scope rejects server-side ws.connect
        let bad_srv = r#"
#EXT:ws = "aion/ws@1.0"
#SRV_main:HTTP[port:8080]
#API_bad:#SRV_main.GET["/bad"] OUT{id:str} {
  let id = ws.connect("wss://echo.example.com/ws")
  -> RET
}
"#;
        let bad_prog = parse_program(bad_srv).expect("parse bad server ws");
        let bad_report = check_program(&bad_prog, &reg);
        assert!(!bad_report.ok);
        assert!(
            bad_report.diagnostics.iter().any(|d| d.code == "E_EXT_CLIENT_ONLY"),
            "expected E_EXT_CLIENT_ONLY, got: {}",
            bad_report.to_json_pretty().unwrap()
        );

        // Simulate headlessly with ext_mocks
        let sim_res = crate::sim::run_sim(
            &prog,
            &json!({
                "steps": [
                    { "tap": "#N_btn_conn" },
                    { "tap": "#N_btn_send" },
                    { "tap": "#N_btn_poll" }
                ],
                "ext_mocks": {
                    "ws.connect": "ws_1",
                    "ws.is_open": true,
                    "ws.send": true,
                    "ws.poll": [["hola desde servidor"]]
                },
                "assert": {
                    "#S_conn": "ws_1",
                    "#S_open": true,
                    "#S_msgs": ["hola desde servidor"]
                }
            }),
        )
        .expect("ws sim should run");
        assert!(sim_res.0["ok"].as_bool().unwrap(), "sim failed: {}", sim_res.0);

        // Verify Web/Desktop bundle includes built-in WebSocket runtime
        let tmp = std::env::temp_dir().join(format!(
            "aion_ws_web_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let web_out = tmp.join("web");
        web_build::build_web_bundle(
            &prog,
            &web_build::WebBuildOptions {
                out_dir: web_out.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        let html = format!("{}\n{}\n{}", fs::read_to_string(web_out.join("index.html")).unwrap(), fs::read_to_string(web_out.join("aion_runtime.css")).unwrap(), fs::read_to_string(web_out.join("aion_runtime.js")).unwrap());
        assert!(html.contains("invokeBuiltInWsExt"));
        assert!(html.contains("moduleId === 'aion/ws'"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn mcp_aion_patch_is_lossless_routes_multifile_use_and_returns_compact_payload() {
        use crate::mcp::{auto_fix_source, serve_mcp_stdio};
        use std::io::Cursor;

        let reg = build_sdk_registry().unwrap();
        let tmp = std::env::temp_dir().join(format!(
            "aion_lossless_multifile_patch_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let screens_dir = tmp.join("screens");
        fs::create_dir_all(&screens_dir).unwrap();

        let app_file = tmp.join("app.aion");
        let child_file = screens_dir.join("home.aion");

        let app_src = "// Main entrypoint comment\n#USE \"screens/home.aion\"\n\n// Root layout\n#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_home}\n";
        let child_src = "// Home screen header\n#S_count:i32 = 0\n\n// Primary container\n#N_home:FLEX[dir:col, justify:start, align:center, gap:12]{#N_title, #N_btn}\n#N_title:TXT[size:20, weight:700, color:#0F172A]{\"Inicio\"}\n#N_btn:BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->#S_count = #S_count + 1\n#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{\"Click\"}\n";
        fs::write(&app_file, app_src).unwrap();
        fs::write(&child_file, child_src).unwrap();

        // Patch a node that lives in `screens/home.aion` by passing only `app.aion` with `write: true`
        let req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "aion_patch",
                "arguments": {
                    "file_path": app_file.display().to_string(),
                    "write": true,
                    "patches": [
                        { "op": "SET_PROP", "id": "#N_btn", "prop": "bg", "value": "#16A34A" },
                        { "op": "UPSERT", "code": "#N_sub:TXT[size:12, weight:400, color:#64748B]{\"Subtitulo\"}", "after": "#N_title" },
                        { "op": "UPSERT", "code": "#N_home:FLEX[dir:col, justify:start, align:center, gap:12]{#N_title, #N_sub, #N_btn}" }
                    ]
                }
            }
        });

        let mut output = Vec::new();
        serve_mcp_stdio(
            Cursor::new(format!("{}\n", serde_json::to_string(&req).unwrap()).into_bytes()),
            &mut output,
            &reg,
        )
        .unwrap();

        let resp: Value = serde_json::from_str(String::from_utf8(output).unwrap().trim()).unwrap();
        assert_eq!(resp["result"]["isError"], false, "patch failed: {resp}");
        let body: Value =
            serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["ok"], true);
        // Compact token-saving mode: `formatted_source` and `program` are omitted when `write: true`
        assert!(body.get("formatted_source").is_none(), "expected compact response without formatted_source");
        assert!(body.get("program").is_none(), "expected compact response without AST program");
        assert_eq!(body["touched_nodes"].as_array().unwrap().len(), 3);
        assert_eq!(body["written_files"].as_array().unwrap().len(), 1);
        assert!(body["written_files"][0].as_str().unwrap().ends_with("home.aion"));

        // Verify comments & blank lines were preserved verbatim in `screens/home.aion`, and `app.aion` stayed untouched
        let updated_child = fs::read_to_string(&child_file).unwrap();
        assert!(updated_child.contains("// Home screen header"), "comment lost:\n{updated_child}");
        assert!(updated_child.contains("// Primary container"), "comment lost:\n{updated_child}");
        assert!(updated_child.contains("bg:#16A34A"), "SET_PROP missing:\n{updated_child}");
        assert!(updated_child.contains("#N_sub:TXT"), "inserted node missing:\n{updated_child}");
        assert_eq!(fs::read_to_string(&app_file).unwrap(), app_src);

        // Verify lossless `auto_fix_source` fixes @click + dir:column + spacing:12 while preserving comments
        let buggy = "// Keep my header comment\n#S_c:i32 = 0\n#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}\n// Keep my section comment\n#N_col:FLEX[dir:column, justify:between, align:flex_start, spacing:12]{#N_btn}\n#N_btn:BTN[w:140, h:44, corner_radius:8, bg:#2563EB]{#N_lbl} @click->#S_c = #S_c + 1\n#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{\"Go\"}\n";
        let fixed = auto_fix_source(buggy, None, &reg);
        assert!(fixed.report.ok, "auto_fix should converge cleanly: {:?}", fixed.report);
        assert!(fixed.applied_fixes >= 4, "expected >=4 fixes, got {}", fixed.applied_fixes);
        let fixed_src = fixed.formatted_source.unwrap();
        assert!(fixed_src.contains("// Keep my header comment"), "header comment lost:\n{fixed_src}");
        assert!(fixed_src.contains("// Keep my section comment"), "section comment lost:\n{fixed_src}");
        assert!(fixed_src.contains("dir:col"));
        assert!(fixed_src.contains("justify:space_between"));
        assert!(fixed_src.contains("align:start"));
        assert!(fixed_src.contains("gap:12"));
        assert!(fixed_src.contains("r:8"));
        assert!(fixed_src.contains("@tap->"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn scoped_use_modules_isolate_parallel_screens_and_support_multifile_rename_id() {
        use crate::mcp::serve_mcp_stdio;
        use aion_parser::parse_file_with_includes;
        use std::io::Cursor;

        let reg = build_sdk_registry().unwrap();
        let tmp = std::env::temp_dir().join(format!(
            "aion_scoped_use_rename_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let screens_dir = tmp.join("screens");
        fs::create_dir_all(&screens_dir).unwrap();

        // Two independent screens authored with identical internal IDs (`#S_total`, `#C_double`,
        // `#ACT_inc`, `#N_screen`, `#N_title`, `#N_btn`, `#N_lbl`), plus reading a shared `#S_currency`.
        let screen_template = r#"// Screen module
#S_total:i32 = 0
#C_double:i32 = #S_total * 2
#ACT_inc { #S_total = #S_total + 5 }
#N_screen:FLEX[dir:col, justify:start, align:center, gap:12]{#N_title, #N_btn}
#N_title:TXT[size:18, weight:700, color:#0F172A]{"Total: {#S_currency}{#S_total} (x2={#C_double})"}
#N_btn:BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->RUN(#ACT_inc)
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Sumar"}
"#;
        fs::write(screens_dir.join("pos.aion"), screen_template).unwrap();
        fs::write(screens_dir.join("inv.aion"), screen_template).unwrap();

        let app_file = tmp.join("app.aion");
        let app_src = r#"// Root app with scoped modules
#USE:pos "screens/pos.aion"
#USE:inv "screens/inv.aion"
#USE:extra "screens/pos.aion"

// Shared global signal
#S_currency:str = "$"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_router}
#N_router:ROUTER[initial:#N_pos_screen]{#N_pos_screen, #N_inv_screen, #N_extra_screen}
"#;
        fs::write(&app_file, app_src).unwrap();

        // 1. Scoped `#USE:pos`, `#USE:inv`, and reusing `pos.aion` under `#USE:extra` compile with 0 collisions!
        let prog = parse_file_with_includes(&app_file).expect("scoped includes should parse");
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "scoped modules must check cleanly: {:?}", rep.diagnostics);

        // 2. Simulate independent state mutations across `pos`, `inv`, and `extra`
        let (sim_val, is_err) = crate::sim::run_sim(
            &prog,
            &json!({
                "steps": [
                    { "tap": "#N_pos_btn" },
                    { "tap": "#N_pos_btn" },
                    { "nav": "#N_inv_screen" },
                    { "tap": "#N_inv_btn" }
                ],
                "assert": {
                    "#S_pos_total": 10,
                    "#C_pos_double": 20,
                    "#S_inv_total": 5,
                    "#C_inv_double": 10,
                    "#S_extra_total": 0
                }
            }),
        )
        .expect("sim should succeed");
        assert!(!is_err, "sim failed: {sim_val}");
        assert_eq!(sim_val["ok"], true);

        // 3. Multi-file transactional RENAME_ID via MCP `aion_patch`: rename `#S_currency` -> `#S_sym`
        //    across `app.aion`, `screens/pos.aion`, and `screens/inv.aion` while preserving comments!
        let req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "aion_patch",
                "arguments": {
                    "file_path": app_file.display().to_string(),
                    "write": true,
                    "patches": [
                        { "op": "RENAME_ID", "from": "#S_currency", "to": "#S_sym" }
                    ]
                }
            }
        });
        let mut out = Vec::new();
        serve_mcp_stdio(
            Cursor::new(format!("{}\n", serde_json::to_string(&req).unwrap()).into_bytes()),
            &mut out,
            &reg,
        )
        .unwrap();
        let resp: Value = serde_json::from_str(String::from_utf8(out).unwrap().trim()).unwrap();
        assert_eq!(resp["result"]["isError"], false, "RENAME_ID failed: {resp}");
        let body: Value =
            serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["written_files"].as_array().unwrap().len(), 3);

        let app_after = fs::read_to_string(&app_file).unwrap();
        let pos_after = fs::read_to_string(screens_dir.join("pos.aion")).unwrap();
        let inv_after = fs::read_to_string(screens_dir.join("inv.aion")).unwrap();
        assert!(app_after.contains("// Shared global signal"));
        assert!(app_after.contains("#S_sym:str = \"$\""));
        assert!(!app_after.contains("#S_currency"));
        assert!(pos_after.contains("// Screen module"));
        assert!(pos_after.contains("{#S_sym}{#S_total}"));
        assert!(inv_after.contains("{#S_sym}{#S_total}"));

        // Re-check full project after rename
        let prog_after = parse_file_with_includes(&app_file).expect("renamed project should parse");
        let rep_after = check_program(&prog_after, &reg);
        assert!(rep_after.ok, "renamed project must check cleanly: {:?}", rep_after.diagnostics);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn mobile_parity_device_ble_ime_deeplinks_and_backstack() {
        let src = r##"
#EXT:dev = "aion/device@1.0"
#EXT:ble = "aion/ble@1.0"

#S_lat:f64 = 0.0
#S_shared:bool = false
#S_ble_ok:bool = false

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_router}
#N_router:ROUTER[initial:#N_home]{#N_home, #N_detail}
#N_home:FLEX[dir:col, justify:start, align:stretch, gap:8]{#N_btn_loc, #N_btn_ble}
#N_detail:FLEX[dir:col, justify:start, align:stretch, gap:8]{#N_det_lbl}
#N_det_lbl:TXT[size:16, weight:600, color:#0F172A]{"Detail"}
#N_btn_loc:BTN[w:180, h:40, r:8, bg:#2563EB]{#N_l1} @tap->{ let pt = dev.get_location(); #S_lat = pt.lat; #S_shared = dev.share("Hi") } @err->TOAST("No GPS")
#N_l1:TXT[size:14, weight:600, color:#FFFFFF]{"GPS"}
#N_btn_ble:BTN[w:180, h:40, r:8, bg:#0D9488]{#N_l2} @tap->{ #S_ble_ok = ble.connect("dev-1") } @err->TOAST("No BLE")
#N_l2:TXT[size:14, weight:600, color:#FFFFFF]{"BLE"}
"##;
        let prog = parse_program(src).expect("parse mobile parity app");
        let reg = crate::build_registry(None).expect("registry");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "expected 0 errors, got: {:?}", rep.diagnostics);

        let and_dir = std::env::temp_dir().join(format!("aion_h14_and_{}", std::process::id()));
        let _ = fs::remove_dir_all(&and_dir);
        crate::android::build_android_aab(
            &prog,
            &crate::android::AndroidBuildOptions {
                out_dir: and_dir.clone(),
                generate_only: true,
                ..Default::default()
            },
        )
        .expect("android generate");
        let manifest = fs::read_to_string(and_dir.join("app/src/main/AndroidManifest.xml")).unwrap();
        assert!(manifest.contains("windowSoftInputMode=\"adjustResize\""));
        assert!(manifest.contains("ACCESS_FINE_LOCATION"));
        assert!(manifest.contains("BLUETOOTH_SCAN"));
        let act = fs::read_to_string(
            and_dir.join("app/src/main/java/com/aion/app/MainActivity.java"),
        )
        .unwrap();
        assert!(act.contains("handleDeepLink"));
        assert!(act.contains("onBackPressed"));
        assert!(act.contains("navHistory"));
        let _ = fs::remove_dir_all(&and_dir);

        let ios_dir = std::env::temp_dir().join(format!("aion_h14_ios_{}", std::process::id()));
        let _ = fs::remove_dir_all(&ios_dir);
        crate::ios::build_ios_app(
            &prog,
            &crate::ios::IosBuildOptions {
                out_dir: ios_dir.clone(),
                generate_only: true,
                ..Default::default()
            },
        )
        .expect("ios generate");
        let swift = fs::read_to_string(ios_dir.join("AionApp/AionApp.swift")).unwrap();
        assert!(swift.contains("func goBack()"));
        assert!(swift.contains("func handleDeepLink("));
        assert!(swift.contains(".onOpenURL"));
        let plist = fs::read_to_string(ios_dir.join("AionApp/Info.plist")).unwrap();
        assert!(plist.contains("NSLocationWhenInUseUsageDescription"));
        assert!(plist.contains("NSBluetoothAlwaysUsageDescription"));
        let _ = fs::remove_dir_all(&ios_dir);
    }

    #[test]
    fn import_openapi_and_sql_generate_valid_checked_aion_code() {
        let reg = build_sdk_registry().unwrap();

        // 1. OpenAPI 3.0 -> #SRV_api:REMOTE, #S_token @sensitive, #E_Role, #M_User (with constraints), #API_*
        let openapi = r##"{
            "openapi": "3.0.3",
            "servers": [{ "url": "https://api.acme.dev" }],
            "components": {
                "securitySchemes": {
                    "bearerAuth": { "type": "http", "scheme": "bearer" }
                },
                "schemas": {
                    "Role": { "type": "string", "enum": ["admin", "member", "guest"] },
                    "User": {
                        "type": "object",
                        "required": ["id", "name", "role"],
                        "properties": {
                            "id": { "type": "string" },
                            "name": { "type": "string", "minLength": 2, "maxLength": 80 },
                            "age": { "type": "integer", "minimum": 0, "default": 18 },
                            "role": { "$ref": "#/components/schemas/Role" }
                        }
                    }
                }
            },
            "paths": {
                "/v1/users": {
                    "get": {
                        "operationId": "listUsers",
                        "responses": {
                            "200": {
                                "content": {
                                    "application/json": {
                                        "schema": { "type": "array", "items": { "$ref": "#/components/schemas/User" } }
                                    }
                                }
                            }
                        }
                    },
                    "post": {
                        "operationId": "createUser",
                        "requestBody": {
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "type": "object",
                                        "required": ["name"],
                                        "properties": {
                                            "name": { "type": "string" },
                                            "role": { "$ref": "#/components/schemas/Role" }
                                        }
                                    }
                                }
                            }
                        },
                        "responses": {
                            "201": {
                                "content": {
                                    "application/json": {
                                        "schema": { "$ref": "#/components/schemas/User" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }"##;

        let oa_res = crate::import::import_openapi_json(openapi, None).expect("openapi import");
        assert!(oa_res.enums.contains(&"#E_Role".to_string()));
        assert!(oa_res.models.contains(&"#M_User".to_string()));
        assert_eq!(oa_res.endpoints.len(), 2);
        let oa_prog = parse_program(&oa_res.source).expect("generated openapi aion must parse");
        let oa_rep = check_program(&oa_prog, &reg);
        assert!(
            oa_rep.ok,
            "generated openapi aion must check cleanly:\n{}\n{:?}",
            oa_res.source, oa_rep.diagnostics
        );

        // 2. SQL DDL -> #M_* models
        let sql = r#"
-- Notes table
CREATE TABLE IF NOT EXISTS notes (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    body TEXT,
    priority INTEGER NOT NULL,
    done BOOLEAN NOT NULL
);
"#;
        let sql_res = crate::import::import_sql_ddl(sql).expect("sql import");
        assert_eq!(sql_res.models, vec!["#M_Note".to_string()]);
        assert!(sql_res.source.contains("body:opt<str>"));
        assert!(sql_res.source.contains("priority:i32"));
        assert!(sql_res.source.contains("done:bool"));
        let sql_prog = parse_program(&sql_res.source).expect("generated sql aion must parse");
        let sql_rep = check_program(&sql_prog, &reg);
        assert!(
            sql_rep.ok,
            "generated sql aion must check cleanly:\n{}\n{:?}",
            sql_res.source, sql_rep.diagnostics
        );
    }

    #[test]
    fn list_render_dynamic_node_supports_icon_theme_colors_transparent_flex_and_centered_btn() {
        let src = r##"
#M_Row:Row{id:str, title:str, icon:str}
#S_dark:bool = true
#S_rows:list<#M_Row> = []
#S_selected:str = ""
#THEME[mode:#S_dark]{
  bg:#F8FAFC | #0F172A,
  surface:#FFFFFF | #1E293B,
  border:#E2E8F0 | #334155,
  text:#0F172A | #F8FAFC,
  primary:#2563EB | #60A5FA
}
#C_card_bg:str = #S_dark ? "#1E293B" : "#FFFFFF"

#N_root:ROOT[pad:16, w:100%, h:100%, bg:theme.bg]{#N_list}
#N_list:LIST[dir:col, gap:10, bind:#S_rows]{#N_card}
#N_card:FLEX[dir:row, justify:space_between, align:center, pad:12, r:10, bg:#C_card_bg, border:theme.border]{#N_left, #N_actions}
#N_left:FLEX[dir:row, align:center, gap:8]{#N_ic_row, #N_title}
#N_ic_row:ICON[size:18, color:theme.text]{"{item.icon}"}
#N_title:TXT[size:14, weight:600, color:theme.text]{"{item.title}"}
#N_actions:FLEX[dir:row, align:center, gap:6]{#N_btn_view, #N_btn_edit, #N_btn_del}
#N_btn_view:BTN[w:32, h:32, r:6, bg:theme.surface, border:theme.border]{#N_ic_view} @tap->#S_selected=item.id
#N_ic_view:ICON[size:16, color:theme.text]{"eye"}
#N_btn_edit:BTN[w:32, h:32, r:6, bg:theme.primary]{#N_ic_edit} @tap->#S_selected=item.id
#N_ic_edit:ICON[size:16, color:#FFFFFF]{"edit"}
#N_btn_del:BTN[w:32, h:32, r:6, bg:#DC2626]{#N_ic_del} @tap->#S_selected=item.id
#N_ic_del:ICON[size:16, color:#FFFFFF]{"delete"}
"##;
        let prog = parse_program(src).expect("dark list program must parse");
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok,
            "expected zero diagnostics for dark list with icons, got: {:?}",
            rep.diagnostics
        );

        let out_dir = std::env::temp_dir().join(format!(
            "aion_list_dyn_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out_dir);
        let res = crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: out_dir.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(res.ok);
        let html = format!("{}\n{}\n{}", fs::read_to_string(out_dir.join("index.html")).unwrap(), fs::read_to_string(out_dir.join("aion_runtime.css")).unwrap(), fs::read_to_string(out_dir.join("aion_runtime.js")).unwrap());
        let dyn_start = html
            .find("function renderDynamicNode(")
            .expect("renderDynamicNode missing from bundle");
        let dyn_end = html[dyn_start..]
            .find("let lastRenderW =")
            .map(|rel| dyn_start + rel)
            .unwrap_or_else(|| html.len().min(dyn_start + 9000));
        let dyn_slice = &html[dyn_start..dyn_end];
        assert!(
            dyn_slice.contains("span.style.textOverflow = 'ellipsis';"),
            "TXT in renderDynamicNode must support ellipsis:true"
        );
        assert!(
            dyn_slice.contains("span.style.width = wArg.value + '%';"),
            "TXT in renderDynamicNode must support w: percent"
        );
        assert!(
            dyn_slice.contains("if (ui.widget === 'ICON')"),
            "renderDynamicNode must handle ICON"
        );
        assert!(
            dyn_slice.contains("span.style.color = resolveColor(getUiArg(ui, 'color', 2), '#0F172A', itemCtx);"),
            "TXT in renderDynamicNode must use resolveColor with itemCtx"
        );
        assert!(
            dyn_slice.contains("btn.style.justifyContent = 'center';"),
            "BTN in renderDynamicNode must center horizontally"
        );
        assert!(
            dyn_slice.contains("btn.style.boxSizing = 'border-box';"),
            "BTN in renderDynamicNode must set boxSizing border-box"
        );
        assert!(
            dyn_slice.contains("const wArg = getUiNamedRaw(ui, 'w');")
                && dyn_slice.contains("if (wArg?.arg_kind === 'percent') btn.style.width = wArg.value + '%';")
                && dyn_slice.contains("const hArg = getUiNamedRaw(ui, 'h');")
                && dyn_slice.contains("if (hArg?.arg_kind === 'percent') btn.style.height = hArg.value + '%';"),
            "BTN in renderDynamicNode must resolve percent w/h via getUiNamedRaw"
        );
        assert!(
            dyn_slice.contains("btn.style.flexGrow = String(Number(growArg));"),
            "BTN in renderDynamicNode must support grow"
        );
        assert!(
            dyn_slice.contains("div.style.background = bg || 'transparent';"),
            "FLEX in renderDynamicNode must default to transparent background"
        );
        assert!(
            dyn_slice.contains("else div.style.border = 'none';"),
            "FLEX in renderDynamicNode must default to border none"
        );
        assert!(
            dyn_slice.contains("(padY !== undefined ? padY : 0) + 'px ' + (padX !== undefined ? padX : 0) + 'px'"),
            "FLEX in renderDynamicNode must default padding to 0"
        );
        assert!(
            !dyn_slice.contains("else div.style.border = '1px solid #E2E8F0';"),
            "FLEX in renderDynamicNode must not force white-card border"
        );
        assert!(
            dyn_slice.contains("if (!evalUiVisible(ui, signals, itemCtx)) return null;"),
            "renderDynamicNode must evaluate visible: at entry"
        );
        assert!(
            html.contains(".aion-btn:focus-visible { outline: 2px solid var(--aion-focus-ring, #2563EB); outline-offset: 2px; }"),
            "BTN :focus-visible must use --aion-focus-ring CSS variable"
        );
        assert!(
            html.contains("el.style.setProperty('--aion-focus-ring', focusRing)"),
            "applyBtnStyle must set --aion-focus-ring from focus_border or theme accent"
        );
        assert!(
            html.contains("const offBg = resolveColor(getUiArg(ui, 'off', 2), '#CBD5E1');")
                && html.contains("const onBg = resolveColor(getUiArg(ui, 'on', 3), '#2563EB');"),
            "SW must pass off and on through resolveColor"
        );
        assert!(
            html.contains("function defaultValForSignal(sigId)"),
            "web runtime must include defaultValForSignal for Proto3 undefined safety"
        );
        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn list_dynamic_btn_percent_sizing_and_box_sizing_regression() {
        let src = r##"
#M_Card:Card{id:str, title:str}
#S_cards:list<#M_Card> = [{id:"1", title:"Uno"}]
#S_picked:str = ""

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:8, w:100%, bind:#S_cards]{#N_card_row}
#N_card_row:FLEX[dir:col, gap:8, w:100%]{#N_btn_full, #N_row_split, #N_btn_def}
#N_btn_full:BTN[w:100%, h:48, pad_x:12, r:8, bg:#2563EB]{#N_lbl_full} @tap->#S_picked=item.id
#N_lbl_full:TXT[size:14, weight:600, color:#FFFFFF]{"{item.title}"}
#N_row_split:FLEX[dir:row, gap:8, w:100%, h:44]{#N_btn_half, #N_btn_grow}
#N_btn_half:BTN[w:50%, h:100%, r:8, bg:#16A34A]{#N_lbl_half} @tap->#S_picked=item.id
#N_lbl_half:TXT[size:13, weight:600, color:#FFFFFF]{"Mitad"}
#N_btn_grow:BTN[w:0, h:40, grow:1, r:8, bg:#475569]{#N_lbl_grow} @tap->#S_picked=item.id
#N_lbl_grow:TXT[size:13, weight:600, color:#FFFFFF]{"Grow"}
#N_btn_def:BTN[bg:#0F172A, r:6]{#N_lbl_def} @tap->#S_picked=item.id
#N_lbl_def:TXT[size:12, weight:500, color:#FFFFFF]{"Def"}
"##;
        let prog = parse_program(src).expect("dynamic BTN percent program must parse");
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "unexpected diagnostics: {:?}", rep.diagnostics);

        let out_dir = std::env::temp_dir().join(format!(
            "aion_dyn_btn_pct_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out_dir);
        let res = crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: out_dir.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(res.ok);

        let html = format!("{}\n{}\n{}", fs::read_to_string(out_dir.join("index.html")).unwrap(), fs::read_to_string(out_dir.join("aion_runtime.css")).unwrap(), fs::read_to_string(out_dir.join("aion_runtime.js")).unwrap());
        let dyn_start = html
            .find("function renderDynamicNode(")
            .expect("renderDynamicNode missing from prod bundle");
        let dyn_end = html[dyn_start..]
            .find("let lastRenderW =")
            .map(|rel| dyn_start + rel)
            .unwrap_or_else(|| html.len().min(dyn_start + 12000));
        let dyn_slice = &html[dyn_start..dyn_end];
        assert!(
            !dyn_slice.contains("btn.style.width = (getUiArg(ui, 'w', 0) ?? 90) + 'px';\n        btn.style.height"),
            "BTN must not unconditionally append 'px' to getUiArg('w') / getUiArg('h')"
        );
        assert!(
            dyn_slice.contains("if (wArg?.arg_kind === 'percent') btn.style.width = wArg.value + '%';"),
            "prod BTN must apply percent width"
        );
        assert!(
            dyn_slice.contains("if (hArg?.arg_kind === 'percent') btn.style.height = hArg.value + '%';"),
            "prod BTN must apply percent height"
        );
        assert!(
            dyn_slice.contains("btn.style.boxSizing = 'border-box';"),
            "prod BTN must set border-box sizing"
        );
        assert!(
            dyn_slice.contains("btn.style.flexGrow = String(Number(growArg));"),
            "prod BTN must apply flexGrow when grow is set"
        );

        let shell = crate::web::render_dev_shell_html();
        let shell_start = shell
            .find("function renderDynamicNode(")
            .expect("renderDynamicNode missing from rendered dev shell");
        let shell_end = shell[shell_start..]
            .find("let lastRenderW =")
            .map(|rel| shell_start + rel)
            .unwrap_or_else(|| shell.len().min(shell_start + 12000));
        let shell_slice = &shell[shell_start..shell_end];
        assert!(
            shell_slice.contains("if (wArg?.arg_kind === 'percent') btn.style.width = wArg.value + '%';")
                && shell_slice.contains("if (hArg?.arg_kind === 'percent') btn.style.height = hArg.value + '%';")
                && shell_slice.contains("btn.style.boxSizing = 'border-box';")
                && shell_slice.contains("btn.style.flexGrow = String(Number(growArg));"),
            "dev web shell BTN must mirror prod percent sizing, border-box, and grow"
        );

        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn regression_ring_in_list_modulo_txt_grow_mutex_visible_and_i64_fmt_date() {
        let src = r##"
#M_Metric:Metric{id:str, title:str, pct:f64, col:str, track:str, lbl:str, ok:bool, a:bool, b:bool}
#S_a:i32 = 10
#S_b:i32 = 5
#S_zero:i32 = 0
#S_mod_res:i32 = 0
#S_mod_zero:i32 = 99
#S_rows:list<#M_Metric> = [{id:"m1", title:"CPU", pct:75.0, col:"#16A34A", track:"#E2E8F0", lbl:"75%", ok:true, a:true, b:false}]
#C_mod_12:i32 = (#S_a + #S_b) % 12
#C_ts_date:str = FMT_DATE(1798466979000, "YYYY-MM-DD HH:mm")
#C_now_month:str = FMT_DATE(NOW(), "MM")
#C_now_val:f64 = NOW()
#ACT_calc_mod {
  #S_mod_res = (#S_a + #S_b) % 12;
  #S_mod_zero = #S_a % #S_zero
}

#N_root:ROOT[pad:12, w:100%, h:100%, bg:#F8FAFC]{#N_list, #N_btn_calc}
#N_btn_calc:BTN[w:120, h:36, r:6, bg:#2563EB]{#N_btn_lbl} @tap->RUN(#ACT_calc_mod)
#N_btn_lbl:TXT[size:12, weight:600, color:#FFFFFF]{"Calc"}
#N_list:LIST[dir:col, gap:8, w:100%, h:300, bind:#S_rows]{#N_row}
#N_row:FLEX[dir:row, align:center, gap:8, w:100%, h:60]{#N_ring, #N_info}
#N_ring:RING[size:48, thickness:6, track:item.track, fill:item.col, bind:item.pct, label:item.lbl]
#N_info:FLEX[dir:col, gap:0, w:0, grow:1, h:38]{#N_head_row, #N_ok_txt, #N_bad_txt}
#N_head_row:FLEX[dir:row, align:center, gap:6, w:100%, h:18]{#N_title_grow, #N_badge}
#N_title_grow:TXT[size:12, weight:600, color:#0F172A, grow:1, w:0]{"{item.title}"}
#N_badge:TXT[size:10, weight:600, color:#16A34A]{"OK"}
#N_ok_txt:TXT[size:10, weight:500, color:#16A34A, visible:item.ok]{"En rango"}
#N_bad_txt:TXT[size:10, weight:500, color:#DC2626, visible:!item.ok]{"Excedido"}
"##;
        let prog = parse_program(src).expect("regression program must parse");
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok,
            "expected zero errors (no E_SYNTAX, E_UNKNOWN_UI_PROP, or false E_UI_OVERFLOW), got: {:?}",
            rep.diagnostics
        );

        // Verify sim with explicit deterministic `now`
        let (sim_res, failed) = crate::sim::run_sim(
            &prog,
            &serde_json::json!({
                "now": 1798466979000i64,
                "steps": [
                    { "tap": "#N_btn_calc" }
                ],
                "assert": {
                    "#C_mod_12": 3,
                    "#S_mod_res": 3,
                    "#S_mod_zero": 0,
                    "#C_now_month": "12",
                    "#C_ts_date": "2026-12-28 14:09"
                }
            }),
        )
        .expect("run_sim must succeed");
        assert!(!failed, "sim assertions failed: {sim_res}");
        assert_eq!(sim_res["signals"]["#C_now_val"].as_f64().unwrap_or(0.0), 1798466979000.0);

        // Verify sim without `now` still returns a real current unix ms (> 0)
        let (sim_real, real_failed) = crate::sim::run_sim(&prog, &serde_json::json!({})).expect("run_sim real clock");
        assert!(!real_failed);
        assert!(
            sim_real["signals"]["#C_now_val"].as_f64().unwrap_or(0.0) > 1_700_000_000_000.0,
            "NOW() without explicit `now` must return current system time, got: {}",
            sim_real["signals"]["#C_now_val"]
        );

        // Verify non-exclusive visible siblings STILL trigger E_UI_OVERFLOW when combined height exceeds container
        let non_excl_src = r##"
#M_Row:Row{a:bool, b:bool}
#S_rows:list<#M_Row> = [{a:true, b:true}]
#N_root:ROOT[w:100%, h:100%]{#N_list}
#N_list:LIST[dir:col, w:100%, h:200, bind:#S_rows]{#N_box}
#N_box:FLEX[dir:col, gap:0, w:100%, h:38]{#N_t1, #N_t2, #N_t3}
#N_t1:TXT[size:12, weight:600, color:#0F172A]{"Uno"}
#N_t2:TXT[size:12, weight:500, color:#16A34A, visible:item.a]{"Dos"}
#N_t3:TXT[size:12, weight:500, color:#DC2626, visible:item.b]{"Tres"}
"##;
        let ne_prog = parse_program(non_excl_src).expect("non-exclusive program parses");
        let ne_rep = check_program(&ne_prog, &reg);
        assert!(
            ne_rep.diagnostics.iter().any(|d| d.code == "E_UI_OVERFLOW"),
            "non-exclusive visible siblings must still report E_UI_OVERFLOW, got: {:?}",
            ne_rep.diagnostics
        );

        // Verify preview with `now` succeeds and renders RING label
        let (pv, pv_failed) = crate::preview::run_preview(
            Some(&prog),
            None,
            &serde_json::json!({ "viewport": "desktop", "now": "2026-12-28T14:09:39Z" }),
        )
        .expect("preview must succeed");
        assert!(!pv_failed, "preview failed: {pv}");

        // Verify prod web bundle includes RING dynamic branch and TXT grow handling
        let out_dir = std::env::temp_dir().join(format!("aion_reg_all_{}", std::process::id()));
        let _ = fs::remove_dir_all(&out_dir);
        let res = crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: out_dir.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(res.ok);
        let html = format!("{}\n{}\n{}", fs::read_to_string(out_dir.join("index.html")).unwrap(), fs::read_to_string(out_dir.join("aion_runtime.css")).unwrap(), fs::read_to_string(out_dir.join("aion_runtime.js")).unwrap());
        assert!(html.contains("if (ui.widget === 'RING')"), "prod renderDynamicNode must handle RING");
        assert!(html.contains("case 'Mod':"), "prod JS evalExpr must handle Mod");
        assert!(html.contains("span.style.flexGrow = String(Number(growArg));"), "prod dynamic TXT must handle grow");
        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn import_proto_generates_exact_tags_enums_and_valid_aion() {
        let proto = r#"
syntax = "proto3";
package promg.v1;

enum InvoiceStatus {
  INVOICE_STATUS_UNSPECIFIED = 0;
  INVOICE_STATUS_ACTIVE = 1;
  INVOICE_STATUS_CANCELED = 2;
}

message InvoiceItem {
  string sku = 1;
  double price = 2;
  int64 qty = 3;
}

message Invoice {
  string id = 1;
  InvoiceStatus status = 2;
  repeated InvoiceItem items = 3;
  map<string, string> meta = 4;
  optional string notes = 5;
  double total = 10;
}
"#;
        let res = crate::import::import_proto_schema(proto).expect("proto import");
        assert_eq!(res.enums, vec!["#E_InvoiceStatus".to_string()]);
        assert!(res.models.contains(&"#M_InvoiceItem".to_string()));
        assert!(res.models.contains(&"#M_Invoice".to_string()));
        assert!(res.source.contains("total:f64 @tag(10)"));
        assert!(res.source.contains("items:list<#M_InvoiceItem> @tag(3)"));
        assert!(res.source.contains("meta:map<str, str> @tag(4)"));
        assert!(res.source.contains("notes:opt<str> @tag(5)"));
        let prog = parse_program(&res.source).expect("generated proto aion must parse");
        let reg = build_registry(None).unwrap();
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok,
            "generated proto aion must check cleanly:\n{}\n{:?}",
            res.source, rep.diagnostics
        );
    }

    #[test]
    fn web_runtime_single_source_of_truth_parity() {
        let core_js = crate::web_build::web_runtime_core_js();
        let ext_js = crate::web_build::client_ext_runtime_js();
        let core_css = crate::web_build::web_runtime_core_css();

        let prod_html = crate::web_build::generate_prod_html_for_test("TestApp", "1.0.0+1", "0.1.0");
        let wasm_html = crate::web_build::generate_wasm_html_for_test("TestApp", "1.0.0+1", "0.1.0");
        let prod_js = crate::web_build::build_runtime_js(false, "1.0.0+1", "1.0.0-1", false);
        let wasm_js = crate::web_build::build_runtime_js(true, "1.0.0+1", "1.0.0-1", false);
        let dev_html = crate::web::render_dev_shell_html();

        assert!(prod_html.contains("./aion_runtime.css?v=1.0.0+1"));
        assert!(prod_html.contains("<script src=\"./aion_runtime.js?v=1.0.0+1\"></script>"));
        assert!(wasm_html.contains("./aion_runtime.css?v=1.0.0+1"));
        assert!(wasm_html.contains("<script type=\"module\" src=\"./aion_runtime.js?v=1.0.0+1\"></script>"));

        for (label, js) in [("prod", &prod_js), ("wasm", &wasm_js), ("dev", &dev_html)] {
            assert!(js.contains(core_js), "{label} runtime must share exact core.js");
            assert!(js.contains(ext_js), "{label} runtime must share exact ext_runtime.js");
            for sym in [
                "function evalExpr(",
                "const computedGraph = {",
                "function recomputeComputedSignals(",
                "function runNodeEvent(",
                "function renderDynamicNode(",
                "function renderStage(",
                "function encodeProtoMessage(",
                "function decodeProtoMessage(",
                "function invokeClientExt(",
                "function initRouters(",
            ] {
                assert!(js.contains(sym), "{label} runtime missing shared symbol: {sym}");
            }
        }
        assert!(dev_html.contains(core_css), "dev HTML must embed exact shared core.css");
        assert!(prod_js.contains("const AION_RUNTIME_MODE = 'prod';"));
        assert!(wasm_js.contains("const AION_RUNTIME_MODE = 'wasm';"));
        assert!(wasm_js.contains("AionWasmApp"));
        assert!(dev_html.contains("const AION_RUNTIME_MODE = 'dev';"));
        assert!(dev_html.contains("EventSource('/__aion/events')"));
        let min_js = crate::web_build::build_runtime_js(false, "1.0.0+1", "1.0.0-1", true);
        assert!(min_js.len() < prod_js.len(), "release build_runtime_js should be lightly minified");
        assert!(min_js.contains("https://") || !core_js.contains("https://"), "minify_js_light must preserve URLs");
    }

    #[test]
    fn mobile_release_hardens_cleartext_and_ats_but_debug_keeps_them() {
        let prog = parse_program(EXAMPLE_AION).unwrap();
        for (debug, expect_clear) in [(false, "false"), (true, "true")] {
            let tmp = std::env::temp_dir().join(format!("aion_hardening_a_{}_{}", debug, std::process::id()));
            let _ = fs::remove_dir_all(&tmp);
            let mut opts = crate::android::AndroidBuildOptions::default();
            opts.app_id = "com.aion.hard".to_string();
            opts.out_dir = tmp.clone();
            opts.generate_only = true;
            opts.debug = debug;
            opts.api_base_url = Some("https://api.example.com".to_string());
            crate::android::build_android_aab(&prog, &opts).unwrap();
            let manifest = fs::read_to_string(tmp.join("app/src/main/AndroidManifest.xml")).unwrap();
            assert!(
                manifest.contains(&format!("android:usesCleartextTraffic=\"{expect_clear}\"")),
                "debug={debug} manifest: {manifest}"
            );
            let _ = fs::remove_dir_all(&tmp);
        }
        let mut opts = crate::android::AndroidBuildOptions::default();
        opts.debug = false;
        opts.dev_server_url = Some("http://10.0.2.2:8080".to_string());
        assert!(crate::android::android_allows_cleartext(&opts));

        for (debug, needle, absent) in [
            (false, "NSAllowsLocalNetworking", "NSAllowsArbitraryLoads"),
            (true, "NSAllowsArbitraryLoads", "NSAllowsLocalNetworking"),
        ] {
            let tmp = std::env::temp_dir().join(format!("aion_hardening_i_{}_{}", debug, std::process::id()));
            let _ = fs::remove_dir_all(&tmp);
            let opts = crate::ios::IosBuildOptions {
                out_dir: tmp.clone(),
                generate_only: true,
                debug,
                ..Default::default()
            };
            crate::ios::build_ios_app(&prog, &opts).unwrap();
            let mut plist = String::new();
            fn find(dir: &Path, out: &mut String) {
                if let Ok(rd) = fs::read_dir(dir) {
                    for e in rd.flatten() {
                        let p = e.path();
                        if p.is_dir() {
                            find(&p, out);
                        } else if p.file_name().map(|n| n == "Info.plist").unwrap_or(false) {
                            *out = fs::read_to_string(&p).unwrap();
                        }
                    }
                }
            }
            find(&tmp, &mut plist);
            assert!(plist.contains(needle), "debug={debug} plist: {plist}");
            assert!(!plist.contains(absent), "debug={debug} must not contain {absent}");
            let _ = fs::remove_dir_all(&tmp);
        }
    }

    #[test]
    fn web_build_lang_routing_i18n_a11y_and_source_map() {
        let src = r#"
#S_n:i32 = 1
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, gap:8]{#N_h, #N_img}
#N_h:TXT[size:20, weight:700, color:#0F172A, role:h1]{"Title"}
#N_img:IMG[w:80, h:80, alt:"Logo"]{"https://example.com/a.png"}
"#;
        let prog = parse_program(src).unwrap();
        let rep = aion_checker::check_program(&prog, &build_registry(None).unwrap());
        assert!(rep.ok, "{:?}", rep.diagnostics);
        assert!(!rep.diagnostics.iter().any(|d| d.code == "W_A11Y_MISSING_ALT"));
        let tmp = std::env::temp_dir().join(format!("aion_web_i18n_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let opts = crate::web_build::WebBuildOptions { out_dir: tmp.clone(), release: false, ..Default::default() };
        crate::web_build::build_web_bundle(&prog, &opts).unwrap();
        let bundle: Value = serde_json::from_str(&fs::read_to_string(tmp.join("aion_bundle.json")).unwrap()).unwrap();
        assert_eq!(bundle["lang"], "en");
        assert_eq!(bundle["routing"], "hash");
        assert!(bundle["sourceMap"]["#N_h"].as_u64().unwrap_or(0) > 0);
        let html = format!("{}\n{}\n{}", fs::read_to_string(tmp.join("index.html")).unwrap(), fs::read_to_string(tmp.join("aion_runtime.css")).unwrap(), fs::read_to_string(tmp.join("aion_runtime.js")).unwrap());
        assert!(html.contains("<html lang=\"en\">"));
        assert!(html.contains("aionT('no_results')"));
        assert!(!html.contains("'Sin resultados'"));
        let meta = crate::web_build::ProjectMeta::parse_toml_str(
            "[project]\nlang = \"es\"\nrouting = \"history\"\n[i18n]\nno_results = \"Sin resultados\"\n",
        );
        assert_eq!(meta.lang.as_deref(), Some("es"));
        assert_eq!(meta.routing.as_deref(), Some("history"));
        assert_eq!(meta.i18n.get("no_results").map(String::as_str), Some("Sin resultados"));
        let _ = fs::remove_dir_all(&tmp);

        let missing = parse_program("#N_root:ROOT[w:100%, h:100%]{#N_i}\n#N_i:IMG[w:10, h:10]{\"x.png\"}").unwrap();
        let rep2 = aion_checker::check_program(&missing, &build_registry(None).unwrap());
        assert!(rep2.diagnostics.iter().any(|d| d.code == "W_A11Y_MISSING_ALT"));
    }

    #[test]
    fn mobile_hitos_29_32_android_and_ios_hardening_parity() {
        let android_tmpl = include_str!("templates/MainActivity.java.tmpl");
        // Hito 29: diffed/recycled LIST, topological computed graph, debounced @persist
        assert!(android_tmpl.contains("rowViewCache"));
        assert!(android_tmpl.contains("aionItemStableKey("));
        assert!(android_tmpl.contains("computedTopoOrder"));
        assert!(android_tmpl.contains("buildComputedGraph()"));
        assert!(android_tmpl.contains("PERSIST_DEBOUNCE_MS"));
        assert!(android_tmpl.contains("flushPersistedSignals()"));
        assert!(android_tmpl.contains("private void mutateSignal(String sigId, Object value)"));
        // Verify markSignalDirty is actually invoked inside mutateSignal and no dead boxCoords/scaleX/scaleY remain
        assert!(android_tmpl.matches("markSignalDirty(").count() >= 2, "markSignalDirty must be defined AND invoked");
        assert!(!android_tmpl.contains("boxCoords"), "dead boxCoords must be removed");
        assert!(android_tmpl.contains("final LinearLayout flexLL = new LinearLayout(this);"));
        assert!(android_tmpl.contains("containerInnerMap.put(id, btn);"), "BTN must host its child views inside LinearLayout");
        assert!(android_tmpl.contains("overlayModalIds.add(id);"), "MODAL must mount exclusively as root overlay");
        // Hito 30: fluid LinearLayout handling
        assert!(android_tmpl.contains("LinearLayout.HORIZONTAL"));
        assert!(android_tmpl.contains("LinearLayout.VERTICAL"));
        // Hito 31: a11y, i18n, IMG LruCache + inSampleSize, OnBackInvokedDispatcher, MediaStore/Share Sheet
        assert!(android_tmpl.contains("setContentDescription("));
        assert!(android_tmpl.contains("setAccessibilityHeading(true)"));
        assert!(android_tmpl.contains("setLabelFor("));
        assert!(android_tmpl.contains("private String aionT("));
        assert!(!android_tmpl.contains("\"Buscar...\""));
        assert!(!android_tmpl.contains("\"Cerrar\""));
        assert!(!android_tmpl.contains("\"Cargando...\""));
        assert!(!android_tmpl.contains("\"Guardado: \""));
        assert!(!android_tmpl.contains("\"Error al guardar archivo\""));
        assert!(android_tmpl.contains("LruCache<String, Bitmap>"));
        assert!(android_tmpl.contains("inSampleSize"));
        assert!(android_tmpl.contains("registerOnBackInvokedCallback"));
        assert!(android_tmpl.contains("MediaStore.Downloads"));
        assert!(android_tmpl.contains("ACTION_SEND"));

        let ios_tmpl = include_str!("templates/AionApp.swift");
        // Hito 29: unified mutateSignal (zero dead Combine subjects), stable LIST IDs, topological computed graph, debounced UserDefaults
        assert!(ios_tmpl.contains("func mutateSignal(_ id: String, value: Any, coerce: Bool = false)"));
        assert!(ios_tmpl.matches("mutateSignal(").count() >= 10, "all iOS action mutations must flow through mutateSignal");
        assert!(!ios_tmpl.contains("signalPublisher(for:"), "dead signalPublisher must be removed");
        assert!(ios_tmpl.contains("itemStableKey("));
        assert!(ios_tmpl.contains("computedTopoOrder"));
        assert!(ios_tmpl.contains("buildComputedGraph()"));
        assert!(ios_tmpl.contains("markDirtyPersist("));
        assert!(ios_tmpl.contains("flushPersistedSignals()"));
        // Hito 30: fluid native SwiftUI containers (BTN renders children, FLEX supports @tap/border/shadow, MODAL deduplicated)
        assert!(ios_tmpl.contains("struct AionFluidNodeView: View"));
        assert!(ios_tmpl.contains("case \"BTN\":"));
        assert!(ios_tmpl.contains("onTapGesture { store.handleNodeClick(ui) }"));
        assert!(ios_tmpl.contains("filter { (store.nodeMap[$0]?[\"widget\"] as? String) != \"MODAL\" }"));
        // Hito 31: a11y, i18n, async on_401 completion (also after while loop), UIActivityViewController Share Sheet
        assert!(ios_tmpl.contains(".accessibilityLabel("));
        assert!(ios_tmpl.contains(".accessibilityAddTraits(.isHeader)"));
        assert!(ios_tmpl.contains("func aionT("));
        assert!(!ios_tmpl.contains("\"Buscar...\""));
        assert!(!ios_tmpl.contains("\"Cerrar\""));
        assert!(!ios_tmpl.contains("\"Guardado: "));
        assert!(!ios_tmpl.contains("\"Error al guardar archivo\""));
        assert!(ios_tmpl.contains("onComplete: (() -> Void)? = nil"));
        assert!(ios_tmpl.matches("onComplete?()").count() >= 3, "onComplete must fire after while loop, CALL, PICK_FILE, and dispatchExtServiceCall");
        assert!(ios_tmpl.contains("UIActivityViewController("));
        // Hito 32: iOS dev hot reload polling
        assert!(ios_tmpl.contains("func startDevHotReload()"));
        assert!(ios_tmpl.contains("/__aion/dev/poll?since="));

        // Verify i18n & lang propagated into Android and iOS bundle payloads
        let prog = parse_program(EXAMPLE_AION).unwrap();
        let android_bundle = crate::android::build_android_bundle_payload(&prog, None, None, None).unwrap();
        assert!(android_bundle.get("i18n").is_some());
        assert!(android_bundle.get("lang").is_some());
        let ios_bundle = crate::ios_dev::build_ios_dev_bundle_payload(&prog, None, "http://127.0.0.1:8788").unwrap();
        assert_eq!(ios_bundle["devServerUrl"], "http://127.0.0.1:8788");
        assert!(ios_bundle.get("i18n").is_some());
        assert!(ios_bundle.get("lang").is_some());
    }

    #[test]
    fn date_picker_inp_std_parse_date_ui_kit_sim_and_layout() {
        // 1. Unit tests for stdlib_helpers::parse_date_ms & format_date_ymd
        assert_eq!(
            aion_ast::stdlib_helpers::parse_date_ms("5/3/2026", Some("d/M/YYYY")),
            aion_ast::stdlib_helpers::parse_date_ms("2026-03-05", Some("YYYY-MM-DD"))
        );
        assert_eq!(
            aion_ast::stdlib_helpers::parse_date_ms("29/12/2026", Some("DD/MM/YYYY")),
            aion_ast::stdlib_helpers::parse_date_ms("2026-12-29", None)
        );
        assert_eq!(aion_ast::stdlib_helpers::parse_date_ms("", Some("d/M/YYYY")), 0);
        assert_eq!(aion_ast::stdlib_helpers::parse_date_ms("31/02/2026", Some("DD/MM/YYYY")), 0);
        assert_eq!(aion_ast::stdlib_helpers::parse_date_ms("not-a-date", None), 0);
        assert_eq!(aion_ast::stdlib_helpers::format_date_ymd(2026, 3, 5, "d/M/YYYY"), "5/3/2026");
        assert_eq!(aion_ast::stdlib_helpers::format_date_ymd(2026, 3, 5, "DD/MM/YYYY"), "05/03/2026");
        assert_eq!(aion_ast::stdlib_helpers::format_date_ymd(2026, 3, 5, "YYYY-MM-DD"), "2026-03-05");

        // 2. Full AION program exercising acceptance criteria, UiDateField, PARSE_DATE, #THEME,
        //    min/max bounds, clearable, disabled, empty & sentinel values, #TEST:UI, and layout.
        let src = r##"
#USE "aion/ui"

#S_dark:bool = false
#THEME[mode:#S_dark]{
  bg:#F8FAFC | #0F172A,
  input_bg:#FFFFFF | #1E293B,
  text:#0F172A | #F8FAFC,
  text_muted:#64748B | #94A3B8,
  border:#CBD5E1 | #334155,
  accent:#2563EB | #60A5FA
}

#S_sal_f_delivery_date:str = ""
#S_iso_date:str = "2026-06-15"
#S_min_date:str = "1/1/2026"
#S_max_date:str = "31/12/2026"
#S_readonly:bool = false
#S_changes:i32 = 0
#S_ui_field_date:str = "01/01/1970"

#C_sf_readonly:bool = #S_readonly
#C_sf_bd_deliv:str = #S_readonly ? "#94A3B8" : "#CBD5E1"
#C_deliv_ts:ts = PARSE_DATE(#S_sal_f_delivery_date, "d/M/YYYY")
#C_iso_ts:ts = PARSE_DATE(#S_iso_date)
#C_bad_ts:ts = PARSE_DATE("invalid", "d/M/YYYY")

#ACT_on_delivery_date {
  #S_changes = #S_changes + 1
}

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:theme.bg]{#N_col}
#N_col:FLEX[dir:col, justify:start, align:stretch, gap:12, w:100%]{#N_inp_del, #N_inp_iso, #N_ui_date}

#N_inp_del:INP[
  w:100%, h:42, r:8,
  type:date,
  format:"d/M/YYYY",
  display_format:"DD/MM/YYYY",
  locale:"es-MX",
  first_day:1,
  min:#S_min_date,
  max:#S_max_date,
  clearable:true,
  disabled:#C_sf_readonly,
  bg:theme.input_bg,
  color:theme.text,
  placeholder_color:theme.text_muted,
  border:#C_sf_bd_deliv,
  focus_border:theme.accent,
  bind:#S_sal_f_delivery_date
]{"Seleccionar fecha"} @change->RUN(#ACT_on_delivery_date)

#N_inp_iso:INP[
  w:100%, h:42, r:8,
  type:date,
  picker_mode:"native",
  min:"2026-01-01",
  max:"2026-12-31",
  bg:theme.input_bg,
  color:theme.text,
  border:theme.border,
  bind:#S_iso_date
]{"Fecha ISO"}

#N_ui_date:UiDateField[
  label:"Fecha de entrega",
  placeholder:"Elige fecha",
  bind:#S_ui_field_date,
  format:"DD/MM/YYYY",
  display_format:"DD/MM/YYYY",
  locale:"es-MX",
  clearable:true,
  disabled:#S_readonly,
  bg:theme.input_bg,
  border:theme.border,
  focus_border:theme.accent,
  text_color:theme.text,
  label_color:theme.text_muted
] @change->RUN(#ACT_on_delivery_date)

#TEST_date_picker:UI {
  assert #C_deliv_ts == 0
  assert #C_bad_ts == 0
  assert #C_iso_ts > 0
  change #N_inp_del = "5/3/2026"
  assert #S_sal_f_delivery_date == "5/3/2026"
  assert #S_changes == 1
  assert #C_deliv_ts > 0
  change #N_inp_del = ""
  assert #S_sal_f_delivery_date == ""
  assert #S_changes == 2
  assert #C_deliv_ts == 0
  change #N_inp_del = "29/12/2026"
  assert #S_sal_f_delivery_date == "29/12/2026"
  assert #S_changes == 3
  change #N_inp_iso = "2026-07-20"
  assert #S_iso_date == "2026-07-20"
}
"##;

        let prog = parse_program_with_stdlib(src).expect("date picker program should parse");
        let reg = aion_ext::ExtRegistry::new();
        let diags = check_program(&prog, &reg);
        let errors: Vec<_> = diags
            .diagnostics
            .iter()
            .filter(|d| d.severity == aion_ast::Severity::Error)
            .collect();
        assert!(errors.is_empty(), "expected 0 checker errors, got: {errors:#?}");

        // 3. Layout tree verification for both mobile and desktop (zero overflow)
        let mobile_layout = aion_runtime_ui::compute_layout(
            &prog,
            aion_runtime_ui::Viewport::custom("mobile", 390.0, 844.0),
            None,
        )
        .expect("mobile layout should succeed");
        let desktop_layout = aion_runtime_ui::compute_layout(
            &prog,
            aion_runtime_ui::Viewport::custom("desktop", 1440.0, 900.0),
            None,
        )
        .expect("desktop layout should succeed");
        let inp_id = aion_ast::NodeId::new("#N_inp_del");
        assert!(mobile_layout.boxes.contains_key(&inp_id));
        assert!(desktop_layout.boxes.contains_key(&inp_id));

        // 4. Native #TEST:UI execution
        let (report, ok) = crate::test_runner::run_program_tests(
            &prog,
            std::sync::Arc::new(reg),
            aion_runtime_net::RuntimeConfig::default(),
        );
        assert!(ok, "expected #TEST:UI to pass: {report}");

        // 5. aion_sim: disabled ignores change, invalid format & out-of-bounds rejected, theme dark/light toggle
        let (sim_disabled, sim_disabled_err) = crate::sim::run_sim(
            &prog,
            &serde_json::json!({
                "steps": [
                    { "set": "#S_dark", "value": true },
                    { "set": "#S_readonly", "value": true },
                    { "change": "#N_inp_del", "value": "10/4/2026" }
                ],
                "assert": {
                    "#S_sal_f_delivery_date": "",
                    "#S_changes": 0,
                    "enabled:#N_inp_del": false
                }
            }),
        )
        .expect("sim should execute");
        assert!(!sim_disabled_err && sim_disabled["ok"] == true, "disabled sim failed: {sim_disabled}");

        let (sim_enabled, sim_enabled_err) = crate::sim::run_sim(
            &prog,
            &serde_json::json!({
                "steps": [
                    { "set": "#S_dark", "value": false },
                    { "set": "#S_readonly", "value": false },
                    { "change": "#N_inp_del", "value": "10/4/2026" }
                ],
                "assert": {
                    "#S_sal_f_delivery_date": "10/4/2026",
                    "#S_changes": 1,
                    "enabled:#N_inp_del": true
                }
            }),
        )
        .expect("sim should execute");
        assert!(!sim_enabled_err && sim_enabled["ok"] == true, "enabled sim failed: {sim_enabled}");

        let sim_bad_fmt = crate::sim::run_sim(
            &prog,
            &serde_json::json!({
                "steps": [
                    { "change": "#N_inp_del", "value": "2026-03-05" }
                ]
            }),
        );
        assert!(
            sim_bad_fmt.is_err() || sim_bad_fmt.as_ref().unwrap().1,
            "wrong format should fail in sim: {sim_bad_fmt:?}"
        );

        let sim_out_of_bounds = crate::sim::run_sim(
            &prog,
            &serde_json::json!({
                "steps": [
                    { "change": "#N_inp_del", "value": "5/3/2025" }
                ]
            }),
        );
        assert!(
            sim_out_of_bounds.is_err() || sim_out_of_bounds.as_ref().unwrap().1,
            "date before min should fail in sim: {sim_out_of_bounds:?}"
        );

        // 6. Spec & template parity checks
        let spec_json = aion_ast::spec::build_spec_json("0.2.0");
        let spec_str = spec_json.to_string();
        assert!(spec_str.contains("PARSE_DATE("));
        assert!(spec_str.contains("picker_mode"));
        assert!(spec_str.contains("display_format"));
        assert!(spec_str.contains("clearable"));

        let core_js = include_str!("templates/web_runtime/core.js");
        assert!(core_js.contains("function aionOpenDatePicker("));
        assert!(core_js.contains("function aionParseDate("));
        assert!(core_js.contains("rootStyle.colorScheme = isDark ? 'dark' : 'light'"));
        assert!(core_js.contains("inpEl.showPicker"));
        assert!(core_js.contains("01/01/1970"));

        let android_tmpl = include_str!("templates/MainActivity.java.tmpl");
        assert!(android_tmpl.contains("new DatePickerDialog("));
        assert!(android_tmpl.contains("aionParseDate("));
        assert!(android_tmpl.contains("aionIsThemeDark()"));

        let ios_tmpl = include_str!("templates/AionApp.swift");
        assert!(ios_tmpl.contains("struct AionDateInputView: View"));
        assert!(ios_tmpl.contains(".datePickerStyle(.graphical)"));
        assert!(ios_tmpl.contains("func aionParseDate("));
    }

    #[test]
    fn proto3_decoder_defaults_parity_across_web_android_and_ios() {
        let ext_js = crate::web_build::client_ext_runtime_js();
        assert!(ext_js.contains("function _pbIsOpt(ty)"));
        assert!(ext_js.contains("function _pbEnumRef(ty)"));
        assert!(ext_js.contains("if (_pbIsOpt(f.ty)) continue;"));
        assert!(ext_js.contains("const def = _pbDefaultVal(f.ty);"));

        let android_tmpl = include_str!("templates/MainActivity.java.tmpl");
        assert!(android_tmpl.contains("private static boolean pbIsOpt(Object ty)"));
        assert!(android_tmpl.contains("private static Object pbDefaultVal(Object ty)"));
        assert!(android_tmpl.contains("if (pbIsOpt(fty)) continue;"));
        assert!(android_tmpl.contains("Object def = pbDefaultVal(fty);"));

        let ios_tmpl = include_str!("templates/AionApp.swift");
        assert!(ios_tmpl.contains("private func pbIsOpt(_ ty: Any?) -> Bool"));
        assert!(ios_tmpl.contains("private func pbDefaultVal(_ ty: Any?) -> Any?"));
        assert!(ios_tmpl.contains("if pbIsOpt(fty) { continue }"));
        assert!(ios_tmpl.contains("else if let def = pbDefaultVal(fty) { res[fname] = def }"));

        // Execute the exact JS Proto3 codec from ext_runtime.js under Node.js when available.
        let pb_start = ext_js
            .find("function _pbWriteVarint(")
            .expect("ext_runtime.js must contain _pbWriteVarint");
        let pb_end = ext_js
            .find("async function triggerErrHandler(")
            .expect("ext_runtime.js must contain triggerErrHandler");
        let pb_code = &ext_js[pb_start..pb_end];

        let test_script = format!(
            r#"{pb_code}
const assert = require('assert');
const nodeMap = {{
  '#M_Node': {{
    fields: [
      {{ name: 'id', ty: 'I32' }},
      {{ name: 'next', ty: {{ ModelRef: '#M_Node' }} }},
    ]
  }},
  '#M_Order': {{
    fields: [
      {{ name: 'status', ty: 'I32' }},
      {{ name: 'folio', ty: 'I32' }},
      {{ name: 'count_u32', ty: 'U32' }},
      {{ name: 'big_i64', ty: 'I64' }},
      {{ name: 'big_u64', ty: 'U64' }},
      {{ name: 'discount', ty: 'F64' }},
      {{ name: 'subtotal', ty: 'F64' }},
      {{ name: 'has_project', ty: 'Bool' }},
      {{ name: 'without_iva', ty: 'Bool' }},
      {{ name: 'title', ty: 'Str' }},
      {{ name: 'po', ty: 'Str' }},
      {{ name: 'created_at', ty: 'Ts' }},
      {{ name: 'raw', ty: 'Bytes' }},
      {{ name: 'state', ty: {{ EnumRef: '#E_State' }} }},
      {{ name: 'tags', ty: {{ List: 'Str' }} }},
      {{ name: 'meta', ty: {{ Map: ['Str', 'I32'] }} }},
      {{ name: 'note', ty: {{ Opt: 'Str' }} }},
      {{ name: 'opt_code', ty: {{ Opt: 'I32' }} }},
      {{ name: 'opt_flag', ty: {{ Opt: 'Bool' }} }},
      {{ name: 'opt_tags', ty: {{ Opt: {{ List: 'Str' }} }} }},
      {{ name: 'tree', ty: {{ ModelRef: '#M_Node' }} }},
    ]
  }}
}};

// 1. Empty binary (Uint8Array([])) initializes all Proto3 defaults
const empty = decodeProtoMessage(new Uint8Array([]), '#M_Order', nodeMap);
assert.strictEqual(empty.status, 0);
assert.strictEqual(empty.folio, 0);
assert.strictEqual(empty.count_u32, 0);
assert.strictEqual(empty.big_i64, 0);
assert.strictEqual(empty.big_u64, 0);
assert.strictEqual(empty.discount, 0);
assert.strictEqual(empty.subtotal, 0);
assert.strictEqual(empty.has_project, false);
assert.strictEqual(empty.without_iva, false);
assert.strictEqual(empty.title, '');
assert.strictEqual(empty.po, '');
assert.strictEqual(empty.created_at, '');
assert.deepStrictEqual(empty.raw, []);
assert.strictEqual(empty.state, '');
assert.deepStrictEqual(empty.tags, []);
assert.deepStrictEqual(empty.meta, {{}});
assert.strictEqual(empty.note, undefined);
assert.strictEqual(empty.opt_code, undefined);
assert.strictEqual(empty.opt_flag, undefined);
assert.strictEqual(empty.opt_tags, undefined);
assert.strictEqual(empty.tree, undefined);

// 2. Self-referential model does not cause infinite recursion
const emptyNode = decodeProtoMessage(new Uint8Array([]), '#M_Node', nodeMap);
assert.strictEqual(emptyNode.id, 0);
assert.strictEqual(emptyNode.next, undefined);

// 3. Explicit 0n varints decode cleanly for i32, u32, i64, u64, bool, enum
assert.strictEqual(_pbDecodeVarintVal('I32', 0n), 0);
assert.strictEqual(_pbDecodeVarintVal('U32', 0n), 0);
assert.strictEqual(_pbDecodeVarintVal('I64', 0n), 0);
assert.strictEqual(_pbDecodeVarintVal('U64', 0n), 0);
assert.strictEqual(_pbDecodeVarintVal('Bool', 0n), false);
assert.strictEqual(_pbDecodeVarintVal('Bool', 1n), true);
assert.strictEqual(_pbDecodeVarintVal({{ EnumRef: '#E_State' }}, 0n), 0);

// 4. Partial binary overrides present fields and keeps Proto3 defaults for omitted ones
const partialBytes = encodeProtoMessage({{
  folio: 77,
  subtotal: 199.95,
  without_iva: true,
  title: 'Proyecto X',
  note: 'memo',
  opt_tags: ['a', 'b'],
  tree: {{}}
}}, '#M_Order', nodeMap);
const partial = decodeProtoMessage(partialBytes, '#M_Order', nodeMap);
assert.strictEqual(partial.status, 0);
assert.strictEqual(partial.folio, 77);
assert.strictEqual(partial.discount, 0);
assert.strictEqual(partial.subtotal, 199.95);
assert.strictEqual(partial.has_project, false);
assert.strictEqual(partial.without_iva, true);
assert.strictEqual(partial.title, 'Proyecto X');
assert.strictEqual(partial.po, '');
assert.strictEqual(partial.note, 'memo');
assert.strictEqual(partial.opt_code, undefined);
assert.deepStrictEqual(partial.opt_tags, ['a', 'b']);
assert.strictEqual(partial.tree.id, 0);
assert.strictEqual(partial.tree.next, undefined);
"#
        );

        if let Ok(out) = std::process::Command::new("node")
            .arg("-e")
            .arg(&test_script)
            .output()
        {
            assert!(
                out.status.success(),
                "Node.js Proto3 decoder test failed:\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    #[test]
    fn flex_row_intrinsic_width_parity_web_taffy_preview_and_ui_tests() {
        let src = r#"
#S_sin_oc:bool = false
#S_modal:bool = false
#S_clicks:i32 = 0

#N_root:ROOT[pad:16, bg:#F8FAFC]{#N_page, #N_dlg_modal}
#N_page:FLEX[dir:col, gap:16, w:100%]{#N_hdr, #N_cols, #N_vert_box}

#N_hdr:FLEX[dir:row, justify:space_between, align:center, w:100%, gap:12]{#N_hdr_left, #N_hdr_btns}
#N_hdr_left:FLEX[dir:col, gap:4]{#N_hdr_title, #N_hdr_sub}
#N_hdr_title:TXT[size:18, weight:700]{"Pedidos"}
#N_hdr_sub:TXT[size:12, color:#64748B]{"Resumen"}
#N_hdr_btns:FLEX[dir:row, wrap:true, gap:8]{#N_b1, #N_b2, #N_b3}
#N_b1:BTN[w:88, h:36, r:8, bg:#2563EB]{#N_b1_t} @tap->#S_clicks=#S_clicks+1
#N_b1_t:TXT[size:13, color:#FFFFFF]{"Nuevo"}
#N_b2:BTN[w:88, h:36, r:8, bg:#E2E8F0]{#N_b2_t} @tap->#S_modal=true
#N_b2_t:TXT[size:13, color:#0F172A]{"Modal"}
#N_b3:BTN[w:88, h:36, r:8, bg:#E2E8F0]{#N_b3_t}
#N_b3_t:TXT[size:13, color:#0F172A]{"Exportar"}

#N_cols:FLEX[dir:row, justify:space_between, align:start, w:100%]{#N_col_62, #N_col_34}
#N_col_62:FLEX[dir:col, w:62%, gap:8, pad:12, bg:#FFFFFF, r:8]{#N_oc_row}
#N_oc_row:FLEX[dir:row, justify:space_between, align:center, w:100%]{#N_oc_lbl, #N_oc_right}
#N_oc_lbl:TXT[size:14, weight:600]{"Orden"}
#N_oc_right:FLEX[dir:row, align:center, gap:6]{#N_sw_txt, #N_sw_oc}
#N_sw_txt:TXT[size:13]{"Sin OC"}
#N_sw_oc:SW[w:48, h:28, off:#CBD5E1, on:#2563EB, bind:#S_sin_oc]

#N_col_34:FLEX[dir:col, w:34%, gap:8, pad:12, bg:#FFFFFF, r:8]{#N_col_34_lbl}
#N_col_34_lbl:TXT[size:14, weight:600]{"Fecha OC"}

#N_vert_box:FLEX[dir:col, pad:12, bg:#FFFFFF, r:8]{#N_vert_txt}
#N_vert_txt:TXT[size:13]{"Bloque vertical 100%"}

#N_dlg_modal:MODAL[open:#S_modal, sheet:center]{#N_dlg_card}
#N_dlg_card:FLEX[dir:col, w:320, pad:16, gap:12, bg:#FFFFFF, r:12]{#N_dlg_t, #N_dlg_close}
#N_dlg_t:TXT[size:16, weight:700]{"Confirmar"}
#N_dlg_close:BTN[w:100, h:36, r:8, bg:#2563EB]{#N_dlg_close_t} @tap->#S_modal=false
#N_dlg_close_t:TXT[size:13, color:#FFFFFF]{"Cerrar"}

#TEST_row_intrinsic:UI {
  tap #N_b1
  assert #S_clicks == 1
  tap #N_b2
  assert #S_modal == true
  tap #N_dlg_close
  assert #S_modal == false
}
"#;

        let prog = parse_program_with_stdlib(src).expect("parse program");
        let reg = aion_ext::ExtRegistry::new();
        let report = check_program(&prog, &reg);
        let errs: Vec<_> = report
            .diagnostics
            .iter()
            .filter(|d| d.severity == aion_ast::Severity::Error)
            .collect();
        assert!(errs.is_empty(), "expected 0 checker errors, got: {errs:?}");

        // 1. Verify Taffy layout tree on both mobile and desktop viewports
        let sigs = aion_runtime_ui::SignalStore::from_program(&prog);
        for vp in [aion_runtime_ui::Viewport::DESKTOP, aion_runtime_ui::Viewport::MOBILE] {
            let tree = aion_runtime_ui::compute_layout(&prog, vp, Some(&sigs)).expect("layout");
            let overflows = tree.detect_overflows();
            assert!(
                overflows.is_empty(),
                "expected 0 overflows on {}, got: {overflows:?}",
                vp.name
            );

            let oc_row = tree.get(&aion_ast::NodeId::new("#N_oc_row")).unwrap();
            let oc_right = tree.get(&aion_ast::NodeId::new("#N_oc_right")).unwrap();
            let col_34 = tree.get(&aion_ast::NodeId::new("#N_col_34")).unwrap();
            let page = tree.get(&aion_ast::NodeId::new("#N_page")).unwrap();
            let vert_box = tree.get(&aion_ast::NodeId::new("#N_vert_box")).unwrap();

            assert!(
                oc_right.x + oc_right.width <= oc_row.x + oc_row.width + 0.5,
                "on {}, #N_oc_right exceeded #N_oc_row right edge",
                vp.name
            );
            assert!(
                oc_right.x + oc_right.width <= col_34.x + 0.5,
                "on {}, #N_oc_right overlapped #N_col_34",
                vp.name
            );
            assert!(
                (vert_box.width - page.width).abs() <= 1.0,
                "on {}, FLEX without w: inside dir:col must keep 100% width ({} vs {})",
                vp.name,
                vert_box.width,
                page.width
            );
        }

        // 2. Verify native #TEST:UI execution
        let (test_report, ok) = crate::test_runner::run_program_tests(
            &prog,
            std::sync::Arc::new(reg),
            aion_runtime_net::RuntimeConfig::default(),
        );
        assert!(ok, "expected #TEST:UI to pass: {test_report}");

        // 3. Verify aion_preview on desktop & mobile viewports
        let pv_dir = std::env::temp_dir().join(format!("aion_pv_row_intrinsic_{}", std::process::id()));
        for vp_name in ["desktop", "mobile"] {
            let out_svg = pv_dir.join(format!("row_{vp_name}.svg"));
            let (pv, pv_failed) = crate::preview::run_preview(
                Some(&prog),
                None,
                &serde_json::json!({
                    "viewport": vp_name,
                    "output_path": out_svg.to_string_lossy()
                }),
            )
            .expect("preview must succeed");
            assert!(!pv_failed, "preview failed on {vp_name}: {pv}");
            assert_eq!(pv["overflows_count"], 0, "preview reported overflows on {vp_name}: {pv}");
        }
        let _ = fs::remove_dir_all(&pv_dir);

        // 4. Verify web_runtime/core.js parity rules for FLEX/LIST/NAV/ROUTER in dir:row
        let core_js = crate::web_build::web_runtime_core_js();
        assert!(
            core_js.contains("} else if (parentIsRow) {"),
            "core.js must branch on parentIsRow for container width sizing"
        );
        assert!(
            core_js.contains("if (ui.widget === 'ROUTER' || ui.widget === 'LIST')"),
            "core.js must distinguish ROUTER/LIST vs FLEX/NAV inside dir:row"
        );
        assert!(
            core_js.contains("if (hasUiFlag(ui, 'wrap') || hasUiFlag(ui, 'scroll') || hasUiFlag(ui, 'scroll_x'))"),
            "core.js must allow shrinking for wrap/scroll/scroll_x FLEX in dir:row"
        );
        assert!(
            core_js.contains("if (!parentIsRow) el.style.flexShrink = '0';"),
            "core.js height block must not clobber flexShrink in row parents"
        );
    }

    #[test]
    fn client_json_parse_and_stringify_sim_and_codegen_parity() {
        let src = r#"
#M_Profile:Profile{name:str, city:str, age:i32, score:f64, active:bool}
#S_profile:#M_Profile = {name: "Peña", city: "Cancún", age: 30, score: 98.5, active: true}
#S_raw:str = "{\"name\":\"Ángel\",\"city\":\"México\",\"age\":42,\"score\":9.5,\"active\":false,\"tags\":[\"niño\",\"café\"],\"meta\":{\"ok\":true}}"
#S_bad:str = "{not valid json"
#S_empty:str = ""
#S_rt_json:str = ""
#S_rt_name:str = ""
#S_rt_city:str = ""
#S_rt_age:i32 = 0
#S_rt_active:bool = false
#S_init_name:str = ""
#S_change_name:str = ""
#S_bad_fallback:str = ""
#S_bad_str:str = ""
#S_empty_str:str = ""
#S_null_str:str = ""

#C_encoded:str = JSON_STRINGIFY(#S_profile)
#C_roundtrip_name:str = MAP_GET(JSON_PARSE(JSON_STRINGIFY(#S_profile)), "name", "missing")
#C_parsed_city:str = MAP_GET(JSON_PARSE(#S_raw), "city", "none")
#C_bad_safe:str = MAP_GET(JSON_PARSE(#S_bad), "name", "safe_default")

#ACT_roundtrip {
  let encoded = JSON_STRINGIFY(#S_profile)
  let decoded = JSON_PARSE(encoded)
  #S_rt_json = encoded
  #S_rt_name = MAP_GET(decoded, "name", "")
  #S_rt_city = MAP_GET(decoded, "city", "")
  #S_rt_age = MAP_GET(decoded, "age", 0)
  #S_rt_active = MAP_GET(decoded, "active", false)
  let bad_obj = JSON_PARSE(#S_bad)
  #S_bad_fallback = MAP_GET(bad_obj, "k", "recovered")
  #S_bad_str = JSON_STRINGIFY(bad_obj)
  #S_empty_str = JSON_STRINGIFY(JSON_PARSE(#S_empty))
  let missing = MAP_GET(bad_obj, "absent")
  #S_null_str = JSON_STRINGIFY(missing)
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col} @init->#S_init_name=MAP_GET(JSON_PARSE(#S_raw), "name", "")
#N_col:FLEX[dir:col, gap:12, pad:12, bg:#FFFFFF, r:8]{#N_inp, #N_btn, #N_txt}
#N_inp:INP[w:240, h:40, r:8, bind:#S_raw]{"JSON"} @change->#S_change_name=MAP_GET(JSON_PARSE(#S_raw), "name", "invalid")
#N_btn:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->RUN(#ACT_roundtrip)
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Run"}
#N_txt:TXT[w:100%, size:14, color:#0F172A]{"{JSON_STRINGIFY(#S_profile)}"}
"#;
        let prog = parse_program(src).expect("parse program");
        let rep = check_program(&prog, &aion_ext::ExtRegistry::new());
        assert!(
            rep.ok && rep.diagnostics.is_empty(),
            "expected zero errors and zero warnings, got: {:?}",
            rep.diagnostics
        );

        // 1. aion_sim: round-trip, MAP_GET, malformed/empty JSON, UTF-8 (Ñ & accents), null -> "null"
        let (sim_res, sim_failed) = crate::sim::run_sim(
            &prog,
            &serde_json::json!({
                "steps": [
                    { "event": "init", "node": "#N_root" },
                    { "tap": "#N_btn" },
                    { "change": "#N_inp", "value": "{\"name\":\"Sofía Ñoño\"}" }
                ],
                "assert": {
                    "#C_roundtrip_name": "Peña",
                    "#C_parsed_city": "none",
                    "#C_bad_safe": "safe_default",
                    "#S_init_name": "Ángel",
                    "#S_rt_name": "Peña",
                    "#S_rt_city": "Cancún",
                    "#S_rt_age": 30,
                    "#S_rt_active": true,
                    "#S_bad_fallback": "recovered",
                    "#S_bad_str": "{}",
                    "#S_empty_str": "{}",
                    "#S_null_str": "null",
                    "#S_change_name": "Sofía Ñoño",
                    "text_contains:#N_txt": "Peña"
                }
            }),
        )
        .expect("sim should execute");
        assert!(!sim_failed && sim_res["ok"] == true, "sim failed: {sim_res}");
        let rt_json = sim_res["signals"]["#S_rt_json"].as_str().unwrap_or("");
        assert!(rt_json.contains("Peña"), "UTF-8 Ñ must not be escaped: {rt_json}");
        assert!(rt_json.contains("Cancún"), "UTF-8 accents must not be escaped: {rt_json}");
        assert!(!rt_json.contains("\\u00"), "UTF-8 must not use \\u00XX escapes: {rt_json}");

        // 2. Verify codegen templates for Web/Desktop, Android, and iOS define JSON_PARSE & JSON_STRINGIFY
        let core_js = crate::web_build::web_runtime_core_js();
        assert!(core_js.contains("if (cn === 'JSON_PARSE')"), "core.js missing JSON_PARSE");
        assert!(core_js.contains("if (cn === 'JSON_STRINGIFY')"), "core.js missing JSON_STRINGIFY");
        assert!(core_js.contains("if (fn === 'JSON_STRINGIFY')"), "core.js template missing JSON_STRINGIFY");

        let android_tmpl = include_str!("templates/MainActivity.java.tmpl");
        assert!(android_tmpl.contains("\"JSON_PARSE\".equals(cn)"), "Android template missing JSON_PARSE");
        assert!(android_tmpl.contains("\"JSON_STRINGIFY\".equals(cn)"), "Android template missing JSON_STRINGIFY");
        assert!(android_tmpl.contains("private static Object aionJsonParse("), "Android template missing aionJsonParse");
        assert!(android_tmpl.contains("private static String aionJsonStringify("), "Android template missing aionJsonStringify");

        let ios_tmpl = include_str!("templates/AionApp.swift");
        assert!(ios_tmpl.contains("if cn == \"JSON_PARSE\""), "iOS template missing JSON_PARSE");
        assert!(ios_tmpl.contains("if cn == \"JSON_STRINGIFY\""), "iOS template missing JSON_STRINGIFY");
        assert!(ios_tmpl.contains("private func aionJsonParse("), "iOS template missing aionJsonParse");
        assert!(ios_tmpl.contains("private func aionJsonStringify("), "iOS template missing aionJsonStringify");
    }

    #[test]
    fn deferred_modules_code_splitting_manifest_sim_and_runtimes() {
        // 1. Parse [deferred_modules] in aion.toml preserving `#S_token` and `#N_scr_*` inside quotes
        let toml_raw = r##"
[project]
name = "promg_erp"
version = "1.4.0+12"
entry = "app.aion"

[deferred_modules]
base_url = "/api/aion/modules/{module}"
web = "remote"
desktop = "remote"
mobile = "remote"

[deferred_modules.headers]
Authorization = "Bearer {#S_token}"
X-Company-Id = "{#S_company_id}"

[deferred_modules.entries]
invoices = { path = "libs/invoices.aion", entry = "#N_scr_invoices" }
sales = { path = "libs/sales.aion", entry = "#N_scr_sales", depends = ["invoices"] }
"##;
        let meta = crate::web_build::ProjectMeta::parse_toml_str(toml_raw);
        assert_eq!(meta.deferred_modules.effective_base_url(), "/api/aion/modules/{module}");
        assert_eq!(
            meta.deferred_modules.headers.get("Authorization").map(String::as_str),
            Some("Bearer {#S_token}")
        );
        assert_eq!(
            meta.deferred_modules.headers.get("X-Company-Id").map(String::as_str),
            Some("{#S_company_id}")
        );
        assert_eq!(
            meta.deferred_modules.entries["sales"].depends,
            vec!["invoices".to_string()]
        );
        assert_eq!(
            meta.deferred_modules.entries["sales"].entry.as_deref(),
            Some("#N_scr_sales")
        );

        // 2. Build a multi-module deferred app and verify strict physical isolation of `public/` vs `modules/`
        let tmp = std::env::temp_dir().join(format!(
            "aion_deferred_build_test_{}",
            std::process::id()
        ));
        let libs = tmp.join("libs");
        let out_dir = tmp.join("build_web");
        fs::create_dir_all(&libs).unwrap();

        fs::write(
            libs.join("invoices.aion"),
            r##"
#S_inv_secret:str = "INVOICES_PROPRIETARY_SECRET"
#N_scr_invoices:FLEX[dir:col, gap:8, w:100%]{#N_inv_lbl}
#N_inv_lbl:TXT[size:16, color:#0F172A]{"Facturas"}
"##,
        )
        .unwrap();

        fs::write(
            libs.join("sales.aion"),
            r##"
#S_sal_modal_open:bool = false
#S_sal_secret:str = "SALES_PROPRIETARY_SECRET"
#N_scr_sales:FLEX[dir:col, gap:8, w:100%]{#N_sal_lbl}
#N_sal_lbl:TXT[size:16, color:#0F172A]{"Ventas ({#S_company_id})"}
#N_mod_sal_status:MODAL[open:#S_sal_modal_open]{#N_mod_sal_box}
#N_mod_sal_box:FLEX[dir:col, pad:16, bg:#FFFFFF, r:12]{#N_mod_sal_txt}
#N_mod_sal_txt:TXT[size:14, color:#0F172A]{"Modal Ventas"}
"##,
        )
        .unwrap();

        let app_path = tmp.join("app.aion");
        fs::write(
            &app_path,
            r##"
#USE_DEFERRED:invoices "libs/invoices.aion" entry:#N_scr_invoices
#USE_DEFERRED:sales "libs/sales.aion" entry:#N_scr_sales depends:[invoices]

#S_token:str = "jwt_123" @sensitive
#S_company_id:str = "acme"

#ACT_logout {
  UNLOAD_MODULES();
  #S_token = "";
  NAV(#N_scr_home)
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_shell}
#N_shell:FLEX[dir:col, gap:12, w:100%, h:100%]{#N_btn_sales, #N_btn_logout, #N_router}
#N_btn_sales:BTN[w:160, h:40, r:8, bg:#2563EB]{#N_lbl_sales} @tap->{ LOAD_MODULE("sales"); NAV(#N_scr_sales) } @err->TOAST("403 Forbidden")
#N_lbl_sales:TXT[size:14, color:#FFFFFF]{"Abrir Ventas"}
#N_btn_logout:BTN[w:120, h:40, r:8, bg:#64748B]{#N_lbl_logout} @tap->RUN(#ACT_logout)
#N_lbl_logout:TXT[size:14, color:#FFFFFF]{"Salir"}
#N_router:ROUTER[initial:#N_scr_home, deferred:true, grow:1]{#N_scr_home}
#N_scr_home:FLEX[dir:col, gap:8, w:100%]{#N_home_txt}
#N_home_txt:TXT[size:16, color:#0F172A]{"Core Shell"}
"##,
        )
        .unwrap();

        let prog = aion_parser::parse_file_with_includes(&app_path).expect("parse deferred project");
        let res = crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                app_name: "ProMG".to_string(),
                version_name: "1.4.0".to_string(),
                build_number: 12,
                out_dir: out_dir.clone(),
                release: false,
                wasm: false,
                ..Default::default()
            },
        )
        .expect("build deferred web bundle");

        assert!(res.ok);
        assert!(out_dir.join("public/core.bundle.json").is_file());
        assert!(out_dir.join("public/manifest.json").is_file());
        assert!(out_dir.join("public/index.html").is_file());
        assert!(out_dir.join("modules/manifest.json").is_file());
        assert!(out_dir.join("modules/sales.chunk.json").is_file());
        assert!(out_dir.join("modules/invoices.chunk.json").is_file());

        // Core bundle MUST NOT contain any deferred module secrets, signals, or screens!
        let core_raw = fs::read_to_string(out_dir.join("public/core.bundle.json")).unwrap();
        assert!(!core_raw.contains("SALES_PROPRIETARY_SECRET"));
        assert!(!core_raw.contains("INVOICES_PROPRIETARY_SECRET"));
        assert!(!core_raw.contains("#S_sal_modal_open"));
        assert!(!core_raw.contains("#N_mod_sal_status"));

        // Verify SHA-256 integrity of sales.chunk.json matches manifest.json
        let sales_chunk_raw = fs::read_to_string(out_dir.join("modules/sales.chunk.json")).unwrap();
        let manifest_val: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(out_dir.join("public/manifest.json")).unwrap())
                .unwrap();
        let expected_sha = manifest_val["modules"]["sales"]["sha256"].as_str().unwrap();
        assert_eq!(
            crate::web_build::chunks::sha256_prefixed(sales_chunk_raw.as_bytes()),
            expected_sha
        );
        let sales_chunk_val: serde_json::Value = serde_json::from_str(&sales_chunk_raw).unwrap();
        assert_eq!(sales_chunk_val["modals"], serde_json::json!(["#N_mod_sal_status"]));

        // Runtime JS points at ./core.bundle.json
        let runtime_js = fs::read_to_string(out_dir.join("public/aion_runtime.js")).unwrap();
        assert!(runtime_js.contains("./core.bundle.json?v="));
        assert!(runtime_js.contains("async function aionLoadModule("));
        assert!(runtime_js.contains("function aionUnloadAllModules("));

        // 3. Verify Android & iOS templates contain native deferred chunk loader
        let android_tmpl = include_str!("templates/MainActivity.java.tmpl");
        assert!(android_tmpl.contains("loadDeferredModuleAsync("));
        assert!(android_tmpl.contains("unloadAllDeferredModules("));
        let ios_tmpl = include_str!("templates/AionApp.swift");
        assert!(ios_tmpl.contains("func loadDeferredModule("));
        assert!(ios_tmpl.contains("func unloadAllDeferredModules()"));

        // 4. Verify aion_sim supports LOAD_MODULE, UNLOAD_MODULES, and 403 module_mocks
        let (sim_ok, sim_failed) = crate::sim::run_sim(
            &prog,
            &serde_json::json!({
                "steps": [
                    { "event": "tap", "node": "#N_btn_sales" },
                    { "event": "tap", "node": "#N_btn_logout" }
                ],
                "assert": {
                    "#S_token": ""
                }
            }),
        )
        .expect("sim deferred load/unload");
        assert!(!sim_failed && sim_ok["ok"] == true, "sim failed: {sim_ok}");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn prod_fixes_img_in_list_btn_auto_width_flex_grid_and_cmp_member_interp() {
        let src = r#"
#M_Person:M{id:str, full_name:str, initials:str, photo_url:str, has_photo:bool, status:str}
#S_people:list<#M_Person> = []
#S_cap:str = "Capacidad: 83 / 250"

#CMP_StatusBadge(label:str) {
  #N_badge_root:FLEX[dir:row, pad_x:8, pad_y:4, r:6, bg:#EEF2FF]{#N_badge_txt}
  #N_badge_txt:TXT[size:12, weight:600, color:#3730A3]{"{label}"}
}

#N_root:ROOT[pad:16]{#N_btn_cap, #N_btn_fixed, #N_list_people}
#N_btn_cap:BTN[h:40, r:8, pad_x:16, pad_y:8, bg:#2563EB]{#N_btn_cap_row}
#N_btn_cap_row:FLEX[dir:row, gap:6, align:center]{#N_btn_cap_ico, #N_btn_cap_txt}
#N_btn_cap_ico:ICON[size:16, color:#FFFFFF]{"users"}
#N_btn_cap_txt:TXT[size:14, weight:600, color:#FFFFFF]{"{#S_cap}"}

#N_btn_fixed:BTN[w:180, h:40, r:8, bg:#0F172A]{#N_btn_fixed_txt}
#N_btn_fixed_txt:TXT[size:14, weight:600, color:#FFFFFF]{"Fijo"}

#N_list_people:LIST[dir:col, gap:8, bind:#S_people]{#N_person_row}
#N_person_row:FLEX[dir:col, gap:8, pad:12, bg:#FFFFFF, r:12]{#N_person_top, #N_person_grid}
#N_person_top:FLEX[dir:row, gap:10, align:center]{#N_person_img, #N_person_initials, #N_person_name, #N_person_badge}
#N_person_img:IMG[w:40, h:40, r:20, fit:cover, alt:"{item.full_name}", visible:item.has_photo]{"{item.photo_url}"}
#N_person_initials:FLEX[w:40, h:40, r:20, bg:#DBEAFE, justify:center, align:center, visible:!item.has_photo]{#N_person_initials_txt}
#N_person_initials_txt:TXT[size:14, weight:700, color:#1D4ED8]{"{item.initials}"}
#N_person_name:TXT[size:14, weight:600, color:#0F172A]{"{item.full_name}"}
#N_person_badge:StatusBadge[label:item.status]{}
#N_person_grid:FLEX[cols_desktop:5, gap:8, wrap]{#N_cell_a, #N_cell_b}
#N_cell_a:TXT[size:12, weight:400, color:#475569]{"A"}
#N_cell_b:BTN[h:32, r:6, pad_x:12, pad_y:4, bg:#E2E8F0]{#N_cell_b_txt}
#N_cell_b_txt:TXT[size:12, weight:600, color:#0F172A]{"{item.status}"}
"#;

        let raw_prog = aion_parser::parse_program(src).expect("parse program");
        let prog = aion_ast::expand_components(&raw_prog).expect("expand components");
        let reg = aion_ext::ExtRegistry::new();
        let report = aion_checker::check_program(&prog, &reg);
        let errors: Vec<_> = report
            .diagnostics
            .iter()
            .filter(|d| matches!(d.severity, aion_ast::Severity::Error))
            .collect();
        assert!(errors.is_empty(), "aion_check produced errors: {errors:#?}");

        let tmp = std::env::temp_dir().join(format!(
            "aion_prod_4bugs_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let res = crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: tmp.clone(),
                release: false,
                ..Default::default()
            },
        )
        .expect("build web bundle");
        assert!(res.ok);

        let bundle_raw = fs::read_to_string(tmp.join("aion_bundle.json")).unwrap();
        assert!(
            !bundle_raw.contains("Expr { kind:"),
            "bundle leaked Rust debug Expr string"
        );
        assert!(
            bundle_raw.contains("{item.status}"),
            "bundle must preserve expanded {{item.status}} inside #CMP"
        );

        let runtime_js = fs::read_to_string(tmp.join("aion_runtime.js")).unwrap();
        let ver_info: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(tmp.join("version.json")).unwrap()).unwrap();
        let full_ver = ver_info["fullVersion"].as_str().unwrap_or(&res.version);
        let cache_tag = format!(
            "{}-{}",
            ver_info["version"].as_str().unwrap_or("0.1.0"),
            ver_info["buildNumber"].as_u64().unwrap_or(1)
        );
        // Verify desktop packaging uses the exact same build_runtime_js / core.js source
        let expected_js = crate::web_build::build_runtime_js(false, full_ver, &cache_tag, false);
        assert_eq!(
            runtime_js.len(),
            expected_js.len(),
            "aion_runtime.js differs from build_runtime_js(release=false)"
        );
        assert!(runtime_js == expected_js, "aion_runtime.js content mismatch");
        assert!(runtime_js.contains("if (ui.widget === 'IMG')"));
        assert!(runtime_js.contains("else if (ui.widget === 'BTN')"));
        assert!(runtime_js.contains("applyResponsiveFlexLayout(div, ui, vwDyn);"));

        // Run real JS execution test in Node.js if available
        if let Ok(status_check) = std::process::Command::new("node").arg("--version").output() {
            if status_check.status.success() {
                let test_script = tmp.join("verify_runtime.mjs");
                let script = format!(
                    r#"
import fs from 'node:fs';
import vm from 'node:vm';
import assert from 'node:assert/strict';

const runtimeCode = fs.readFileSync({runtime_path:?}, 'utf8');
const bundle = JSON.parse(fs.readFileSync({bundle_path:?}, 'utf8'));

function makeEl(tag) {{
  return {{
    tagName: tag.toUpperCase(),
    className: '',
    style: {{}},
    dataset: {{}},
    attrs: {{}},
    children: [],
    textContent: '',
    alt: '',
    src: '',
    onerror: null,
    onclick: null,
    appendChild(c) {{ this.children.push(c); return c; }},
    setAttribute(k, v) {{ this.attrs[k] = String(v); }},
    getAttribute(k) {{ return this.attrs[k]; }},
    removeAttribute(k) {{ delete this.attrs[k]; }},
    addEventListener() {{}},
    removeEventListener() {{}},
    querySelectorAll() {{ return []; }},
    getBoundingClientRect() {{ return {{ width: 400, height: 600, left: 0, top: 0 }}; }},
    classList: {{ add() {{}}, remove() {{}}, contains() {{ return false; }} }},
  }};
}}

const win = {{
  innerWidth: 1280,
  innerHeight: 800,
}};
const doc = {{
  createElement: makeEl,
  createElementNS: (_ns, tag) => makeEl(tag),
}};
const ctx = vm.createContext({{
  console,
  document: doc,
  window: win,
  Map, Set, Object, Array, String, Number, Boolean, JSON, Math, Date, RegExp,
  __runtimeCode: runtimeCode,
  __bundle: bundle,
}});

const nodeMap = {{}};
for (const n of bundle.program.nodes) {{
  if (n.kind?.node_type === 'ui') nodeMap[n.id] = n.kind;
}}

const namedStart = runtimeCode.indexOf('function getUiNamedRaw(');
const hasFlagStart = runtimeCode.indexOf('function hasUiFlag(');
const btnStyleEnd = runtimeCode.indexOf('function applyShadowStyle(');
const evalVisStart = runtimeCode.indexOf('function evalUiVisibleArg(');
const evalVisEnd = runtimeCode.indexOf('function isNodeVisible(');
const splitTplStart = runtimeCode.indexOf('function splitTplArgs(');
const evalExprStart = runtimeCode.indexOf('function evalExpr(');
const respStart = runtimeCode.indexOf('function getResponsiveRaw(');
const helpersEnd = runtimeCode.indexOf('let lastRenderW =');
assert.ok(
  namedStart > 0 && hasFlagStart > namedStart && btnStyleEnd > hasFlagStart
  && evalVisStart > 0 && evalVisEnd > evalVisStart
  && splitTplStart > 0 && evalExprStart > splitTplStart
  && respStart > 0 && helpersEnd > respStart,
  'could not locate compiled runtime slices'
);

vm.runInContext(
  `
  const bundle = globalThis.__bundle;
  const signals = {{ '#S_cap': 'Capacidad: 83 / 250' }};
  const tplCache = new Map();
  const themeNodeCache = null;
  function sigVal(id) {{ return signals[id]; }}
  function truthy(v) {{ return !!v && v !== 'false' && v !== 0; }}
  function resolveColor(v, fb) {{ return (typeof v === 'string' && v) ? v : fb; }}
  function resolveThemeTokenColor() {{ return null; }}
  function applyTooltip(el) {{ return el; }}
  function runNodeEvent() {{}}
  function aionFmtMoney(v) {{ return String(v); }}
  function aionFmtTime(v) {{ return String(v); }}
  function aionFmtDate(v) {{ return String(v); }}
  function applyShadowStyle() {{}}
  ` + runtimeCode.slice(namedStart, hasFlagStart)
    + '\n' + runtimeCode.slice(hasFlagStart, btnStyleEnd)
    + '\n' + runtimeCode.slice(evalVisStart, evalVisEnd)
    + '\n' + runtimeCode.slice(splitTplStart, evalExprStart)
    + `\nfunction evalExpr(expr, resObj, itemCtx) {{
    if (!expr || !expr.kind) return null;
    const k = expr.kind.expr_kind;
    const v = expr.kind.value;
    if (k === 'int' || k === 'float' || k === 'str' || k === 'bool') return v;
    if (k === 'ident') return v === 'item' ? itemCtx?.item : null;
    if (k === 'member') {{
      const o = evalExpr(v.object, resObj, itemCtx);
      return o && typeof o === 'object' ? o[v.field] : null;
    }}
    if (k === 'not') return !truthy(evalExpr(v, resObj, itemCtx));
    return null;
  }}\n`
    + runtimeCode.slice(respStart, helpersEnd)
    + `\nglobalThis.__run = {{ renderDynamicNode, applyResponsiveFlexLayout, getUiArg, getUiNamedRaw }};\n`,
  ctx
);

const {{ renderDynamicNode }} = ctx.__run;

// 1a. Item WITH photo: IMG renders, initials hidden
const rowWithPhoto = renderDynamicNode('#N_person_row', nodeMap, {{
  item: {{
    id: '1',
    full_name: 'Ana Perez',
    initials: 'AP',
    photo_url: 'https://cdn.example.com/ana.jpg',
    has_photo: true,
    status: 'ACTIVO',
  }},
  index: 0,
}});
const topWithPhoto = rowWithPhoto.children[0];
const imgEl = topWithPhoto.children[0];
assert.equal(imgEl.tagName, 'IMG');
assert.equal(imgEl.src, 'https://cdn.example.com/ana.jpg');
assert.equal(imgEl.alt, 'Ana Perez');
assert.equal(imgEl.style.width, '40px');
assert.equal(imgEl.style.height, '40px');
assert.equal(imgEl.style.borderRadius, '20px');
assert.equal(imgEl.style.objectFit, 'cover');
assert.equal(imgEl.style.flexShrink, '0');
assert.equal(typeof imgEl.onerror, 'function');
imgEl.onerror();
assert.equal(imgEl.style.display, 'none', 'broken IMG must hide onerror');
// Badge expanded from #CMP_StatusBadge received item.status cleanly (no Expr {{ kind: )
const badgeEl = topWithPhoto.children[2];
assert.equal(badgeEl.children[0].textContent, 'ACTIVO');

// 1b. Item WITHOUT photo: IMG skipped, initials avatar rendered
const rowNoPhoto = renderDynamicNode('#N_person_row', nodeMap, {{
  item: {{
    id: '2',
    full_name: 'Luis Gomez',
    initials: 'LG',
    photo_url: '',
    has_photo: false,
    status: 'PENDIENTE',
  }},
  index: 1,
}});
const topNoPhoto = rowNoPhoto.children[0];
assert.equal(topNoPhoto.children[0].tagName, 'DIV', 'initials fallback should replace IMG');
assert.equal(topNoPhoto.children[0].children[0].textContent, 'LG');

// 1c. Item with has_photo:true but empty photo_url: IMG hidden cleanly
const rowEmptyUrl = renderDynamicNode('#N_person_row', nodeMap, {{
  item: {{
    id: '3',
    full_name: 'Eva',
    initials: 'EV',
    photo_url: '   ',
    has_photo: true,
    status: 'OK',
  }},
  index: 2,
}});
assert.equal(rowEmptyUrl.children[0].children[0].tagName, 'IMG');
assert.equal(rowEmptyUrl.children[0].children[0].style.display, 'none');

// 2. FLEX[cols_desktop:5] inside LIST renders CSS Grid on desktop (1280px)
const gridEl = rowWithPhoto.children[1];
assert.equal(gridEl.style.display, 'grid');
assert.equal(gridEl.style.gridTemplateColumns, 'repeat(5, minmax(0, 1fr))');

// 3. BTN without w: inside LIST gets width: 'auto' and boxSizing: 'border-box'
const dynBtn = gridEl.children[1];
assert.equal(dynBtn.tagName, 'BUTTON');
assert.equal(dynBtn.style.width, 'auto');
assert.equal(dynBtn.style.boxSizing, 'border-box');
assert.equal(dynBtn.style.flexShrink, '0');
assert.equal(dynBtn.style.padding, '4px 12px');

// 4. Verify top-level layout block sets BTN without w: to width: 'auto' (and keeps w:180 fixed)
assert.ok(runtimeCode.includes("else if (ui.widget === 'BTN')"), 'top-level BTN branch missing');
assert.ok(runtimeCode.includes("el.style.width = 'auto';"), 'top-level BTN auto width missing');

console.log('ALL_NODE_RUNTIME_CHECKS_OK');
"#,
                    runtime_path = tmp.join("aion_runtime.js"),
                    bundle_path = tmp.join("aion_bundle.json"),
                );
                fs::write(&test_script, script).unwrap();
                let out = std::process::Command::new("node")
                    .arg(&test_script)
                    .output()
                    .expect("run node runtime verification");
                let stdout = String::from_utf8_lossy(&out.stdout);
                let stderr = String::from_utf8_lossy(&out.stderr);
                assert!(
                    out.status.success() && stdout.contains("ALL_NODE_RUNTIME_CHECKS_OK"),
                    "Node runtime verification failed:\nstdout: {stdout}\nstderr: {stderr}"
                );
            }
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn web_build_respects_project_branding_icons_colors_static_web_and_doc_title() {
        let tmp = std::env::temp_dir().join(format!("aion_web_branding_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let proj = tmp.join("promg");
        let assets = proj.join("assets");
        let web_dir = proj.join("web");
        let well_known = web_dir.join(".well-known");
        let out_dir = tmp.join("out_web");
        fs::create_dir_all(&assets).unwrap();
        fs::create_dir_all(&well_known).unwrap();

        // Decode the embedded AION PNG favicon bytes so sips/PNG parser see a valid PNG file.
        let b64 = crate::web_build::AION_FAVICON_DATA_URI
            .split_once(',')
            .map(|(_, data)| data)
            .unwrap()
            .trim();
        let valid_png = aion_ast::stdlib_helpers::base64_decode_bytes(b64);
        assert!(valid_png.starts_with(b"\x89PNG\r\n\x1a\n"));
        fs::write(assets.join("logo.png"), &valid_png).unwrap();

        fs::write(
            proj.join("aion.toml"),
            r##"
[project]
name = "PROMG"
version = "1.6.51+208"
icon = "assets/logo.png"
short_name = "PROMG"
theme_color = "#0E7490"
background_color = "#0F172A"
lang = "es"

[desktop]
icon = "assets/AppIcon.icns"
"##,
        )
        .unwrap();

        // Static files in project `web/` (plus a reserved filename that must NOT clobber runtime)
        fs::write(web_dir.join("robots.txt"), "User-agent: *\nAllow: /\n").unwrap();
        fs::write(web_dir.join("flutter_service_worker.js"), "// legacy cleanup sw\n").unwrap();
        fs::write(well_known.join("assetlinks.json"), "[]\n").unwrap();
        fs::write(web_dir.join("index.html"), "<html>stale</html>").unwrap();

        let src = r#"
#N_root:ROOT[dir:col, w:390, h:844]{#N_router}
#N_router:ROUTER[initial:#N_scr_bi]{#N_scr_bi, #N_scr_sales}
#N_scr_bi:FLEX[dir:col, grow:1]{#N_lbl1}
#N_lbl1:TXT[]{"BI"}
#N_scr_sales:FLEX[dir:col, grow:1, title:"Ventas"]{#N_lbl2}
#N_lbl2:TXT[]{"Ventas"}
"#;
        let prog = parse_program(src).unwrap();
        let meta = crate::web_build::ProjectMeta::load_from_dir(&proj);
        // [desktop].icon must NOT overwrite [project].icon
        assert_eq!(meta.icon.as_deref(), Some("assets/logo.png"));
        assert_eq!(meta.theme_color.as_deref(), Some("#0E7490"));
        assert_eq!(meta.background_color.as_deref(), Some("#0F172A"));
        assert_eq!(meta.short_name.as_deref(), Some("PROMG"));

        let opts = crate::web_build::WebBuildOptions {
            app_name: meta.name.clone().unwrap(),
            version_name: meta.version.clone().unwrap(),
            build_number: meta.build_number.unwrap(),
            out_dir: out_dir.clone(),
            release: false,
            project_dir: Some(proj.clone()),
            ..Default::default()
        };
        let res = crate::web_build::build_web_bundle(&prog, &opts).unwrap();
        assert!(res.ok);

        let html = fs::read_to_string(out_dir.join("index.html")).unwrap();
        let manifest_raw = fs::read_to_string(out_dir.join("manifest.webmanifest")).unwrap();
        let manifest: serde_json::Value = serde_json::from_str(&manifest_raw).unwrap();
        let rt_js = fs::read_to_string(out_dir.join("aion_runtime.js")).unwrap();

        // 1. No hardcoded AION base64 favicon; real project icon + apple-touch-icon emitted
        assert!(!html.contains(crate::web_build::AION_FAVICON_DATA_URI), "must not embed AION base64 favicon when project defines icon");
        assert!(html.contains("apple-touch-icon"), "missing apple-touch-icon link");
        assert!(out_dir.join("icons/apple-touch-icon.png").is_file());
        let icons = manifest["icons"].as_array().expect("manifest icons array");
        assert!(!icons.is_empty(), "manifest icons must not be empty");
        assert!(icons.iter().any(|i| i["type"] == "image/png"));

        // 2. Document title must NOT fall back to internal screen ID / slug
        assert!(rt_js.contains("function aionUpdateDocTitle(screenId)"));
        assert!(
            !rt_js.contains("resolved || aionScreenSlug(screenId)"),
            "aionUpdateDocTitle must not fall back to internal screen slug"
        );
        assert!(rt_js.contains("document.title = bundle.appName;"));

        // 3. Project `web/` static files copied recursively, reserved index.html preserved
        assert_eq!(
            fs::read_to_string(out_dir.join("robots.txt")).unwrap(),
            "User-agent: *\nAllow: /\n"
        );
        assert_eq!(
            fs::read_to_string(out_dir.join("flutter_service_worker.js")).unwrap(),
            "// legacy cleanup sw\n"
        );
        assert_eq!(
            fs::read_to_string(out_dir.join(".well-known/assetlinks.json")).unwrap(),
            "[]\n"
        );
        assert!(html.contains("AUTO-GENERATED BY AION"), "web/index.html must not clobber generated index.html");

        // 4. PWA colors from aion.toml
        assert!(html.contains("name=\"theme-color\" content=\"#0E7490\""));
        assert!(!html.contains("content=\"#1B365D\""));
        assert_eq!(manifest["theme_color"], "#0E7490");
        assert_eq!(manifest["background_color"], "#0F172A");
        assert_eq!(manifest["short_name"], "PROMG");
        assert!(html.contains("<html lang=\"es\">"));

        // 5. Runtime doc title verification via Node if available
        if let Ok(check) = std::process::Command::new("node").arg("--version").output() {
            if check.status.success() {
                let test_script = tmp.join("test_title.cjs");
                let script = format!(
                    r#"
const fs = require('fs');
const assert = require('assert');
const code = fs.readFileSync({rt_path:?}, 'utf8');
const start = code.indexOf('function aionUpdateDocTitle(screenId)');
const end = code.indexOf('let __aionHistoryBound = false;', start);
assert.ok(start > 0 && end > start);
const fnSrc = code.slice(start, end);
const document = {{ title: 'PROMG' }};
const bundle = {{ appName: 'PROMG', program: {{ nodes: [] }} }};
const programNodeMap = {{
  '#N_scr_bi': {{ widget: 'FLEX', args: [] }},
  '#N_scr_sales': {{ widget: 'FLEX', args: [{{ arg_kind: 'named', value: {{ key: 'title', value: {{ arg_kind: 'str', value: 'Ventas' }} }} }}] }},
}};
const getUiArg = (ui, key, fallback) => {{
  const found = (ui.args || []).find(a => a.arg_kind === 'named' && a.value.key === key);
  return found ? found.value.value.value : fallback;
}};
const resolveText = (s) => s;
const aionScreenSlug = (id) => String(id || '').replace(/^#N_?/, '');
const fn = new Function('document', 'bundle', 'programNodeMap', 'getUiArg', 'resolveText', 'aionScreenSlug', fnSrc + '\nreturn aionUpdateDocTitle;')(document, bundle, programNodeMap, getUiArg, resolveText, aionScreenSlug);
fn('#N_scr_sales');
assert.equal(document.title, 'PROMG · Ventas');
fn('#N_scr_bi');
assert.equal(document.title, 'PROMG');
console.log('DOC_TITLE_OK');
"#,
                    rt_path = out_dir.join("aion_runtime.js")
                );
                fs::write(&test_script, script).unwrap();
                let out = std::process::Command::new("node").arg(&test_script).output().unwrap();
                assert!(
                    out.status.success() && String::from_utf8_lossy(&out.stdout).contains("DOC_TITLE_OK"),
                    "node doc title check failed: {}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
            }
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn web_build_uses_theme_colors_fallback_and_custom_web_manifest() {
        let tmp = std::env::temp_dir().join(format!("aion_web_theme_pwa_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let proj = tmp.join("app");
        let web_dir = proj.join("web");
        let out_dir = tmp.join("out");
        fs::create_dir_all(&web_dir).unwrap();

        let src = r#"
#THEME{
  primary: #7C3AED,
  bg: #111827,
  text: #F9FAFB
}
#N_root:ROOT[dir:col, w:390, h:844]{#N_lbl}
#N_lbl:TXT[]{"Hello"}
"#;
        let prog = parse_program(src).unwrap();
        let opts = crate::web_build::WebBuildOptions {
            app_name: "ThemeApp".to_string(),
            out_dir: out_dir.clone(),
            release: true,
            project_dir: Some(proj.clone()),
            ..Default::default()
        };
        let res = crate::web_build::build_web_bundle(&prog, &opts).unwrap();
        assert!(res.ok);

        let html = fs::read_to_string(out_dir.join("index.html")).unwrap();
        let manifest: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(out_dir.join("manifest.webmanifest")).unwrap())
                .unwrap();
        assert!(html.contains("name=\"theme-color\" content=\"#7C3AED\""));
        assert_eq!(manifest["theme_color"], "#7C3AED");
        assert_eq!(manifest["background_color"], "#111827");
        // No project icon configured -> falls back to AION favicon cleanly
        assert!(html.contains(crate::web_build::AION_FAVICON_DATA_URI));

        // Now verify [web] overrides [project] and web/manifest.webmanifest overrides generated manifest
        fs::write(
            proj.join("aion.toml"),
            "[project]\nname = \"ThemeApp\"\ntheme_color = \"#111111\"\nbackground_color = \"#222222\"\n\n[web]\ntheme_color = \"#059669\"\nbackground_color = \"#ECFDF5\"\nshort_name = \"Theme\"\n",
        )
        .unwrap();
        let custom_manifest = r#"{"name":"Custom Manifest","short_name":"CM","start_url":"/app"}"#;
        fs::write(web_dir.join("manifest.webmanifest"), custom_manifest).unwrap();

        let opts2 = crate::web_build::WebBuildOptions {
            app_name: "ThemeApp".to_string(),
            out_dir: tmp.join("out2"),
            release: true,
            project_dir: Some(proj.clone()),
            ..Default::default()
        };
        crate::web_build::build_web_bundle(&prog, &opts2).unwrap();
        let html2 = fs::read_to_string(tmp.join("out2/index.html")).unwrap();
        assert!(html2.contains("name=\"theme-color\" content=\"#059669\""));
        assert_eq!(
            fs::read_to_string(tmp.join("out2/manifest.webmanifest")).unwrap(),
            custom_manifest
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn mcp_aion_build_web_reads_aion_toml_from_absolute_file_path() {
        let reg = build_registry(None).unwrap();
        let tmp = std::env::temp_dir().join(format!("aion_mcp_web_toml_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let proj = tmp.join("promg_proj");
        let assets = proj.join("assets");
        let out_dir = tmp.join("dist_web");
        fs::create_dir_all(&assets).unwrap();

        let b64 = crate::web_build::AION_FAVICON_DATA_URI
            .split_once(',')
            .map(|(_, data)| data)
            .unwrap()
            .trim();
        let valid_png = aion_ast::stdlib_helpers::base64_decode_bytes(b64);
        fs::write(assets.join("logo.png"), &valid_png).unwrap();

        fs::write(
            proj.join("aion.toml"),
            r##"
[project]
name = "PROMG"
version = "1.6.51+208"
icon = "assets/logo.png"
theme_color = "#123456"
background_color = "#FAFAFA"
"##,
        )
        .unwrap();

        let app_file = proj.join("app.aion");
        fs::write(
            &app_file,
            "#N_root:ROOT[w:390, h:844]{#N_lbl}\n#N_lbl:TXT[]{\"PROMG\"}\n",
        )
        .unwrap();

        let req = json!({
            "jsonrpc": "2.0",
            "id": 42,
            "method": "tools/call",
            "params": {
                "name": "aion_build_web",
                "arguments": {
                    "file_path": app_file.to_string_lossy(),
                    "out_dir": out_dir.to_string_lossy(),
                    "release": true
                }
            }
        });
        let input = format!("{}\n", serde_json::to_string(&req).unwrap());
        let mut out = Vec::new();
        serve_mcp_stdio(Cursor::new(input), &mut out, &reg).unwrap();
        let resp: serde_json::Value =
            serde_json::from_str(String::from_utf8(out).unwrap().trim()).unwrap();
        assert_eq!(resp["result"]["isError"], false, "unexpected MCP error: {resp}");

        let version_json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(out_dir.join("version.json")).unwrap())
                .unwrap();
        assert_eq!(version_json["appName"], "PROMG");
        assert_eq!(version_json["version"], "1.6.51");
        assert_eq!(version_json["buildNumber"], 208);
        assert_eq!(version_json["fullVersion"], "1.6.51+208");

        let html = fs::read_to_string(out_dir.join("index.html")).unwrap();
        assert!(html.contains("<title>PROMG</title>"));
        assert!(html.contains("content=\"#123456\""));
        assert!(!html.contains(crate::web_build::AION_FAVICON_DATA_URI));

        let manifest: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(out_dir.join("manifest.webmanifest")).unwrap())
                .unwrap();
        assert_eq!(manifest["name"], "PROMG");
        assert_eq!(manifest["theme_color"], "#123456");
        assert_eq!(manifest["background_color"], "#FAFAFA");
        assert!(!manifest["icons"].as_array().unwrap().is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }
