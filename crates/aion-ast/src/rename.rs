use std::collections::{HashMap, HashSet};

use crate::ast::{
    ApiOutput, ComponentNode, ErrAction, EventAction, EventHandler, Expr, ExprKind, FieldDef,
    FlatNode, FlowControl, NodeId, NodeKind, Program, PropValue, Stmt, TestStmt, UiArg, UiBody,
};
use crate::types::AionType;

/// Deterministically scopes a flat node ID under `namespace`:
/// - `#N_screen` + `"pos"` -> `#N_pos_screen`
/// - `#S_total` + `"pos"` -> `#S_pos_total`
/// - `#ACT_clear` + `"pos"` -> `#ACT_pos_clear`
/// - `#CMP_Badge` + `"pos"` -> `#CMP_pos_Badge`
///
/// Global/configuration nodes (`#CFG`, `#EXT`, `#USE`, `#THEME`) return `None` (remain unscoped).
/// IDs that already start with `#<PREFIX>_<ns>_` also return `None` to avoid double-prefixing.
pub fn scope_node_id(id: &NodeId, namespace: &str) -> Option<NodeId> {
    let raw = id.as_str();
    let ns = namespace.trim();
    if ns.is_empty() {
        return None;
    }
    const PREFIXES: &[&str] = &[
        "#ACT", "#API", "#CMP", "#JOB", "#SRV", "#TASK", "#TEST", "#FN", "#MW", "#C", "#E", "#M",
        "#N", "#S",
    ];
    for prefix in PREFIXES {
        if let Some(rest) = raw.strip_prefix(prefix) {
            if rest.is_empty() {
                return None;
            }
            // Ensure multi-letter prefixes don't accidentally match a shorter prefix
            // (handled by ordering longest prefixes first, plus checking next char).
            if let Some(tail) = rest.strip_prefix('_') {
                let already = format!("{ns}_");
                if tail.starts_with(&already) {
                    return None;
                }
                return Some(NodeId::new(format!("{prefix}_{ns}_{tail}")));
            } else if rest.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                // Legacy numeric ID like `#N0` -> `#N_pos_0`
                return Some(NodeId::new(format!("{prefix}_{ns}_{rest}")));
            }
        }
    }
    None
}

/// Renames node IDs throughout `program` according to `remap`, updating declarations, references,
/// types (`#M_*`, `#E_*`), UI children/props/interpolations (`"{#S_old}"`, `"{#S_old.field}"`),
/// events, actions, backend statements, `#SRV`/`#JOB` props, `#THEME` mode signals, `#TEST` steps,
/// and `#CMP` definitions/instantiations.
///
/// Returns the ordered list of original `NodeId`s of every top-level `FlatNode` that was modified
/// (either its own ID changed or any reference inside it changed).
pub fn rename_node_ids_in_program(
    program: &mut Program,
    remap: &HashMap<NodeId, NodeId>,
) -> Vec<NodeId> {
    if remap.is_empty() {
        return Vec::new();
    }

    // Build component widget name remap (`CMP_Old` -> `CMP_New` and `Old` -> `New`).
    let mut widget_remap: HashMap<String, String> = HashMap::new();
    for (old_id, new_id) in remap {
        if let (Some(old_raw), Some(new_raw)) = (
            old_id.as_str().strip_prefix('#'),
            new_id.as_str().strip_prefix('#'),
        ) {
            if old_raw.starts_with("CMP_") && new_raw.starts_with("CMP_") {
                widget_remap.insert(old_raw.to_string(), new_raw.to_string());
                if let (Some(old_short), Some(new_short)) = (
                    old_raw.strip_prefix("CMP_"),
                    new_raw.strip_prefix("CMP_"),
                ) {
                    widget_remap.insert(old_short.to_string(), new_short.to_string());
                }
            }
        }
    }

    let mut modified_orig_ids: Vec<NodeId> = Vec::new();
    let mut seen_modified: HashSet<NodeId> = HashSet::new();

    for node in &mut program.nodes {
        let orig_id = node.id.clone();
        if rename_flat_node(node, remap, &widget_remap) && seen_modified.insert(orig_id.clone()) {
            modified_orig_ids.push(orig_id);
        }
    }

    modified_orig_ids
}

