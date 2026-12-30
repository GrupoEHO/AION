pub mod checker;

pub use checker::{check_program, check_to_json_report};

#[cfg(test)]
mod tests {
    use super::*;
    use aion_ext::ExtRegistry;
    use aion_parser::parse_program;
    use std::path::Path;

    fn mock_registry() -> ExtRegistry {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../manifests");
        let mut reg = ExtRegistry::new();
        reg.register_manifest_file(&base.join("aion-mongo-1.2.0.json"))
            .unwrap();
        reg.register_manifest_file(&base.join("aion-firebase-auth-2.0.0.json"))
            .unwrap();
        reg.register_manifest_file(&base.join("aion-biometrics-1.0.0.json"))
            .unwrap();
        reg
    }

    const ARCHITECTURE_EXAMPLE: &str = r#"
// Configuración y módulos externos (intercambiables sin tocar el lenguaje)
#CFG:ENV{MONGO_URI, FB_PROJ_ID}
#EXT:db = "aion/mongo@1.2"
#EXT:auth = "aion/firebase-auth@2.0"

// Servidor HTTP genérico con soporte nativo Protobuf
#SRV0:HTTP[port:8080, proto:on]

// Middleware genérico (agnóstico al proveedor)
#MW0:PIPE(ctx) {
  let tok = ctx.hdr("Authorization")
  let usr = auth.verify(tok, CFG.FB_PROJ_ID) ? ERR(401, "invalid_token")
  ctx.set("uid", usr.uid) -> NEXT
}

// Modelo de contrato único (Backend + Protobuf + Frontend)
#M0:User{id:str, uid:str, pts:i32}

// Endpoint REST/Protobuf usando el servidor genérico y el driver externo
#API0:#SRV0.POST["/v1/pts", #MW0] IN{delta:i32} OUT{#M0} {
  db.connect(CFG.MONGO_URI)
  db.upd("users", {uid:ctx.get("uid")}, {$inc:{pts:in.delta}}) -> RET
}

// Frontend Multiplataforma (Web/Android/iOS)
#S0:i32=0
#N0:ROOT[0,0,100%,100%,#F8FAFC]{#N1}
#N1:FLEX[v,c,c,16]{#N2,#N3}
#N2:TXT[24,700,#0F172A]{"Puntos: {#S0}"}
#N3:BTN[160,48,8,#2563EB]{#N4} @tap->CALL(#API0,{delta:10})=>#S0=res.pts @err->TOAST("Error")
#N4:TXT[16,600,#FFFFFF]{"Sumar +10"}
"#;

    #[test]
    fn validates_full_architecture_example_with_zero_errors() {
        let prog = parse_program(ARCHITECTURE_EXAMPLE).expect("example should parse");
        let reg = mock_registry();
        let report = check_program(&prog, &reg);
        assert!(
            report.ok,
            "expected zero errors, got: {}",
            report.to_json_pretty().unwrap()
        );
        assert_eq!(report.error_count, 0);
    }

    #[test]
    fn emits_json_error_when_invoking_nonexistent_ext_method() {
        let src = r#"
#CFG:ENV{MONGO_URI, FB_PROJ_ID}
#EXT:db = "aion/mongo@1.2"
#EXT:auth = "aion/firebase-auth@2.0"
#SRV0:HTTP[port:8080, proto:on]
#M0:User{id:str, uid:str, pts:i32}
#API0:#SRV0.POST["/v1/pts"] IN{delta:i32} OUT{#M0} {
  db.connect(CFG.MONGO_URI)
  db.upsert_magic("users", {uid:"u1"}) -> RET
}
"#;
        let prog = parse_program(src).expect("should parse");
        let reg = mock_registry();
        let json_err = check_to_json_report(&prog, &reg).unwrap_err();
        let val: serde_json::Value = serde_json::from_str(&json_err).unwrap();

        assert_eq!(val["ok"], false);
        assert_eq!(val["error_count"], 1);
        let diag = &val["diagnostics"][0];
        assert_eq!(diag["code"], "E_EXT_METHOD_NOT_FOUND");
        assert_eq!(diag["phase"], "ext");
        assert_eq!(diag["node_id"], "#API0");
        assert_eq!(diag["found"], "db.upsert_magic");
        assert!(diag["expected"].as_str().unwrap().contains("upd("));
        assert!(diag["fix_hint"].as_str().unwrap().contains("aion/mongo"));
    }

    #[test]
    fn emits_json_error_when_ext_arg_type_mismatches() {
        let src = r#"
#CFG:ENV{FB_PROJ_ID}
#EXT:auth = "aion/firebase-auth@2.0"
#MW0:PIPE(ctx) {
  let usr = auth.verify(123, CFG.FB_PROJ_ID) ? ERR(401, "invalid_token")
  ctx.set("uid", usr.uid) -> NEXT
}
"#;
        let prog = parse_program(src).expect("should parse");
        let reg = mock_registry();
        let report = check_program(&prog, &reg);
        assert!(!report.ok);
        assert_eq!(report.diagnostics[0].code, "E_EXT_ARG_TYPE");
    }

    #[test]
    fn requires_err_handler_on_ui_api_calls() {
        let src = r#"
#SRV0:HTTP[port:8080, proto:on]
#M0:User{id:str, pts:i32}
#API0:#SRV0.POST["/v1/pts"] IN{delta:i32} OUT{#M0} {
  "ok" -> RET
}
#S0:i32=0
#N0:BTN[160,48,8,#2563EB]{} @tap->CALL(#API0,{delta:10})=>#S0=res.pts
"#;
        let prog = parse_program(src).expect("should parse");
        let reg = mock_registry();
        let report = check_program(&prog, &reg);
        assert!(!report.ok);
        assert_eq!(report.diagnostics[0].code, "E_MISSING_ERR_HANDLER");
        assert_eq!(report.diagnostics[0].node_id.as_deref(), Some("#N0"));
    }

    #[test]
    fn detects_circular_ui_and_model_references() {
        let src = r#"
#M0:A{b:#M1}
#M1:B{a:#M0}
#N0:FLEX[v,c,c,8]{#N1}
#N1:FLEX[v,c,c,8]{#N0}
"#;
        let prog = parse_program(src).expect("should parse");
        let reg = mock_registry();
        let report = check_program(&prog, &reg);
        assert!(!report.ok);
        let codes: Vec<&str> = report.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(codes.iter().filter(|&&c| c == "E_CIRCULAR_REF").count(), 2);
    }

    #[test]
    fn validates_all_primitive_types_and_signal_binding_mismatch() {
        let valid_src = r#"
#M0:Event{id:str, count:i32, ratio:f64, active:bool, payload:bytes, created_at:ts, tags:list<str>, meta:map<str,i32>}
#SRV0:HTTP[port:8080, proto:on]
#API0:#SRV0.GET["/v1/event"] OUT{#M0} {
  "ok" -> RET
}
#S0:str=""
#N0:BTN[100,40,4,#2563EB]{} @tap->CALL(#API0,{})=>#S0=res.id @err->TOAST("err")
"#;
        let prog = parse_program(valid_src).expect("should parse all primitive types");
        let reg = mock_registry();
        let report = check_program(&prog, &reg);
        assert!(report.ok, "unexpected errors: {:?}", report.diagnostics);

        // Binding an i32 field (`res.count`) into a str signal (`#S0`) must fail typecheck.
        let mismatch_src = r#"
#M0:Event{id:str, count:i32}
#SRV0:HTTP[port:8080, proto:on]
#API0:#SRV0.GET["/v1/event"] OUT{#M0} {
  "ok" -> RET
}
#S0:str=""
#N0:BTN[100,40,4,#2563EB]{} @tap->CALL(#API0,{})=>#S0=res.count @err->TOAST("err")
"#;
        let mismatch_prog = parse_program(mismatch_src).expect("should parse");
        let mismatch_report = check_program(&mismatch_prog, &reg);
        assert!(!mismatch_report.ok);
        assert_eq!(mismatch_report.diagnostics[0].code, "E_TYPE_MISMATCH");
    }

    #[test]
    fn emits_json_error_e_ui_overflow_for_500px_button_on_mobile() {
        let src = r#"
#N0:ROOT[0,0,100%,100%,#F8FAFC]{#N1}
#N1:FLEX[v,c,c,16]{#N2}
#N2:BTN[500,48,8,#2563EB]{}
"#;
        let prog = parse_program(src).expect("should parse");
        let reg = mock_registry();
        let json_err = check_to_json_report(&prog, &reg).unwrap_err();
        let val: serde_json::Value = serde_json::from_str(&json_err).unwrap();

        assert_eq!(val["ok"], false);
        let diag = &val["diagnostics"][0];
        assert_eq!(diag["code"], "E_UI_OVERFLOW");
        assert_eq!(diag["node_id"], "#N2");
        assert!(diag["message"].as_str().unwrap().contains("mobile"));
        assert!(diag["fix_hint"].as_str().unwrap().contains("390"));
    }

    #[test]
    fn validates_sel_dropdown_multi_tap_and_local_math() {
        let src = r#"
#S_moneda:str = "MXN"
#S_monto:f64 = 100.0
#S_tasa:f64 = 1.0
#S_total:f64 = 100.0
#N_root:ROOT[0,0,100%,100%,#F8FAFC]{#N_sel,#N_btn}
#N_sel:SEL[320,44,8,#FFFFFF,#S_moneda]{"MXN|Peso", "USD|Dolar"} @change->#S_total=#S_monto*#S_tasa
#N_btn:BTN[200,40,8,#2563EB]{} @tap->#S_tasa=0.055 @tap->#S_total=#S_monto*#S_tasa @tap->TOAST("ok")
"#;
        let prog = parse_program(src).expect("should parse SEL + multi tap");
        let reg = mock_registry();
        let report = check_program(&prog, &reg);
        assert!(report.ok, "{}", report.to_json_pretty().unwrap());
        let sel = prog.get(&aion_ast::NodeId::new("#N_sel")).unwrap();
        match &sel.kind {
            aion_ast::NodeKind::Ui(ui) => {
                assert!(matches!(&ui.body, aion_ast::UiBody::Options(o) if o.len() == 2));
            }
            _ => panic!("expected ui"),
        }
        let btn = prog.get(&aion_ast::NodeId::new("#N_btn")).unwrap();
        match &btn.kind {
            aion_ast::NodeKind::Ui(ui) => assert_eq!(ui.events.len(), 3),
            _ => panic!("expected ui"),
        }
        // Round trip through the canonical formatter.
        let again = parse_program(&aion_ast::format_program(&prog)).expect("reparse");
        assert_eq!(again.nodes.len(), prog.nodes.len());

        // Binding SEL to an undeclared signal must fail.
        let bad = src.replace("#S_moneda]{", "#S_nope]{");
        let bad_prog = parse_program(&bad).unwrap();
        assert!(!check_program(&bad_prog, &reg).ok);
    }

    #[test]
    fn enforces_14_base_primitives_and_validates_ext_ui_widgets_and_use_includes() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../manifests");
        let mut reg = mock_registry();
        reg.register_manifest_file(&base.join("aion-maps-1.0.0.json"))
            .unwrap();

        let valid_ext_widget = r#"
#EXT:maps = "aion/maps@1.0"
#N_root:ROOT[16,16,100%,100%,#F8FAFC]{#N_map}
#N_map:maps.MapView[320,240,19.43,-99.13,12]{}
"#;
        let prog = parse_program(valid_ext_widget).expect("parse ext widget");
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "{}", rep.to_json_pretty().unwrap());

        // Unknown widget outside the 14 base primitives must emit E_UNKNOWN_WIDGET.
        let bad_prim = r#"
#N_root:ROOT[0,0,100%,100%,#F8FAFC]{#N_cal}
#N_cal:CALENDAR[300,200]{}
"#;
        let bad_prog = parse_program(bad_prim).expect("parse");
        let bad_rep = check_program(&bad_prog, &reg);
        assert!(!bad_rep.ok);
        assert_eq!(bad_rep.diagnostics[0].code, "E_UNKNOWN_WIDGET");

        // Nonexistent widget on a valid #EXT must emit E_EXT_WIDGET_NOT_FOUND.
        let bad_ext = r#"
#EXT:maps = "aion/maps@1.0"
#N_root:ROOT[0,0,100%,100%,#F8FAFC]{#N_m}
#N_m:maps.Globe3D[300,200]{}
"#;
        let bad_ext_prog = parse_program(bad_ext).expect("parse");
        let bad_ext_rep = check_program(&bad_ext_prog, &reg);
        assert!(!bad_ext_rep.ok);
        assert_eq!(bad_ext_rep.diagnostics[0].code, "E_EXT_WIDGET_NOT_FOUND");
    }

    #[test]
    fn validates_ext_widget_named_props_events_and_typed_event_payloads() {
        let mut reg = mock_registry();
        reg.register_manifest_json(
            r#"{
                "abi": 1,
                "id": "aion/barcode",
                "ver": "1.0.0",
                "caps": ["ui", "camera"],
                "types": {
                    "BarcodeResult": { "code": "str", "format": "str" },
                    "BarcodeError": { "code": "str", "message": "str" }
                },
                "errs": ["E_PERMISSION_DENIED"],
                "fns": {},
                "widgets": {
                    "BarcodeScanner": {
                        "args": [
                            { "n": "w", "t": "i32" },
                            { "n": "h", "t": "i32" },
                            { "n": "torch", "t": "bool", "opt": true }
                        ],
                        "events": ["scan", "error"],
                        "event_payloads": {
                            "scan": "@BarcodeResult",
                            "error": "@BarcodeError"
                        }
                    }
                }
            }"#,
        )
        .unwrap();

        let ok_src = r#"
#EXT:bc = "aion/barcode@1.0"
#S_code:str = ""
#S_fmt:str = ""
#S_torch:bool = false
#N_root:ROOT[0,0,100%,100%,#0F172A]{#N_scan}
#N_scan:bc.BarcodeScanner[w:340, h:280, torch:#S_torch]{}
  @scan->{ #S_code = item.code; #S_fmt = item.format }
  @error->TOAST(item.message)
"#;
        let prog = parse_program(ok_src).expect("parse barcode widget");
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "{}", rep.to_json_pretty().unwrap());

        let bad_prop_src = r#"
#EXT:bc = "aion/barcode@1.0"
#N_root:ROOT[0,0,100%,100%,#0F172A]{#N_scan}
#N_scan:bc.BarcodeScanner[w:340, h:280, flash:true]{}
"#;
        let bad_prop_rep = check_program(&parse_program(bad_prop_src).unwrap(), &reg);
        assert!(!bad_prop_rep.ok);
        assert!(bad_prop_rep.diagnostics.iter().any(|d| d.code == "E_UNKNOWN_UI_PROP"));

        let bad_event_src = r#"
