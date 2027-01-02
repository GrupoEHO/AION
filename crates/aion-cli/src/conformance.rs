use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aion_checker::check_program;
use aion_parser::parse_program_with_stdlib;
use serde_json::{json, Value};

use crate::build_registry;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RuntimeTarget {
    Sim,
    Web,
    Android,
    Ios,
}

impl RuntimeTarget {
    pub fn as_str(&self) -> &'static str {
        match self {
            RuntimeTarget::Sim => "sim",
            RuntimeTarget::Web => "web",
            RuntimeTarget::Android => "android",
            RuntimeTarget::Ios => "ios",
        }
    }
}

pub struct ConformanceScenario {
    pub name: &'static str,
    pub description: &'static str,
    pub source: &'static str,
    pub steps: Value,
    pub assert: Value,
    pub assert_visible: &'static [(&'static str, bool)],
    pub assert_colors: &'static [(&'static str, &'static str)],
    pub targets: &'static [RuntimeTarget],
}

const ALL_FOUR: &[RuntimeTarget] = &[
    RuntimeTarget::Sim,
    RuntimeTarget::Web,
    RuntimeTarget::Android,
    RuntimeTarget::Ios,
];

const SIM_AND_IOS: &[RuntimeTarget] = &[RuntimeTarget::Sim, RuntimeTarget::Ios];

pub fn builtin_scenarios() -> Vec<ConformanceScenario> {
    vec![
        ConformanceScenario {
            name: "01_arithmetic_and_math",
            description: "Arithmetic ops, div-by-zero, ROUND/ABS/FLOOR/CEIL/MIN/MAX/CLAMP, TO_INT/TO_FLOAT/TO_STR",
            source: r##"
#S_a:f64 = 10.0
#S_b:f64 = 4.0
#S_zero:f64 = 0.0
#S_neg:f64 = -15.5
#S_raw:str = "42.7"

#C_add:f64 = #S_a + #S_b
#C_sub:f64 = #S_a - #S_b
#C_mul:f64 = #S_a * #S_b
#C_div:f64 = #S_a / #S_b
#C_div0:f64 = #S_a / #S_zero
#C_round:f64 = ROUND(3.14159, 2)
#C_abs:f64 = ABS(#S_neg)
#C_floor:f64 = FLOOR(42.7)
#C_ceil:f64 = CEIL(42.1)
#C_min:f64 = MIN(#S_a, #S_b)
#C_max:f64 = MAX(#S_a, #S_b)
#C_clamp_lo:f64 = CLAMP(-5.0, 0.0, 100.0)
#C_clamp_hi:f64 = CLAMP(150.0, 0.0, 100.0)
#C_int:i32 = TO_INT(#S_raw)
#C_flt:f64 = TO_FLOAT(#S_raw)
#C_str:str = TO_STR(#C_int)

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->{ #S_a = 20.0; #S_b = 8.0 }
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Update"}
"##,
            steps: json!([
                { "tap": "#N_btn" }
            ]),
            assert: json!({
                "#C_add": 28.0,
                "#C_sub": 12.0,
                "#C_mul": 160.0,
                "#C_div": 2.5,
                "#C_div0": 0.0,
                "#C_round": 3.14,
                "#C_abs": 15.5,
                "#C_floor": 42.0,
                "#C_ceil": 43.0,
                "#C_min": 8.0,
                "#C_max": 20.0,
                "#C_clamp_lo": 0.0,
                "#C_clamp_hi": 100.0,
                "#C_int": 42,
                "#C_flt": 42.7,
                "#C_str": "42"
            }),
            assert_visible: &[],
            assert_colors: &[],
            targets: ALL_FOUR,
        },
        ConformanceScenario {
            name: "02_booleans_not_and_ternary",
            description: "Strict bools, unary !, &&/||, comparisons, nested ternary expressions",
            source: r##"
#S_locked:bool = false
#S_score:i32 = 85
#S_vip:bool = false

#C_can_enter:bool = !#S_locked && (#S_score >= 80 || #S_vip)
#C_grade:str = #S_score >= 90 ? "A" : (#S_score >= 80 ? "B" : "C")
#C_status:str = #C_can_enter ? "OK" : "DENIED"
#C_eq_check:bool = #C_grade == "B" && #C_status != "DENIED"

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:v, justify:s, align:st, gap:8]{#N_b1, #N_b2}
#N_b1:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_t1} @tap->{ #S_score = 95; #S_locked = true }
#N_t1:TXT[size:14, weight:600, color:#FFFFFF]{"Lock"}
#N_b2:BTN[w:160, h:44, r:8, bg:#16A34A]{#N_t2} @tap->{ #S_locked = false; #S_vip = true }
#N_t2:TXT[size:14, weight:600, color:#FFFFFF]{"Unlock"}
"##,
            steps: json!([
                { "tap": "#N_b1" },
                { "tap": "#N_b2" }
            ]),
            assert: json!({
                "#S_locked": false,
                "#S_score": 95,
                "#S_vip": true,
                "#C_can_enter": true,
                "#C_grade": "A",
                "#C_status": "OK",
                "#C_eq_check": false
            }),
            assert_visible: &[],
            assert_colors: &[],
            targets: ALL_FOUR,
        },
        ConformanceScenario {
            name: "03_chained_computed_signals",
            description: "Multi-hop computed signal dependency chain (#S -> #C_a -> #C_b -> #C_c)",
            source: r##"
#S_base:i32 = 5
#C_c:str = "total=" + TO_STR(#C_b)
#C_b:i32 = #C_a + 10
#C_a:i32 = #S_base * 3

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->#S_base = #S_base + 5
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"{#C_c}"}
"##,
            steps: json!([
                { "tap": "#N_btn" },
                { "tap": "#N_btn" }
            ]),
            assert: json!({
                "#S_base": 15,
                "#C_a": 45,
                "#C_b": 55,
                "#C_c": "total=55"
            }),
            assert_visible: &[],
            assert_colors: &[],
            targets: ALL_FOUR,
        },
        ConformanceScenario {
            name: "04_actions_blocks_guards_ticks_effects",
            description: "#ACT RUN, atomic blocks, guarded @tap, @tick, BEEP, NOTIFY, interpolated TOAST",
            source: r##"
#S_sec:i32 = 3
#S_running:bool = true
#S_done:bool = false
#S_user:str = "Ada"
#C_rem:i32 = TO_INT(MAX(#S_sec, 0))

#ACT_finish {
  #S_running = false;
  #S_done = true;
  BEEP();
  NOTIFY("Listo {#S_user}", "Tiempo: {#C_rem}");
  TOAST("Fin para {#S_user} ({#C_rem})")
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn} @tick if #S_running && #S_sec > 1 -> #S_sec = #S_sec - 1 @tick if #S_running && #S_sec == 1 -> { #S_sec = 0; RUN(#ACT_finish) }
#N_btn:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_lbl} @tap if #S_done -> { #S_sec = 5; #S_done = false; TOAST("Reset {#S_user}") }
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Reset"}
"##,
            steps: json!([
                { "tick": 3 },
                { "tap": "#N_btn" }
            ]),
            assert: json!({
                "#S_sec": 5,
                "#S_running": false,
                "#S_done": false,
                "#C_rem": 5,
                "beeps": 1,
                "notifications_count": 1,
                "toasts": ["Fin para Ada (0)", "Reset Ada"]
            }),
            assert_visible: &[],
            assert_colors: &[],
            targets: ALL_FOUR,
        },
        ConformanceScenario {
            name: "05_lists_and_aggregations",
            description: "PUSH, SETAT, REMOVE (index & value), SUM, SUM_WHERE, COUNT, COUNT_WHERE, FILTER, FILTER_CONTAINS, SORT_BY",
            source: r##"
#M_Item:Item{title:str, cat:str, price:f64}
#S_items:list<#M_Item> = []
#S_tags:list<str> = ["alpha", "beta", "gamma"]
#S_query:str = "  cafe  "

#C_total:f64 = SUM(#S_items, "price")
#C_food_sum:f64 = SUM_WHERE(#S_items, "price", "cat", "Food")
#C_food_n:i32 = COUNT_WHERE(#S_items, "cat", "Food")
#C_filtered:list<#M_Item> = FILTER(#S_items, "cat", "Food")
#C_searched:list<#M_Item> = FILTER_CONTAINS(#S_items, "title", #S_query)
#C_sorted:list<#M_Item> = SORT_BY(#C_filtered, "price", "desc")
#C_searched_n:i32 = COUNT(#C_searched)
#C_tags_n:i32 = COUNT(#S_tags)

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:v, justify:s, align:st, gap:8]{#N_load, #N_mutate}
#N_load:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_t1} @tap->{ PUSH(#S_items, {title:"Cafe Latte", cat:"Food", price:4.5}); PUSH(#S_items, {title:"Libro", cat:"Books", price:20.0}); PUSH(#S_items, {title:"Te Verde", cat:"Food", price:9.0}) }
#N_t1:TXT[size:14, weight:600, color:#FFFFFF]{"Load"}
#N_mutate:BTN[w:160, h:44, r:8, bg:#16A34A]{#N_t2} @tap->{ SETAT(#S_tags, 1, "BETA"); REMOVE(#S_tags, "alpha"); REMOVE(#S_items, 1) }
#N_t2:TXT[size:14, weight:600, color:#FFFFFF]{"Mutate"}
"##,
            steps: json!([
                { "tap": "#N_load" },
                { "tap": "#N_mutate" }
            ]),
            assert: json!({
                "#C_total": 13.5,
                "#C_food_sum": 13.5,
                "#C_food_n": 2,
                "#C_searched_n": 1,
                "#C_tags_n": 2,
                "#S_tags": ["BETA", "gamma"],
                "#C_sorted": [
                    { "cat": "Food", "price": 9.0, "title": "Te Verde" },
                    { "cat": "Food", "price": 4.5, "title": "Cafe Latte" }
                ]
            }),
            assert_visible: &[],
            assert_colors: &[],
            targets: ALL_FOUR,
        },
        ConformanceScenario {
            name: "06_strings_dates_money_maps",
            description: "TRIM/LOWER/UPPER/LEN/CONTAINS, FMT_TIME, FMT_MONEY, FMT_DATE (ISO & epoch), MAP_GET, dotted interpolation",
            source: r##"
#S_user:map<str, any> = {name:"Elena", role:"admin"}
#S_raw:str = "  Hola Mundo  "
#S_curr:str = "EUR"

#C_clean:str = LOWER(TRIM(#S_raw))
#C_upper:str = UPPER(TRIM(#S_raw))
#C_len:i32 = LEN(#C_clean)
#C_has:bool = CONTAINS(#C_clean, "mundo")
#C_time_m:str = FMT_TIME(125)
#C_time_h:str = FMT_TIME(3661)
#C_money:str = FMT_MONEY(1234.5, "$")
#C_date_iso:str = FMT_DATE("2026-12-05T14:30:45Z", "DD/MM/YYYY HH:mm:ss")
#C_date_ms:str = FMT_DATE("1700000000000", "YYYY-MM-DD HH:mm")
#C_sym:str = MAP_GET({MXN:"$", EUR:"EUR ", USD:"US$"}, #S_curr, "$")

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->TOAST("User {#S_user.name} ({#S_user.role}) {#C_sym}{#C_money}")
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Show"}
"##,
            steps: json!([
                { "tap": "#N_btn" }
            ]),
            assert: json!({
                "#C_clean": "hola mundo",
                "#C_upper": "HOLA MUNDO",
                "#C_len": 10,
                "#C_has": true,
                "#C_time_m": "02:05",
                "#C_time_h": "01:01:01",
                "#C_money": "$1,234.50",
                "#C_date_iso": "05/12/2026 14:30:45",
                "#C_date_ms": "2023-11-14 22:13",
                "#C_sym": "EUR ",
                "toasts": ["User Elena (admin) EUR $1,234.50"]
            }),
            assert_visible: &[],
            assert_colors: &[],
            targets: ALL_FOUR,
        },
        ConformanceScenario {
            name: "07_router_nav_and_init_lifecycle",
            description: "ROUTER initial screen, @tap->NAV(#N_detail), and @init hook on target screen",
            source: r##"
#S_visits:i32 = 0
#S_screen_name:str = "home"

#N_root:ROOT[pad:0, w:100%, h:100%, bg:#F8FAFC]{#N_router}
#N_router:ROUTER[initial:#N_home]{#N_home, #N_detail}
#N_home:FLEX[dir:v, justify:s, align:st, gap:12, pad:16]{#N_go}
#N_go:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_go_t} @tap->NAV(#N_detail)
#N_go_t:TXT[size:14, weight:600, color:#FFFFFF]{"Detalle"}
#N_detail:FLEX[dir:v, justify:s, align:st, gap:12, pad:16]{#N_back} @init->{ #S_visits = #S_visits + 1; #S_screen_name = "detail" }
#N_back:BTN[w:160, h:44, r:8, bg:#64748B]{#N_back_t} @tap->{ #S_screen_name = "home"; NAV(#N_home) }
#N_back_t:TXT[size:14, weight:600, color:#FFFFFF]{"Volver"}
"##,
            steps: json!([
                { "tap": "#N_go" },
                { "tap": "#N_back" },
                { "tap": "#N_go" }
            ]),
            assert: json!({
                "active_route": "#N_detail",
                "#S_visits": 2,
                "#S_screen_name": "detail"
            }),
            assert_visible: &[("#N_detail", true), ("#N_home", false)],
            assert_colors: &[],
            targets: ALL_FOUR,
        },
        ConformanceScenario {
            name: "08_form_widgets_change_coercion",
            description: "INP (i32/f64/str), SEL @change with guard, SW bool binding & coercion",
            source: r##"
#S_qty:i32 = 1
#S_price:f64 = 10.0
#S_plan:str = "free"
#S_active:bool = false
#S_changes:i32 = 0

#C_subtotal:f64 = #S_qty * #S_price
#C_final:f64 = #S_active ? #C_subtotal : 0.0

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:v, justify:s, align:st, gap:8]{#N_qty, #N_price, #N_plan, #N_sw}
#N_qty:INP[w:200, h:40, r:8, bg:#FFFFFF, bind:#S_qty]{"Qty"} @change->#S_changes = #S_changes + 1
#N_price:INP[w:200, h:40, r:8, bg:#FFFFFF, bind:#S_price]{"Price"} @change->#S_changes = #S_changes + 1
#N_plan:SEL[w:200, h:40, r:8, bg:#FFFFFF, bind:#S_plan]{"free|Free,pro|Pro"} @change if #S_plan == "pro" -> #S_changes = #S_changes + 10
#N_sw:SW[w:52, h:30, off:#CBD5E1, on:#2563EB, bind:#S_active] @change->#S_changes = #S_changes + 1
"##,
            steps: json!([
                { "change": "#N_qty", "value": "3" },
                { "change": "#N_price", "value": "12.5" },
                { "change": "#N_plan", "value": "pro" },
                { "change": "#N_sw", "value": true }
            ]),
            assert: json!({
                "#S_qty": 3,
                "#S_price": 12.5,
                "#S_plan": "pro",
                "#S_active": true,
                "#S_changes": 13,
                "#C_subtotal": 37.5,
                "#C_final": 37.5
            }),
            assert_visible: &[],
            assert_colors: &[],
            targets: ALL_FOUR,
        },
        ConformanceScenario {
            name: "09_aion_ui_components_visibility_and_colors",
            description: "#USE aion/ui components, visible:#C_bool, MODAL open:#S_bool, reactive resolveColor",
            source: r##"
#USE "aion/ui"
#M_Gasto:Gasto{id:str, cat:str, monto:f64}

#S_presupuesto:f64 = 1000.0
#S_bloqueado:bool = false
#S_modal_open:bool = false
#S_gastos:list<#M_Gasto> = [{id:"g1", cat:"comida", monto:250.0}]

#C_gastado:f64 = SUM(#S_gastos, "monto")
#C_disponible:f64 = #S_presupuesto - #C_gastado
#C_alerta:bool = !#S_bloqueado && #C_disponible < 300.0
#C_status_color:str = #C_alerta ? "#DC2626" : "#16A34A"

#ACT_reset {
  #S_gastos = [];
  #S_modal_open = false
}

#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:#F8FAFC]{#N_shell}
#N_shell:FLEX[dir:col, justify:start, align:stretch, gap:12]{#N_bar, #N_warn_box, #N_card, #N_dlg}
#N_bar:UiAppBar[title:"Finanzas"]{#N_badge}
#N_badge:UiBadge[label:"Estado", bg:#C_status_color, color:#FFFFFF]
#N_warn_box:FLEX[dir:row, justify:center, align:center, gap:8, pad:10, bg:#FEE2E2, border:#C_status_color, r:10, h:44, visible:#C_alerta]{#N_warn_txt}
#N_warn_txt:TXT[size:13, weight:600, color:#C_status_color]{"Saldo bajo"}
#N_card:UiCard[title:"Acciones", h:200]{#N_btn_add, #N_btn_reset}
#N_btn_add:UiBtn[label:"Gastar 600", bg:#C_status_color] @tap if !#S_bloqueado -> { PUSH(#S_gastos, {id:"g2", cat:"comida", monto:600.0}); #S_modal_open = true }
#N_btn_reset:UiBtnOutlined[label:"Reiniciar"] @tap -> RUN(#ACT_reset)
#N_dlg:UiDialog[open:#S_modal_open, title:"Confirmado"]{#N_dlg_ok}
#N_dlg_ok:UiBtn[label:"Cerrar"] @tap -> #S_modal_open = false
"##,
            steps: json!([
                { "tap": "#N_btn_add" }
            ]),
            assert: json!({
                "#C_gastado": 850.0,
                "#C_disponible": 150.0,
                "#C_alerta": true,
                "#C_status_color": "#DC2626",
                "#S_modal_open": true
            }),
            assert_visible: &[("#N_warn_box", true), ("#N_dlg", true)],
            assert_colors: &[("#C_status_color", "#DC2626")],
            targets: ALL_FOUR,
        },
        ConformanceScenario {
            name: "10_client_sqlite_crud_and_transactions",
            description: "aion/sqlite local CRUD + transactions across aion_sim (rusqlite) and iOS (native C SQLite3)",
            source: r##"
#EXT:db = "aion/sqlite@1.0"
#M_Mov:Mov{id:i32, cat:str, monto:f64}
#S_movs:list<#M_Mov> = []
#S_cat:str = "Comida"
#S_monto:f64 = 45.5
#C_total:f64 = SUM(#S_movs, "monto")
#C_count:i32 = COUNT(#S_movs)

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col} @init->{ db.open(":memory:"); db.exec("CREATE TABLE IF NOT EXISTS movs (id INTEGER PRIMARY KEY AUTOINCREMENT, cat TEXT, monto REAL)", []); #S_movs = db.query("SELECT id, cat, monto FROM movs ORDER BY id ASC", []) }
#N_col:FLEX[dir:v, justify:s, align:st, gap:8]{#N_add, #N_del}
#N_add:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_t1} @tap->{ db.tx_begin(); db.exec("INSERT INTO movs (cat, monto) VALUES (?, ?)", [#S_cat, #S_monto]); db.tx_commit(); #S_movs = db.query("SELECT id, cat, monto FROM movs ORDER BY id ASC", []) }
#N_t1:TXT[size:14, weight:600, color:#FFFFFF]{"Guardar"}
#N_del:BTN[w:160, h:44, r:8, bg:#DC2626]{#N_t2} @tap->{ db.exec("DELETE FROM movs WHERE cat = ?", ["Ocio"]); #S_movs = db.query("SELECT id, cat, monto FROM movs ORDER BY id ASC", []) }
#N_t2:TXT[size:14, weight:600, color:#FFFFFF]{"Limpiar"}
"##,
            steps: json!([
                { "event": "init" },
                { "tap": "#N_add" },
                { "set": "#S_cat", "value": "Ocio" },
                { "set": "#S_monto", "value": 30.0 },
                { "tap": "#N_add" },
                { "set": "#S_cat", "value": "Comida" },
                { "set": "#S_monto", "value": 54.5 },
                { "tap": "#N_add" },
                { "tap": "#N_del" }
            ]),
            assert: json!({
                "#C_count": 2,
                "#C_total": 100.0
            }),
            assert_visible: &[],
            assert_colors: &[],
            targets: SIM_AND_IOS,
        },
        ConformanceScenario {
            name: "11_opt_in_persist_and_sensitive",
            description: "Opt-in @persist only persists explicitly marked signals; unmarked and @sensitive stay in-memory only",
            source: r##"
#S_theme:str = "light" @persist
#S_draft:str = ""
#S_token:str = "" @sensitive
#C_has_token:bool = LEN(#S_token) > 0

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->{ #S_theme = "dark"; #S_draft = "hello"; #S_token = "tok_123" }
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Save"}
"##,
            steps: json!([
                { "tap": "#N_btn" }
            ]),
            assert: json!({
                "#S_theme": "dark",
                "#S_draft": "hello",
                "#S_token": "tok_123",
                "#C_has_token": true,
                "persisted_signals": ["#S_theme"]
            }),
            assert_visible: &[],
            assert_colors: &[],
            targets: ALL_FOUR,
        },
        ConformanceScenario {
            name: "12_update_and_remove_where",
            description: "Declarative UPDATE_WHERE and REMOVE_WHERE mutations on list<#M> with computed signal updates",
            source: r##"
#M_Task:Task{id:str, title:str, done:bool}
#S_tasks:list<#M_Task> = [{id:"t1", title:"Design", done:false}, {id:"t2", title:"Build", done:false}, {id:"t3", title:"Ship", done:true}]
#C_total:i32 = COUNT(#S_tasks)
#C_done:i32 = COUNT_WHERE(#S_tasks, "done", true)

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, justify:start, align:start, gap:10]{#N_btn_complete, #N_btn_clear_done}
#N_btn_complete:BTN[w:180, h:44, r:8, bg:#2563EB]{#N_lbl_c} @tap->UPDATE_WHERE(#S_tasks, "id", "t1", {done:true, title:"Design v2"})
#N_lbl_c:TXT[size:14, weight:600, color:#FFFFFF]{"Complete t1"}
#N_btn_clear_done:BTN[w:180, h:44, r:8, bg:#EF4444]{#N_lbl_r} @tap->REMOVE_WHERE(#S_tasks, "done", true)
#N_lbl_r:TXT[size:14, weight:600, color:#FFFFFF]{"Clear Done"}
"##,
            steps: json!([
                { "tap": "#N_btn_complete" },
                { "tap": "#N_btn_clear_done" }
            ]),
            assert: json!({
                "#C_total": 1,
                "#C_done": 0
            }),
            assert_visible: &[],
            assert_colors: &[],
            targets: ALL_FOUR,
        },
        ConformanceScenario {
            name: "13_searchable_dynamic_sel",
            description: "Searchable dynamic SEL and UiSearchSelect bound to list<#M> via options:#S_list, value_field, label_field, searchable:true",
            source: r##"
#USE "aion/ui"
#M_Concepto:Concepto{clave:str, nombre:str}
#S_conceptos:list<#M_Concepto> = [{clave:"01", nombre:"Servicios"}, {clave:"02", nombre:"Productos"}, {clave:"03", nombre:"Honorarios"}]
#S_selected:str = "01"
#S_direct:str = "02"
#S_changes:i32 = 0

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, justify:start, align:stretch, gap:10]{#N_picker, #N_sel_direct}
#N_picker:UiSearchSelect[label:"Concepto", bind:#S_selected, options:#S_conceptos, value_field:"clave", label_field:"nombre", placeholder:"Buscar concepto..."] @change->#S_changes = #S_changes + 1
#N_sel_direct:SEL[w:100%, h:44, r:8, bg:#FFFFFF, border:#CBD5E1, bind:#S_direct, options:#S_conceptos, value_field:"clave", label_field:"nombre", searchable:true]{"Buscar..."} @change->#S_changes = #S_changes + 10
"##,
            steps: json!([
                { "change": "#N_N_picker__N_sel", "value": "03" },
                { "change": "#N_sel_direct", "value": "01" }
            ]),
            assert: json!({
                "#S_selected": "03",
                "#S_direct": "01",
                "#S_changes": 11
            }),
            assert_visible: &[],
            assert_colors: &[],
            targets: ALL_FOUR,
        },
    ]
}

#[derive(Debug, Clone)]
struct RuntimeOutcome {
    signals: serde_json::Map<String, Value>,
    persisted_signals: Vec<String>,
    active_route: Option<String>,
    toasts: Vec<String>,
    beeps: usize,
    notifications_count: usize,
    visible: BTreeMap<String, bool>,
    colors: BTreeMap<String, String>,
}