fn rename_flat_node(
    node: &mut FlatNode,
    remap: &HashMap<NodeId, NodeId>,
    widget_remap: &HashMap<String, String>,
) -> bool {
    let mut changed = false;
    if let Some(new_id) = remap.get(&node.id) {
        if new_id != &node.id {
            node.id = new_id.clone();
            changed = true;
        }
    }

    match &mut node.kind {
        NodeKind::Cfg(_) | NodeKind::Ext(_) | NodeKind::Use(_) | NodeKind::Enum(_) => {}
        NodeKind::Srv(srv) => {
            for p in &mut srv.props {
                changed |= rename_prop_value(&mut p.value, remap);
            }
        }
        NodeKind::Mw(mw) => {
            changed |= rename_stmts(&mut mw.body, remap);
        }
        NodeKind::Model(m) => {
            for f in &mut m.fields {
                changed |= rename_field_def(f, remap);
            }
        }
        NodeKind::Api(api) => {
            changed |= rename_node_id(&mut api.srv_ref, remap);
            for mw in &mut api.middlewares {
                changed |= rename_node_id(mw, remap);
            }
            for p in &mut api.props {
                changed |= rename_prop_value(&mut p.value, remap);
            }
            for f in &mut api.input_fields {
                changed |= rename_field_def(f, remap);
            }
            if let Some(out) = &mut api.output {
                match out {
                    ApiOutput::ModelRef(id) => changed |= rename_node_id(id, remap),
                    ApiOutput::Fields(fs) => {
                        for f in fs {
                            changed |= rename_field_def(f, remap);
                        }
                    }
                    ApiOutput::Type(t) => changed |= rename_type(t, remap),
                }
            }
            changed |= rename_stmts(&mut api.body, remap);
        }
        NodeKind::Fn(f) => {
            for p in &mut f.params {
                changed |= rename_field_def(p, remap);
            }
            changed |= rename_type(&mut f.ret_ty, remap);
            changed |= rename_stmts(&mut f.body, remap);
        }
        NodeKind::Job(j) => {
            for p in &mut j.props {
                changed |= rename_prop_value(&mut p.value, remap);
            }
            changed |= rename_stmts(&mut j.body, remap);
        }
        NodeKind::Task(t) => {
            for p in &mut t.props {
                changed |= rename_prop_value(&mut p.value, remap);
            }
            changed |= rename_stmts(&mut t.body, remap);
        }
        NodeKind::Signal(s) => {
            changed |= rename_type(&mut s.ty, remap);
            changed |= rename_expr(&mut s.init, remap);
        }
        NodeKind::Computed(c) => {
            changed |= rename_type(&mut c.ty, remap);
            changed |= rename_expr(&mut c.expr, remap);
        }
        NodeKind::Action(a) => {
            for p in &mut a.params {
                changed |= rename_field_def(p, remap);
            }
            for act in &mut a.actions {
                changed |= rename_event_action(act, remap);
            }
        }
        NodeKind::Component(cmp) => {
            changed |= rename_component(cmp, remap, widget_remap);
        }
        NodeKind::Theme(th) => {
            if let Some(ref mut sig) = th.mode_signal {
                changed |= rename_node_id(sig, remap);
            }
        }
        NodeKind::Test(t) => {
            for step in &mut t.steps {
                changed |= rename_test_stmt(step, remap);
            }
        }
        NodeKind::Ui(ui) => {
            if let Some(new_w) = widget_remap.get(&ui.widget) {
                if new_w != &ui.widget {
                    ui.widget = new_w.clone();
                    changed = true;
                }
            }
            for arg in &mut ui.args {
                changed |= rename_ui_arg(arg, remap);
            }
            match &mut ui.body {
                UiBody::Empty => {}
                UiBody::Children(ch) => {
                    for id in ch {
                        changed |= rename_node_id(id, remap);
                    }
                }
                UiBody::Text {
                    template,
                    interpolations,
                } => {
                    changed |= rename_in_interpolated_string(template, remap);
                    for id in interpolations {
                        changed |= rename_node_id(id, remap);
                    }
                }
                UiBody::Options(opts) => {
                    for opt in opts {
                        changed |= rename_in_interpolated_string(opt, remap);
                    }
                }
            }
            for ev in &mut ui.events {
                changed |= rename_event_handler(ev, remap);
            }
        }
    }

    changed
}

