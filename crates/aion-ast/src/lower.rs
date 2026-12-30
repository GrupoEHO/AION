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
                    let mut expanded = expand_single_instance(
                        &node.id,
                        node.span,
                        ui,
                        cmp,
                        &components,
                        0,
                        &mut diagnostics,
                    );
                    if node.module_id.is_some() {
                        for n in &mut expanded {
                            n.module_id = node.module_id.clone();
                        }
                    }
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
                .map(|a| subst_ui_arg(a, &param_map, &id_remap, inst_id, inst_span, diagnostics))
                .collect();
            u.body = subst_ui_body(
                &u.body,
                &param_map,
                &id_remap,
                &inst_ui.body,
                inst_id,
                inst_span,
                diagnostics,
            );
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

fn format_expr_path(expr: &Expr) -> Option<String> {
    match &expr.kind {
        ExprKind::Ident(name) => Some(name.clone()),
        ExprKind::NodeRef(id) => Some(id.to_string()),
        ExprKind::Member { object, field } => {
            let base = format_expr_path(object)?;
            Some(format!("{base}.{field}"))
        }
        _ => None,
    }
}

fn format_expr_for_call_arg(expr: &Expr) -> Option<String> {
    match &expr.kind {
        ExprKind::Str(s) => Some(format!("\"{s}\"")),
        ExprKind::Int(n) => Some(n.to_string()),
        ExprKind::Float(f) => Some(f.to_string()),
        ExprKind::Bool(b) => Some(b.to_string()),
        ExprKind::Null => Some("null".to_string()),
        _ => format_expr_path(expr),
    }
}

