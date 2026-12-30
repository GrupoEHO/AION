use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use aion_ast::{Expr, ExprKind, FlatNode, HttpMethod, NodeKind, Program, TestStmt};
use aion_ext::{ExtRegistry, MockExtReply};
use aion_runtime_net::{build_router, json_to_ext_value, RuntimeConfig};
use axum::body::Body;
use axum::http::{Method, Request};
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::sim::{run_prop_test_steps, run_ui_test_steps};

/// Executes a single `#TEST_*` node (`UI`, `API`, or `PROP`).
/// Returns `Some((result_json, passed))` if `node` is a `NodeKind::Test`, or `None` otherwise.
pub(crate) fn run_single_test_node(
    program: &Program,
    node: &FlatNode,
    registry: &Arc<ExtRegistry>,
    config: &RuntimeConfig,
    api_router_cache: &mut Option<Result<axum::Router, String>>,
) -> Option<(Value, bool)> {
    let NodeKind::Test(test_node) = &node.kind else {
        return None;
    };

    if test_node.kind == "PROP" {
        let prop_rep = run_prop_test_steps(program, test_node);
        return if prop_rep.passed {
            Some((
                json!({
                    "id": node.id.as_str(),
                    "kind": "PROP",
                    "passed": true,
                    "cases": prop_rep.cases_run,
                    "seed": prop_rep.seed
                }),
                true,
            ))
        } else {
            Some((
                json!({
                    "id": node.id.as_str(),
                    "kind": "PROP",
                    "passed": false,
                    "cases": prop_rep.cases_run,
                    "seed": prop_rep.seed,
                    "shrink_steps": prop_rep.shrink_steps,
                    "counterexample": prop_rep.counterexample,
                    "error": prop_rep.error.unwrap_or_else(|| "property failed".to_string())
                }),
                false,
            ))
        };
    }

    let outcome = match test_node.kind.as_str() {
        "UI" => run_ui_test_steps(program, &test_node.steps),
        "API" => {
            let has_overrides = test_node.steps.iter().any(|s| {
                matches!(
                    s,
                    TestStmt::MockExt { .. }
                        | TestStmt::ProvideClock { .. }
                        | TestStmt::ProvideEnv { .. }
                        | TestStmt::ProvideFs { .. }
                )
            });
            if has_overrides {
                match build_overridden_api_router(program, registry, config, &test_node.steps) {
                    Ok(router) => run_api_test_steps(&router, &test_node.steps),
                    Err(e) => Err(e),
                }
            } else {
                if api_router_cache.is_none() {
                    *api_router_cache = Some(
                        build_router(program.clone(), registry.clone(), config.clone())
                            .map_err(|e| format!("failed to build in-memory API router: {e}")),
                    );
                }
                match api_router_cache.as_ref() {
                    Some(Ok(router)) => run_api_test_steps(router, &test_node.steps),
                    Some(Err(e)) => Err(e.clone()),
                    None => Err("failed to initialize in-memory API router".to_string()),
                }
            }
        }
        other => Err(format!(
            "unsupported test kind `{other}` (expected UI, API, or PROP)"
        )),
    };

    match outcome {
        Ok(()) => Some((
            json!({
                "id": node.id.as_str(),
                "kind": test_node.kind,
                "passed": true
            }),
            true,
        )),
        Err(err) => Some((
            json!({
                "id": node.id.as_str(),
                "kind": test_node.kind,
                "passed": false,
                "error": err
            }),
            false,
        )),
    }
}

/// Executes all `#TEST_<name>:UI`, `#TEST_<name>:API`, and `#TEST_<name>:PROP` blocks
/// in a parsed AION program. Returns `(report_json, all_passed)`.
pub fn run_program_tests(
    program: &Program,
    registry: Arc<ExtRegistry>,
    config: RuntimeConfig,
) -> (Value, bool) {
    let mut results = Vec::new();
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut api_router_cache: Option<Result<axum::Router, String>> = None;

    for node in &program.nodes {
        if let Some((res_json, ok)) =
            run_single_test_node(program, node, &registry, &config, &mut api_router_cache)
        {
            if ok {
                passed += 1;
            } else {
                failed += 1;
            }
            results.push(res_json);
        }
    }

    let ok = failed == 0;
    let report = json!({
        "ok": ok,
        "total": passed + failed,
        "passed": passed,
        "failed": failed,
        "results": results,
    });
    (report, ok)
}

