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

    let prefix_filter = args.get("prefix").and_then(Value::as_str);
    let file_filter = args.get("file").and_then(Value::as_str);

    match mode {
        "summary" => Ok(query_summary(program, prefix_filter, file_filter)),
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
        "slice" => {
            let root = args
                .get("root")
                .or_else(|| args.get("target"))
                .or_else(|| args.get("id"))
                .and_then(Value::as_str)
                .ok_or_else(|| "mode `slice` requires string argument `root` (e.g. \"#N_screen_home\")".to_string())?;
            Ok(query_slice(program, &NodeId::new(root)))
        }
        "orphans" => Ok(query_orphans(program, prefix_filter, file_filter)),
        other => Err(format!(
            "unknown aion_query mode `{other}` (expected: summary, refs, subtree, slice, orphans)"
        )),
    }
}

fn node_matches_filters(
    node: &FlatNode,
    prefix_filter: Option<&str>,
    file_filter: Option<&str>,
) -> bool {
    if let Some(ff) = file_filter {
        let norm_ff = ff.replace('\\', "/");
        match node.source_file.as_deref() {
            Some(sf) if sf == norm_ff || sf.ends_with(&format!("/{norm_ff}")) || sf.contains(&norm_ff) => {}
            _ => return false,
        }
    }
    if let Some(pf) = prefix_filter {
        let id = node.id.as_str();
        let after_kind = id
            .split_once('_')
            .map(|(_, rest)| rest)
            .unwrap_or(id.trim_start_matches('#'));
        if !id.starts_with(pf) && !after_kind.starts_with(pf) {
            return false;
        }
    }
    true
}

