use std::collections::{BTreeSet, HashMap, VecDeque};

use aion_ast::{EventAction, Expr, ExprKind, FlatNode, NodeId, NodeKind, Program, UiBody};
use serde_json::{json, Value};

/// Executes structured graph queries (`summary`, `refs`, `subtree`, `orphans`) on an AION program
/// so AI agents can inspect large applications without reading the entire file.
pub fn run_query(program: &Program, args: &Value) -> Result<Value, String> {
    let mode = args
        .get("mode")
        .or_else(|| args.get("query"))
        .and_then(Value::as_str)
        .unwrap_or("summary");

    match mode {
        "summary" => Ok(query_summary(program)),
        "refs" => {
            let target = args
                .get("target")
                .or_else(|| args.get("id"))
                .and_then(Value::as_str)
                .ok_or_else(|| "mode `refs` requires string argument `target` (e.g. \"#S_total\")".to_string())?;
            Ok(query_refs(program, &NodeId::new(target)))
        }
        "subtree" => {
            let root = args
                .get("root")
                .or_else(|| args.get("target"))
                .or_else(|| args.get("id"))
                .and_then(Value::as_str)
                .ok_or_else(|| "mode `subtree` requires string argument `root` (e.g. \"#N_main\")".to_string())?;
            Ok(query_subtree(program, &NodeId::new(root)))
        }
        "orphans" => Ok(query_orphans(program)),
        other => Err(format!(
            "unknown aion_query mode `{other}` (expected: summary, refs, subtree, orphans)"
        )),
    }
}

fn query_summary(program: &Program) -> Value {
    let mut ext_modules = Vec::new();
    let mut servers = Vec::new();
    let mut middlewares = Vec::new();
    let mut models = Vec::new();
    let mut apis = Vec::new();
    let mut fns = Vec::new();
    let mut jobs = Vec::new();
    let mut tasks = Vec::new();
    let mut signals = Vec::new();
    let mut computed = Vec::new();
    let mut actions = Vec::new();
    let mut components = Vec::new();
    let mut screens = Vec::new();
    let mut ui_ids = Vec::new();
    let mut child_refs: BTreeSet<NodeId> = BTreeSet::new();

    for node in &program.nodes {
        match &node.kind {
            NodeKind::Ext(e) => ext_modules.push(json!({
                "id": node.id.as_str(),
                "alias": e.alias,
                "spec": e.raw_spec
            })),
            NodeKind::Srv(s) => servers.push(json!({
                "id": node.id.as_str(),
                "protocol": s.protocol
            })),
            NodeKind::Mw(_) => middlewares.push(node.id.as_str()),
            NodeKind::Model(m) => models.push(json!({
                "id": node.id.as_str(),
                "name": m.name,
                "fields": m.fields.iter().map(|f| format!("{}:{}", f.name, f.ty)).collect::<Vec<_>>()
            })),
            NodeKind::Api(a) => apis.push(json!({
                "id": node.id.as_str(),
                "method": format!("{:?}", a.method).to_uppercase(),
                "path": a.path
            })),
            NodeKind::Fn(f) => fns.push(json!({
                "id": node.id.as_str(),
                "params": f.params.iter().map(|p| format!("{}:{}", p.name, p.ty)).collect::<Vec<_>>(),
                "ret": f.ret_ty.to_string()
            })),
            NodeKind::Job(j) => jobs.push(json!({
                "id": node.id.as_str(),
                "kind": j.kind
            })),
            NodeKind::Task(t) => tasks.push(json!({
                "id": node.id.as_str(),
                "kind": t.kind
            })),
            NodeKind::Signal(s) => signals.push(json!({
                "id": node.id.as_str(),
                "type": s.ty.to_string()
            })),
            NodeKind::Computed(c) => computed.push(json!({
                "id": node.id.as_str(),
                "type": c.ty.to_string()
            })),
            NodeKind::Action(a) => actions.push(json!({
                "id": node.id.as_str(),
                "steps": a.actions.len()
            })),
            NodeKind::Component(c) => components.push(json!({
                "id": node.id.as_str(),
                "name": c.name,
                "params": c.params.iter().map(|p| format!("{}:{}", p.name, p.ty)).collect::<Vec<_>>()
            })),
            NodeKind::Ui(u) => {
                ui_ids.push(node.id.clone());
                if let UiBody::Children(ch) = &u.body {
                    for c in ch {
                        child_refs.insert(c.clone());
                    }
                    if u.widget == "ROUTER" {
                        for c in ch {
                            screens.push(c.as_str());
                        }
                    }
                }
            }
            NodeKind::Cfg(_) | NodeKind::Use(_) => {}
        }
    }

    let roots: Vec<&str> = ui_ids
        .iter()
        .filter(|id| !child_refs.contains(*id))
        .map(|id| id.as_str())
        .collect();

    json!({
        "ok": true,
        "mode": "summary",
        "total_nodes": program.nodes.len(),
        "total_ui_nodes": ui_ids.len(),
        "roots": roots,
        "screens": screens,
        "ext_modules": ext_modules,
        "servers": servers,
        "middlewares": middlewares,
        "models": models,
        "apis": apis,
        "fns": fns,
        "jobs": jobs,
        "tasks": tasks,
        "signals": signals,
        "computed": computed,
        "actions": actions,
        "components": components
    })
}