pub fn run_conformance_suite(filter: Option<&str>) -> Result<Value, String> {
    let all_scenarios = builtin_scenarios();
    let scenarios: Vec<&ConformanceScenario> = all_scenarios
        .iter()
        .filter(|s| filter.map(|f| s.name.contains(f)).unwrap_or(true))
        .collect();
    if scenarios.is_empty() {
        return Err(format!("no conformance scenarios matched filter `{}`", filter.unwrap_or("")));
    }

    let reg = build_registry(None).map_err(|e| format!("registry error: {e}"))?;
    let mut parsed_programs = Vec::with_capacity(scenarios.len());
    for sc in &scenarios {
        let prog = parse_program_with_stdlib(sc.source)
            .map_err(|e| format!("scenario `{}` parse error: {e:?}", sc.name))?;
        let rep = check_program(&prog, &reg);
        if !rep.ok {
            return Err(format!(
                "scenario `{}` check failed: {}",
                sc.name,
                rep.to_json_pretty().unwrap_or_default()
            ));
        }
        parsed_programs.push(prog);
    }

    let work_dir = std::env::temp_dir().join(format!(
        "aion_conformance_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&work_dir).map_err(|e| e.to_string())?;

    let mut runtimes_tested: Vec<&'static str> = vec!["sim"];
    let mut runtimes_skipped: Vec<Value> = Vec::new();

    // 1. Run aion_sim (always available)
    let mut sim_outcomes: BTreeMap<String, RuntimeOutcome> = BTreeMap::new();
    for (sc, prog) in scenarios.iter().zip(parsed_programs.iter()) {
        if !sc.targets.contains(&RuntimeTarget::Sim) {
            continue;
        }
        let sim_args = json!({ "steps": sc.steps, "assert": sc.assert });
        let (res, _is_err) = crate::sim::run_sim(prog, &sim_args)
            .map_err(|e| format!("sim failed on `{}`: {e}", sc.name))?;
        sim_outcomes.insert(sc.name.to_string(), parse_sim_outcome(&res));
    }

    // 2. Run Web JS runtime via jsc or node
    let mut web_outcomes: BTreeMap<String, RuntimeOutcome> = BTreeMap::new();
    if let Some((js_engine, js_bin)) = find_js_engine() {
        runtimes_tested.push("web");
        web_outcomes = run_web_batch(&scenarios, &parsed_programs, &work_dir, js_engine, &js_bin)?;
    } else {
        runtimes_skipped.push(json!({ "runtime": "web", "reason": "neither jsc nor node found" }));
    }

    // 3. Run Android Java runtime via javac + java
    let mut android_outcomes: BTreeMap<String, RuntimeOutcome> = BTreeMap::new();
    if let Some((javac_bin, java_bin)) = find_jdk_tools() {
        runtimes_tested.push("android");
        android_outcomes =
            run_android_batch(&scenarios, &parsed_programs, &work_dir, &javac_bin, &java_bin)?;
    } else {
        runtimes_skipped.push(json!({ "runtime": "android", "reason": "javac/java JDK not found" }));
    }

    // 4. Run iOS Swift runtime via swiftc
    let mut ios_outcomes: BTreeMap<String, RuntimeOutcome> = BTreeMap::new();
    if let Some(swiftc_bin) = find_swiftc() {
        runtimes_tested.push("ios");
        ios_outcomes = run_ios_batch(&scenarios, &parsed_programs, &work_dir, &swiftc_bin)?;
    } else {
        runtimes_skipped.push(json!({ "runtime": "ios", "reason": "swiftc not found" }));
    }

    let _ = fs::remove_dir_all(&work_dir);

    // 5. Verify assertions & cross-runtime equivalence
    let mut results = Vec::new();
    let mut all_ok = true;

    for sc in &scenarios {
        let mut runtime_map: BTreeMap<&'static str, &RuntimeOutcome> = BTreeMap::new();
        if let Some(o) = sim_outcomes.get(sc.name) {
            runtime_map.insert("sim", o);
        }
        if let Some(o) = web_outcomes.get(sc.name) {
            runtime_map.insert("web", o);
        }
        if let Some(o) = android_outcomes.get(sc.name) {
            runtime_map.insert("android", o);
        }
        if let Some(o) = ios_outcomes.get(sc.name) {
            runtime_map.insert("ios", o);
        }

        let mut diffs: Vec<String> = Vec::new();

        // Check declared assertions on every runtime
        if let Some(assert_obj) = sc.assert.as_object() {
            for (rt, out) in &runtime_map {
                for (key, expected) in assert_obj {
                    let actual = outcome_lookup(out, key);
                    if !values_equiv(&actual, expected) {
                        diffs.push(format!(
                            "[{rt}] assert `{key}` mismatch: expected {expected}, got {actual}"
                        ));
                    }
                }
            }
        }

        // Check visibility & reactive color assertions on UI runtimes (web, android, ios)
        for (rt, out) in &runtime_map {
            if *rt == "sim" {
                continue;
            }
            for (node_id, expected_vis) in sc.assert_visible {
                match out.visible.get(*node_id) {
                    Some(actual_vis) if actual_vis == expected_vis => {}
                    other => diffs.push(format!(
                        "[{rt}] visible `{node_id}` mismatch: expected {expected_vis}, got {other:?}"
                    )),
                }
            }
            for (raw_col, expected_hex) in sc.assert_colors {
                match out.colors.get(*raw_col) {
                    Some(actual_hex) if actual_hex.eq_ignore_ascii_case(expected_hex) => {}
                    other => diffs.push(format!(
                        "[{rt}] resolveColor `{raw_col}` mismatch: expected {expected_hex}, got {other:?}"
                    )),
                }
            }
        }

        // Cross-compare every runtime against `sim` for all signals, active_route, toasts, beeps, notifications_count
        if let Some(sim_out) = runtime_map.get("sim") {
            let mut sig_keys: BTreeSet<&String> = BTreeSet::new();
            for k in sim_out.signals.keys() {
                sig_keys.insert(k);
            }
            for (rt, out) in &runtime_map {
                if *rt == "sim" {
                    continue;
                }
                for sig_k in &sig_keys {
                    let s_val = sim_out.signals.get(*sig_k).cloned().unwrap_or(Value::Null);
                    let r_val = out.signals.get(*sig_k).cloned().unwrap_or(Value::Null);
                    if !values_equiv(&s_val, &r_val) {
                        diffs.push(format!(
                            "parity sim vs {rt} signal `{sig_k}`: sim={s_val}, {rt}={r_val}"
                        ));
                    }
                }
                if sim_out.persisted_signals != out.persisted_signals {
                    diffs.push(format!(
                        "parity sim vs {rt} persisted_signals: sim={:?}, {rt}={:?}",
                        sim_out.persisted_signals, out.persisted_signals
                    ));
                }
                if sim_out.active_route != out.active_route {
                    diffs.push(format!(
                        "parity sim vs {rt} active_route: sim={:?}, {rt}={:?}",
                        sim_out.active_route, out.active_route
                    ));
                }
                if sim_out.toasts != out.toasts {
                    diffs.push(format!(
                        "parity sim vs {rt} toasts: sim={:?}, {rt}={:?}",
                        sim_out.toasts, out.toasts
                    ));
                }
                if sim_out.beeps != out.beeps {
                    diffs.push(format!(
                        "parity sim vs {rt} beeps: sim={}, {rt}={}",
                        sim_out.beeps, out.beeps
                    ));
                }
                if sim_out.notifications_count != out.notifications_count {
                    diffs.push(format!(
                        "parity sim vs {rt} notifications_count: sim={}, {rt}={}",
                        sim_out.notifications_count, out.notifications_count
                    ));
                }
            }
        }

        let sc_ok = diffs.is_empty();
        if !sc_ok {
            all_ok = false;
        }
        results.push(json!({
            "name": sc.name,
            "description": sc.description,
            "ok": sc_ok,
            "runtimes": runtime_map.keys().copied().collect::<Vec<_>>(),
            "diffs": diffs
        }));
    }

    Ok(json!({
        "ok": all_ok,
        "scenario_count": scenarios.len(),
        "runtimes_tested": runtimes_tested,
        "runtimes_skipped": runtimes_skipped,
        "results": results
    }))
}

fn outcome_lookup(out: &RuntimeOutcome, key: &str) -> Value {
    match key {
        "active_route" => out
            .active_route
            .as_ref()
            .map(|s| Value::String(s.clone()))
            .unwrap_or(Value::Null),
        "beeps" => json!(out.beeps),
        "toasts_count" => json!(out.toasts.len()),
        "notifications_count" => json!(out.notifications_count),
        "toasts" => json!(out.toasts),
        "persisted_signals" => json!(out.persisted_signals),
        sig_id => out.signals.get(sig_id).cloned().unwrap_or(Value::Null),
    }
}

fn values_equiv(a: &Value, b: &Value) -> bool {
    if a == b {
        return true;
    }
    match (a, b) {
        (Value::Number(na), Value::Number(nb)) => {
            if let (Some(fa), Some(fb)) = (na.as_f64(), nb.as_f64()) {
                return (fa - fb).abs() < 1e-4;
            }
            false
        }
        (Value::Array(aa), Value::Array(ab)) => {
            aa.len() == ab.len() && aa.iter().zip(ab.iter()).all(|(x, y)| values_equiv(x, y))
        }
        (Value::Object(oa), Value::Object(ob)) => {
            oa.len() == ob.len()
                && oa
                    .iter()
                    .all(|(k, va)| ob.get(k).map(|vb| values_equiv(va, vb)).unwrap_or(false))
        }
        _ => false,
    }
}

fn parse_sim_outcome(res: &Value) -> RuntimeOutcome {
    let signals = res
        .get("signals")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let active_route = res
        .get("active_route")
        .and_then(Value::as_str)
        .map(String::from);
    let toasts = res
        .get("toasts")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let beeps = res.get("beeps").and_then(Value::as_u64).unwrap_or(0) as usize;
    let notifications_count = res
        .get("notifications")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0);
    let mut persisted_signals: Vec<String> = res
        .get("persisted_signals")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    persisted_signals.sort();
    RuntimeOutcome {
        signals,
        persisted_signals,
        active_route,
        toasts,
        beeps,
        notifications_count,
        visible: BTreeMap::new(),
        colors: BTreeMap::new(),
    }
}

fn parse_driver_outcome(v: &Value) -> RuntimeOutcome {
    let signals = v
        .get("signals")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let active_route = v
        .get("active_route")
        .and_then(Value::as_str)
        .map(String::from);
    let toasts = v
        .get("toasts")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let beeps = v.get("beeps").and_then(Value::as_u64).unwrap_or(0) as usize;
    let notifications_count = v
        .get("notifications_count")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let mut visible = BTreeMap::new();
    if let Some(vis_obj) = v.get("visible").and_then(Value::as_object) {
        for (k, val) in vis_obj {
            if let Some(b) = val.as_bool() {
                visible.insert(k.clone(), b);
            }
        }
    }
    let mut colors = BTreeMap::new();
    if let Some(col_obj) = v.get("colors").and_then(Value::as_object) {
        for (k, val) in col_obj {
            if let Some(s) = val.as_str() {
                colors.insert(k.clone(), s.to_string());
            }
        }
    }
    let mut persisted_signals: Vec<String> = v
        .get("persisted_signals")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    persisted_signals.sort();
    RuntimeOutcome {
        signals,
        persisted_signals,
        active_route,
        toasts,
        beeps,
        notifications_count,
        visible,
        colors,
    }
}

// ============================================================================
// Tool discovery
// ============================================================================

#[derive(Debug, Clone, Copy)]
enum JsEngine {
    Jsc,
    Node,
}

fn find_js_engine() -> Option<(JsEngine, PathBuf)> {
    let jsc = PathBuf::from(
        "/System/Library/Frameworks/JavaScriptCore.framework/Versions/Current/Helpers/jsc",
    );
    if jsc.exists() {
        return Some((JsEngine::Jsc, jsc));
    }
    for cand in [
        "node",
        "node.exe",
        "C:\\Program Files\\nodejs\\node.exe",
        "/opt/homebrew/bin/node",
        "/usr/local/bin/node",
    ] {
        if Command::new(cand)
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            return Some((JsEngine::Node, PathBuf::from(cand)));
        }
    }
    None
}

fn find_jdk_tools() -> Option<(PathBuf, PathBuf)> {
    let candidates = [
        (
            PathBuf::from("/Applications/Android Studio.app/Contents/jbr/Contents/Home/bin/javac"),
            PathBuf::from("/Applications/Android Studio.app/Contents/jbr/Contents/Home/bin/java"),
        ),
        (PathBuf::from("javac"), PathBuf::from("java")),
    ];
    for (javac, java) in candidates {
        let ok_c = Command::new(&javac)
            .arg("-version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        let ok_j = Command::new(&java)
            .arg("-version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if ok_c && ok_j {
            return Some((javac, java));
        }
    }
    None
}

fn find_swiftc() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let cand = PathBuf::from("swiftc");
    if Command::new(&cand)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
    {
        return Some(cand);
    }
    None
}

// ============================================================================
// 1. Web JS Conformance Driver (runs actual web_build.rs generated JS)
// ============================================================================

fn run_web_batch(
    scenarios: &[&ConformanceScenario],
    programs: &[aion_ast::Program],
    work_dir: &Path,
    engine: JsEngine,
    js_bin: &Path,
) -> Result<BTreeMap<String, RuntimeOutcome>, String> {
    let web_dir = work_dir.join("web");
    fs::create_dir_all(&web_dir).map_err(|e| e.to_string())?;

    let mut extracted_runtime_js: Option<String> = None;
    let mut manifest = Vec::new();

    for (sc, prog) in scenarios.iter().zip(programs.iter()) {
        if !sc.targets.contains(&RuntimeTarget::Web) {
            continue;
        }
        let sc_out = web_dir.join(sc.name);
        crate::web_build::build_web_bundle(
            prog,
            &crate::web_build::WebBuildOptions {
                out_dir: sc_out.clone(),
                ..Default::default()
            },
        )?;
        if extracted_runtime_js.is_none() {
            let html = fs::read_to_string(sc_out.join("index.html")).map_err(|e| e.to_string())?;
            let script = extract_web_script(&html)?;
            extracted_runtime_js = Some(script);
        }
        let bundle_str =
            fs::read_to_string(sc_out.join("aion_bundle.json")).map_err(|e| e.to_string())?;
        let bundle_val: Value = serde_json::from_str(&bundle_str).map_err(|e| e.to_string())?;
        manifest.push(json!({
            "name": sc.name,
            "bundle": bundle_val,
            "steps": sc.steps,
            "visible": sc.assert_visible.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
            "colors": sc.assert_colors.iter().map(|(k, _)| *k).collect::<Vec<_>>()
        }));
    }

    let Some(runtime_js) = extracted_runtime_js else {
        return Ok(BTreeMap::new());
    };

    let manifest_path = web_dir.join("manifest.json");
    fs::write(&manifest_path, serde_json::to_string(&manifest).unwrap())
        .map_err(|e| e.to_string())?;

    let runner_js = build_web_runner_js(&runtime_js, &manifest_path, engine);
    let runner_path = web_dir.join("runner.js");
    fs::write(&runner_path, runner_js).map_err(|e| e.to_string())?;

    let output = Command::new(js_bin)
        .arg(&runner_path)
        .output()
        .map_err(|e| format!("failed to run Web JS engine: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "Web JS conformance runner failed (status {:?}):\nstdout: {}\nstderr: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let json_line = stdout
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))
        .ok_or_else(|| format!("Web JS runner produced no JSON output: {stdout}"))?;
    let parsed: Value = serde_json::from_str(json_line)
        .map_err(|e| format!("Web JS runner invalid JSON: {e}\nraw: {json_line}"))?;

    let mut out = BTreeMap::new();
    if let Some(obj) = parsed.as_object() {
        for (k, v) in obj {
            out.insert(k.clone(), parse_driver_outcome(v));
        }
    }
    Ok(out)
}

fn extract_web_script(html: &str) -> Result<String, String> {
    let raw_full = if html.contains("src=\"./aion_runtime.js") {
        crate::web_build::build_runtime_js(false, "0.2.0+1", "0.2.0-1", false)
    } else {
        let start = html
            .find("<script>")
            .ok_or_else(|| "index.html missing <script>".to_string())?
            + "<script>".len();
        let end = html
            .rfind("</script>")
            .ok_or_else(|| "index.html missing </script>".to_string())?;
        html[start..end].to_string()
    };
    let cut = raw_full
        .rfind("\naionBootProd();")
        .or_else(|| raw_full.rfind("\naionBootWasm();"))
        .or_else(|| raw_full.rfind("(async () => {"))
        .ok_or_else(|| "index.html script missing boot call".to_string())?;
    Ok(raw_full[..cut].to_string())
}

#[cfg(test)]
fn extract_wasm_script(html: &str) -> Result<String, String> {
    let raw_full = if html.contains("src=\"./aion_runtime.js") {
        crate::web_build::build_runtime_js(true, "0.2.0+1", "0.2.0-1", false)
    } else {
        let start = html
            .find("<script type=\"module\">")
            .ok_or_else(|| "wasm html missing <script type=\"module\">".to_string())?
            + "<script type=\"module\">".len();
        let end = html
            .rfind("</script>")
            .ok_or_else(|| "wasm html missing </script>".to_string())?;
        html[start..end].to_string()
    };
    let cut = raw_full
        .rfind("\naionBootWasm();")
        .or_else(|| raw_full.rfind("(async () =>"))
        .unwrap_or(raw_full.len());
    let mut out = String::with_capacity(cut);
    for line in raw_full[..cut].lines() {
        if line.trim_start().starts_with("import ") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    Ok(out)
}

fn build_web_runner_js(runtime_js: &str, manifest_path: &Path, engine: JsEngine) -> String {
    let path_json = serde_json::to_string(&manifest_path.to_string_lossy()).unwrap();
    let io_preamble = match engine {
        JsEngine::Jsc => format!(
            "const __manifestRaw = read({path_json});\nconst __emit = (s) => print(s);\nconst __drain = () => {{ if (typeof drainMicrotasks === 'function') drainMicrotasks(); }};\n"
        ),
        JsEngine::Node => format!(
            "const __fs = require('fs');\nconst __manifestRaw = __fs.readFileSync({path_json}, 'utf8');\nconst __emit = (s) => process.stdout.write(s + '\\n');\nconst __drain = () => {{}};\n"
        ),
    };
    format!(
        r##"
{io_preamble}
function __makeEl(tag) {{
  return {{
    tagName: String(tag || 'div').toUpperCase(),
    style: {{ setProperty() {{}} }},
    dataset: {{}},
    _attrs: {{}},
    children: [],
    className: '',
    textContent: '',
    innerHTML: '',
    value: '',
    appendChild(c) {{ this.children.push(c); return c; }},
    removeChild() {{}},
    addEventListener() {{}},
    setAttribute(k, v) {{ this._attrs[k] = String(v); }},
    getBoundingClientRect() {{ return {{ left: 0, top: 0, width: 390, height: 844 }}; }},
    getContext() {{ return null; }},
    select() {{}}
  }};
}}
var location = {{ pathname: '/conformance', reload() {{}} }};
var localStorage = {{ _m: {{}}, getItem(k) {{ return Object.prototype.hasOwnProperty.call(this._m, k) ? this._m[k] : null; }}, setItem(k, v) {{ this._m[k] = String(v); }}, removeItem(k) {{ delete this._m[k]; }}, clear() {{ this._m = {{}}; }} }};
var sessionStorage = {{ _m: {{}}, getItem(k) {{ return Object.prototype.hasOwnProperty.call(this._m, k) ? this._m[k] : null; }}, setItem(k, v) {{ this._m[k] = String(v); }} }};
var navigator = {{}};
var window = {{ innerWidth: 390, innerHeight: 844, devicePixelRatio: 1, __aionTimers: [], addEventListener() {{}} }};
var __stageEl = __makeEl('div');
var __toastEl = __makeEl('div');
var document = {{
  body: __makeEl('body'),
  getElementById(id) {{ return id === 'stage' ? __stageEl : __toastEl; }},
  createElement(tag) {{ return __makeEl(tag); }},
  createElementNS(ns, tag) {{ return __makeEl(tag); }},
  createDocumentFragment() {{ return __makeEl('#frag'); }},
  querySelectorAll() {{ return []; }},
  execCommand() {{}}
}};
function setTimeout() {{ return 0; }}
function clearTimeout() {{}}
function setInterval() {{ return 0; }}
function clearInterval() {{}}

{runtime_js}

var __toasts = [];
var __beeps = 0;
var __notifs = 0;
showToast = function(msg) {{ __toasts.push(String(msg ?? '')); }};
aionBeep = function() {{ __beeps += 1; }};
aionNotify = function(title, body) {{ __notifs += 1; }};

async function __runAll() {{
  const manifest = JSON.parse(__manifestRaw);
  const allResults = {{}};
  for (const item of manifest) {{
    localStorage.clear();
    bundle = item.bundle;
    signals = JSON.parse(JSON.stringify(bundle.signals || {{}}));
    signalTypes = {{}};
    persistedSet = new Set();
    activeScreens = {{}};
    __toasts = [];
    __beeps = 0;
    __notifs = 0;

    initPersisted();
    initRouters();
    recomputeComputedSignals();

    const nodeMap = {{}};
    const parentMap = {{}};
    for (const n of bundle.program.nodes) {{
      nodeMap[n.id] = n.kind;
      if (n.kind?.node_type === 'ui' && n.kind.body?.body_kind === 'children') {{
        for (const cid of (n.kind.body.value || [])) parentMap[cid] = n.id;
      }}
    }}
    const boxes = (bundle.layout || bundle.layouts?.mobile || {{}}).boxes || {{}};
    for (const [id, b] of Object.entries(boxes)) {{
      if (b && b.parent) parentMap[id] = b.parent;
    }}

    // Match sim.rs: skip inactive ROUTER screens during boot @init.
    const inactiveScreens = new Set();
    for (const n of bundle.program.nodes) {{
      if (n.kind?.node_type === 'ui' && n.kind.widget === 'ROUTER' && n.kind.body?.body_kind === 'children') {{
        for (const cid of (n.kind.body.value || [])) {{
          if (activeScreens[n.id] && activeScreens[n.id] !== cid) inactiveScreens.add(cid);
        }}
      }}
    }}
    const hasExplicitInit = (item.steps || []).some(s => s && s.event === 'init');
    if (!hasExplicitInit) {{
      for (const n of bundle.program.nodes) {{
        if (n.kind?.node_type === 'ui' && !inactiveScreens.has(n.id)) await runNodeEvent(n.kind, 'init', null);
      }}
    }}

    for (const step of (item.steps || [])) {{
      const itemCtx = (step.item !== undefined || step.index !== undefined)
        ? {{ item: step.item, index: step.index ?? 0 }}
        : ((step.x !== undefined || step.y !== undefined) ? {{ item: {{ x: step.x || 0, y: step.y || 0 }}, index: 0 }} : null);
      if (step.event === 'init') {{
        for (const n of bundle.program.nodes) {{
          if (n.kind?.node_type === 'ui') await runNodeEvent(n.kind, 'init', null);
        }}
      }} else if (step.event && step.node) {{
        const ui = nodeMap[step.node];
        if (ui) await runNodeEvent(ui, step.event, itemCtx);
      }} else if (step.tap) {{
        const ui = nodeMap[step.tap];
        if (ui) await runNodeEvent(ui, 'tap', itemCtx);
      }} else if (step.drag) {{
        const ui = nodeMap[step.drag];
        if (ui) await runNodeEvent(ui, 'drag', itemCtx);
      }} else if (step.change) {{
        const ui = nodeMap[step.change];
        if (ui) {{
          const boundSig = getUiArg(ui, 'bind', 4);
          if (boundSig) {{
            signals[boundSig] = coerceVal(boundSig, step.value);
            if (typeof markComputedDirty === 'function') markComputedDirty(boundSig);
            recomputeComputedSignals();
          }}
          await runNodeEvent(ui, 'change', itemCtx);
        }}
      }} else if (step.tick) {{
        const evName = step.event || 'tick';
        for (let t = 0; t < step.tick; t++) {{
          for (const n of bundle.program.nodes) {{
            if (n.kind?.node_type === 'ui' && (n.kind.events || []).some(e => e.event === evName)) {{
              await runNodeEvent(n.kind, evName, null);
            }}
          }}
        }}
      }} else if (step.run) {{
        const actNode = nodeMap[step.run];
        if (actNode && actNode.node_type === 'action') {{
          const synth = {{ node_type: 'ui', events: [{{ event: 'run', action: {{ action_kind: 'block', actions: actNode.actions || [] }} }}] }};
          await runNodeEvent(synth, 'run', null);
        }}
      }} else if (step.set) {{
        signals[step.set] = coerceVal(step.set, step.value);
        if (typeof markComputedDirty === 'function') markComputedDirty(step.set);
        recomputeComputedSignals();
      }} else if (step.nav) {{
        navigateTo(step.nav);
      }}
    }}

    recomputeComputedSignals();
    let activeRoute = null;
    for (const k of Object.keys(activeScreens)) {{ activeRoute = activeScreens[k]; break; }}
    const visOut = {{}};
    for (const vid of (item.visible || [])) {{
      visOut[vid] = isNodeVisible(vid, nodeMap, parentMap);
    }}
    const colOut = {{}};
    for (const cid of (item.colors || [])) {{
      colOut[cid] = resolveColor(cid, '');
    }}
    allResults[item.name] = {{
      signals,
      persisted_signals: Array.from(persistedSet).sort(),
      active_route: activeRoute,
      toasts: __toasts,
      beeps: __beeps,
      notifications_count: __notifs,
      visible: visOut,
      colors: colOut
    }};
  }}
  __emit(JSON.stringify(allResults));
}}

__runAll().catch(e => __emit('JS_ERR: ' + (e && e.stack ? e.stack : String(e))));
__drain();
"##
    )
}

// ============================================================================
// 2. Android Java Conformance Driver (compiles & runs actual MainActivity.java)
// ============================================================================

fn run_android_batch(
    scenarios: &[&ConformanceScenario],
    programs: &[aion_ast::Program],
    work_dir: &Path,
    javac_bin: &Path,
    java_bin: &Path,
) -> Result<BTreeMap<String, RuntimeOutcome>, String> {
    let and_dir = work_dir.join("android");
    let src_dir = and_dir.join("src");
    let cls_dir = and_dir.join("classes");
    fs::create_dir_all(&src_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&cls_dir).map_err(|e| e.to_string())?;

    let mut generated_runtime = false;
    let mut manifest = Vec::new();

    for (sc, prog) in scenarios.iter().zip(programs.iter()) {
        if !sc.targets.contains(&RuntimeTarget::Android) {
            continue;
        }
        let sc_out = and_dir.join("proj").join(sc.name);
        crate::android::build_android_aab(
            prog,
            &crate::android::AndroidBuildOptions {
                out_dir: sc_out.clone(),
                generate_only: true,
                ..Default::default()
            },
        )?;
        if !generated_runtime {
            let main_java = sc_out.join("app/src/main/java/com/aion/app/MainActivity.java");
            let ext_java = sc_out.join("app/src/main/java/dev/aion/ext/AionExtHost.java");
            fs::create_dir_all(src_dir.join("com/aion/app")).map_err(|e| e.to_string())?;
            fs::create_dir_all(src_dir.join("dev/aion/ext")).map_err(|e| e.to_string())?;
            fs::copy(&main_java, src_dir.join("com/aion/app/MainActivity.java"))
                .map_err(|e| e.to_string())?;
            fs::copy(&ext_java, src_dir.join("dev/aion/ext/AionExtHost.java"))
                .map_err(|e| e.to_string())?;
            generated_runtime = true;
        }
        let bundle_path = sc_out.join("app/src/main/assets/aion_bundle.json");
        manifest.push(json!({
            "name": sc.name,
            "bundle_path": bundle_path.to_string_lossy(),
            "steps": sc.steps,
            "visible": sc.assert_visible.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
            "colors": sc.assert_colors.iter().map(|(k, _)| *k).collect::<Vec<_>>()
        }));
    }

    if !generated_runtime {
        return Ok(BTreeMap::new());
    }

    write_headless_android_shims(&src_dir)?;

    let manifest_path = and_dir.join("manifest.json");
    fs::write(&manifest_path, serde_json::to_string(&manifest).unwrap())
        .map_err(|e| e.to_string())?;

    let mut java_files = Vec::new();
    collect_java_files(&src_dir, &mut java_files)?;

    let mut compile_cmd = Command::new(javac_bin);
    compile_cmd.arg("-encoding").arg("UTF-8").arg("-d").arg(&cls_dir);
    for f in &java_files {
        compile_cmd.arg(f);
    }
    let compile_out = compile_cmd
        .output()
        .map_err(|e| format!("failed to run javac: {e}"))?;
    if !compile_out.status.success() {
        return Err(format!(
            "Android conformance javac failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&compile_out.stdout),
            String::from_utf8_lossy(&compile_out.stderr)
        ));
    }

    let run_out = Command::new(java_bin)
        .arg("-cp")
        .arg(&cls_dir)
        .arg("com.aion.app.ConformanceRunner")
        .arg(&manifest_path)
        .output()
        .map_err(|e| format!("failed to run java conformance runner: {e}"))?;
    if !run_out.status.success() {
        return Err(format!(
            "Android Java conformance runner failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&run_out.stdout),
            String::from_utf8_lossy(&run_out.stderr)
        ));
    }

    let stdout = String::from_utf8_lossy(&run_out.stdout);
    let json_line = stdout
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))
        .ok_or_else(|| format!("Android Java runner produced no JSON output: {stdout}"))?;
    let parsed: Value = serde_json::from_str(json_line)
        .map_err(|e| format!("Android Java runner invalid JSON: {e}\nraw: {json_line}"))?;

    let mut out = BTreeMap::new();
    if let Some(obj) = parsed.as_object() {
        for (k, v) in obj {
            out.insert(k.clone(), parse_driver_outcome(v));
        }
    }
    Ok(out)
}

