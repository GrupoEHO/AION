<<<<<<< HEAD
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

#[derive(Clone, Copy)]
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
    let start = html
        .find("<script>")
        .ok_or_else(|| "index.html missing <script>".to_string())?
        + "<script>".len();
    let end = html
        .rfind("</script>")
        .ok_or_else(|| "index.html missing </script>".to_string())?;
    let raw = &html[start..end];
    // Strip the browser auto-boot IIFE at the end so the harness controls scenario loading.
    let cut = raw
        .rfind("(async () => {")
        .ok_or_else(|| "index.html script missing boot IIFE".to_string())?;
    Ok(raw[..cut].to_string())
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
    children: [],
    className: '',
    textContent: '',
    innerHTML: '',
    value: '',
    appendChild(c) {{ this.children.push(c); return c; }},
    removeChild() {{}},
    addEventListener() {{}},
    setAttribute() {{}},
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

__runAll();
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
            "package android;\npublic final class R { public static final class drawable { public static final int ic_dialog_info = 1; } public static final class layout { public static final int simple_spinner_dropdown_item = 1; } }\n",
        ),
        (
            "android/os/Build.java",
            "package android.os;\npublic class Build { public static class VERSION { public static int SDK_INT = 34; } }\n",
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
            "package android.content;\npublic class ClipData { public static ClipData newPlainText(CharSequence l, CharSequence t) { return new ClipData(); } }\n",
        ),
        (
            "android/content/ClipboardManager.java",
            "package android.content;\npublic class ClipboardManager { public void setPrimaryClip(ClipData c) {} }\n",
        ),
        (
            "android/content/SharedPreferences.java",
            "package android.content;\nimport java.util.*;\npublic interface SharedPreferences {\n  String getString(String k, String def);\n  Editor edit();\n  interface Editor { Editor putString(String k, String v); Editor clear(); void apply(); }\n}\n",
        ),
        (
            "android/content/Context.java",
            "package android.content;\nimport android.content.res.AssetManager;\nimport android.content.res.Resources;\nimport java.io.File;\npublic class Context {\n  public static final int MODE_PRIVATE = 0;\n  public static final String CLIPBOARD_SERVICE = \"clipboard\";\n  public static final String VIBRATOR_SERVICE = \"vibrator\";\n  public static final String NOTIFICATION_SERVICE = \"notification\";\n  private final java.util.Map<String, String> prefsMap = new java.util.HashMap<>();\n  public SharedPreferences getSharedPreferences(String name, int mode) {\n    return new SharedPreferences() {\n      @Override public String getString(String k, String def) { return prefsMap.containsKey(k) ? prefsMap.get(k) : def; }\n      @Override public Editor edit() {\n        return new Editor() {\n          @Override public Editor putString(String k, String v) { prefsMap.put(k, v); return this; }\n          @Override public Editor clear() { prefsMap.clear(); return this; }\n          @Override public void apply() {}\n        };\n      }\n    };\n  }\n  public Object getSystemService(String name) {\n    if (NOTIFICATION_SERVICE.equals(name)) return new android.app.NotificationManager();\n    if (VIBRATOR_SERVICE.equals(name)) return new android.os.Vibrator();\n    if (CLIPBOARD_SERVICE.equals(name)) return new ClipboardManager();\n    return null;\n  }\n  public int checkSelfPermission(String p) { return android.content.pm.PackageManager.PERMISSION_GRANTED; }\n  public void requestPermissions(String[] p, int code) {}\n  public AssetManager getAssets() { return new AssetManager(); }\n  public Resources getResources() { return new Resources(); }\n  public File getDatabasePath(String name) { return new File(name); }\n}\n",
        ),
        (
            "android/content/res/AssetManager.java",
            "package android.content.res;\nimport java.io.*;\npublic class AssetManager { public InputStream open(String f) throws IOException { return new ByteArrayInputStream(new byte[0]); } }\n",
        ),
        (
            "android/util/DisplayMetrics.java",
            "package android.util;\npublic class DisplayMetrics { public int widthPixels = 390; public int heightPixels = 844; }\n",
        ),
        (
            "android/util/TypedValue.java",
            "package android.util;\npublic class TypedValue { public static final int COMPLEX_UNIT_PX = 0; }\n",
        ),
        (
            "android/content/res/Resources.java",
            "package android.content.res;\nimport android.util.DisplayMetrics;\npublic class Resources { public DisplayMetrics getDisplayMetrics() { return new DisplayMetrics(); } }\n",
        ),
        (
            "android/app/Activity.java",
            "package android.app;\nimport android.content.Context;\nimport android.os.Bundle;\nimport android.view.View;\npublic class Activity extends Context {\n  protected void onCreate(Bundle b) {}\n  protected void onDestroy() {}\n  public void setContentView(View v) {}\n  public void onRequestPermissionsResult(int req, String[] perms, int[] results) {}\n}\n",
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
            "package android.graphics;\npublic class Paint {\n  public static final int ANTI_ALIAS_FLAG = 1;\n  public enum Style { FILL, STROKE }\n  public enum Cap { ROUND }\n  public enum Join { ROUND }\n  public Paint() {}\n  public Paint(int f) {}\n  public void setStyle(Style s) {}\n  public void setColor(int c) {}\n  public void setStrokeWidth(float w) {}\n  public void setStrokeCap(Cap c) {}\n  public void setStrokeJoin(Join j) {}\n  public void setTextSize(float s) {}\n}\n",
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
            "package android.graphics;\npublic class Bitmap {}\n",
        ),
        (
            "android/graphics/BitmapFactory.java",
            "package android.graphics;\nimport java.io.InputStream;\npublic class BitmapFactory { public static Bitmap decodeStream(InputStream is) { return null; } }\n",
        ),
        (
            "android/graphics/drawable/Drawable.java",
            "package android.graphics.drawable;\npublic class Drawable {}\n",
        ),
        (
            "android/graphics/drawable/GradientDrawable.java",
            "package android.graphics.drawable;\npublic class GradientDrawable extends Drawable {\n  public void setColor(int c) {}\n  public void setCornerRadius(float r) {}\n  public void setStroke(int w, int c) {}\n}\n",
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
            "package android.view;\npublic class Gravity { public static final int CENTER = 1; public static final int CENTER_VERTICAL = 2; public static final int START = 4; public static final int TOP = 8; }\n",
        ),
        (
            "android/view/MotionEvent.java",
            "package android.view;\npublic class MotionEvent { public static final int ACTION_DOWN = 0; public static final int ACTION_MOVE = 2; public static final int ACTION_HOVER_MOVE = 7; public int getAction() { return 0; } public int getActionMasked() { return 0; } public float getX() { return 0; } public float getY() { return 0; } }\n",
        ),
        (
            "android/view/View.java",
            "package android.view;\nimport android.content.Context;\nimport android.graphics.Canvas;\nimport android.graphics.drawable.Drawable;\npublic class View {\n  public static final int VISIBLE = 0;\n  public static final int GONE = 8;\n  private int vis = VISIBLE;\n  public interface OnClickListener { void onClick(View v); }\n  public interface OnTouchListener { boolean onTouch(View v, MotionEvent e); }\n  public View(Context c) {}\n  public void setVisibility(int v) { vis = v; }\n  public int getVisibility() { return vis; }\n  public void setBackgroundColor(int c) {}\n  public void setBackground(Drawable d) {}\n  public void setPadding(int l, int t, int r, int b) {}\n  public void setClickable(boolean b) {}\n  public void setClipToOutline(boolean b) {}\n  public void setElevation(float e) {}\n  public void setStateListAnimator(Object o) {}\n  public void setOnClickListener(OnClickListener l) {}\n  public void setOnTouchListener(OnTouchListener l) {}\n  public void setLayoutParams(ViewGroup.LayoutParams lp) {}\n  public void invalidate() {}\n  public int getWidth() { return 100; }\n  public int getHeight() { return 100; }\n  protected void onDraw(Canvas c) {}\n  public boolean onTouchEvent(MotionEvent e) { return false; }\n  public boolean onHoverEvent(MotionEvent e) { return false; }\n}\n",
        ),
        (
            "android/view/ViewGroup.java",
            "package android.view;\nimport android.content.Context;\npublic class ViewGroup extends View {\n  public static class LayoutParams { public static final int MATCH_PARENT = -1; public static final int WRAP_CONTENT = -2; public LayoutParams(int w, int h) {} }\n  public ViewGroup(Context c) { super(c); }\n  public void addView(View v) {}\n  public void addView(View v, LayoutParams lp) {}\n  public void removeAllViews() {}\n}\n",
        ),
        (
            "android/widget/FrameLayout.java",
            "package android.widget;\nimport android.content.Context;\nimport android.view.ViewGroup;\npublic class FrameLayout extends ViewGroup {\n  public static class LayoutParams extends ViewGroup.LayoutParams { public int leftMargin; public int topMargin; public LayoutParams(int w, int h) { super(w, h); } }\n  public FrameLayout(Context c) { super(c); }\n}\n",
        ),
        (
            "android/widget/LinearLayout.java",
            "package android.widget;\nimport android.content.Context;\nimport android.view.ViewGroup;\npublic class LinearLayout extends ViewGroup {\n  public static final int HORIZONTAL = 0; public static final int VERTICAL = 1;\n  public static class LayoutParams extends ViewGroup.LayoutParams { public LayoutParams(int w, int h) { super(w, h); } public LayoutParams(int w, int h, float wt) { super(w, h); } }\n  public LinearLayout(Context c) { super(c); }\n  public void setOrientation(int o) {}\n  public void setGravity(int g) {}\n}\n",
        ),
        (
            "android/widget/ScrollView.java",
            "package android.widget;\nimport android.content.Context;\npublic class ScrollView extends FrameLayout { public ScrollView(Context c) { super(c); } }\n",
        ),
        (
            "android/widget/TextView.java",
            "package android.widget;\nimport android.content.Context;\nimport android.graphics.Typeface;\nimport android.text.TextUtils;\nimport android.text.TextWatcher;\nimport android.view.View;\npublic class TextView extends View {\n  private String text = \"\";\n  public TextView(Context c) { super(c); }\n  public void setText(CharSequence t) { text = t == null ? \"\" : t.toString(); }\n  public CharSequence getText() { return text; }\n  public void setHint(CharSequence h) {}\n  public void setTextSize(int unit, float sz) {}\n  public void setTextColor(int c) {}\n  public void setHintTextColor(int c) {}\n  public void setTypeface(Typeface tf, int style) {}\n  public void setGravity(int g) {}\n  public void setSingleLine(boolean b) {}\n  public void setMaxLines(int n) {}\n  public void setEllipsize(TextUtils.TruncateAt t) {}\n  public void setInputType(int t) {}\n  public void setAllCaps(boolean b) {}\n  public void addTextChangedListener(TextWatcher w) {}\n}\n",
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
            "android/widget/AdapterView.java",
            "package android.widget;\nimport android.content.Context;\nimport android.view.View;\npublic class AdapterView<T> extends View {\n  public interface OnItemSelectedListener { void onItemSelected(AdapterView<?> p, View v, int pos, long id); void onNothingSelected(AdapterView<?> p); }\n  public AdapterView(Context c) { super(c); }\n}\n",
        ),
        (
            "android/widget/ArrayAdapter.java",
            "package android.widget;\nimport android.content.Context;\nimport java.util.List;\npublic class ArrayAdapter<T> { public ArrayAdapter(Context c, int res, List<T> items) {} }\n",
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
}
=======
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