fn build_overridden_api_router(
    program: &Program,
    base_registry: &Arc<ExtRegistry>,
    base_config: &RuntimeConfig,
    steps: &[TestStmt],
) -> Result<axum::Router, String> {
    let mut reg = (**base_registry).clone();
    let mut cfg = base_config.clone();

    let mut ext_map: BTreeMap<String, (String, String)> = BTreeMap::new();
    for node in &program.nodes {
        if let NodeKind::Ext(e) = &node.kind {
            ext_map.insert(e.alias.clone(), (e.module_id.clone(), e.version_req.clone()));
        }
    }

    let mut per_alias_queues: BTreeMap<String, BTreeMap<String, VecDeque<MockExtReply>>> =
        BTreeMap::new();
    let mut per_alias_sticky: BTreeMap<String, BTreeMap<String, MockExtReply>> = BTreeMap::new();
    let mut touched_aliases: BTreeSet<String> = BTreeSet::new();

    for step in steps {
        match step {
            TestStmt::MockExt {
                target,
                value,
                once,
                ..
            } => {
                let Some((alias, fn_name)) = target.split_once('.') else {
                    return Err(format!(
                        "invalid `provide ext` target `{target}` (expected `alias.fn`)"
                    ));
                };
                let jval = eval_const_expr_to_json(value);
                let reply = if let Some(err_msg) = jval.get("$err").and_then(Value::as_str) {
                    MockExtReply::Err(err_msg.to_string())
                } else {
                    MockExtReply::Value(json_to_ext_value(&jval))
                };
                touched_aliases.insert(alias.to_string());
                if *once {
                    per_alias_queues
                        .entry(alias.to_string())
                        .or_default()
                        .entry(fn_name.to_string())
                        .or_default()
                        .push_back(reply);
                } else {
                    per_alias_sticky
                        .entry(alias.to_string())
                        .or_default()
                        .insert(fn_name.to_string(), reply);
                }
            }
            TestStmt::ProvideClock { value, .. } => {
                let jval = eval_const_expr_to_json(value);
                let raw = match jval {
                    Value::String(s) => s,
                    Value::Number(n) => n.to_string(),
                    other => other.to_string(),
                };
                cfg = cfg.with_env("AION_TEST_NOW_MS", raw);
            }
            TestStmt::ProvideEnv { key, value, .. } => {
                let jval = eval_const_expr_to_json(value);
                let raw = match jval {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                cfg = cfg.with_env(key.clone(), raw);
            }
            TestStmt::ProvideFs { .. } => {}
            _ => {}
        }
    }

    for alias in touched_aliases {
        let (module_id, version_req) = ext_map
            .get(&alias)
            .cloned()
            .unwrap_or_else(|| (alias.clone(), "1.0".to_string()));
        let queues = per_alias_queues.remove(&alias).unwrap_or_default();
        let sticky = per_alias_sticky.remove(&alias).unwrap_or_default();
        reg.apply_mock_overrides(&module_id, &version_req, queues, sticky);
    }

    build_router(program.clone(), Arc::new(reg), cfg)
        .map_err(|e| format!("failed to build in-memory API router: {e}"))
}

fn run_api_test_steps(router: &axum::Router, steps: &[TestStmt]) -> Result<(), String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("failed to start tokio runtime: {e}"))?;

    rt.block_on(async {
        for (idx, step) in steps.iter().enumerate() {
            let TestStmt::ApiCall {
                method,
                path,
                payload,
                headers,
                expect_status,
                ..
            } = step
            else {
                continue;
            };

            let http_method = match method {
                HttpMethod::Get => Method::GET,
                HttpMethod::Post => Method::POST,
                HttpMethod::Put => Method::PUT,
                HttpMethod::Patch => Method::PATCH,
                HttpMethod::Delete => Method::DELETE,
            };

            let mut builder = Request::builder().method(http_method).uri(path.as_str());

            if let Some(hdr_expr) = headers {
                if let Value::Object(map) = eval_const_expr_to_json(hdr_expr) {
                    for (k, v) in map {
                        let s = match v {
                            Value::String(s) => s,
                            other => other.to_string(),
                        };
                        builder = builder.header(k, s);
                    }
                }
            }

            let body = if let Some(p_expr) = payload {
                builder = builder.header("content-type", "application/json");
                let bytes = serde_json::to_vec(&eval_const_expr_to_json(p_expr))
                    .map_err(|e| format!("step #{idx}: failed to serialize payload: {e}"))?;
                Body::from(bytes)
            } else {
                Body::empty()
            };

            let req = builder
                .body(body)
                .map_err(|e| format!("step #{idx}: failed to build request: {e}"))?;

            let resp = router
                .clone()
                .oneshot(req)
                .await
                .map_err(|e| format!("step #{idx}: request error: {e}"))?;

            let actual = resp.status().as_u16() as i32;
            if actual != *expect_status {
                let body_bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
                    .await
                    .unwrap_or_default();
                let body_str = String::from_utf8_lossy(&body_bytes);
                return Err(format!(
                    "step #{idx} ({path}): expected HTTP status {expect_status}, got {actual} (body: {body_str})"
                ));
            }
        }
        Ok(())
    })
}