fn rename_component(
    cmp: &mut ComponentNode,
    remap: &HashMap<NodeId, NodeId>,
    widget_remap: &HashMap<String, String>,
) -> bool {
    let mut changed = false;
    if let Some(new_name) = widget_remap.get(&cmp.name) {
        if new_name != &cmp.name {
            cmp.name = new_name.clone();
            changed = true;
        }
    }
    for p in &mut cmp.params {
        changed |= rename_type(&mut p.ty, remap);
        if let Some(ref mut def) = p.default {
            changed |= rename_ui_arg(def, remap);
        }
    }
    for inner in &mut cmp.nodes {
        changed |= rename_flat_node(inner, remap, widget_remap);
    }
    changed
}

fn rename_node_id(id: &mut NodeId, remap: &HashMap<NodeId, NodeId>) -> bool {
    if let Some(new_id) = remap.get(id) {
        if new_id != id {
            *id = new_id.clone();
            return true;
        }
    }
    false
}

fn rename_type(ty: &mut AionType, remap: &HashMap<NodeId, NodeId>) -> bool {
    match ty {
        AionType::ModelRef(id) | AionType::EnumRef(id) => rename_node_id(id, remap),
        AionType::List(inner) | AionType::Opt(inner) => rename_type(inner, remap),
        AionType::Map(k, v) => rename_type(k, remap) | rename_type(v, remap),
        _ => false,
    }
}

fn rename_field_def(f: &mut FieldDef, remap: &HashMap<NodeId, NodeId>) -> bool {
    let mut changed = rename_type(&mut f.ty, remap);
    for c in &mut f.constraints {
        changed |= rename_expr(&mut c.value, remap);
    }
    changed
}

fn rename_prop_value(val: &mut PropValue, remap: &HashMap<NodeId, NodeId>) -> bool {
    match val {
        PropValue::Ident(s) => {
            let nid = NodeId::new(s.as_str());
            if let Some(new_id) = remap.get(&nid) {
                if new_id.as_str() != s.as_str() {
                    *s = new_id.as_str().to_string();
                    return true;
                }
            }
            false
        }
        PropValue::Str(s) => {
            // Handle both interpolated strings (`"Bearer {#S_tok}"`) and comma-separated node refs (`"#JOB_a,#JOB_b"`).
            let mut changed = rename_in_interpolated_string(s, remap);
            if s.starts_with('#') {
                let parts: Vec<String> = s
                    .split(',')
                    .map(|part| {
                        let trimmed = part.trim();
                        let nid = NodeId::new(trimmed);
                        if let Some(new_id) = remap.get(&nid) {
                            new_id.as_str().to_string()
                        } else {
                            trimmed.to_string()
                        }
                    })
                    .collect();
                let rejoined = parts.join(",");
                if rejoined != *s {
                    *s = rejoined;
                    changed = true;
                }
            }
            changed
        }
        PropValue::List(items) => {
            let mut changed = false;
            for item in items {
                changed |= rename_prop_value(item, remap);
            }
            changed
        }
        PropValue::Map(map) => {
            let mut changed = false;
            for v in map.values_mut() {
                changed |= rename_prop_value(v, remap);
            }
            changed
        }
        _ => false,
    }
}

