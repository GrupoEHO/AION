use std::collections::{HashMap, HashSet};

use crate::ast::{
    ComponentNode, EventAction, EventHandler, Expr, ExprKind, FlatNode, NodeId, NodeKind, Program,
    SignalAssign, UiArg, UiBody, UiNode,
};
use crate::diagnostic::{Diagnostic, Phase, Span};

/// Expands all `#CMP_*` parameterized component instantiations into deterministic flat `#N_*` nodes
/// without ID collisions. Returns diagnostics if a component instantiation has missing or unknown params.
pub fn expand_components(program: &Program) -> Result<Program, Vec<Diagnostic>> {
    let mut components: HashMap<String, (&ComponentNode, &NodeId)> = HashMap::new();
    for node in &program.nodes {
        if let NodeKind::Component(cmp) = &node.kind {
            components.insert(cmp.name.clone(), (cmp, &node.id));
            if let Some(short) = cmp.name.strip_prefix("CMP_") {
                components.insert(short.to_string(), (cmp, &node.id));
            }
        }
    }

    if components.is_empty() {
        return Ok(program.clone());
    }

    let mut diagnostics = Vec::new();
    let mut out_nodes = Vec::new();

    for node in &program.nodes {
        match &node.kind {
            NodeKind::Component(_) => {
                // Component definitions are expanded at instantiation sites.
            }
            NodeKind::Ui(ui) => {
                if let Some((cmp, _cmp_id)) = components.get(&ui.widget).copied() {
                    let expanded = expand_single_instance(
                        &node.id,
                        node.span,
                        ui,
                        cmp,
                        &components,
                        0,
                        &mut diagnostics,
                    );
                    out_nodes.extend(expanded);
                } else {
                    out_nodes.push(node.clone());
                }
            }
            _ => out_nodes.push(node.clone()),
        }
    }

    if diagnostics.is_empty() {
        Ok(Program::new(out_nodes))
    } else {
        Err(diagnostics)
    }
}