pub(crate) fn eval_const_expr_to_json(expr: &Expr) -> Value {
    match &expr.kind {
        ExprKind::Int(n) => json!(n),
        ExprKind::Float(f) => json!(f),
        ExprKind::Str(s) => json!(s),
        ExprKind::Bool(b) => json!(b),
        ExprKind::Null => Value::Null,
        ExprKind::Member { object, field } => {
            if let ExprKind::NodeRef(id) = &object.kind {
                if id.prefix() == Some(aion_ast::NodePrefix::Enum) {
                    return json!(field);
                }
            }
            Value::Null
        }
        ExprKind::List(items) => Value::Array(items.iter().map(eval_const_expr_to_json).collect()),
        ExprKind::Object(entries) => {
            let mut m: BTreeMap<String, Value> = BTreeMap::new();
            for (k, v) in entries {
                m.insert(k.clone(), eval_const_expr_to_json(v));
            }
            serde_json::to_value(m).unwrap_or(Value::Null)
        }
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aion_checker::check_program;
    use aion_parser::parse_program;

    #[test]
    fn runs_native_ui_and_api_test_blocks_with_theme_tokens() {
        let src = r##"
#E_Status:ENUM{Idle, Done}
#S_dark:bool = false
#S_status:#E_Status = #E_Status.Idle
#S_count:i32 = 0
#C_surface:str = theme.surface
#THEME[mode:#S_dark]{
  primary: #2563EB | #60A5FA,
  surface: #FFFFFF | #1E293B,
  text: #0F172A | #F8FAFC
}
#ACT_inc(delta:i32, st:#E_Status) {
  #S_count = #S_count + delta;
  #S_status = st
}
#SRV_main:HTTP[port:8080, proto:on]
#API_create:#SRV_main.POST["/v1/users"] IN{name:str[min_len:2, max_len:40], age:i32[min:0, default:18]} OUT{ok:bool, age:i32} {
  {ok: true, age: in.age} -> RET
}
#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:theme.surface]{#N_col}
#N_col:FLEX[dir:col, justify:start, align:start, gap:12]{#N_lbl, #N_btn, #N_toggle}
#N_lbl:TXT[size:16, weight:600, color:theme.text]{"{#S_count}"}
#N_btn:BTN[w:140, h:44, r:8, bg:theme.primary]{#N_btn_lbl} @tap->RUN(#ACT_inc, 3, #E_Status.Done)
#N_btn_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Add"}
#N_toggle:SW[w:52, h:30, off:#CBD5E1, on:theme.primary, bind:#S_dark]

#TEST_ui_theme_and_actions:UI {
  assert #C_surface == "#FFFFFF"
  change #N_toggle = true
  assert #C_surface == "#1E293B"
  tap #N_btn
  assert #S_count == 3
  assert #S_status == #E_Status.Done
}