fn rename_ui_arg(arg: &mut UiArg, remap: &HashMap<NodeId, NodeId>) -> bool {
    match arg {
        UiArg::NodeRef(id) => rename_node_id(id, remap),
        UiArg::Str(s) => rename_in_interpolated_string(s, remap),
        UiArg::Named { value, .. } => rename_ui_arg(value, remap),
        _ => false,
    }
}

fn rename_event_handler(ev: &mut EventHandler, remap: &HashMap<NodeId, NodeId>) -> bool {
    let mut changed = rename_event_action(&mut ev.action, remap);
    if let Some(ref mut g) = ev.guard {
        changed |= rename_expr(g, remap);
    }
    changed
}

fn rename_event_action(act: &mut EventAction, remap: &HashMap<NodeId, NodeId>) -> bool {
    match act {
        EventAction::Call { api, payload, bind } => {
            let mut changed = rename_node_id(api, remap);
            changed |= rename_expr(payload, remap);
            if let Some(b) = bind {
                changed |= rename_node_id(&mut b.signal, remap);
                changed |= rename_expr(&mut b.value, remap);
            }
            changed
        }
        EventAction::Toast { message } => rename_expr(message, remap),
        EventAction::Set { signal, value } => {
            rename_node_id(signal, remap) | rename_expr(value, remap)
        }
        EventAction::Generic { args, .. } => {
            let mut changed = false;
            for a in args {
                changed |= rename_expr(a, remap);
            }
            changed
        }
        EventAction::Block { actions } => {
            let mut changed = false;
            for a in actions {
                changed |= rename_event_action(a, remap);
            }
            changed
        }
        EventAction::For { iter, actions, .. } => {
            let mut changed = rename_expr(iter, remap);
            for a in actions {
                changed |= rename_event_action(a, remap);
            }
            changed
        }
        EventAction::Let { value, .. } | EventAction::AssignLocal { value, .. } => {
            rename_expr(value, remap)
        }
        EventAction::If {
            cond,
            then_actions,
            else_actions,
        } => {
            let mut changed = rename_expr(cond, remap);
            for a in then_actions {
                changed |= rename_event_action(a, remap);
            }
            if let Some(ea) = else_actions {
                for a in ea {
                    changed |= rename_event_action(a, remap);
                }
            }
            changed
        }
    }
}