fn collect_java_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let p = entry.map_err(|e| e.to_string())?.path();
        if p.is_dir() {
            collect_java_files(&p, out)?;
        } else if p.extension().and_then(|e| e.to_str()) == Some("java") {
            out.push(p);
        }
    }
    Ok(())
}

fn write_java_file(src_dir: &Path, rel: &str, content: &str) -> Result<(), String> {
    let path = src_dir.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(path, content).map_err(|e| e.to_string())
}

fn write_headless_android_shims(src_dir: &Path) -> Result<(), String> {
    // 1. Minimal self-contained org.json implementation (zero external jar dependencies)
    write_java_file(
        src_dir,
        "org/json/JSONException.java",
        r#"package org.json;
public class JSONException extends Exception {
    public JSONException(String msg) { super(msg); }
}
"#,
    )?;

    write_java_file(
        src_dir,
        "org/json/JSONObject.java",
        r#"package org.json;
import java.util.*;
public class JSONObject {
    public static final Object NULL = new Object() {
        @Override public boolean equals(Object o) { return o == null || o == this; }
        @Override public String toString() { return "null"; }
    };
    private final LinkedHashMap<String, Object> map = new LinkedHashMap<>();
    public JSONObject() {}
    public JSONObject(String json) throws JSONException {
        Object v = new JSONTokener(json).nextValue();
        if (!(v instanceof JSONObject)) throw new JSONException("Expected JSONObject");
        this.map.putAll(((JSONObject) v).map);
    }
    public JSONObject put(String k, Object v) throws JSONException {
        if (k == null) throw new JSONException("Null key");
        map.put(k, v == null ? NULL : v);
        return this;
    }
    public JSONObject put(String k, int v) throws JSONException { return put(k, Integer.valueOf(v)); }
    public JSONObject put(String k, long v) throws JSONException { return put(k, Long.valueOf(v)); }
    public JSONObject put(String k, double v) throws JSONException { return put(k, Double.valueOf(v)); }
    public JSONObject put(String k, boolean v) throws JSONException { return put(k, Boolean.valueOf(v)); }
    public Object remove(String k) { return map.remove(k); }
    public boolean has(String k) { return map.containsKey(k); }
    public boolean isNull(String k) { Object v = map.get(k); return v == null || v == NULL; }
    public int length() { return map.size(); }
    public Iterator<String> keys() { return map.keySet().iterator(); }
    public Object opt(String k) { Object v = map.get(k); return v == NULL ? null : v; }
    public Object get(String k) throws JSONException {
        if (!map.containsKey(k)) throw new JSONException("No value for " + k);
        return opt(k);
    }
    public String getString(String k) throws JSONException {
        Object v = get(k); return v == null ? "" : String.valueOf(v);
    }
    public String optString(String k) { return optString(k, ""); }
    public String optString(String k, String def) {
        Object v = opt(k); return v == null ? def : String.valueOf(v);
    }
    public double getDouble(String k) throws JSONException {
        Object v = get(k);
        if (v instanceof Number) return ((Number) v).doubleValue();
        try { return Double.parseDouble(String.valueOf(v)); } catch (Exception e) { throw new JSONException("Not double: " + k); }
    }
    public double optDouble(String k, double def) {
        Object v = opt(k);
        if (v instanceof Number) return ((Number) v).doubleValue();
        try { return v == null ? def : Double.parseDouble(String.valueOf(v)); } catch (Exception e) { return def; }
    }
    public int optInt(String k, int def) {
        Object v = opt(k);
        if (v instanceof Number) return ((Number) v).intValue();
        try { return v == null ? def : Integer.parseInt(String.valueOf(v)); } catch (Exception e) { return def; }
    }
    public long optLong(String k, long def) {
        Object v = opt(k);
        if (v instanceof Number) return ((Number) v).longValue();
        try { return v == null ? def : Long.parseLong(String.valueOf(v)); } catch (Exception e) { return def; }
    }
    public boolean optBoolean(String k, boolean def) {
        Object v = opt(k);
        if (v instanceof Boolean) return (Boolean) v;
        if (v instanceof String) {
            if ("true".equalsIgnoreCase((String) v)) return true;
            if ("false".equalsIgnoreCase((String) v)) return false;
        }
        return def;
    }
    public JSONObject getJSONObject(String k) throws JSONException {
        Object v = get(k);
        if (v instanceof JSONObject) return (JSONObject) v;
        throw new JSONException("Not JSONObject: " + k);
    }
    public JSONObject optJSONObject(String k) {
        Object v = opt(k); return (v instanceof JSONObject) ? (JSONObject) v : null;
    }
    public JSONArray getJSONArray(String k) throws JSONException {
        Object v = get(k);
        if (v instanceof JSONArray) return (JSONArray) v;
        throw new JSONException("Not JSONArray: " + k);
    }
    public JSONArray optJSONArray(String k) {
        Object v = opt(k); return (v instanceof JSONArray) ? (JSONArray) v : null;
    }
    public static String quote(String s) {
        if (s == null) return "\"\"";
        StringBuilder sb = new StringBuilder("\"");
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            switch (c) {
                case '"': sb.append("\\\""); break;
                case '\\': sb.append("\\\\"); break;
                case '\b': sb.append("\\b"); break;
                case '\f': sb.append("\\f"); break;
                case '\n': sb.append("\\n"); break;
                case '\r': sb.append("\\r"); break;
                case '\t': sb.append("\\t"); break;
                default:
                    if (c < 0x20) sb.append(String.format("\\u%04x", (int) c));
                    else sb.append(c);
            }
        }
        sb.append('"');
        return sb.toString();
    }
    static String valueToString(Object v) {
        if (v == null || v == NULL) return "null";
        if (v instanceof JSONObject || v instanceof JSONArray) return v.toString();
        if (v instanceof Boolean || v instanceof Number) return String.valueOf(v);
        return quote(String.valueOf(v));
    }
    @Override public String toString() {
        StringBuilder sb = new StringBuilder("{");
        boolean first = true;
        for (Map.Entry<String, Object> e : map.entrySet()) {
            if (!first) sb.append(',');
            first = false;
            sb.append(quote(e.getKey())).append(':').append(valueToString(e.getValue()));
        }
        sb.append('}');
        return sb.toString();
    }
}
"#,
    )?;

    write_java_file(
        src_dir,
        "org/json/JSONArray.java",
        r#"package org.json;
import java.util.*;
public class JSONArray {
    private final ArrayList<Object> list = new ArrayList<>();
    public JSONArray() {}
    public JSONArray(String json) throws JSONException {
        Object v = new JSONTokener(json).nextValue();
        if (!(v instanceof JSONArray)) throw new JSONException("Expected JSONArray");
        this.list.addAll(((JSONArray) v).list);
    }
    public JSONArray put(Object v) { list.add(v == null ? JSONObject.NULL : v); return this; }
    public JSONArray put(int v) { list.add(Integer.valueOf(v)); return this; }
    public JSONArray put(long v) { list.add(Long.valueOf(v)); return this; }
    public JSONArray put(double v) { list.add(Double.valueOf(v)); return this; }
    public JSONArray put(boolean v) { list.add(Boolean.valueOf(v)); return this; }
    public int length() { return list.size(); }
    public Object opt(int i) {
        if (i < 0 || i >= list.size()) return null;
        Object v = list.get(i);
        return v == JSONObject.NULL ? null : v;
    }
    public Object get(int i) throws JSONException {
        if (i < 0 || i >= list.size()) throw new JSONException("Index out of bounds: " + i);
        return opt(i);
    }
    public String getString(int i) throws JSONException {
        Object v = get(i); return v == null ? "" : String.valueOf(v);
    }
    public String optString(int i) { return optString(i, ""); }
    public String optString(int i, String def) {
        Object v = opt(i); return v == null ? def : String.valueOf(v);
    }
    public double optDouble(int i, double def) {
        Object v = opt(i);
        if (v instanceof Number) return ((Number) v).doubleValue();
        try { return v == null ? def : Double.parseDouble(String.valueOf(v)); } catch (Exception e) { return def; }
    }
    public JSONObject getJSONObject(int i) throws JSONException {
        Object v = get(i);
        if (v instanceof JSONObject) return (JSONObject) v;
        throw new JSONException("Not JSONObject at " + i);
    }
    public JSONObject optJSONObject(int i) {
        Object v = opt(i); return (v instanceof JSONObject) ? (JSONObject) v : null;
    }
    public JSONArray optJSONArray(int i) {
        Object v = opt(i); return (v instanceof JSONArray) ? (JSONArray) v : null;
    }
    @Override public String toString() {
        StringBuilder sb = new StringBuilder("[");
        for (int i = 0; i < list.size(); i++) {
            if (i > 0) sb.append(',');
            sb.append(JSONObject.valueToString(list.get(i)));
        }
        sb.append(']');
        return sb.toString();
    }
}
"#,
    )?;

    write_java_file(
        src_dir,
        "org/json/JSONTokener.java",
        r#"package org.json;
public class JSONTokener {
    private final String s;
    private int pos = 0;
    public JSONTokener(String s) { this.s = s == null ? "" : s; }
    private void skipWs() {
        while (pos < s.length()) {
            char c = s.charAt(pos);
            if (c == ' ' || c == '\t' || c == '\r' || c == '\n') pos++;
            else break;
        }
    }
    public Object nextValue() throws JSONException {
        skipWs();
        if (pos >= s.length()) throw new JSONException("Unexpected EOF");
        char c = s.charAt(pos);
        if (c == '{') return readObject();
        if (c == '[') return readArray();
        if (c == '"') return readString();
        if (c == 't' && s.startsWith("true", pos)) { pos += 4; return Boolean.TRUE; }
        if (c == 'f' && s.startsWith("false", pos)) { pos += 5; return Boolean.FALSE; }
        if (c == 'n' && s.startsWith("null", pos)) { pos += 4; return JSONObject.NULL; }
        return readNumber();
    }
    private JSONObject readObject() throws JSONException {
        pos++; // '{'
        JSONObject obj = new JSONObject();
        skipWs();
        if (pos < s.length() && s.charAt(pos) == '}') { pos++; return obj; }
        while (pos < s.length()) {
            skipWs();
            String k = readString();
            skipWs();
            if (pos >= s.length() || s.charAt(pos) != ':') throw new JSONException("Expected ':'");
            pos++;
            Object v = nextValue();
            obj.put(k, v);
            skipWs();
            if (pos < s.length() && s.charAt(pos) == ',') { pos++; continue; }
            if (pos < s.length() && s.charAt(pos) == '}') { pos++; return obj; }
            throw new JSONException("Expected ',' or '}' at " + pos);
        }
        throw new JSONException("Unterminated object");
    }
    private JSONArray readArray() throws JSONException {
        pos++; // '['
        JSONArray arr = new JSONArray();
        skipWs();
        if (pos < s.length() && s.charAt(pos) == ']') { pos++; return arr; }
        while (pos < s.length()) {
            arr.put(nextValue());
            skipWs();
            if (pos < s.length() && s.charAt(pos) == ',') { pos++; continue; }
            if (pos < s.length() && s.charAt(pos) == ']') { pos++; return arr; }
            throw new JSONException("Expected ',' or ']' at " + pos);
        }
        throw new JSONException("Unterminated array");
    }
    private String readString() throws JSONException {
        if (pos >= s.length() || s.charAt(pos) != '"') throw new JSONException("Expected '\"'");
        pos++;
        StringBuilder sb = new StringBuilder();
        while (pos < s.length()) {
            char c = s.charAt(pos++);
            if (c == '"') return sb.toString();
            if (c == '\\') {
                if (pos >= s.length()) throw new JSONException("Unterminated escape");
                char e = s.charAt(pos++);
                switch (e) {
                    case '"': sb.append('"'); break;
                    case '\\': sb.append('\\'); break;
                    case '/': sb.append('/'); break;
                    case 'b': sb.append('\b'); break;
                    case 'f': sb.append('\f'); break;
                    case 'n': sb.append('\n'); break;
                    case 'r': sb.append('\r'); break;
                    case 't': sb.append('\t'); break;
                    case 'u':
                        String hex = s.substring(pos, pos + 4);
                        pos += 4;
                        sb.append((char) Integer.parseInt(hex, 16));
                        break;
                    default: sb.append(e);
                }
            } else {
                sb.append(c);
            }
        }
        throw new JSONException("Unterminated string");
    }
    private Object readNumber() throws JSONException {
        int start = pos;
        boolean isFloat = false;
        if (pos < s.length() && s.charAt(pos) == '-') pos++;
        while (pos < s.length()) {
            char c = s.charAt(pos);
            if (c >= '0' && c <= '9') pos++;
            else if (c == '.' || c == 'e' || c == 'E' || c == '+' || c == '-') { isFloat = true; pos++; }
            else break;
        }
        String tok = s.substring(start, pos);
        try {
            if (isFloat) return Double.parseDouble(tok);
            long lv = Long.parseLong(tok);
            if (lv >= Integer.MIN_VALUE && lv <= Integer.MAX_VALUE) return (int) lv;
            return lv;
        } catch (Exception e) {
            throw new JSONException("Invalid number: " + tok);
        }
    }
}
"#,
    )?;

    // 2. Headless android.* stubs (capture Toast, ToneGenerator, NotificationManager)
    let shims: &[(&str, &str)] = &[
        (
            "android/R.java",
            "package android;\npublic final class R { public static final class drawable { public static final int ic_dialog_info = 1; } public static final class layout { public static final int simple_spinner_dropdown_item = 1; public static final int simple_list_item_1 = 2; } }\n",
        ),
        (
            "android/os/Build.java",
            "package android.os;\npublic class Build {\n  public static class VERSION { public static int SDK_INT = 34; }\n  public static class VERSION_CODES { public static final int M = 23; public static final int TIRAMISU = 33; }\n}\n",
        ),
        (
            "android/os/Bundle.java",
            "package android.os;\npublic class Bundle {}\n",
        ),
        (
            "android/os/Looper.java",
            "package android.os;\npublic class Looper { public static Looper getMainLooper() { return new Looper(); } }\n",
        ),
        (
            "android/os/Handler.java",
            "package android.os;\npublic class Handler { public Handler(Looper l) {} public boolean post(Runnable r) { r.run(); return true; } public boolean postDelayed(Runnable r, long ms) { return true; } public void removeCallbacksAndMessages(Object token) {} }\n",
        ),
        (
            "android/os/Vibrator.java",
            "package android.os;\npublic class Vibrator { public void vibrate(long ms) {} }\n",
        ),
        (
            "android/content/pm/PackageManager.java",
            "package android.content.pm;\npublic class PackageManager { public static final int PERMISSION_GRANTED = 0; }\n",
        ),
        (
            "android/content/ClipData.java",
            "package android.content;\nimport android.net.Uri;\npublic class ClipData {\n  public static class Item { public Uri getUri() { return null; } }\n  public static ClipData newPlainText(CharSequence l, CharSequence t) { return new ClipData(); }\n  public int getItemCount() { return 0; }\n  public Item getItemAt(int i) { return new Item(); }\n}\n",
        ),
        (
            "android/net/Network.java",
            "package android.net;\npublic class Network {}\n",
        ),
        (
            "android/net/NetworkCapabilities.java",
            "package android.net;\npublic class NetworkCapabilities {\n  public static final int NET_CAPABILITY_INTERNET = 12;\n  public boolean hasCapability(int cap) { return true; }\n}\n",
        ),
        (
            "android/net/NetworkInfo.java",
            "package android.net;\npublic class NetworkInfo { public boolean isConnected() { return true; } }\n",
        ),
        (
            "android/net/ConnectivityManager.java",
            "package android.net;\npublic class ConnectivityManager {\n  public Network getActiveNetwork() { return new Network(); }\n  public NetworkCapabilities getNetworkCapabilities(Network nw) { return new NetworkCapabilities(); }\n  public NetworkInfo getActiveNetworkInfo() { return new NetworkInfo(); }\n}\n",
        ),
        (
            "android/net/Uri.java",
            "package android.net;\npublic class Uri { public String getLastPathSegment() { return \"file\"; } public String getHost() { return null; } }\n",
        ),
        (
            "android/content/ContentValues.java",
            "package android.content;\npublic class ContentValues {\n  public void put(String k, String v) {}\n  public void put(String k, Integer v) {}\n  public void clear() {}\n}\n",
        ),
        (
            "android/provider/MediaStore.java",
            "package android.provider;\nimport android.net.Uri;\npublic class MediaStore {\n  public static class Downloads {\n    public static final String DISPLAY_NAME = \"_display_name\";\n    public static final String MIME_TYPE = \"mime_type\";\n    public static final String IS_PENDING = \"is_pending\";\n    public static final Uri EXTERNAL_CONTENT_URI = new Uri();\n  }\n}\n",
        ),
        (
            "android/util/LruCache.java",
            "package android.util;\nimport java.util.*;\npublic class LruCache<K, V> {\n  private final Map<K, V> m = new LinkedHashMap<>();\n  public LruCache(int maxSize) {}\n  protected int sizeOf(K key, V value) { return 1; }\n  public V get(K key) { return m.get(key); }\n  public V put(K key, V value) { return m.put(key, value); }\n}\n",
        ),
        (
            "android/window/OnBackInvokedCallback.java",
            "package android.window;\npublic interface OnBackInvokedCallback { void onBackInvoked(); }\n",
        ),
        (
            "android/window/OnBackInvokedDispatcher.java",
            "package android.window;\npublic interface OnBackInvokedDispatcher {\n  int PRIORITY_DEFAULT = 0;\n  void registerOnBackInvokedCallback(int priority, OnBackInvokedCallback cb);\n}\n",
        ),
        (
            "android/content/Intent.java",
            "package android.content;\nimport android.net.Uri;\npublic class Intent {\n  public static final String ACTION_OPEN_DOCUMENT = \"android.intent.action.OPEN_DOCUMENT\";\n  public static final String ACTION_SEND = \"android.intent.action.SEND\";\n  public static final String CATEGORY_OPENABLE = \"android.intent.category.OPENABLE\";\n  public static final String EXTRA_ALLOW_MULTIPLE = \"android.intent.extra.ALLOW_MULTIPLE\";\n  public static final String EXTRA_STREAM = \"android.intent.extra.STREAM\";\n  public static final int FLAG_GRANT_READ_URI_PERMISSION = 1;\n  public Intent(String action) {}\n  public Intent addCategory(String c) { return this; }\n  public Intent setType(String t) { return this; }\n  public Intent putExtra(String k, boolean v) { return this; }\n  public Intent putExtra(String k, Uri v) { return this; }\n  public Intent addFlags(int f) { return this; }\n  public static Intent createChooser(Intent i, CharSequence title) { return i; }\n  public Uri getData() { return null; }\n  public ClipData getClipData() { return null; }\n}\n",
        ),
        (
            "android/content/ContentResolver.java",
            "package android.content;\nimport android.net.Uri;\nimport java.io.*;\npublic class ContentResolver {\n  public InputStream openInputStream(Uri u) throws IOException { return new ByteArrayInputStream(new byte[0]); }\n  public OutputStream openOutputStream(Uri u) throws IOException { return new ByteArrayOutputStream(); }\n  public Uri insert(Uri u, ContentValues v) { return u; }\n  public int update(Uri u, ContentValues v, String w, String[] a) { return 1; }\n  public String getType(Uri u) { return \"application/octet-stream\"; }\n}\n",
        ),
        (
            "android/content/ClipboardManager.java",
            "package android.content;\npublic class ClipboardManager { public void setPrimaryClip(ClipData c) {} }\n",
        ),
        (
            "android/content/SharedPreferences.java",
            "package android.content;\nimport java.util.*;\npublic interface SharedPreferences {\n  String getString(String k, String def);\n  Map<String, ?> getAll();\n  Editor edit();\n  interface Editor { Editor putString(String k, String v); Editor remove(String k); Editor clear(); void apply(); }\n}\n",
        ),
        (
            "android/content/Context.java",
            "package android.content;\nimport android.content.res.AssetManager;\nimport android.content.res.Resources;\nimport java.io.File;\npublic class Context {\n  public static final int MODE_PRIVATE = 0;\n  public static final String CLIPBOARD_SERVICE = \"clipboard\";\n  public static final String VIBRATOR_SERVICE = \"vibrator\";\n  public static final String NOTIFICATION_SERVICE = \"notification\";\n  public static final String CONNECTIVITY_SERVICE = \"connectivity\";\n  private final java.util.Map<String, String> prefsMap = new java.util.HashMap<>();\n  public SharedPreferences getSharedPreferences(String name, int mode) {\n    return new SharedPreferences() {\n      @Override public String getString(String k, String def) { return prefsMap.containsKey(k) ? prefsMap.get(k) : def; }\n      @Override public java.util.Map<String, ?> getAll() { return new java.util.HashMap<>(prefsMap); }\n      @Override public Editor edit() {\n        return new Editor() {\n          @Override public Editor putString(String k, String v) { prefsMap.put(k, v); return this; }\n          @Override public Editor remove(String k) { prefsMap.remove(k); return this; }\n          @Override public Editor clear() { prefsMap.clear(); return this; }\n          @Override public void apply() {}\n        };\n      }\n    };\n  }\n  public Object getSystemService(String name) {\n    if (NOTIFICATION_SERVICE.equals(name)) return new android.app.NotificationManager();\n    if (VIBRATOR_SERVICE.equals(name)) return new android.os.Vibrator();\n    if (CLIPBOARD_SERVICE.equals(name)) return new ClipboardManager();\n    if (CONNECTIVITY_SERVICE.equals(name)) return new android.net.ConnectivityManager();\n    return null;\n  }\n  public int checkSelfPermission(String p) { return android.content.pm.PackageManager.PERMISSION_GRANTED; }\n  public void requestPermissions(String[] p, int code) {}\n  public AssetManager getAssets() { return new AssetManager(); }\n  public Resources getResources() { return new Resources(); }\n  public File getDatabasePath(String name) { return new File(name); }\n  public File getCacheDir() { return new File(System.getProperty(\"java.io.tmpdir\", \"/tmp\")); }\n  public ContentResolver getContentResolver() { return new ContentResolver(); }\n}\n",
        ),
        (
            "android/content/res/AssetManager.java",
            "package android.content.res;\nimport java.io.*;\npublic class AssetManager { public InputStream open(String f) throws IOException { return new ByteArrayInputStream(new byte[0]); } }\n",
        ),
        (
            "android/util/Base64.java",
            "package android.util;\npublic class Base64 {\n  public static final int DEFAULT = 0;\n  public static final int NO_PADDING = 1;\n  public static final int NO_WRAP = 2;\n  public static final int URL_SAFE = 8;\n  public static String encodeToString(byte[] input, int flags) {\n    if (input == null) return \"\";\n    String s = java.util.Base64.getEncoder().encodeToString(input);\n    if ((flags & URL_SAFE) != 0) s = s.replace('+', '-').replace('/', '_');\n    if ((flags & NO_PADDING) != 0) s = s.replace(\"=\", \"\");\n    return s;\n  }\n  public static byte[] decode(String str, int flags) {\n    if (str == null) throw new IllegalArgumentException(\"null\");\n    return java.util.Base64.getDecoder().decode(str);\n  }\n}\n",
        ),
        (
            "android/util/DisplayMetrics.java",
            "package android.util;\npublic class DisplayMetrics { public int widthPixels = 390; public int heightPixels = 844; public float density = 1.0f; }\n",
        ),
        (
            "android/util/TypedValue.java",
            "package android.util;\npublic class TypedValue { public static final int COMPLEX_UNIT_PX = 0; public static final int COMPLEX_UNIT_SP = 2; }\n",
        ),
        (
            "android/content/res/Resources.java",
            "package android.content.res;\nimport android.util.DisplayMetrics;\npublic class Resources { public DisplayMetrics getDisplayMetrics() { return new DisplayMetrics(); } }\n",
        ),
        (
            "android/app/Activity.java",
            "package android.app;\nimport android.content.Context;\nimport android.content.Intent;\nimport android.os.Bundle;\nimport android.view.View;\npublic class Activity extends Context {\n  public static final int RESULT_OK = -1;\n  protected void onCreate(Bundle b) {}\n  protected void onNewIntent(Intent intent) {}\n  public void onBackPressed() {}\n  protected void onDestroy() {}\n  public void setContentView(View v) {}\n  public <T extends View> T findViewById(int id) { return null; }\n  public void onRequestPermissionsResult(int req, String[] perms, int[] results) {}\n  public void startActivityForResult(Intent i, int code) {}\n  public void startActivity(Intent i) {}\n  public void finish() {}\n  public android.window.OnBackInvokedDispatcher getOnBackInvokedDispatcher() { return (p, cb) -> {}; }\n  protected void onActivityResult(int req, int res, Intent data) {}\n}\n",
        ),
        (
            "android/app/Notification.java",
            "package android.app;\nimport android.content.Context;\npublic class Notification {\n  public static class Builder {\n    public Builder(Context c) {}\n    public Builder(Context c, String ch) {}\n    public Builder setSmallIcon(int i) { return this; }\n    public Builder setContentTitle(CharSequence t) { return this; }\n    public Builder setContentText(CharSequence t) { return this; }\n    public Builder setAutoCancel(boolean b) { return this; }\n    public Notification build() { return new Notification(); }\n  }\n}\n",
        ),
        (
            "android/app/NotificationChannel.java",
            "package android.app;\npublic class NotificationChannel { public NotificationChannel(String id, CharSequence name, int imp) {} }\n",
        ),
        (
            "android/app/NotificationManager.java",
            "package android.app;\npublic class NotificationManager {\n  public static final int IMPORTANCE_HIGH = 4;\n  public static int NOTIFY_COUNT = 0;\n  public void createNotificationChannel(NotificationChannel c) {}\n  public void notify(int id, Notification n) { NOTIFY_COUNT++; }\n}\n",
        ),
        (
            "android/media/AudioManager.java",
            "package android.media;\npublic class AudioManager { public static final int STREAM_ALARM = 4; }\n",
        ),
        (
            "android/media/ToneGenerator.java",
            "package android.media;\npublic class ToneGenerator {\n  public static final int TONE_CDMA_ALERT_CALL_GUARD = 1;\n  public static int BEEP_COUNT = 0;\n  public ToneGenerator(int s, int v) {}\n  public boolean startTone(int t, int d) { BEEP_COUNT++; return true; }\n}\n",
        ),
        (
            "android/graphics/Color.java",
            "package android.graphics;\npublic class Color {\n  public static final int WHITE = 0xFFFFFFFF;\n  public static final int BLACK = 0xFF000000;\n  public static final int RED = 0xFFFF0000;\n  public static final int BLUE = 0xFF0000FF;\n  public static final int GRAY = 0xFF888888;\n  public static final int DKGRAY = 0xFF444444;\n  public static final int LTGRAY = 0xFFCCCCCC;\n  public static final int TRANSPARENT = 0;\n  public static int argb(int a, int r, int g, int b) { return (a<<24)|(r<<16)|(g<<8)|b; }\n  public static int parseColor(String s) {\n    if (s == null || !s.startsWith(\"#\")) throw new IllegalArgumentException();\n    return (int) Long.parseLong(s.substring(1), 16);\n  }\n}\n",
        ),
        (
            "android/graphics/Typeface.java",
            "package android.graphics;\npublic class Typeface { public static final int BOLD = 1; }\n",
        ),
        (
            "android/graphics/Paint.java",
            "package android.graphics;\npublic class Paint {\n  public static final int ANTI_ALIAS_FLAG = 1;\n  public enum Style { FILL, STROKE }\n  public enum Cap { ROUND }\n  public enum Join { ROUND }\n  public Paint() {}\n  public Paint(int f) {}\n  public void setStyle(Style s) {}\n  public void setColor(int c) {}\n  public void setStrokeWidth(float w) {}\n  public void setAntiAlias(boolean b) {}\n  public void setStrokeCap(Cap c) {}\n  public void setStrokeJoin(Join j) {}\n  public void setTextSize(float s) {}\n}\n",
        ),
        (
            "android/graphics/RectF.java",
            "package android.graphics;\npublic class RectF { public RectF() {} public RectF(float l, float t, float r, float b) {} public void set(float l, float t, float r, float b) {} }\n",
        ),
        (
            "android/graphics/Path.java",
            "package android.graphics;\npublic class Path { public void reset() {} public void moveTo(float x, float y) {} public void lineTo(float x, float y) {} public void cubicTo(float x1, float y1, float x2, float y2, float x3, float y3) {} public void quadTo(float x1, float y1, float x2, float y2) {} public void close() {} }\n",
        ),
        (
            "android/graphics/Canvas.java",
            "package android.graphics;\npublic class Canvas { public void drawColor(int c) {} public void drawRect(float l, float t, float r, float b, Paint p) {} public void drawRoundRect(RectF r, float rx, float ry, Paint p) {} public void drawCircle(float x, float y, float r, Paint p) {} public void drawArc(RectF r, float s, float sw, boolean u, Paint p) {} public void drawLine(float x1, float y1, float x2, float y2, Paint p) {} public void drawPath(Path path, Paint p) {} public void drawText(String t, float x, float y, Paint p) {} public void save() {} public void restore() {} public void scale(float x, float y) {} }\n",
        ),
        (
            "android/graphics/Bitmap.java",
            "package android.graphics;\npublic class Bitmap { public int getByteCount() { return 1024; } public boolean isRecycled() { return false; } }\n",
        ),
        (
            "android/graphics/Outline.java",
            "package android.graphics;\npublic class Outline { public void setRoundRect(int left, int top, int right, int bottom, float radius) {} }\n",
        ),
        (
            "android/graphics/BitmapFactory.java",
            "package android.graphics;\nimport java.io.InputStream;\npublic class BitmapFactory {\n  public static class Options { public boolean inJustDecodeBounds; public int outWidth; public int outHeight; public int inSampleSize = 1; }\n  public static Bitmap decodeStream(InputStream is) { return null; }\n  public static Bitmap decodeFile(String path, Options opts) { return null; }\n  public static Bitmap decodeByteArray(byte[] data, int offset, int length, Options opts) { return null; }\n}\n",
        ),
        (
            "android/graphics/drawable/Drawable.java",
            "package android.graphics.drawable;\npublic class Drawable {}\n",
        ),
        (
            "android/graphics/drawable/GradientDrawable.java",
            "package android.graphics.drawable;\npublic class GradientDrawable extends Drawable {\n  public enum Orientation { LEFT_RIGHT, TOP_BOTTOM, TL_BR }\n  public GradientDrawable() {}\n  public GradientDrawable(Orientation o, int[] colors) {}\n  public void setColor(int c) {}\n  public void setCornerRadius(float r) {}\n  public void setStroke(int w, int c) {}\n}\n",
        ),
        (
            "android/text/Editable.java",
            "package android.text;\npublic interface Editable extends CharSequence {}\n",
        ),
        (
            "android/text/InputType.java",
            "package android.text;\npublic class InputType { public static final int TYPE_CLASS_TEXT = 1; public static final int TYPE_TEXT_FLAG_MULTI_LINE = 2; public static final int TYPE_TEXT_VARIATION_PASSWORD = 4; public static final int TYPE_TEXT_VARIATION_EMAIL_ADDRESS = 8; public static final int TYPE_CLASS_NUMBER = 16; public static final int TYPE_NUMBER_FLAG_DECIMAL = 32; public static final int TYPE_NUMBER_FLAG_SIGNED = 64; }\n",
        ),
        (
            "android/text/TextUtils.java",
            "package android.text;\npublic class TextUtils { public enum TruncateAt { END } }\n",
        ),
        (
            "android/text/TextWatcher.java",
            "package android.text;\npublic interface TextWatcher { void beforeTextChanged(CharSequence s, int a, int b, int c); void onTextChanged(CharSequence s, int a, int b, int c); void afterTextChanged(Editable s); }\n",
        ),
        (
            "android/view/Gravity.java",
            "package android.view;\npublic class Gravity { public static final int CENTER = 1; public static final int CENTER_VERTICAL = 2; public static final int CENTER_HORIZONTAL = 1; public static final int START = 4; public static final int TOP = 8; public static final int BOTTOM = 80; public static final int END = 8388613; }\n",
        ),
        (
            "android/view/MotionEvent.java",
            "package android.view;\npublic class MotionEvent { public static final int ACTION_DOWN = 0; public static final int ACTION_UP = 1; public static final int ACTION_CANCEL = 3; public static final int ACTION_MOVE = 2; public static final int ACTION_HOVER_MOVE = 7; public int getAction() { return 0; } public int getActionMasked() { return 0; } public float getX() { return 0; } public float getY() { return 0; } }\n",
        ),
        (
            "android/view/View.java",
            "package android.view;\nimport android.content.Context;\nimport android.graphics.Canvas;\nimport android.graphics.drawable.Drawable;\npublic class View {\n  public static final int VISIBLE = 0;\n  public static final int INVISIBLE = 4;\n  public static final int GONE = 8;\n  private int vis = VISIBLE;\n  private float tx = 0f;\n  private Object tag = null;\n  private ViewGroup.LayoutParams lp = new ViewGroup.LayoutParams(0, 0);\n  public interface OnClickListener { void onClick(View v); }\n  public interface OnTouchListener { boolean onTouch(View v, MotionEvent e); }\n  public interface OnFocusChangeListener { void onFocusChange(View v, boolean hasFocus); }\n  public interface OnApplyWindowInsetsListener { WindowInsets onApplyWindowInsets(View v, WindowInsets insets); }\n  public interface OnLayoutChangeListener { void onLayoutChange(View v, int l, int t, int r, int b, int ol, int ot, int or2, int ob); }\n  public View(Context c) {}\n  public void setVisibility(int v) { vis = v; }\n  public int getVisibility() { return vis; }\n  public void setTag(Object t) { tag = t; }\n  public Object getTag() { return tag; }\n  public void setBackgroundColor(int c) {}\n  public void setBackground(Drawable d) {}\n  public void setPadding(int l, int t, int r, int b) {}\n  public void setClickable(boolean b) {}\n  public void setFocusable(boolean b) {}\n  public void bringToFront() {}\n  private boolean enabled = true;\n  public void setEnabled(boolean b) { enabled = b; }\n  public boolean isEnabled() { return enabled; }\n  public void setAlpha(float a) {}\n  public void setClipToOutline(boolean b) {} public void setOutlineProvider(ViewOutlineProvider provider) {}\n  public void setElevation(float e) {}\n  public void setStateListAnimator(Object o) {}\n  public void setOnClickListener(OnClickListener l) {}\n  public void setOnTouchListener(OnTouchListener l) {}\n  public void setOnFocusChangeListener(OnFocusChangeListener l) {}\n  public void setOnApplyWindowInsetsListener(OnApplyWindowInsetsListener l) {}\n  public void addOnLayoutChangeListener(OnLayoutChangeListener l) {}\n  public void setLayoutParams(ViewGroup.LayoutParams p) { lp = p; }\n  public ViewGroup.LayoutParams getLayoutParams() { return lp; }\n  public void invalidate() {}\n  public Drawable getBackground() { return null; }\n  public ViewPropertyAnimator animate() { return new ViewPropertyAnimator(this); }\n  public void setTranslationX(float v) { tx = v; }\n  public float getTranslationX() { return tx; }\n  public void setTranslationY(float v) {}\n  public float getTranslationY() { return 0f; }\n  public ViewParent getParent() { return null; }\n  public int getWidth() { return 100; }\n  public int getHeight() { return 100; }\n  public void setMinimumHeight(int h) {}\n  public void setMinimumWidth(int w) {}\n  public static final int NO_ID = -1;\n  private int id = -1;\n  public static int generateViewId() { return 1; }\n  public int getId() { return id; }\n  public void setId(int i) { id = i; }\n  public void setContentDescription(CharSequence d) {}\n  public void setAccessibilityHeading(boolean b) {}\n  public void setLabelFor(int i) {}\n  public boolean post(Runnable r) { r.run(); return true; }\n  protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {}\n  protected final void setMeasuredDimension(int measuredWidth, int measuredHeight) {}\n  public static int resolveSize(int size, int measureSpec) { return size; }\n  protected void onDraw(Canvas c) {}\n  public boolean onTouchEvent(MotionEvent e) { return false; }\n  public boolean onHoverEvent(MotionEvent e) { return false; }\n}\n",
        ),
        (
            "android/view/ViewParent.java",
            "package android.view;\npublic interface ViewParent { void requestDisallowInterceptTouchEvent(boolean b); }\n",
        ),
        (
            "android/view/ViewOutlineProvider.java",
            "package android.view;\nimport android.graphics.Outline;\npublic abstract class ViewOutlineProvider { public abstract void getOutline(View view, Outline outline); }\n",
        ),
        (
            "android/view/ViewPropertyAnimator.java",
            "package android.view;\npublic class ViewPropertyAnimator { private final View v; ViewPropertyAnimator(View v) { this.v = v; } public ViewPropertyAnimator translationX(float x) { v.setTranslationX(x); return this; } public ViewPropertyAnimator setDuration(long d) { return this; } public void start() {} public void cancel() {} }\n",
        ),
        (
            "android/view/ViewGroup.java",
            "package android.view;\nimport android.content.Context;\npublic class ViewGroup extends View {\n  public static class LayoutParams { public static final int MATCH_PARENT = -1; public static final int WRAP_CONTENT = -2; public int width; public int height; public LayoutParams(int w, int h) { width = w; height = h; } }\n  public ViewGroup(Context c) { super(c); }\n  public boolean onInterceptTouchEvent(MotionEvent e) { return false; }\n  public void addView(View v) {}\n  public void addView(View v, int index) {}\n  public void addView(View v, LayoutParams lp) {}\n  public void addView(View v, int index, LayoutParams lp) {}\n  public void removeView(View v) {}\n  public void removeViewAt(int index) {}\n  public int getChildCount() { return 0; }\n  public int indexOfChild(View v) { return -1; }\n  public void removeAllViews() {}\n  public void setClipChildren(boolean b) {}\n  public void setClipToPadding(boolean b) {}\n}\n",
        ),
        (
            "android/widget/FrameLayout.java",
            "package android.widget;\nimport android.content.Context;\nimport android.view.ViewGroup;\npublic class FrameLayout extends ViewGroup {\n  public static class LayoutParams extends ViewGroup.LayoutParams { public int leftMargin; public int topMargin; public LayoutParams(int w, int h) { super(w, h); } public LayoutParams(int w, int h, int gravity) { super(w, h); } }\n  public FrameLayout(Context c) { super(c); }\n}\n",
        ),
        (
            "android/widget/LinearLayout.java",
            "package android.widget;\nimport android.content.Context;\nimport android.view.ViewGroup;\npublic class LinearLayout extends ViewGroup {\n  public static final int HORIZONTAL = 0; public static final int VERTICAL = 1;\n  private int orientation = HORIZONTAL;\n  public static class LayoutParams extends ViewGroup.LayoutParams { public int leftMargin, rightMargin, topMargin, bottomMargin; public float weight; public LayoutParams(int w, int h) { super(w, h); } public LayoutParams(int w, int h, float wt) { super(w, h); weight = wt; } }\n  public LinearLayout(Context c) { super(c); }\n  public void setOrientation(int o) { orientation = o; }\n  public int getOrientation() { return orientation; }\n  public void setGravity(int g) {}\n}\n",
        ),
        (
            "android/widget/ScrollView.java",
            "package android.widget;\nimport android.content.Context;\npublic class ScrollView extends FrameLayout { public ScrollView(Context c) { super(c); } public void setFillViewport(boolean b) {} }\n",
        ),
        (
            "android/widget/TextView.java",
            "package android.widget;\nimport android.content.Context;\nimport android.graphics.Typeface;\nimport android.text.TextUtils;\nimport android.text.TextWatcher;\nimport android.view.View;\npublic class TextView extends View {\n  private String text = \"\";\n  public TextView(Context c) { super(c); }\n  public void setText(CharSequence t) { text = t == null ? \"\" : t.toString(); }\n  public CharSequence getText() { return text; }\n  public void setHint(CharSequence h) {}\n  public void setTextSize(int unit, float sz) {}\n  public void setTextColor(int c) {}\n  public void setHintTextColor(int c) {}\n  public void setTypeface(Typeface tf, int style) {}\n  public void setGravity(int g) {}\n  public void setSingleLine(boolean b) {}\n  public void setMaxLines(int n) {}\n  public void setMinWidth(int w) {}\n  public void setMaxWidth(int w) {}\n  public void setEllipsize(TextUtils.TruncateAt t) {}\n  public void setInputType(int t) {}\n  public void setAllCaps(boolean b) {}\n  public void addTextChangedListener(TextWatcher w) {}\n}\n",
        ),
        (
            "android/widget/Button.java",
            "package android.widget;\nimport android.content.Context;\npublic class Button extends TextView { public Button(Context c) { super(c); } }\n",
        ),
        (
            "android/widget/EditText.java",
            "package android.widget;\nimport android.content.Context;\npublic class EditText extends TextView { public EditText(Context c) { super(c); } }\n",
        ),
        (
            "android/widget/CompoundButton.java",
            "package android.widget;\nimport android.content.Context;\npublic class CompoundButton extends Button {\n  public interface OnCheckedChangeListener { void onCheckedChanged(CompoundButton b, boolean checked); }\n  private boolean checked;\n  public CompoundButton(Context c) { super(c); }\n  public void setChecked(boolean b) { checked = b; }\n  public boolean isChecked() { return checked; }\n  public void setOnCheckedChangeListener(OnCheckedChangeListener l) {}\n}\n",
        ),
        (
            "android/widget/Switch.java",
            "package android.widget;\nimport android.content.Context;\npublic class Switch extends CompoundButton { public Switch(Context c) { super(c); } }\n",
        ),
        (
            "android/widget/ImageView.java",
            "package android.widget;\nimport android.content.Context;\nimport android.graphics.Bitmap;\nimport android.view.View;\npublic class ImageView extends View {\n  public enum ScaleType { FIT_CENTER, CENTER_CROP }\n  public ImageView(Context c) { super(c); }\n  public void setScaleType(ScaleType s) {}\n  public void setImageBitmap(Bitmap b) {}\n}\n",
        ),
        (
            "android/content/DialogInterface.java",
            "package android.content;\npublic interface DialogInterface {\n  int BUTTON_POSITIVE = -1;\n  int BUTTON_NEGATIVE = -2;\n  int BUTTON_NEUTRAL = -3;\n  interface OnClickListener { void onClick(DialogInterface dialog, int which); }\n  void dismiss();\n  void cancel();\n}\n",
        ),
        (
            "android/widget/DatePicker.java",
            "package android.widget;\nimport android.content.Context;\nimport android.view.View;\npublic class DatePicker extends View {\n  public DatePicker(Context c) { super(c); }\n  public void setMinDate(long minDate) {}\n  public void setMaxDate(long maxDate) {}\n  public void setFirstDayOfWeek(int firstDayOfWeek) {}\n}\n",
        ),
        (
            "android/app/AlertDialog.java",
            "package android.app;\nimport android.content.Context;\nimport android.content.DialogInterface;\nimport android.view.View;\npublic class AlertDialog implements DialogInterface {\n  public static final int THEME_DEVICE_DEFAULT_DARK = 4;\n  public static final int THEME_DEVICE_DEFAULT_LIGHT = 5;\n  public static class Builder {\n    public Builder(Context c) {}\n    public Builder setView(View v) { return this; }\n    public Builder setNegativeButton(CharSequence text, Object l) { return this; }\n    public AlertDialog create() { return new AlertDialog(); }\n  }\n  public void setButton(int whichButton, CharSequence text, DialogInterface.OnClickListener listener) {}\n  public void show() {}\n  public void dismiss() {}\n  public void cancel() {}\n}\n",
        ),
        (
            "android/app/DatePickerDialog.java",
            "package android.app;\nimport android.content.Context;\nimport android.content.DialogInterface;\nimport android.widget.DatePicker;\npublic class DatePickerDialog extends AlertDialog implements DialogInterface.OnClickListener {\n  public interface OnDateSetListener { void onDateSet(DatePicker view, int year, int month, int dayOfMonth); }\n  private final DatePicker picker;\n  public DatePickerDialog(Context c, int themeResId, OnDateSetListener l, int y, int m, int d) { this.picker = new DatePicker(c); }\n  public DatePicker getDatePicker() { return picker; }\n  @Override public void onClick(DialogInterface dialog, int which) {}\n}\n",
        ),
        (
            "android/widget/AdapterView.java",
            "package android.widget;\nimport android.content.Context;\nimport android.view.View;\npublic class AdapterView<T> extends View {\n  public interface OnItemSelectedListener { void onItemSelected(AdapterView<?> p, View v, int pos, long id); void onNothingSelected(AdapterView<?> p); }\n  public interface OnItemClickListener { void onItemClick(AdapterView<?> p, View v, int pos, long id); }\n  public AdapterView(Context c) { super(c); }\n}\n",
        ),
        (
            "android/widget/ArrayAdapter.java",
            "package android.widget;\nimport android.content.Context;\nimport java.util.List;\npublic class ArrayAdapter<T> { private final Context ctx; public ArrayAdapter(Context c, int res, List<T> items) { this.ctx = c; } public void setDropDownViewResource(int res) {} public android.view.View getView(int position, android.view.View convertView, android.view.ViewGroup parent) { return new TextView(ctx); } public android.view.View getDropDownView(int position, android.view.View convertView, android.view.ViewGroup parent) { return new TextView(ctx); } public void notifyDataSetChanged() {} }\n",
        ),
        (
            "android/widget/ListView.java",
            "package android.widget;\nimport android.content.Context;\npublic class ListView extends AdapterView<Object> {\n  public ListView(Context c) { super(c); }\n  public void setAdapter(ArrayAdapter<?> a) {}\n  public void setOnItemClickListener(OnItemClickListener l) {}\n}\n",
        ),
        (
            "android/widget/Spinner.java",
            "package android.widget;\nimport android.content.Context;\npublic class Spinner extends AdapterView<Object> {\n  private int sel = 0;\n  public Spinner(Context c) { super(c); }\n  public void setAdapter(ArrayAdapter<?> a) {}\n  public void setSelection(int pos, boolean anim) { sel = pos; }\n  public int getSelectedItemPosition() { return sel; }\n  public void setOnItemSelectedListener(OnItemSelectedListener l) {}\n}\n",
        ),
        (
            "android/widget/Toast.java",
            "package android.widget;\nimport android.content.Context;\nimport java.util.*;\npublic class Toast {\n  public static final int LENGTH_SHORT = 0; public static final int LENGTH_LONG = 1;\n  public static final List<String> RECORDED = new ArrayList<>();\n  private final String msg;\n  private Toast(String m) { this.msg = m; }\n  public static Toast makeText(Context c, CharSequence m, int d) { return new Toast(m == null ? \"\" : m.toString()); }\n  public void show() { RECORDED.add(msg); }\n}\n",
        ),
        (
            "android/database/Cursor.java",
            "package android.database;\npublic interface Cursor {\n  int FIELD_TYPE_INTEGER = 1; int FIELD_TYPE_FLOAT = 2; int FIELD_TYPE_STRING = 3;\n  String[] getColumnNames(); boolean moveToNext(); int getType(int i); long getLong(int i); double getDouble(int i); String getString(int i); void close();\n}\n",
        ),
        (
            "android/database/sqlite/SQLiteStatement.java",
            "package android.database.sqlite;\npublic class SQLiteStatement {\n  public void bindNull(int i) {} public void bindLong(int i, long v) {} public void bindDouble(int i, double v) {} public void bindString(int i, String v) {}\n  public int executeUpdateDelete() { return 0; } public void close() {}\n}\n",
        ),
        (
            "android/database/sqlite/SQLiteDatabase.java",
            "package android.database.sqlite;\nimport android.database.Cursor;\nimport java.io.File;\npublic class SQLiteDatabase {\n  public static SQLiteDatabase create(Object f) { return new SQLiteDatabase(); }\n  public static SQLiteDatabase openOrCreateDatabase(File f, Object fac) { return new SQLiteDatabase(); }\n  public boolean isOpen() { return true; } public void close() {}\n  public void beginTransaction() {} public void setTransactionSuccessful() {} public void endTransaction() {} public boolean inTransaction() { return false; }\n  public void execSQL(String s) {} public SQLiteStatement compileStatement(String s) { return new SQLiteStatement(); }\n  public Cursor rawQuery(String s, String[] a) { return null; }\n}\n",
        ),
        (
            "android/graphics/Insets.java",
            "package android.graphics;\npublic class Insets { public int left = 0, top = 0, right = 0, bottom = 0; }\n",
        ),
        (
            "android/view/WindowInsets.java",
            "package android.view;\nimport android.graphics.Insets;\npublic class WindowInsets {\n  public static final class Type { public static int systemBars() { return 1; } public static int displayCutout() { return 2; } }\n  public Insets getInsets(int mask) { return new Insets(); }\n  public int getSystemWindowInsetLeft() { return 0; }\n  public int getSystemWindowInsetTop() { return 0; }\n  public int getSystemWindowInsetRight() { return 0; }\n  public int getSystemWindowInsetBottom() { return 0; }\n}\n",
        ),
        (
            "android/widget/ProgressBar.java",
            "package android.widget;\nimport android.content.Context;\nimport android.view.View;\npublic class ProgressBar extends View { public ProgressBar(Context c) { super(c); } }\n",
        ),
        (
            "android/util/Log.java",
            "package android.util;\npublic class Log { public static int e(String tag, String msg, Throwable tr) { return 0; } public static int e(String tag, String msg) { return 0; } public static int d(String tag, String msg) { return 0; } }\n",
        ),
        (
            "android/R.java",
            "package android;\npublic final class R {\n  public static final class layout { public static final int simple_spinner_item = 1; public static final int simple_spinner_dropdown_item = 2; public static final int simple_list_item_1 = 3; }\n  public static final class id { public static final int content = 16908290; }\n  public static final class drawable { public static final int ic_dialog_info = 1; }\n}\n",
        ),
    ];

    for (rel, code) in shims {
        write_java_file(src_dir, rel, code)?;
    }

    // 3. ConformanceRunner in com.aion.app driving MainActivity directly via reflection
    write_java_file(
        src_dir,
        "com/aion/app/ConformanceRunner.java",
        r#"package com.aion.app;

import android.app.NotificationManager;
import android.media.ToneGenerator;
import android.widget.Toast;
import org.json.*;

import java.lang.reflect.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

public class ConformanceRunner {
    @SuppressWarnings("unchecked")
    public static void main(String[] args) throws Exception {
        String manifestText = new String(Files.readAllBytes(Paths.get(args[0])), StandardCharsets.UTF_8);
        JSONArray manifest = new JSONArray(manifestText);
        JSONObject allResults = new JSONObject();

        Method mApplyBundle = MainActivity.class.getDeclaredMethod("applyBundle", JSONObject.class, boolean.class, boolean.class);
        mApplyBundle.setAccessible(true);
        Method mRunNodeEvent = MainActivity.class.getDeclaredMethod("runNodeEvent", JSONObject.class, String.class, Object.class, int.class);
        mRunNodeEvent.setAccessible(true);
        Method mRecompute = MainActivity.class.getDeclaredMethod("recomputeComputedSignals");
        mRecompute.setAccessible(true);
        Method mNavigateTo = MainActivity.class.getDeclaredMethod("navigateTo", String.class);
        mNavigateTo.setAccessible(true);
        Method mCoerceObj = MainActivity.class.getDeclaredMethod("coerceSignalObj", String.class, Object.class);
        mCoerceObj.setAccessible(true);
        Method mGetUiString = MainActivity.class.getDeclaredMethod("getUiString", JSONArray.class, String.class, int.class, String.class);
        mGetUiString.setAccessible(true);
        Method mIsVisible = MainActivity.class.getDeclaredMethod("isNodeVisible", String.class);
        mIsVisible.setAccessible(true);
        Method mResolveColor = MainActivity.class.getDeclaredMethod("resolveColor", String.class, String.class);
        mResolveColor.setAccessible(true);

        Field fSignals = MainActivity.class.getDeclaredField("signals");
        fSignals.setAccessible(true);
        Field fPersisted = MainActivity.class.getDeclaredField("persistedSignals");
        fPersisted.setAccessible(true);
        Field fNodeMap = MainActivity.class.getDeclaredField("nodeMap");
        fNodeMap.setAccessible(true);
        Field fActiveScreens = MainActivity.class.getDeclaredField("activeScreens");
        fActiveScreens.setAccessible(true);

        for (int i = 0; i < manifest.length(); i++) {
            JSONObject item = manifest.getJSONObject(i);
            String name = item.getString("name");
            String bundleText = new String(Files.readAllBytes(Paths.get(item.getString("bundle_path"))), StandardCharsets.UTF_8);
            JSONObject bundle = new JSONObject(bundleText);
            JSONArray steps = item.optJSONArray("steps");
            if (steps == null) steps = new JSONArray();

            Toast.RECORDED.clear();
            ToneGenerator.BEEP_COUNT = 0;
            NotificationManager.NOTIFY_COUNT = 0;

            MainActivity act = new MainActivity();
            mApplyBundle.invoke(act, bundle, false, true);

            Map<String, Object> signals = (Map<String, Object>) fSignals.get(act);
            Map<String, JSONObject> nodeMap = (Map<String, JSONObject>) fNodeMap.get(act);
            Map<String, String> activeScreens = (Map<String, String>) fActiveScreens.get(act);
            JSONArray nodes = bundle.getJSONObject("program").getJSONArray("nodes");

            // Avoid double-running @init if scenario explicitly starts with {"event":"init"}
            boolean bootedWithInit = true;

            for (int si = 0; si < steps.length(); si++) {
                JSONObject step = steps.getJSONObject(si);
                Object itemCtx = step.opt("item");
                int idxCtx = step.has("index") ? (int) step.optLong("index", -1) : -1;
                if (itemCtx == null && (step.has("x") || step.has("y"))) {
                    JSONObject pt = new JSONObject();
                    pt.put("x", step.optDouble("x", 0));
                    pt.put("y", step.optDouble("y", 0));
                    itemCtx = pt;
                    idxCtx = 0;
                }
                if ("init".equals(step.optString("event", ""))) {
                    if (bootedWithInit && si == 0) {
                        bootedWithInit = false;
                        continue;
                    }
                    for (int ni = 0; ni < nodes.length(); ni++) {
                        JSONObject k = nodes.getJSONObject(ni).getJSONObject("kind");
                        if ("ui".equals(k.optString("node_type"))) {
                            mRunNodeEvent.invoke(act, k, "init", null, -1);
                        }
                    }
                } else if (step.has("event") && step.has("node")) {
                    JSONObject ui = nodeMap.get(step.getString("node"));
                    if (ui != null) mRunNodeEvent.invoke(act, ui, step.getString("event"), itemCtx, idxCtx);
                } else if (step.has("tap")) {
                    JSONObject ui = nodeMap.get(step.getString("tap"));
                    if (ui != null) mRunNodeEvent.invoke(act, ui, "tap", itemCtx, idxCtx);
                } else if (step.has("drag")) {
                    JSONObject ui = nodeMap.get(step.getString("drag"));
                    if (ui != null) mRunNodeEvent.invoke(act, ui, "drag", itemCtx, idxCtx);
                } else if (step.has("change")) {
                    JSONObject ui = nodeMap.get(step.getString("change"));
                    if (ui != null) {
                        String bound = (String) mGetUiString.invoke(act, ui.optJSONArray("args"), "bind", 4, null);
                        if (bound != null) {
                            signals.put(bound, mCoerceObj.invoke(act, bound, step.opt("value")));
                            mRecompute.invoke(act);
                        }
                        mRunNodeEvent.invoke(act, ui, "change", itemCtx, idxCtx);
                    }
                } else if (step.has("tick")) {
                    int ticks = (int) step.optLong("tick", 1);
                    String evName = step.optString("event", "tick");
                    for (int t = 0; t < ticks; t++) {
                        for (int ni = 0; ni < nodes.length(); ni++) {
                            JSONObject k = nodes.getJSONObject(ni).getJSONObject("kind");
                            if ("ui".equals(k.optString("node_type"))) {
                                mRunNodeEvent.invoke(act, k, evName, null, -1);
                            }
                        }
                    }
                } else if (step.has("run")) {
                    JSONObject actNode = nodeMap.get(step.getString("run"));
                    if (actNode != null && "action".equals(actNode.optString("node_type"))) {
                        JSONObject synth = new JSONObject();
                        synth.put("node_type", "ui");
                        JSONObject block = new JSONObject();
                        block.put("action_kind", "block");
                        block.put("actions", actNode.optJSONArray("actions"));
                        JSONObject ev = new JSONObject();
                        ev.put("event", "run");
                        ev.put("action", block);
                        JSONArray evs = new JSONArray();
                        evs.put(ev);
                        synth.put("events", evs);
                        mRunNodeEvent.invoke(act, synth, "run", null, -1);
                    }
                } else if (step.has("set")) {
                    String sigId = step.getString("set");
                    signals.put(sigId, mCoerceObj.invoke(act, sigId, step.opt("value")));
                    mRecompute.invoke(act);
                } else if (step.has("nav")) {
                    mNavigateTo.invoke(act, step.getString("nav"));
                }
            }

            mRecompute.invoke(act);

            JSONObject sigOut = new JSONObject();
            for (Map.Entry<String, Object> e : signals.entrySet()) {
                sigOut.put(e.getKey(), e.getValue());
            }
            JSONArray toastOut = new JSONArray();
            for (String t : Toast.RECORDED) toastOut.put(t);

            String activeRoute = null;
            for (String r : activeScreens.values()) { activeRoute = r; break; }

            JSONObject visOut = new JSONObject();
            JSONArray visReq = item.optJSONArray("visible");
            if (visReq != null) {
                for (int vi = 0; vi < visReq.length(); vi++) {
                    String vid = visReq.getString(vi);
                    visOut.put(vid, (Boolean) mIsVisible.invoke(act, vid));
                }
            }
            JSONObject colOut = new JSONObject();
            JSONArray colReq = item.optJSONArray("colors");
            if (colReq != null) {
                for (int ci = 0; ci < colReq.length(); ci++) {
                    String cid = colReq.getString(ci);
                    colOut.put(cid, (String) mResolveColor.invoke(act, cid, ""));
                }
            }

            JSONArray persistedOut = new JSONArray();
            Set<String> persistedSet = (Set<String>) fPersisted.get(act);
            List<String> sortedPersisted = new ArrayList<>(persistedSet);
            Collections.sort(sortedPersisted);
            for (String pid : sortedPersisted) persistedOut.put(pid);

            JSONObject res = new JSONObject();
            res.put("signals", sigOut);
            res.put("persisted_signals", persistedOut);
            res.put("active_route", activeRoute);
            res.put("toasts", toastOut);
            res.put("beeps", ToneGenerator.BEEP_COUNT);
            res.put("notifications_count", NotificationManager.NOTIFY_COUNT);
            res.put("visible", visOut);
            res.put("colors", colOut);
            allResults.put(name, res);
        }

        System.out.println(allResults.toString());
        System.exit(0);
    }
}
"#,
    )?;
    Ok(())
}

