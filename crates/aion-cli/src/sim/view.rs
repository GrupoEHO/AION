//! Rendered-view assertions for `aion_sim` (`text:`, `text_contains:`, `value:`, `visible:`,
//! `enabled:` and `count:` keyed by `#N_*`).
//!
//! These assertions observe what a user would see (interpolated text, input values, whether a
//! node is mounted/visible, how many `LIST` rows exist) instead of internal `#S_*`/`#C_*`
//! signals. They are deterministic and headless, and let the same behavioral contract be checked
//! across stacks.

use std::collections::BTreeMap;

use super::*;

/// Assertion kinds recognised in the `assert` object, e.g. `"text:#N_total"`.
const VIEW_KINDS: [&str; 6] = [
    "text",
    "text_contains",
    "value",
    "visible",
    "enabled",
    "count",
];

/// A parsed `<kind>:#N_id[row]` assertion key.
pub(super) struct ViewKey<'k> {
    pub kind: &'k str,
    pub node: NodeId,
    /// Row index for nodes inside a `LIST` row template (`#N_title[2]`); defaults to `0`.
    pub row: usize,
}

/// Parses a view assertion key. Returns `None` for any key that is not a view assertion so the
/// caller can fall back to signal/environment assertions.
pub(super) fn parse_view_key(key: &str) -> Option<ViewKey<'_>> {
    let (kind, rest) = key.split_once(':')?;
    if !VIEW_KINDS.contains(&kind) || !rest.starts_with("#N") {
        return None;
    }
    let (id, row) = match rest.split_once('[') {
        Some((id, tail)) => {
            let idx = tail.strip_suffix(']')?.trim().parse::<usize>().ok()?;
            (id, idx)
        }
        None => (rest, 0),
    };
    Some(ViewKey {
        kind,
        node: NodeId::new(id),
        row,
    })
}

impl<'a> SimContext<'a> {
    /// Evaluates a view assertion and returns the *actual* observed value as JSON.
    pub(super) fn eval_view_assertion(&self, key: &ViewKey<'_>) -> Value {
        let Some(node) = self.program.get(&key.node) else {
            return json!(format!("<unknown node {}>", key.node));
        };
        if !matches!(node.kind, NodeKind::Ui(_)) {
            return json!(format!("<{} is not a UI node>", key.node));
        }

        let parents = self.build_parent_map();
        let list_ctx = self.nearest_list(&key.node, &parents);

        // `count` is the only kind that aggregates over rows.
        if key.kind == "count" {
            return json!(self.count_nodes(&key.node, list_ctx.as_ref(), &parents));
        }

        let locals = match &list_ctx {
            Some(list_id) => self.row_locals(list_id, key.row),
            None => BTreeMap::new(),
        };
        // A templated node only exists if its row exists.
        if let (Some(list_id), true) = (&list_ctx, key.kind != "visible") {
            if self.list_items(list_id).len() <= key.row {
                return Value::Null;
            }
        }

        match key.kind {
            "text" | "text_contains" => json!(self.node_text(&key.node, &locals, &parents)),
            "value" => self.node_value(&key.node),
            "visible" => json!(self.is_visible(&key.node, &locals, &parents)),
            "enabled" => json!(self.is_enabled(&key.node, &locals)),
            _ => Value::Null,
        }
    }

    /// `child -> parent` for every UI container (`Children` bodies).
    fn build_parent_map(&self) -> BTreeMap<NodeId, NodeId> {
        let mut parents = BTreeMap::new();
        for n in &self.program.nodes {
            if let NodeKind::Ui(u) = &n.kind {
                if let aion_ast::UiBody::Children(ch) = &u.body {
                    for c in ch {
                        parents.insert(c.clone(), n.id.clone());
                    }
                }
            }
        }
        parents
    }

    fn ui_of(&self, id: &NodeId) -> Option<&aion_ast::UiNode> {
        match &self.program.get(id)?.kind {
            NodeKind::Ui(u) => Some(u),
            _ => None,
        }
    }