fn expand_single_instance(
    inst_id: &NodeId,
    inst_span: Span,
    inst_ui: &UiNode,
    cmp: &ComponentNode,
    all_components: &HashMap<String, (&ComponentNode, &NodeId)>,
    depth: usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<FlatNode> {
    if depth > 8 {
        diagnostics.push(
            Diagnostic::error(
                "E_CIRCULAR_REF",
                Phase::Checker,
                format!(
                    "component expansion depth limit exceeded while instantiating `{}` in `{inst_id}`",
                    cmp.name
                ),
                inst_span,
            )
            .with_node_id(inst_id.as_str()),
        );
        return Vec::new();
    }

    // Bind parameters (supports both named `param:val` and positional args).
    let mut param_map: HashMap<String, UiArg> = HashMap::new();
    let allowed_names: HashSet<&str> = cmp.params.iter().map(|p| p.name.as_str()).collect();
    let mut positional_idx = 0usize;

    for arg in &inst_ui.args {
        match arg {
            UiArg::Named { key, value } => {
                if !allowed_names.contains(key.as_str()) {
                    let expected: Vec<&str> = cmp.params.iter().map(|p| p.name.as_str()).collect();
                    diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_UI_PROP",
                            Phase::Checker,
                            format!(
                                "component `{}` instantiated at `{inst_id}` has no parameter `{key}`",
                                cmp.name
                            ),
                            inst_span,
                        )
                        .with_node_id(inst_id.as_str())
                        .with_expected(expected.join(", "))
                        .with_found(key.clone()),
                    );
                } else {
                    param_map.insert(key.clone(), value.as_ref().clone());
                }
            }
            other => {
                if let Some(param) = cmp.params.get(positional_idx) {
                    param_map.insert(param.name.clone(), other.clone());
                    positional_idx += 1;
                }
            }
        }
    }

    for p in &cmp.params {
        if !param_map.contains_key(&p.name) {
            if let Some(default_val) = &p.default {
                param_map.insert(p.name.clone(), default_val.clone());
            } else {
                diagnostics.push(
                    Diagnostic::error(
                        "E_ARG_COUNT",
                        Phase::Checker,
                        format!(
                            "component `{}` instantiated at `{inst_id}` is missing required parameter `{}:{}`",
                            cmp.name, p.name, p.ty
                        ),
                        inst_span,
                    )
                    .with_node_id(inst_id.as_str())
                    .with_expected(format!("{}:{}", p.name, p.ty)),
                );
            }
        }
    }

    // Identify the root UI node inside the component (first UI node not referenced as a child).
    let mut child_refs: HashSet<NodeId> = HashSet::new();
    let mut inner_ui_ids: Vec<NodeId> = Vec::new();
    for inner in &cmp.nodes {
        if let NodeKind::Ui(u) = &inner.kind {
            inner_ui_ids.push(inner.id.clone());
            if let UiBody::Children(ch) = &u.body {
                for c in ch {
                    child_refs.insert(c.clone());
                }
            }
        }
    }
    let root_inner_id = inner_ui_ids
        .iter()
        .find(|id| !child_refs.contains(*id))
        .cloned()
        .or_else(|| inner_ui_ids.first().cloned());

    let inst_prefix = inst_id.as_str().trim_start_matches('#');
    let mut id_remap: HashMap<NodeId, NodeId> = HashMap::new();
    for inner in &cmp.nodes {
        if Some(&inner.id) == root_inner_id.as_ref() {
            id_remap.insert(inner.id.clone(), inst_id.clone());
        } else {
            let inner_raw = inner.id.as_str().trim_start_matches('#');
            let prefix_char = inner_raw.chars().next().unwrap_or('N');
            let mapped = NodeId::new(format!("#{prefix_char}_{inst_prefix}__{inner_raw}"));
            id_remap.insert(inner.id.clone(), mapped);
        }
    }

    // If the root is a non-input container (e.g. FLEX) wrapping a single input widget
    // (INP, SEL, or SW), route `@change` (and paired `@err`/`@loading`) to that input node.
    let root_is_input = cmp.nodes.iter().any(|n| {
        Some(&n.id) == root_inner_id.as_ref()
            && matches!(&n.kind, NodeKind::Ui(u) if matches!(u.widget.as_str(), "INP" | "SEL" | "SW"))
    });
    let inner_inputs: Vec<NodeId> = cmp
        .nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Ui(u) if matches!(u.widget.as_str(), "INP" | "SEL" | "SW") => {
                Some(n.id.clone())
            }
            _ => None,
        })
        .collect();
    let change_target_id = if !root_is_input && inner_inputs.len() == 1 {
        Some(inner_inputs[0].clone())
    } else {
        None
    };
    let inst_has_change = inst_ui.events.iter().any(|e| e.event == "change");

    let mut result = Vec::new();
    for inner in &cmp.nodes {
        let new_id = id_remap
            .get(&inner.id)
            .cloned()
            .unwrap_or_else(|| inner.id.clone());
        let mut cloned = inner.clone();
        cloned.id = new_id.clone();
        cloned.span = inst_span;

        if let NodeKind::Ui(ref mut u) = cloned.kind {
            u.args = u
                .args
                .iter()
                .map(|a| subst_ui_arg(a, &param_map, &id_remap))
                .collect();
            u.body = subst_ui_body(&u.body, &param_map, &id_remap, &inst_ui.body);
            u.events = u
                .events
                .iter()
                .map(|ev| subst_event_handler(ev, &param_map, &id_remap))
                .collect();
            if Some(&inner.id) == change_target_id.as_ref() && inst_has_change {
                for ev in &inst_ui.events {
                    if matches!(ev.event.as_str(), "change" | "err" | "loading") {
                        u.events.push(ev.clone());
                    }
                }
            }
            if Some(&inner.id) == root_inner_id.as_ref() {
                for ev in &inst_ui.events {
                    if change_target_id.is_some()
                        && inst_has_change
                        && matches!(ev.event.as_str(), "change" | "err" | "loading")
                    {
                        continue;
                    }
                    u.events.push(ev.clone());
                }
            }

            // Support nested component instantiations cleanly.
            if let Some((nested_cmp, _)) = all_components.get(&u.widget).copied() {
                let nested = expand_single_instance(
                    &new_id,
                    inst_span,
                    u,
                    nested_cmp,
                    all_components,
                    depth + 1,
                    diagnostics,
                );
                result.extend(nested);
                continue;
            }
        }
        result.push(cloned);
    }

    result
}