// ============================================================================
// 3. iOS Swift Conformance Driver (compiles & runs actual AionStore from AionApp.swift)
// ============================================================================

fn run_ios_batch(
    scenarios: &[&ConformanceScenario],
    programs: &[aion_ast::Program],
    work_dir: &Path,
    swiftc_bin: &Path,
) -> Result<BTreeMap<String, RuntimeOutcome>, String> {
    let ios_dir = work_dir.join("ios");
    let cache_dir = ios_dir.join("module_cache");
    fs::create_dir_all(&cache_dir).map_err(|e| e.to_string())?;

    let mut swift_store_code: Option<String> = None;
    let mut manifest = Vec::new();

    for (sc, prog) in scenarios.iter().zip(programs.iter()) {
        if !sc.targets.contains(&RuntimeTarget::Ios) {
            continue;
        }
        let sc_out = ios_dir.join("proj").join(sc.name);
        crate::ios::build_ios_app(
            prog,
            &crate::ios::IosBuildOptions {
                out_dir: sc_out.clone(),
                generate_only: true,
                ..Default::default()
            },
        )?;
        if swift_store_code.is_none() {
            let app_swift =
                fs::read_to_string(sc_out.join("AionApp/AionApp.swift")).map_err(|e| e.to_string())?;
            swift_store_code = Some(extract_ios_store_for_macos(&app_swift)?);
        }
        let bundle_path = sc_out.join("AionApp/aion_bundle.json");
        manifest.push(json!({
            "name": sc.name,
            "bundle_path": bundle_path.to_string_lossy(),
            "steps": sc.steps,
            "visible": sc.assert_visible.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
            "colors": sc.assert_colors.iter().map(|(k, _)| *k).collect::<Vec<_>>()
        }));
    }

    let Some(store_code) = swift_store_code else {
        return Ok(BTreeMap::new());
    };

    let manifest_path = ios_dir.join("manifest.json");
    fs::write(&manifest_path, serde_json::to_string(&manifest).unwrap())
        .map_err(|e| e.to_string())?;

    let runner_swift = format!("{store_code}\n{IOS_CONFORMANCE_MAIN}");
    let runner_swift_path = ios_dir.join("ConformanceRunner.swift");
    fs::write(&runner_swift_path, runner_swift).map_err(|e| e.to_string())?;

    let bin_path = ios_dir.join("aion_ios_conformance");
    let compile_out = Command::new(swiftc_bin)
        .arg("-Onone")
        .arg("-swift-version")
        .arg("5")
        .arg("-module-cache-path")
        .arg(&cache_dir)
        .arg(&runner_swift_path)
        .arg("-o")
        .arg(&bin_path)
        .output()
        .map_err(|e| format!("failed to run swiftc: {e}"))?;
    if !compile_out.status.success() {
        return Err(format!(
            "iOS Swift conformance compile failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&compile_out.stdout),
            String::from_utf8_lossy(&compile_out.stderr)
        ));
    }

    let run_out = Command::new(&bin_path)
        .arg(&manifest_path)
        .output()
        .map_err(|e| format!("failed to run iOS conformance binary: {e}"))?;
    if !run_out.status.success() {
        return Err(format!(
            "iOS Swift conformance runner failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&run_out.stdout),
            String::from_utf8_lossy(&run_out.stderr)
        ));
    }

    let stdout = String::from_utf8_lossy(&run_out.stdout);
    let json_line = stdout
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))
        .ok_or_else(|| format!("iOS Swift runner produced no JSON output: {stdout}"))?;
    let parsed: Value = serde_json::from_str(json_line)
        .map_err(|e| format!("iOS Swift runner invalid JSON: {e}\nraw: {json_line}"))?;

    let mut out = BTreeMap::new();
    if let Some(obj) = parsed.as_object() {
        for (k, v) in obj {
            out.insert(k.clone(), parse_driver_outcome(v));
        }
    }
    Ok(out)
}