    /// Nearest ancestor `LIST` (or the node itself when it is a `LIST`'s *child template*) that
    /// repeats this node per row. A `LIST` node itself is not "inside" its own rows.
    fn nearest_list(&self, id: &NodeId, parents: &BTreeMap<NodeId, NodeId>) -> Option<NodeId> {
        let mut cur = id.clone();
        while let Some(p) = parents.get(&cur) {
            if let Some(u) = self.ui_of(p) {
                if u.widget == "LIST" {
                    return Some(p.clone());
                }
            }
            cur = p.clone();
        }
        None
    }

    fn list_items(&self, list_id: &NodeId) -> Vec<SignalValue> {
        let Some(ui) = self.ui_of(list_id) else {
            return Vec::new();
        };
        match ui.get_arg("bind", 2) {
            Some(UiArg::NodeRef(sig)) => match self.signals.get(sig) {
                Some(SignalValue::List(items)) => items.clone(),
                _ => Vec::new(),
            },
            Some(UiArg::Expr(e)) => match self.signals.eval_expr(e, &BTreeMap::new()) {
                SignalValue::List(items) => items,
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    fn row_locals(&self, list_id: &NodeId, row: usize) -> BTreeMap<String, SignalValue> {
        let mut locals = BTreeMap::new();
        if let Some(item) = self.list_items(list_id).get(row) {
            locals.insert("item".to_string(), item.clone());
            locals.insert("index".to_string(), SignalValue::I32(row as i32));
        }
        locals
    }

    fn eval_ui_bool(&self, arg: &UiArg, locals: &BTreeMap<String, SignalValue>) -> bool {
        match arg {
            UiArg::Bool(b) => *b,
            UiArg::Int(n) => *n != 0,
            UiArg::Ident(s) => s != "false" && s != "off",
            UiArg::NodeRef(id) => self.signals.get(id).map(|v| v.is_truthy()).unwrap_or(false),
            UiArg::Expr(e) => self.signals.eval_expr(e, locals).is_truthy(),
            UiArg::Named { value, .. } => self.eval_ui_bool(value, locals),
            _ => true,
        }
    }

    /// A node is visible when it is mounted under a `ROOT`, every ancestor's `visible:` holds,
    /// every enclosing `ROUTER` currently shows the branch it belongs to and every enclosing
    /// `MODAL` is open.
    fn is_visible(
        &self,
        id: &NodeId,
        locals: &BTreeMap<String, SignalValue>,
        parents: &BTreeMap<NodeId, NodeId>,
    ) -> bool {
        let mut cur = id.clone();
        loop {
            let Some(ui) = self.ui_of(&cur) else {
                return false;
            };
            if let Some(arg) = ui.get_named("visible") {
                if !self.eval_ui_bool(arg, locals) {
                    return false;
                }
            }
            let Some(parent_id) = parents.get(&cur) else {
                return ui.widget == "ROOT";
            };
            if let Some(parent) = self.ui_of(parent_id) {
                match parent.widget.as_str() {
                    "ROUTER" => {
                        if self.active_route.as_ref() != Some(&cur) {
                            return false;
                        }
                    }
                    "MODAL" => {
                        let open = parent
                            .get_arg("open", 0)
                            .map(|a| self.eval_ui_bool(a, locals))
                            .unwrap_or(false);
                        if !open {
                            return false;
                        }
                    }
                    _ => {}
                }
            }
            cur = parent_id.clone();
        }
    }

    fn is_enabled(&self, id: &NodeId, locals: &BTreeMap<String, SignalValue>) -> bool {
        match self.ui_of(id).and_then(|u| u.get_named("disabled")) {
            Some(arg) => !self.eval_ui_bool(arg, locals),
            None => true,
        }
    }

    fn bound_signal(&self, ui: &aion_ast::UiNode) -> Option<&SignalValue> {
        let bound = match ui.widget.as_str() {
            "INP" | "SEL" | "SELECT" | "SW" | "SWITCH" => ui.get_arg("bind", 4),
            _ => ui.get_named("bind"),
        };
        match bound {
            Some(UiArg::NodeRef(sig)) => self.signals.get(sig),
            _ => None,
        }
    }

    fn node_value(&self, id: &NodeId) -> Value {
        let Some(ui) = self.ui_of(id) else {
            return Value::Null;
        };
        match self.bound_signal(ui) {
            Some(v) => serde_json::to_value(v).unwrap_or(Value::Null),
            None => Value::Null,
        }
    }

    /// Rendered text of a node: interpolated template for `TXT`/`BTN` labels, the concatenation
    /// of visible descendants (space-separated) for containers, one line per row for `LIST`,
    /// and the current value for inputs.
    fn node_text(
        &self,
        id: &NodeId,
        locals: &BTreeMap<String, SignalValue>,
        parents: &BTreeMap<NodeId, NodeId>,
    ) -> String {
        let Some(ui) = self.ui_of(id) else {
            return String::new();
        };
        match ui.widget.as_str() {
            "INP" | "SEL" | "SELECT" | "SW" | "SWITCH" => {
                return match self.bound_signal(ui) {
                    Some(SignalValue::Null) | None => String::new(),
                    Some(v) => v.to_string(),
                };
            }
            "LIST" => {
                let aion_ast::UiBody::Children(children) = &ui.body else {
                    return String::new();
                };
                let rows = self.list_items(id).len();
                let mut lines = Vec::new();
                for row in 0..rows {
                    let row_locals = self.row_locals(id, row);
                    let parts: Vec<String> = children
                        .iter()
                        .filter(|c| self.is_visible(c, &row_locals, parents))
                        .map(|c| self.node_text(c, &row_locals, parents))
                        .filter(|t| !t.is_empty())
                        .collect();
                    lines.push(parts.join(" "));
                }
                return lines.join("\n");
            }
            _ => {}
        }
        match &ui.body {
            aion_ast::UiBody::Text { template, .. } => {
                self.signals.resolve_text_with_locals(template, locals)
            }
            aion_ast::UiBody::Children(children) => children
                .iter()
                .filter(|c| self.is_visible(c, locals, parents))
                .map(|c| self.node_text(c, locals, parents))
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
            _ => String::new(),
        }
    }

    /// `count:#N_list` is the number of visible rows; `count:#N_row` (a node inside a `LIST`)
    /// is the number of rows in which that node is visible; any other node counts `1`/`0`.
    fn count_nodes(
        &self,
        id: &NodeId,
        list_ctx: Option<&NodeId>,
        parents: &BTreeMap<NodeId, NodeId>,
    ) -> usize {
        let is_list = self.ui_of(id).map(|u| u.widget == "LIST").unwrap_or(false);
        if is_list {
            if !self.is_visible(id, &BTreeMap::new(), parents) {
                return 0;
            }
            return self.list_items(id).len();
        }
        match list_ctx {
            Some(list_id) => {
                let rows = self.list_items(list_id).len();
                (0..rows)
                    .filter(|row| {
                        self.is_visible(id, &self.row_locals(list_id, *row), parents)
                    })
                    .count()
            }
            None => usize::from(self.is_visible(id, &BTreeMap::new(), parents)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::run_sim;
    use super::*;

    fn sim(src: &str, args: Value) -> Value {
        let prog = aion_parser::parse_program(src).expect("parse");
        run_sim(&prog, &args).expect("sim").0
    }

    const EXPENSES: &str = r##"
#M_Expense:Expense{id:str, title:str, category:str, amount:f64}
#S_expenses:list<#M_Expense> = []
#S_title:str = ""
#S_amount:f64 = 0.0
#S_category:str = "food"
#C_count:i32 = COUNT(#S_expenses)
#C_total:f64 = SUM(#S_expenses, "amount")
#C_total_fmt:str = FMT_MONEY(#C_total, "$")
#ACT_add_expense {
  PUSH(#S_expenses, {id:UID(), title:#S_title, category:#S_category, amount:#S_amount});
  #S_title = "";
  #S_amount = 0.0
}
#N_root:ROOT[w:100%, h:100%]{#N_shell}
#N_shell:FLEX[dir:col, gap:8]{#N_hdr, #N_total, #N_inp_title, #N_inp_amount, #N_btn_add, #N_list}
#N_hdr:TXT[size:22]{"Gastos ({#C_count})"}
#N_total:TXT[size:14]{"Total: {#C_total_fmt}"}
#N_inp_title:INP[w:300, h:40, bind:#S_title]{"Concepto..."}
#N_inp_amount:INP[w:300, h:40, bind:#S_amount, type:"number"]{"Monto..."}
#N_btn_add:BTN[w:160, h:42, r:8, bg:#2563EB, disabled:#C_cant_add]{#N_lbl_add} @tap if #S_amount > 0.0 -> RUN(#ACT_add_expense)
#C_cant_add:bool = #S_amount <= 0.0
#N_lbl_add:TXT[size:14]{"Agregar"}
#N_list:LIST[dir:col, gap:8, bind:#S_expenses, noscroll:true]{#N_row}
#N_row:FLEX[dir:row, gap:8]{#N_row_txt, #N_btn_del}
#N_row_txt:TXT[size:14]{"{item.title} ({item.category})"}
#N_btn_del:BTN[w:76, h:32]{#N_lbl_del} @tap->REMOVE(#S_expenses, index)
#N_lbl_del:TXT[size:12]{"Borrar"}
"##;

    #[test]
    fn view_text_value_count_and_enabled_reflect_rendered_state() {
        let res = sim(
            EXPENSES,
            json!({
                "steps": [
                    { "change": "#N_inp_title", "value": "Tacos" },
                    { "change": "#N_inp_amount", "value": "120.5" },
                    { "tap": "#N_btn_add" },
                    { "change": "#N_inp_title", "value": "Metro" },
                    { "change": "#N_inp_amount", "value": "30" },
                    { "tap": "#N_btn_add" }
                ],
                "assert": {
                    "text:#N_hdr": "Gastos (2)",
                    "text_contains:#N_total": "150.50",
                    "count:#N_row": 2,
                    "count:#N_list": 2,
                    "text:#N_row_txt": "Tacos (food)",
                    "text:#N_row_txt[1]": "Metro (food)",
                    "value:#N_inp_title": "",
                    "enabled:#N_btn_add": false,
                    "visible:#N_hdr": true
                }
            }),
        );
        assert_eq!(res["ok"], json!(true), "{res}");

        let deleted = sim(
            EXPENSES,
            json!({
                "seed": { "#S_amount": 5.0 },
                "steps": [ { "tap": "#N_btn_add" }, { "tap": "#N_btn_del", "index": 0 } ],
                "assert": { "count:#N_row": 0, "text:#N_hdr": "Gastos (0)" }
            }),
        );
        assert_eq!(deleted["ok"], json!(true), "{deleted}");
    }

    #[test]
    fn view_assertions_fail_with_actual_value_and_unknown_nodes_are_reported() {
        let res = sim(
            EXPENSES,
            json!({
                "assert": {
                    "text:#N_hdr": "Gastos (9)",
                    "count:#N_nope": 1,
                    "text_contains:#N_total": "999"
                }
            }),
        );
        assert_eq!(res["ok"], json!(false));
        let failed = res["failed_assertions"].as_array().unwrap();
        assert_eq!(failed.len(), 3, "{res}");
        let hdr = failed.iter().find(|f| f["key"] == "text:#N_hdr").unwrap();
        assert_eq!(hdr["actual"], json!("Gastos (0)"));
        let nope = failed.iter().find(|f| f["key"] == "count:#N_nope").unwrap();
        assert!(nope["actual"].as_str().unwrap().contains("unknown node"));
    }

    const ROUTED: &str = r##"
#S_q:str = ""
#S_open:bool = false
#S_name:str = "Ana"
#ACT_open { #S_open = true }
#N_root:ROOT[w:100%, h:100%]{#N_shell, #N_dlg}
#N_shell:FLEX[dir:col]{#N_tab_a, #N_tab_b, #N_router}
#N_tab_a:BTN[w:80, h:32]{#N_lbl_a} @tap->NAV(#N_scr_a)
#N_lbl_a:TXT[size:12]{"A"}
#N_tab_b:BTN[w:80, h:32]{#N_lbl_b} @tap->NAV(#N_scr_b)
#N_lbl_b:TXT[size:12]{"B"}
#N_router:ROUTER[initial:#N_scr_a]{#N_scr_a, #N_scr_b}
#N_scr_a:FLEX[dir:col]{#N_hello, #N_btn_open}
#N_hello:TXT[size:14, visible:#S_name != ""]{"Hola {#S_name}"}
#N_btn_open:BTN[w:80, h:32]{#N_lbl_open} @tap->RUN(#ACT_open)
#N_lbl_open:TXT[size:12]{"Open"}
#N_scr_b:FLEX[dir:col]{#N_only_b}
#N_only_b:TXT[size:14]{"Only B"}
#N_dlg:MODAL[open:#S_open]{#N_dlg_body}
#N_dlg_body:TXT[size:14]{"Dialog"}
"##;

    #[test]
    fn view_visibility_follows_router_modal_and_visible_expr() {
        let res = sim(
            ROUTED,
            json!({
                "assert": {
                    "visible:#N_hello": true,
                    "text:#N_hello": "Hola Ana",
                    "visible:#N_only_b": false,
                    "count:#N_only_b": 0,
                    "visible:#N_dlg_body": false
                }
            }),
        );
        assert_eq!(res["ok"], json!(true), "{res}");

        let res = sim(
            ROUTED,
            json!({
                "steps": [ { "tap": "#N_btn_open" }, { "tap": "#N_tab_b" } ],
                "seed": { "#S_name": "" },
                "assert": {
                    "visible:#N_dlg_body": true,
                    "text:#N_dlg_body": "Dialog",
                    "visible:#N_only_b": true,
                    "visible:#N_hello": false
                }
            }),
        );
        assert_eq!(res["ok"], json!(true), "{res}");
    }

    #[test]
    fn storage_not_contains_checks_persisted_signals_only() {
        let src = r##"
#S_token:str = "" @sensitive
#S_region:str = "mx" @persist
#N_root:ROOT[w:100%, h:100%]{#N_shell}
#N_shell:FLEX[dir:col]{#N_tok, #N_reg}
#N_tok:INP[w:240, h:40, bind:#S_token]{"Token"}
#N_reg:INP[w:240, h:40, bind:#S_region]{"Region"}
"##;
        let clean = sim(
            src,
            json!({
                "steps": [
                    { "change": "#N_tok", "value": "secret-jwt" },
                    { "change": "#N_reg", "value": "us" }
                ],
                "assert": {
                    "storage_not_contains": "secret-jwt",
                    "value:#N_reg": "us"
                }
            }),
        );
        assert_eq!(clean["ok"], json!(true), "{clean}");

        let leaked = sim(
            src,
            json!({
                "steps": [
                    { "change": "#N_reg", "value": "secret-jwt-leaked" }
                ],
                "assert": {
                    "storage_not_contains": ["secret-jwt", "other"]
                }
            }),
        );
        assert_eq!(leaked["ok"], json!(false), "{leaked}");
        let failed = leaked["failed_assertions"].as_array().unwrap();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0]["actual"], json!(["#S_region"]));
    }
}