#EXT:bc = "aion/barcode@1.0"
#S_code:str = ""
#N_root:ROOT[0,0,100%,100%,#0F172A]{#N_scan}
#N_scan:bc.BarcodeScanner[w:340, h:280]{} @barcode_read->#S_code="x"
"#;
        let bad_event_rep = check_program(&parse_program(bad_event_src).unwrap(), &reg);
        assert!(!bad_event_rep.ok);
        assert!(bad_event_rep.diagnostics.iter().any(|d| d.code == "E_UNKNOWN_EXT_EVENT"));
    }

    #[test]
    fn validates_sw_img_and_std_functions_fmt_time_fmt_money_sum_count_round() {
        let src = r#"
#M_Gasto:Gasto{id:str, concepto:str, monto:f64}
#S_gastos:list<#M_Gasto> = [{id:"1", concepto:"Renta", monto:8500.0}]
#S_msi:bool = false
#S_lbl_total:str = "$0.00"
#S_lbl_time:str = "05:00"
#S_n:i32 = 0
#S_avg:f64 = 0.0
#N_root:ROOT[16,16,100%,100%,#F8FAFC]{#N_col}
#N_col:FLEX[v,s,c,10]{#N_img,#N_sw,#N_btn,#N_txt}
#N_img:IMG[64,64,12,cover]{"https://example.com/logo.png"}
#N_sw:SW[52,30,#CBD5E1,#16A34A,#S_msi] @change->#S_lbl_time=FMT_TIME(300)
#N_btn:BTN[220,44,8,#2563EB]{#N_btn_t}
  @tap->#S_lbl_total=FMT_MONEY(SUM(#S_gastos, "monto"), "$")
  @tap->#S_n=COUNT(#S_gastos)
  @tap->#S_avg=ROUND(SUM(#S_gastos, "monto") / 2.0, 2)
#N_btn_t:TXT[14,600,#FFFFFF]{"Calcular"}
#N_txt:TXT[16,600,#0F172A]{"{#S_lbl_total} ({#S_n}) · {#S_lbl_time}"}
"#;
        let prog = parse_program(src).expect("parse SW/IMG/std");
        let reg = mock_registry();
        let report = check_program(&prog, &reg);
        assert!(report.ok, "{}", report.to_json_pretty().unwrap());
    }

    #[test]
    fn validates_countdown_timer_example_with_tick_guards_modal_ring_and_alarm() {
        let src = include_str!("../../../examples/countdown_timer.aion");
        let prog = parse_program(src).expect("countdown example must parse");
        let reg = mock_registry();
        let report = check_program(&prog, &reg);
        assert!(report.ok, "{}", report.to_json_pretty().unwrap());
        assert_eq!(report.warning_count, 0, "{}", report.to_json_pretty().unwrap());

        let root = prog.get(&aion_ast::NodeId::new("#N_root")).unwrap();
        match &root.kind {
            aion_ast::NodeKind::Ui(ui) => {
                assert_eq!(ui.events.len(), 2);
                assert!(ui.events.iter().all(|e| e.event == "tick" && e.guard.is_some()));
            }
            _ => panic!("expected ui"),
        }

        // Canonical formatter must preserve guards and re-check cleanly with zero warnings.
        let formatted = aion_ast::format_program(&prog);
        assert!(formatted.contains("@tick if "));
        let again = parse_program(&formatted).expect("formatted countdown must re-parse");
        let again_rep = check_program(&again, &reg);
        assert!(again_rep.ok);
        assert_eq!(again_rep.warning_count, 0);

        // Guards are type-checked: unknown identifier inside a guard must fail.
        let bad = src.replacen("@tick if #S_running &&", "@tick if nope &&", 1);
        let bad_prog = parse_program(&bad).unwrap();
        assert!(!check_program(&bad_prog, &reg).ok);
    }

    #[test]
    fn accepts_every_persist_syntax_variant() {
        let reg = mock_registry();
        for decl in [
            "#S_a:i32=0 @persist",
            "#S_a:i32 = 0 @persist",
            "#S_a:str=\"\" @persist",
            "#S_a:list<str>=[] @persist",
            "#S_a:list<str> = [] @persist",
            "#S_a:map<str,i32>={} @persist",
            "#S_a:i32=0",
        ] {
            let src = format!("{decl}\n#S_b:bool=false\n");
            let prog = parse_program(&src).unwrap_or_else(|e| panic!("`{decl}` failed: {e:?}"));
            assert!(check_program(&prog, &reg).ok, "`{decl}` failed check");
            assert_eq!(prog.nodes.len(), 2);
        }
    }

    #[test]
    fn validates_semantic_ids_persist_init_and_dynamic_list_with_push_remove() {
        let src = r#"
#SRV0:HTTP[port:8080, proto:on]
#M_Gasto:Gasto{concepto:str, monto:f64}
#API_list:#SRV0.GET["/v1/gastos"] OUT{list<#M_Gasto>} {
  [] -> RET
}
#S_concepto:str=""
#S_gastos:list<#M_Gasto>=[{concepto:"Renta", monto:8500.0}] @persist

#N_root:ROOT[16,16,100%,100%,#F8FAFC]{#N_main} @init->CALL(#API_list,{})=>#S_gastos=res @err->TOAST("Error cargando")
#N_main:FLEX[v,s,st,12]{#N_inp,#N_add,#N_list}
#N_inp:INP[280,44,8,#FFFFFF,#S_concepto]{"Concepto..."}
#N_add:BTN[180,44,8,#2563EB]{#N_add_txt} @tap->PUSH(#S_gastos,{concepto:#S_concepto, monto:150.0})
#N_add_txt:TXT[14,600,#FFFFFF]{"Agregar"}
#N_list:LIST[v,8,#S_gastos]{#N_row}
#N_row:FLEX[h,sb,c,8]{#N_item_lbl,#N_del}
#N_item_lbl:TXT[14,500,#0F172A]{"{item.concepto}: ${item.monto}"}
#N_del:BTN[80,32,6,#DC2626]{#N_del_txt} @tap->REMOVE(#S_gastos,index)
#N_del_txt:TXT[12,600,#FFFFFF]{"Borrar"}
"#;
        let prog = parse_program(src).expect("should parse v0.2 features");
        let reg = mock_registry();
        let report = check_program(&prog, &reg);
        assert!(
            report.ok,
            "expected zero errors, got: {}",
            report.to_json_pretty().unwrap()
        );

        // Round-trip canonical unparser test
        let formatted = aion_ast::format_program(&prog);
        let reparsed = parse_program(&formatted).expect("formatted output must re-parse cleanly");
        let report2 = check_program(&reparsed, &reg);
        assert!(report2.ok, "reparsed program must pass static checker");

        // Typo in `{item.inexistente}` must trigger E_UNKNOWN_FIELD
        let bad = src.replace("{item.monto}", "{item.inexistente}");
        let bad_prog = parse_program(&bad).expect("should parse");
        let bad_report = check_program(&bad_prog, &reg);
        assert!(!bad_report.ok);
        assert_eq!(bad_report.diagnostics[0].code, "E_UNKNOWN_FIELD");
    }

    #[test]
    fn validates_std_and_ext_icon_packs() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../manifests");
        let mut reg = mock_registry();
        reg.register_manifest_file(&base.join("aion-icons-brand-1.0.0.json"))
            .unwrap();

        let ok_src = r#"
#EXT:brand = "aion/icons-brand@1.0"
#S_ic:str="play"
#N0:ROOT[16,16,100%,100%,#F8FAFC]{#N1}
#N1:FLEX[h,c,c,12]{#N2,#N3,#N4}
#N2:ICON[24,#0F172A]{"home"}
#N3:ICON[28,#EF4444]{"brand:rocket"}
#N4:ICON[24,#2563EB]{"{#S_ic}"}
"#;
        let prog = parse_program(ok_src).expect("should parse ICON widgets");
        let report = check_program(&prog, &reg);
        assert!(
            report.ok,
            "expected zero errors, got: {}",
            report.to_json_pretty().unwrap()
        );
        let icons = aion_ext::collect_program_icons(&prog, &reg);
        assert!(icons.contains_key("home"));
        assert!(icons.contains_key("brand:rocket"));

        let bad_std = ok_src.replace("\"home\"", "\"nonexistent_icon\"");
        let bad_prog = parse_program(&bad_std).expect("parse");
        let bad_rep = check_program(&bad_prog, &reg);
        assert!(!bad_rep.ok);
        assert_eq!(bad_rep.diagnostics[0].code, "E_UNKNOWN_ICON");

        let bad_ext = ok_src.replace("\"brand:rocket\"", "\"brand:missing_icon\"");
        let bad_prog2 = parse_program(&bad_ext).expect("parse");
        let bad_rep2 = check_program(&bad_prog2, &reg);
        assert!(!bad_rep2.ok);
        assert_eq!(bad_rep2.diagnostics[0].code, "E_UNKNOWN_ICON");
    }

    #[test]
    fn validates_canvas_primitive_with_draw_ops_and_pointer_events() {
        let src = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/canvas_paint.aion"),
        )
        .expect("read canvas_paint.aion");
        let prog = parse_program(&src).expect("parse canvas_paint.aion");
        let reg = mock_registry();
        let report = check_program(&prog, &reg);
        assert!(
            report.ok,
            "expected zero errors for canvas_paint.aion, got: {}",
            report.to_json_pretty().unwrap()
        );
    }

    #[test]
    fn validates_ai_first_features_named_props_computed_actions_blocks_and_cmp() {
        let src = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/countdown_ai_first.aion"),
        )
        .expect("read countdown_ai_first.aion");
        let prog = parse_program(&src).expect("parse countdown_ai_first.aion");
        let reg = mock_registry();
        let report = check_program(&prog, &reg);
        assert!(
            report.ok,
            "expected zero errors for countdown_ai_first.aion, got: {}",
            report.to_json_pretty().unwrap()
        );

        // Round-trip canonical unparser preserves #C, #ACT, #CMP, named props, and block actions
        let formatted = aion_ast::format_program(&prog);
        let reparsed = parse_program(&formatted).expect("formatted countdown_ai_first must re-parse");
        let report2 = check_program(&reparsed, &reg);
        assert!(report2.ok, "reparsed countdown_ai_first must pass check");
    }

    #[test]
    fn rejects_readonly_computed_assignment_strict_bools_unknown_ui_prop_and_bad_canvas_ops() {
        let reg = mock_registry();

        // 1. Assigning to read-only computed signal #C_pct -> E_READONLY_SIGNAL
        let readonly_src = r#"
#S_a:i32 = 10
#C_double:i32 = #S_a * 2
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#FFFFFF]{#N_btn}
#N_btn:BTN[w:120, h:44, r:8, bg:#2563EB]{#N_lbl} @tap -> #C_double = 99
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Fail"}
"#;
        let rep = check_program(&parse_program(readonly_src).unwrap(), &reg);
        assert!(!rep.ok);
        assert!(rep.diagnostics.iter().any(|d| d.code == "E_READONLY_SIGNAL"));

        // 2. Strict booleans: non-bool guard & non-bool MODAL signal -> E_TYPE_MISMATCH
        let bad_bool_src = r#"
#S_flag:i32 = 1
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#FFFFFF]{#N_btn, #N_mod}
#N_btn:BTN[w:120, h:44, r:8, bg:#2563EB]{#N_lbl} @tap if #S_flag -> #S_flag = 0
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Go"}
#N_mod:MODAL[open:#S_flag]{#N_dlg}
#N_dlg:FLEX[dir:v, gap:8, pad:12, bg:#FFFFFF, r:8, w:200, h:100]{}
"#;
        let rep2 = check_program(&parse_program(bad_bool_src).unwrap(), &reg);
        assert!(!rep2.ok);
        let type_errs: Vec<_> = rep2
            .diagnostics
            .iter()
            .filter(|d| d.code == "E_TYPE_MISMATCH")
            .collect();
        assert!(type_errs.len() >= 2, "expected strict bool errors for guard and MODAL");

        // 3. Unknown named UI prop -> E_UNKNOWN_UI_PROP
        let bad_prop_src = r#"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#FFFFFF]{#N_btn}
#N_btn:BTN[w:120, h:44, background:#2563EB]{}
"#;
        let rep3 = check_program(&parse_program(bad_prop_src).unwrap(), &reg);
        assert!(!rep3.ok);
        assert!(rep3.diagnostics.iter().any(|d| d.code == "E_UNKNOWN_UI_PROP"));

        // 4. Static CANVAS op validation rejects unknown field `radius` instead of `r`
        let bad_canvas_src = r#"
#S_cmds:list<map<str,any>> = [{op:"rect", x:0, y:0, w:100, h:50, radius:12}]
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#FFFFFF]{#N_c}
#N_c:CANVAS[w:300, h:200, bg:#0F172A, bind:#S_cmds]
"#;
        let rep4 = check_program(&parse_program(bad_canvas_src).unwrap(), &reg);
        assert!(!rep4.ok);
        assert!(rep4
            .diagnostics
            .iter()
            .any(|d| d.code == "E_CANVAS_UNKNOWN_FIELD"));

        // 5. suggested_patch is emitted on E_MISSING_ERR_HANDLER and E_UI_OVERFLOW
        let missing_err_src = r#"
#SRV0:HTTP[port:8080, proto:on]
#M0:Res{ok:bool}
#API0:#SRV0.GET["/v1/ping"] OUT{#M0} { {ok:true} -> RET }
#N0:ROOT[pad:0, w:100%, h:100%, bg:#FFFFFF]{#N1}
#N1:BTN[w:500, h:44, r:8, bg:#2563EB]{} @tap->CALL(#API0,{})
"#;
        let rep5 = check_program(&parse_program(missing_err_src).unwrap(), &reg);
        assert!(!rep5.ok);
        let err_diag = rep5
            .diagnostics
            .iter()
            .find(|d| d.code == "E_MISSING_ERR_HANDLER")
            .expect("missing err diag");
        assert!(err_diag.suggested_patch.is_some());
        let ovf_diag = rep5
            .diagnostics
            .iter()
            .find(|d| d.code == "E_UI_OVERFLOW")
            .expect("overflow diag");
        assert!(ovf_diag.suggested_patch.is_some());
    }

    #[test]
    fn validates_backend_fn_control_flow_jobs_tasks_and_rejects_errors() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../manifests");
        let mut reg = ExtRegistry::new();
        reg.register_manifest_file(&base.join("aion-crypto-1.0.0.json")).unwrap();
        reg.register_manifest_file(&base.join("aion-http-1.0.0.json")).unwrap();
        reg.register_manifest_file(&base.join("aion-sqlite-1.0.0.json")).unwrap();
        reg.register_manifest_file(&base.join("aion-fs-1.0.0.json")).unwrap();
        reg.register_manifest_file(&base.join("aion-dotenv-1.0.0.json")).unwrap();

        let valid_src = r#"
#CFG:ENV{TN_SECRET, DB_PATH}
#EXT:crypto = "aion/crypto@1.0"
#EXT:http = "aion/http@1.0"
#EXT:db = "aion/sqlite@1.0"
#EXT:fs = "aion/fs@1.0"
#EXT:dotenv = "aion/dotenv@1.0"

#SRV0:HTTP[port:8080, proto:on]
#M_Prod:Product{sku:str, name:str, price:f64}

#MW_hmac:PIPE(ctx) {
  let sig = ctx.hdr("x-linkedstore-hmac-sha256")
  let ok = crypto.verify_hmac_sha256(ctx.raw_body_str(), CFG.TN_SECRET, sig, "hex")
  if !ok {
    -> ERR(401, "invalid_hmac")
  }
  ctx.set("verified", true) -> NEXT
}

#FN_transform(raw:map<str,any>, rate:f64) -> #M_Prod {
  let price = ROUND(raw.precio * rate, 2)
  {sku: TRIM(raw.sku), name: UPPER(raw.name), price: price} -> RET
}

#API_order:#SRV0.POST["/orders/created", #MW_hmac] IN{items:list<any>} OUT{count:i32} {
  let mut total = 0
  for it, idx in in.items {
    if ctx.is_cancelled() {
      break
    }
    let p = #FN_transform(it, 1.16)
    total = total + 1
  }
  {count: total} -> RET
}

#JOB_sync:CRON[schedule:"30 12 */2 * *", overlap:skip] {
  db.open(CFG.DB_PATH)
  fs.append_line("cron_last_run.log", "ok") -> RET
}

#JOB_inv:EVERY[interval:"12h", overlap:cancel_prev] {
  let resp = http.get("https://api.example.com/inv", {}, 5000)
  resp.status -> RET
}

#TASK_manual:CLI[flag:"--manual-sync", desc:"Manual catalog sync"] {
  db.open(CFG.DB_PATH)
  {ok: true} -> RET
}
"#;
        let prog = parse_program(valid_src).expect("valid backend program should parse");
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "unexpected errors: {:?}", rep.diagnostics);

        // Formatting round-trip preserves valid syntax
        let formatted = aion_ast::format_program(&prog);
        let reparsed = parse_program(&formatted).expect("formatted backend program should reparse");
        assert!(check_program(&reparsed, &reg).ok);

        // Static rejections: immutable reassignment, break outside loop, invalid cron, invalid duration
        let bad_src = r#"