fn rename_stmts(stmts: &mut [Stmt], remap: &HashMap<NodeId, NodeId>) -> bool {
    let mut changed = false;
    for stmt in stmts {
        match stmt {
            Stmt::Let {
                ty,
                value,
                fallback_err,
                ..
            } => {
                if let Some(t) = ty {
                    changed |= rename_type(t, remap);
                }
                changed |= rename_expr(value, remap);
                if let Some(err) = fallback_err {
                    changed |= rename_err_action(err, remap);
                }
            }
            Stmt::Assign { value, .. } => {
                changed |= rename_expr(value, remap);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                changed |= rename_expr(cond, remap);
                changed |= rename_stmts(then_body, remap);
                if let Some(eb) = else_body {
                    changed |= rename_stmts(eb, remap);
                }
            }
            Stmt::For { iter, body, .. } => {
                changed |= rename_expr(iter, remap);
                changed |= rename_stmts(body, remap);
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
            Stmt::Expr {
                expr,
                fallback_err,
                flow,
                ..
            } => {
                changed |= rename_expr(expr, remap);
                if let Some(err) = fallback_err {
                    changed |= rename_err_action(err, remap);
                }
                if let Some(FlowControl::Err(err)) = flow {
                    changed |= rename_err_action(err, remap);
                }
            }
        }
    }
    changed
}

fn rename_err_action(err: &mut ErrAction, remap: &HashMap<NodeId, NodeId>) -> bool {
    rename_expr(&mut err.message, remap)
}

fn rename_test_stmt(step: &mut TestStmt, remap: &HashMap<NodeId, NodeId>) -> bool {
    match step {
        TestStmt::Tap { node, .. } => rename_node_id(node, remap),
        TestStmt::Change { node, value, .. } => {
            rename_node_id(node, remap) | rename_expr(value, remap)
        }
        TestStmt::Tick { .. } => false,
        TestStmt::Nav { target, .. } => rename_node_id(target, remap),
        TestStmt::Run { action, args, .. } => {
            let mut changed = rename_node_id(action, remap);
            for a in args {
                changed |= rename_expr(a, remap);
            }
            changed
        }
        TestStmt::Set { signal, value, .. } => {
            rename_node_id(signal, remap) | rename_expr(value, remap)
        }
        TestStmt::MockExt { value, .. } => rename_expr(value, remap),
        TestStmt::ProvideClock { value, .. } => rename_expr(value, remap),
        TestStmt::ProvideFs { content, .. } => rename_expr(content, remap),
        TestStmt::ProvideEnv { value, .. } => rename_expr(value, remap),
        TestStmt::Forall { vars, .. } => {
            let mut changed = false;
            for v in vars {
                changed |= rename_field_def(v, remap);
            }
            changed
        }
        TestStmt::Assert { expr, .. } => rename_expr(expr, remap),
        TestStmt::ApiCall {
            payload, headers, ..
        } => {
            let mut changed = false;
            if let Some(p) = payload {
                changed |= rename_expr(p, remap);
            }
            if let Some(h) = headers {
                changed |= rename_expr(h, remap);
            }
            changed
        }
    }
}

fn rename_expr(expr: &mut Expr, remap: &HashMap<NodeId, NodeId>) -> bool {
    match &mut expr.kind {
        ExprKind::NodeRef(id) => rename_node_id(id, remap),
        ExprKind::Str(s) => rename_in_interpolated_string(s, remap),
        ExprKind::Member { object, .. } => rename_expr(object, remap),
        ExprKind::Call { callee, args } => {
            let mut changed = rename_expr(callee, remap);
            for a in args {
                changed |= rename_expr(a, remap);
            }
            changed
        }
        ExprKind::Object(entries) => {
            let mut changed = false;
            for (_, v) in entries {
                changed |= rename_expr(v, remap);
            }
            changed
        }
        ExprKind::List(items) => {
            let mut changed = false;
            for item in items {
                changed |= rename_expr(item, remap);
            }
            changed
        }
        ExprKind::Binary { left, right, .. } => {
            rename_expr(left, remap) | rename_expr(right, remap)
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => rename_expr(cond, remap) | rename_expr(then_expr, remap) | rename_expr(else_expr, remap),
        ExprKind::Not(inner) => rename_expr(inner, remap),
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Null | ExprKind::Ident(_) => {
            false
        }
    }
}

/// Replaces `{#ID}` and `{#ID.field...}` interpolations inside a string according to `remap`.
fn rename_in_interpolated_string(s: &mut String, remap: &HashMap<NodeId, NodeId>) -> bool {
    if !s.contains("{#") {
        return false;
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    let mut changed = false;
    while let Some(open) = rest.find("{#") {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..]; // starts at '#'
        if let Some(close) = after.find('}') {
            let inner = &after[..close];
            let id_len = inner
                .bytes()
                .take_while(|b| *b == b'#' || b.is_ascii_alphanumeric() || *b == b'_')
                .count();
            let id_part = &inner[..id_len];
            let tail_part = &inner[id_len..];
            let nid = NodeId::new(id_part);
            out.push('{');
            if let Some(new_id) = remap.get(&nid) {
                if new_id.as_str() != id_part {
                    changed = true;
                }
                out.push_str(new_id.as_str());
            } else {
                out.push_str(id_part);
            }
            out.push_str(tail_part);
            out.push('}');
            rest = &after[close + 1..];
        } else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    if changed {
        *s = out;
    }
    changed
}
