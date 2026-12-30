use std::collections::{HashMap, HashSet};

use aion_ast::{
    ApiOutput, Diagnostic, EventAction, Expr, ExprKind, NodeId, NodeKind, Phase, Span, Stmt, UiArg,
    UiBody,
};

use super::Checker;

impl<'a> Checker<'a> {
    pub(super) fn check_deferred_modules(&mut self) {
        if self.deferred_modules.is_empty() {
            return;
        }

        // 1. Validate each deferred module's `entry` and `depends`.
        let declared: Vec<(String, Option<NodeId>, Vec<String>, Span)> = self
            .deferred_modules
            .iter()
            .map(|(name, (u, sp))| (name.clone(), u.entry.clone(), u.depends.clone(), *sp))
            .collect();

        for (mod_name, entry_opt, deps, span) in &declared {
            if let Some(entry_id) = entry_opt {
                if !self.uis.contains_key(entry_id) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_NODE",
                            Phase::Checker,
                            format!(
                                "deferred module `{mod_name}` declares entry screen `{entry_id}`, which is not defined as a `#N` UI node"
                            ),
                            *span,
                        )
                        .with_node_id(format!("#USE_DEFERRED:{mod_name}"))
                        .with_expected("existing #N_* UI screen node inside the deferred module")
                        .with_found(entry_id.as_str().to_string())
                        .with_fix_hint(format!(
                            "Define `{entry_id}` inside the deferred module file for `{mod_name}`."
                        )),
                    );
                } else if self.node_modules.get(entry_id).map(String::as_str) != Some(mod_name.as_str()) {
                    let actual = self
                        .node_modules
                        .get(entry_id)
                        .map(|s| format!("module `{s}`"))
                        .unwrap_or_else(|| "core".to_string());
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_DEFERRED_BOUNDARY_VIOLATION",
                            Phase::Checker,
                            format!(
                                "deferred module `{mod_name}` declares entry `{entry_id}`, but `{entry_id}` belongs to {actual}"
                            ),
                            *span,
                        )
                        .with_node_id(format!("#USE_DEFERRED:{mod_name}"))
                        .with_expected(format!("UI node defined inside deferred module `{mod_name}`"))
                        .with_found(actual)
                        .with_fix_hint(format!(
                            "Move `{entry_id}` into the `.aion` file of `{mod_name}` or update `entry:` on `#USE_DEFERRED:{mod_name}`."
                        )),
                    );
                }
            }

            for dep in deps {
                if dep == mod_name {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_MODULE_CYCLE",
                            Phase::Checker,
                            format!("deferred module `{mod_name}` cannot depend on itself"),
                            *span,
                        )
                        .with_node_id(format!("#USE_DEFERRED:{mod_name}"))
                        .with_found(dep.clone())
                        .with_fix_hint(format!("Remove `{mod_name}` from `depends:[...]` on `#USE_DEFERRED:{mod_name}`.")),
                    );
                } else if !self.deferred_modules.contains_key(dep) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_MODULE",
                            Phase::Checker,
                            format!(
                                "deferred module `{mod_name}` depends on undeclared deferred module `{dep}`"
                            ),
                            *span,
                        )
                        .with_node_id(format!("#USE_DEFERRED:{mod_name}"))
                        .with_expected("declared #USE_DEFERRED module alias")
                        .with_found(dep.clone())
                        .with_fix_hint(format!(
                            "Declare `#USE_DEFERRED:{dep} \"libs/{dep}.aion\" entry:#N_scr_{dep}` before referencing it in `depends:[...]`."
                        )),
                    );
                }
            }
        }

        // 2. Detect cycles in the deferred module dependency graph.
        let mut color: HashMap<String, u8> = HashMap::new(); // 0=unvisited, 1=visiting, 2=done
        let mut path: Vec<String> = Vec::new();
        let mut mod_names: Vec<String> = self.deferred_modules.keys().cloned().collect();
        mod_names.sort_unstable();

        for start in &mod_names {
            if color.get(start).copied().unwrap_or(0) != 0 {
                continue;
            }
            self.dfs_module_cycle(start, &mut color, &mut path);
        }

        // 3. Enforce strict visibility boundaries across all nodes.
        self.check_module_boundaries();
    }

    fn dfs_module_cycle(
        &mut self,
        cur: &str,
        color: &mut HashMap<String, u8>,
        path: &mut Vec<String>,
    ) {
        color.insert(cur.to_string(), 1);
        path.push(cur.to_string());

        let (deps, span) = match self.deferred_modules.get(cur) {
            Some((u, sp)) => (u.depends.clone(), *sp),
            None => {
                path.pop();
                color.insert(cur.to_string(), 2);
                return;
            }
        };

        for dep in deps {
            if !self.deferred_modules.contains_key(dep.as_str()) {
                continue;
            }
            match color.get(dep.as_str()).copied().unwrap_or(0) {
                1 => {
                    let cycle_start = path.iter().position(|p| p == &dep).unwrap_or(0);
                    let mut cycle: Vec<String> = path[cycle_start..].to_vec();
                    cycle.push(dep.clone());
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_MODULE_CYCLE",
                            Phase::Checker,
                            format!(
                                "circular dependency between deferred modules: {}",
                                cycle.join(" -> ")
                            ),
                            span,
                        )
                        .with_node_id(format!("#USE_DEFERRED:{cur}"))
                        .with_expected("acyclic deferred module dependency graph")
                        .with_found(cycle.join(" -> "))
                        .with_fix_hint(
                            "Extract shared models/signals into the `core` or a shared base deferred module to break the cycle.",
                        ),
                    );
                }
                0 => self.dfs_module_cycle(&dep, color, path),
                _ => {}
            }
        }

        path.pop();
        color.insert(cur.to_string(), 2);
    }

    fn check_module_boundaries(&mut self) {
        let mut violations: Vec<Diagnostic> = Vec::new();

        for node in &self.program.nodes {
            if matches!(node.kind, NodeKind::Use(_)) {
                continue;
            }
            let src_mod = node.module_id.as_deref();
            let mut refs: Vec<(NodeId, bool, Span)> = Vec::new(); // (target_id, is_nav_target, span)
            collect_node_refs(node, &mut refs);

            for (target, is_nav_target, span) in refs {
                let Some(dst_mod) = self.node_modules.get(&target).map(String::as_str) else {
                    // Target is in `core` (or external/builtin): always allowed!
                    continue;
                };
                if src_mod == Some(dst_mod) {
                    // Same module: allowed.
                    continue;
                }

                match src_mod {
                    None => {
                        // `core` -> deferred module: ONLY allowed via `NAV(#N_entry)` targeting the module's declared entry!
                        let is_valid_deferred_entry = is_nav_target
                            && self.deferred_entries.get(&target).map(String::as_str) == Some(dst_mod);
                        if !is_valid_deferred_entry {
                            violations.push(
                                Diagnostic::error(
                                    "E_DEFERRED_BOUNDARY_VIOLATION",
                                    Phase::Checker,
                                    format!(
                                        "core node `{}` cannot directly reference `{target}` belonging to deferred module `{dst_mod}`",
                                        node.id
                                    ),
                                    span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected(format!(
                                    "core symbol or `NAV(<entry>)` targeting the public entry of `{dst_mod}`"
                                ))
                                .with_found(format!("{target} (internal to deferred module `{dst_mod}`)"))
                                .with_fix_hint(format!(
                                    "Move shared state/models to `core`, keep module modals top-level inside `{dst_mod}`, or use `LOAD_MODULE(\"{dst_mod}\")` + `UNLOAD_MODULES()` instead of referencing `{target}` from core."
                                )),
                            );
                        }
                    }
                    Some(from_mod) => {
                        // deferred `from_mod` -> deferred `dst_mod`: allowed only if `dst_mod` is declared in `from_mod.depends`.
                        let declared_dep = self
                            .deferred_modules
                            .get(from_mod)
                            .map(|(u, _)| u.depends.iter().any(|d| d == dst_mod))
                            .unwrap_or(false);
                        if !declared_dep {
                            violations.push(
                                Diagnostic::error(
                                    "E_UNDECLARED_MODULE_DEP",
                                    Phase::Checker,
                                    format!(
                                        "deferred module `{from_mod}` (node `{}`) references `{target}` from deferred module `{dst_mod}` without declaring it in `depends`",
                                        node.id
                                    ),
                                    span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected(format!("depends:[{dst_mod}] on #USE_DEFERRED:{from_mod}"))
                                .with_found(format!("{target} (module `{dst_mod}`)"))
                                .with_fix_hint(format!(
                                    "Add `{dst_mod}` to `depends:[{dst_mod}]` in `#USE_DEFERRED:{from_mod}` (and `aion.toml`), or move `{target}` to `core`."
                                )),
                            );
                        }
                    }
                }
            }
        }

        // Deduplicate identical (node_id, code, message) diagnostics
        let mut seen: HashSet<(Option<String>, String, String)> = HashSet::new();
        for d in violations {
            if seen.insert((d.node_id.clone(), d.code.clone(), d.message.clone())) {
                self.diagnostics.push(d);
            }
        }
    }
}

fn collect_node_refs(node: &aion_ast::FlatNode, out: &mut Vec<(NodeId, bool, Span)>) {
    match &node.kind {
        NodeKind::Ui(ui) => {
            for arg in &ui.args {
                collect_ui_arg_refs(arg, node.span, out);
            }
            match &ui.body {
                UiBody::Children(ch) => {
                    for c in ch {
                        out.push((c.clone(), false, node.span));
                    }
                }
                UiBody::Text { interpolations, .. } => {
                    for id in interpolations {
                        out.push((id.clone(), false, node.span));
                    }
                }
                _ => {}
            }
            for ev in &ui.events {
                if let Some(g) = &ev.guard {
                    collect_expr_refs(g, out);
                }
                collect_action_refs(&ev.action, ev.span, out);
            }
        }
        NodeKind::Signal(s) => collect_expr_refs(&s.init, out),
        NodeKind::Computed(c) => collect_expr_refs(&c.expr, out),
        NodeKind::Action(a) => {
            for act in &a.actions {
                collect_action_refs(act, node.span, out);
            }
        }
        NodeKind::Api(api) => {
            out.push((api.srv_ref.clone(), false, node.span));
            for mw in &api.middlewares {
                out.push((mw.clone(), false, node.span));
            }
            if let Some(ApiOutput::ModelRef(m)) = &api.output {
                out.push((m.clone(), false, node.span));
            }
            for stmt in &api.body {
                collect_stmt_refs(stmt, out);
            }
        }
        NodeKind::Fn(f) => {
            for stmt in &f.body {
                collect_stmt_refs(stmt, out);
            }
        }
        NodeKind::Job(j) => {
            for stmt in &j.body {
                collect_stmt_refs(stmt, out);
            }
        }
        NodeKind::Task(t) => {
            for stmt in &t.body {
                collect_stmt_refs(stmt, out);
            }
        }
        NodeKind::Mw(mw) => {
            for stmt in &mw.body {
                collect_stmt_refs(stmt, out);
            }
        }
        _ => {}
    }
}

fn collect_ui_arg_refs(arg: &UiArg, span: Span, out: &mut Vec<(NodeId, bool, Span)>) {
    match arg {
        UiArg::NodeRef(id) => out.push((id.clone(), false, span)),
        UiArg::Expr(e) => collect_expr_refs(e, out),
        UiArg::Named { value, .. } => collect_ui_arg_refs(value, span, out),
        _ => {}
    }
}

fn collect_action_refs(action: &EventAction, span: Span, out: &mut Vec<(NodeId, bool, Span)>) {
    match action {
        EventAction::Call { api, payload, bind } => {
            out.push((api.clone(), false, span));
            collect_expr_refs(payload, out);
            if let Some(b) = bind {
                out.push((b.signal.clone(), false, b.span));
                collect_expr_refs(&b.value, out);
            }
        }
        EventAction::Toast { message } => collect_expr_refs(message, out),
        EventAction::Set { signal, value } => {
            out.push((signal.clone(), false, span));
            collect_expr_refs(value, out);
        }
        EventAction::Generic { name, args } if name == "NAV" => {
            if let Some(first) = args.first() {
                if let ExprKind::NodeRef(target) = &first.kind {
                    out.push((target.clone(), true, first.span));
                } else {
                    collect_expr_refs(first, out);
                }
            }
            for a in args.iter().skip(1) {
                collect_expr_refs(a, out);
            }
        }
        EventAction::Generic { args, .. } => {
            for a in args {
                collect_expr_refs(a, out);
            }
        }
        EventAction::Block { actions } => {
            for a in actions {
                collect_action_refs(a, span, out);
            }
        }
        EventAction::For { iter, actions, .. } => {
            collect_expr_refs(iter, out);
            for a in actions {
                collect_action_refs(a, span, out);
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
                collect_action_refs(a, span, out);
            }
            if let Some(ea) = else_actions {
                for a in ea {
                    collect_action_refs(a, span, out);
                }
            }
        }
    }
}

fn collect_stmt_refs(stmt: &Stmt, out: &mut Vec<(NodeId, bool, Span)>) {
    match stmt {
        Stmt::Let { value, .. } | Stmt::Assign { value, .. } => collect_expr_refs(value, out),
        Stmt::If {
            cond,
            then_body,
            else_body,
            ..
        } => {
            collect_expr_refs(cond, out);
            for s in then_body {
                collect_stmt_refs(s, out);
            }
            if let Some(eb) = else_body {
                for s in eb {
                    collect_stmt_refs(s, out);
                }
            }
        }
        Stmt::For { iter, body, .. } => {
            collect_expr_refs(iter, out);
            for s in body {
                collect_stmt_refs(s, out);
            }
        }
        Stmt::Expr { expr, .. } => collect_expr_refs(expr, out),
        Stmt::Break { .. } | Stmt::Continue { .. } => {}
    }
}

fn collect_expr_refs(expr: &Expr, out: &mut Vec<(NodeId, bool, Span)>) {
    match &expr.kind {
        ExprKind::NodeRef(id) => out.push((id.clone(), false, expr.span)),
        ExprKind::Member { object, .. } => collect_expr_refs(object, out),
        ExprKind::Call { callee, args } => {
            collect_expr_refs(callee, out);
            for a in args {
                collect_expr_refs(a, out);
            }
        }
        ExprKind::Object(pairs) => {
            for (_, v) in pairs {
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