#SRV0:HTTP[port:8080]
#API_bad:#SRV0.GET["/bad"] {
  let x = 1
  x = 2
  break
  x -> RET
}
#JOB_bad_cron:CRON[schedule:"not-a-cron"] { 1 -> RET }
#JOB_bad_dur:EVERY[interval:"12x"] { 1 -> RET }
"#;
        let bad_rep = check_program(&parse_program(bad_src).unwrap(), &reg);
        assert!(!bad_rep.ok);
        let codes: Vec<&str> = bad_rep.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_IMMUTABLE_VAR"), "got {codes:?}");
        assert!(codes.contains(&"E_OUTSIDE_LOOP"), "got {codes:?}");
        assert!(codes.contains(&"E_INVALID_CRON"), "got {codes:?}");
        assert!(codes.contains(&"E_INVALID_DURATION"), "got {codes:?}");
    }

    #[test]
    fn validates_regex_sleep_and_cross_job_cancels() {
        let reg = ExtRegistry::new();
        let valid_src = r#"
#SRV0:HTTP[port:8080]
#FN_clean(html:str) -> str {
  let no_tags = REGEX_REPLACE(html, "<[^>]+>", "")
  let has_mail = REGEX_MATCH(no_tags, "[a-z]+@syscom\\.mx")
  let hits = REGEX_FIND(no_tags, "[0-9]+")
  if has_mail {
    SLEEP(500)
  }
  TRIM(no_tags) -> RET
}
#JOB_inv:EVERY[interval:"12h", overlap:cancel_prev] {
  LOG("Iniciando inventario")
  LOG("Nivel de prueba", "DEBUG")
  SLEEP(1000)
  1 -> RET
}
#JOB_full:CRON[schedule:"30 12 */2 * *", overlap:skip, cancels:#JOB_inv] {
  #FN_clean("<p>Hola</p>") -> RET
}
"#;
        let prog = parse_program(valid_src).expect("should parse regex, sleep, and cancels");
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "unexpected diagnostics: {:?}", rep.diagnostics);

        // Format round-trip preserves cancels:#JOB_inv
        let formatted = aion_ast::format_program(&prog);
        let reparsed = parse_program(&formatted).expect("formatted should reparse");
        assert!(check_program(&reparsed, &reg).ok);

        let bad_src = r#"
#SRV0:HTTP[port:8080, mode:invalid_mode]
#FN_bad_rx(s:str) -> str {
  LOG()
  LOG("bad level", 123)
  SLEEP("not-ms")
  REGEX_REPLACE(s, "[unclosed", "") -> RET
}
#JOB_self:EVERY[interval:"10s", cancels:#JOB_self] { 1 -> RET }
#JOB_missing:EVERY[interval:"10s", cancels:#JOB_ghost] { 1 -> RET }
"#;
        let bad_rep = check_program(&parse_program(bad_src).unwrap(), &reg);
        assert!(!bad_rep.ok);
        let codes: Vec<&str> = bad_rep.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_INVALID_REGEX"), "got {codes:?}");
        assert!(codes.contains(&"E_TYPE_MISMATCH"), "got {codes:?}");
        assert!(codes.contains(&"E_INVALID_PROP"), "got {codes:?}");
        assert!(codes.contains(&"E_UNDEF_REF"), "got {codes:?}");
        assert!(
            bad_rep.diagnostics.iter().any(|d| d.message.contains("invalid_mode")),
            "expected invalid #SRV mode diagnostic"
        );
    }

    #[test]
    fn positional_ui_args_emit_deprecation_warning_and_fmt_canonicalizes_to_zero_warnings() {
        let reg = mock_registry();
        let legacy_src = r#"
#S_val:i32 = 10
#CMP_Badge(label:str) {
  #N_box:FLEX[h,c,c,6]{#N_txt}
  #N_txt:TXT[12,600,#0F172A]{"{label}"}
}
#N_root:ROOT[16,16,100%,100%,#F8FAFC]{#N_col}
#N_col:FLEX[v,s,c,12]{#N_badge,#N_btn}
#N_badge:CMP_Badge[label:"OK"]
#N_btn:BTN[140,44,8,#2563EB]{#N_lbl} @tap->#S_val=#S_val+1
#N_lbl:TXT[14,600,#FFFFFF]{"Sumar ({#S_val})"}
"#;
        let prog = parse_program(legacy_src).expect("legacy source must still parse");
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "warnings must not fail check: {:?}", rep.diagnostics);
        assert_eq!(rep.error_count, 0);
        // #CMP_Badge + #N_root + #N_col + #N_btn + #N_lbl = 5 warnings (not #N_badge)
        assert_eq!(rep.warning_count, 5, "got: {:?}", rep.diagnostics);
        assert!(rep
            .diagnostics
            .iter()
            .all(|d| d.code == "W_POSITIONAL_UI_ARGS" && d.suggested_patch.is_some()));

        let canonical_src = aion_ast::format_program(&prog);
        assert!(canonical_src.contains("BTN[w:140, h:44, r:8, bg:#2563EB]"), "got:\n{canonical_src}");
        assert!(canonical_src.contains("ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]"));
        let rep2 = check_program(&parse_program(&canonical_src).expect("reparse"), &reg);
        assert!(rep2.ok);
        assert_eq!(rep2.warning_count, 0, "got: {:?}", rep2.diagnostics);

        // Every repository example and stdlib/ui.aion must be 100% canonical (0 errors, 0 warnings).
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut reg = reg;
        if let Ok(m_json) = std::fs::read_to_string(base.join("manifests/aion-charts-1.0.0.json")) {
            let _ = reg.register_manifest_json(&m_json);
        }
        if let Ok(m_json) = std::fs::read_to_string(base.join("manifests/aion-pdf-1.1.0.json")) {
            let _ = reg.register_manifest_json(&m_json);
        }
        if let Ok(m_json) =
            std::fs::read_to_string(base.join("manifests/aion-firebase-analytics-1.0.0.json"))
        {
            let _ = reg.register_manifest_json(&m_json);
        }
        let mut files_to_check = vec![base.join("stdlib/ui.aion")];
        if let Ok(entries) = std::fs::read_dir(base.join("examples")) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) == Some("aion") {
                    files_to_check.push(p);
                }
            }
        }
        files_to_check.sort();
        assert!(files_to_check.len() >= 2, "expected stdlib/ui.aion and examples/*.aion");
        for path in files_to_check {
            let rel = path.strip_prefix(&base).unwrap_or(&path).display().to_string();
            let content = std::fs::read_to_string(&path).expect(&rel);
            let p = aion_parser::parse_program_with_stdlib(&content)
                .unwrap_or_else(|e| panic!("{rel} parse failed: {e:?}"));
            let r = check_program(&p, &reg);
            assert!(r.ok, "{rel} check failed: {}", r.to_json_pretty().unwrap());
            let positional_warnings: Vec<_> = r
                .diagnostics
                .iter()
                .filter(|d| d.code == "W_POSITIONAL_UI_ARGS")
                .collect();
            assert_eq!(
                positional_warnings.len(),
                0,
                "{rel} must have 0 deprecation warnings: {}",
                r.to_json_pretty().unwrap()
            );
        }
    }

    #[test]
    fn opt_in_persist_and_sensitive_signal_diagnostics() {
        let reg = ExtRegistry::default();

        // 1. Combining @sensitive and @persist is a hard error with deterministic UPSERT patch
        let bad_combo = r##"
#S_token:str = "" @sensitive @sensitive @persist
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{}
"##;
        let rep = check_program(&parse_program(bad_combo).expect("parse"), &reg);
        assert!(!rep.ok);
        let err = rep
            .diagnostics
            .iter()
            .find(|d| d.code == "E_SENSITIVE_PERSIST")
            .expect("expected E_SENSITIVE_PERSIST");
        assert!(err.suggested_patch.is_some());
        let patch_code = err.suggested_patch.as_ref().unwrap()["code"].as_str().unwrap();
        assert!(patch_code.contains("@sensitive") && !patch_code.contains("@persist"), "got: {patch_code}");

        // 2. Unmarked password / auth signals emit W_UNMARKED_SENSITIVE_SIGNAL; with @persist emit E_SENSITIVE_PERSIST
        let unmarked = r##"
#SRV_ext:REMOTE[url:"https://api.example.com", auth:#S_bearer]
#S_bearer:str = ""
#S_pass:str = ""
#S_api_key:str = "" @persist
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_pw}
#N_pw:INP[w:200, h:40, r:8, bg:#FFFFFF, bind:#S_pass, type:"password"]{"Password"}
"##;
        let rep2 = check_program(&parse_program(unmarked).expect("parse"), &reg);
        assert!(!rep2.ok, "persisting #S_api_key must fail");
        assert!(rep2.diagnostics.iter().any(|d| d.code == "E_SENSITIVE_PERSIST" && d.node_id.as_deref() == Some("#S_api_key")));
        let unmarked_ids: Vec<_> = rep2
            .diagnostics
            .iter()
            .filter(|d| d.code == "W_UNMARKED_SENSITIVE_SIGNAL")
            .filter_map(|d| d.node_id.as_deref())
            .collect();
        assert!(unmarked_ids.contains(&"#S_bearer"), "got: {unmarked_ids:?}");
        assert!(unmarked_ids.contains(&"#S_pass"), "got: {unmarked_ids:?}");

        // 3. Interpolating @sensitive in TOAST emits W_SENSITIVE_EXPOSURE
        let leak = r##"
#S_secret:str = "xyz" @sensitive
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->TOAST("Secret: {#S_secret}")
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Leak"}
"##;
        let rep3 = check_program(&parse_program(leak).expect("parse"), &reg);
        assert!(rep3.ok);
        assert!(rep3.diagnostics.iter().any(|d| d.code == "W_SENSITIVE_EXPOSURE"));

        // 4. Clean opt-in @persist + @sensitive passes with 0 errors, 0 warnings, and roundtrips
        let clean = r##"
#S_theme:str = "dark" @persist
#S_token:str = "" @sensitive @sensitive
#S_draft:str = ""
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{}
"##;
        let prog = parse_program(clean).expect("parse clean");
        let rep4 = check_program(&prog, &reg);
        assert!(rep4.ok && rep4.warning_count == 0, "got: {:?}", rep4.diagnostics);
        let formatted = aion_ast::format_program(&prog);
        assert!(formatted.contains("#S_theme:str = \"dark\" @persist"));
        assert!(formatted.contains("#S_token:str = \"\" @sensitive"));
        assert!(formatted.contains("#S_draft:str = \"\"\n"));
    }

    #[test]
    fn validates_collection_std_fields_canvas_types_model_completeness_and_api_io() {
        let reg = ExtRegistry::new();

        // 1. Collection stdlib helpers validate list arg, model field names, numeric sum fields, match types, and sort dir
        let bad_collections = r##"
#M_Expense:Expense{id:str, category:str, amount:f64}
#S_expenses:list<#M_Expense> = []
#S_not_list:i32 = 5
#C_bad_sum_field:f64 = SUM(#S_expenses, "amnt")
#C_bad_sum_non_num:f64 = SUM(#S_expenses, "category")
#C_bad_sum_where:f64 = SUM_WHERE(#S_expenses, "amount", "cat", "food")
#C_bad_filter_match:list<#M_Expense> = FILTER(#S_expenses, "amount", "not_a_number")
#C_bad_sort_dir:list<#M_Expense> = SORT_BY(#S_expenses, "amount", "sideways")
#C_bad_count:i32 = COUNT(#S_not_list)
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{}
"##;
        let rep = check_program(&parse_program(bad_collections).expect("parse"), &reg);
        assert!(!rep.ok);
        let codes: Vec<(&str, Option<&str>)> = rep
            .diagnostics
            .iter()
            .map(|d| (d.code.as_str(), d.node_id.as_deref()))
            .collect();
        assert!(codes.contains(&("E_UNKNOWN_FIELD", Some("#C_bad_sum_field"))), "got: {codes:?}");
        assert!(codes.contains(&("E_TYPE_MISMATCH", Some("#C_bad_sum_non_num"))), "got: {codes:?}");
        assert!(codes.contains(&("E_UNKNOWN_FIELD", Some("#C_bad_sum_where"))), "got: {codes:?}");
        assert!(codes.contains(&("E_TYPE_MISMATCH", Some("#C_bad_filter_match"))), "got: {codes:?}");
        assert!(codes.contains(&("E_INVALID_PROP", Some("#C_bad_sort_dir"))), "got: {codes:?}");
        assert!(codes.contains(&("E_TYPE_MISMATCH", Some("#C_bad_count"))), "got: {codes:?}");

        // 2. CANVAS field types are statically checked
        let bad_canvas = r##"
#S_cmds:list<map<str, any>> = [{op:"circle", cx:"oops", cy:50, r:20, fill:123}]
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_cv}
#N_cv:CANVAS[w:300, h:200, bg:#0F172A, bind:#S_cmds]
"##;
        let rep2 = check_program(&parse_program(bad_canvas).expect("parse"), &reg);
        assert!(!rep2.ok);
        let type_errs: Vec<_> = rep2
            .diagnostics
            .iter()
            .filter(|d| d.code == "E_TYPE_MISMATCH")
            .collect();
        assert!(type_errs.len() >= 2, "expected type errors for cx and fill, got: {:?}", rep2.diagnostics);

        // 3. Model object literals must include all required fields (E_MISSING_FIELD)
        let missing_model_field = r##"
#M_Item:Item{id:str, name:str, price:f64}
#S_items:list<#M_Item> = []
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->PUSH(#S_items, {id:"1", name:"Pen"})
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Add"}
"##;
        let rep3 = check_program(&parse_program(missing_model_field).expect("parse"), &reg);
        assert!(!rep3.ok);
        assert!(
            rep3.diagnostics.iter().any(|d| d.code == "E_MISSING_FIELD" && d.message.contains("price")),
            "expected E_MISSING_FIELD for price, got: {:?}",
            rep3.diagnostics
        );

        // 4. CALL rejects unknown IN fields and statically checks inline OUT{field:type}
        let bad_api_io = r##"
#SRV_api:REMOTE[url:"https://api.example.com"]
#API_calc:#SRV_api.POST["/calc"] IN{amount:f64} OUT{total:f64, ok:bool}
#S_total:f64 = 0.0
#S_flag:i32 = 0
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_b1, #N_b2, #N_b3}
#N_b1:BTN[w:120, h:40, r:8, bg:#2563EB]{#N_l1} @tap->CALL(#API_calc, {amount:10.0, typo_key:1})=>#S_total=res.total @err->TOAST("Err")
#N_b2:BTN[w:120, h:40, r:8, bg:#2563EB]{#N_l2} @tap->CALL(#API_calc, {amount:10.0})=>#S_total=res.nonexistent @err->TOAST("Err")
#N_b3:BTN[w:120, h:40, r:8, bg:#2563EB]{#N_l3} @tap->CALL(#API_calc, {amount:10.0})=>#S_flag=res.ok @err->TOAST("Err")
#N_l1:TXT[size:14, weight:600, color:#FFFFFF]{"B1"}
#N_l2:TXT[size:14, weight:600, color:#FFFFFF]{"B2"}
#N_l3:TXT[size:14, weight:600, color:#FFFFFF]{"B3"}
"##;
        let rep4 = check_program(&parse_program(bad_api_io).expect("parse"), &reg);
        assert!(!rep4.ok);
        assert!(
            rep4.diagnostics.iter().any(|d| d.code == "E_UNKNOWN_INPUT_FIELD" && d.node_id.as_deref() == Some("#N_b1")),
            "expected E_UNKNOWN_INPUT_FIELD on #N_b1, got: {:?}",
            rep4.diagnostics
        );
        assert!(
            rep4.diagnostics.iter().any(|d| d.code == "E_UNKNOWN_FIELD" && d.node_id.as_deref() == Some("#N_b2")),
            "expected E_UNKNOWN_FIELD on #N_b2, got: {:?}",
            rep4.diagnostics
        );
        assert!(
            rep4.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH" && d.node_id.as_deref() == Some("#N_b3")),
            "expected E_TYPE_MISMATCH on #N_b3, got: {:?}",
            rep4.diagnostics
        );
    }

    #[test]
    fn validates_exhaustive_middleware_control_flow() {
        let reg = ExtRegistry::new();

        // Exhaustive if/else terminating in ERR / NEXT passes
        let exhaustive = r##"
#MW_auth:PIPE(ctx) {
  let tok = ctx.hdr("Authorization")
  if tok == "" {
    ctx.set("ok", false) -> ERR(401, "missing")
  } else {
    ctx.set("ok", true) -> NEXT
  }
}
"##;
        let rep_ok = check_program(&parse_program(exhaustive).expect("parse"), &reg);
        assert!(rep_ok.ok, "expected exhaustive mw to pass, got: {:?}", rep_ok.diagnostics);

        // Non-exhaustive if without else or trailing -> NEXT fails
        let non_exhaustive = r##"