#[derive(Clone, Copy)]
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
    let start = html
        .find("<script>")
        .ok_or_else(|| "index.html missing <script>".to_string())?
        + "<script>".len();
    let end = html
        .rfind("</script>")
        .ok_or_else(|| "index.html missing </script>".to_string())?;
    let raw = &html[start..end];
    // Strip the browser auto-boot IIFE at the end so the harness controls scenario loading.
    let cut = raw
        .rfind("(async () => {")
        .ok_or_else(|| "index.html script missing boot IIFE".to_string())?;
    Ok(raw[..cut].to_string())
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
    children: [],
    className: '',
    textContent: '',
    innerHTML: '',
    value: '',
    appendChild(c) {{ this.children.push(c); return c; }},
    removeChild() {{}},
    addEventListener() {{}},
    setAttribute() {{}},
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

__runAll();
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
            "package android;\npublic final class R { public static final class drawable { public static final int ic_dialog_info = 1; } public static final class layout { public static final int simple_spinner_dropdown_item = 1; } }\n",
        ),
        (
            "android/os/Build.java",
            "package android.os;\npublic class Build { public static class VERSION { public static int SDK_INT = 34; } }\n",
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
            "package android.content;\npublic class ClipData { public static ClipData newPlainText(CharSequence l, CharSequence t) { return new ClipData(); } }\n",
        ),
        (
            "android/content/ClipboardManager.java",
            "package android.content;\npublic class ClipboardManager { public void setPrimaryClip(ClipData c) {} }\n",
        ),
        (
            "android/content/SharedPreferences.java",
            "package android.content;\nimport java.util.*;\npublic interface SharedPreferences {\n  String getString(String k, String def);\n  Editor edit();\n  interface Editor { Editor putString(String k, String v); Editor clear(); void apply(); }\n}\n",
        ),
        (
            "android/content/Context.java",
            "package android.content;\nimport android.content.res.AssetManager;\nimport android.content.res.Resources;\nimport java.io.File;\npublic class Context {\n  public static final int MODE_PRIVATE = 0;\n  public static final String CLIPBOARD_SERVICE = \"clipboard\";\n  public static final String VIBRATOR_SERVICE = \"vibrator\";\n  public static final String NOTIFICATION_SERVICE = \"notification\";\n  private final java.util.Map<String, String> prefsMap = new java.util.HashMap<>();\n  public SharedPreferences getSharedPreferences(String name, int mode) {\n    return new SharedPreferences() {\n      @Override public String getString(String k, String def) { return prefsMap.containsKey(k) ? prefsMap.get(k) : def; }\n      @Override public Editor edit() {\n        return new Editor() {\n          @Override public Editor putString(String k, String v) { prefsMap.put(k, v); return this; }\n          @Override public Editor clear() { prefsMap.clear(); return this; }\n          @Override public void apply() {}\n        };\n      }\n    };\n  }\n  public Object getSystemService(String name) {\n    if (NOTIFICATION_SERVICE.equals(name)) return new android.app.NotificationManager();\n    if (VIBRATOR_SERVICE.equals(name)) return new android.os.Vibrator();\n    if (CLIPBOARD_SERVICE.equals(name)) return new ClipboardManager();\n    return null;\n  }\n  public int checkSelfPermission(String p) { return android.content.pm.PackageManager.PERMISSION_GRANTED; }\n  public void requestPermissions(String[] p, int code) {}\n  public AssetManager getAssets() { return new AssetManager(); }\n  public Resources getResources() { return new Resources(); }\n  public File getDatabasePath(String name) { return new File(name); }\n}\n",
        ),
        (
            "android/content/res/AssetManager.java",
            "package android.content.res;\nimport java.io.*;\npublic class AssetManager { public InputStream open(String f) throws IOException { return new ByteArrayInputStream(new byte[0]); } }\n",
        ),
        (
            "android/util/DisplayMetrics.java",
            "package android.util;\npublic class DisplayMetrics { public int widthPixels = 390; public int heightPixels = 844; }\n",
        ),
        (
            "android/util/TypedValue.java",
            "package android.util;\npublic class TypedValue { public static final int COMPLEX_UNIT_PX = 0; }\n",
        ),
        (
            "android/content/res/Resources.java",
            "package android.content.res;\nimport android.util.DisplayMetrics;\npublic class Resources { public DisplayMetrics getDisplayMetrics() { return new DisplayMetrics(); } }\n",
        ),
        (
            "android/app/Activity.java",
            "package android.app;\nimport android.content.Context;\nimport android.os.Bundle;\nimport android.view.View;\npublic class Activity extends Context {\n  protected void onCreate(Bundle b) {}\n  protected void onDestroy() {}\n  public void setContentView(View v) {}\n  public void onRequestPermissionsResult(int req, String[] perms, int[] results) {}\n}\n",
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
            "package android.graphics;\npublic class Paint {\n  public static final int ANTI_ALIAS_FLAG = 1;\n  public enum Style { FILL, STROKE }\n  public enum Cap { ROUND }\n  public enum Join { ROUND }\n  public Paint() {}\n  public Paint(int f) {}\n  public void setStyle(Style s) {}\n  public void setColor(int c) {}\n  public void setStrokeWidth(float w) {}\n  public void setStrokeCap(Cap c) {}\n  public void setStrokeJoin(Join j) {}\n  public void setTextSize(float s) {}\n}\n",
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
            "package android.graphics;\npublic class Bitmap {}\n",
        ),
        (
            "android/graphics/BitmapFactory.java",
            "package android.graphics;\nimport java.io.InputStream;\npublic class BitmapFactory { public static Bitmap decodeStream(InputStream is) { return null; } }\n",
        ),
        (
            "android/graphics/drawable/Drawable.java",
            "package android.graphics.drawable;\npublic class Drawable {}\n",
        ),
        (
            "android/graphics/drawable/GradientDrawable.java",
            "package android.graphics.drawable;\npublic class GradientDrawable extends Drawable {\n  public void setColor(int c) {}\n  public void setCornerRadius(float r) {}\n  public void setStroke(int w, int c) {}\n}\n",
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
            "package android.view;\npublic class Gravity { public static final int CENTER = 1; public static final int CENTER_VERTICAL = 2; public static final int START = 4; public static final int TOP = 8; }\n",
        ),
        (
            "android/view/MotionEvent.java",
            "package android.view;\npublic class MotionEvent { public static final int ACTION_DOWN = 0; public static final int ACTION_MOVE = 2; public static final int ACTION_HOVER_MOVE = 7; public int getAction() { return 0; } public int getActionMasked() { return 0; } public float getX() { return 0; } public float getY() { return 0; } }\n",
        ),
        (
            "android/view/View.java",
            "package android.view;\nimport android.content.Context;\nimport android.graphics.Canvas;\nimport android.graphics.drawable.Drawable;\npublic class View {\n  public static final int VISIBLE = 0;\n  public static final int GONE = 8;\n  private int vis = VISIBLE;\n  public interface OnClickListener { void onClick(View v); }\n  public interface OnTouchListener { boolean onTouch(View v, MotionEvent e); }\n  public View(Context c) {}\n  public void setVisibility(int v) { vis = v; }\n  public int getVisibility() { return vis; }\n  public void setBackgroundColor(int c) {}\n  public void setBackground(Drawable d) {}\n  public void setPadding(int l, int t, int r, int b) {}\n  public void setClickable(boolean b) {}\n  public void setClipToOutline(boolean b) {}\n  public void setElevation(float e) {}\n  public void setStateListAnimator(Object o) {}\n  public void setOnClickListener(OnClickListener l) {}\n  public void setOnTouchListener(OnTouchListener l) {}\n  public void setLayoutParams(ViewGroup.LayoutParams lp) {}\n  public void invalidate() {}\n  public int getWidth() { return 100; }\n  public int getHeight() { return 100; }\n  protected void onDraw(Canvas c) {}\n  public boolean onTouchEvent(MotionEvent e) { return false; }\n  public boolean onHoverEvent(MotionEvent e) { return false; }\n}\n",
        ),
        (
            "android/view/ViewGroup.java",
            "package android.view;\nimport android.content.Context;\npublic class ViewGroup extends View {\n  public static class LayoutParams { public static final int MATCH_PARENT = -1; public static final int WRAP_CONTENT = -2; public LayoutParams(int w, int h) {} }\n  public ViewGroup(Context c) { super(c); }\n  public void addView(View v) {}\n  public void addView(View v, LayoutParams lp) {}\n  public void removeAllViews() {}\n}\n",
        ),
        (
            "android/widget/FrameLayout.java",
            "package android.widget;\nimport android.content.Context;\nimport android.view.ViewGroup;\npublic class FrameLayout extends ViewGroup {\n  public static class LayoutParams extends ViewGroup.LayoutParams { public int leftMargin; public int topMargin; public LayoutParams(int w, int h) { super(w, h); } }\n  public FrameLayout(Context c) { super(c); }\n}\n",
        ),
        (
            "android/widget/LinearLayout.java",
            "package android.widget;\nimport android.content.Context;\nimport android.view.ViewGroup;\npublic class LinearLayout extends ViewGroup {\n  public static final int HORIZONTAL = 0; public static final int VERTICAL = 1;\n  public static class LayoutParams extends ViewGroup.LayoutParams { public LayoutParams(int w, int h) { super(w, h); } public LayoutParams(int w, int h, float wt) { super(w, h); } }\n  public LinearLayout(Context c) { super(c); }\n  public void setOrientation(int o) {}\n  public void setGravity(int g) {}\n}\n",
        ),
        (
            "android/widget/ScrollView.java",
            "package android.widget;\nimport android.content.Context;\npublic class ScrollView extends FrameLayout { public ScrollView(Context c) { super(c); } }\n",
        ),
        (
            "android/widget/TextView.java",
            "package android.widget;\nimport android.content.Context;\nimport android.graphics.Typeface;\nimport android.text.TextUtils;\nimport android.text.TextWatcher;\nimport android.view.View;\npublic class TextView extends View {\n  private String text = \"\";\n  public TextView(Context c) { super(c); }\n  public void setText(CharSequence t) { text = t == null ? \"\" : t.toString(); }\n  public CharSequence getText() { return text; }\n  public void setHint(CharSequence h) {}\n  public void setTextSize(int unit, float sz) {}\n  public void setTextColor(int c) {}\n  public void setHintTextColor(int c) {}\n  public void setTypeface(Typeface tf, int style) {}\n  public void setGravity(int g) {}\n  public void setSingleLine(boolean b) {}\n  public void setMaxLines(int n) {}\n  public void setEllipsize(TextUtils.TruncateAt t) {}\n  public void setInputType(int t) {}\n  public void setAllCaps(boolean b) {}\n  public void addTextChangedListener(TextWatcher w) {}\n}\n",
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
            "android/widget/AdapterView.java",
            "package android.widget;\nimport android.content.Context;\nimport android.view.View;\npublic class AdapterView<T> extends View {\n  public interface OnItemSelectedListener { void onItemSelected(AdapterView<?> p, View v, int pos, long id); void onNothingSelected(AdapterView<?> p); }\n  public AdapterView(Context c) { super(c); }\n}\n",
        ),
        (
            "android/widget/ArrayAdapter.java",
            "package android.widget;\nimport android.content.Context;\nimport java.util.List;\npublic class ArrayAdapter<T> { public ArrayAdapter(Context c, int res, List<T> items) {} }\n",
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
        assert_eq!(report["scenario_count"], json!(12));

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
}
>>>>>>> 5f1bc0f21ce799cb0f8afc52593a55ca128324b2