fn query_refs(program: &Program, target: &NodeId) -> Value {
    let mut readers: BTreeSet<String> = BTreeSet::new();
    let mut writers: BTreeSet<String> = BTreeSet::new();
    let mut parents: BTreeSet<String> = BTreeSet::new();
    let mut callers: BTreeSet<String> = BTreeSet::new();

    for node in &program.nodes {
        let nid = node.id.as_str().to_string();
        match &node.kind {
            NodeKind::Signal(s) => {
                let mut refs = Vec::new();
                collect_expr_refs(&s.init, &mut refs);
                if refs.contains(target) {
                    readers.insert(nid);
                }
            }
            NodeKind::Computed(c) => {
                let mut refs = Vec::new();
                collect_expr_refs(&c.expr, &mut refs);
                if refs.contains(target) {
                    readers.insert(nid);
                }
            }
            NodeKind::Action(a) => {
                for act in &a.actions {
                    collect_action_refs(act, target, &nid, &mut readers, &mut writers, &mut callers);
                }
            }
            NodeKind::Ui(u) => {
                if let UiBody::Children(ch) = &u.body {
                    if ch.contains(target) {
                        parents.insert(nid.clone());
                    }
                }
                if let UiBody::Text { interpolations, .. } = &u.body {
                    if interpolations.contains(target) {
                        readers.insert(nid.clone());
                    }
                }
                for arg in u.all_arg_values() {
                    if let aion_ast::UiArg::NodeRef(id) = arg {
                        if id == target {
                            readers.insert(nid.clone());
                            if matches!(u.widget.as_str(), "INP" | "SEL" | "SELECT" | "SW" | "SWITCH") {
                                writers.insert(nid.clone());
                            }
                        }
                    }
                }
                for ev in &u.events {
                    if let Some(g) = &ev.guard {
                        let mut refs = Vec::new();
                        collect_expr_refs(g, &mut refs);
                        if refs.contains(target) {
                            readers.insert(nid.clone());
                        }
                    }
                    collect_action_refs(&ev.action, target, &nid, &mut readers, &mut writers, &mut callers);
                }
            }
            NodeKind::Api(api) => {
                if &api.srv_ref == target || api.middlewares.contains(target) {
                    callers.insert(nid);
                }
            }
            _ => {}
        }
    }

    let declared = program.get(target).is_some();
    json!({
        "ok": declared,
        "mode": "refs",
        "target": target.as_str(),
        "declared": declared,
        "readers": readers.into_iter().collect::<Vec<_>>(),
        "writers": writers.into_iter().collect::<Vec<_>>(),
        "parents": parents.into_iter().collect::<Vec<_>>(),
        "callers": callers.into_iter().collect::<Vec<_>>()
    })
}