#MW_bad:PIPE(ctx) {
  let tok = ctx.hdr("Authorization")
  if tok == "" {
    ctx.set("ok", false) -> ERR(401, "missing")
  }
}
"##;
        let rep_bad = check_program(&parse_program(non_exhaustive).expect("parse"), &reg);
        assert!(!rep_bad.ok);
        assert!(
            rep_bad.diagnostics.iter().any(|d| d.code == "E_MW_MISSING_FLOW" && d.node_id.as_deref() == Some("#MW_bad")),
            "expected E_MW_MISSING_FLOW, got: {:?}",
            rep_bad.diagnostics
        );

        // Middleware terminating in -> RET instead of -> NEXT / -> ERR fails
        let wrong_flow = r##"
#MW_ret:PIPE(ctx) {
  ctx.set("ok", true) -> RET
}
"##;
        let rep_ret = check_program(&parse_program(wrong_flow).expect("parse"), &reg);
        assert!(!rep_ret.ok);
        assert!(
            rep_ret.diagnostics.iter().any(|d| d.code == "E_MW_MISSING_FLOW" && d.node_id.as_deref() == Some("#MW_ret")),
            "expected E_MW_MISSING_FLOW for -> RET, got: {:?}",
            rep_ret.diagnostics
        );
    }

    #[test]
    fn validates_fn_returns_duplicate_routes_and_std_arity_types() {
        let reg = ExtRegistry::new();

        // 1. #FN return type mismatch & missing return path
        let bad_fns = r##"
#FN_wrong_ty(x:i32) -> i32 {
  "not_an_int" -> RET
}
#FN_missing_ret(x:i32) -> i32 {
  if x > 0 {
    x -> RET
  }
}
#FN_good_branch(x:i32) -> i32 {
  if x > 0 {
    x -> RET
  } else {
    0 -> RET
  }
}
"##;
        let rep = check_program(&parse_program(bad_fns).expect("parse"), &reg);
        assert!(!rep.ok);
        assert!(
            rep.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH" && d.node_id.as_deref() == Some("#FN_wrong_ty")),
            "expected E_TYPE_MISMATCH on #FN_wrong_ty, got: {:?}",
            rep.diagnostics
        );
        assert!(
            rep.diagnostics.iter().any(|d| d.code == "E_FN_MISSING_RETURN" && d.node_id.as_deref() == Some("#FN_missing_ret")),
            "expected E_FN_MISSING_RETURN on #FN_missing_ret, got: {:?}",
            rep.diagnostics
        );
        assert!(
            !rep.diagnostics.iter().any(|d| d.node_id.as_deref() == Some("#FN_good_branch")),
            "unexpected error on #FN_good_branch: {:?}",
            rep.diagnostics
        );

        // 2. Duplicate #API route on the same #SRV
        let dup_routes = r##"
#SRV_api:REMOTE[url:"https://api.example.com"]
#API_one:#SRV_api.GET["/v1/items"] OUT{ok:bool}
#API_two:#SRV_api.GET["/v1/items/"] OUT{ok:bool}
"##;
        let rep2 = check_program(&parse_program(dup_routes).expect("parse"), &reg);
        assert!(!rep2.ok);
        assert!(
            rep2.diagnostics.iter().any(|d| d.code == "E_DUPLICATE_ROUTE" && d.node_id.as_deref() == Some("#API_two")),
            "expected E_DUPLICATE_ROUTE on #API_two, got: {:?}",
            rep2.diagnostics
        );

        // 3. aion/std arity and argument types
        let bad_std = r##"
#S_a:str = UID("extra")
#S_b:str = TRIM(123)
#S_c:f64 = MIN("a", "b")
#S_d:str = FMT_MONEY("free")
#S_e:list<str> = SPLIT("only_one")
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{}
"##;
        let rep3 = check_program(&parse_program(bad_std).expect("parse"), &reg);
        assert!(!rep3.ok);
        let codes: Vec<(&str, Option<&str>)> = rep3
            .diagnostics
            .iter()
            .map(|d| (d.code.as_str(), d.node_id.as_deref()))
            .collect();
        assert!(codes.contains(&("E_ARG_COUNT", Some("#S_a"))), "got: {codes:?}");
        assert!(codes.contains(&("E_TYPE_MISMATCH", Some("#S_b"))), "got: {codes:?}");
        assert!(codes.contains(&("E_TYPE_MISMATCH", Some("#S_c"))), "got: {codes:?}");
        assert!(codes.contains(&("E_TYPE_MISMATCH", Some("#S_d"))), "got: {codes:?}");
        assert!(codes.contains(&("E_ARG_COUNT", Some("#S_e"))), "got: {codes:?}");
    }

    #[test]
    fn emits_deterministic_suggested_patches_for_ui_props_icons_cfg_mut_and_item_fields() {
        let reg = ExtRegistry::new();

        // 1. E_UNKNOWN_UI_PROP (CSS/Flutter alias `background:` -> `bg:` and typo `pda:` -> `pad:`)
        let bad_props = r##"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_card}
#N_card:FLEX[dir:col, background:#FFFFFF, r:12]{#N_ico}
#N_ico:ICON[size:24, color:#0F172A]{"serach"}
"##;
        let rep = check_program(&parse_program(bad_props).expect("parse"), &reg);
        assert!(!rep.ok);

        let prop_err = rep
            .diagnostics
            .iter()
            .find(|d| d.code == "E_UNKNOWN_UI_PROP" && d.node_id.as_deref() == Some("#N_card"))
            .expect("expected E_UNKNOWN_UI_PROP");
        let prop_patch = prop_err
            .suggested_patch
            .as_ref()
            .expect("expected suggested_patch for E_UNKNOWN_UI_PROP");
        assert_eq!(prop_patch["op"], "UPSERT");
        let prop_code = prop_patch["code"].as_str().unwrap();
        assert!(prop_code.contains("bg:#FFFFFF"), "got: {prop_code}");
        parse_program(prop_code).expect("suggested prop patch must be valid AION");

        // 2. E_UNKNOWN_ICON (`"serach"` -> `"search"`)
        let icon_err = rep
            .diagnostics
            .iter()
            .find(|d| d.code == "E_UNKNOWN_ICON" && d.node_id.as_deref() == Some("#N_ico"))
            .expect("expected E_UNKNOWN_ICON");
        let icon_patch = icon_err
            .suggested_patch
            .as_ref()
            .expect("expected suggested_patch for E_UNKNOWN_ICON");
        let icon_code = icon_patch["code"].as_str().unwrap();
        assert!(icon_code.contains("\"search\""), "got: {icon_code}");
        parse_program(icon_code).expect("suggested icon patch must be valid AION");

        // 3. E_UNKNOWN_CFG_VAR (`CFG.API_SECRET` -> adds to `#CFG:ENV{...}`)
        let bad_cfg = r##"
#CFG:ENV{PORT}
#FN_get_secret() -> str {
  CFG.API_SECRET -> RET
}
"##;
        let rep_cfg = check_program(&parse_program(bad_cfg).expect("parse"), &reg);
        let cfg_err = rep_cfg
            .diagnostics
            .iter()
            .find(|d| d.code == "E_UNKNOWN_CFG_VAR")
            .expect("expected E_UNKNOWN_CFG_VAR");
        let cfg_code = cfg_err.suggested_patch.as_ref().unwrap()["code"].as_str().unwrap();
        assert!(cfg_code.contains("PORT") && cfg_code.contains("API_SECRET"), "got: {cfg_code}");
        parse_program(cfg_code).expect("suggested cfg patch must be valid AION");

        // 4. E_IMMUTABLE_VAR (`let x = 1; x = 2` -> `let mut x = 1`)
        let bad_mut = r##"
#FN_inc() -> i32 {
  let total = 1
  total = total + 1
  total -> RET
}
"##;
        let rep_mut = check_program(&parse_program(bad_mut).expect("parse"), &reg);
        let mut_err = rep_mut
            .diagnostics
            .iter()
            .find(|d| d.code == "E_IMMUTABLE_VAR")
            .expect("expected E_IMMUTABLE_VAR");
        let mut_code = mut_err.suggested_patch.as_ref().unwrap()["code"].as_str().unwrap();
        assert!(mut_code.contains("let mut total"), "got: {mut_code}");
        parse_program(mut_code).expect("suggested mut patch must be valid AION");

        // 5. E_UNKNOWN_FIELD in `{item.amnt}` -> `{item.amount}`
        let bad_item = r##"
#M_Exp:Exp{id:str, amount:f64}
#S_exps:list<#M_Exp> = []
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:8, bind:#S_exps]{#N_row}
#N_row:TXT[size:14, weight:500, color:#0F172A]{"Total: {item.amnt}"}
"##;
        let rep_item = check_program(&parse_program(bad_item).expect("parse"), &reg);
        let item_err = rep_item
            .diagnostics
            .iter()
            .find(|d| d.code == "E_UNKNOWN_FIELD" && d.node_id.as_deref() == Some("#N_row"))
            .expect("expected E_UNKNOWN_FIELD");
        let item_code = item_err.suggested_patch.as_ref().unwrap()["code"].as_str().unwrap();
        assert!(item_code.contains("{item.amount}"), "got: {item_code}");
        parse_program(item_code).expect("suggested item field patch must be valid AION");
    }

    #[test]
    fn emits_w_orphan_ui_node_with_del_suggested_patch() {
        let reg = ExtRegistry::new();
        let src = r##"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_used}
#N_used:TXT[size:16, weight:600, color:#0F172A]{"Visible"}
#N_dead:TXT[size:14, weight:400, color:#64748B]{"Forgotten"}
"##;
        let rep = check_program(&parse_program(src).expect("parse"), &reg);
        assert!(rep.ok, "orphan UI node is a warning, not an error");
        let warn = rep
            .diagnostics
            .iter()
            .find(|d| d.code == "W_ORPHAN_UI_NODE" && d.node_id.as_deref() == Some("#N_dead"))
            .expect("expected W_ORPHAN_UI_NODE on #N_dead");
        let patch = warn.suggested_patch.as_ref().expect("expected DEL suggested_patch");
        assert_eq!(patch["op"], "DEL");
        assert_eq!(patch["id"], "#N_dead");
    }

    #[test]
    fn emits_suggested_patch_for_canvas_type_alias_and_xy_to_cxcy() {
        let reg = ExtRegistry::new();
        let src = r##"
#S_cmds:list<map<str, any>> = []
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_cv}
#N_cv:CANVAS[w:340, h:280, bg:#0F172A, bind:#S_cmds] @tap->PUSH(#S_cmds, {type:"circle", x:item.x, y:item.y, r:8, fill:"#2563EB"})
"##;
        let rep = check_program(&parse_program(src).expect("parse"), &reg);
        assert!(!rep.ok);
        let err = rep
            .diagnostics
            .iter()
            .find(|d| d.code == "E_CANVAS_INVALID_OP")
            .expect("expected E_CANVAS_INVALID_OP");
        let code = err
            .suggested_patch
            .as_ref()
            .expect("expected suggested_patch")
            ["code"]
            .as_str()
            .unwrap();
        assert!(code.contains("op: \"circle\"") || code.contains("op:\"circle\""), "got: {code}");
        assert!(code.contains("cx:") && code.contains("cy:"), "got: {code}");
        parse_program(code).expect("patched CANVAS node must be valid AION");
    }

    #[test]
    fn validates_update_where_and_remove_where_statically() {
        let reg = ExtRegistry::new();
        let valid_src = r##"
#M_Task:Task{id:str, title:str, done:bool}
#S_tasks:list<#M_Task> = []
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, justify:start, align:start, gap:8]{#N_b1, #N_b2}
#N_b1:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_l1} @tap->UPDATE_WHERE(#S_tasks, "id", "t1", {done:true})
#N_l1:TXT[size:14, weight:600, color:#FFFFFF]{"Mark"}
#N_b2:BTN[w:160, h:44, r:8, bg:#EF4444]{#N_l2} @tap->REMOVE_WHERE(#S_tasks, "done", true)
#N_l2:TXT[size:14, weight:600, color:#FFFFFF]{"Clear"}
"##;
        let rep = check_program(&parse_program(valid_src).expect("parse"), &reg);
        assert!(rep.ok, "expected valid UPDATE_WHERE/REMOVE_WHERE, got: {rep:?}");

        let bad_field_src = r##"
#M_Task:Task{id:str, title:str, done:bool}
#S_tasks:list<#M_Task> = []
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_b1}
#N_b1:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_l1} @tap->UPDATE_WHERE(#S_tasks, "id", "t1", {completed:true})
#N_l1:TXT[size:14, weight:600, color:#FFFFFF]{"Mark"}
"##;
        let rep_bad = check_program(&parse_program(bad_field_src).expect("parse"), &reg);
        assert!(!rep_bad.ok);
        assert!(rep_bad.diagnostics.iter().any(|d| d.code == "E_UNKNOWN_FIELD"));

        let bad_type_src = r##"