fn query_summary(
    program: &Program,
    prefix_filter: Option<&str>,
    file_filter: Option<&str>,
) -> Value {
    let mut files: BTreeSet<String> = BTreeSet::new();
    let mut matched_nodes = 0usize;
    let mut ext_modules = Vec::new();
    let mut servers = Vec::new();
    let mut middlewares = Vec::new();
    let mut models = Vec::new();
    let mut apis = Vec::new();
    let mut enums = Vec::new();
    let mut fns = Vec::new();
    let mut jobs = Vec::new();
    let mut tasks = Vec::new();
    let mut signals = Vec::new();
    let mut computed = Vec::new();
    let mut actions = Vec::new();
    let mut components = Vec::new();
    let mut themes = Vec::new();
    let mut tests = Vec::new();
    let mut screens = Vec::new();
    let mut ui_ids = Vec::new();
    let mut child_refs: BTreeSet<NodeId> = BTreeSet::new();

    for node in &program.nodes {
        if let Some(sf) = &node.source_file {
            files.insert(sf.clone());
        }
        if !node_matches_filters(node, prefix_filter, file_filter) {
            continue;
        }
        matched_nodes += 1;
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
            NodeKind::Enum(e) => enums.push(json!({
                "id": node.id.as_str(),
                "variants": e.variants
            })),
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
                "params": a.params.iter().map(|p| format!("{}:{}", p.name, p.ty)).collect::<Vec<_>>(),
                "steps": a.actions.len()
            })),
            NodeKind::Component(c) => components.push(json!({
                "id": node.id.as_str(),
                "name": c.name,
                "params": c.params.iter().map(|p| format!("{}:{}", p.name, p.ty)).collect::<Vec<_>>()
            })),
            NodeKind::Theme(t) => themes.push(json!({
                "id": node.id.as_str(),
                "mode": t.mode_signal.as_ref().map(|m| m.as_str()),
                "tokens": t.tokens.iter().map(|tok| tok.name.as_str()).collect::<Vec<_>>()
            })),
            NodeKind::Test(t) => tests.push(json!({
                "id": node.id.as_str(),
                "kind": t.kind,
                "steps": t.steps.len()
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
        "total_nodes": matched_nodes,
        "total_ui_nodes": ui_ids.len(),
        "files": files.into_iter().collect::<Vec<_>>(),
        "filter_prefix": prefix_filter,
        "filter_file": file_filter,
        "roots": roots,
        "screens": screens,
        "ext_modules": ext_modules,
        "enums": enums,
        "themes": themes,
        "tests": tests,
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

fn query_slice(program: &Program, root: &NodeId) -> Value {
    let node_map: HashMap<&NodeId, &FlatNode> = program
        .nodes
        .iter()
        .map(|n| (&n.id, n))
        .collect();
    if !matches!(node_map.get(root).map(|n| &n.kind), Some(NodeKind::Ui(_))) {
        return json!({
            "ok": false,
            "mode": "slice",
            "root": root.as_str(),
            "error": format!("UI node `{root}` not found")
        });
    }

    let mut ui_visited: BTreeSet<NodeId> = BTreeSet::new();
    let mut ui_order: Vec<NodeId> = Vec::new();
    let mut queue: VecDeque<NodeId> = VecDeque::new();
    queue.push_back(root.clone());

    let mut dep_ids: BTreeSet<NodeId> = BTreeSet::new();
    let collect_text_refs = |text: &str, out: &mut BTreeSet<NodeId>| {
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'#' {
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                if i > start + 1 {
                    let cand = NodeId::new(&text[start..i]);
                    if node_map.contains_key(&cand) {
                        out.insert(cand);
                    }
                }
            } else {
                i += 1;
            }
        }
    };

    while let Some(curr) = queue.pop_front() {
        if !ui_visited.insert(curr.clone()) {
            continue;
        }
        ui_order.push(curr.clone());
        if let Some(node) = node_map.get(&curr) {
            let formatted = aion_ast::format_node(node);
            let mut found = BTreeSet::new();
            collect_text_refs(&formatted, &mut found);
            for ref_id in found {
                if ref_id == curr {
                    continue;
                }
                if matches!(node_map.get(&ref_id).map(|n| &n.kind), Some(NodeKind::Ui(_))) {
                    if !ui_visited.contains(&ref_id) {
                        queue.push_back(ref_id);
                    }
                } else {
                    dep_ids.insert(ref_id);
                }
            }
        }
    }

    // Include #THEME if any UI node references `theme.`
    let mut uses_theme = false;
    for id in &ui_order {
        if let Some(node) = node_map.get(id) {
            if aion_ast::format_node(node).contains("theme.") {
                uses_theme = true;
                break;
            }
        }
    }
    if uses_theme {
        for n in &program.nodes {
            if matches!(n.kind, NodeKind::Theme(_)) {
                dep_ids.insert(n.id.clone());
            }
        }
    }

    // One transitive hop for non-UI dependencies (e.g. #ACT -> #S/#API/#E, #C -> #S, #S -> #M/#E)
    let initial_deps: Vec<NodeId> = dep_ids.iter().cloned().collect();
    for dep in initial_deps {
        if let Some(node) = node_map.get(&dep) {
            let formatted = aion_ast::format_node(node);
            let mut found = BTreeSet::new();
            collect_text_refs(&formatted, &mut found);
            for ref_id in found {
                if !matches!(node_map.get(&ref_id).map(|n| &n.kind), Some(NodeKind::Ui(_))) {
                    dep_ids.insert(ref_id);
                }
            }
        }
    }

    let mut code_lines: Vec<String> = Vec::new();
    let mut dep_list: Vec<&str> = Vec::new();
    for n in &program.nodes {
        if dep_ids.contains(&n.id) {
            dep_list.push(n.id.as_str());
            code_lines.push(aion_ast::format_node(n));
        }
    }
    for id in &ui_order {
        if let Some(n) = node_map.get(id) {
            code_lines.push(aion_ast::format_node(n));
        }
    }

    json!({
        "ok": true,
        "mode": "slice",
        "root": root.as_str(),
        "ui_count": ui_order.len(),
        "dep_count": dep_list.len(),
        "ui_nodes": ui_order.iter().map(|id| id.as_str()).collect::<Vec<_>>(),
        "dependencies": dep_list,
        "code": code_lines.join("\n")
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

fn query_orphans(
    program: &Program,
    prefix_filter: Option<&str>,
    file_filter: Option<&str>,
) -> Value {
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
        if !node_matches_filters(node, prefix_filter, file_filter) {
            continue;
        }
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
        EventAction::For { iter, actions, .. } => {
            collect_expr_refs(iter, out);
            for a in actions {
                collect_all_action_node_refs(a, out);
            }
        }
        EventAction::Let { value, .. } | EventAction::AssignLocal { value, .. } => {
            collect_expr_refs(value, out);
        }
        EventAction::If {
            cond,
            then_actions,
            else_actions,
        } => {
            collect_expr_refs(cond, out);
            for a in then_actions {
                collect_all_action_node_refs(a, out);
            }
            if let Some(ea) = else_actions {
                for a in ea {
                    collect_all_action_node_refs(a, out);
                }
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
            if matches!(
                name.as_str(),
                "PUSH" | "SETAT" | "REMOVE" | "UPDATE_WHERE" | "REMOVE_WHERE"
            ) {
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
        EventAction::For { iter, actions, .. } => {
            let mut refs = Vec::new();
            collect_expr_refs(iter, &mut refs);
            if refs.contains(target) {
                readers.insert(owner_id.to_string());
            }
            for a in actions {
                collect_action_refs(a, target, owner_id, readers, writers, callers);
            }
        }
        EventAction::Let { value, .. } | EventAction::AssignLocal { value, .. } => {
            let mut refs = Vec::new();
            collect_expr_refs(value, &mut refs);
            if refs.contains(target) {
                readers.insert(owner_id.to_string());
            }
        }
        EventAction::If {
            cond,
            then_actions,
            else_actions,
        } => {
            let mut refs = Vec::new();
            collect_expr_refs(cond, &mut refs);
            if refs.contains(target) {
                readers.insert(owner_id.to_string());
            }
            for a in then_actions {
                collect_action_refs(a, target, owner_id, readers, writers, callers);
            }
            if let Some(ea) = else_actions {
                for a in ea {
                    collect_action_refs(a, target, owner_id, readers, writers, callers);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_summary_filters_by_prefix_and_source_file() {
        let mut prog = aion_parser::parse_program(
            r##"
#S_billing_total:f64 = 0.0
#S_inv_count:i32 = 0
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, justify:start, align:start, gap:8]{#N_billing_lbl, #N_inv_lbl}
#N_billing_lbl:TXT[size:14, weight:600, color:#0F172A]{"{#S_billing_total}"}
#N_inv_lbl:TXT[size:14, weight:600, color:#0F172A]{"{#S_inv_count}"}
"##,
        )
        .expect("parse");
        for node in &mut prog.nodes {
            if node.id.as_str().contains("billing_") {
                node.source_file = Some("modules/billing.aion".to_string());
            } else if node.id.as_str().contains("inv_") {
                node.source_file = Some("modules/inventory.aion".to_string());
            } else {
                node.source_file = Some("app.aion".to_string());
            }
        }

        let by_prefix = run_query(&prog, &json!({ "mode": "summary", "prefix": "billing_" })).unwrap();
        assert_eq!(by_prefix["total_nodes"], json!(2));
        assert_eq!(by_prefix["signals"].as_array().unwrap().len(), 1);
        assert_eq!(by_prefix["signals"][0]["id"], json!("#S_billing_total"));

        let by_file = run_query(&prog, &json!({ "mode": "summary", "file": "inventory.aion" })).unwrap();
        assert_eq!(by_file["total_nodes"], json!(2));
        assert_eq!(by_file["signals"][0]["id"], json!("#S_inv_count"));
        assert_eq!(by_file["files"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn query_slice_extracts_single_screen_and_dependencies() {
        let prog = aion_parser::parse_program(
            r##"
#THEME{bg: #FFFFFF, primary: #2563EB}
#S_quotes_count:i32 = 10
#S_unrelated:str = "ignore me"
#ACT_bump_quotes() { #S_quotes_count = #S_quotes_count + 1 }
#N_root:ROOT[pad:0, w:100%, h:100%, bg:theme.bg]{#N_router}
#N_router:ROUTER[initial:#N_scr_quotes]{#N_scr_quotes, #N_scr_other}
#N_scr_quotes:FLEX[dir:col, justify:start, align:start, gap:8, w:100%, h:100%]{#N_q_btn}
#N_q_btn:BTN[w:140, h:44, r:8, bg:theme.primary]{#N_q_lbl} @tap->RUN(#ACT_bump_quotes)
#N_q_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Cotizaciones: {#S_quotes_count}"}
#N_scr_other:FLEX[dir:col, justify:start, align:start, gap:8, w:100%, h:100%]{#N_other_lbl}
#N_other_lbl:TXT[size:14, weight:400, color:#0F172A]{"{#S_unrelated}"}
"##,
        )
        .expect("parse");

        let slice = run_query(&prog, &json!({ "mode": "slice", "root": "#N_scr_quotes" })).unwrap();
        assert_eq!(slice["ok"], json!(true));
        let code = slice["code"].as_str().unwrap();
        assert!(code.contains("#N_scr_quotes"));
        assert!(code.contains("#S_quotes_count"));
        assert!(code.contains("#ACT_bump_quotes"));
        assert!(code.contains("#THEME"));
        assert!(!code.contains("#S_unrelated"));
        assert!(!code.contains("#N_scr_other"));
    }
}