fn extract_ios_store_for_macos(app_swift: &str) -> Result<String, String> {
    // Keep the exact AionStore & AionBox & AionNotificationDelegate classes from AionApp.swift;
    // cut right before the SwiftUI View structs (AionStageView) so it compiles natively on macOS.
    let end_idx = app_swift
        .find("struct AionStageView:")
        .ok_or_else(|| "AionApp.swift missing AionStageView".to_string())?;
    let head = &app_swift[..end_idx];
    let store_start = head
        .find("struct AionBox")
        .ok_or_else(|| "AionApp.swift missing AionBox".to_string())?;
    let store_body = &head[store_start..];
    Ok(format!(
        r#"import Foundation
import SwiftUI
import Combine
import AudioToolbox
import UserNotifications
import SQLite3

final class UINotificationFeedbackGenerator {{
    enum FeedbackType {{ case warning }}
    func notificationOccurred(_ t: FeedbackType) {{}}
}}
final class UIPasteboard {{
    static let general = UIPasteboard()
    var string: String? = nil
}}
final class UIImage: NSObject {{
    init?(data: Data) {{ super.init() }}
}}
final class UIScreen {{
    static let main = UIScreen()
    let bounds = CGRect(x: 0, y: 0, width: 390, height: 844)
}}
final class AionNotificationDelegate: NSObject, UNUserNotificationCenterDelegate {{
    static let shared = AionNotificationDelegate()
}}

{store_body}
"#
    ))
}

const IOS_CONFORMANCE_MAIN: &str = r#"
func sanitizeForJson(_ v: Any) -> Any {
    if v is NSNull { return NSNull() }
    if let n = v as? NSNumber { return n }
    if let s = v as? String { return s }
    if let b = v as? Bool { return b }
    if let arr = v as? [Any] { return arr.map { sanitizeForJson($0) } }
    if let dict = v as? [String: Any] {
        var out: [String: Any] = [:]
        for (k, val) in dict { out[k] = sanitizeForJson(val) }
        return out
    }
    return "\(v)"
}

let args = CommandLine.arguments
guard args.count >= 2,
      let manifestData = try? Data(contentsOf: URL(fileURLWithPath: args[1])),
      let manifest = try? JSONSerialization.jsonObject(with: manifestData) as? [[String: Any]] else {
    fputs("Failed to read iOS conformance manifest\n", stderr)
    exit(1)
}

var allResults: [String: Any] = [:]

for item in manifest {
    guard let name = item["name"] as? String,
          let bundlePath = item["bundle_path"] as? String,
          let bundleData = try? Data(contentsOf: URL(fileURLWithPath: bundlePath)),
          let bundleRoot = try? JSONSerialization.jsonObject(with: bundleData) as? [String: Any] else {
        continue
    }
    let store = AionStore(bundleData: bundleData)
    let steps = (item["steps"] as? [[String: Any]]) ?? []
    let nodes = ((bundleRoot["program"] as? [String: Any])?["nodes"] as? [[String: Any]]) ?? []
    var bootedWithInit = true

    for (si, step) in steps.enumerated() {
        var itemCtx: Any? = step["item"]
        var idxCtx: Int? = (step["index"] as? NSNumber)?.intValue
        if itemCtx == nil && (step["x"] != nil || step["y"] != nil) {
            itemCtx = [
                "x": (step["x"] as? NSNumber)?.doubleValue ?? 0.0,
                "y": (step["y"] as? NSNumber)?.doubleValue ?? 0.0
            ]
            idxCtx = 0
        }
        if let evName = step["event"] as? String, evName == "init" {
            if bootedWithInit && si == 0 {
                bootedWithInit = false
                continue
            }
            for n in nodes {
                if let k = n["kind"] as? [String: Any], (k["node_type"] as? String) == "ui" {
                    store.runNodeEvent(k, eventName: "init", item: nil, index: nil)
                }
            }
        } else if let evName = step["event"] as? String, let nid = step["node"] as? String {
            if let ui = store.nodeMap[nid] {
                store.runNodeEvent(ui, eventName: evName, item: itemCtx, index: idxCtx)
            }
        } else if let nid = step["tap"] as? String {
            if let ui = store.nodeMap[nid] {
                store.runNodeEvent(ui, eventName: "tap", item: itemCtx, index: idxCtx)
            }
        } else if let nid = step["drag"] as? String {
            if let ui = store.nodeMap[nid] {
                store.runNodeEvent(ui, eventName: "drag", item: itemCtx, index: idxCtx)
            }
        } else if let nid = step["change"] as? String {
            if let ui = store.nodeMap[nid] {
                let uiArgs = (ui["args"] as? [[String: Any]]) ?? []
                if let bound = store.uiStringOpt(uiArgs, "bind", 4), let val = step["value"] {
                    store.setSignal(bound, value: val)
                }
                store.runNodeEvent(ui, eventName: "change", item: itemCtx, index: idxCtx)
            }
        } else if let ticks = (step["tick"] as? NSNumber)?.intValue {
            let evName = (step["event"] as? String) ?? "tick"
            for _ in 0..<ticks {
                for n in nodes {
                    if let k = n["kind"] as? [String: Any], (k["node_type"] as? String) == "ui" {
                        store.runNodeEvent(k, eventName: evName, item: nil, index: nil)
                    }
                }
            }
        } else if let actId = step["run"] as? String {
            if let actNode = store.nodeMap[actId], (actNode["node_type"] as? String) == "action" {
                let synth: [String: Any] = [
                    "node_type": "ui",
                    "events": [[
                        "event": "run",
                        "action": [
                            "action_kind": "block",
                            "actions": (actNode["actions"] as? [[String: Any]]) ?? []
                        ]
                    ]]
                ]
                store.runNodeEvent(synth, eventName: "run", item: nil, index: nil)
            }
        } else if let sigId = step["set"] as? String, let val = step["value"] {
            store.setSignal(sigId, value: val)
        } else if let target = step["nav"] as? String {
            store.navigateTo(target)
        }
    }

    store.recomputeComputedSignals()

    var activeRoute: Any = NSNull()
    if let firstRoute = store.activeScreens.values.first {
        activeRoute = firstRoute
    }
    var visOut: [String: Bool] = [:]
    for vid in (item["visible"] as? [String]) ?? [] {
        visOut[vid] = store.isNodeVisible(vid)
    }
    var colOut: [String: String] = [:]
    for cid in (item["colors"] as? [String]) ?? [] {
        colOut[cid] = store.resolveColor(cid, "")
    }

    allResults[name] = [
        "signals": sanitizeForJson(store.signals),
        "persisted_signals": Array(store.persistedSignals).sorted(),
        "active_route": activeRoute,
        "toasts": store.toastHistory,
        "beeps": store.beepCount,
        "notifications_count": store.notificationCount,
        "visible": visOut,
        "colors": colOut
    ]
}