#M_Task:Task{id:str, title:str, done:bool}
#S_tasks:list<#M_Task> = []
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_b1}
#N_b1:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_l1} @tap->REMOVE_WHERE(#S_tasks, "done", "yes")
#N_l1:TXT[size:14, weight:600, color:#FFFFFF]{"Clear"}
"##;
        let rep_type = check_program(&parse_program(bad_type_src).expect("parse"), &reg);
        assert!(!rep_type.ok);
        assert!(rep_type.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH"));
    }

    #[test]
    fn validates_fluid_responsive_aion_ui_page_and_row_on_mobile_and_desktop() {
        let reg = ExtRegistry::new();
        let src = r##"
#USE "aion/ui"
#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:#F8FAFC]{#N_page}
#N_page:UiPage[max_w:960, pad:16, gap:16]{#N_hdr, #N_kpis}
#N_hdr:TXT[size:22, weight:700, color:#0F172A]{"Responsive Dashboard"}
#N_kpis:UiResponsiveRow[gap:12]{#N_k1, #N_k2}
#N_k1:UiStatCard[label:"Revenue", value:"$12,400", w:160, h:84]
#N_k2:UiStatCard[label:"Orders", value:"318", w:160, h:84]
"##;
        let prog = aion_parser::parse_program_with_stdlib(src).expect("parse with aion/ui");
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok && rep.warning_count == 0,
            "fluid responsive layout must pass with 0 errors and 0 warnings: {}",
            rep.to_json_pretty().unwrap()
        );
        let expanded = aion_ast::expand_components(&prog).expect("expand");
        let mobile = aion_runtime_ui::compute_layout(&expanded, aion_runtime_ui::Viewport::MOBILE, None)
            .expect("mobile layout");
        let desktop = aion_runtime_ui::compute_layout(&expanded, aion_runtime_ui::Viewport::DESKTOP, None)
            .expect("desktop layout");
        assert!(mobile.detect_overflows().is_empty());
        assert!(desktop.detect_overflows().is_empty());
        let page_desktop = desktop.boxes.get(&aion_ast::NodeId::new("#N_page")).expect("page box");
        assert!(
            page_desktop.width >= 900.0 && page_desktop.width <= 961.0,
            "desktop UiPage should expand up to max_w:960, got {}",
            page_desktop.width
        );
        assert!(
            page_desktop.x >= 230.0 && page_desktop.x <= 250.0,
            "desktop UiPage with center:true should be horizontally centered (x≈240), got {}",
            page_desktop.x
        );
    }

    #[test]
    fn aesthetic_layout_warnings_fire_as_non_blocking_with_suggested_patches() {
        let reg = ExtRegistry::new();
        let src = r##"
#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:#F8FAFC]{#N_page}
#N_page:FLEX[dir:col, justify:start, align:stretch, max_w:900]{#N_row, #N_btn, #N_btn2}
#N_row:FLEX[dir:row, justify:start, gap:8]{#N_lbl, #N_inp}
#N_lbl:TXT[size:14, weight:600, color:#0F172A]{"Nombre"}
#N_inp:INP[w:180, h:40, r:8, bg:#FFFFFF, bind:#S_name]{"Nombre"}
#N_btn:BTN[w:120, h:40, r:8, bg:#2563EB]{#N_btn_lbl}
#N_btn_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"OK"}
#N_btn2:BTN[w:120, h:40, r:8, bg:#64748B]{#N_btn2_lbl}
#N_btn2_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Cancel"}
#S_name:str = ""
"##;
        let prog = aion_parser::parse_program(src).expect("parse");
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "W_UI_* diagnostics must be warnings, not errors");
        let codes: Vec<&str> = rep.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"W_UI_UNCENTERED_MAX_W"), "missing W_UI_UNCENTERED_MAX_W: {codes:?}");
        assert!(codes.contains(&"W_UI_FLUSH_TO_EDGE"), "missing W_UI_FLUSH_TO_EDGE: {codes:?}");
        assert!(codes.contains(&"W_UI_ROW_UNALIGNED"), "missing W_UI_ROW_UNALIGNED: {codes:?}");
        assert!(codes.contains(&"W_UI_ZERO_GAP_CONTROLS"), "missing W_UI_ZERO_GAP_CONTROLS: {codes:?}");
        for d in rep.diagnostics.iter().filter(|d| d.code.starts_with("W_UI_")) {
            assert!(d.suggested_patch.is_some(), "{} should include suggested_patch", d.code);
        }
    }

    #[test]
    fn toggle_item_and_map_set_typecheck_and_scroll_x_prevents_horizontal_overflow() {
        let reg = ExtRegistry::new();
        let src = r##"
#S_roles:list<str> = []
#S_flags:map<str, bool> = {}
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_tbl}
#N_tbl:FLEX[dir:row, align:center, gap:8, pad:12, scroll_x:true, w:100%, h:60]{#N_wide, #N_btn}
#N_wide:FLEX[dir:row, align:center, gap:8, pad:8, w:900, h:40, bg:#FFFFFF]{#N_lbl}
#N_lbl:TXT[size:14, weight:600, color:#0F172A]{"Columna ancha"}
#N_btn:BTN[w:120, h:40, r:8, bg:#2563EB]{#N_bl} @tap->{TOGGLE_ITEM(#S_roles, "admin"); MAP_SET(#S_flags, "read", true)}
#N_bl:TXT[size:14, weight:600, color:#FFFFFF]{"Toggle"}
"##;
        let prog = aion_parser::parse_program(src).expect("parse");
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok,
            "scroll_x + TOGGLE_ITEM + MAP_SET should check cleanly: {}",
            rep.to_json_pretty().unwrap()
        );
    }

    #[test]
    fn multi_file_duplicate_node_reports_both_source_files_and_module_prefix_hint() {
        let reg = ExtRegistry::new();
        let tmp = std::env::temp_dir().join(format!("aion_mod_test_{}", std::process::id()));
        let mods = tmp.join("modules");
        std::fs::create_dir_all(&mods).unwrap();

        std::fs::write(
            mods.join("billing.aion"),
            "#S_loading:bool = false\n#N_bill:TXT[size:14, weight:600, color:#0F172A]{\"Billing: {#S_loading}\"}\n",
        )
        .unwrap();
        std::fs::write(
            mods.join("inventory.aion"),
            "#S_loading:bool = true\n#N_inv:TXT[size:14, weight:600, color:#0F172A]{\"Inv: {#S_loading}\"}\n",
        )
        .unwrap();
        let entry = tmp.join("app.aion");
        std::fs::write(
            &entry,
            r##"
#USE "modules/billing.aion"
#USE "modules/inventory.aion"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, justify:start, align:start, gap:8]{#N_bill, #N_inv}
"##,
        )
        .unwrap();

        let prog = aion_parser::parse_file_with_includes(&entry).expect("parse multi-file");
        let rep = check_program(&prog, &reg);
        assert!(!rep.ok);
        let dup = rep
            .diagnostics
            .iter()
            .find(|d| d.code == "E_DUPLICATE_NODE" && d.node_id.as_deref() == Some("#S_loading"))
            .expect("expected E_DUPLICATE_NODE for #S_loading");
        assert!(
            dup.message.contains("billing.aion") && dup.message.contains("inventory.aion"),
            "expected both file names in message, got: {}",
            dup.message
        );
        let hint = dup.fix_hint.as_deref().unwrap_or("");
        assert!(
            hint.contains("#S_inventory_loading"),
            "expected module prefix hint, got: {hint}"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn validates_searchable_dynamic_sel_props_and_rejects_bad_fields_or_bools() {
        let reg = ExtRegistry::new();
        let valid_src = r##"
#M_Concepto:Concepto{clave:str, nombre:str}
#S_conceptos:list<#M_Concepto> = [{clave:"01", nombre:"Servicios"}, {clave:"02", nombre:"Productos"}]
#S_sel:str = "01"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_sel}
#N_sel:SEL[w:300, h:44, r:8, bg:#FFFFFF, bind:#S_sel, options:#S_conceptos, value_field:"clave", label_field:"nombre", searchable:true]{"Buscar concepto..."}
"##;
        let rep = check_program(&parse_program(valid_src).expect("parse"), &reg);
        assert!(rep.ok && rep.warning_count == 0, "got: {rep:?}");

        let bad_field = r##"
#M_Concepto:Concepto{clave:str, nombre:str}
#S_conceptos:list<#M_Concepto> = []
#S_sel:str = ""
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_sel}
#N_sel:SEL[w:300, h:44, r:8, bg:#FFFFFF, bind:#S_sel, options:#S_conceptos, value_field:"id_inexistente", label_field:"nombre", searchable:true]{}
"##;
        let rep_bad = check_program(&parse_program(bad_field).expect("parse"), &reg);
        assert!(!rep_bad.ok);
        assert!(rep_bad.diagnostics.iter().any(|d| d.code == "E_UNKNOWN_FIELD"));

        let bad_bool = r##"
#S_sel:str = "a"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_sel}
#N_sel:SEL[w:300, h:44, r:8, bg:#FFFFFF, bind:#S_sel, searchable:1]{"a|A"}
"##;
        let rep_bool = check_program(&parse_program(bad_bool).expect("parse"), &reg);
        assert!(!rep_bool.ok);
        assert!(rep_bool.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH"));
    }

    #[test]
    fn validates_list_swipe_actions() {
        let reg = ExtRegistry::new();
        let ok_src = r##"
#M_Task:Task{id:str, title:str}
#S_tasks:list<#M_Task> = [{id:"1", title:"A"}]
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:8, bind:#S_tasks, swipe_end:#N_del, swipe_start:#N_done]{#N_row}
#N_row:TXT[size:14, weight:500, color:#0F172A]{"{item.title}"}
#N_del:FLEX[dir:row, bg:#DC2626]{#N_del_btn}
#N_del_btn:BTN[w:72, h:40, r:0, bg:#DC2626]{#N_del_lbl} @tap->REMOVE(#S_tasks, index)
#N_del_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Delete"}
#N_done:FLEX[dir:row, bg:#16A34A]{#N_done_lbl}
#N_done_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Done {item.title}"}
"##;
        let rep = check_program(&parse_program(ok_src).expect("parse"), &reg);
        assert!(rep.ok, "swipe actions must share the row item scope: {rep:?}");
        assert!(
            !rep.diagnostics.iter().any(|d| d.code == "W_ORPHAN_UI_NODE"),
            "swipe panels are referenced by LIST: {rep:?}"
        );

        let unknown = r##"
#S_tasks:list<str> = []
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:8, bind:#S_tasks, swipe_end:#N_missing]{#N_row}
#N_row:TXT[size:14, weight:500, color:#0F172A]{"{item}"}
"##;
        let rep_unknown = check_program(&parse_program(unknown).expect("parse"), &reg);
        assert!(!rep_unknown.ok);
        assert!(rep_unknown.diagnostics.iter().any(|d| d.code == "E_UNKNOWN_NODE"));

        let static_list = r##"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:8, swipe_end:#N_act]{#N_row}
#N_row:TXT[size:14, weight:500, color:#0F172A]{"Row"}
#N_act:FLEX[dir:row]{#N_row}
"##;
        let rep_static = check_program(&parse_program(static_list).expect("parse"), &reg);
        assert!(rep_static.diagnostics.iter().any(|d| d.code == "E_INVALID_PROP"));
    }

    #[test]
    fn validates_list_reorderable_and_reorder_event() {
        let reg = ExtRegistry::new();
        let ok_auto = r##"
#M_Task:Task{id:str, title:str}
#S_tasks:list<#M_Task> = [{id:"1", title:"A"}, {id:"2", title:"B"}]
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:8, bind:#S_tasks, reorderable:true, drag_handle:true, h:300]{#N_row}
#N_row:TXT[size:14, weight:500, color:#0F172A]{"{item.title}"}
"##;
        let rep = check_program(&parse_program(ok_auto).expect("parse"), &reg);
        assert!(rep.ok, "reorderable LIST with mutable #S bind should pass: {rep:?}");

        let ok_event = r##"
#M_Task:Task{id:str, title:str}
#S_tasks:list<#M_Task> = [{id:"1", title:"A"}, {id:"2", title:"B"}]
#S_last:str = ""
#ACT_moved(from:i32, to:i32) { #S_last = TO_STR(from) + "->" + TO_STR(to) }
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:8, bind:#S_tasks, reorderable:true, h:300]{#N_row} @reorder->RUN(#ACT_moved, from, to)
#N_row:TXT[size:14, weight:500, color:#0F172A]{"{item.title}"}
"##;
        let rep_ev = check_program(&parse_program(ok_event).expect("parse"), &reg);
        assert!(rep_ev.ok, "@reorder exposes typed from/to i32 locals: {rep_ev:?}");

        let ok_computed_with_handler = r##"
#M_Task:Task{id:str, title:str}
#S_tasks:list<#M_Task> = [{id:"1", title:"A"}]
#C_view:list<#M_Task> = #S_tasks
#S_log:str = ""
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:8, bind:#C_view, reorderable:true, h:300]{#N_row} @reorder->#S_log="moved"
#N_row:TXT[size:14, weight:500, color:#0F172A]{"{item.title}"}
"##;
        let rep_comp_ev = check_program(&parse_program(ok_computed_with_handler).expect("parse"), &reg);
        assert!(rep_comp_ev.ok, "computed LIST with explicit @reorder should pass: {rep_comp_ev:?}");

        let err_computed_auto = r##"
#M_Task:Task{id:str, title:str}
#S_tasks:list<#M_Task> = [{id:"1", title:"A"}]
#C_view:list<#M_Task> = #S_tasks
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:8, bind:#C_view, reorderable:true, h:300]{#N_row}
#N_row:TXT[size:14, weight:500, color:#0F172A]{"{item.title}"}
"##;
        let rep_comp_auto = check_program(&parse_program(err_computed_auto).expect("parse"), &reg);
        assert!(rep_comp_auto.diagnostics.iter().any(|d| d.code == "E_READONLY_SIGNAL"));

        let err_static = r##"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:8, reorderable:true]{#N_row}
#N_row:TXT[size:14, weight:500, color:#0F172A]{"Row"}
"##;
        let rep_static = check_program(&parse_program(err_static).expect("parse"), &reg);
        assert!(rep_static.diagnostics.iter().any(|d| d.code == "E_INVALID_PROP"));

        let err_handle_only = r##"
#S_tasks:list<str> = ["A"]
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:8, bind:#S_tasks, drag_handle:true, h:300]{#N_row}
#N_row:TXT[size:14, weight:500, color:#0F172A]{"{item}"}
"##;
        let rep_handle = check_program(&parse_program(err_handle_only).expect("parse"), &reg);
        assert!(rep_handle.diagnostics.iter().any(|d| d.code == "E_INVALID_PROP"));

        let err_non_bool = r##"
#S_tasks:list<str> = ["A"]
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:8, bind:#S_tasks, reorderable:1, h:300]{#N_row}
#N_row:TXT[size:14, weight:500, color:#0F172A]{"{item}"}
"##;
        let rep_bool = check_program(&parse_program(err_non_bool).expect("parse"), &reg);
        assert!(rep_bool.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH"));

        let err_wrong_widget = r##"
#S_x:str = ""
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_box}
#N_box:FLEX[dir:col]{#N_lbl} @reorder->#S_x="bad"
#N_lbl:TXT[size:14, weight:500, color:#0F172A]{"Hi"}
"##;
        let rep_wrong = check_program(&parse_program(err_wrong_widget).expect("parse"), &reg);
        assert!(rep_wrong.diagnostics.iter().any(|d| d.code == "E_INVALID_PROP"));

        let err_alias = r##"
#S_tasks:list<str> = ["A"]
#S_x:str = ""
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:8, bind:#S_tasks, reorderable:true, h:300]{#N_row} @on_reorder->#S_x="ok"
#N_row:TXT[size:14, weight:500, color:#0F172A]{"{item}"}
"##;
        let rep_alias = check_program(&parse_program(err_alias).expect("parse"), &reg);
        let d_ev = rep_alias.diagnostics.iter().find(|d| d.code == "E_UNKNOWN_UI_EVENT").expect("E_UNKNOWN_UI_EVENT");
        assert!(d_ev.fix_hint.as_deref().unwrap_or("").contains("@reorder"));
    }

    #[test]
    fn validates_universal_tooltip_prop_and_interpolations() {
        let reg = ExtRegistry::new();
        let ok_src = r##"
#M_Task:Task{id:str, title:str}
#S_tasks:list<#M_Task> = [{id:"1", title:"Revisar"}]
#S_hint:str = "Guardar cambios"
#S_sel:str = "a"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, gap:8, tooltip:"Contenedor principal"]{#N_btn, #N_ico, #N_sel, #N_list}
#N_btn:BTN[w:120, h:40, r:8, bg:#2563EB, tooltip:"Acción: {#S_hint}"]{#N_lbl}
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"OK"}
#N_ico:ICON[size:20, color:#334155, tooltip:#S_hint]{"info"}
#N_sel:SEL[w:160, h:40, r:8, bg:#FFFFFF, bind:#S_sel, tooltip:"Elige opción"]{"a|Uno", "b|Dos"}
#N_list:LIST[dir:col, gap:6, bind:#S_tasks, h:200]{#N_row}
#N_row:FLEX[dir:row, pad:8, bg:#FFFFFF, r:6, tooltip:"Tarea: {item.title}"]{#N_row_txt}
#N_row_txt:TXT[size:14, weight:500, color:#0F172A]{"{item.title}"}
"##;
        let rep = check_program(&parse_program(ok_src).expect("parse"), &reg);
        assert!(rep.ok, "tooltip on BTN/ICON/FLEX/SEL/LIST row must pass: {rep:?}");

        let err_type = r##"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:120, h:40, r:8, bg:#2563EB, tooltip:123]{#N_lbl}
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"OK"}
"##;
        let rep_type = check_program(&parse_program(err_type).expect("parse"), &reg);
        assert!(rep_type.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH"));

        let err_field = r##"
#M_Task:Task{id:str, title:str}
#S_tasks:list<#M_Task> = []
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:6, bind:#S_tasks, h:200]{#N_row}
#N_row:TXT[size:14, weight:500, color:#0F172A, tooltip:"{item.nope}"]{"{item.title}"}
"##;
        let rep_field = check_program(&parse_program(err_field).expect("parse"), &reg);
        assert!(rep_field.diagnostics.iter().any(|d| d.code == "E_UNKNOWN_FIELD"));

        let err_sig = r##"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:120, h:40, r:8, bg:#2563EB, tooltip:"Ver {#S_missing}"]{#N_lbl}
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"OK"}
"##;
        let rep_sig = check_program(&parse_program(err_sig).expect("parse"), &reg);
        assert!(rep_sig.diagnostics.iter().any(|d| d.code == "E_UNKNOWN_NODE"));
    }

    #[test]
    fn warns_unvirtualized_dynamic_list_inside_scrollable_flex() {
        let reg = ExtRegistry::new();
        let warn_src = r##"
#M_Quote:Quote{id:str, total:f64}
#S_quotes:list<#M_Quote> = []
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_scroll}
#N_scroll:FLEX[dir:col, justify:start, align:stretch, gap:8, h:400, scroll:true]{#N_list}
#N_list:LIST[dir:col, gap:6, bind:#S_quotes]{#N_row}
#N_row:TXT[size:14, weight:500, color:#0F172A]{"{item.id}"}
"##;
        let rep = check_program(&parse_program(warn_src).expect("parse"), &reg);
        assert!(rep.ok, "warning must not fail compilation: {rep:?}");
        assert!(
            rep.diagnostics
                .iter()
                .any(|d| d.code == "W_UNVIRTUALIZED_DYNAMIC_LIST"),
            "expected W_UNVIRTUALIZED_DYNAMIC_LIST, got: {rep:?}"
        );

        let bounded_src = r##"