fn ui_arg_to_string(arg: &UiArg) -> String {
    match arg {
        UiArg::Str(s) => s.clone(),
        UiArg::Int(n) => n.to_string(),
        UiArg::Float(f) => f.to_string(),
        UiArg::Percent(p) => format!("{p}%"),
        UiArg::Bool(b) => b.to_string(),
        UiArg::HexColor(c) => c.clone(),
        UiArg::Ident(s) => s.clone(),
        UiArg::NodeRef(id) => id.to_string(),
        UiArg::Named { value, .. } => ui_arg_to_string(value),
    }
}

fn ui_arg_to_expr(arg: &UiArg, span: Span) -> Expr {
    let kind = match arg {
        UiArg::Int(n) => ExprKind::Int(*n),
        UiArg::Float(f) | UiArg::Percent(f) => ExprKind::Float(*f),
        UiArg::Bool(b) => ExprKind::Bool(*b),
        UiArg::Str(s) | UiArg::HexColor(s) => ExprKind::Str(s.clone()),
        UiArg::Ident(s) => ExprKind::Ident(s.clone()),
        UiArg::NodeRef(id) => ExprKind::NodeRef(id.clone()),
        UiArg::Named { value, .. } => return ui_arg_to_expr(value, span),
    };
    Expr { kind, span }
}

fn subst_ui_arg(
    arg: &UiArg,
    params: &HashMap<String, UiArg>,
    id_remap: &HashMap<NodeId, NodeId>,
) -> UiArg {
    match arg {
        UiArg::Named { key, value } => UiArg::Named {
            key: key.clone(),
            value: Box::new(subst_ui_arg(value, params, id_remap)),
        },
        UiArg::Ident(name) => {
            if let Some(bound) = params.get(name) {
                bound.clone()
            } else {
                UiArg::Ident(name.clone())
            }
        }
        UiArg::Str(s) => {
            if let Some(inner) = s.strip_prefix('{').and_then(|r| r.strip_suffix('}')) {
                if let Some(bound) = params.get(inner) {
                    return bound.clone();
                }
            }
            let mut out = s.clone();
            for (k, v) in params {
                let placeholder = format!("{{{k}}}");
                if out.contains(&placeholder) {
                    out = out.replace(&placeholder, &ui_arg_to_string(v));
                }
            }
            UiArg::Str(out)
        }
        UiArg::NodeRef(id) => UiArg::NodeRef(id_remap.get(id).cloned().unwrap_or_else(|| id.clone())),
        other => other.clone(),
    }
}

fn subst_ui_body(
    body: &UiBody,
    params: &HashMap<String, UiArg>,
    id_remap: &HashMap<NodeId, NodeId>,
    inst_body: &UiBody,
) -> UiBody {
    match body {
        UiBody::Empty => UiBody::Empty,
        UiBody::Children(ch) => {
            if ch.len() == 1 && ch[0].as_str() == "#SLOT" {
                match inst_body {
                    UiBody::Options(_) | UiBody::Text { .. } => return inst_body.clone(),
                    UiBody::Children(inst_ch) => return UiBody::Children(inst_ch.clone()),
                    UiBody::Empty => return UiBody::Empty,
                }
            }
            let mut expanded = Vec::with_capacity(ch.len());
            for c in ch {
                if c.as_str() == "#SLOT" {
                    if let UiBody::Children(inst_ch) = inst_body {
                        expanded.extend(inst_ch.iter().cloned());
                    }
                } else {
                    expanded.push(id_remap.get(c).cloned().unwrap_or_else(|| c.clone()));
                }
            }
            if expanded.is_empty() {
                UiBody::Empty
            } else {
                UiBody::Children(expanded)
            }
        }
        UiBody::Text { template, .. } => {
            let mut out = template.clone();
            for (k, v) in params {
                let placeholder = format!("{{{k}}}");
                if out.contains(&placeholder) {
                    let replacement = match v {
                        UiArg::NodeRef(id) => format!("{{{id}}}"),
                        other => ui_arg_to_string(other),
                    };
                    out = out.replace(&placeholder, &replacement);
                }
            }
            for (old_id, new_id) in id_remap {
                let placeholder = format!("{{{old_id}}}");
                if out.contains(&placeholder) {
                    out = out.replace(&placeholder, &format!("{{{new_id}}}"));
                }
            }
            let interpolations = extract_signal_interpolations(&out);
            UiBody::Text {
                template: out,
                interpolations,
            }
        }
        UiBody::Options(opts) => UiBody::Options(
            opts.iter()
                .map(|o| {
                    let mut out = o.clone();
                    for (k, v) in params {
                        let placeholder = format!("{{{k}}}");
                        if out.contains(&placeholder) {
                            out = out.replace(&placeholder, &ui_arg_to_string(v));
                        }
                    }
                    out
                })
                .collect(),
        ),
    }
}