if let data = try? JSONSerialization.data(withJSONObject: allResults, options: []),
   let str = String(data: data, encoding: .utf8) {
    print(str)
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cross_platform_conformance_sim_web_android_ios() {
        let report = run_conformance_suite(None).expect("conformance suite should execute");
        let pretty = serde_json::to_string_pretty(&report).unwrap();
        assert_eq!(report["ok"], json!(true), "conformance failures:\n{pretty}");
        assert_eq!(report["scenario_count"], json!(13));

        let tested: Vec<&str> = report["runtimes_tested"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(tested.contains(&"sim"), "sim must run: {pretty}");
        if cfg!(target_os = "macos") || find_js_engine().is_some() {
            assert!(tested.contains(&"web"), "web must run when jsc/node is available: {pretty}");
        }
        if cfg!(target_os = "macos") {
            assert!(tested.contains(&"ios"), "ios must run on macOS: {pretty}");
        }
        if find_jdk_tools().is_some() {
            assert!(
                tested.contains(&"android"),
                "android must run when JDK is installed: {pretty}"
            );
        }
    }

    #[test]
    fn backend_interpreter_and_aot_codegen_parity() {
        let src = r##"
#E_Tier:ENUM{Free, Pro}
#SRV_main:HTTP[port:8080, proto:on]
#MW_auth:PIPE(ctx) {
  let tok = ctx.hdr("Authorization")
  if tok != "Bearer ok" { -> ERR(401, "unauthorized") }
  ctx.set("role", "member") -> NEXT
}
#FN_score(base:i32, bonus:opt<i32>) -> i32 {
  let mut acc = base
  let b = bonus ?? 5
  acc = acc + b
  acc -> RET
}
#M_Resp:Resp{ok:bool, tier:#E_Tier, total:i32, role:str}
#API_calc:#SRV_main.POST["/v1/calc", #MW_auth] IN{base:i32[min:0, max:1000], bonus:opt<i32>[default:null]} OUT{#M_Resp} {
  let total = #FN_score(in.base, in.bonus)
  let tier = total >= 50 ? #E_Tier.Pro : #E_Tier.Free
  {ok: true, tier: tier, total: total, role: ctx.get("role")} -> RET
}
"##;
        let prog = parse_program_with_stdlib(src).expect("parse backend parity program");
        let reg = std::sync::Arc::new(aion_ext::ExtRegistry::new());
        let rep = check_program(&prog, &reg);
        assert!(rep.ok, "checker failed: {rep:?}");

        // 1. Interpreter runtime verification (401, 400 constraint, 200 with ?? default, 200 with explicit bonus)
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let router = aion_runtime_net::build_router(
            prog.clone(),
            reg.clone(),
            aion_runtime_net::RuntimeConfig::new(),
        )
        .expect("build interpreter router");

        rt.block_on(async {
            use axum::body::Body;
            use axum::http::{Method, Request, StatusCode};
            use tower::ServiceExt;

            // Missing auth -> 401
            let r401 = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri("/v1/calc")
                        .header("content-type", "application/json")
                        .body(Body::from(r#"{"base": 10}"#))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(r401.status(), StatusCode::UNAUTHORIZED);

            // Constraint violation (base < 0) -> 400
            let r400 = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri("/v1/calc")
                        .header("authorization", "Bearer ok")
                        .header("content-type", "application/json")
                        .body(Body::from(r#"{"base": -5}"#))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(r400.status(), StatusCode::BAD_REQUEST);

            // Valid with default bonus (null ?? 5 -> 55 -> Pro) -> 200
            let r200 = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri("/v1/calc")
                        .header("authorization", "Bearer ok")
                        .header("content-type", "application/json")
                        .body(Body::from(r#"{"base": 50}"#))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(r200.status(), StatusCode::OK);
            let body = axum::body::to_bytes(r200.into_body(), 64 * 1024).await.unwrap();
            let j: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(j["ok"], json!(true));
            assert_eq!(j["total"], json!(55));
            assert_eq!(j["tier"], json!("Pro"));
            assert_eq!(j["role"], json!("member"));
        });

        // 2. AOT server codegen verification (generates complete Rust/Axum project with route, mw, fn, and coalesce)
        let tmp = std::env::temp_dir().join("aion_conformance_aot_parity");
        let _ = fs::remove_dir_all(&tmp);
        let opts = crate::server_build::ServerBuildOptions {
            out_dir: tmp.clone(),
            generate_only: true,
            codegen_rust: true,
            ..Default::default()
        };
        let aot_res = crate::server_build::build_server(&prog, &opts)
            .expect("AOT server codegen should succeed");
        let main_rs = Path::new(&aot_res.project_dir).join("src/main.rs");
        assert!(main_rs.exists());
        let generated_rs = fs::read_to_string(&main_rs).unwrap();
        assert!(generated_rs.contains("/v1/calc"), "AOT missing /v1/calc route");
        assert!(
            generated_rs.to_lowercase().contains("fn_score"),
            "AOT missing #FN_score"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn android_manifest_enforces_least_privilege_permissions() {
        let offline_src = r#"
#S_count:i32 = 0
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->#S_count = #S_count + 1
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Count: {#S_count}"}
"#;
        let offline_prog = aion_parser::parse_program(offline_src).unwrap();
        let tmp_off = std::env::temp_dir().join("aion_android_least_priv_offline");
        let _ = fs::remove_dir_all(&tmp_off);
        crate::android::build_android_aab(
            &offline_prog,
            &crate::android::AndroidBuildOptions {
                out_dir: tmp_off.clone(),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        let manifest_off =
            fs::read_to_string(tmp_off.join("app/src/main/AndroidManifest.xml")).unwrap();
        assert!(!manifest_off.contains("android.permission.INTERNET"), "offline app should not request INTERNET:\n{manifest_off}");
        assert!(!manifest_off.contains("android.permission.VIBRATE"), "offline app should not request VIBRATE:\n{manifest_off}");
        assert!(!manifest_off.contains("android.permission.POST_NOTIFICATIONS"), "offline app should not request POST_NOTIFICATIONS:\n{manifest_off}");
        let _ = fs::remove_dir_all(&tmp_off);

        let full_src = r#"
#SRV_api:REMOTE[url:"https://api.example.com"]
#API_ping:#SRV_api.GET["/ping"] OUT{ok:bool}
#S_ok:bool = false
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->{ BEEP(); NOTIFY("Hi", "Body"); CALL(#API_ping, {})=>#S_ok=res.ok } @err->TOAST("Err")
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Ping"}
"#;
        let full_prog = aion_parser::parse_program(full_src).unwrap();
        let tmp_full = std::env::temp_dir().join("aion_android_least_priv_full");
        let _ = fs::remove_dir_all(&tmp_full);
        crate::android::build_android_aab(
            &full_prog,
            &crate::android::AndroidBuildOptions {
                out_dir: tmp_full.clone(),
                generate_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        let manifest_full =
            fs::read_to_string(tmp_full.join("app/src/main/AndroidManifest.xml")).unwrap();
        assert!(manifest_full.contains("android.permission.INTERNET"));
        assert!(manifest_full.contains("android.permission.VIBRATE"));
        assert!(manifest_full.contains("android.permission.POST_NOTIFICATIONS"));
        let _ = fs::remove_dir_all(&tmp_full);
    }

    #[test]
    fn differential_fuzz_random_programs_parse_unparse_check_lower_and_sim_parity() {
        let reg = crate::build_sdk_registry().unwrap();
        // Deterministic xorshift64 PRNG for 100% reproducible CI differential fuzzing.
        let mut state: u64 = 0xA10F_2026_DEAD_BEEF;
        let mut next_u64 = || -> u64 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };

        for seed_idx in 0..40 {
            let init_a = (next_u64() % 41) as i64 - 20; // -20..=20
            let init_b = (next_u64() % 31) as i64 - 10; // -10..=20
            let step_a = ((next_u64() % 9) as i64) + 1; // 1..=9
            let step_b = ((next_u64() % 7) as i64) + 1; // 1..=7
            let clamp_lo = -15_i64;
            let clamp_hi = 35_i64;
            let threshold = (next_u64() % 20) as i64;
            let taps_a = (next_u64() % 5) as usize;
            let taps_b = (next_u64() % 5) as usize;
            let toggle_flag = (next_u64() % 2) == 1;

            let src = format!(
                r#"
#S_a:i32 = {init_a}
#S_b:i32 = {init_b}
#S_flag:bool = false
#C_sum:i32 = #S_a + #S_b
#C_clamped:f64 = CLAMP(#C_sum, {clamp_lo}, {clamp_hi})
#C_high:bool = #C_sum >= {threshold}
#C_label:str = #C_high ? "HIGH" : "LOW"
#ACT_inc_a {{ #S_a = #S_a + {step_a} }}
#ACT_dec_b {{ #S_b = #S_b - {step_b} }}
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{{#N_col}}
#N_col:FLEX[dir:col, justify:start, align:center, gap:8]{{#N_txt, #N_btn_a, #N_btn_b, #N_btn_f}}
#N_txt:TXT[size:14, weight:600, color:#0F172A]{{"{{#C_label}}: {{#C_clamped}}"}}
#N_btn_a:BTN[w:120, h:40, r:8, bg:#2563EB]{{#N_la}} @tap->RUN(#ACT_inc_a)
#N_la:TXT[size:14, weight:600, color:#FFFFFF]{{"A"}}
#N_btn_b:BTN[w:120, h:40, r:8, bg:#16A34A]{{#N_lb}} @tap if #S_flag -> RUN(#ACT_dec_b)
#N_lb:TXT[size:14, weight:600, color:#FFFFFF]{{"B"}}
#N_btn_f:BTN[w:120, h:40, r:8, bg:#64748B]{{#N_lf}} @tap->#S_flag = !#S_flag
#N_lf:TXT[size:14, weight:600, color:#FFFFFF]{{"F"}}
"#
            );

            // 1. Parse -> format_program -> re-parse round-trip parity
            let prog = aion_parser::parse_program(&src)
                .unwrap_or_else(|e| panic!("seed {seed_idx} failed parse: {e:?}"));
            let formatted = aion_ast::format_program(&prog);
            let reparsed = aion_parser::parse_program(&formatted)
                .unwrap_or_else(|e| panic!("seed {seed_idx} failed reparse:\n{formatted}\n{e:?}"));
            assert_eq!(
                prog.nodes.len(),
                reparsed.nodes.len(),
                "seed {seed_idx} node count drift"
            );

            // 2. Static check (0 errors, 0 layout overflows)
            let rep = check_program(&reparsed, &reg);
            assert!(
                rep.ok,
                "seed {seed_idx} failed check: {:?}",
                rep.diagnostics
            );

            // 3. IR lowering + least-privilege capabilities (offline program -> all false)
            let lowered = aion_ir::LoweredProgram::for_ui_target(&reparsed)
                .unwrap_or_else(|e| panic!("seed {seed_idx} IR lowering failed: {e:?}"));
            assert!(!lowered.capabilities.uses_network);
            assert!(!lowered.capabilities.uses_notifications);
            assert!(!lowered.capabilities.uses_vibration);

            // 4. Independent reference state machine vs `aion_sim`
            let mut ref_a = init_a;
            let mut ref_b = init_b;
            let mut ref_flag = false;
            let mut steps = Vec::new();
            if toggle_flag {
                ref_flag = !ref_flag;
                steps.push(json!({ "tap": "#N_btn_f" }));
            }
            for _ in 0..taps_a {
                ref_a += step_a;
                steps.push(json!({ "tap": "#N_btn_a" }));
            }
            for _ in 0..taps_b {
                if ref_flag {
                    ref_b -= step_b;
                }
                steps.push(json!({ "tap": "#N_btn_b" }));
            }

            let ref_sum = ref_a + ref_b;
            let ref_clamped = ref_sum.clamp(clamp_lo, clamp_hi);
            let ref_high = ref_sum >= threshold;
            let ref_label = if ref_high { "HIGH" } else { "LOW" };

            let (sim_val, is_err) = crate::sim::run_sim(
                &reparsed,
                &json!({
                    "steps": steps,
                    "assert": {
                        "#S_a": ref_a,
                        "#S_b": ref_b,
                        "#S_flag": ref_flag,
                        "#C_sum": ref_sum,
                        "#C_clamped": ref_clamped,
                        "#C_high": ref_high,
                        "#C_label": ref_label
                    }
                }),
            )
            .unwrap_or_else(|e| panic!("seed {seed_idx} sim error: {e}"));
            assert!(
                !is_err && sim_val["ok"] == true,
                "seed {seed_idx} differential mismatch: {sim_val}"
            );
        }
    }

    #[test]
    fn ui_10k_rows_virtualization_and_reactive_perf_benchmark() {
        let Some((engine, js_bin)) = find_js_engine() else {
            eprintln!("skipping 10k UI bench: neither jsc nor node found");
            return;
        };

        let aion_src = r#"
#USE "aion/ui"
#S_quotes:list<map<str,any>> = []
#S_filter:str = ""
#C_total:i32 = COUNT(#S_quotes)
#C_hdr:str = "Cotizaciones: {#C_total} ({#S_filter})"
#N_root:ROOT[w:100%, h:100%, pad:16]{#N_page}
#N_page:FLEX[dir:col, gap:10, w:100%, h:100%]{#N_title, #N_list}
#N_title:TXT[size:18, weight:700]{"{#C_hdr}"}
#N_list:LIST[w:100%, h:0, grow:1, gap:6, bind:#S_quotes]{#N_row}
#N_row:FLEX[dir:row, justify:space_between, align:center, w:100%, h:48, pad_x:12, bg:#1E293B]{#N_r_code, #N_r_amt}
#N_r_code:TXT[size:14, weight:600]{"{item.code}"}
#N_r_amt:TXT[size:14, weight:700]{"{item.amount}"}
"#;
        let prog = aion_parser::parse_program_with_stdlib(aion_src).expect("parse 10k ui");
        let reg = aion_ext::ExtRegistry::new();
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "10k ui check failed: {rep:?}");

        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let out_dir = std::env::temp_dir().join(format!("aion_ui_10k_bench_{uniq}"));
        crate::web_build::build_web_bundle(
            &prog,
            &crate::web_build::WebBuildOptions {
                out_dir: out_dir.clone(),
                app_name: "bench_10k".to_string(),
                ..Default::default()
            },
        )
        .expect("build web bundle for 10k bench");

        let html = fs::read_to_string(out_dir.join("index.html")).expect("read index.html");
        let runtime_js = extract_web_script(&html).expect("extract web script");
        let bundle_str =
            fs::read_to_string(out_dir.join("aion_bundle.json")).expect("read aion_bundle.json");
        let bundle_path = out_dir.join("aion_bundle.json");
        let bundle_path_json =
            serde_json::to_string(&bundle_path.to_string_lossy()).unwrap();

        let io_preamble = match engine {
            JsEngine::Jsc => format!(
                "const __bundleRaw = read({bundle_path_json});\nconst __emit = (s) => print(s);\n"
            ),
            JsEngine::Node => format!(
                "const __fs = require('fs');\nconst __bundleRaw = __fs.readFileSync({bundle_path_json}, 'utf8');\nconst __emit = (s) => process.stdout.write(s + '\\n');\n"
            ),
        };

        let runner_js = format!(
            r##"
{io_preamble}
var __createdCount = 0;
function __makeEl(tag) {{
  __createdCount++;
  const el = {{
    tagName: String(tag || 'div').toUpperCase(),
    style: {{ setProperty() {{}} }},
    dataset: {{}},
    _attrs: {{}},
    children: [],
    _listeners: {{}},
    className: '',
    textContent: '',
    innerHTML: '',
    value: '',
    scrollTop: 0,
    clientHeight: 600,
    offsetHeight: 48,
    appendChild(c) {{
      if (c && c.tagName === '#FRAG') {{
        for (const ch of c.children) {{ ch.parentNode = this; this.children.push(ch); }}
        c.children = [];
        return c;
      }}
      c.parentNode = this; this.children.push(c); return c;
    }},
    removeChild(c) {{ const i = this.children.indexOf(c); if (i >= 0) this.children.splice(i, 1); }},
    replaceChildren(...xs) {{ this.children = []; for (const x of xs) this.appendChild(x); }},
    addEventListener(ev, fn) {{ (this._listeners[ev] = this._listeners[ev] || []).push(fn); }},
    dispatchEvent(ev) {{ const fns = this._listeners[ev] || []; for (const fn of fns) fn({{ target: this }}); }},
    setAttribute(k, v) {{ this._attrs[k] = String(v); }},
    getBoundingClientRect() {{ return {{ left: 0, top: 0, width: 1280, height: 600 }}; }},
    getContext() {{ return null; }},
    select() {{}}
  }};
  return el;
}}
function __findListEl(root) {{
  if (!root) return null;
  if ((root._attrs && (root._attrs['role'] === 'listbox' || root._attrs['data-node-id'] === '#N_list' || root._attrs['data-id'] === '#N_list')) || (root._listeners && root._listeners['scroll'])) return root;
  for (const c of (root.children || [])) {{
    const hit = __findListEl(c);
    if (hit) return hit;
  }}
  return null;
}}
function __countDescendants(el) {{
  let n = 0;
  for (const c of (el.children || [])) n += 1 + __countDescendants(c);
  return n;
}}
var location = {{ pathname: '/bench10k', hash: '', reload() {{}} }};
var localStorage = {{ _m: {{}}, getItem(k) {{ return Object.prototype.hasOwnProperty.call(this._m, k) ? this._m[k] : null; }}, setItem(k, v) {{ this._m[k] = String(v); }}, removeItem(k) {{ delete this._m[k]; }}, clear() {{ this._m = {{}}; }} }};
var sessionStorage = {{ _m: {{}}, getItem(k) {{ return Object.prototype.hasOwnProperty.call(this._m, k) ? this._m[k] : null; }}, setItem(k, v) {{ this._m[k] = String(v); }} }};
var navigator = {{}};
var window = {{ innerWidth: 1280, innerHeight: 800, devicePixelRatio: 1, __aionTimers: [], addEventListener() {{}}, requestAnimationFrame(fn) {{ fn(); }} }};
var __stageEl = __makeEl('div');
var __toastEl = __makeEl('div');
var document = {{
  body: __makeEl('body'),
  activeElement: null,
  getElementById(id) {{ return id === 'stage' ? __stageEl : __toastEl; }},
  createElement(tag) {{ return __makeEl(tag); }},
  createElementNS(ns, tag) {{ return __makeEl(tag); }},
  createDocumentFragment() {{ return __makeEl('#frag'); }},
  querySelectorAll() {{ return []; }},
  addEventListener() {{}},
  execCommand() {{}}
}};
function setTimeout() {{ return 0; }}
function clearTimeout() {{}}
function setInterval() {{ return 0; }}
function clearInterval() {{}}
function requestAnimationFrame(fn) {{ fn(); }}

{runtime_js}

bundle = JSON.parse(__bundleRaw);
signals = JSON.parse(JSON.stringify(bundle.signals || {{}}));
signalTypes = {{}};
persistedSet = new Set();
activeScreens = {{}};
if (typeof initPersisted === 'function') initPersisted();
if (typeof initRouters === 'function') initRouters();
if (typeof recomputeComputedSignals === 'function') recomputeComputedSignals();

const quotes10k = new Array(10000);
for (let i = 0; i < 10000; i++) {{
  quotes10k[i] = {{ id: i + 1, code: 'COT-' + String(i + 1).padStart(5, '0'), amount: '$' + ((i * 17) % 9999) + '.00' }};
}}

const t0 = Date.now();
signals['#S_quotes'] = quotes10k;
if (typeof markComputedDirty === 'function') markComputedDirty('#S_quotes');
renderStage();
const initialRenderMs = Date.now() - t0;

const listEl = __findListEl(__stageEl);
const mountedListNodes = listEl ? __countDescendants(listEl) : -1;

// Reactive update on unrelated signal (#S_filter)
const t1 = Date.now();
signals['#S_filter'] = 'MXN';
if (typeof markComputedDirty === 'function') markComputedDirty('#S_filter');
renderStage();
const reactiveUpdateMs = Date.now() - t1;

// 50 rapid scroll jumps across 10,000 rows
const listElAfter = __findListEl(__stageEl);
const createdBeforeScroll = __createdCount;
const t2 = Date.now();
for (let s = 0; s < 50; s++) {{
  if (listElAfter) {{
    listElAfter.scrollTop = s * 9600;
    listElAfter.dispatchEvent('scroll');
  }}
}}
const scroll50TotalMs = Date.now() - t2;
const createdDuringScroll = __createdCount - createdBeforeScroll;
const mountedAfterScroll = listElAfter ? __countDescendants(listElAfter) : -1;

__emit(JSON.stringify({{
  ok: true,
  rows: quotes10k.length,
  initial_render_ms: initialRenderMs,
  reactive_update_ms: reactiveUpdateMs,
  scroll_50_total_ms: scroll50TotalMs,
  mounted_list_nodes: mountedListNodes,
  mounted_after_scroll: mountedAfterScroll,
  created_during_scroll: createdDuringScroll,
  total_computed: signals['#C_total']
}}));
"##
        );

        let runner_path = out_dir.join("bench_10k.js");
        fs::write(&runner_path, &runner_js).expect("write bench_10k.js");
        let output = Command::new(&js_bin)
            .arg(&runner_path)
            .output()
            .expect("run 10k bench in JS engine");
        let _ = fs::remove_dir_all(&out_dir);
        let _ = bundle_str;

        assert!(
            output.status.success(),
            "10k UI bench failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let json_line = stdout
            .lines()
            .rev()
            .find(|l| l.trim_start().starts_with('{'))
            .expect("JSON metrics line");
        let metrics: Value = serde_json::from_str(json_line).expect("parse 10k metrics");
        eprintln!("AION 10k-row UI Benchmark ({engine:?}): {metrics}");
        assert_eq!(metrics["rows"].as_u64(), Some(10_000));
        assert_eq!(metrics["total_computed"].as_i64(), Some(10_000));
        let mounted = metrics["mounted_list_nodes"].as_i64().unwrap_or(99999);
        assert!(
            mounted > 0 && mounted < 300,
            "expected virtualized list DOM nodes << 10,000, got {mounted} ({metrics})"
        );
        let initial_ms = metrics["initial_render_ms"].as_i64().unwrap_or(99999);
        assert!(
            initial_ms < 500,
            "expected 10k initial render < 500ms, got {initial_ms}ms ({metrics})"
        );
    }

    #[test]
    fn desktop_847_articles_virtual_scroll_batch_push_and_live_search() {
        let Some((engine, js_bin)) = find_js_engine() else {
            return;
        };
        let src = r#"
#M_Art:Art{id:i32, sku:str, name:str, price:f64, stock:i32}
#S_raw:list<#M_Art> = []
#S_items:list<#M_Art> = []
#S_search:str = ""
#C_filtered:list<#M_Art> = #S_search == "" ? #S_items : FILTER_CONTAINS(#S_items, "name", #S_search)
#C_total:i32 = COUNT(#C_filtered)
#ACT_load {
  #S_items = [];
  for it in #S_raw {
    PUSH(#S_items, it)
  }
}
#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, justify:start, align:stretch, gap:10, w:100%, h:100%]{#N_hdr, #N_search, #N_list}
#N_hdr:TXT[size:18, weight:700, color:#0F172A]{"Artículos: {#C_total}"}
#N_search:INP[w:320, h:40, r:8, bg:#FFFFFF, bind:#S_search]{"Buscar artículo..."}
#N_list:LIST[dir:col, gap:6, bind:#C_filtered, w:100%, h:560]{#N_row}
#N_row:FLEX[dir:row, justify:space_between, align:center, gap:8, pad_x:12, pad_y:8, bg:#FFFFFF, r:8, w:100%, h:48]{#N_sku, #N_name, #N_price}
#N_sku:TXT[size:12, weight:600, color:#64748B]{"{item.sku}"}
#N_name:TXT[size:13, weight:600, color:#0F172A]{"{item.name}"}
#N_price:TXT[size:13, weight:700, color:#2563EB]{"{FMT_MONEY(item.price, \"$\")}"}
"#;
        let prog = aion_parser::parse_program(src).expect("parse 847-article app");
        let out_dir = std::env::temp_dir().join(format!("aion_847_art_{}", std::process::id()));
        let _ = fs::remove_dir_all(&out_dir);
        let opts = crate::web_build::WebBuildOptions {
            app_name: "PromgArticles847".to_string(),
            out_dir: out_dir.clone(),
            release: true,
            wasm: false,
            ..Default::default()
        };
        let res = crate::web_build::build_web_bundle(&prog, &opts).expect("build web bundle");
        let html = fs::read_to_string(&res.index_html_path).expect("read index.html");
        let bundle_str = fs::read_to_string(&res.bundle_json_path).expect("read bundle");

        let runtime_js = extract_web_script(&html).expect("extract web script");
        let bundle_path_js = serde_json::to_string(&res.bundle_json_path).unwrap();
        let io_preamble = match engine {
            JsEngine::Jsc => format!(
                "const __emit = print;\nconst __bundleRaw = read({bundle_path_js});"
            ),
            JsEngine::Node => format!(
                "const __emit = console.log;\nconst __bundleRaw = require('fs').readFileSync({bundle_path_js}, 'utf8');"
            ),
        };

        let runner_js = format!(
            r##"
{io_preamble}
function __makeEl(tag) {{
  const el = {{
    tagName: String(tag || 'div').toUpperCase(),
    style: {{ setProperty() {{}} }},
    dataset: {{}},
    _attrs: {{}},
    children: [],
    _listeners: {{}},
    className: '',
    textContent: '',
    innerHTML: '',
    value: '',
    scrollTop: 0,
    clientHeight: 560,
    offsetHeight: 48,
    get firstElementChild() {{ return this.children[0] || null; }},
    get firstChild() {{ return this.children[0] || null; }},
    appendChild(c) {{
      if (c && c.tagName === '#FRAG') {{
        for (const ch of c.children) {{ ch.parentNode = this; this.children.push(ch); }}
        c.children = [];
        return c;
      }}
      c.parentNode = this; this.children.push(c); return c;
    }},
    insertBefore(c, ref) {{
      const idx = ref ? this.children.indexOf(ref) : -1;
      const items = (c && c.tagName === '#FRAG') ? c.children.splice(0) : [c];
      for (const ch of items) ch.parentNode = this;
      if (idx >= 0) this.children.splice(idx, 0, ...items);
      else this.children.push(...items);
      return c;
    }},
    remove() {{ if (this.parentNode) this.parentNode.removeChild(this); }},
    removeChild(c) {{ const i = this.children.indexOf(c); if (i >= 0) this.children.splice(i, 1); }},
    replaceChildren(...xs) {{ this.children = []; for (const x of xs) this.appendChild(x); }},
    addEventListener(ev, fn) {{ (this._listeners[ev] = this._listeners[ev] || []).push(fn); }},
    dispatchEvent(ev, payload) {{ const fns = this._listeners[ev] || []; for (const fn of fns) fn(payload || {{ target: this }}); }},
    setAttribute(k, v) {{ this._attrs[k] = String(v); }},
    removeAttribute(k) {{ delete this._attrs[k]; }},
    getBoundingClientRect() {{ return {{ left: 0, top: 0, width: 1280, height: 560 }}; }},
    getContext() {{ return null; }},
    querySelectorAll() {{ return []; }},
    select() {{}}
  }};
  return el;
}}
function __findListEl(root) {{
  if (!root) return null;
  if (root.dataset && root.dataset.virtual === 'true') return root;
  for (const c of (root.children || [])) {{
    const hit = __findListEl(c);
    if (hit) return hit;
  }}
  return null;
}}
function __findInpEl(root) {{
  if (!root) return null;
  if (root.tagName === 'INPUT') return root;
  for (const c of (root.children || [])) {{
    const hit = __findInpEl(c);
    if (hit) return hit;
  }}
  return null;
}}
var location = {{ pathname: '/art847', hash: '', reload() {{}} }};
var localStorage = {{ _m: {{}}, getItem(k) {{ return Object.prototype.hasOwnProperty.call(this._m, k) ? this._m[k] : null; }}, setItem(k, v) {{ this._m[k] = String(v); }}, removeItem(k) {{ delete this._m[k]; }}, clear() {{ this._m = {{}}; }} }};
var sessionStorage = {{ _m: {{}}, getItem(k) {{ return Object.prototype.hasOwnProperty.call(this._m, k) ? this._m[k] : null; }}, setItem(k, v) {{ this._m[k] = String(v); }} }};
var navigator = {{}};
var window = {{ innerWidth: 1440, innerHeight: 900, devicePixelRatio: 1, __aionTimers: [], addEventListener() {{}}, requestAnimationFrame(fn) {{ fn(); }} }};
var __stageEl = __makeEl('div');
var __toastEl = __makeEl('div');
var document = {{
  body: __makeEl('body'),
  activeElement: null,
  getElementById(id) {{ return id === 'stage' ? __stageEl : __toastEl; }},
  createElement(tag) {{ return __makeEl(tag); }},
  createElementNS(ns, tag) {{ return __makeEl(tag); }},
  createDocumentFragment() {{ return __makeEl('#frag'); }},
  querySelectorAll() {{ return []; }},
  addEventListener() {{}},
  execCommand() {{}}
}};
function setTimeout(fn) {{ fn(); return 0; }}
function clearTimeout() {{}}
function setInterval() {{ return 0; }}
function clearInterval() {{}}
function requestAnimationFrame(fn) {{ fn(); }}

{runtime_js}

(async () => {{
  bundle = JSON.parse(__bundleRaw);
  signals = JSON.parse(JSON.stringify(bundle.signals || {{}}));
  initProgramCaches();
  initPersisted();
  initRouters();
  recomputeComputedSignals();

  const raw847 = new Array(847);
  for (let i = 0; i < 847; i++) {{
    raw847[i] = {{
      id: i + 1,
      sku: 'ART-' + String(i + 1).padStart(4, '0'),
      name: (i % 25 === 0 ? 'Tornillo Especial ' : 'Producto General ') + (i + 1),
      price: (i + 1) * 12.5,
      stock: i % 10
    }};
  }}
  signals['#S_raw'] = raw847;

  // 1. Run 847-iteration `for` loop with `PUSH` via runNodeEvent
  const tLoad = Date.now();
  await runNodeEvent(
    {{ events: [{{ event: 'tap', action: {{ action_kind: 'generic', name: 'RUN', args: [{{ kind: {{ expr_kind: 'node_ref', value: '#ACT_load' }} }}] }} }}] }},
    'tap',
    null
  );
  const loadMs = Date.now() - tLoad;

  const listEl = __findListEl(__stageEl);
  const winEl = listEl && listEl.children[0] && listEl.children[0].children[0];
  const initialIdxs = winEl ? winEl.children.map(c => Number(c.dataset.aionIdx)) : [];

  // 2. Scroll to middle (~row 400) and verify visible indices update
  listEl.scrollTop = 400 * 54;
  listEl.dispatchEvent('scroll');
  const midIdxs = winEl ? winEl.children.map(c => Number(c.dataset.aionIdx)) : [];

  // 3. Scroll to bottom (~row 830) and verify visible indices reach 846
  listEl.scrollTop = 835 * 54;
  listEl.dispatchEvent('scroll');
  const endIdxs = winEl ? winEl.children.map(c => Number(c.dataset.aionIdx)) : [];

  // 4. Live search via INP input updates LIST in-place without rebuilding stage
  const inpEl = __findInpEl(__stageEl);
  const tSearch = Date.now();
  inpEl.value = 'Tornillo Especial';
  inpEl.dispatchEvent('input', {{ target: inpEl }});
  const searchMs = Date.now() - tSearch;
  const filteredCount = signals['#C_total'];
  const listElSameInstance = __findListEl(__stageEl) === listEl;
  const afterSearchIdxs = winEl ? winEl.children.map(c => Number(c.dataset.aionIdx)) : [];

  __emit(JSON.stringify({{
    ok: true,
    load_ms: loadMs,
    search_ms: searchMs,
    items_len: signals['#S_items'].length,
    initial_count: initialIdxs.length,
    initial_first: initialIdxs[0],
    mid_first: midIdxs[0],
    mid_last: midIdxs[midIdxs.length - 1],
    end_last: endIdxs[endIdxs.length - 1],
    filtered_count: filteredCount,
    list_same_instance: listElSameInstance,
    after_search_count: afterSearchIdxs.length
  }}));
}})();
"##
        );

        let runner_path = out_dir.join("bench_847.js");
        fs::write(&runner_path, &runner_js).expect("write bench_847.js");
        let output = Command::new(&js_bin)
            .arg(&runner_path)
            .output()
            .expect("run 847 bench in JS engine");
        let _ = fs::remove_dir_all(&out_dir);
        let _ = bundle_str;

        assert!(
            output.status.success(),
            "847 articles bench failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let json_line = stdout
            .lines()
            .rev()
            .find(|l| l.trim_start().starts_with('{'))
            .expect("JSON metrics line");
        let m: Value = serde_json::from_str(json_line).expect("parse 847 metrics");
        eprintln!("AION 847-article Desktop Benchmark ({engine:?}): {m}");
        assert_eq!(m["items_len"].as_u64(), Some(847));
        assert!(
            m["load_ms"].as_i64().unwrap_or(9999) < 300,
            "847-item PUSH loop + virtual render must be < 300ms, got {m}"
        );
        assert!(
            m["initial_count"].as_u64().unwrap_or(999) <= 25,
            "virtual list must mount only visible window (~15-20 rows), not all 847: {m}"
        );
        assert_eq!(m["initial_first"].as_u64(), Some(0));
        assert!(
            m["mid_first"].as_u64().unwrap_or(0) >= 390 && m["mid_last"].as_u64().unwrap_or(0) >= 405,
            "scroll to row 400 must update visible indices: {m}"
        );
        assert_eq!(m["end_last"].as_u64(), Some(846));
        assert_eq!(m["filtered_count"].as_i64(), Some(34));
        assert_eq!(m["list_same_instance"].as_bool(), Some(true));
        assert!(
            m["after_search_count"].as_u64().unwrap_or(0) > 0 && m["after_search_count"].as_u64().unwrap_or(999) <= 25,
            "live search must update virtual list in-place: {m}"
        );
    }

    #[test]
    fn wasm_active_computed_scans_events_and_transitive_actions() {
        let Some((engine, js_bin)) = find_js_engine() else {
            return;
        };
        let src = r#"
#S_email:str = ""
#S_other:i32 = 0
#C_email_valid:bool = CONTAINS(#S_email, "@")
#C_form_ready:bool = #C_email_valid && LEN(#S_email) > 3
#C_other_only:i32 = #S_other * 2

#ACT_helper {
  if #C_form_ready {
    TOAST("OK")
  }
}
#ACT_submit {
  RUN(#ACT_helper)
}

#N_root:ROOT[w:100%, h:100%, bg:#F8FAFC]{#N_router}
#N_router:ROUTER[initial:#N_scr_login]{#N_scr_login, #N_scr_other}
#N_scr_login:FLEX[dir:col, gap:8, pad:16]{#N_inp, #N_btn_next}
#N_inp:INP[w:260, h:40, r:8, bg:#FFFFFF, bind:#S_email]{"Email"}
#N_btn_next:BTN[w:140, h:40, r:8, bg:#2563EB]{#N_lbl_next}
  @tap if !#C_email_valid -> TOAST("Email invalido")
  @tap if #C_email_valid -> RUN(#ACT_submit)
#N_lbl_next:TXT[size:14, weight:600, color:#FFFFFF]{"Siguiente"}

#N_scr_other:FLEX[dir:col, gap:8, pad:16]{#N_other_txt}
#N_other_txt:TXT[size:14, weight:500, color:#0F172A]{"Otro: {#C_other_only}"}
"#;
        let prog = aion_parser::parse_program(src).expect("parse router app");
        let wasm_html = crate::web_build::generate_wasm_html_for_test("TestActiveC", "0.2.0+1", "0.2.0");
        let runtime_js = extract_wasm_script(&wasm_html).expect("extract wasm script");

        let out_dir = std::env::temp_dir().join(format!("aion_active_c_{}", std::process::id()));
        let _ = fs::remove_dir_all(&out_dir);
        fs::create_dir_all(&out_dir).expect("mkdir");
        let prog_json = serde_json::to_string(&json!({ "program": prog })).unwrap();
        let bundle_path = out_dir.join("bundle.json");
        fs::write(&bundle_path, &prog_json).expect("write bundle");
        let bundle_path_js = serde_json::to_string(&bundle_path.display().to_string()).unwrap();
        let io_preamble = match engine {
            JsEngine::Jsc => format!("const __emit = print;\nconst __bundleRaw = read({bundle_path_js});"),
            JsEngine::Node => format!("const __emit = console.log;\nconst __bundleRaw = require('fs').readFileSync({bundle_path_js}, 'utf8');"),
        };

        let runner_js = format!(
            r##"
{io_preamble}
var location = {{ pathname: '/activec', hash: '' }};
var window = {{ innerWidth: 1280, innerHeight: 800, addEventListener() {{}} }};
var document = {{ addEventListener() {{}}, activeElement: null }};
var localStorage = {{ getItem() {{ return null; }}, setItem() {{}}, removeItem() {{}} }};
var sessionStorage = {{ getItem() {{ return null; }}, setItem() {{}} }};
var navigator = {{}};
{runtime_js}
bundle = JSON.parse(__bundleRaw);
initProgramCaches();
initRouters();
const ids = collectActiveComputedIds().sort();
__emit(JSON.stringify({{ ids }}));
"##
        );
        let runner_path = out_dir.join("check_active_c.js");
        fs::write(&runner_path, &runner_js).expect("write runner");
        let output = Command::new(&js_bin).arg(&runner_path).output().expect("run js");
        let _ = fs::remove_dir_all(&out_dir);
        assert!(
            output.status.success(),
            "active computed JS test failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let json_line = stdout.lines().rev().find(|l| l.trim_start().starts_with('{')).expect("json");
        let res: Value = serde_json::from_str(json_line).expect("parse json");
        let ids: Vec<String> = res["ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        assert!(ids.contains(&"#C_email_valid".to_string()), "must include event guard #C_email_valid, got {ids:?}");
        assert!(ids.contains(&"#C_form_ready".to_string()), "must include transitive #ACT #C_form_ready, got {ids:?}");
        assert!(!ids.contains(&"#C_other_only".to_string()), "must exclude inactive screen #C_other_only, got {ids:?}");
    }

    #[test]
    fn wasm_modal_and_flex_flow_layout_and_list_overscroll() {
        let Some((engine, js_bin)) = find_js_engine() else {
            return;
        };
        let src = r#"
#M_Row:Row{ id:str, name:str }
#S_open:bool = true
#S_rows:list<#M_Row> = [{ id: "1", name: "Uno" }, { id: "2", name: "Dos" }]

#N_root:ROOT[w:100%, h:100%, bg:#F8FAFC]{#N_page, #N_list, #N_modal}
#N_page:FLEX[dir:col, w:100%, gap:12, pad:16, scroll:true]{#N_card_auto, #N_card_below}
#N_card_auto:FLEX[dir:col, w:100%, pad:16, gap:8, bg:#FFFFFF, r:12]{#N_card_txt}
#N_card_txt:TXT[size:14, weight:400, color:#0F172A, wrap:true]{"Texto largo envuelto dentro de tarjeta auto-height"}
#N_card_below:FLEX[dir:col, w:100%, h:48, bg:#FFFFFF, r:12]{#N_below_lbl}
#N_below_lbl:TXT[size:14, weight:600, color:#0F172A]{"Debajo"}

#N_list:LIST[dir:v, gap:6, w:100%, h:180, bind:#S_rows]{#N_row_tpl}
#N_row_tpl:FLEX[dir:row, w:100%, h:40, pad:8]{#N_row_txt}
#N_row_txt:TXT[size:13, weight:400, color:#0F172A]{"{item.name}"}

#N_modal:MODAL[open:#S_open, sheet:center]{#N_dlg}
#N_dlg:FLEX[dir:col, w:460, pad:24, gap:14, bg:#FFFFFF, r:16]{#N_dlg_title, #N_dlg_desc, #N_dlg_foot}
#N_dlg_title:TXT[size:18, weight:700, color:#0F172A]{"Confirmar"}
#N_dlg_desc:TXT[size:14, weight:400, color:#475569, wrap:true]{"Mensaje largo que debe ajustar la altura del modal automaticamente sin h fijo ni scroll interno"}
#N_dlg_foot:FLEX[dir:row, justify:end, gap:10, w:100%]{#N_dlg_ok}
#N_dlg_ok:BTN[w:120, h:40, r:8, bg:#2563EB]{#N_dlg_ok_lbl}
#N_dlg_ok_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Aceptar"}
"#;
        let prog = aion_parser::parse_program(src).expect("parse modal flow app");
        let vp = aion_runtime_ui::Viewport { name: "desktop", width: 1280.0, height: 800.0 };
        let signals = aion_runtime_ui::SignalStore::from_program(&prog);
        let layout = aion_runtime_ui::compute_layout(&prog, vp, Some(&signals)).expect("compute layout");
        let wasm_html = crate::web_build::generate_wasm_html_for_test("TestFlow", "0.2.0+1", "0.2.0");
        let runtime_js = extract_wasm_script(&wasm_html).expect("extract wasm script");

        let out_dir = std::env::temp_dir().join(format!("aion_modal_flow_{}", std::process::id()));
        let _ = fs::remove_dir_all(&out_dir);
        fs::create_dir_all(&out_dir).expect("mkdir");
        let bundle_json = serde_json::to_string(&json!({
            "program": prog,
            "layout": layout,
            "signals": {
                "#S_open": true,
                "#S_rows": [
                    { "id": "1", "name": "Uno" },
                    { "id": "2", "name": "Dos" }
                ]
            },
        }))
        .unwrap();
        let bundle_path = out_dir.join("bundle.json");
        fs::write(&bundle_path, &bundle_json).expect("write bundle");
        let bundle_path_js = serde_json::to_string(&bundle_path.display().to_string()).unwrap();
        let io_preamble = match engine {
            JsEngine::Jsc => format!("const __emit = print;\nconst __bundleRaw = read({bundle_path_js});"),
            JsEngine::Node => format!("const __emit = console.log;\nconst __bundleRaw = require('fs').readFileSync({bundle_path_js}, 'utf8');"),
        };

        let runner_js = format!(
            r##"
{io_preamble}
function __makeEl(tag) {{
  const el = {{
    tagName: String(tag || 'div').toUpperCase(),
    className: '',
    style: {{ setProperty(k, v) {{ this[k] = v; }} }},
    dataset: {{}},
    attributes: {{}},
    children: [],
    parentNode: null,
    textContent: '',
    innerHTML: '',
    scrollTop: 0,
    scrollLeft: 0,
    clientWidth: 1280,
    clientHeight: 800,
    offsetWidth: 120,
    offsetHeight: 40,
    setAttribute(k, v) {{ this.attributes[k] = String(v); }},
    getAttribute(k) {{ return this.attributes[k] ?? null; }},
    removeAttribute(k) {{ delete this.attributes[k]; }},
    addEventListener() {{}},
    appendChild(ch) {{
      if (ch && ch._isFragment) {{
        for (const c of ch.children) {{ c.parentNode = this; this.children.push(c); }}
        ch.children = [];
        return ch;
      }}
      if (ch) {{ ch.parentNode = this; this.children.push(ch); }}
      return ch;
    }},
    replaceChildren(...nodes) {{
      this.children = [];
      for (const n of nodes) this.appendChild(n);
    }},
    querySelector() {{ return null; }},
    querySelectorAll() {{ return []; }},
    remove() {{}},
  }};
  return el;
}}
var __stageEl = __makeEl('div');
var __toastEl = __makeEl('div');
var location = {{ pathname: '/flow', hash: '' }};
var window = {{ innerWidth: 1280, innerHeight: 800, devicePixelRatio: 1, addEventListener() {{}} }};
var document = {{
  body: __makeEl('body'),
  activeElement: null,
  addEventListener() {{}},
  getElementById(id) {{ return id === 'stage' ? __stageEl : __toastEl; }},
  createElement(tag) {{ return __makeEl(tag); }},
  createElementNS(_ns, tag) {{ return __makeEl(tag); }},
  createDocumentFragment() {{ return {{ _isFragment: true, children: [], appendChild(c) {{ this.children.push(c); return c; }} }}; }},
}};
var localStorage = {{ getItem() {{ return null; }}, setItem() {{}}, removeItem() {{}} }};
var sessionStorage = {{ getItem() {{ return null; }}, setItem() {{}} }};
var navigator = {{}};
var requestAnimationFrame = (fn) => {{ fn(); return 1; }};
{runtime_js}
const __parsed = JSON.parse(__bundleRaw);
bundle = {{ program: __parsed.program, icons: {{}} }};
const __layoutJson = JSON.stringify(__parsed.layout);
const __signalsJson = JSON.stringify(__parsed.signals);
wasmApp = {{
  signals_json() {{ return __signalsJson; }},
  compute_layout_json() {{ return __layoutJson; }},
  set_active_computed() {{}},
}};
initProgramCaches();
renderStage();

function findBy(root, pred) {{
  if (pred(root)) return root;
  for (const c of (root.children || [])) {{
    const hit = findBy(c, pred);
    if (hit) return hit;
  }}
  return null;
}}
const modalEl = findBy(__stageEl, e => e.getAttribute('role') === 'dialog');
const dlgEl = modalEl ? modalEl.children[0] : null;
const dlgDescEl = dlgEl ? dlgEl.children[1] : null;
const dlgFootEl = dlgEl ? dlgEl.children[2] : null;
const dlgBtnEl = dlgFootEl ? dlgFootEl.children[0] : null;
const cardAutoEl = findBy(__stageEl, e => e.style.display === 'flex' && e.style.height === 'auto' && e.style.position === 'relative' && e !== dlgEl && e !== dlgFootEl);
const listEl = findBy(__stageEl, e => e.getAttribute('role') === 'listbox');

__emit(JSON.stringify({{
  modalDisplay: modalEl?.style.display,
  modalJustify: modalEl?.style.justifyContent,
  modalAlign: modalEl?.style.alignItems,
  dlgInModal: !!(dlgEl && dlgEl.parentNode === modalEl),
  dlgPos: dlgEl?.style.position,
  dlgHeight: dlgEl?.style.height,
  dlgWidth: dlgEl?.style.width,
  dlgDisplay: dlgEl?.style.display,
  dlgDir: dlgEl?.style.flexDirection,
  descInDlg: !!(dlgDescEl && dlgDescEl.parentNode === dlgEl),
  descHeight: dlgDescEl?.style.height,
  descDisplay: dlgDescEl?.style.display,
  descWhiteSpace: dlgDescEl?.style.whiteSpace,
  footInDlg: !!(dlgFootEl && dlgFootEl.parentNode === dlgEl),
  footDir: dlgFootEl?.style.flexDirection,
  footJustify: dlgFootEl?.style.justifyContent,
  btnInFoot: !!(dlgBtnEl && dlgBtnEl.parentNode === dlgFootEl),
  cardAutoFound: !!cardAutoEl,
  cardAutoParentFlow: cardAutoEl?.parentNode?.style.display === 'flex',
  listOverscroll: listEl?.style.overscrollBehavior,
}}));
"##
        );
        let runner_path = out_dir.join("check_modal_flow.js");
        fs::write(&runner_path, &runner_js).expect("write runner");
        let output = Command::new(&js_bin).arg(&runner_path).output().expect("run js");
        let _ = fs::remove_dir_all(&out_dir);
        assert!(
            output.status.success(),
            "modal flow JS test failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let json_line = stdout.lines().rev().find(|l| l.trim_start().starts_with('{')).expect("json");
        let res: Value = serde_json::from_str(json_line).expect("parse json");
        assert_eq!(res["modalDisplay"], "flex", "MODAL must be flex container: {res}");
        assert_eq!(res["modalJustify"], "center", "MODAL center justify: {res}");
        assert_eq!(res["modalAlign"], "center", "MODAL center align: {res}");
        assert_eq!(res["dlgInModal"], true, "dialog FLEX must mount inside MODAL: {res}");
        assert_eq!(res["dlgPos"], "relative", "dialog FLEX must be position:relative: {res}");
        assert_eq!(res["dlgHeight"], "auto", "dialog FLEX without h: must have height:auto: {res}");
        assert_eq!(res["dlgWidth"], "460px", "dialog FLEX width preserved: {res}");
        assert_eq!(res["dlgDisplay"], "flex", "dialog FLEX display:flex: {res}");
        assert_eq!(res["dlgDir"], "column", "dialog FLEX dir:column: {res}");
        assert_eq!(res["descInDlg"], true, "wrapped TXT must mount inside dialog FLEX: {res}");
        assert_eq!(res["descHeight"], "auto", "wrapped TXT must have height:auto: {res}");
        assert_eq!(res["descDisplay"], "block", "wrapped TXT must be display:block: {res}");
        assert_eq!(res["descWhiteSpace"], "normal", "wrapped TXT must wrap: {res}");
        assert_eq!(res["footInDlg"], true, "footer FLEX must mount inside dialog FLEX: {res}");
        assert_eq!(res["footDir"], "row", "footer FLEX dir:row: {res}");
        assert_eq!(res["footJustify"], "flex-end", "footer FLEX justify:flex-end: {res}");
        assert_eq!(res["btnInFoot"], true, "BTN must mount inside footer FLEX: {res}");
        assert_eq!(res["cardAutoFound"], true, "outer auto-height FLEX with wrapped TXT must use flow layout: {res}");
        assert_eq!(res["cardAutoParentFlow"], true, "parent FLEX of auto-height card must also be flex flow: {res}");
        assert_eq!(res["listOverscroll"], "auto", "LIST overscrollBehavior must be auto: {res}");
    }

    #[test]
    fn dynamic_list_btn_percent_sizing_and_grow_in_js() {
        let Some((engine, js_bin)) = find_js_engine() else {
            return;
        };
        let src = r#"
#M_Card:Card{ id:str, title:str }
#S_cards:list<#M_Card> = [{ id: "1", title: "Tarjeta" }]
#S_picked:str = ""

#N_root:ROOT[w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:8, w:100%, h:300, bind:#S_cards]{#N_card}
#N_card:FLEX[dir:col, gap:8, w:100%]{#N_btn_full, #N_row, #N_btn_def}
#N_btn_full:BTN[w:100%, h:48, pad_x:12, r:8, bg:#2563EB]{#N_lbl_full} @tap->#S_picked=item.id
#N_lbl_full:TXT[size:14, weight:600, color:#FFFFFF]{"{item.title}"}
#N_row:FLEX[dir:row, gap:8, w:100%, h:44]{#N_btn_half, #N_btn_grow}
#N_btn_half:BTN[w:50%, h:100%, r:8, bg:#16A34A]{#N_lbl_half} @tap->#S_picked=item.id
#N_lbl_half:TXT[size:13, weight:600, color:#FFFFFF]{"Mitad"}
#N_btn_grow:BTN[w:0, h:40, grow:1, r:8, bg:#475569]{#N_lbl_grow} @tap->#S_picked=item.id
#N_lbl_grow:TXT[size:13, weight:600, color:#FFFFFF]{"Grow"}
#N_btn_def:BTN[bg:#0F172A, r:6]{#N_lbl_def} @tap->#S_picked=item.id
#N_lbl_def:TXT[size:12, weight:500, color:#FFFFFF]{"Def"}
"#;
        let prog = aion_parser::parse_program(src).expect("parse dynamic btn pct app");
        let vp = aion_runtime_ui::Viewport { name: "desktop", width: 800.0, height: 600.0 };
        let signals = aion_runtime_ui::SignalStore::from_program(&prog);
        let layout = aion_runtime_ui::compute_layout(&prog, vp, Some(&signals)).expect("compute layout");
        let wasm_html = crate::web_build::generate_wasm_html_for_test("TestBtnPct", "0.2.0+1", "0.2.0");
        let runtime_js = extract_wasm_script(&wasm_html).expect("extract wasm script");

        let out_dir = std::env::temp_dir().join(format!("aion_dyn_btn_pct_js_{}", std::process::id()));
        let _ = fs::remove_dir_all(&out_dir);
        fs::create_dir_all(&out_dir).expect("mkdir");
        let bundle_json = serde_json::to_string(&json!({
            "program": prog,
            "layout": layout,
            "signals": {
                "#S_cards": [{ "id": "1", "title": "Tarjeta" }],
                "#S_picked": ""
            }
        }))
        .expect("serialize bundle");
        let bundle_path = out_dir.join("bundle.json");
        fs::write(&bundle_path, &bundle_json).expect("write bundle");
        let bundle_path_js = serde_json::to_string(&bundle_path.display().to_string()).unwrap();
        let io_preamble = match engine {
            JsEngine::Jsc => format!("const __emit = print;\nconst __bundleRaw = read({bundle_path_js});"),
            JsEngine::Node => format!("const __emit = console.log;\nconst __bundleRaw = require('fs').readFileSync({bundle_path_js}, 'utf8');"),
        };

        let runner_js = format!(
            r##"
{io_preamble}
function __makeEl(tag) {{
  return {{
    tagName: String(tag || 'div').toUpperCase(),
    className: '',
    style: {{ setProperty(k, v) {{ this[k] = v; }} }},
    dataset: {{}},
    attributes: {{}},
    children: [],
    parentNode: null,
    textContent: '',
    innerHTML: '',
    scrollTop: 0,
    scrollLeft: 0,
    clientWidth: 800,
    clientHeight: 600,
    offsetWidth: 120,
    offsetHeight: 48,
    setAttribute(k, v) {{ this.attributes[k] = String(v); }},
    getAttribute(k) {{ return this.attributes[k] ?? null; }},
    removeAttribute(k) {{ delete this.attributes[k]; }},
    addEventListener() {{}},
    appendChild(ch) {{
      if (ch && ch._isFragment) {{
        for (const c of ch.children) {{ c.parentNode = this; this.children.push(c); }}
        ch.children = [];
        return ch;
      }}
      if (ch) {{ ch.parentNode = this; this.children.push(ch); }}
      return ch;
    }},
    replaceChildren(...nodes) {{
      this.children = [];
      for (const n of nodes) this.appendChild(n);
    }},
    querySelector() {{ return null; }},
    querySelectorAll() {{ return []; }},
    remove() {{}},
  }};
}}
var __stageEl = __makeEl('div');
var __toastEl = __makeEl('div');
var location = {{ pathname: '/', hash: '' }};
var window = {{ innerWidth: 800, innerHeight: 600, devicePixelRatio: 1, addEventListener() {{}} }};
var document = {{
  body: __makeEl('body'),
  activeElement: null,
  addEventListener() {{}},
  getElementById(id) {{ return id === 'stage' ? __stageEl : __toastEl; }},
  createElement(tag) {{ return __makeEl(tag); }},
  createElementNS(_ns, tag) {{ return __makeEl(tag); }},
  createDocumentFragment() {{ return {{ _isFragment: true, children: [], appendChild(c) {{ this.children.push(c); return c; }} }}; }},
}};
var localStorage = {{ getItem() {{ return null; }}, setItem() {{}}, removeItem() {{}} }};
var sessionStorage = {{ getItem() {{ return null; }}, setItem() {{}} }};
var navigator = {{}};
var requestAnimationFrame = (fn) => {{ fn(); return 1; }};
{runtime_js}
const __parsed = JSON.parse(__bundleRaw);
bundle = {{ program: __parsed.program, icons: {{}} }};
const __layoutJson = JSON.stringify(__parsed.layout);
const __signalsJson = JSON.stringify(__parsed.signals);
wasmApp = {{
  signals_json() {{ return __signalsJson; }},
  compute_layout_json() {{ return __layoutJson; }},
  set_active_computed() {{}},
}};
initProgramCaches();
renderStage();
const btns = [];
(function walk(el) {{
  if (el.tagName === 'BUTTON') btns.push(el);
  for (const c of (el.children || [])) walk(c);
}})(__stageEl);
__emit(JSON.stringify(btns.map(b => ({{
  text: (b.children[0]?.textContent || ''),
  width: b.style.width,
  height: b.style.height,
  boxSizing: b.style.boxSizing,
  padding: b.style.padding,
  flexGrow: b.style.flexGrow,
  flexShrink: b.style.flexShrink,
  minWidth: b.style.minWidth,
}}))));
"##
        );
        let runner_path = out_dir.join("check_btn_pct.js");
        fs::write(&runner_path, &runner_js).expect("write runner");
        let output = Command::new(&js_bin).arg(&runner_path).output().expect("run js");
        let _ = fs::remove_dir_all(&out_dir);
        assert!(
            output.status.success(),
            "dynamic BTN percent JS test failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let json_line = stdout.lines().rev().find(|l| l.trim_start().starts_with('[')).expect("json array");
        let btns: Vec<Value> = serde_json::from_str(json_line).expect("parse json");
        let by_text = |t: &str| btns.iter().find(|b| b["text"] == t).unwrap_or_else(|| panic!("missing btn {t}: {btns:?}"));

        let full = by_text("Tarjeta");
        assert_eq!(full["width"], "100%", "BTN[w:100%] must emit width:100% (not 100px): {full}");
        assert_eq!(full["height"], "48px", "BTN[h:48] must emit height:48px: {full}");
        assert_eq!(full["boxSizing"], "border-box", "BTN must set boxSizing:border-box: {full}");
        assert_eq!(full["padding"], "0px 12px", "BTN[pad_x:12] must emit padding:0px 12px: {full}");
        assert_eq!(full["flexShrink"], "0", "BTN without grow must keep flexShrink:0: {full}");

        let half = by_text("Mitad");
        assert_eq!(half["width"], "50%", "BTN[w:50%] must emit width:50%: {half}");
        assert_eq!(half["height"], "100%", "BTN[h:100%] must emit height:100%: {half}");
        assert_eq!(half["boxSizing"], "border-box", "half BTN must set boxSizing:border-box: {half}");

        let grow = by_text("Grow");
        assert_eq!(grow["width"], "0px", "BTN[w:0, grow:1] must emit width:0px: {grow}");
        assert_eq!(grow["height"], "40px", "BTN[h:40] must emit height:40px: {grow}");
        assert_eq!(grow["flexGrow"], "1", "BTN[grow:1] must emit flexGrow:1: {grow}");
        assert_eq!(grow["flexShrink"], "1", "BTN[grow:1] must emit flexShrink:1: {grow}");
        assert_eq!(grow["minWidth"], "0", "BTN[grow:1] must emit minWidth:0: {grow}");

        let def = by_text("Def");
        assert_eq!(def["width"], "auto", "BTN without w must size to auto (intrinsic content): {def}");
        assert_eq!(def["height"], "32px", "BTN without h must fall back to 32px: {def}");
        assert_eq!(def["boxSizing"], "border-box", "default BTN must set boxSizing:border-box: {def}");
    }

    #[test]
    fn dynamic_list_ring_and_txt_grow_in_js() {
        let Some((engine, js_bin)) = find_js_engine() else {
            return;
        };
        let src = r##"
#M_Metric:Metric{ id:str, title:str, pct:f64, col:str, track:str, lbl:str }
#S_rows:list<#M_Metric> = [{ id: "1", title: "Progreso", pct: 75.0, col: "#16A34A", track: "#E2E8F0", lbl: "75%" }]
#C_mod_ok:i32 = (10 + 5) % 12
#C_mod_zero:i32 = 10 % 0

#N_root:ROOT[w:100%, h:100%, bg:#F8FAFC]{#N_list}
#N_list:LIST[dir:col, gap:8, w:100%, h:200, bind:#S_rows]{#N_row}
#N_row:FLEX[dir:row, align:center, gap:8, w:100%, h:60]{#N_ring, #N_title}
#N_ring:RING[size:48, thickness:6, track:item.track, fill:item.col, bind:item.pct, label:item.lbl]
#N_title:TXT[size:14, weight:600, color:#0F172A, grow:1, w:0]{"{item.title}"}
"##;
        let prog = aion_parser::parse_program(src).expect("parse ring+grow app");
        let vp = aion_runtime_ui::Viewport { name: "desktop", width: 800.0, height: 600.0 };
        let signals = aion_runtime_ui::SignalStore::from_program(&prog);
        let layout = aion_runtime_ui::compute_layout(&prog, vp, Some(&signals)).expect("compute layout");
        let wasm_html = crate::web_build::generate_wasm_html_for_test("TestRingGrow", "0.2.0+1", "0.2.0");
        let runtime_js = extract_wasm_script(&wasm_html).expect("extract wasm script");

        let out_dir = std::env::temp_dir().join(format!("aion_dyn_ring_js_{}", std::process::id()));
        let _ = fs::remove_dir_all(&out_dir);
        fs::create_dir_all(&out_dir).expect("mkdir");
        let bundle_json = serde_json::to_string(&json!({
            "program": prog,
            "layout": layout,
            "signals": {
                "#S_rows": [{ "id": "1", "title": "Progreso", "pct": 75.0, "col": "#16A34A", "track": "#E2E8F0", "lbl": "75%" }],
                "#C_mod_ok": 3,
                "#C_mod_zero": 0
            }
        }))
        .expect("serialize bundle");
        let bundle_path = out_dir.join("bundle.json");
        fs::write(&bundle_path, &bundle_json).expect("write bundle");
        let bundle_path_js = serde_json::to_string(&bundle_path.display().to_string()).unwrap();
        let io_preamble = match engine {
            JsEngine::Jsc => format!("const __emit = print;\nconst __bundleRaw = read({bundle_path_js});"),
            JsEngine::Node => format!("const __emit = console.log;\nconst __bundleRaw = require('fs').readFileSync({bundle_path_js}, 'utf8');"),
        };

        let runner_js = format!(
            r##"
{io_preamble}
function __makeEl(tag) {{
  return {{
    tagName: String(tag || 'div').toUpperCase(),
    className: '',
    style: {{ setProperty(k, v) {{ this[k] = v; }} }},
    dataset: {{}},
    attributes: {{}},
    children: [],
    parentNode: null,
    textContent: '',
    innerHTML: '',
    scrollTop: 0,
    scrollLeft: 0,
    clientWidth: 800,
    clientHeight: 600,
    offsetWidth: 48,
    offsetHeight: 48,
    setAttribute(k, v) {{ this.attributes[k] = String(v); }},
    getAttribute(k) {{ return this.attributes[k] ?? null; }},
    removeAttribute(k) {{ delete this.attributes[k]; }},
    addEventListener() {{}},
    appendChild(ch) {{
      if (ch && ch._isFragment) {{
        for (const c of ch.children) {{ c.parentNode = this; this.children.push(c); }}
        ch.children = [];
        return ch;
      }}
      if (ch) {{ ch.parentNode = this; this.children.push(ch); }}
      return ch;
    }},
    replaceChildren(...nodes) {{
      this.children = [];
      for (const n of nodes) this.appendChild(n);
    }},
    querySelector() {{ return null; }},
    querySelectorAll() {{ return []; }},
    remove() {{}},
  }};
}}
var __stageEl = __makeEl('div');
var __toastEl = __makeEl('div');
var location = {{ pathname: '/', hash: '' }};
var window = {{ innerWidth: 800, innerHeight: 600, devicePixelRatio: 1, addEventListener() {{}} }};
var document = {{
  body: __makeEl('body'),
  activeElement: null,
  addEventListener() {{}},
  getElementById(id) {{ return id === 'stage' ? __stageEl : __toastEl; }},
  createElement(tag) {{ return __makeEl(tag); }},
  createElementNS(_ns, tag) {{ return __makeEl(tag); }},
  createDocumentFragment() {{ return {{ _isFragment: true, children: [], appendChild(c) {{ this.children.push(c); return c; }} }}; }},
}};
var localStorage = {{ getItem() {{ return null; }}, setItem() {{}}, removeItem() {{}} }};
var sessionStorage = {{ getItem() {{ return null; }}, setItem() {{}} }};
var navigator = {{}};
var requestAnimationFrame = (fn) => {{ fn(); return 1; }};
{runtime_js}
const __parsed = JSON.parse(__bundleRaw);
bundle = {{ program: __parsed.program, icons: {{}} }};
const __layoutJson = JSON.stringify(__parsed.layout);
const __signalsJson = JSON.stringify(__parsed.signals);
wasmApp = {{
  signals_json() {{ return __signalsJson; }},
  compute_layout_json() {{ return __layoutJson; }},
  set_active_computed() {{}},
}};
initProgramCaches();
renderStage();
let ringEl = null;
let growTxt = null;
(function walk(el) {{
  if (el.className && el.className.includes('aion-ring')) ringEl = el;
  if (el.tagName === 'SPAN' && el.textContent === 'Progreso') growTxt = el;
  for (const c of (el.children || [])) walk(c);
}})(__stageEl);
const modRes = evalExpr({{ kind: {{ expr_kind: 'binary', value: {{ op: 'Mod', left: {{ kind: {{ expr_kind: 'int', value: 15 }} }}, right: {{ kind: {{ expr_kind: 'int', value: 12 }} }} }} }} }}, null, null);
const modZero = evalExpr({{ kind: {{ expr_kind: 'binary', value: {{ op: 'Mod', left: {{ kind: {{ expr_kind: 'int', value: 15 }} }}, right: {{ kind: {{ expr_kind: 'int', value: 0 }} }} }} }} }}, null, null);
__emit(JSON.stringify({{
  ringFound: !!ringEl,
  ringW: ringEl?.style.width,
  ringH: ringEl?.style.height,
  ringBg: ringEl?.children[0]?.style.background,
  ringMask: ringEl?.children[0]?.style.mask,
  ringLabel: ringEl?.children[1]?.textContent,
  txtFound: !!growTxt,
  txtFlexGrow: growTxt?.style.flexGrow,
  txtFlexShrink: growTxt?.style.flexShrink,
  txtMinWidth: growTxt?.style.minWidth,
  txtWidth: growTxt?.style.width,
  modRes,
  modZero,
}}));
"##
        );
        let runner_path = out_dir.join("check_ring_grow.js");
        fs::write(&runner_path, &runner_js).expect("write runner");
        let output = Command::new(&js_bin).arg(&runner_path).output().expect("run js");
        let _ = fs::remove_dir_all(&out_dir);
        assert!(
            output.status.success(),
            "dynamic RING + TXT grow JS test failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let json_line = stdout.lines().rev().find(|l| l.trim_start().starts_with('{')).expect("json");
        let res: Value = serde_json::from_str(json_line).expect("parse json");
        assert_eq!(res["ringFound"], true, "RING must render inside LIST: {res}");
        assert_eq!(res["ringW"], "48px", "RING width: {res}");
        assert_eq!(res["ringH"], "48px", "RING height: {res}");
        assert_eq!(res["ringBg"], "conic-gradient(#16A34A 270deg, #E2E8F0 0)", "RING conic-gradient from item.*: {res}");
        assert_eq!(res["ringLabel"], "75%", "RING centered label from item.*: {res}");
        assert_eq!(res["txtFound"], true, "grow TXT must render: {res}");
        assert_eq!(res["txtFlexGrow"], "1", "TXT flexGrow: {res}");
        assert_eq!(res["txtFlexShrink"], "1", "TXT flexShrink: {res}");
        assert_eq!(res["txtMinWidth"], "0", "TXT minWidth: {res}");
        assert_eq!(res["txtWidth"], "0px", "TXT width:0px: {res}");
        assert_eq!(res["modRes"], 3, "JS Mod 15 % 12 must be 3: {res}");
        assert_eq!(res["modZero"], 0, "JS Mod 15 % 0 must be 0: {res}");
    }

    #[test]
    fn incremental_dom_reconciler_preserves_siblings_and_input_focus() {
        let Some((_engine, js_bin)) = find_js_engine() else {
            return;
        };
        let src = r#"
#S_count:i32 = 1
#S_name:str = "Alice"
#S_show:bool = true
#C_doubled:i32 = #S_count * 2
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, gap:8, w:100%]{#N_static, #N_count_lbl, #N_inp, #N_btn, #N_opt}
#N_static:TXT[size:14, weight:500, color:#0F172A]{"Static sibling"}
#N_count_lbl:TXT[size:14, weight:600, color:#0F172A]{"Count: {#S_count} (x2={#C_doubled})"}
#N_inp:INP[w:100%, h:40, r:8, bg:#FFFFFF, bind:#S_name]{"Name"}
#N_btn:BTN[w:120, h:40, r:8, bg:#2563EB]{#N_btn_lbl}
#N_btn_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"OK"}
#N_opt:TXT[size:12, weight:400, color:#64748B, visible:#S_show]{"Toggleable"}
"#;
        let prog = aion_parser::parse_program(src).expect("parse reconciler app");
        let vp_m = aion_runtime_ui::Viewport::MOBILE;
        let vp_d = aion_runtime_ui::Viewport::DESKTOP;
        let sigs = aion_runtime_ui::SignalStore::from_program(&prog);
        let lm = aion_runtime_ui::compute_layout(&prog, vp_m, Some(&sigs)).expect("mobile layout");
        let ld = aion_runtime_ui::compute_layout(&prog, vp_d, Some(&sigs)).expect("desktop layout");
        let html = crate::web_build::generate_prod_html_for_test("TestReconcile", "0.2.0+1", "0.2.0");
        let runtime_js = extract_web_script(&html).expect("extract web script");

        let out_dir = std::env::temp_dir().join(format!("aion_reconcile_{}", std::process::id()));
        let _ = fs::remove_dir_all(&out_dir);
        fs::create_dir_all(&out_dir).expect("mkdir");
        let bundle_path = out_dir.join("bundle.json");
        fs::write(&bundle_path, serde_json::to_string(&json!({
            "program": prog,
            "layouts": { "mobile": lm, "desktop": ld },
            "signals": { "#S_count": 1, "#S_name": "Alice", "#S_show": true, "#C_doubled": 2 }
        })).unwrap()).expect("write bundle");
        let bundle_path_js = serde_json::to_string(&bundle_path.display().to_string()).unwrap();

        let runner_js = format!(
            r##"
const __emit = print;
const __bundleRaw = read({bundle_path_js});
let __innerHtmlClears = 0;
function __makeEl(tag) {{
  let _inner = '';
  const el = {{
    tagName: String(tag || 'div').toUpperCase(),
    className: '',
    style: {{ setProperty(k,v){{this[k]=v;}}, removeProperty(k){{delete this[k];}} }},
    dataset: {{}},
    attributes: {{}},
    children: [],
    parentNode: null,
    textContent: '',
    value: '',
    set innerHTML(v) {{ if (v === '') __innerHtmlClears++; _inner = v; this.children = []; }},
    get innerHTML() {{ return _inner; }},
    setAttribute(k, v) {{ this.attributes[k] = String(v); }},
    getAttribute(k) {{ return this.attributes[k] ?? null; }},
    addEventListener() {{}},
    removeEventListener() {{}},
    appendChild(c) {{
      if (c && c._isFragment) {{ for (const x of c.children) this.appendChild(x); return c; }}
      c.parentNode = this;
      this.children.push(c);
      return c;
    }},
    remove() {{
      if (this.parentNode) {{
        this.parentNode.children = this.parentNode.children.filter(x => x !== this);
        this.parentNode = null;
      }}
    }},
    replaceChildren() {{ this.children = []; }},
    focus() {{ document.activeElement = this; }},
    querySelector(sel) {{ return null; }},
    querySelectorAll() {{ return []; }},
    getBoundingClientRect() {{ return {{ width: 320, height: 240, left: 0, top: 0 }}; }},
    classList: {{ add(){{}}, remove(){{}}, toggle(){{}} }},
  }};
  return el;
}}
var __stageEl = __makeEl('div');
var __toastEl = __makeEl('div');
var location = {{ pathname: '/', hash: '' }};
var window = {{ innerWidth: 1280, innerHeight: 800, devicePixelRatio: 1, addEventListener() {{}} }};
var document = {{
  body: __makeEl('body'),
  activeElement: null,
  addEventListener() {{}},
  getElementById(id) {{ return id === 'stage' ? __stageEl : __toastEl; }},
  createElement(tag) {{ return __makeEl(tag); }},
  createElementNS(_ns, tag) {{ return __makeEl(tag); }},
  createDocumentFragment() {{ return {{ _isFragment: true, children: [], appendChild(c) {{ this.children.push(c); return c; }} }}; }},
  querySelectorAll() {{ return []; }},
}};
var localStorage = {{ getItem() {{ return null; }}, setItem() {{}}, removeItem() {{}} }};
var sessionStorage = {{ getItem() {{ return null; }}, setItem() {{}} }};
var navigator = {{}};
function setTimeout() {{ return 0; }}
function clearTimeout() {{}}
function requestAnimationFrame(fn) {{ fn(); return 1; }}
{runtime_js}
bundle = JSON.parse(__bundleRaw);
signals = JSON.parse(JSON.stringify(bundle.signals));
initProgramCaches();
initPersisted();
renderStage();

const clearsAfterMount = __innerHtmlClears;
const staticBefore = mountedNodes.get('#N_static');
const countBefore = mountedNodes.get('#N_count_lbl');
const inpBefore = mountedNodes.get('#N_inp');
const btnBefore = mountedNodes.get('#N_btn');
const optBefore = mountedNodes.get('#N_opt');
document.activeElement = inpBefore;

// Reactive update on #S_count -> must NOT clear stage.innerHTML or recreate siblings/input
setSignalSafe('#S_count', 42);
renderStage();

const clearsAfterReactive = __innerHtmlClears;
const staticAfter = mountedNodes.get('#N_static');
const countAfter = mountedNodes.get('#N_count_lbl');
const inpAfter = mountedNodes.get('#N_inp');
const btnAfter = mountedNodes.get('#N_btn');
const activeSame = document.activeElement === inpBefore;

// Visibility toggle on #S_show -> surgical unmount WITHOUT clearing stage.innerHTML
setSignalSafe('#S_show', false);
renderStage();
const optAfterHide = mountedNodes.has('#N_opt');
const clearsAfterHide = __innerHtmlClears - clearsAfterMount;
const activeAfterHide = document.activeElement === inpBefore;

// Visibility restore on #S_show -> surgical remount WITHOUT clearing stage.innerHTML
setSignalSafe('#S_show', true);
renderStage();
const optAfterShow = mountedNodes.has('#N_opt');
const clearsAfterShow = __innerHtmlClears - clearsAfterMount;
const activeAfterShow = document.activeElement === inpBefore;

__emit(JSON.stringify({{
  clearsOnMount: clearsAfterMount,
  clearsOnReactive: clearsAfterReactive - clearsAfterMount,
  clearsAfterHide,
  clearsAfterShow,
  sameStatic: staticBefore === staticAfter,
  sameCountEl: countBefore === countAfter,
  sameInp: inpBefore === inpAfter,
  sameBtn: btnBefore === btnAfter,
  activeSame,
  activeAfterHide,
  activeAfterShow,
  countText: countAfter?.textContent || '',
  optBefore: !!optBefore,
  optAfterHide,
  optAfterShow,
}}));
"##
        );
        let runner_path = out_dir.join("reconcile.js");
        fs::write(&runner_path, &runner_js).expect("write runner");
        let output = Command::new(&js_bin).arg(&runner_path).output().expect("run js");
        let _ = fs::remove_dir_all(&out_dir);
        assert!(
            output.status.success(),
            "reconciler JS test failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let json_line = stdout.lines().rev().find(|l| l.trim_start().starts_with('{')).expect("json");
        let res: Value = serde_json::from_str(json_line).expect("parse json");
        assert_eq!(res["clearsOnReactive"], 0, "reactive update must not clear stage.innerHTML: {res}");
        assert_eq!(res["clearsAfterHide"], 0, "visible:false must surgically unmount without clearing stage.innerHTML: {res}");
        assert_eq!(res["clearsAfterShow"], 0, "visible:true must surgically remount without clearing stage.innerHTML: {res}");
        assert_eq!(res["sameStatic"], true, "unrelated sibling node must keep exact DOM identity: {res}");
        assert_eq!(res["sameCountEl"], true, "updated TXT node must patch in place: {res}");
        assert_eq!(res["sameInp"], true, "focused INP must keep exact DOM identity: {res}");
        assert_eq!(res["sameBtn"], true, "BTN sibling must keep exact DOM identity: {res}");
        assert_eq!(res["activeSame"], true, "document.activeElement must stay on focused INP: {res}");
        assert_eq!(res["activeAfterHide"], true, "focus must survive visible:false: {res}");
        assert_eq!(res["activeAfterShow"], true, "focus must survive visible:true: {res}");
        assert_eq!(res["countText"], "Count: 42 (x2=84)", "computed + signal text must update: {res}");
        assert_eq!(res["optBefore"], true);
        assert_eq!(res["optAfterHide"], false, "hidden node must unmount: {res}");
        assert_eq!(res["optAfterShow"], true, "shown node must remount: {res}");
    }

    #[test]
    fn reconciler_short_signal_ids_modal_surgical_and_router_screen_title() {
        let Some((_engine, js_bin)) = find_js_engine() else {
            return;
        };
        let src = r#"
#S0:i32 = 3
#S1:bool = false
#C0:i32 = #S0 * 10
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_router, #N_modal}
#N_router:ROUTER[initial:#N_home]{#N_home, #N_settings}
#N_home:FLEX[dir:col, gap:8, title:"Inicio"]{ #N_val, #N_sib }
#N_val:TXT[size:14, weight:600, color:#0F172A]{"S0={#S0} C0={#C0}"}
#N_sib:TXT[size:14, weight:400, color:#334155]{"Sibling"}
#N_settings:FLEX[dir:col, gap:8, title:"Configuracion"]{ #N_stxt }
#N_stxt:TXT[size:14, weight:500, color:#0F172A]{"Settings"}
#N_modal:MODAL[open:#S1, sheet:center]{ #N_dlg }
#N_dlg:FLEX[dir:col, pad:16, bg:#FFFFFF, r:12, w:300]{ #N_mtxt }
#N_mtxt:TXT[size:14, weight:600, color:#0F172A]{"Dialog"}
"#;
        let prog = aion_parser::parse_program(src).expect("parse short-id app");
        let sigs = aion_runtime_ui::SignalStore::from_program(&prog);
        let lm = aion_runtime_ui::compute_layout(&prog, aion_runtime_ui::Viewport::MOBILE, Some(&sigs)).expect("mobile");
        let ld = aion_runtime_ui::compute_layout(&prog, aion_runtime_ui::Viewport::DESKTOP, Some(&sigs)).expect("desktop");
        let html = crate::web_build::generate_prod_html_for_test("MyApp", "0.2.0+1", "0.2.0");
        let runtime_js = extract_web_script(&html).expect("extract web script");

        let out_dir = std::env::temp_dir().join(format!("aion_short_id_{}", std::process::id()));
        let _ = fs::remove_dir_all(&out_dir);
        fs::create_dir_all(&out_dir).expect("mkdir");
        let bundle_path = out_dir.join("bundle.json");
        fs::write(&bundle_path, serde_json::to_string(&json!({
            "appName": "MyApp",
            "program": prog,
            "layouts": { "mobile": lm, "desktop": ld },
            "signals": { "#S0": 3, "#S1": false, "#C0": 30 }
        })).unwrap()).expect("write bundle");
        let bundle_path_js = serde_json::to_string(&bundle_path.display().to_string()).unwrap();

        let runner_js = format!(
            r##"
const __emit = print;
const __bundleRaw = read({bundle_path_js});
let __clears = 0;
function __makeEl(tag) {{
  let _inner = '';
  return {{
    tagName: String(tag || 'div').toUpperCase(),
    className: '',
    style: {{ setProperty(k,v){{this[k]=v;}}, removeProperty(k){{delete this[k];}} }},
    dataset: {{}},
    attributes: {{}},
    children: [],
    parentNode: null,
    textContent: '',
    value: '',
    set innerHTML(v) {{ if (v === '') __clears++; _inner = v; this.children = []; }},
    get innerHTML() {{ return _inner; }},
    setAttribute(k, v) {{ this.attributes[k] = String(v); }},
    getAttribute(k) {{ return this.attributes[k] ?? null; }},
    addEventListener() {{}},
    removeEventListener() {{}},
    appendChild(c) {{
      if (c && c._isFragment) {{ for (const x of c.children) this.appendChild(x); return c; }}
      c.parentNode = this;
      this.children.push(c);
      return c;
    }},
    insertBefore(c, ref) {{
      c.parentNode = this;
      const i = this.children.indexOf(ref);
      if (i >= 0) this.children.splice(i, 0, c);
      else this.children.push(c);
      return c;
    }},
    remove() {{
      if (this.parentNode) {{
        this.parentNode.children = this.parentNode.children.filter(x => x !== this);
        this.parentNode = null;
      }}
    }},
    replaceChildren() {{ this.children = []; }},
    focus() {{ document.activeElement = this; }},
    querySelector() {{ return null; }},
    querySelectorAll() {{ return []; }},
    getBoundingClientRect() {{ return {{ width: 320, height: 240, left: 0, top: 0 }}; }},
    classList: {{ add(){{}}, remove(){{}}, toggle(){{}} }},
  }};
}}
var __stageEl = __makeEl('div');
var __toastEl = __makeEl('div');
var location = {{ pathname: '/', hash: '', search: '' }};
var window = {{ innerWidth: 1280, innerHeight: 800, devicePixelRatio: 1, location, history: {{ pushState() {{}} }}, addEventListener() {{}} }};
var document = {{
  title: 'MyApp',
  body: __makeEl('body'),
  activeElement: null,
  addEventListener() {{}},
  getElementById(id) {{ return id === 'stage' ? __stageEl : __toastEl; }},
  createElement(tag) {{ return __makeEl(tag); }},
  createElementNS(_ns, tag) {{ return __makeEl(tag); }},
  createDocumentFragment() {{ return {{ _isFragment: true, children: [], appendChild(c) {{ this.children.push(c); return c; }} }}; }},
  querySelectorAll() {{ return []; }},
}};
var localStorage = {{ getItem() {{ return null; }}, setItem() {{}}, removeItem() {{}} }};
var sessionStorage = {{ getItem() {{ return null; }}, setItem() {{}} }};
var navigator = {{}};
function setTimeout() {{ return 0; }}
function clearTimeout() {{}}
function requestAnimationFrame(fn) {{ fn(); return 1; }}
{runtime_js}
bundle = JSON.parse(__bundleRaw);
signals = JSON.parse(JSON.stringify(bundle.signals));
initProgramCaches();
initPersisted();
renderStage();

const clearsMount = __clears;
const sibBefore = mountedNodes.get('#N_sib');
const titleInit = document.title;

// 1. Short ID #S0 -> #C0 reactive update (no innerHTML clear)
setSignalSafe('#S0', 7);
renderStage();
const shortText = mountedNodes.get('#N_val')?.textContent || '';
const clearsAfterS0 = __clears - clearsMount;
const sibSameAfterS0 = mountedNodes.get('#N_sib') === sibBefore;

// 2. MODAL open/close surgical mount/unmount (no innerHTML clear)
setSignalSafe('#S1', true);
renderStage();
const modalOpenMounted = mountedNodes.has('#N_modal');
const clearsAfterModalOpen = __clears - clearsMount;
setSignalSafe('#S1', false);
renderStage();
const modalCloseMounted = mountedNodes.has('#N_modal');
const clearsAfterModalClose = __clears - clearsMount;
const sibSameAfterModal = mountedNodes.get('#N_sib') === sibBefore;

// 3. FLEX[title:"..."] updates document.title on navigateTo
navigateTo('#N_settings');
const titleAfterNav = document.title;

__emit(JSON.stringify({{
  titleInit,
  titleAfterNav,
  shortText,
  clearsAfterS0,
  sibSameAfterS0,
  modalOpenMounted,
  clearsAfterModalOpen,
  modalCloseMounted,
  clearsAfterModalClose,
  sibSameAfterModal,
}}));
"##
        );
        let runner_path = out_dir.join("short_id.js");
        fs::write(&runner_path, &runner_js).expect("write runner");
        let output = Command::new(&js_bin).arg(&runner_path).output().expect("run js");
        let _ = fs::remove_dir_all(&out_dir);
        assert!(
            output.status.success(),
            "short-id/modal/title JS test failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let json_line = stdout.lines().rev().find(|l| l.trim_start().starts_with('{')).expect("json");
        let res: Value = serde_json::from_str(json_line).expect("parse json");
        assert_eq!(res["titleInit"], "MyApp · Inicio", "initial screen FLEX[title] must set document.title: {res}");
        assert_eq!(res["titleAfterNav"], "MyApp · Configuracion", "navigateTo must use target FLEX[title]: {res}");
        assert_eq!(res["shortText"], "S0=7 C0=70", "short IDs #S0/#C0 must reconcile incrementally: {res}");
        assert_eq!(res["clearsAfterS0"], 0, "short ID update must not clear stage.innerHTML: {res}");
        assert_eq!(res["sibSameAfterS0"], true, "sibling identity preserved on #S0 update: {res}");
        assert_eq!(res["modalOpenMounted"], true, "MODAL must mount when open:true: {res}");
        assert_eq!(res["clearsAfterModalOpen"], 0, "opening MODAL must not clear stage.innerHTML: {res}");
        assert_eq!(res["modalCloseMounted"], false, "MODAL must unmount when open:false: {res}");
        assert_eq!(res["clearsAfterModalClose"], 0, "closing MODAL must not clear stage.innerHTML: {res}");
        assert_eq!(res["sibSameAfterModal"], true, "sibling identity preserved across MODAL toggle: {res}");
    }

    #[test]
    fn fluid_css_layout_multi_viewport_examples() {
        let Some((_engine, js_bin)) = find_js_engine() else {
            return;
        };
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let examples = [
            "examples/task_tracker_v02.aion",
            "examples/ui_advanced_v02.aion",
            "examples/ui_kit_showcase.aion",
        ];
        let viewports = [(360, 800), (768, 1024), (1024, 768), (1440, 900), (2560, 1440)];
        let html = crate::web_build::generate_prod_html_for_test("TestFluid", "0.2.0+1", "0.2.0");
        let runtime_js = extract_web_script(&html).expect("extract web script");

        let out_dir = std::env::temp_dir().join(format!("aion_fluid_vp_{}", std::process::id()));
        let _ = fs::remove_dir_all(&out_dir);
        fs::create_dir_all(&out_dir).expect("mkdir");

        for ex_rel in examples {
            let ex_path = root.join(ex_rel);
            let prog = aion_parser::parse_file_with_includes(&ex_path)
                .unwrap_or_else(|e| panic!("parse {ex_rel}: {e:?}"));
            let lowered = aion_ir::LoweredProgram::for_ui_target(&prog)
                .unwrap_or_else(|e| panic!("lower {ex_rel}: {e:?}"));
            let prog = lowered.as_program();
            let sigs = aion_runtime_ui::SignalStore::from_program(prog);
            let mut sig_map = serde_json::Map::new();
            for n in &prog.nodes {
                if matches!(n.kind, aion_ast::NodeKind::Signal(_) | aion_ast::NodeKind::Computed(_)) {
                    if let Some(v) = sigs.get(&n.id) {
                        sig_map.insert(n.id.as_str().to_string(), serde_json::to_value(v).unwrap_or(Value::Null));
                    }
                }
            }
            let lm = aion_runtime_ui::compute_layout(prog, aion_runtime_ui::Viewport::MOBILE, Some(&sigs)).expect("mobile");
            let ld = aion_runtime_ui::compute_layout(prog, aion_runtime_ui::Viewport::DESKTOP, Some(&sigs)).expect("desktop");
            let bundle_path = out_dir.join(format!("{}.json", ex_path.file_stem().unwrap().to_string_lossy()));
            fs::write(&bundle_path, serde_json::to_string(&json!({
                "program": prog,
                "layouts": { "mobile": lm, "desktop": ld },
                "signals": sig_map,
                "icons": {},
            })).unwrap()).expect("write bundle");
            let bundle_path_js = serde_json::to_string(&bundle_path.display().to_string()).unwrap();
            let vps_json = serde_json::to_string(&viewports).unwrap();

            let runner_js = format!(
                r##"
const __emit = print;
const __bundleRaw = read({bundle_path_js});
const __vps = {vps_json};
function __makeEl(tag) {{
  return {{
    tagName: String(tag || 'div').toUpperCase(),
    className: '',
    style: {{ setProperty(k,v){{this[k]=v;}}, removeProperty(k){{delete this[k];}} }},
    dataset: {{}},
    attributes: {{}},
    children: [],
    parentNode: null,
    textContent: '',
    value: '',
    innerHTML: '',
    setAttribute(k, v) {{ this.attributes[k] = String(v); }},
    getAttribute(k) {{ return this.attributes[k] ?? null; }},
    addEventListener() {{}},
    appendChild(c) {{
      if (c && c._isFragment) {{ for (const x of c.children) this.appendChild(x); return c; }}
      c.parentNode = this;
      this.children.push(c);
      return c;
    }},
    remove() {{}},
    replaceChildren() {{ this.children = []; }},
    querySelector() {{ return null; }},
    querySelectorAll() {{ return []; }},
    getBoundingClientRect() {{ return {{ width: 320, height: 240, left: 0, top: 0 }}; }},
    classList: {{ add(){{}}, remove(){{}}, toggle(){{}} }},
  }};
}}
var __stageEl = __makeEl('div');
var __toastEl = __makeEl('div');
var location = {{ pathname: '/', hash: '' }};
var window = {{ innerWidth: 1440, innerHeight: 900, devicePixelRatio: 1, addEventListener() {{}} }};
var document = {{
  body: __makeEl('body'),
  activeElement: null,
  addEventListener() {{}},
  getElementById(id) {{ return id === 'stage' ? __stageEl : __toastEl; }},
  createElement(tag) {{ return __makeEl(tag); }},
  createElementNS(_ns, tag) {{ return __makeEl(tag); }},
  createDocumentFragment() {{ return {{ _isFragment: true, children: [], appendChild(c) {{ this.children.push(c); return c; }} }}; }},
  querySelectorAll() {{ return []; }},
}};
var localStorage = {{ getItem() {{ return null; }}, setItem() {{}}, removeItem() {{}} }};
var sessionStorage = {{ getItem() {{ return null; }}, setItem() {{}} }};
var navigator = {{}};
function setTimeout() {{ return 0; }}
function clearTimeout() {{}}
function requestAnimationFrame(fn) {{ fn(); return 1; }}
{runtime_js}
bundle = JSON.parse(__bundleRaw);
signals = JSON.parse(JSON.stringify(bundle.signals));
initProgramCaches();
initPersisted();

const report = [];
for (const [vw, vh] of __vps) {{
  window.innerWidth = vw;
  window.innerHeight = vh;
  renderStage(true);
  let flexOrGrid = 0;
  let absWithoutInset = 0;
  let rootW = '';
  for (const [nid, el] of mountedNodes.entries()) {{
    const ui = programNodeMap[nid];
    if (!ui) continue;
    if (ui.widget === 'ROOT') rootW = el.style.width;
    if (ui.widget === 'ROOT' || ui.widget === 'FLEX' || ui.widget === 'NAV' || ui.widget === 'ROUTER') {{
      if (el.style.display === 'flex' || el.style.display === 'grid') flexOrGrid++;
    }}
    const hasInset = !!(getUiNamedRaw(ui, 'top') || getUiNamedRaw(ui, 'right') || getUiNamedRaw(ui, 'bottom') || getUiNamedRaw(ui, 'left'));
    if (el.style.position === 'absolute' && !hasInset && ui.widget !== 'MODAL') absWithoutInset++;
  }}
  report.push({{ vw, vh, mounted: mountedNodes.size, flexOrGrid, absWithoutInset, rootW }});
}}
__emit(JSON.stringify(report));
"##
            );
            let runner_path = out_dir.join(format!("vp_{}.js", ex_path.file_stem().unwrap().to_string_lossy()));
            fs::write(&runner_path, &runner_js).expect("write runner");
            let output = Command::new(&js_bin).arg(&runner_path).output().expect("run js");
            assert!(
                output.status.success(),
                "fluid layout test failed for {ex_rel}:\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let stdout = String::from_utf8_lossy(&output.stdout);
            let json_line = stdout.lines().rev().find(|l| l.trim_start().starts_with('[')).expect("json");
            let rows: Vec<Value> = serde_json::from_str(json_line).expect("parse json");
            assert_eq!(rows.len(), 5, "{ex_rel}: expected 5 viewport reports");
            for r in rows {
                assert!(r["mounted"].as_u64().unwrap_or(0) > 0, "{ex_rel} mounted empty: {r}");
                assert!(r["flexOrGrid"].as_u64().unwrap_or(0) > 0, "{ex_rel} must use CSS flex/grid: {r}");
                assert_eq!(r["absWithoutInset"], 0, "{ex_rel} must not use rigid position:absolute without insets: {r}");
                assert_eq!(r["rootW"], "100%", "{ex_rel} ROOT must be fluid width:100%: {r}");
            }
        }
        let _ = fs::remove_dir_all(&out_dir);
    }
}