#M_Quote:Quote{id:str, total:f64}
#S_quotes:list<#M_Quote> = []
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_box}
#N_box:FLEX[dir:col, justify:start, align:stretch, gap:8, h:400]{#N_list}
#N_list:LIST[dir:col, gap:6, bind:#S_quotes]{#N_row}
#N_row:TXT[size:14, weight:500, color:#0F172A]{"{item.id}"}
"##;
        let rep_ok = check_program(&parse_program(bounded_src).expect("parse"), &reg);
        assert!(rep_ok.ok, "got: {rep_ok:?}");
        assert!(
            !rep_ok
                .diagnostics
                .iter()
                .any(|d| d.code == "W_UNVIRTUALIZED_DYNAMIC_LIST"),
            "bounded FLEX without scroll must not warn: {rep_ok:?}"
        );
    }

    #[test]
    fn rejects_dynamic_sql_and_warns_cfg_secret_exposure() {
        let mut reg = ExtRegistry::new();
        reg.register_manifest_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../manifests/aion-sqlite-1.0.0.json"))
            .expect("sqlite manifest");

        let bad_sql = r#"
#CFG:ENV{API_SECRET}
#EXT:db = "aion/sqlite@1.0"
#SRV_main:HTTP[port:8080, mode:prod]
#M_Res:Res{secret:str}
#API_bad:#SRV_main.GET["/v1/bad"] OUT{#M_Res} {
  let id = ctx.query("id")
  let rows = db.query("SELECT * FROM users WHERE id = " + id, [])
  {secret:CFG.API_SECRET} -> RET
}
"#;
        let rep = check_program(&parse_program(bad_sql).expect("parse"), &reg);
        assert!(!rep.ok);
        assert!(rep.diagnostics.iter().any(|d| d.code == "E_DYNAMIC_SQL"), "got: {rep:?}");
        assert!(rep.diagnostics.iter().any(|d| d.code == "W_CFG_EXPOSURE"), "got: {rep:?}");
    }

    #[test]
    fn enforces_ext_client_server_scope_and_mandatory_err_for_async_client_ext() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../manifests");
        let mut reg = ExtRegistry::new();
        reg.register_manifest_file(&base.join("aion-firebase-auth-2.1.0.json"))
            .unwrap();
        reg.register_manifest_file(&base.join("aion-firestore-1.0.0.json"))
            .unwrap();

        // 1. Valid zero-backend client Firebase Auth + Firestore with @err handler
        let valid_client = r#"
#EXT:auth = "aion/firebase-auth@2.1"
#EXT:db = "aion/firestore@1.0"

#S_email:str = "user@example.com"
#S_pass:str = "secret123" @sensitive
#S_api_key:str = "AIzaSyDemoKey" @sensitive
#S_sess:map<str, any> = {}
#S_doc:map<str, any> = {}

#ACT_login {
  #S_sess = auth.sign_in_email(#S_email, #S_pass, #S_api_key);
  #S_doc = db.get_doc("demo-proj", "users", "u1")
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:180, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->RUN(#ACT_login) @err->TOAST("Error")
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Entrar"}
"#;
        let rep_ok = check_program(&parse_program(valid_client).expect("parse"), &reg);
        assert!(
            rep_ok.ok,
            "expected zero errors for valid client Firebase/Firestore usage, got: {}",
            rep_ok.to_json_pretty().unwrap()
        );

        // 2. Missing @err on async client #EXT (both direct and via RUN(#ACT))
        let missing_err_direct = r#"
#EXT:auth = "aion/firebase-auth@2.1"
#S_sess:map<str, any> = {}
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:180, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->#S_sess = auth.sign_in_email("a@b.com", "pass1234", "k")
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Entrar"}
"#;
        let rep_direct = check_program(&parse_program(missing_err_direct).expect("parse"), &reg);
        assert!(!rep_direct.ok);
        assert!(
            rep_direct
                .diagnostics
                .iter()
                .any(|d| d.code == "E_MISSING_ERR_HANDLER" && d.suggested_patch.is_some()),
            "got: {rep_direct:?}"
        );

        let missing_err_run = r#"
#EXT:db = "aion/firestore@1.0"
#S_doc:map<str, any> = {}
#ACT_load {
  #S_doc = db.get_doc("proj", "col", "doc1")
}
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:180, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->RUN(#ACT_load)
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Cargar"}
"#;
        let rep_run = check_program(&parse_program(missing_err_run).expect("parse"), &reg);
        assert!(!rep_run.ok);
        assert!(
            rep_run
                .diagnostics
                .iter()
                .any(|d| d.code == "E_MISSING_ERR_HANDLER"),
            "got: {rep_run:?}"
        );

        // 3. Server-only function called from client UI -> E_EXT_SERVER_ONLY
        let server_only_on_client = r#"
#EXT:auth = "aion/firebase-auth@2.1"
#S_usr:map<str, any> = {}
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:180, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->#S_usr = auth.verify("tok", "proj") @err->TOAST("Err")
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Verificar"}
"#;
        let rep_srv = check_program(&parse_program(server_only_on_client).expect("parse"), &reg);
        assert!(!rep_srv.ok);
        assert!(
            rep_srv
                .diagnostics
                .iter()
                .any(|d| d.code == "E_EXT_SERVER_ONLY"),
            "got: {rep_srv:?}"
        );

        // 4. Client-only function called from server #API -> E_EXT_CLIENT_ONLY
        let client_only_manifest = r#"{
            "abi": 1,
            "id": "aion/client-only-test",
            "ver": "1.0.0",
            "caps": ["ui"],
            "errs": [],
            "fns": {
                "prompt": {
                    "args": [{ "n": "msg", "t": "str" }],
                    "ret": "str",
                    "async": true,
                    "scope": ["client"]
                }
            }
        }"#;
        reg.register_manifest_json(client_only_manifest).unwrap();
        let client_only_on_server = r#"
#EXT:uiext = "aion/client-only-test@1.0"
#SRV_main:HTTP[port:8080, mode:prod]
#API_bad:#SRV_main.GET["/v1/bad"] OUT{msg:str} {
  let r = uiext.prompt("hola")
  {msg: r} -> RET
}
"#;
        let rep_cli = check_program(&parse_program(client_only_on_server).expect("parse"), &reg);
        assert!(!rep_cli.ok);
        assert!(
            rep_cli
                .diagnostics
                .iter()
                .any(|d| d.code == "E_EXT_CLIENT_ONLY"),
            "got: {rep_cli:?}"
        );
    }

    #[test]
    fn pos_remote_headers_proto_accept_status_find_at_update_where_cur_and_network() {
        let src = r#"
#S_token:str = "" @sensitive
#S_cid:str = "c1"
#S_uuid:str = "u1"
#S_online:bool = true
#S_last_err:str = ""
#S_status:str = ""
#M_Handshake:Handshake{status:str, pairing_pin:str}
#M_Item:Item{sku:str, qty:i32, unit_price:f64, line_total:f64}
#S_cart:list<#M_Item> = []
#C_found:#M_Item = FIND(#S_cart, "sku", "A1")
#C_first:#M_Item = AT(#S_cart, 0)
#SRV_pos:REMOTE[url:"https://pos.example.com", auth:#S_token, headers:{"X-Company-ID": #S_cid, "X-Device-UUID": #S_uuid}, proto:on]
#API_handshake:#SRV_pos.POST["/pos/device/handshake", accept_status:[200, 403]] IN{device_uuid:str} OUT{#M_Handshake}
#N_root:ROOT[w:390, h:800, bg:#FFFFFF]{#N_btn} @online->#S_online=true @offline->#S_online=false
#N_lbl:TXT[color:#FFFFFF, size:14, weight:600]{"Sync"}
#N_btn:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_lbl}
  @tap->CALL(#API_handshake, {device_uuid: #S_uuid})=>#S_status=res.status
  @tap->UPDATE_WHERE(#S_cart, "sku", "A1", {qty: cur.qty + 1, line_total: (cur.qty + 1) * cur.unit_price})
  @err->#S_last_err=TO_STR(err.status)
"#;
        let prog = parse_program(src).expect("should parse");
        let reg = ExtRegistry::new();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "expected valid POS program, got: {rep:?}");
    }

    #[test]
    fn hito_9_1_enums_opt_coalesce_param_actions_and_field_constraints() {
        let valid_src = r#"
#E_Status:ENUM{Idle, Loading, Done, Error}
#M_User:User{
  id:str,
  name:str[min_len:2, max_len:60],
  age:i32[min:0, max:150, default:18],
  status:#E_Status[default:#E_Status.Idle],
  bio:opt<str>[default:null],
  email:str[pattern:"^[^@]+@[^@]+\\.[^@]+$"]
}
#S_status:#E_Status = #E_Status.Idle
#S_nick:opt<str> = null
#S_selected:str = ""
#C_display_name:str = #S_nick ?? "Anon"
#C_is_done:bool = #S_status == #E_Status.Done
#ACT_select(id:str, st:#E_Status) {
  #S_selected = id;
  #S_status = st
}
#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, justify:start, align:start, gap:8]{#N_lbl, #N_btn}
#N_lbl:TXT[size:16, weight:600, color:#0F172A]{"{#C_display_name} - {#S_status}"}
#N_btn:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_btn_lbl} @tap->RUN(#ACT_select, "u_42", #E_Status.Done)
#N_btn_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Marcar"}
"#;
        let prog = parse_program(valid_src).expect("should parse 9.1 features");
        let reg = ExtRegistry::new();
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "expected valid 9.1 program, got: {rep:?}");

        // Format roundtrip preserves #E, opt<T>, ??, parameterized #ACT, and #M constraints
        let formatted = aion_ast::format_program(&prog);
        let reparsed = parse_program(&formatted).expect("formatted 9.1 program should reparse");
        let rep2 = check_program(&reparsed, &reg);
        assert!(rep2.ok, "expected reparsed 9.1 program to pass, got: {rep2:?}");

        // Unknown enum variant -> E_UNKNOWN_ENUM_VARIANT
        let bad_variant = r#"
#E_Status:ENUM{Idle, Done}
#S_s:#E_Status = #E_Status.Pending
"#;
        let rep_v = check_program(&parse_program(bad_variant).expect("parse"), &reg);
        assert!(
            rep_v.diagnostics.iter().any(|d| d.code == "E_UNKNOWN_ENUM_VARIANT"),
            "expected E_UNKNOWN_ENUM_VARIANT, got: {rep_v:?}"
        );

        // Comparing enum with raw string -> E_TYPE_MISMATCH
        let bad_cmp = r#"
#E_Status:ENUM{Idle, Done}
#S_s:#E_Status = #E_Status.Idle
#C_ok:bool = #S_s == "Idle"
"#;
        let rep_c = check_program(&parse_program(bad_cmp).expect("parse"), &reg);
        assert!(
            rep_c.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH"),
            "expected E_TYPE_MISMATCH on enum vs str, got: {rep_c:?}"
        );

        // Assigning opt<str> directly to str without ?? -> E_TYPE_MISMATCH
        let bad_opt = r#"
#S_nick:opt<str> = null
#C_plain:str = #S_nick
"#;
        let rep_o = check_program(&parse_program(bad_opt).expect("parse"), &reg);
        assert!(
            rep_o.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH"),
            "expected E_TYPE_MISMATCH assigning opt<str> to str, got: {rep_o:?}"
        );

        // Parameterized #ACT wrong arg count -> E_ARG_COUNT
        let bad_act = r#"
#S_x:str = ""
#ACT_set(v:str) { #S_x = v }
#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:#FFFFFF]{#N_btn}
#N_btn:BTN[w:120, h:40, r:8, bg:#2563EB]{#N_lbl} @tap->RUN(#ACT_set)
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Go"}
"#;
        let rep_a = check_program(&parse_program(bad_act).expect("parse"), &reg);
        assert!(
            rep_a.diagnostics.iter().any(|d| d.code == "E_ARG_COUNT"),
            "expected E_ARG_COUNT on RUN, got: {rep_a:?}"
        );

        // Unknown field constraint & min > max
        let bad_constraints = r#"
#M_Bad:Bad{
  age:i32[min:100, max:10],
  name:str[bogus:1]
}
"#;
        let rep_m = check_program(&parse_program(bad_constraints).expect("parse"), &reg);
        assert!(
            rep_m.diagnostics.iter().any(|d| d.code == "E_INVALID_PROP"),
            "expected E_INVALID_PROP for min > max, got: {rep_m:?}"
        );
        assert!(
            rep_m.diagnostics.iter().any(|d| d.code == "E_UNKNOWN_FIELD_CONSTRAINT"),
            "expected E_UNKNOWN_FIELD_CONSTRAINT, got: {rep_m:?}"
        );
    }

    #[test]
    fn validates_rt_job_static_safety_rules() {
        let mut reg = ExtRegistry::new();
        let imu_manifest = aion_ext::ExtManifest::from_json_str(
            r#"{
              "abi": 1,
              "id": "aion/imu",
              "ver": "1.0.0",
              "caps": [],
              "fns": {
                "read_gyro": { "args": [], "ret": "f64", "async": false, "rt_safe": true },
                "write_pwm": { "args": [{"n":"ch","t":"i32"},{"n":"duty","t":"f64"}], "ret": "void", "async": false, "rt_safe": true },
                "calibrate_net": { "args": [], "ret": "bool", "async": true, "rt_safe": false }
              }
            }"#,
        )
        .expect("parse imu manifest");
        reg.register_manifest(imu_manifest).expect("register imu manifest");

        // 1. Valid hard real-time PID loop passes with 0 errors
        let good_rt = r#"
#EXT:imu = "aion/imu@1.0"
#FN_pid_step(err:f64, kp:f64) -> f64 {
  let out = CLAMP(err * kp, -1.0, 1.0)
  out -> RET
}
#FN_estop(code:i32) -> void {
  imu.write_pwm(0, 0.0)
}
#JOB_ctrl:RT[hz:1000, deadline_us:500, watchdog_ms:5, core:1, priority:20, on_fault:#FN_estop] {
  let gyro = imu.read_gyro()
  let cmd = #FN_pid_step(0.0 - gyro, 0.5)
  imu.write_pwm(0, cmd)
}
"#;
        let rep_good = check_program(&parse_program(good_rt).expect("parse good_rt"), &reg);
        assert!(rep_good.ok, "expected valid RT job to pass, got: {rep_good:?}");

        // 2. Missing on_fault + deadline > period -> E_RT_MISSING_FAULT_HANDLER + E_RT_INVALID_CONFIG
        let bad_cfg = r#"
#JOB_bad:RT[hz:1000, deadline_us:2000, watchdog_ms:5] {
  let x = 1.0 + 2.0
}
"#;
        let rep_cfg = check_program(&parse_program(bad_cfg).expect("parse bad_cfg"), &reg);
        assert!(
            rep_cfg.diagnostics.iter().any(|d| d.code == "E_RT_MISSING_FAULT_HANDLER"),
            "expected E_RT_MISSING_FAULT_HANDLER, got: {rep_cfg:?}"
        );
        assert!(
            rep_cfg.diagnostics.iter().any(|d| d.code == "E_RT_INVALID_CONFIG"),
            "expected E_RT_INVALID_CONFIG for deadline > period, got: {rep_cfg:?}"
        );

        // 3. Heap alloc (str, list, LOG), blocking call (SLEEP, non-rt_safe ext, #API), and unbounded for-loop
        let bad_body = r#"