#TEST_api_constraints:API {
  call POST "/v1/users" { name: "Ana" } => status 200
  call POST "/v1/users" { name: "A" } => status 400
}
"##;
        let prog = parse_program(src).expect("should parse #THEME and #TEST");
        let reg = Arc::new(ExtRegistry::new());
        let check_rep = check_program(&prog, &reg);
        assert!(check_rep.ok, "checker failed: {check_rep:?}");

        // Verify formatting roundtrip
        let formatted = aion_ast::format_program(&prog);
        let reparsed = parse_program(&formatted).expect("formatted program should reparse");
        assert!(check_program(&reparsed, &reg).ok);

        let (report, ok) = run_program_tests(&prog, reg, RuntimeConfig::default());
        assert!(ok, "native #TEST suite failed: {report}");
        assert_eq!(report["total"], json!(2));
        assert_eq!(report["passed"], json!(2));
        assert_eq!(report["failed"], json!(0));
    }

    #[test]
    fn ui_modern_styling_props_and_disabled_btn_enforcement() {
        let src = r##"
#S_locked:bool = true
#S_clicks:i32 = 0
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#0F172A]{#N_card}
#N_card:FLEX[dir:col, justify:center, align:center, gap:12, pad:20, bg:#1E293B, bg_end:#312E81, grad_dir:diag, r:16, border:#475569, border_w:2, shadow:lg, opacity:0.96, blur:8]{#N_title, #N_btn}
#N_title:TXT[size:18, weight:700, color:#F8FAFC, align:center, letter_spacing:0.5, line_height:1.4, italic:true, opacity:0.95]{"Clicks: {#S_clicks}"}
#N_btn:BTN[w:180, h:46, r:12, bg:#2563EB, bg_end:#7C3AED, grad_dir:row, hover_bg:#1D4ED8, active_bg:#1E40AF, border:#60A5FA, border_w:2, shadow:md, disabled:#S_locked, pad_x:16]{#N_lbl} @tap->#S_clicks = #S_clicks + 1
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Guardar"}

#TEST_disabled_blocks_tap:UI {
  tap #N_btn
  assert #S_clicks == 0
  set #S_locked = false
  tap #N_btn
  assert #S_clicks == 1
}
"##;
        let prog = parse_program(src).expect("should parse modern UI styling props");
        let reg = Arc::new(ExtRegistry::new());
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "checker failed: {rep:?}");

        let (test_rep, ok) = run_program_tests(&prog, reg.clone(), RuntimeConfig::default());
        assert!(ok, "disabled button test failed: {test_rep}");

        // Reject invalid grad_dir & out-of-range opacity
        let bad = r##"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#FFFFFF]{#N_btn}