fn extract_signal_interpolations(template: &str) -> Vec<NodeId> {
    let mut ids = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find("{#") {
        let after = &rest[open + 1..];
        if let Some(close) = after.find('}') {
            let tag = &after[..close];
            if tag.len() >= 2 && tag[1..].chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                ids.push(NodeId::new(tag));
            }
            rest = &after[close + 1..];
        } else {
            break;
        }
    }
    ids
}

fn subst_event_handler(
    ev: &EventHandler,
    params: &HashMap<String, UiArg>,
    id_remap: &HashMap<NodeId, NodeId>,
) -> EventHandler {
    EventHandler {
        event: ev.event.clone(),
        guard: ev.guard.as_ref().map(|g| subst_expr(g, params, id_remap)),
        action: subst_event_action(&ev.action, params, id_remap),
        span: ev.span,
    }
}

fn subst_event_action(
    action: &EventAction,
    params: &HashMap<String, UiArg>,
    id_remap: &HashMap<NodeId, NodeId>,
) -> EventAction {
    match action {
        EventAction::Call { api, payload, bind } => EventAction::Call {
            api: id_remap.get(api).cloned().unwrap_or_else(|| api.clone()),
            payload: subst_expr(payload, params, id_remap),
            bind: bind.as_ref().map(|b| SignalAssign {
                signal: id_remap
                    .get(&b.signal)
                    .cloned()
                    .unwrap_or_else(|| b.signal.clone()),
                value: subst_expr(&b.value, params, id_remap),
                span: b.span,
            }),
        },
        EventAction::Toast { message } => EventAction::Toast {
            message: subst_expr(message, params, id_remap),
        },
        EventAction::Set { signal, value } => EventAction::Set {
            signal: id_remap
                .get(signal)
                .cloned()
                .unwrap_or_else(|| signal.clone()),
            value: subst_expr(value, params, id_remap),
        },
        EventAction::Generic { name, args } => EventAction::Generic {
            name: name.clone(),
            args: args
                .iter()
                .map(|a| subst_expr(a, params, id_remap))
                .collect(),
        },
        EventAction::Block { actions } => EventAction::Block {
            actions: actions
                .iter()
                .map(|a| subst_event_action(a, params, id_remap))
                .collect(),
        },
    }
}

fn subst_expr(
    expr: &Expr,
    params: &HashMap<String, UiArg>,
    id_remap: &HashMap<NodeId, NodeId>,
) -> Expr {
    let kind = match &expr.kind {
        ExprKind::Ident(name) => {
            if let Some(bound) = params.get(name) {
                return ui_arg_to_expr(bound, expr.span);
            }
            ExprKind::Ident(name.clone())
        }
        ExprKind::NodeRef(id) => {
            ExprKind::NodeRef(id_remap.get(id).cloned().unwrap_or_else(|| id.clone()))
        }
        ExprKind::Member { object, field } => ExprKind::Member {
            object: Box::new(subst_expr(object, params, id_remap)),
            field: field.clone(),
        },
        ExprKind::Call { callee, args } => ExprKind::Call {
            callee: Box::new(subst_expr(callee, params, id_remap)),
            args: args
                .iter()
                .map(|a| subst_expr(a, params, id_remap))
                .collect(),
        },
        ExprKind::Object(entries) => ExprKind::Object(
            entries
                .iter()
                .map(|(k, v)| (k.clone(), subst_expr(v, params, id_remap)))
                .collect(),
        ),
        ExprKind::List(items) => ExprKind::List(
            items
                .iter()
                .map(|i| subst_expr(i, params, id_remap))
                .collect(),
        ),
        ExprKind::Binary { op, left, right } => ExprKind::Binary {
            op: *op,
            left: Box::new(subst_expr(left, params, id_remap)),
            right: Box::new(subst_expr(right, params, id_remap)),
        },
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => ExprKind::Ternary {
            cond: Box::new(subst_expr(cond, params, id_remap)),
            then_expr: Box::new(subst_expr(then_expr, params, id_remap)),
            else_expr: Box::new(subst_expr(else_expr, params, id_remap)),
        },
        other => other.clone(),
    };
    Expr {
        kind,
        span: expr.span,
    }
}