#EXT:imu = "aion/imu@1.0"
#SRV_cloud:REMOTE[url:"https://api.example.com"]
#API_ping:#SRV_cloud.GET["/ping"] OUT{ok:bool}
#FN_estop(code:i32) -> void {
  imu.write_pwm(0, 0.0)
}
#FN_bad_helper(msg:str) -> void {
  LOG(msg)
}
#JOB_unsafe:RT[hz:500, deadline_us:1000, watchdog_ms:10, on_fault:#FN_estop] {
  let s = "heap"
  let items = [1, 2, 3]
  for x in items {
    let y = x
  }
  SLEEP(10)
  imu.calibrate_net()
  #API_ping()
  #FN_bad_helper(s)
}
"#;
        let rep_body = check_program(&parse_program(bad_body).expect("parse bad_body"), &reg);
        assert!(
            rep_body.diagnostics.iter().any(|d| d.code == "E_RT_HEAP_ALLOC"),
            "expected E_RT_HEAP_ALLOC, got: {rep_body:?}"
        );
        assert!(
            rep_body.diagnostics.iter().any(|d| d.code == "E_RT_BLOCKING_CALL"),
            "expected E_RT_BLOCKING_CALL, got: {rep_body:?}"
        );
        assert!(
            rep_body.diagnostics.iter().any(|d| d.code == "E_RT_UNBOUNDED_LOOP"),
            "expected E_RT_UNBOUNDED_LOOP, got: {rep_body:?}"
        );
    }

    #[test]
    fn suggests_deterministic_patches_for_unknown_ui_events_and_css_flex_hallucinations() {
        let reg = ExtRegistry::new();
        let src = r#"
#S_count:i32 = 0
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:column, justify:between, align:flex_start, spacing:12]{#N_btn}
#N_btn:BTN[w:140, h:44, corner_radius:8, bg:#2563EB]{#N_lbl} @click->#S_count = #S_count + 1
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Sumar"}
"#;
        let prog = parse_program(src).expect("should parse");
        let rep = check_program(&prog, &reg);
        assert!(!rep.ok);

        // 1. @click -> @tap (E_UNKNOWN_UI_EVENT + suggested_patch)
        let ev_diag = rep
            .diagnostics
            .iter()
            .find(|d| d.code == "E_UNKNOWN_UI_EVENT" && d.node_id.as_deref() == Some("#N_btn"))
            .expect("expected E_UNKNOWN_UI_EVENT on #N_btn");
        let ev_patch = ev_diag
            .suggested_patch
            .as_ref()
            .expect("expected suggested_patch for @click");
        assert!(
            ev_patch["code"].as_str().unwrap().contains("@tap->"),
            "expected @tap in patch: {ev_patch}"
        );

        // 2. corner_radius -> r and spacing -> gap
        let spacing_diag = rep
            .diagnostics
            .iter()
            .find(|d| d.code == "E_UNKNOWN_UI_PROP" && d.found.as_deref() == Some("spacing"))
            .expect("expected E_UNKNOWN_UI_PROP for spacing");
        assert!(
            spacing_diag.suggested_patch.as_ref().unwrap()["code"]
                .as_str()
                .unwrap()
                .contains("gap:12")
        );

        let radius_diag = rep
            .diagnostics
            .iter()
            .find(|d| d.code == "E_UNKNOWN_UI_PROP" && d.found.as_deref() == Some("corner_radius"))
            .expect("expected E_UNKNOWN_UI_PROP for corner_radius");
        assert!(
            radius_diag.suggested_patch.as_ref().unwrap()["code"]
                .as_str()
                .unwrap()
                .contains("r:8")
        );

        // 3. dir:column -> dir:col, justify:between -> justify:space_between, align:flex_start -> align:start
        let dir_diag = rep
            .diagnostics
            .iter()
            .find(|d| d.code == "E_TYPE_MISMATCH" && d.found.as_deref() == Some("column"))
            .expect("expected E_TYPE_MISMATCH for dir:column");
        assert!(
            dir_diag.suggested_patch.as_ref().unwrap()["code"]
                .as_str()
                .unwrap()
                .contains("dir:col")
        );

        let justify_diag = rep
            .diagnostics
            .iter()
            .find(|d| d.code == "E_TYPE_MISMATCH" && d.found.as_deref() == Some("between"))
            .expect("expected E_TYPE_MISMATCH for justify:between");
        assert!(
            justify_diag.suggested_patch.as_ref().unwrap()["code"]
                .as_str()
                .unwrap()
                .contains("justify:space_between")
        );

        let align_diag = rep
            .diagnostics
            .iter()
            .find(|d| d.code == "E_TYPE_MISMATCH" && d.found.as_deref() == Some("flex_start"))
            .expect("expected E_TYPE_MISMATCH for align:flex_start");
        assert!(
            align_diag.suggested_patch.as_ref().unwrap()["code"]
                .as_str()
                .unwrap()
                .contains("align:start")
        );
    }

    #[test]
    fn validates_typed_json_parse_and_static_sql_params_and_columns_against_models() {
        let mut reg = ExtRegistry::new();
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../manifests");
        reg.register_manifest_file(&base.join("aion-sqlite-1.0.0.json"))
            .unwrap();

        // 1. Typed JSON_PARSE(raw, #M_User) checks field access statically
        let json_src = r#"
#M_User:User{id:str, email:str}
#FN_extract(raw:str) -> str {
  let u = JSON_PARSE(raw, #M_User)
  u.emial -> RET
}
"#;
        let rep_json = check_program(&parse_program(json_src).expect("parse"), &reg);
        assert!(
            rep_json
                .diagnostics
                .iter()
                .any(|d| d.code == "E_UNKNOWN_FIELD" && d.found.as_deref() == Some("emial")),
            "expected E_UNKNOWN_FIELD on typed JSON_PARSE: {:?}",
            rep_json.diagnostics
        );

        // 2. SQLite placeholder mismatch (E_SQL_PARAM_MISMATCH) and column typo vs #M_Note (E_SQL_COLUMN_MISMATCH + suggested_patch)
        let sql_src = r#"
#EXT:db = "aion/sqlite@1.0"
#M_Note:Note{id:str, title:str}
#S_notes:list<#M_Note> = []
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->{ db.open("app.db"); #S_notes = db.query("SELECT id, titlo FROM notes WHERE id = ? AND title = ?", ["1"]) }
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Load"}
"#;
        let rep_sql = check_program(&parse_program(sql_src).expect("parse"), &reg);
        assert!(
            rep_sql
                .diagnostics
                .iter()
                .any(|d| d.code == "E_SQL_PARAM_MISMATCH"),
            "expected E_SQL_PARAM_MISMATCH: {:?}",
            rep_sql.diagnostics
        );
        let col_diag = rep_sql
            .diagnostics
            .iter()
            .find(|d| d.code == "E_SQL_COLUMN_MISMATCH" && d.found.as_deref() == Some("titlo"))
            .expect("expected E_SQL_COLUMN_MISMATCH for titlo");
        assert!(
            col_diag.suggested_patch.as_ref().unwrap()["code"]
                .as_str()
                .unwrap()
                .contains("SELECT id, title FROM notes"),
            "expected suggested_patch fixing titlo -> title: {:?}",
            col_diag.suggested_patch
        );
    }

    #[test]
    fn validates_erp_proto_tags_64bit_maps_multipart_blob_on401_file_picker_canvas_png_and_tablet() {
        let reg = ExtRegistry::new();
        let src = r#"
#SRV_erp:REMOTE[url:"https://erp.example.com", auth:#S_token, proto:on, on_401:#ACT_refresh]

#M_ErpSummary:ErpSummary{
  id:str @tag(1),
  users_count:i32 @tag(24),
  total_bytes:u64[tag:30],
  delta_cents:i64[tag:31],
  totals:map<str, f64> @tag(40),
  labels:map<str, str>
}

#API_summary:#SRV_erp.GET["/v1/summary"] OUT{#M_ErpSummary}
#API_upload_csd:#SRV_erp.POST["/v1/csd", multipart:true] IN{cer:map<str, any>, key:map<str, any>} OUT{ok:bool}
#API_download_pdf:#SRV_erp.GET["/v1/cfdi/:id/pdf", response:"blob"] IN{id:str} OUT{bytes}

#S_token:str = "" @sensitive
#S_summary:map<str, any> = {}
#S_cer:map<str, any> = {}
#S_files:list<map<str, any>> = []
#S_pdf:bytes = []
#S_cmds:list<map<str, any>> = []
#S_sig_png:bytes = []

#ACT_refresh {
  #S_token = "refreshed"
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_shell}
#N_shell:FLEX[dir:row, dir_mobile:col, dir_tablet:row, dir_desktop:row, gap:12, w:100%, h:100%, scroll:true]{#N_side, #N_main}
#N_side:FLEX[dir:col, gap:8, w:100%, w_mobile:100%, w_tablet:180, w_desktop:240, h:120]{#N_btn_pick, #N_btn_multi}
#N_main:FLEX[dir:col, gap:12, cols_mobile:1, cols_tablet:2, cols_desktop:3, w_mobile:100%, w_tablet:0, w_desktop:0, grow:1, h:320, scroll:true]{#N_canvas, #N_btn_sign, #N_btn_pdf}
#N_canvas:CANVAS[w:300, h:140, bg:#FFFFFF, bind:#S_cmds]
#N_btn_pick:BTN[w:160, h:40, r:8, bg:#2563EB]{#N_lbl_pick} @tap->#S_cer = PICK_FILE(".cer,.key")
#N_lbl_pick:TXT[size:14, weight:600, color:#FFFFFF]{"Elegir CSD"}
#N_btn_multi:BTN[w:160, h:40, r:8, bg:#334155]{#N_lbl_multi} @tap->#S_files = PICK_FILES("image/*,.xml")
#N_lbl_multi:TXT[size:14, weight:600, color:#FFFFFF]{"Elegir XMLs"}
#N_btn_sign:BTN[w:160, h:40, r:8, bg:#059669]{#N_lbl_sign} @tap->{ #S_sig_png = CANVAS_TO_PNG(#N_canvas); DOWNLOAD(#S_sig_png, "firma.png", "image/png") }
#N_lbl_sign:TXT[size:14, weight:600, color:#FFFFFF]{"Exportar Firma"}
#N_btn_pdf:BTN[w:160, h:40, r:8, bg:#7C3AED]{#N_lbl_pdf} @tap->CALL(#API_download_pdf, {id:"123"})=>#S_pdf=res @tap->DOWNLOAD(#S_pdf, "factura.pdf", "application/pdf") @err->TOAST("Error PDF")
#N_lbl_pdf:TXT[size:14, weight:600, color:#FFFFFF]{"Descargar PDF"}
"#;
        let prog = parse_program(src).expect("parse erp program");
        let rep = check_program(&prog, &reg);
        let errs: Vec<_> = rep
            .diagnostics
            .iter()
            .filter(|d| matches!(d.severity, aion_ast::Severity::Error))
            .collect();
        assert!(errs.is_empty(), "expected 0 errors, got: {errs:?}");

        // Duplicate Protobuf tag should emit E_DUPLICATE_PROTO_TAG.
        let dup_src = r#"
#M_Bad:Bad{a:i32 @tag(5), b:str[tag:5]}
"#;
        let rep_dup = check_program(&parse_program(dup_src).expect("parse"), &reg);
        assert!(
            rep_dup.diagnostics.iter().any(|d| d.code == "E_DUPLICATE_PROTO_TAG"),
            "expected E_DUPLICATE_PROTO_TAG: {:?}",
            rep_dup.diagnostics
        );
    }

    #[test]
    fn nested_router_and_list_visible_expr_pass_checker() {
        let reg = ExtRegistry::new();
        let src = r##"
#M_User:User{uid:str, email:str}
#S_uid:str = "u1"
#S_email_norm:str = "admin@erp.mx"
#S_users:list<#M_User> = []
#C_can_manage_users:bool = true
#THEME{accent:#059669, accent_dark:#047857, border:#CBD5E1}

#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:#F8FAFC]{#N_shell}
#N_shell:FLEX[dir_mobile:col, dir_desktop:row, justify:start, align:stretch, gap:0]{#N_sidebar, #N_router}
#N_sidebar:FLEX[dir:col, w_mobile:100%, w_desktop:240, h:56, bg:#0F172A]{#N_sb_txt}
#N_sb_txt:TXT[size:16, weight:700, color:#FFFFFF]{"ERP"}
#N_router:ROUTER[initial:#N_scr_users, grow:1]{#N_scr_users}
#N_scr_users:FLEX[dir:col, pad:16, gap:12]{#N_list}
#N_list:LIST[dir:col, gap:8, bind:#S_users]{#N_row}
#N_row:FLEX[dir:row, justify:space_between, align:center, gap:8]{#N_row_email, #N_btn_del}
#N_row_email:TXT[size:14, weight:500, color:#0F172A]{"{item.email}"}
#N_btn_del:BTN[w:80, h:32, r:6, bg:#EF4444, focus_border:theme.accent_dark, visible:item.uid != #S_uid && LOWER(item.email) != #S_email_norm]{#N_lbl_del} @tap->TOAST("ok")
#N_lbl_del:TXT[size:12, weight:600, color:#FFFFFF, visible:#C_can_manage_users]{"Eliminar"}
"##;
        let prog = parse_program(src).expect("parse program");
        let rep = check_program(&prog, &reg);
        let errs: Vec<_> = rep
            .diagnostics
            .iter()
            .filter(|d| matches!(d.severity, aion_ast::Severity::Error))
            .collect();
        assert!(errs.is_empty(), "expected 0 errors, got: {errs:?}");

        // Non-boolean visible expression must be rejected with E_TYPE_MISMATCH.
        let bad_src = r##"
#M_User:User{uid:str}
#S_users:list<#M_User> = []
#N_root:ROOT[w:100%, h:100%]{#N_list}
#N_list:LIST[dir:col, gap:8, bind:#S_users]{#N_row}
#N_row:TXT[size:14, weight:500, color:#0F172A, visible:item.uid]{"{item.uid}"}
"##;
        let bad_rep = check_program(&parse_program(bad_src).expect("parse bad"), &reg);
        assert!(
            bad_rep.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH"),
            "expected E_TYPE_MISMATCH for non-bool visible expr: {:?}",
            bad_rep.diagnostics
        );
    }

    #[test]
    fn checker_warns_uninterpolated_signal_in_act_and_accepts_ui_for_and_list_coalesce() {
        let reg = ExtRegistry::new();
        let src = r##"
#M_Sale:Sale{customer:str, total:f64, paid:bool}
#S_sales:list<#M_Sale> = []
#S_query:str = "MX"
#S_out:str = ""
#S_sum:f64 = 0.0

#ACT_filter {
  #S_out = "{#S_query}"
  let mut acc = 0.0
  for s, idx in #S_sales {
    if s.paid {
      acc = acc + s.total
    }
  }
  #S_sum = acc
}

#N_root:ROOT[w:100%, h:100%]{#N_list}
#N_list:LIST[dir:col, gap:8, bind:#S_sales]{#N_row}
#N_row:TXT[size:14, weight:500, color:#0F172A, w:120, ellipsis:true]{"{item.customer ?? \"\"} {FMT_MONEY(item.total ?? 0.0, \"$\")}"}
"##;
        let prog = parse_program(src).expect("parse program");
        let rep = check_program(&prog, &reg);
        let errs: Vec<_> = rep
            .diagnostics
            .iter()
            .filter(|d| matches!(d.severity, aion_ast::Severity::Error))
            .collect();
        assert!(errs.is_empty(), "expected 0 errors, got: {errs:?}");
        assert!(
            rep.diagnostics
                .iter()
                .any(|d| d.code == "W_UNINTERPOLATED_STRING"),
            "expected W_UNINTERPOLATED_STRING warning, got: {:?}",
            rep.diagnostics
        );
    }

    #[test]
    fn checker_rejects_signal_mutations_on_local_variables() {
        let reg = ExtRegistry::new();
        let src = r##"
#M_Item:Item{id:str, name:str}
#S_raw:list<#M_Item> = []
#S_out:list<#M_Item> = []
#ACT_build {
  let mut built = [];
  for it in #S_raw {
    PUSH(built, it);
    REMOVE(built, 0);
    SETAT(built, 0, it);
    UPDATE_WHERE(built, "id", "1", {name: "X"});
    REMOVE_WHERE(built, "id", "1");
    TOGGLE_ITEM(built, it);
    MAP_SET(built, "k", "v")
  };
  #S_out = built
}
"##;
        let prog = parse_program(src).expect("parse program");
        let rep = check_program(&prog, &reg);
        assert!(!rep.ok, "expected checker errors for mutating local variable");
        let mut_errs: Vec<_> = rep
            .diagnostics
            .iter()
            .filter(|d| d.code == "E_MUTATION_TARGET_NOT_SIGNAL")
            .collect();
        assert_eq!(
            mut_errs.len(),
            7,
            "expected 7 E_MUTATION_TARGET_NOT_SIGNAL errors, got: {mut_errs:?}"
        );
        assert!(
            mut_errs[0]
                .fix_hint
                .as_deref()
                .unwrap_or("")
                .contains("LIST_PUSH(built, item)"),
            "expected PUSH fix_hint to suggest LIST_PUSH, got: {:?}",
            mut_errs[0]
        );
    }

    #[test]
    fn validates_mongo_1_3_0_and_crypto_server_only_signatures() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../manifests");
        let mut reg = ExtRegistry::new();
        reg.register_manifest_file(&base.join("aion-mongo-1.3.0.json"))
            .unwrap();
        reg.register_manifest_file(&base.join("aion-crypto-1.0.0.json"))
            .unwrap();

        let src = r#"