#N_btn:BTN[w:140, h:44, r:8, bg:#2563EB, grad_dir:spiral, opacity:2.5]{#N_lbl}
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Bad"}
"##;
        let bad_rep = check_program(&parse_program(bad).expect("parse"), &reg);
        assert!(!bad_rep.ok);
        assert!(bad_rep.diagnostics.iter().any(|d| d.code == "E_TYPE_MISMATCH"));
        assert!(bad_rep.diagnostics.iter().any(|d| d.code == "E_INVALID_PROP"));
    }

    #[test]
    fn math_stdlib_and_std_math_primitives_work_in_ui_and_api() {
        let src = r##"
#USE "aion/math"

#SRV_m:HTTP[port:8080]
#S_nums:list<f64> = [10.0, 20.0, 30.0]
#S_res:f64 = 0.0
#C_avg:f64 = AVG(#S_nums)
#C_hyp:f64 = HYPOT(3.0, 4.0)
#C_lerp:f64 = LERP(10.0, 20.0, 0.25)

#API_geom:#SRV_m.POST["/v1/geom"] IN{x:f64, y:f64} OUT{dist:f64, remapped:f64, cross_z:f64} {
  let a = #FN_vec2(0.0, 0.0)
  let b = #FN_vec2(in.x, in.y)
  let d = #FN_vec2_dist(a, b)
  let r = #FN_remap(5.0, 0.0, 10.0, 100.0, 200.0)
  let c = #FN_vec3_cross(#FN_vec3(1.0, 0.0, 0.0), #FN_vec3(0.0, 1.0, 0.0))
  {dist: d, remapped: r, cross_z: c.z} -> RET
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#FFFFFF]{#N_btn}
#N_btn:BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->#S_res = ROUND(SQRT(POW(3.0, 2.0) + POW(4.0, 2.0)) + SIN(RAD(90.0)) + COS(0.0) + LOG10(100.0) + SIGN(-5.0), 2)
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Calc {#C_avg}"}

#TEST_math_ui:UI {
  assert #C_avg == 20.0
  assert #C_hyp == 5.0
  assert #C_lerp == 12.5
  tap #N_btn
  assert #S_res == 8.0
}

#TEST_math_api:API {
  call POST "/v1/geom" { x: 3.0, y: 4.0 } => status 200
}
"##;
        let prog = aion_parser::parse_program_with_stdlib(src).expect("should parse aion/math");
        let reg = Arc::new(ExtRegistry::new());
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "checker failed: {rep:?}");

        let (test_rep, ok) = run_program_tests(&prog, reg, RuntimeConfig::default());
        assert!(ok, "math test failed: {test_rep}");
        assert_eq!(test_rep["passed"], json!(2));
        assert_eq!(test_rep["failed"], json!(0));
    }

    #[test]
    fn go_style_stdlib_time_collections_strings_encoding_and_validate() {
        let src = r##"
#USE "aion/validate"

#SRV_std:HTTP[port:8080]
#S_folio:str = PAD_LEFT("45", 5, "0")
#S_url:str = URL_DECODE(URL_ENCODE("cotizacion #1 & mas"))
#S_b64_bytes:bytes = BASE64_DECODE(BASE64_ENCODE("AION-v0.2"))
#S_b64:str = BASE64_ENCODE(#S_b64_bytes)
#S_sub:str = SUBSTR("COT-00045", 4, 5)
#S_sw:bool = STARTS_WITH("COT-00045", "COT-")
#S_ew:bool = ENDS_WITH("COT-00045", "45")
#S_diff:f64 = DATE_DIFF(DATE_ADD(DATE_PARSE("2026-01-10"), 15, "days"), DATE_PARSE("2026-01-10"), "days")
#S_nums:list<i32> = [1, 2, 2, 3, 4]
#C_uniq_len:i32 = LEN(UNIQUE(#S_nums))
#C_slice_len:i32 = LEN(SLICE(REVERSE(#S_nums), 0, 2))
#S_rand:i32 = RAND_INT(10, 20)

#API_check_std:#SRV_std.POST["/v1/check"] IN{email:str, csv:str} OUT{ok_email:bool, rows:i32, yr:i32, b64:str} {
  let ok = #FN_is_email(in.email)
  let parsed = CSV_PARSE(in.csv)
  let parts = DATE_PARTS(DATE_PARSE("2026-12-16"))
  let enc = BASE64_ENCODE("hola")
  {ok_email: ok, rows: LEN(parsed), yr: MAP_GET(parts, "year", 0), b64: enc} -> RET
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#FFFFFF]{#N_txt}
#N_txt:TXT[size:14, weight:600, color:#0F172A]{"{#S_folio}"}

#TEST_std_ui:UI {
  assert #S_folio == "00045"
  assert #S_url == "cotizacion #1 & mas"
  assert #S_b64 == "QUlPTi12MC4y"
  assert LEN(#S_b64_bytes) == 9
  assert #S_sub == "00045"
  assert #S_sw == true
  assert #S_ew == true
  assert #S_diff == 15.0
  assert #C_uniq_len == 4
  assert #C_slice_len == 2
}

#TEST_std_api:API {
  call POST "/v1/check" { email: "ana@empresa.com", csv: "id,name\n1,Uno\n2,Dos" } => status 200
}
"##;
        let prog = aion_parser::parse_program_with_stdlib(src).expect("should parse stdlib + aion/validate");
        let reg = Arc::new(ExtRegistry::new());
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "checker failed: {rep:?}");

        let (test_rep, ok) = run_program_tests(&prog, reg, RuntimeConfig::default());
        assert!(ok, "go-style stdlib test failed: {test_rep}");
        assert_eq!(test_rep["passed"], json!(2));
        assert_eq!(test_rep["failed"], json!(0));
    }

    #[test]
    fn autofix_repairs_enum_theme_and_txt_overflow_in_one_call() {
        let broken = r##"
#E_Status:ENUM{Open, Done}
#THEME{surface: #FFFFFF, primary: #2563EB}
#S_st:#E_Status = #E_Status.Open
#N_root:ROOT[pad:16, w:100%, h:100%, bg:theme.surfac]{#N_col}
#N_col:FLEX[dir:col, justify:start, align:start, gap:10, w:100%]{#N_long, #N_btn}
#N_long:TXT[size:14, weight:400, color:#0F172A]{"Este es un texto deliberadamente largo que se desborda en pantalla movil si no tiene w:100% configurado"}
#N_btn:BTN[w:140, h:44, r:8, bg:theme.primry]{#N_lbl} @tap->#S_st = #E_Status.Don
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"OK"}
"##;
        let reg = ExtRegistry::new();
        let res = crate::mcp::auto_fix_source(broken, None, &reg);
        assert!(
            res.applied_fixes >= 3,
            "expected >= 3 deterministic fixes, got {}: {:?}",
            res.applied_fixes,
            res.report
        );
        assert!(
            res.report.ok && res.report.error_count == 0,
            "expected autofix to converge to 0 errors, got: {:?}",
            res.report
        );
    }

    #[test]
    fn strict_null_explicit_any_warning_and_go_style_structural_models() {
        let reg = ExtRegistry::new();

        // 1. Go-style structural subtyping + direct object literal + valid opt<T> = null
        let good = r##"
#M_Named:Named{id:str, name:str}
#M_Product:Product{id:str, name:str, price:f64}
#S_bio:opt<str> = null
#FN_label(x:#M_Named) -> str {
  x.name -> RET
}
#SRV_t:HTTP[port:8080]
#API_test:#SRV_t.POST["/v1/t"] IN{prod:#M_Product} OUT{a:str, b:str} {
  let a = #FN_label(in.prod)
  let b = #FN_label({id: "1", name: "Tornillo"})
  {a: a, b: b} -> RET
}
"##;
        let good_prog = parse_program(good).expect("parse good");
        let good_rep = check_program(&good_prog, &reg);
        assert!(good_rep.ok, "expected structural subtyping to pass: {good_rep:?}");
        assert_eq!(good_rep.warning_count, 0);

        // 2. Strict null rejected on non-optional str + W_EXPLICIT_ANY emitted on :any
        let bad = r##"
