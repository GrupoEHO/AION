    use super::*;
    use aion_parser::parse_program;

    #[test]
    fn macos_info_plist_includes_cf_bundle_icon_file_when_present() {
        let with_icon =
            format_macos_info_plist("MyApp", "dev.aion.myapp", "My App", "1.0.0", 1, true);
        assert!(with_icon.contains("<key>CFBundleIconFile</key>"));
        assert!(with_icon.contains("<string>AppIcon</string>"));

        let without_icon =
            format_macos_info_plist("MyApp", "dev.aion.myapp", "My App", "1.0.0", 1, false);
        assert!(!without_icon.contains("CFBundleIconFile"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_bundle_app_icon_generates_icns_file() {
        let tmp = std::env::temp_dir().join(format!(
            "aion_macos_bundle_icon_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let app_bundle = tmp.join("build/desktop/TestApp.app");
        let project_dir = tmp.join("build/desktop");
        fs::create_dir_all(&project_dir).unwrap();

        let ok = bundle_macos_app_icon(&app_bundle, &project_dir, None);
        assert!(ok, "expected AppIcon.icns generation to succeed on macOS");
        let icns = app_bundle.join("Contents/Resources/AppIcon.icns");
        assert!(icns.is_file());
        let bytes = fs::read(&icns).unwrap();
        assert!(bytes.len() > 16);
        assert_eq!(&bytes[0..4], b"icns");
        let declared_len = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
        assert_eq!(declared_len, bytes.len());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn desktop_icon_from_toml_copies_custom_icns() {
        let meta = crate::web_build::ProjectMeta::parse_toml_str(
            "[project]\nname = \"PROMG\"\nicon = \"assets/AppIcon.icns\"\n",
        );
        assert_eq!(meta.icon.as_deref(), Some("assets/AppIcon.icns"));

        let tmp = std::env::temp_dir().join(format!(
            "aion_custom_icns_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let assets_dir = tmp.join("assets");
        fs::create_dir_all(&assets_dir).unwrap();
        let fake_icns = b"icns\x00\x00\x00\x10FAKEICON";
        fs::write(assets_dir.join("AppIcon.icns"), fake_icns).unwrap();

        let project_dir = tmp.join("build/desktop");
        let app_bundle = project_dir.join("PROMG.app");
        fs::create_dir_all(&project_dir).unwrap();

        let ok = bundle_macos_app_icon(
            &app_bundle,
            &project_dir,
            Some(Path::new("assets/AppIcon.icns")),
        );
        assert!(ok);
        let copied = fs::read(app_bundle.join("Contents/Resources/AppIcon.icns")).unwrap();
        assert_eq!(copied, fake_icns);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn desktop_main_rs_embeds_and_serves_wasm_assets_when_present() {
        let src = r#"
#N_root:ROOT[w:100%, h:100%, bg:#FFFFFF]{#N_txt}
#N_txt:TXT[size:18, weight:600, color:#0F172A]{"Hola Desktop"}
"#;
        let prog = parse_program(src).unwrap();
        let tmp = std::env::temp_dir().join(format!(
            "aion_desktop_wasm_assets_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let pkg_dir = tmp.join("assets/pkg");
        fs::create_dir_all(&pkg_dir).unwrap();
        fs::write(pkg_dir.join("aion_web_wasm.js"), "export default function() {}").unwrap();
        fs::write(pkg_dir.join("aion_web_wasm_bg.wasm"), b"\0asm\x01\0\0\0").unwrap();

        let opts = DesktopBuildOptions {
            app_name: "WasmDesk".to_string(),
            out_dir: tmp.clone(),
            codegen_rust: true,
            generate_only: true,
            ..Default::default()
        };
        let res = build_desktop_app(&prog, &opts).unwrap();
        assert!(res.ok);
        let main_rs = fs::read_to_string(tmp.join("src/main.rs")).unwrap();
        assert!(main_rs.contains("include_bytes!(\"../assets/pkg/aion_web_wasm.js\")"));
        assert!(main_rs.contains("include_bytes!(\"../assets/pkg/aion_web_wasm_bg.wasm\")"));
        assert!(main_rs.contains("\"/pkg/aion_web_wasm.js\" => (\"application/javascript; charset=utf-8\", WASM_JS)"));
        assert!(main_rs.contains("\"/pkg/aion_web_wasm_bg.wasm\" => (\"application/wasm\", WASM_BG)"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn generates_local_first_desktop_project_with_embedded_sqlite_backend() {
        let src = r#"
#EXT:db = "aion/sqlite@1.0"
#SRV_local:HTTP[port:18080, mode:prod]
#M_Note:Note{id:str, title:str}
#API_notes:#SRV_local.GET["/v1/notes"] OUT{list<#M_Note>} {
  db.open("notes.db") ? ERR(500, "db_err")
  [] -> RET
}
#S_notes:list<#M_Note> = []
#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->CALL(#API_notes, {})=>#S_notes=res @err->TOAST("err")
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Load Notes"}
"#;
        let prog = parse_program(src).expect("parse");
        let tmp = std::env::temp_dir().join(format!(
            "aion_desktop_local_first_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);

        let opts = DesktopBuildOptions {
            app_name: "Local Notes".to_string(),
            platform: DesktopPlatform::Macos,
            out_dir: tmp.clone(),
            generate_only: true,
            ..Default::default()
        };
        let res = build_desktop_app(&prog, &opts).expect("build_desktop_app");
        assert!(res.ok);
        assert_eq!(res.platform, "macos");
        assert!(res.embedded_backend);
        assert_eq!(res.embedded_routes, 1);

        let cargo = fs::read_to_string(tmp.join("Cargo.toml")).unwrap();
        let main_rs = fs::read_to_string(tmp.join("src/main.rs")).unwrap();
        let embedded_rs = fs::read_to_string(tmp.join("src/embedded_server.rs")).unwrap();
        let html = fs::read_to_string(tmp.join("assets/index.html")).unwrap();
        assert!(html.contains("aion_runtime.js"));

        assert!(cargo.contains("[workspace]"));
        assert!(cargo.contains("tao = \"0.30\""));
        assert!(cargo.contains("wry = \"0.47\""));
        assert!(cargo.contains("axum = \"0.8\""));
        assert!(cargo.contains("rusqlite ="));

        assert!(main_rs.contains("mod embedded_server;"));
        assert!(main_rs.contains("embedded_server::start_embedded_server()"));
        assert!(main_rs.contains("window.__AION_API_BASE_URL__"));
        assert!(main_rs.contains("aion://localhost/index.html"));
        assert!(main_rs.contains("http://aion.localhost/index.html"));

        assert!(embedded_rs.contains("pub fn start_embedded_server() -> u16"));
        assert!(embedded_rs.contains("127.0.0.1:0"));
        assert!(embedded_rs.contains("aion://localhost"));
        assert!(embedded_rs.contains("aion_sqlite_open("));

        assert!(fs::read_to_string(tmp.join("assets/aion_runtime.js")).unwrap().contains("window.__AION_API_BASE_URL__"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn skips_embedded_backend_when_disabled_or_remote_api_configured() {
        let src = r#"
#SRV_local:HTTP[port:18080, mode:prod]
#M_Note:Note{id:str}
#API_notes:#SRV_local.GET["/v1/notes"] OUT{list<#M_Note>} {
  [] -> RET
}
#S_notes:list<#M_Note> = []
#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_lbl}
#N_lbl:TXT[size:14, weight:600, color:#0F172A]{"Hello"}
"#;
        let prog = parse_program(src).expect("parse");
        let tmp = std::env::temp_dir().join(format!(
            "aion_desktop_no_embed_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);

        let opts = DesktopBuildOptions {
            app_name: "Remote Client".to_string(),
            platform: DesktopPlatform::Linux,
            embed_backend: false,
            out_dir: tmp.clone(),
            generate_only: true,
            ..Default::default()
        };
        let res = build_desktop_app(&prog, &opts).expect("build_desktop_app");
        assert!(res.ok);
        assert_eq!(res.platform, "linux");
        assert!(!res.embedded_backend);
        assert_eq!(res.embedded_routes, 0);
        assert!(!tmp.join("src/embedded_server.rs").exists());

        let cargo = fs::read_to_string(tmp.join("Cargo.toml")).unwrap();
        assert!(!cargo.contains("axum ="));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn desktop_ext_checks_simulates_and_generates_native_ipc_bridge() {
        let src = r#"
#EXT:desk = "aion/desktop@1.0"
#EXT:fs = "aion/fs@1.0"

#S_path:str = ""
#S_content:str = ""
#S_ok:bool = false

#ACT_open {
  #S_path = desk.open_file("Abrir nota", "md,txt")
}

#ACT_save {
  #S_path = desk.save_file("Guardar nota", "nota.md", "md,txt")
}

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, justify:start, align:stretch, gap:12]{#N_open, #N_inp, #N_save, #N_quit}
#N_open:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_lbl_open}
  @tap->RUN(#ACT_open)
  @tap if LEN(#S_path) > 0 -> { #S_content = fs.read_text(#S_path); desk.set_title("Editor — " + #S_path) }
#N_lbl_open:TXT[size:14, weight:600, color:#FFFFFF]{"Abrir"}
#N_inp:INP[w:320, h:44, r:8, bg:#FFFFFF, bind:#S_content]{"Contenido"}
#N_save:BTN[w:160, h:44, r:8, bg:#16A34A]{#N_lbl_save}
  @tap->RUN(#ACT_save)
  @tap if LEN(#S_path) > 0 -> { fs.write_text(#S_path, #S_content); desk.set_size(1440, 900); desk.set_always_on_top(true) }
#N_lbl_save:TXT[size:14, weight:600, color:#FFFFFF]{"Guardar"}
#N_quit:BTN[w:160, h:44, r:8, bg:#DC2626]{#N_lbl_quit}
  @tap->#S_ok = desk.confirm("Salir", "¿Cerrar editor?")
  @tap if #S_ok -> desk.quit()
#N_lbl_quit:TXT[size:14, weight:600, color:#FFFFFF]{"Salir"}
"#;
        let prog = parse_program(src).expect("parse desktop editor");
        let reg = crate::build_registry(None).expect("registry");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "checker failed: {:?}", rep.diagnostics);

        // Negative static check: wrong argument type to desk.set_size must fail E_EXT_ARG_TYPE / E_TYPE_MISMATCH.
        let bad_prog = parse_program(&src.replace("desk.set_size(1440, 900)", "desk.set_size(\"wide\", 900)")).unwrap();
        assert!(!aion_checker::check_program(&bad_prog, &reg).ok);

        // Headless simulation via aion_sim with fs_mocks + desktop_mocks.
        let sim_args = serde_json::json!({
            "fs_mocks": {
                "notes.md": "Hola AION"
            },
            "desktop_mocks": {
                "open_file": "notes.md",
                "save_file": "saved.md",
                "confirm": true
            },
            "steps": [
                { "tap": "#N_open" },
                { "change": "#N_inp", "value": "Hola AION Desktop v1" },
                { "tap": "#N_save" },
                { "tap": "#N_quit" }
            ],
            "assert": {
                "#S_content": "Hola AION Desktop v1",
                "desktop_title": "Editor — notes.md",
                "desktop_width": 1440,
                "desktop_height": 900,
                "desktop_always_on_top": true,
                "desktop_quit": true,
                "fs:saved.md": "Hola AION Desktop v1"
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim assertions failed: {sim_res}");

        // Generate native desktop project and verify desktop_ipc.rs + rfd + deduplicated Cargo.toml.
        let tmp = std::env::temp_dir().join(format!(
            "aion_desktop_ipc_codegen_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let opts = DesktopBuildOptions {
            app_name: "AION Editor".to_string(),
            platform: DesktopPlatform::Windows,
            out_dir: tmp.clone(),
            generate_only: true,
            ..Default::default()
        };
        let res = build_desktop_app(&prog, &opts).expect("build_desktop_app");
        assert!(res.ok);
        assert!(res.desktop_ipc);
        assert!(!res.embedded_backend);

        let cargo = fs::read_to_string(tmp.join("Cargo.toml")).unwrap();
        let main_rs = fs::read_to_string(tmp.join("src/main.rs")).unwrap();
        let ipc_rs = fs::read_to_string(tmp.join("src/desktop_ipc.rs")).unwrap();
        let html = fs::read_to_string(tmp.join("assets/index.html")).unwrap();
        assert!(html.contains("aion_runtime.js"));

        assert!(cargo.contains("rfd = \"0.15\""));
        assert_eq!(cargo.matches("serde_json =").count(), 1);
        assert!(main_rs.contains("mod desktop_ipc;"));
        assert!(main_rs.contains("EventLoopBuilder::<desktop_ipc::DesktopUserEvent>::with_user_event"));
        assert!(main_rs.contains("window.__AION_DESKTOP_IPC__"));
        assert!(ipc_rs.contains("rfd::FileDialog::new()"));
        assert!(ipc_rs.contains("validate_desktop_fs_path"));
        assert!(fs::read_to_string(tmp.join("assets/aion_runtime.js")).unwrap().contains("invokeDesktopExt("));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn desktop_keyboard_shortcuts_and_context_menu_work_end_to_end() {
        let src = r#"
#M_Doc:Doc{id:str, name:str}
#S_docs:list<#M_Doc> = [{id:"d1", name:"Plan.md"}, {id:"d2", name:"Notas.md"}]
#S_query:str = ""
#S_saved_count:i32 = 0
#S_submitted:str = ""
#S_ctx_open:bool = false
#S_ctx_id:str = ""

#ACT_save {
  #S_saved_count = #S_saved_count + 1
  TOAST("Guardado")
}

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
  @key<Ctrl+S>->RUN(#ACT_save)
  @key<Escape> if #S_ctx_open -> #S_ctx_open = false
#N_col:FLEX[dir:col, justify:start, align:stretch, gap:12]{#N_search, #N_list}
#N_search:INP[w:320, h:44, r:8, bg:#FFFFFF, bind:#S_query]{"Buscar..."}
  @key<Enter>->#S_submitted = #S_query
#N_list:LIST[dir:col, gap:8, bind:#S_docs]{#N_row}
#N_row:FLEX[dir:row, justify:space_between, align:center, gap:8, pad:10, bg:#FFFFFF, r:8]{#N_row_lbl}
  @context->{ #S_ctx_id = item.id; #S_ctx_open = true }
#N_row_lbl:TXT[size:14, weight:600, color:#0F172A]{"{item.name}"}
"#;
        let prog = parse_program(src).expect("parse shortcuts & context");
        let reg = crate::build_registry(None).expect("registry");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "checker failed: {:?}", rep.diagnostics);

        // Canonical formatter round-trips @key<...> and @context cleanly.
        let formatted = aion_ast::format_program(&prog);
        assert!(formatted.contains("@key<Ctrl+S>->"));
        assert!(formatted.contains("@key<Escape> if "));
        assert!(formatted.contains("@key<Enter>->"));
        assert!(formatted.contains("@context->"));
        let reparsed = parse_program(&formatted).expect("reparse formatted");
        assert!(aion_checker::check_program(&reparsed, &reg).ok);

        // Invalid key combo must be rejected statically by aion-checker with E_INVALID_KEY_COMBO.
        let bad_key = parse_program(&src.replace("@key<Ctrl+S>", "@key<Ctrl+BadKey>")).unwrap();
        let bad_rep = aion_checker::check_program(&bad_key, &reg);
        assert!(!bad_rep.ok);
        assert!(bad_rep.diagnostics.iter().any(|d| d.code == "E_INVALID_KEY_COMBO"));

        // Headless simulation via aion_sim: global @key<Ctrl+S>, input @key<Enter>, @context on list row, @key<Escape>.
        let sim_args = serde_json::json!({
            "steps": [
                { "key": "cmd+s" },
                { "change": "#N_search", "value": "Plan" },
                { "key": "Enter", "node": "#N_search" },
                { "context": "#N_row", "item": { "id": "d2", "name": "Notas.md" }, "index": 1 },
                { "key": "Escape" }
            ],
            "assert": {
                "#S_saved_count": 1,
                "#S_submitted": "Plan",
                "#S_ctx_id": "d2",
                "#S_ctx_open": false,
                "toasts_count": 1
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim assertions failed: {sim_res}");

        // Generated web/desktop HTML includes startKeyShortcuts() and contextmenu wiring.
        let tmp = std::env::temp_dir().join(format!(
            "aion_desktop_keys_ctx_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let opts = DesktopBuildOptions {
            app_name: "Shortcuts App".to_string(),
            platform: DesktopPlatform::Macos,
            out_dir: tmp.clone(),
            generate_only: true,
            ..Default::default()
        };
        let res = build_desktop_app(&prog, &opts).expect("build_desktop_app");
        assert!(res.ok);
        let html = fs::read_to_string(tmp.join("assets/aion_runtime.js")).unwrap();
        assert!(html.contains("startKeyShortcuts()"));
        assert!(html.contains("eventToKeyCombo("));
        assert!(html.contains("addEventListener('contextmenu'"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn desktop_ui_stdlib_components_layout_and_sim() {
        let src = r#"
#USE "aion/ui"

#M_Row:Row{id:str, name:str, status:str}
#S_tab:str = "all"
#S_rows:list<#M_Row> = [{id:"1", name:"Factura #101", status:"Pagada"}, {id:"2", name:"Factura #102", status:"Pendiente"}]
#C_count:i32 = COUNT(#S_rows)

#N_root:ROOT[pad_x:12, pad_y:12, w:100%, h:100%, bg:#F8FAFC]{#N_page}
#N_page:UiPage[max_w:1280, pad:12, gap:12]{#N_shell}
#N_shell:UiResponsiveRow[gap:12, align:start]{#N_side, #N_main}

#N_side:UiSidebar[title:"AION Studio", w:220, h:220]{#N_nav_docs, #N_nav_cfg}
#N_nav_docs:UiBtn[label:"Documentos", w:180, h:40] @tap->#S_tab="docs"
#N_nav_cfg:UiBtnTonal[label:"Ajustes", w:180, h:40] @tap->#S_tab="settings"

#N_main:FLEX[dir:col, justify:start, align:stretch, gap:12, w_mobile:100%, w_desktop:0, h:440, grow:1]{#N_tb, #N_tabs, #N_tbl}
#N_tb:UiToolbar[]{#N_tb_title, #N_tb_add}
#N_tb_title:TXT[size:16, weight:700, color:#0F172A]{"Registros ({#C_count})"}
#N_tb_add:UiIconBtn[icon:"add", label:"Nuevo", w:120, h:36] @tap->PUSH(#S_rows, {id:"3", name:"Factura #103", status:"Nueva"})

#N_tabs:UiTabs[]{#N_t_all, #N_t_paid}
#N_t_all:UiChip[label:"Todas", w:96, h:32] @tap->#S_tab="all"
#N_t_paid:UiChip[label:"Pagadas", w:96, h:32] @tap->#S_tab="paid"

#N_tbl:UiDataTable[title:"Facturas recientes", h:300]{#N_cols, #N_list}
#N_cols:FLEX[dir:row, justify:space_between, align:center, gap:8, pad_x:8, w:100%, h:28]{#N_c1, #N_c2}
#N_c1:TXT[size:12, weight:700, color:#64748B]{"Documento"}
#N_c2:TXT[size:12, weight:700, color:#64748B]{"Estado"}
#N_list:LIST[dir:col, gap:6, bind:#S_rows]{#N_row}
#N_row:FLEX[dir:row, justify:space_between, align:center, gap:8, pad:8, bg:#F8FAFC, r:8]{#N_r_name, #N_r_status}
#N_r_name:TXT[size:13, weight:600, color:#0F172A]{"{item.name}"}
#N_r_status:TXT[size:12, weight:600, color:#2563EB]{"{item.status}"}
"#;
        let prog = aion_parser::parse_program_with_stdlib(src).expect("parse desktop stdlib app");
        let reg = crate::build_registry(None).expect("registry");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "expected 0 errors (including mobile+desktop Taffy overflow), got: {:?}", rep.diagnostics);

        let sim_args = serde_json::json!({
            "steps": [
                { "tap": "#N_t_paid" },
                { "tap": "#N_tb_add" },
                { "tap": "#N_nav_cfg" }
            ],
            "assert": {
                "#S_tab": "settings",
                "#C_count": 3
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim failed: {sim_res}");
    }

    #[test]
    fn ui_sidebar_supports_logo_justify_and_pinned_footer() {
        let src = r#"
#USE "aion/ui"

#S_tab:str = "home"
#S_logged_out:bool = false

#N_root:ROOT[pad_x:12, pad_y:12, w:100%, h:100%, bg:#F8FAFC]{#N_page}
#N_page:UiPage[max_w:1280, pad:12, gap:12]{#N_shell}
#N_shell:UiResponsiveRow[gap:12, align:start]{#N_side, #N_main}

#N_logo:ICON[size:24, color:#38BDF8]{"star"}
#N_side:UiSidebar[title:"Monbai", logo:#N_logo, footer:#N_session, justify:space_between, w:240, h:320]{#N_nav_home, #N_nav_orders}
#N_nav_home:UiBtn[label:"Inicio", w:180, h:40] @tap->#S_tab="home"
#N_nav_orders:UiBtnTonal[label:"Pedidos", w:180, h:40] @tap->#S_tab="orders"

#N_session:FLEX[dir:col, justify:start, align:stretch, gap:8, pad:10, bg:#1E293B, r:10, w:100%, h:80]{#N_user_lbl, #N_logout_btn}
#N_user_lbl:TXT[size:12, weight:600, color:#CBD5E1]{"admin@monbai.mx"}
#N_logout_btn:UiBtnGhost[label:"Cerrar sesion", color:#F8FAFC, w:160, h:36] @tap->#S_logged_out=true

#N_main:FLEX[dir:col, justify:start, align:stretch, gap:12, w_mobile:100%, w_desktop:0, h:320, grow:1]{#N_body_lbl}
#N_body_lbl:TXT[size:16, weight:700, color:#0F172A]{"Vista: {#S_tab}"}
"#;
        let prog = aion_parser::parse_program_with_stdlib(src).expect("parse sidebar app");
        let reg = crate::build_registry(None).expect("registry");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(
            rep.ok,
            "expected 0 errors for UiSidebar with logo/justify/footer, got: {:?}",
            rep.diagnostics
        );

        let expanded = aion_ast::expand_components(&prog).expect("expand components");
        let side = expanded
            .nodes
            .iter()
            .find(|n| n.id.as_str() == "#N_side")
            .expect("expanded #N_side");
        match &side.kind {
            aion_ast::NodeKind::Ui(u) => {
                assert!(
                    u.args.iter().any(|a| matches!(
                        a,
                        aion_ast::UiArg::Named { key, value }
                            if key == "justify" && matches!(value.as_ref(), aion_ast::UiArg::Ident(v) if v == "space_between")
                    )),
                    "expected justify:space_between on expanded #N_side, got: {:?}",
                    u.args
                );
                match &u.body {
                    aion_ast::UiBody::Children(ch) => {
                        assert_eq!(ch.len(), 2, "expected [#N_top, #N_session], got: {ch:?}");
                        assert_eq!(ch[1].as_str(), "#N_session");
                    }
                    other => panic!("expected children on #N_side, got: {other:?}"),
                }
            }
            other => panic!("expected UI node for #N_side, got: {other:?}"),
        }

        let sim_args = serde_json::json!({
            "steps": [
                { "tap": "#N_nav_orders" },
                { "tap": "#N_logout_btn" }
            ],
            "assert": {
                "#S_tab": "orders",
                "#S_logged_out": true
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim failed: {sim_res}");
    }

    #[test]
    fn desktop_keychain_printing_and_sqlite_page_check_sim_and_codegen() {
        let src = r#"
#EXT:desk = "aion/desktop@1.0"
#EXT:db = "aion/sqlite@1.0"

#S_tok:str = "" @sensitive
#S_printers:list<str> = []
#S_printed:bool = false
#S_total:i32 = 0

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, justify:start, align:stretch, gap:8]{#N_btn_sec, #N_btn_prt, #N_btn_pg}
#N_btn_sec:BTN[w:180, h:40, r:8, bg:#2563EB]{#N_l1} @tap->{ desk.secret_set("aion.app", "ana", "s3cr3t"); #S_tok = desk.secret_get("aion.app", "ana") }
#N_l1:TXT[size:14, weight:600, color:#FFFFFF]{"Secret"}
#N_btn_prt:BTN[w:180, h:40, r:8, bg:#0D9488]{#N_l2} @tap->{ #S_printers = desk.list_printers(); #S_printed = desk.print_pdf("/tmp/quote.pdf", "Thermal") }
#N_l2:TXT[size:14, weight:600, color:#FFFFFF]{"Print"}
#N_btn_pg:BTN[w:180, h:40, r:8, bg:#334155]{#N_l3} @tap->{ db.open(":memory:"); db.exec("CREATE TABLE q (id INT)", []); db.exec("INSERT INTO q (id) VALUES (1)", []); let pg = db.query_page("SELECT id FROM q", [], 1, 10); #S_total = pg.total }
#N_l3:TXT[size:14, weight:600, color:#FFFFFF]{"Page"}
"#;
        let prog = aion_parser::parse_program(src).expect("parse desktop v1.1 app");
        let reg = crate::build_registry(None).expect("registry");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "expected 0 errors, got: {:?}", rep.diagnostics);

        let ipc_src = generate_desktop_ipc_module(true, true, true, true, true);
        assert!(ipc_src.contains("os_secret_set"));
        assert!(ipc_src.contains("os_secret_get"));
        assert!(ipc_src.contains("os_secret_del"));
        assert!(ipc_src.contains("os_list_printers"));
        assert!(ipc_src.contains("os_print_pdf"));
        assert!(ipc_src.contains("query_page"));
        assert!(ipc_src.contains("PRAGMA journal_mode = WAL"));
        assert!(ipc_src.contains("std::thread::spawn(move || {\n                handle_ipc_conn"));

        let sim_args = serde_json::json!({
            "desktop_mocks": {
                "printers": ["Thermal", "Laser"]
            },
            "steps": [
                { "tap": "#N_btn_sec" },
                { "tap": "#N_btn_prt" },
                { "tap": "#N_btn_pg" }
            ],
            "assert": {
                "#S_tok": "s3cr3t",
                "#S_printed": true,
                "#S_total": 1,
                "desktop_printed_count": 1,
                "desktop_secret:aion.app:ana": "s3cr3t"
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim failed: {sim_res}");
    }

    #[test]
    fn desktop_installer_scripts_updater_manifest_and_multiwindow_work() {
        let src = r##"
#EXT:desk = "aion/desktop@1.0"
#EXT:upd = "aion/updater@1.0"

#S_has_upd:bool = false
#S_upd_ver:str = ""
#S_win_ok:bool = false

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, justify:start, align:stretch, gap:8]{#N_btn_upd, #N_btn_win}
#N_btn_upd:BTN[w:180, h:40, r:8, bg:#2563EB]{#N_l1} @tap->{ let info = upd.check("https://updates.example.com/latest.json", "0.2.0"); #S_has_upd = info.available; #S_upd_ver = info.version } @err->TOAST("Update check failed")
#N_l1:TXT[size:14, weight:600, color:#FFFFFF]{"Check Update"}
#N_btn_win:BTN[w:180, h:40, r:8, bg:#0D9488]{#N_l2} @tap->{ #S_win_ok = desk.open_window("Cotizador", "#N_quote", 1024, 720) }
#N_l2:TXT[size:14, weight:600, color:#FFFFFF]{"Open Window"}
"##;
        let prog = aion_parser::parse_program(src).expect("parse updater/multiwindow app");
        let reg = crate::build_registry(None).expect("registry");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "expected 0 errors, got: {:?}", rep.diagnostics);

        let sim_args = serde_json::json!({
            "ext_mocks": {
                "upd.check": {
                    "available": true,
                    "version": "0.3.0",
                    "url": "https://updates.example.com/app-0.3.0.dmg",
                    "sha256": "abc123",
                    "notes": "Perf improvements"
                }
            },
            "steps": [
                { "tap": "#N_btn_upd" },
                { "tap": "#N_btn_win" }
            ],
            "assert": {
                "#S_has_upd": true,
                "#S_upd_ver": "0.3.0",
                "#S_win_ok": true,
                "desktop_windows_count": 1
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim failed: {sim_res}");

        let entry = generate_linux_desktop_entry("Mi App", "mi_app", "0.2.0");
        assert!(entry.contains("Exec=mi_app"));
        let ctrl = generate_linux_deb_control("mi-app", "Mi App", "0.2.0");
        assert!(ctrl.contains("Package: mi-app"));
        let iss = generate_windows_inno_script("Mi App", "mi_app", "0.2.0", "dev.aion.mi-app", Path::new("build/win"));
        assert!(iss.contains("OutputBaseFilename=mi_app-0.2.0-setup"));

        let ipc_src = generate_desktop_ipc_module(true, true, true, true, true);
        assert!(ipc_src.contains("open_window"));
        assert!(ipc_src.contains("dispatch_offline"));

        let out_dir = std::env::temp_dir().join(format!("aion_desk_dnd_{}", std::process::id()));
        let _ = fs::remove_dir_all(&out_dir);
        let opts = DesktopBuildOptions {
            app_name: "DnDApp".to_string(),
            out_dir: out_dir.clone(),
            generate_only: true,
            ..Default::default()
        };
        let res = build_desktop_app(&prog, &opts).expect("generate desktop project");
        assert!(res.ok);
        let main_rs = fs::read_to_string(out_dir.join("src").join("main.rs")).expect("main.rs");
        assert!(main_rs.contains("WindowEvent::DroppedFile"));
        assert!(main_rs.contains("aion:file-drop"));
        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn offline_ext_generates_desktop_ipc_runtime_and_ext_plugins_entry() {
        let src = r#"
#EXT:off = "aion/offline@1.0"
#S_online:bool = true
#S_cnt:i32 = 0

#ACT_ping {
  #S_online = off.is_online();
  off.cache_set("cid_1", "k", "{\"ok\":true}");
  #S_cnt = off.queue_count("cid_1")
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:160, h:42, r:8, bg:#2563EB]{#N_lbl} @tap->RUN(#ACT_ping)
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Check"}
"#;
        let prog = parse_program(src).expect("parse offline desktop app");
        let reg = crate::build_registry(None).expect("registry");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "expected 0 errors, got: {:?}", rep.diagnostics);

        let out_dir =
            std::env::temp_dir().join(format!("aion_desk_offline_{}", std::process::id()));
        let _ = fs::remove_dir_all(&out_dir);
        let opts = DesktopBuildOptions {
            app_name: "OfflineDesk".to_string(),
            out_dir: out_dir.clone(),
            generate_only: true,
            ..Default::default()
        };
        let res = build_desktop_app(&prog, &opts).expect("generate desktop offline project");
        assert!(res.ok);
        assert!(res.desktop_ipc, "expected desktop_ipc=true for aion/offline");

        let bundle_raw =
            fs::read_to_string(out_dir.join("assets/aion_bundle.json")).expect("aion_bundle.json");
        let bundle_json: serde_json::Value =
            serde_json::from_str(&bundle_raw).expect("parse bundle json");
        let off_plugin = &bundle_json["extPlugins"]["off"];
        assert_eq!(off_plugin["moduleId"], "aion/offline");
        assert_eq!(off_plugin["version"], "1.0.0");
        assert_eq!(off_plugin["builtin"], true);

        let runtime_js =
            fs::read_to_string(out_dir.join("assets/aion_runtime.js")).expect("aion_runtime.js");
        assert!(runtime_js.contains("invokeBuiltInOfflineExt"));
        assert!(runtime_js.contains("moduleId === 'aion/offline'"));

        let ipc_rs = fs::read_to_string(out_dir.join("src/desktop_ipc.rs")).expect("desktop_ipc.rs");
        assert!(ipc_rs.contains("dispatch_offline"));
        assert!(ipc_rs.contains("\"aion/offline\" => dispatch_offline"));

        let main_rs = fs::read_to_string(out_dir.join("src/main.rs")).expect("main.rs");
        assert!(main_rs.contains("mod desktop_ipc;"));
        assert!(main_rs.contains("window.__AION_DESKTOP_IPC__"));

        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn pdf_ext_generates_main_thread_ipc_and_async_let_runtime() {
        let src = r#"
#EXT:pdf = "aion/pdf@1.1"
#S_ok:bool = false

#ACT_export {
  let pdf_bytes = pdf.render_document({ page_size: "A4", margin: 36, blocks: [] })
  #S_ok = pdf.save_or_download(pdf_bytes, "quote.pdf")
}

#ACT_preview {
  let pdf_bytes = pdf.render_document({ page_size: "A4", margin: 36, blocks: [] })
  #S_ok = pdf.print_or_preview(pdf_bytes, "quote.pdf")
}

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_row}
#N_row:FLEX[dir:row, justify:start, align:center, gap:12]{#N_dl, #N_pr}
#N_dl:BTN[w:140, h:42, r:8, bg:#0F3D73]{#N_lbl_dl} @tap->RUN(#ACT_export) @err->TOAST("err")
#N_lbl_dl:TXT[size:14, weight:600, color:#FFFFFF]{"Descargar"}
#N_pr:BTN[w:140, h:42, r:8, bg:#2563EB]{#N_lbl_pr} @tap->RUN(#ACT_preview) @err->TOAST("err")
#N_lbl_pr:TXT[size:14, weight:600, color:#FFFFFF]{"Imprimir"}
"#;
        let prog = parse_program(src).expect("parse pdf demo");
        let reg = crate::build_registry(None).expect("registry");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "checker failed: {:?}", rep.diagnostics);

        let out_dir = std::env::temp_dir().join(format!("aion_pdf_ipc_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&out_dir);
        let opts = DesktopBuildOptions {
            app_name: "PdfDesk".to_string(),
            platform: DesktopPlatform::Macos,
            embed_backend: false,
            out_dir: out_dir.clone(),
            generate_only: true,
            ..Default::default()
        };
        let res = build_desktop_app(&prog, &opts).expect("build desktop pdf app");
        assert!(res.ok);
        assert!(res.desktop_ipc);
        assert!(!res.embedded_backend);

        let ipc_rs = fs::read_to_string(out_dir.join("src/desktop_ipc.rs")).expect("desktop_ipc.rs");
        assert!(ipc_rs.contains("fn dispatch_pdf("));
        assert!(ipc_rs.contains("DesktopCmd::SaveFile {"));
        assert!(ipc_rs.contains("open_pdf_in_os_viewer"));

        let main_rs = fs::read_to_string(out_dir.join("src/main.rs")).expect("main.rs");
        assert!(main_rs.contains("let webview ="));
        assert!(!main_rs.contains("let _webview ="));

        let runtime_js = fs::read_to_string(out_dir.join("assets/aion_runtime.js")).expect("aion_runtime.js");
        assert!(runtime_js.contains("invokeBuiltInPdfAction"));
        assert!(runtime_js.contains("method === 'save_or_download' || method === 'print_or_preview'"));
        assert!(runtime_js.contains("function _preparePdfRenderSpec("));
        assert!(runtime_js.contains("function _resolveLogoUrlToBytes("));
        assert!(runtime_js.contains("ctx.locals[act.name] = await invokeClientExt("));

        let _ = fs::remove_dir_all(&out_dir);
    }