fn query_subtree(program: &Program, root: &NodeId) -> Value {
    let ui_map: HashMap<&NodeId, &FlatNode> = program
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Ui(_)))
        .map(|n| (&n.id, n))
        .collect();

    if !ui_map.contains_key(root) {
        return json!({
            "ok": false,
            "mode": "subtree",
            "root": root.as_str(),
            "error": format!("UI node `{root}` not found")
        });
    }

    let mut visited: BTreeSet<NodeId> = BTreeSet::new();
    let mut order: Vec<NodeId> = Vec::new();
    let mut queue: VecDeque<NodeId> = VecDeque::new();
    queue.push_back(root.clone());

    while let Some(curr) = queue.pop_front() {
        if !visited.insert(curr.clone()) {
            continue;
        }
        order.push(curr.clone());
        if let Some(node) = ui_map.get(&curr) {
            if let NodeKind::Ui(u) = &node.kind {
                if let UiBody::Children(ch) = &u.body {
                    for c in ch {
                        if ui_map.contains_key(c) && !visited.contains(c) {
                            queue.push_back(c.clone());
                        }
                    }
                }
            }
        }
    }

    let mut sub_nodes = Vec::new();
    let mut referenced_signals: BTreeSet<String> = BTreeSet::new();
    let mut referenced_actions: BTreeSet<String> = BTreeSet::new();
    let mut node_list = Vec::new();

    for id in &order {
        if let Some(node) = ui_map.get(id) {
            sub_nodes.push((*node).clone());
            if let NodeKind::Ui(u) = &node.kind {
                node_list.push(json!({
                    "id": id.as_str(),
                    "widget": u.widget
                }));
                let mut refs = Vec::new();
                if let UiBody::Text { interpolations, .. } = &u.body {
                    refs.extend(interpolations.iter().cloned());
                }
                for arg in u.all_arg_values() {
                    if let aion_ast::UiArg::NodeRef(r) = arg {
                        refs.push(r.clone());
                    }
                }
                for ev in &u.events {
                    if let Some(g) = &ev.guard {
                        collect_expr_refs(g, &mut refs);
                    }
                    collect_all_action_node_refs(&ev.action, &mut refs);
                }
                for r in refs {
                    match r.prefix() {
                        Some(aion_ast::NodePrefix::Signal) | Some(aion_ast::NodePrefix::Computed) => {
                            referenced_signals.insert(r.as_str().to_string());
                        }
                        Some(aion_ast::NodePrefix::Action) => {
                            referenced_actions.insert(r.as_str().to_string());
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    let snippet = aion_ast::format_program(&Program::new(sub_nodes));
    json!({
        "ok": true,
        "mode": "subtree",
        "root": root.as_str(),
        "node_count": node_list.len(),
        "nodes": node_list,
        "referenced_signals": referenced_signals.into_iter().collect::<Vec<_>>(),
        "referenced_actions": referenced_actions.into_iter().collect::<Vec<_>>(),
        "source": snippet
    })
}

fn query_orphans(program: &Program) -> Value {
    let mut all_refs: BTreeSet<NodeId> = BTreeSet::new();
    let mut child_refs: BTreeSet<NodeId> = BTreeSet::new();
    let mut used_components: BTreeSet<String> = BTreeSet::new();
    let mut root_ids: BTreeSet<NodeId> = BTreeSet::new();

    for node in &program.nodes {
        match &node.kind {
            NodeKind::Signal(s) => {
                let mut refs = Vec::new();
                collect_expr_refs(&s.init, &mut refs);
                all_refs.extend(refs);
            }
            NodeKind::Computed(c) => {
                let mut refs = Vec::new();
                collect_expr_refs(&c.expr, &mut refs);
                all_refs.extend(refs);
            }
            NodeKind::Action(a) => {
                let mut refs = Vec::new();
                for act in &a.actions {
                    collect_all_action_node_refs(act, &mut refs);
                }
                all_refs.extend(refs);
            }
            NodeKind::Ui(u) => {
                if u.widget == "ROOT" {
                    root_ids.insert(node.id.clone());
                }
                used_components.insert(u.widget.clone());
                if let UiBody::Children(ch) = &u.body {
                    for c in ch {
                        child_refs.insert(c.clone());
                        all_refs.insert(c.clone());
                    }
                }
                if let UiBody::Text { interpolations, .. } = &u.body {
                    all_refs.extend(interpolations.iter().cloned());
                }
                for arg in u.all_arg_values() {
                    if let aion_ast::UiArg::NodeRef(id) = arg {
                        all_refs.insert(id.clone());
                    }
                }
                for ev in &u.events {
                    if let Some(g) = &ev.guard {
                        let mut refs = Vec::new();
                        collect_expr_refs(g, &mut refs);
                        all_refs.extend(refs);
                    }
                    let mut refs = Vec::new();
                    collect_all_action_node_refs(&ev.action, &mut refs);
                    all_refs.extend(refs);
                }
            }
            _ => {}
        }
    }

    let mut orphan_signals = Vec::new();
    let mut orphan_computed = Vec::new();
    let mut orphan_actions = Vec::new();
    let mut orphan_components = Vec::new();
    let mut orphan_ui = Vec::new();

    for node in &program.nodes {
        match &node.kind {
            NodeKind::Signal(_) if !all_refs.contains(&node.id) => {
                orphan_signals.push(node.id.as_str());
            }
            NodeKind::Computed(_) if !all_refs.contains(&node.id) => {
                orphan_computed.push(node.id.as_str());
            }
            NodeKind::Action(_) if !all_refs.contains(&node.id) => {
                orphan_actions.push(node.id.as_str());
            }
            NodeKind::Component(c) => {
                let short = c.name.strip_prefix("CMP_").unwrap_or(&c.name);
                if !used_components.contains(&c.name) && !used_components.contains(short) {
                    orphan_components.push(node.id.as_str());
                }
            }
            NodeKind::Ui(_) if !root_ids.contains(&node.id) && !child_refs.contains(&node.id) => {
                orphan_ui.push(node.id.as_str());
            }
            _ => {}
        }
    }

    let total_orphans = orphan_signals.len()
        + orphan_computed.len()
        + orphan_actions.len()
        + orphan_components.len()
        + orphan_ui.len();

    json!({
        "ok": true,
        "mode": "orphans",
        "total_orphans": total_orphans,
        "signals": orphan_signals,
        "computed": orphan_computed,
        "actions": orphan_actions,
        "components": orphan_components,
        "ui": orphan_ui
    })
}

fn collect_expr_refs(expr: &Expr, out: &mut Vec<NodeId>) {
    match &expr.kind {
        ExprKind::NodeRef(id) => out.push(id.clone()),
        ExprKind::Member { object, .. } => collect_expr_refs(object, out),
        ExprKind::Call { callee, args } => {
            collect_expr_refs(callee, out);
            for a in args {
                collect_expr_refs(a, out);
            }
        }
        ExprKind::Object(entries) => {
            for (_, v) in entries {
                collect_expr_refs(v, out);
            }
        }
        ExprKind::List(items) => {
            for i in items {
                collect_expr_refs(i, out);
            }
        }
        ExprKind::Binary { left, right, .. } => {
            collect_expr_refs(left, out);
            collect_expr_refs(right, out);
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            collect_expr_refs(cond, out);
            collect_expr_refs(then_expr, out);
            collect_expr_refs(else_expr, out);
        }
        ExprKind::Not(inner) => collect_expr_refs(inner, out),
        _ => {}
    }
}

fn collect_all_action_node_refs(action: &EventAction, out: &mut Vec<NodeId>) {
    match action {
        EventAction::Call { api, payload, bind } => {
            out.push(api.clone());
            collect_expr_refs(payload, out);
            if let Some(b) = bind {
                out.push(b.signal.clone());
                collect_expr_refs(&b.value, out);
            }
        }
        EventAction::Toast { message } => collect_expr_refs(message, out),
        EventAction::Set { signal, value } => {
            out.push(signal.clone());
            collect_expr_refs(value, out);
        }
        EventAction::Generic { args, .. } => {
            for a in args {
                collect_expr_refs(a, out);
            }
        }
        EventAction::Block { actions } => {
            for a in actions {
                collect_all_action_node_refs(a, out);
            }
        }
    }
}

fn collect_action_refs(
    action: &EventAction,
    target: &NodeId,
    owner_id: &str,
    readers: &mut BTreeSet<String>,
    writers: &mut BTreeSet<String>,
    callers: &mut BTreeSet<String>,
) {
    match action {
        EventAction::Call { api, payload, bind } => {
            if api == target {
                callers.insert(owner_id.to_string());
            }
            let mut refs = Vec::new();
            collect_expr_refs(payload, &mut refs);
            if refs.contains(target) {
                readers.insert(owner_id.to_string());
            }
            if let Some(b) = bind {
                if &b.signal == target {
                    writers.insert(owner_id.to_string());
                }
                let mut brefs = Vec::new();
                collect_expr_refs(&b.value, &mut brefs);
                if brefs.contains(target) {
                    readers.insert(owner_id.to_string());
                }
            }
        }
        EventAction::Toast { message } => {
            let mut refs = Vec::new();
            collect_expr_refs(message, &mut refs);
            if refs.contains(target) {
                readers.insert(owner_id.to_string());
            }
        }
        EventAction::Set { signal, value } => {
            if signal == target {
                writers.insert(owner_id.to_string());
            }
            let mut refs = Vec::new();
            collect_expr_refs(value, &mut refs);
            if refs.contains(target) {
                readers.insert(owner_id.to_string());
            }
        }
        EventAction::Generic { name, args } => {
            if name == "RUN" || name == "NAV" {
                if let Some(Expr {
                    kind: ExprKind::NodeRef(id),
                    ..
                }) = args.first()
                {
                    if id == target {
                        callers.insert(owner_id.to_string());
                    }
                }
            }
            if matches!(name.as_str(), "PUSH" | "SETAT" | "REMOVE") {
                if let Some(Expr {
                    kind: ExprKind::NodeRef(id),
                    ..
                }) = args.first()
                {
                    if id == target {
                        writers.insert(owner_id.to_string());
                    }
                }
            }
            for a in args {
                let mut refs = Vec::new();
                collect_expr_refs(a, &mut refs);
                if refs.contains(target) {
                    readers.insert(owner_id.to_string());
                }
            }
        }
        EventAction::Block { actions } => {
            for a in actions {
                collect_action_refs(a, target, owner_id, readers, writers, callers);
            }
        }
    }
}