#S_bad_null:str = null
#S_lazy:any = 123
#M_OnlyId:OnlyId{id:str}
#M_Named:Named{id:str, name:str}
#FN_label(x:#M_Named) -> str { x.name -> RET }
#SRV_t:HTTP[port:8080]
#API_bad:#SRV_t.POST["/v1/bad"] IN{x:#M_OnlyId} OUT{s:str} {
  let s = #FN_label(in.x)
  {s: s} -> RET
}
"##;
        let bad_prog = parse_program(bad).expect("parse bad");
        let bad_rep = check_program(&bad_prog, &reg);
        assert!(!bad_rep.ok);
        assert!(
            bad_rep.diagnostics.iter().any(|d| d.code == "W_EXPLICIT_ANY"),
            "expected W_EXPLICIT_ANY: {bad_rep:?}"
        );
        assert!(
            bad_rep
                .diagnostics
                .iter()
                .filter(|d| d.code == "E_TYPE_MISMATCH")
                .count()
                >= 2,
            "expected E_TYPE_MISMATCH for non-opt null and missing structural field: {bad_rep:?}"
        );
    }

    #[test]
    fn declarative_provide_ext_clock_fs_and_env_work_in_ui_and_api_tests() {
        let src = r##"
#CFG:ENV{API_KEY}
#EXT:pay = "acme/pay@1.0"
#EXT:fs = "aion/fs@1.0"

#S_ts:f64 = NOW()
#S_doc:str = ""
#S_tx:str = ""
#S_err:str = ""

#SRV_p:HTTP[port:8080]
#API_charge:#SRV_p.POST["/v1/charge"] IN{amount:f64} OUT{tx:str, key:str, ts:f64} {
  let r = pay.charge(in.amount) ? ERR(402, "declined")
  {tx: r.id, key: CFG.API_KEY, ts: NOW()} -> RET
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#FFFFFF]{#N_col} @init->#S_doc=fs.read_text("notes/welcome.txt") @err->#S_err="init_err"
#N_col:FLEX[dir:col, gap:8]{#N_btn}
#N_btn:BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->{ let res = pay.charge(50.0); #S_tx = res.id } @err->#S_err="pay_err"
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Pay"}

#TEST_ui_provide:UI {
  provide clock "2026-06-15T12:00:00Z"
  provide fs "notes/welcome.txt" => "hola-aion"
  provide ext_once "pay.charge" => { ok: true, id: "tx_first" }
  provide ext "pay.charge" => { ok: true, id: "tx_sticky" }
  assert FMT_DATE(#S_ts, "YYYY-MM-DD") == "2026-06-15"
  assert #S_doc == "hola-aion"
  tap #N_btn
  assert #S_tx == "tx_first"
  tap #N_btn
  assert #S_tx == "tx_sticky"
}

#TEST_api_provide:API {
  provide clock "2026-06-15T12:00:00Z"
  provide env "API_KEY" => "sec_123"
  provide ext_once "pay.charge" => { "$err": "card_declined" }
  provide ext "pay.charge" => { ok: true, id: "tx_ok" }
  call POST "/v1/charge" { amount: 99.0 } => status 402
  call POST "/v1/charge" { amount: 99.0 } => status 200
}
"##;
        let prog = parse_program(src).expect("should parse declarative provide blocks");
        let mut reg = crate::build_registry(None).expect("build base registry");
        reg.register_manifest_json(
            r#"{
                "abi": 1,
                "id": "acme/pay",
                "ver": "1.0.0",
                "caps": ["net"],
                "types": {},
                "errs": ["card_declined"],
                "fns": {
                    "charge": {
                        "args": [{ "n": "amount", "t": "f64" }],
                        "ret": "map<str, any>",
                        "async": true,
                        "scope": ["client", "server"]
                    }
                }
            }"#,
        )
        .expect("register acme/pay manifest");
        let reg = Arc::new(reg);

        let check_rep = check_program(&prog, &reg);
        assert!(check_rep.ok, "checker failed: {check_rep:?}");

        // Formatting roundtrip preserves `provide ext`, `provide ext_once`, `provide clock/fs/env`
        let formatted = aion_ast::format_program(&prog);
        let reparsed = parse_program(&formatted).expect("reparse formatted program");
        assert!(check_program(&reparsed, &reg).ok);

        let (report, ok) = run_program_tests(&prog, reg, RuntimeConfig::default());
        assert!(ok, "declarative provide tests failed: {report}");
        assert_eq!(report["passed"], json!(2));
        assert_eq!(report["failed"], json!(0));
    }

    #[test]
    fn checker_validates_provide_targets_and_constraints() {
        let mut reg = crate::build_registry(None).expect("build base registry");
        reg.register_manifest_json(
            r#"{
                "abi": 1,
                "id": "acme/pay",
                "ver": "1.0.0",
                "caps": ["net"],
                "types": {},
                "errs": [],
                "fns": {
                    "charge": { "args": [{ "n": "amount", "t": "f64" }], "ret": "bool", "async": true, "scope": ["client", "server"] }
                }
            }"#,
        )
        .expect("register acme/pay manifest");

        let bad = r##"