#CFG:ENV{MONGO_URI, ENC_SECRET}
#EXT:db = "aion/mongo@1.3"
#EXT:crypto = "aion/crypto@1.0"
#SRV_main:HTTP[port:8080, proto:on]

#API_ledger:#SRV_main.POST["/v1/ledger"] IN{folio:str, secret:str} OUT{ok:bool} {
  db.connect(CFG.MONGO_URI)
  let salt = crypto.generate_random_bytes(16)
  let key = crypto.derive_key_pbkdf2_sha256(CFG.ENC_SECRET, salt, 10000, 32)
  let enc = crypto.encrypt_aes_256_gcm(in.secret, key)
  let dec = crypto.decrypt_aes_256_gcm(enc, key)
  let digest = crypto.sha256_hex(dec)

  let idx = db.ensure_index("journal", [{field: "folio", dir: 1}], {name: "ux_folio", unique: true})
  let tx = db.tx_begin()
  let cnt = db.count("journal", {folio: in.folio}, tx)
  let page = db.find_many_opts("journal", {}, {sort: {seq: -1}, limit: 20, skip: 0, projection: {folio: 1}}, tx)
  let seq = db.find_one_and_update("counters", {_id: "poliza"}, {$inc: {seq: 1}}, {upsert: true, return_document: "after"}, tx)
  let bulk = db.bulk_write("journal", [{insert_one: {document: {folio: in.folio, enc: enc, hash: digest, idx: idx}}}], true, tx)
  let agg = db.aggregate("journal", [{$match: {folio: in.folio}}], tx)
  db.tx_commit(tx)
  {ok: cnt >= 0} -> RET
}
"#;
        let prog = parse_program(src).expect("parse program");
        let rep = check_program(&prog, &reg);
        assert!(
            rep.ok,
            "expected mongo@1.3 + crypto@1.0 program to pass check, got: {:?}",
            rep.diagnostics
        );

        // Calling aion/crypto from client UI node must fail with E_EXT_SERVER_ONLY
        let client_bad = r#"
#EXT:crypto = "aion/crypto@1.0"
#S_out:str = ""
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#FFFFFF]{#N_btn}
#N_btn:BTN[w:120, h:40, r:8, bg:#2563EB]{#N_lbl} @tap->#S_out=crypto.sha256_hex("abc")
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Hash"}
"#;
        let bad_prog = parse_program(client_bad).expect("parse client_bad");
        let bad_rep = check_program(&bad_prog, &reg);
        assert!(
            bad_rep.diagnostics.iter().any(|d| d.code == "E_EXT_SERVER_ONLY"),
            "expected E_EXT_SERVER_ONLY, got: {:?}",
            bad_rep.diagnostics
        );
    }

    #[test]
    fn client_json_parse_and_stringify_pass_without_errors_or_warnings() {
        let src = r#"
#M_Profile:Profile{name:str, age:i32, active:bool}
#S_raw:str = "{\"name\":\"Peña\",\"age\":30,\"active\":true}"
#S_profile:#M_Profile = {name: "Peña", age: 30, active: true}
#S_serialized:str = ""
#S_name:str = ""
#S_city:str = ""

#C_json_out:str = JSON_STRINGIFY(#S_profile)
#C_parsed_name:str = MAP_GET(JSON_PARSE(#S_raw), "name", "anon")
#C_parsed_age:i32 = MAP_GET(JSON_PARSE(#S_raw), "age", 0)
#C_typed:#M_Profile = JSON_PARSE(#S_raw, #M_Profile)

#ACT_roundtrip {
  let encoded = JSON_STRINGIFY(#S_profile)
  let decoded = JSON_PARSE(encoded)
  #S_serialized = encoded
  #S_name = MAP_GET(decoded, "name", "")
  #S_city = decoded.city ?? "CDMX"
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col} @init->#S_name=MAP_GET(JSON_PARSE(#S_raw), "name", "")
#N_col:FLEX[dir:col, gap:12, pad:12, bg:#FFFFFF, r:8]{#N_inp, #N_btn, #N_txt}
#N_inp:INP[w:240, h:40, r:8, bind:#S_raw]{"JSON"} @change->#S_name=MAP_GET(JSON_PARSE(#S_raw), "name", "empty")
#N_btn:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->{ #S_serialized = JSON_STRINGIFY(#S_profile); RUN(#ACT_roundtrip) }
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Roundtrip"}
#N_txt:TXT[w:100%, size:14, color:#0F172A]{"{#C_parsed_name} - {#C_json_out}"}
"#;
        let prog = parse_program(src).expect("parse program");
        let rep = check_program(&prog, &ExtRegistry::new());
        assert!(
            rep.ok && rep.diagnostics.is_empty(),
            "expected zero errors and zero warnings for client JSON_PARSE/JSON_STRINGIFY, got: {:?}",
            rep.diagnostics
        );

        // Wrong argument type for JSON_PARSE (passing i32 instead of str) must report E_TYPE_MISMATCH
        let bad_src = r#"
#S_num:i32 = 42
#C_bad:str = MAP_GET(JSON_PARSE(#S_num), "k", "")
"#;
        let bad_prog = parse_program(bad_src).expect("parse bad_src");
        let bad_rep = check_program(&bad_prog, &ExtRegistry::new());
        assert!(
            bad_rep.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH"),
            "expected E_TYPE_MISMATCH for JSON_PARSE(i32), got: {:?}",
            bad_rep.diagnostics
        );
    }

    #[test]
    fn base64_encode_and_decode_client_typing_and_api_download_compat() {
        let src = r##"
#SRV_api:REMOTE[url:"https://api.example.com", auth:#S_token]
#API_send_email:#SRV_api.POST["/v1/email/send"] IN{to:str, filename:str, content_b64:str} OUT{ok:bool}

#S_token:str = "tok"
#S_cer:map<str, any> = {}
#S_raw_bytes:bytes = []
#S_text:str = "Facturación MX — Año 2026"
#S_b64_from_bytes:str = ""
#S_b64_from_str:str = ""
#S_decoded:bytes = []
#S_sent:bool = false

#ACT_process_b64 {
  #S_b64_from_bytes = BASE64_ENCODE(#S_raw_bytes)
  #S_b64_from_str = BASE64_ENCODE(#S_text)
  #S_decoded = BASE64_DECODE(#S_b64_from_str)
  DOWNLOAD(BASE64_DECODE(#S_b64_from_str), "factura.xml", "application/xml")
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, gap:12, w:100%]{#N_btn_run, #N_btn_send}
#N_btn_run:BTN[w:180, h:44, r:8, bg:#2563EB]{#N_lbl_run} @tap->RUN(#ACT_process_b64)
#N_lbl_run:TXT[size:14, weight:600, color:#FFFFFF]{"Procesar"}
#N_btn_send:BTN[w:180, h:44, r:8, bg:#059669]{#N_lbl_send} @tap->CALL(#API_send_email, {to:"cliente@erp.mx", filename:"csd.cer", content_b64:BASE64_ENCODE(#S_cer.bytes)})=>#S_sent=res.ok @err->TOAST("Error enviando")
#N_lbl_send:TXT[size:14, weight:600, color:#FFFFFF]{"Enviar Email"}
"##;
        let prog = parse_program(src).expect("parse base64 client program");
        let rep = check_program(&prog, &ExtRegistry::new());
        let errs: Vec<_> = rep
            .diagnostics
            .iter()
            .filter(|d| matches!(d.severity, aion_ast::Severity::Error))
            .collect();
        assert!(
            errs.is_empty(),
            "expected 0 errors for BASE64_ENCODE/BASE64_DECODE client usage, got: {errs:?}"
        );

        // Wrong argument type for BASE64_ENCODE (i32) -> E_TYPE_MISMATCH
        let bad_enc = r#"
#S_num:i32 = 42
#C_bad:str = BASE64_ENCODE(#S_num)
"#;
        let rep_bad_enc = check_program(&parse_program(bad_enc).expect("parse"), &ExtRegistry::new());
        assert!(
            rep_bad_enc.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH"),
            "expected E_TYPE_MISMATCH for BASE64_ENCODE(i32), got: {:?}",
            rep_bad_enc.diagnostics
        );

        // Wrong argument type for BASE64_DECODE (i32) -> E_TYPE_MISMATCH
        let bad_dec = r#"
#S_num:i32 = 42
#C_bad:bytes = BASE64_DECODE(#S_num)
"#;
        let rep_bad_dec = check_program(&parse_program(bad_dec).expect("parse"), &ExtRegistry::new());
        assert!(
            rep_bad_dec.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH"),
            "expected E_TYPE_MISMATCH for BASE64_DECODE(i32), got: {:?}",
            rep_bad_dec.diagnostics
        );
    }

    #[test]
    fn validates_deferred_modules_boundaries_cycles_and_err_handlers() {
        let tmp = std::env::temp_dir().join(format!(
            "aion_deferred_check_{}",
            std::process::id()
        ));
        let libs = tmp.join("libs");
        std::fs::create_dir_all(&libs).unwrap();

        let invoices_src = r##"
#S_inv_total:f64 = 0.0
#N_scr_invoices:FLEX[dir:col, gap:8, w:100%]{#N_inv_title}
#N_inv_title:TXT[size:16, weight:700, color:#0F172A]{"Facturas: {#S_inv_total}"}
"##;
        let sales_src = r##"
#S_sal_modal_open:bool = false
#C_sal_summary:str = "Total: " + TO_STR(#S_inv_total)
#N_scr_sales:FLEX[dir:col, gap:8, w:100%]{#N_sal_title, #N_sal_btn}
#N_sal_title:TXT[size:16, weight:700, color:#0F172A]{"Ventas ({#S_company_id}) - {#C_sal_summary}"}
#N_sal_btn:BTN[w:160, h:40, r:8, bg:#2563EB]{#N_sal_btn_lbl} @tap->#S_sal_modal_open=true
#N_sal_btn_lbl:TXT[size:14, color:#FFFFFF]{"Abrir Modal"}
#N_mod_sal_status:MODAL[open:#S_sal_modal_open]{#N_mod_sal_box}
#N_mod_sal_box:FLEX[dir:col, pad:16, bg:#FFFFFF, r:12]{#N_mod_sal_txt}
#N_mod_sal_txt:TXT[size:14, color:#0F172A]{"Estado de Venta"}
"##;
        let core_ok_src = r##"
#USE_DEFERRED:invoices "libs/invoices.aion" entry:#N_scr_invoices
#USE_DEFERRED:sales "libs/sales.aion" entry:#N_scr_sales depends:[invoices]

#S_token:str = "" @sensitive
#S_company_id:str = "acme"
#C_sales_ready:bool = MODULE_LOADED("sales")

#ACT_logout {
  UNLOAD_MODULES();
  #S_token = "";
  NAV(#N_scr_home)
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_shell}
#N_shell:FLEX[dir:col, gap:12, w:100%, h:100%]{#N_nav_row, #N_router}
#N_nav_row:FLEX[dir:row, gap:8, w:100%]{#N_btn_sales, #N_btn_logout}
#N_btn_sales:BTN[w:140, h:40, r:8, bg:#2563EB]{#N_lbl_sales} @tap->{ LOAD_MODULE("sales"); NAV(#N_scr_sales) } @err->TOAST("No contratado")
#N_lbl_sales:TXT[size:14, color:#FFFFFF]{"Ventas"}
#N_btn_logout:BTN[w:120, h:40, r:8, bg:#64748B]{#N_lbl_logout} @tap->RUN(#ACT_logout)
#N_lbl_logout:TXT[size:14, color:#FFFFFF]{"Salir"}
#N_router:ROUTER[initial:#N_scr_home, deferred:true, grow:1]{#N_scr_home}
#N_scr_home:FLEX[dir:col, gap:8, w:100%]{#N_home_txt}
#N_home_txt:TXT[size:16, color:#0F172A]{"Home"}
"##;
        std::fs::write(libs.join("invoices.aion"), invoices_src).unwrap();
        std::fs::write(libs.join("sales.aion"), sales_src).unwrap();
        let app_path = tmp.join("app.aion");
        std::fs::write(&app_path, core_ok_src).unwrap();

        let prog = aion_parser::parse_file_with_includes(&app_path).expect("parse deferred app");
        let rep = check_program(&prog, &ExtRegistry::new());
        let errs: Vec<_> = rep
            .diagnostics
            .iter()
            .filter(|d| matches!(d.severity, aion_ast::Severity::Error))
            .collect();
        assert!(errs.is_empty(), "expected 0 errors for valid deferred app, got: {errs:?}");

        // 1. Core referencing internal signal of sales -> E_DEFERRED_BOUNDARY_VIOLATION
        let bad_boundary = core_ok_src.replace(
            "#N_home_txt:TXT[size:16, color:#0F172A]{\"Home\"}",
            "#N_home_txt:TXT[size:16, color:#0F172A]{\"Leak: {#S_sal_modal_open}\"}",
        );
        std::fs::write(&app_path, &bad_boundary).unwrap();
        let prog_b = aion_parser::parse_file_with_includes(&app_path).expect("parse");
        let rep_b = check_program(&prog_b, &ExtRegistry::new());
        assert!(
            rep_b.diagnostics.iter().any(|d| d.code == "E_DEFERRED_BOUNDARY_VIOLATION"),
            "expected E_DEFERRED_BOUNDARY_VIOLATION, got: {:?}",
            rep_b.diagnostics
        );

        // 2. Missing @err on NAV(#N_scr_sales) -> E_MISSING_ERR_HANDLER
        let bad_err = core_ok_src.replace(
            "@tap->{ LOAD_MODULE(\"sales\"); NAV(#N_scr_sales) } @err->TOAST(\"No contratado\")",
            "@tap->NAV(#N_scr_sales)",
        );
        std::fs::write(&app_path, &bad_err).unwrap();
        let prog_e = aion_parser::parse_file_with_includes(&app_path).expect("parse");
        let rep_e = check_program(&prog_e, &ExtRegistry::new());
        assert!(
            rep_e.diagnostics.iter().any(|d| d.code == "E_MISSING_ERR_HANDLER"),
            "expected E_MISSING_ERR_HANDLER on deferred NAV without @err, got: {:?}",
            rep_e.diagnostics
        );

        // 3. Undeclared dependency between deferred modules -> E_UNDECLARED_MODULE_DEP
        let bad_dep = core_ok_src.replace("depends:[invoices]", "");
        std::fs::write(&app_path, &bad_dep).unwrap();
        let prog_d = aion_parser::parse_file_with_includes(&app_path).expect("parse");
        let rep_d = check_program(&prog_d, &ExtRegistry::new());
        assert!(
            rep_d.diagnostics.iter().any(|d| d.code == "E_UNDECLARED_MODULE_DEP"),
            "expected E_UNDECLARED_MODULE_DEP, got: {:?}",
            rep_d.diagnostics
        );

        // 4. Circular dependency between deferred modules -> E_MODULE_CYCLE
        let bad_cycle = core_ok_src.replace(
            "#USE_DEFERRED:invoices \"libs/invoices.aion\" entry:#N_scr_invoices",
            "#USE_DEFERRED:invoices \"libs/invoices.aion\" entry:#N_scr_invoices depends:[sales]",
        );
        std::fs::write(&app_path, &bad_cycle).unwrap();
        let prog_c = aion_parser::parse_file_with_includes(&app_path).expect("parse");
        let rep_c = check_program(&prog_c, &ExtRegistry::new());
        assert!(
            rep_c.diagnostics.iter().any(|d| d.code == "E_MODULE_CYCLE"),
            "expected E_MODULE_CYCLE, got: {:?}",
            rep_c.diagnostics
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
