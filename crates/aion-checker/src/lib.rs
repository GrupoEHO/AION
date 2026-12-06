<<<<<<< HEAD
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
            let p = parse_program(&content).unwrap_or_else(|e| panic!("{rel} parse failed: {e:?}"));
            let r = check_program(&p, &reg);
            assert!(r.ok, "{rel} check failed: {}", r.to_json_pretty().unwrap());
            assert_eq!(
                r.warning_count,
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
#S_token:str = "" @sensitive @persist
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
#S_token:str = "" @sensitive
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
}
=======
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
            let p = parse_program(&content).unwrap_or_else(|e| panic!("{rel} parse failed: {e:?}"));
            let r = check_program(&p, &reg);
            assert!(r.ok, "{rel} check failed: {}", r.to_json_pretty().unwrap());
            assert_eq!(
                r.warning_count,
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
#S_token:str = "" @sensitive @persist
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
#S_token:str = "" @sensitive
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
}
>>>>>>> 5f1bc0f21ce799cb0f8afc52593a55ca128324b2