#EXT:pay = "acme/pay@1.0"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#FFFFFF]{#N_lbl}
#N_lbl:TXT[size:14, weight:600, color:#0F172A]{"Hi"}

#TEST_bad_provide:UI {
  provide ext "badtarget" => true
  provide ext "ghost.ping" => true
  provide ext "pay.charg" => true
  provide clock "not-a-date"
  provide fs "../secret.txt" => "oops"
  provide env "" => "x"
}
"##;
        let prog = parse_program(bad).expect("parse bad provide");
        let rep = check_program(&prog, &reg);
        assert!(!rep.ok);
        let codes: Vec<&str> = rep.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_INVALID_EXT_TARGET"), "codes: {codes:?}");
        assert!(codes.contains(&"E_UNKNOWN_EXT_ALIAS"), "codes: {codes:?}");
        assert!(codes.contains(&"E_UNKNOWN_EXT_FN"), "codes: {codes:?}");
        assert!(
            rep.diagnostics
                .iter()
                .filter(|d| d.code == "E_INVALID_PROP")
                .count()
                >= 3,
            "expected >=3 E_INVALID_PROP diagnostics: {:?}",
            rep.diagnostics
        );
    }

    #[test]
    fn property_based_test_passes_invariants_and_roundtrips_formatting() {
        let src = r##"
#E_Mode:ENUM{Normal, Boost}
#S_val:i32 = 50
#S_mode:#E_Mode = #E_Mode.Normal
#C_clamped:f64 = CLAMP(#S_val, 0, 100)

#ACT_apply(delta:i32, m:#E_Mode, boost:bool) {
  let step = boost ? delta * 2 : delta;
  #S_val = TO_INT(CLAMP(#S_val + step, 0, 100));
  #S_mode = m
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#FFFFFF]{#N_lbl}
#N_lbl:TXT[size:14, weight:600, color:#0F172A]{"{#S_val}"}

#TEST_clamp_invariant:PROP[cases:40, seed:7] {
  forall delta:i32[min:-80, max:80], m:#E_Mode, boost:bool
  run #ACT_apply(delta, m, boost)
  assert #S_val >= 0 && #S_val <= 100
  assert #C_clamped == #S_val
  assert #S_mode == m
}
"##;
        let prog = parse_program(src).expect("should parse #TEST:PROP");
        let reg = Arc::new(ExtRegistry::new());
        let check_rep = check_program(&prog, &reg);
        assert!(check_rep.ok, "checker failed: {check_rep:?}");

        // Formatting roundtrip preserves `PROP[cases:40, seed:7]` and `forall`
        let formatted = aion_ast::format_program(&prog);
        let reparsed = parse_program(&formatted).expect("formatted PROP should reparse");
        assert!(check_program(&reparsed, &reg).ok);

        let (report, ok) = run_program_tests(&prog, reg, RuntimeConfig::default());
        assert!(ok, "property test failed: {report}");
        assert_eq!(report["passed"], json!(1));
        assert_eq!(report["results"][0]["kind"], json!("PROP"));
        assert_eq!(report["results"][0]["cases"], json!(40));
        assert_eq!(report["results"][0]["seed"], json!(7));
    }

    #[test]
    fn property_based_test_finds_and_shrinks_counterexample_deterministically() {
        let src = r##"
#S_val:i32 = 0
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#FFFFFF]{#N_lbl}
#N_lbl:TXT[size:14, weight:600, color:#0F172A]{"{#S_val}"}

#TEST_shrink_boundary:PROP[cases:50, seed:1337] {
  forall x:i32[min:0, max:100]
  set #S_val = x
  assert #S_val < 10
}
"##;
        let prog = parse_program(src).expect("parse shrink test");
        let reg = Arc::new(ExtRegistry::new());
        assert!(check_program(&prog, &reg).ok);

        let (report, ok) = run_program_tests(&prog, reg, RuntimeConfig::default());
        assert!(!ok, "expected property test to fail: {report}");
        let res = &report["results"][0];
        assert_eq!(res["passed"], json!(false));
        assert_eq!(res["counterexample"]["x"], json!(10), "expected minimal counterexample x=10, got: {res}");
        assert!(
            res["shrink_steps"].as_u64().unwrap_or(0) >= 1,
            "expected shrink_steps >= 1: {res}"
        );
    }
}