fn format_expr_for_template(expr: &Expr) -> Option<String> {
    match &expr.kind {
        ExprKind::Str(s) => Some(s.clone()),
        ExprKind::Int(n) => Some(n.to_string()),
        ExprKind::Float(f) => Some(f.to_string()),
        ExprKind::Bool(b) => Some(b.to_string()),
        ExprKind::Null => Some(String::new()),
        ExprKind::NodeRef(id) => Some(format!("{{{id}}}")),
        ExprKind::Member { .. } => format_expr_path(expr).map(|path| format!("{{{path}}}")),
        ExprKind::Call { callee, args } => {
            if let ExprKind::Ident(fn_name) = &callee.kind {
                let mut formatted = Vec::with_capacity(args.len());
                for a in args {
                    formatted.push(format_expr_for_call_arg(a)?);
                }
                Some(format!("{{{fn_name}({})}}", formatted.join(", ")))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn ui_arg_to_template_replacement(
    param_name: &str,
    arg: &UiArg,
    inst_id: &NodeId,
    inst_span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> String {
    match arg {
        UiArg::Str(s) => s.clone(),
        UiArg::Int(n) => n.to_string(),
        UiArg::Float(f) => f.to_string(),
        UiArg::Percent(p) => format!("{p}%"),
        UiArg::Bool(b) => b.to_string(),
        UiArg::HexColor(c) => c.clone(),
        UiArg::Ident(s) => s.clone(),
        UiArg::NodeRef(id) => format!("{{{id}}}"),
        UiArg::ThemeToken(tok) => format!("theme.{tok}"),
        UiArg::Expr(e) => {
            if let Some(rendered) = format_expr_for_template(e) {
                rendered
            } else {
                diagnostics.push(
                    Diagnostic::error(
                        "E_UNSUPPORTED_CMP_TEMPLATE_EXPR",
                        Phase::Checker,
                        format!(
                            "component parameter `{param_name}` instantiated at `{inst_id}` cannot be interpolated into a text template because it uses an unsupported expression"
                        ),
                        inst_span,
                    )
                    .with_node_id(inst_id.as_str())
                    .with_expected("literal, #S/#C ref, member path (e.g. item.field), or simple std call")
                    .with_found("complex expression")
                    .with_fix_hint(
                        "Pass a literal, `#S_signal`, `item.field` member path, or precompute the value in a `#C_` computed signal before passing it into the component.",
                    ),
                );
                String::new()
            }
        }
        UiArg::Named { value, .. } => {
            ui_arg_to_template_replacement(param_name, value, inst_id, inst_span, diagnostics)
        }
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
        UiArg::ThemeToken(tok) => ExprKind::Member {
            object: Box::new(Expr {
                kind: ExprKind::Ident("theme".to_string()),
                span,
            }),
            field: tok.clone(),
        },
        UiArg::Expr(e) => return e.clone(),
        UiArg::Named { value, .. } => return ui_arg_to_expr(value, span),
    };
    Expr { kind, span }
}

fn subst_ui_arg(
    arg: &UiArg,
    params: &HashMap<String, UiArg>,
    id_remap: &HashMap<NodeId, NodeId>,
    inst_id: &NodeId,
    inst_span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> UiArg {
    match arg {
        UiArg::Named { key, value } => UiArg::Named {
            key: key.clone(),
            value: Box::new(subst_ui_arg(
                value,
                params,
                id_remap,
                inst_id,
                inst_span,
                diagnostics,
            )),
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
                    let repl =
                        ui_arg_to_template_replacement(k, v, inst_id, inst_span, diagnostics);
                    out = out.replace(&placeholder, &repl);
                }
            }
            UiArg::Str(out)
        }
        UiArg::NodeRef(id) => UiArg::NodeRef(id_remap.get(id).cloned().unwrap_or_else(|| id.clone())),
        UiArg::Expr(e) => {
            if let ExprKind::Ident(name) = &e.kind {
                if let Some(bound) = params.get(name) {
                    return bound.clone();
                }
            }
            UiArg::Expr(subst_expr(e, params, id_remap))
        }
        other => other.clone(),
    }
}

fn subst_ui_body(
    body: &UiBody,
    params: &HashMap<String, UiArg>,
    id_remap: &HashMap<NodeId, NodeId>,
    inst_body: &UiBody,
    inst_id: &NodeId,
    inst_span: Span,
    diagnostics: &mut Vec<Diagnostic>,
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
                } else if let Some(slot_name) = c.as_str().strip_prefix("#SLOT_") {
                    if let Some(UiArg::NodeRef(target)) = params.get(slot_name) {
                        expanded.push(target.clone());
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
                    let replacement =
                        ui_arg_to_template_replacement(k, v, inst_id, inst_span, diagnostics);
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
                            let repl = ui_arg_to_template_replacement(
                                k,
                                v,
                                inst_id,
                                inst_span,
                                diagnostics,
                            );
                            out = out.replace(&placeholder, &repl);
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
        EventAction::For {
            item,
            index,
            iter,
            actions,
        } => EventAction::For {
            item: item.clone(),
            index: index.clone(),
            iter: subst_expr(iter, params, id_remap),
            actions: actions
                .iter()
                .map(|a| subst_event_action(a, params, id_remap))
                .collect(),
        },
        EventAction::Let {
            name,
            mutable,
            value,
        } => EventAction::Let {
            name: name.clone(),
            mutable: *mutable,
            value: subst_expr(value, params, id_remap),
        },
        EventAction::AssignLocal { name, value } => EventAction::AssignLocal {
            name: name.clone(),
            value: subst_expr(value, params, id_remap),
        },
        EventAction::If {
            cond,
            then_actions,
            else_actions,
        } => EventAction::If {
            cond: subst_expr(cond, params, id_remap),
            then_actions: then_actions
                .iter()
                .map(|a| subst_event_action(a, params, id_remap))
                .collect(),
            else_actions: else_actions.as_ref().map(|ea| {
                ea.iter()
                    .map(|a| subst_event_action(a, params, id_remap))
                    .collect()
            }),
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

/// Inlines `RUN(#ACT_id, arg1, ...)` calls to parameterized `#ACT` actions into `EventAction::Block`
/// with parameters substituted by the caller's argument expressions. This guarantees identical
/// runtime behavior across Web, Android, iOS, Desktop, and Embedded targets.
pub fn expand_parameterized_actions(program: &Program) -> Program {
    let mut param_actions: HashMap<NodeId, &crate::ast::ActionNode> = HashMap::new();
    for node in &program.nodes {
        if let NodeKind::Action(act) = &node.kind {
            if !act.params.is_empty() {
                param_actions.insert(node.id.clone(), act);
            }
        }
    }
    if param_actions.is_empty() {
        return program.clone();
    }

    let mut out = program.clone();
    for node in &mut out.nodes {
        match &mut node.kind {
            NodeKind::Ui(ui) => {
                for ev in &mut ui.events {
                    ev.action = inline_param_action(&ev.action, &param_actions, 0);
                }
            }
            NodeKind::Action(act) => {
                act.actions = act
                    .actions
                    .iter()
                    .map(|a| inline_param_action(a, &param_actions, 0))
                    .collect();
            }
            _ => {}
        }
    }
    out
}

fn inline_param_action(
    action: &EventAction,
    param_actions: &HashMap<NodeId, &crate::ast::ActionNode>,
    depth: usize,
) -> EventAction {
    if depth > 16 {
        return action.clone();
    }
    match action {
        EventAction::Block { actions } => EventAction::Block {
            actions: actions
                .iter()
                .map(|a| inline_param_action(a, param_actions, depth + 1))
                .collect(),
        },
        EventAction::For {
            item,
            index,
            iter,
            actions,
        } => EventAction::For {
            item: item.clone(),
            index: index.clone(),
            iter: iter.clone(),
            actions: actions
                .iter()
                .map(|a| inline_param_action(a, param_actions, depth + 1))
                .collect(),
        },
        EventAction::If {
            cond,
            then_actions,
            else_actions,
        } => EventAction::If {
            cond: cond.clone(),
            then_actions: then_actions
                .iter()
                .map(|a| inline_param_action(a, param_actions, depth + 1))
                .collect(),
            else_actions: else_actions.as_ref().map(|ea| {
                ea.iter()
                    .map(|a| inline_param_action(a, param_actions, depth + 1))
                    .collect()
            }),
        },
        EventAction::Generic { name, args } if name == "RUN" && args.len() > 1 => {
            if let Some(Expr {
                kind: ExprKind::NodeRef(act_id),
                ..
            }) = args.first()
            {
                if let Some(act_def) = param_actions.get(act_id) {
                    let mut env: HashMap<String, Expr> = HashMap::new();
                    for (param, arg_expr) in act_def.params.iter().zip(args.iter().skip(1)) {
                        env.insert(param.name.clone(), arg_expr.clone());
                    }
                    let expanded: Vec<EventAction> = act_def
                        .actions
                        .iter()
                        .map(|inner| {
                            let subbed = subst_action_exprs(inner, &env);
                            inline_param_action(&subbed, param_actions, depth + 1)
                        })
                        .collect();
                    return EventAction::Block { actions: expanded };
                }
            }
            action.clone()
        }
        other => other.clone(),
    }
}

fn subst_action_exprs(action: &EventAction, env: &HashMap<String, Expr>) -> EventAction {
    match action {
        EventAction::Call { api, payload, bind } => EventAction::Call {
            api: api.clone(),
            payload: subst_expr_locals(payload, env),
            bind: bind.as_ref().map(|b| SignalAssign {
                signal: b.signal.clone(),
                value: subst_expr_locals(&b.value, env),
                span: b.span,
            }),
        },
        EventAction::Toast { message } => EventAction::Toast {
            message: subst_expr_locals(message, env),
        },
        EventAction::Set { signal, value } => EventAction::Set {
            signal: signal.clone(),
            value: subst_expr_locals(value, env),
        },
        EventAction::Generic { name, args } => EventAction::Generic {
            name: name.clone(),
            args: args.iter().map(|a| subst_expr_locals(a, env)).collect(),
        },
        EventAction::Block { actions } => EventAction::Block {
            actions: actions
                .iter()
                .map(|a| subst_action_exprs(a, env))
                .collect(),
        },
        EventAction::For {
            item,
            index,
            iter,
            actions,
        } => {
            let mut inner_env = env.clone();
            inner_env.remove(item);
            if let Some(idx) = index {
                inner_env.remove(idx);
            }
            EventAction::For {
                item: item.clone(),
                index: index.clone(),
                iter: subst_expr_locals(iter, env),
                actions: actions
                    .iter()
                    .map(|a| subst_action_exprs(a, &inner_env))
                    .collect(),
            }
        }
        EventAction::Let {
            name,
            mutable,
            value,
        } => EventAction::Let {
            name: name.clone(),
            mutable: *mutable,
            value: subst_expr_locals(value, env),
        },
        EventAction::AssignLocal { name, value } => EventAction::AssignLocal {
            name: name.clone(),
            value: subst_expr_locals(value, env),
        },
        EventAction::If {
            cond,
            then_actions,
            else_actions,
        } => EventAction::If {
            cond: subst_expr_locals(cond, env),
            then_actions: then_actions
                .iter()
                .map(|a| subst_action_exprs(a, env))
                .collect(),
            else_actions: else_actions.as_ref().map(|ea| {
                ea.iter()
                    .map(|a| subst_action_exprs(a, env))
                    .collect()
            }),
        },
    }
}

fn subst_expr_locals(expr: &Expr, env: &HashMap<String, Expr>) -> Expr {
    let kind = match &expr.kind {
        ExprKind::Ident(name) => {
            if let Some(replacement) = env.get(name) {
                return replacement.clone();
            }
            ExprKind::Ident(name.clone())
        }
        ExprKind::Member { object, field } => ExprKind::Member {
            object: Box::new(subst_expr_locals(object, env)),
            field: field.clone(),
        },
        ExprKind::Call { callee, args } => ExprKind::Call {
            callee: Box::new(subst_expr_locals(callee, env)),
            args: args.iter().map(|a| subst_expr_locals(a, env)).collect(),
        },
        ExprKind::Object(entries) => ExprKind::Object(
            entries
                .iter()
                .map(|(k, v)| (k.clone(), subst_expr_locals(v, env)))
                .collect(),
        ),
        ExprKind::List(items) => {
            ExprKind::List(items.iter().map(|i| subst_expr_locals(i, env)).collect())
        }
        ExprKind::Binary { op, left, right } => ExprKind::Binary {
            op: *op,
            left: Box::new(subst_expr_locals(left, env)),
            right: Box::new(subst_expr_locals(right, env)),
        },
        ExprKind::Not(inner) => ExprKind::Not(Box::new(subst_expr_locals(inner, env))),
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => ExprKind::Ternary {
            cond: Box::new(subst_expr_locals(cond, env)),
            then_expr: Box::new(subst_expr_locals(then_expr, env)),
            else_expr: Box::new(subst_expr_locals(else_expr, env)),
        },
        other => other.clone(),
    };
    Expr {
        kind,
        span: expr.span,
    }
}

/// Lowers `#THEME` design tokens (`theme.<token>`) across UI props and expressions.
/// - Tokens with a `dark` variant and a `mode:#S_bool` signal synthesize reactive computed signals
///   `#C___theme_<token>:str = #S_bool ? "<dark>" : "<light>"`, making live light/dark switching
///   work automatically across Web, Android, iOS, Desktop, Embedded, and `aion_sim`.
/// - Static tokens (no `dark` variant or no `mode` signal) lower directly to hex color literals.
pub fn expand_theme(program: &Program) -> Program {
    let mut static_tokens: HashMap<String, String> = HashMap::new();
    let mut dynamic_tokens: HashMap<String, NodeId> = HashMap::new();
    let mut synth_nodes: Vec<FlatNode> = Vec::new();

    for node in &program.nodes {
        if let NodeKind::Theme(theme) = &node.kind {
            for tok in &theme.tokens {
                if let (Some(mode_sig), Some(dark_val)) = (&theme.mode_signal, &tok.dark) {
                    let cid = NodeId::new(format!("#C___theme_{}", tok.name));
                    let expr = Expr {
                        kind: ExprKind::Ternary {
                            cond: Box::new(Expr {
                                kind: ExprKind::NodeRef(mode_sig.clone()),
                                span: tok.span,
                            }),
                            then_expr: Box::new(Expr {
                                kind: ExprKind::Str(dark_val.clone()),
                                span: tok.span,
                            }),
                            else_expr: Box::new(Expr {
                                kind: ExprKind::Str(tok.light.clone()),
                                span: tok.span,
                            }),
                        },
                        span: tok.span,
                    };
                    synth_nodes.push(FlatNode::new(
                        cid.clone(),
                        tok.span,
                        NodeKind::Computed(crate::ast::ComputedNode {
                            ty: crate::types::AionType::Str,
                            expr,
                        }),
                    ));
                    dynamic_tokens.insert(tok.name.clone(), cid);
                } else {
                    static_tokens.insert(tok.name.clone(), tok.light.clone());
                }
            }
        }
    }

    if static_tokens.is_empty() && dynamic_tokens.is_empty() {
        return program.clone();
    }

    let mut out = program.clone();
    out.nodes.extend(synth_nodes);
    for node in &mut out.nodes {
        match &mut node.kind {
            NodeKind::Ui(ui) => {
                for arg in &mut ui.args {
                    rewrite_ui_arg_theme(arg, &static_tokens, &dynamic_tokens);
                }
                for ev in &mut ui.events {
                    if let Some(g) = &mut ev.guard {
                        *g = rewrite_expr_theme(g, &static_tokens, &dynamic_tokens);
                    }
                    ev.action = rewrite_action_theme(&ev.action, &static_tokens, &dynamic_tokens);
                }
            }
            NodeKind::Signal(sig) => {
                sig.init = rewrite_expr_theme(&sig.init, &static_tokens, &dynamic_tokens);
            }
            NodeKind::Computed(comp) => {
                comp.expr = rewrite_expr_theme(&comp.expr, &static_tokens, &dynamic_tokens);
            }
            NodeKind::Action(act) => {
                act.actions = act
                    .actions
                    .iter()
                    .map(|a| rewrite_action_theme(a, &static_tokens, &dynamic_tokens))
                    .collect();
            }
            _ => {}
        }
    }
    out
}

fn rewrite_ui_arg_theme(
    arg: &mut UiArg,
    static_tokens: &HashMap<String, String>,
    dynamic_tokens: &HashMap<String, NodeId>,
) {
    match arg {
        UiArg::ThemeToken(tok) => {
            if let Some(cid) = dynamic_tokens.get(tok) {
                *arg = UiArg::NodeRef(cid.clone());
            } else if let Some(hex) = static_tokens.get(tok) {
                *arg = UiArg::HexColor(hex.clone());
            }
        }
        UiArg::Named { value, .. } => {
            rewrite_ui_arg_theme(value, static_tokens, dynamic_tokens);
        }
        UiArg::Expr(e) => {
            *e = rewrite_expr_theme(e, static_tokens, dynamic_tokens);
        }
        _ => {}
    }
}

fn rewrite_action_theme(
    action: &EventAction,
    static_tokens: &HashMap<String, String>,
    dynamic_tokens: &HashMap<String, NodeId>,
) -> EventAction {
    match action {
        EventAction::Call { api, payload, bind } => EventAction::Call {
            api: api.clone(),
            payload: rewrite_expr_theme(payload, static_tokens, dynamic_tokens),
            bind: bind.as_ref().map(|b| SignalAssign {
                signal: b.signal.clone(),
                value: rewrite_expr_theme(&b.value, static_tokens, dynamic_tokens),
                span: b.span,
            }),
        },
        EventAction::Toast { message } => EventAction::Toast {
            message: rewrite_expr_theme(message, static_tokens, dynamic_tokens),
        },
        EventAction::Set { signal, value } => EventAction::Set {
            signal: signal.clone(),
            value: rewrite_expr_theme(value, static_tokens, dynamic_tokens),
        },
        EventAction::Generic { name, args } => EventAction::Generic {
            name: name.clone(),
            args: args
                .iter()
                .map(|a| rewrite_expr_theme(a, static_tokens, dynamic_tokens))
                .collect(),
        },
        EventAction::Block { actions } => EventAction::Block {
            actions: actions
                .iter()
                .map(|a| rewrite_action_theme(a, static_tokens, dynamic_tokens))
                .collect(),
        },
        EventAction::For {
            item,
            index,
            iter,
            actions,
        } => EventAction::For {
            item: item.clone(),
            index: index.clone(),
            iter: rewrite_expr_theme(iter, static_tokens, dynamic_tokens),
            actions: actions
                .iter()
                .map(|a| rewrite_action_theme(a, static_tokens, dynamic_tokens))
                .collect(),
        },
        EventAction::Let {
            name,
            mutable,
            value,
        } => EventAction::Let {
            name: name.clone(),
            mutable: *mutable,
            value: rewrite_expr_theme(value, static_tokens, dynamic_tokens),
        },
        EventAction::AssignLocal { name, value } => EventAction::AssignLocal {
            name: name.clone(),
            value: rewrite_expr_theme(value, static_tokens, dynamic_tokens),
        },
        EventAction::If {
            cond,
            then_actions,
            else_actions,
        } => EventAction::If {
            cond: rewrite_expr_theme(cond, static_tokens, dynamic_tokens),
            then_actions: then_actions
                .iter()
                .map(|a| rewrite_action_theme(a, static_tokens, dynamic_tokens))
                .collect(),
            else_actions: else_actions.as_ref().map(|ea| {
                ea.iter()
                    .map(|a| rewrite_action_theme(a, static_tokens, dynamic_tokens))
                    .collect()
            }),
        },
    }
}

fn rewrite_expr_theme(
    expr: &Expr,
    static_tokens: &HashMap<String, String>,
    dynamic_tokens: &HashMap<String, NodeId>,
) -> Expr {
    if let ExprKind::Member { object, field } = &expr.kind {
        if let ExprKind::Ident(ns) = &object.kind {
            if ns == "theme" {
                if let Some(cid) = dynamic_tokens.get(field) {
                    return Expr {
                        kind: ExprKind::NodeRef(cid.clone()),
                        span: expr.span,
                    };
                } else if let Some(hex) = static_tokens.get(field) {
                    return Expr {
                        kind: ExprKind::Str(hex.clone()),
                        span: expr.span,
                    };
                }
            }
        }
    }
    let kind = match &expr.kind {
        ExprKind::Member { object, field } => ExprKind::Member {
            object: Box::new(rewrite_expr_theme(object, static_tokens, dynamic_tokens)),
            field: field.clone(),
        },
        ExprKind::Call { callee, args } => ExprKind::Call {
            callee: Box::new(rewrite_expr_theme(callee, static_tokens, dynamic_tokens)),
            args: args
                .iter()
                .map(|a| rewrite_expr_theme(a, static_tokens, dynamic_tokens))
                .collect(),
        },
        ExprKind::Object(entries) => ExprKind::Object(
            entries
                .iter()
                .map(|(k, v)| (k.clone(), rewrite_expr_theme(v, static_tokens, dynamic_tokens)))
                .collect(),
        ),
        ExprKind::List(items) => ExprKind::List(
            items
                .iter()
                .map(|i| rewrite_expr_theme(i, static_tokens, dynamic_tokens))
                .collect(),
        ),
        ExprKind::Binary { op, left, right } => ExprKind::Binary {
            op: *op,
            left: Box::new(rewrite_expr_theme(left, static_tokens, dynamic_tokens)),
            right: Box::new(rewrite_expr_theme(right, static_tokens, dynamic_tokens)),
        },
        ExprKind::Not(inner) => ExprKind::Not(Box::new(rewrite_expr_theme(
            inner,
            static_tokens,
            dynamic_tokens,
        ))),
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => ExprKind::Ternary {
            cond: Box::new(rewrite_expr_theme(cond, static_tokens, dynamic_tokens)),
            then_expr: Box::new(rewrite_expr_theme(then_expr, static_tokens, dynamic_tokens)),
            else_expr: Box::new(rewrite_expr_theme(else_expr, static_tokens, dynamic_tokens)),
        },
        other => other.clone(),
    };
    Expr {
        kind,
        span: expr.span,
    }
}

#[cfg(test)]
mod cmp_template_tests {
    use super::*;
    use crate::ast::{ComponentParam, UiNode};

    fn sp() -> Span {
        Span::new(0, 0, 1, 1)
    }

    fn flat_ui(id: &str, ui: UiNode) -> FlatNode {
        FlatNode {
            id: NodeId::new(id),
            span: sp(),
            source_file: None,
            module_id: None,
            kind: NodeKind::Ui(ui),
        }
    }

    fn make_member(obj: Expr, field: &str) -> Expr {
        Expr {
            kind: ExprKind::Member {
                object: Box::new(obj),
                field: field.to_string(),
            },
            span: sp(),
        }
    }

    fn make_ident(name: &str) -> Expr {
        Expr {
            kind: ExprKind::Ident(name.to_string()),
            span: sp(),
        }
    }

    #[test]
    fn cmp_interpolates_member_and_nested_member_in_text_and_str_args() {
        let cmp_node = FlatNode {
            id: NodeId::new("#CMP_Row"),
            span: sp(),
            source_file: None,
            module_id: None,
            kind: NodeKind::Component(ComponentNode {
                name: "Row".to_string(),
                params: vec![
                    ComponentParam {
                        name: "name".to_string(),
                        ty: crate::AionType::Str,
                        default: None,
                        span: sp(),
                    },
                    ComponentParam {
                        name: "photo".to_string(),
                        ty: crate::AionType::Str,
                        default: None,
                        span: sp(),
                    },
                    ComponentParam {
                        name: "sig_name".to_string(),
                        ty: crate::AionType::Str,
                        default: None,
                        span: sp(),
                    },
                ],
                nodes: vec![
                    flat_ui(
                        "#N_wrap",
                        UiNode {
                            widget: "FLEX".to_string(),
                            args: vec![UiArg::Named {
                                key: "tooltip".to_string(),
                                value: Box::new(UiArg::Str("User: {name}".to_string())),
                            }],
                            body: UiBody::Children(vec![
                                NodeId::new("#N_txt"),
                                NodeId::new("#N_img"),
                                NodeId::new("#N_sig"),
                            ]),
                            events: vec![],
                        },
                    ),
                    flat_ui(
                        "#N_txt",
                        UiNode {
                            widget: "TXT".to_string(),
                            args: vec![],
                            body: UiBody::Text {
                                template: "{name}".to_string(),
                                interpolations: vec![],
                            },
                            events: vec![],
                        },
                    ),
                    flat_ui(
                        "#N_img",
                        UiNode {
                            widget: "IMG".to_string(),
                            args: vec![],
                            body: UiBody::Text {
                                template: "{photo}".to_string(),
                                interpolations: vec![],
                            },
                            events: vec![],
                        },
                    ),
                    flat_ui(
                        "#N_sig",
                        UiNode {
                            widget: "TXT".to_string(),
                            args: vec![],
                            body: UiBody::Text {
                                template: "{sig_name}".to_string(),
                                interpolations: vec![],
                            },
                            events: vec![],
                        },
                    ),
                ],
            }),
        };

        let inst_node = flat_ui(
            "#N_row_inst",
            UiNode {
                widget: "Row".to_string(),
                args: vec![
                    UiArg::Named {
                        key: "name".to_string(),
                        value: Box::new(UiArg::Expr(make_member(make_ident("item"), "full_name"))),
                    },
                    UiArg::Named {
                        key: "photo".to_string(),
                        value: Box::new(UiArg::Expr(make_member(
                            make_member(make_ident("item"), "profile"),
                            "avatar_url",
                        ))),
                    },
                    UiArg::Named {
                        key: "sig_name".to_string(),
                        value: Box::new(UiArg::Expr(make_member(
                            Expr {
                                kind: ExprKind::NodeRef(NodeId::new("#S_user")),
                                span: sp(),
                            },
                            "name",
                        ))),
                    },
                ],
                body: UiBody::Empty,
                events: vec![],
            },
        );

        let expanded = expand_components(&Program::new(vec![cmp_node, inst_node]))
            .expect("component expansion should succeed");
        let json = serde_json::to_string(&expanded).unwrap();
        assert!(!json.contains("Expr { kind:"), "debug Expr leaked into JSON: {json}");
        assert!(json.contains("\"{item.full_name}\""), "missing {{item.full_name}} in {json}");
        assert!(
            json.contains("\"{item.profile.avatar_url}\""),
            "missing {{item.profile.avatar_url}} in {json}"
        );
        assert!(json.contains("\"{#S_user.name}\""), "missing {{#S_user.name}} in {json}");
        assert!(json.contains("User: {item.full_name}"), "missing tooltip interp in {json}");
    }

    #[test]
    fn cmp_rejects_unsupported_complex_expr_in_template() {
        let cmp_node = FlatNode {
            id: NodeId::new("#CMP_Bad"),
            span: sp(),
            source_file: None,
            module_id: None,
            kind: NodeKind::Component(ComponentNode {
                name: "Bad".to_string(),
                params: vec![ComponentParam {
                    name: "label".to_string(),
                    ty: crate::AionType::Str,
                    default: None,
                    span: sp(),
                }],
                nodes: vec![flat_ui(
                    "#N_t",
                    UiNode {
                        widget: "TXT".to_string(),
                        args: vec![],
                        body: UiBody::Text {
                            template: "{label}".to_string(),
                            interpolations: vec![],
                        },
                        events: vec![],
                    },
                )],
            }),
        };

        let inst_node = flat_ui(
            "#N_bad",
            UiNode {
                widget: "Bad".to_string(),
                args: vec![UiArg::Named {
                    key: "label".to_string(),
                    value: Box::new(UiArg::Expr(Expr {
                        kind: ExprKind::Binary {
                            op: crate::ast::BinaryOp::Add,
                            left: Box::new(make_ident("a")),
                            right: Box::new(make_ident("b")),
                        },
                        span: sp(),
                    })),
                }],
                body: UiBody::Empty,
                events: vec![],
            },
        );

        let diags = expand_components(&Program::new(vec![cmp_node, inst_node]))
            .expect_err("complex binary expr in text template must error");
        assert!(
            diags.iter().any(|d| d.code == "E_UNSUPPORTED_CMP_TEMPLATE_EXPR"),
            "expected E_UNSUPPORTED_CMP_TEMPLATE_EXPR, got {diags:?}"
        );
    }
}
