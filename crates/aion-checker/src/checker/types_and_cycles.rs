#![allow(unused_imports)]
use std::collections::{BTreeMap, HashMap, HashSet};

use aion_ast::{
    ActionNode, AionType, ApiNode, ApiOutput, BinaryOp, CfgVar, ComputedNode, Diagnostic,
    DiagnosticReport, EnumNode, EventAction, Expr, ExprKind, ExtNode, FieldDef, FlowControl,
    FnNode, JobNode, ModelNode, MwNode, NodeId, NodeKind, NodePrefix, Phase, Program, PropValue,
    SignalNode, Span, SrvNode, Stmt, TaskNode, TestNode, TestStmt, ThemeNode, ThemeToken, UiArg,
    UiBody, UiNode,
};
use aion_ext::{ExtManifest, ExtRegistry};

use super::Checker;
use super::layout_and_security::*;

impl<'a> Checker<'a> {
    pub(super) fn check_circular_ui_refs(&mut self) {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Color {
            Visiting,
            Visited,
        }

        let mut colors: HashMap<NodeId, Color> = HashMap::new();
        let mut stack: Vec<NodeId> = Vec::new();
        let ui_ids: Vec<NodeId> = self.uis.keys().cloned().collect();

        fn dfs(
            id: &NodeId,
            uis: &HashMap<NodeId, (&UiNode, Span)>,
            colors: &mut HashMap<NodeId, Color>,
            stack: &mut Vec<NodeId>,
            diagnostics: &mut Vec<Diagnostic>,
        ) {
            if matches!(colors.get(id), Some(Color::Visited)) {
                return;
            }
            colors.insert(id.clone(), Color::Visiting);
            stack.push(id.clone());

            if let Some((ui, span)) = uis.get(id) {
                if let UiBody::Children(children) = &ui.body {
                    for child in children {
                        if matches!(colors.get(child), Some(Color::Visiting)) {
                            let start_idx =
                                stack.iter().position(|x| x == child).unwrap_or(0);
                            let mut cycle: Vec<String> = stack[start_idx..]
                                .iter()
                                .map(|n| n.as_str().to_string())
                                .collect();
                            cycle.push(child.as_str().to_string());
                            diagnostics.push(
                                Diagnostic::error(
                                    "E_CIRCULAR_REF",
                                    Phase::Checker,
                                    format!(
                                        "circular UI reference detected: {}",
                                        cycle.join(" -> ")
                                    ),
                                    *span,
                                )
                                .with_node_id(id.as_str())
                                .with_fix_hint(format!(
                                    "Remove `{child}` from `{id}` children to break the cycle."
                                )),
                            );
                        } else if !colors.contains_key(child) && uis.contains_key(child) {
                            dfs(child, uis, colors, stack, diagnostics);
                        }
                    }
                }
            }

            stack.pop();
            colors.insert(id.clone(), Color::Visited);
        }

        for id in ui_ids {
            if !colors.contains_key(&id) {
                dfs(&id, &self.uis, &mut colors, &mut stack, &mut self.diagnostics);
            }
        }
    }

    pub(super) fn check_circular_model_refs(&mut self) {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Color {
            Visiting,
            Visited,
        }

        fn collect_model_refs(ty: &AionType, out: &mut Vec<NodeId>) {
            match ty {
                AionType::ModelRef(id) => out.push(id.clone()),
                AionType::List(inner) => collect_model_refs(inner, out),
                AionType::Map(k, v) => {
                    collect_model_refs(k, out);
                    collect_model_refs(v, out);
                }
                _ => {}
            }
        }

        let mut colors: HashMap<NodeId, Color> = HashMap::new();
        let mut stack: Vec<NodeId> = Vec::new();
        let model_ids: Vec<NodeId> = self.models.keys().cloned().collect();

        fn dfs(
            id: &NodeId,
            models: &HashMap<NodeId, (&ModelNode, Span)>,
            colors: &mut HashMap<NodeId, Color>,
            stack: &mut Vec<NodeId>,
            diagnostics: &mut Vec<Diagnostic>,
        ) {
            if matches!(colors.get(id), Some(Color::Visited)) {
                return;
            }
            colors.insert(id.clone(), Color::Visiting);
            stack.push(id.clone());

            if let Some((model, span)) = models.get(id) {
                for field in &model.fields {
                    let mut refs = Vec::new();
                    collect_model_refs(&field.ty, &mut refs);
                    for dep in refs {
                        if matches!(colors.get(&dep), Some(Color::Visiting)) {
                            let start_idx =
                                stack.iter().position(|x| x == &dep).unwrap_or(0);
                            let mut cycle: Vec<String> = stack[start_idx..]
                                .iter()
                                .map(|n| n.as_str().to_string())
                                .collect();
                            cycle.push(dep.as_str().to_string());
                            diagnostics.push(
                                Diagnostic::error(
                                    "E_CIRCULAR_REF",
                                    Phase::Checker,
                                    format!(
                                        "circular model reference detected: {}",
                                        cycle.join(" -> ")
                                    ),
                                    field.span,
                                )
                                .with_node_id(id.as_str())
                                .with_fix_hint(format!(
                                    "Break the cyclic reference from `{id}.{}` to `{dep}`.",
                                    field.name
                                )),
                            );
                        } else if !colors.contains_key(&dep) {
                            if models.contains_key(&dep) {
                                dfs(&dep, models, colors, stack, diagnostics);
                            } else {
                                diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNKNOWN_NODE",
                                        Phase::Checker,
                                        format!("model `{id}` field `{}` references unknown model `{dep}`", field.name),
                                        *span,
                                    )
                                    .with_node_id(id.as_str())
                                    .with_fix_hint(format!("Declare model `{dep}` or update field `{}` type.", field.name)),
                                );
                            }
                        }
                    }
                }
            }

            stack.pop();
            colors.insert(id.clone(), Color::Visited);
        }

        for id in model_ids {
            if !colors.contains_key(&id) {
                dfs(&id, &self.models, &mut colors, &mut stack, &mut self.diagnostics);
            }
        }
    }

    pub(super) fn check_signals(&mut self) {
        // Collect signals used in sensitive contexts (password inputs or #SRV:REMOTE auth).
        let mut password_bound: HashSet<String> = HashSet::new();
        let mut auth_bound: HashSet<String> = HashSet::new();
        for node in &self.program.nodes {
            match &node.kind {
                NodeKind::Ui(ui) if ui.widget == "INP" => {
                    let is_pw = matches!(
                        ui.get_named("type"),
                        Some(UiArg::Str(s)) if s.eq_ignore_ascii_case("password")
                    );
                    if is_pw {
                        if let Some(UiArg::NodeRef(sig_id)) = ui.get_arg("bind", 4) {
                            password_bound.insert(sig_id.as_str().to_string());
                        }
                    }
                }
                NodeKind::Srv(srv) if srv.protocol.eq_ignore_ascii_case("REMOTE") => {
                    for p in &srv.props {
                        if p.key == "auth" {
                            match &p.value {
                                PropValue::Str(s) | PropValue::Ident(s) if s.starts_with("#S") => {
                                    auth_bound.insert(s.clone());
                                }
                                _ => {}
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        for node in &self.program.nodes {
            if let NodeKind::Signal(sig) = &node.kind {
                let locals = HashMap::new();
                if !self.check_expr_compatible(node.id.as_str(), &sig.init, &sig.ty, &locals) {
                    let init_ty = self.eval_expr(node.id.as_str(), &sig.init, &locals, None);
                    if init_ty != AionType::Unknown && !init_ty.is_assignable_to(&sig.ty) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_TYPE_MISMATCH",
                                Phase::Checker,
                                format!(
                                    "signal `{}` expects initializer of type `{}`, found `{}`",
                                    node.id, sig.ty, init_ty
                                ),
                                sig.init.span,
                            )
                            .with_node_id(node.id.as_str())
                            .with_expected(sig.ty.to_string())
                            .with_found(init_ty.to_string())
                            .with_fix_hint(format!(
                                "Change `{}` initializer to match `{}` or update the signal type.",
                                node.id, sig.ty
                            )),
                        );
                    }
                }

                let id_str = node.id.as_str();
                let inferred_reason = if password_bound.contains(id_str) {
                    Some("bound to `INP[type:\"password\"]`")
                } else if auth_bound.contains(id_str) {
                    Some("used as `#SRV:REMOTE[auth:...]` credential")
                } else if is_sensitive_signal_name(id_str) {
                    Some("has a sensitive credential/secret name")
                } else {
                    None
                };

                if sig.persist && (sig.sensitive || inferred_reason.is_some()) {
                    let mut fixed_node = node.clone();
                    if let NodeKind::Signal(ref mut fs) = fixed_node.kind {
                        fs.persist = false;
                        fs.sensitive = true;
                    }
                    let mut fixed_code = String::new();
                    aion_ast::format_flat_node(&fixed_node, &mut fixed_code);
                    let why = inferred_reason.unwrap_or("marked `@sensitive`");
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_SENSITIVE_PERSIST",
                            Phase::Checker,
                            format!(
                                "signal `{id_str}` ({why}) cannot use `@persist` because `@persist` stores plaintext in localStorage/SharedPreferences/UserDefaults"
                            ),
                            node.span,
                        )
                        .with_node_id(id_str)
                        .with_expected("@sensitive (in-memory only, without @persist)")
                        .with_found("@persist")
                        .with_fix_hint(format!(
                            "Remove `@persist` and mark `{id_str}` with `@sensitive`."
                        ))
                        .with_suggested_patch(serde_json::json!({
                            "op": "UPSERT",
                            "code": fixed_code.trim()
                        })),
                    );
                } else if !sig.sensitive {
                    if let Some(why) = inferred_reason {
                        let mut fixed_node = node.clone();
                        if let NodeKind::Signal(ref mut fs) = fixed_node.kind {
                            fs.sensitive = true;
                        }
                        let mut fixed_code = String::new();
                        aion_ast::format_flat_node(&fixed_node, &mut fixed_code);
                        self.diagnostics.push(
                            Diagnostic::warning(
                                "W_UNMARKED_SENSITIVE_SIGNAL",
                                Phase::Checker,
                                format!(
                                    "signal `{id_str}` {why} but is not marked `@sensitive`"
                                ),
                                node.span,
                            )
                            .with_node_id(id_str)
                            .with_expected("@sensitive")
                            .with_found("unmarked #S signal")
                            .with_fix_hint(format!(
                                "Append `@sensitive` to `{id_str}` so runtimes mask it in debug tools and block plaintext `@persist`."
                            ))
                            .with_suggested_patch(serde_json::json!({
                                "op": "UPSERT",
                                "code": fixed_code.trim()
                            })),
                        );
                    }
                }
            }
        }
    }

    pub(super) fn check_circular_computed_refs(&mut self) {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Color {
            Visiting,
            Visited,
        }

        fn collect_expr_node_refs(expr: &Expr, out: &mut Vec<NodeId>) {
            match &expr.kind {
                ExprKind::NodeRef(id) => out.push(id.clone()),
                ExprKind::Member { object, .. } => collect_expr_node_refs(object, out),
                ExprKind::Call { callee, args } => {
                    collect_expr_node_refs(callee, out);
                    for a in args {
                        collect_expr_node_refs(a, out);
                    }
                }
                ExprKind::Object(entries) => {
                    for (_, v) in entries {
                        collect_expr_node_refs(v, out);
                    }
                }
                ExprKind::List(items) => {
                    for i in items {
                        collect_expr_node_refs(i, out);
                    }
                }
                ExprKind::Binary { left, right, .. } => {
                    collect_expr_node_refs(left, out);
                    collect_expr_node_refs(right, out);
                }
                ExprKind::Ternary {
                    cond,
                    then_expr,
                    else_expr,
                } => {
                    collect_expr_node_refs(cond, out);
                    collect_expr_node_refs(then_expr, out);
                    collect_expr_node_refs(else_expr, out);
                }
                _ => {}
            }
        }

        let mut colors: HashMap<NodeId, Color> = HashMap::new();
        let mut stack: Vec<NodeId> = Vec::new();
        let ids: Vec<NodeId> = self.computed.keys().cloned().collect();

        fn dfs(
            id: &NodeId,
            computed: &HashMap<NodeId, (&ComputedNode, Span)>,
            colors: &mut HashMap<NodeId, Color>,
            stack: &mut Vec<NodeId>,
            diagnostics: &mut Vec<Diagnostic>,
        ) {
            if matches!(colors.get(id), Some(Color::Visited)) {
                return;
            }
            colors.insert(id.clone(), Color::Visiting);
            stack.push(id.clone());

            if let Some((comp, span)) = computed.get(id) {
                let mut refs = Vec::new();
                collect_expr_node_refs(&comp.expr, &mut refs);
                for dep in refs {
                    if !computed.contains_key(&dep) {
                        continue;
                    }
                    if matches!(colors.get(&dep), Some(Color::Visiting)) {
                        let start = stack.iter().position(|x| x == &dep).unwrap_or(0);
                        let mut cycle: Vec<String> = stack[start..]
                            .iter()
                            .map(|n| n.as_str().to_string())
                            .collect();
                        cycle.push(dep.as_str().to_string());
                        diagnostics.push(
                            Diagnostic::error(
                                "E_CIRCULAR_REF",
                                Phase::Checker,
                                format!("circular computed signal dependency: {}", cycle.join(" -> ")),
                                *span,
                            )
                            .with_node_id(id.as_str())
                            .with_fix_hint(format!(
                                "Break the circular reference between `{id}` and `{dep}`."
                            )),
                        );
                    } else if !colors.contains_key(&dep) {
                        dfs(&dep, computed, colors, stack, diagnostics);
                    }
                }
            }

            stack.pop();
            colors.insert(id.clone(), Color::Visited);
        }

        for id in ids {
            if !colors.contains_key(&id) {
                dfs(&id, &self.computed, &mut colors, &mut stack, &mut self.diagnostics);
            }
        }
    }

    pub(super) fn check_circular_action_refs(&mut self) {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Color {
            Visiting,
            Visited,
        }

        fn collect_run_targets(action: &EventAction, out: &mut Vec<NodeId>) {
            match action {
                EventAction::Generic { name, args } if name == "RUN" => {
                    if let Some(Expr {
                        kind: ExprKind::NodeRef(id),
                        ..
                    }) = args.first()
                    {
                        out.push(id.clone());
                    }
                }
                EventAction::Block { actions } | EventAction::For { actions, .. } => {
                    for a in actions {
                        collect_run_targets(a, out);
                    }
                }
                EventAction::If {
                    then_actions,
                    else_actions,
                    ..
                } => {
                    for a in then_actions {
                        collect_run_targets(a, out);
                    }
                    if let Some(ea) = else_actions {
                        for a in ea {
                            collect_run_targets(a, out);
                        }
                    }
                }
                _ => {}
            }
        }

        let mut colors: HashMap<NodeId, Color> = HashMap::new();
        let mut stack: Vec<NodeId> = Vec::new();
        let ids: Vec<NodeId> = self.actions.keys().cloned().collect();

        fn dfs(
            id: &NodeId,
            actions: &HashMap<NodeId, (&ActionNode, Span)>,
            colors: &mut HashMap<NodeId, Color>,
            stack: &mut Vec<NodeId>,
            diagnostics: &mut Vec<Diagnostic>,
        ) {
            if matches!(colors.get(id), Some(Color::Visited)) {
                return;
            }
            colors.insert(id.clone(), Color::Visiting);
            stack.push(id.clone());

            if let Some((act, span)) = actions.get(id) {
                let mut targets = Vec::new();
                for a in &act.actions {
                    collect_run_targets(a, &mut targets);
                }
                for dep in targets {
                    if !actions.contains_key(&dep) {
                        continue;
                    }
                    if matches!(colors.get(&dep), Some(Color::Visiting)) {
                        let start = stack.iter().position(|x| x == &dep).unwrap_or(0);
                        let mut cycle: Vec<String> = stack[start..]
                            .iter()
                            .map(|n| n.as_str().to_string())
                            .collect();
                        cycle.push(dep.as_str().to_string());
                        diagnostics.push(
                            Diagnostic::error(
                                "E_CIRCULAR_REF",
                                Phase::Checker,
                                format!("circular action call detected: {}", cycle.join(" -> ")),
                                *span,
                            )
                            .with_node_id(id.as_str())
                            .with_fix_hint(format!(
                                "Remove recursive `RUN({dep})` from `{id}`."
                            )),
                        );
                    } else if !colors.contains_key(&dep) {
                        dfs(&dep, actions, colors, stack, diagnostics);
                    }
                }
            }

            stack.pop();
            colors.insert(id.clone(), Color::Visited);
        }

        for id in ids {
            if !colors.contains_key(&id) {
                dfs(&id, &self.actions, &mut colors, &mut stack, &mut self.diagnostics);
            }
        }
    }

    pub(super) fn check_computed_signals(&mut self) {
        for node in &self.program.nodes {
            if let NodeKind::Computed(comp) = &node.kind {
                let locals = HashMap::new();
                if !self.check_expr_compatible(node.id.as_str(), &comp.expr, &comp.ty, &locals) {
                    let actual = self.eval_expr(node.id.as_str(), &comp.expr, &locals, None);
                    if actual != AionType::Unknown && !actual.is_assignable_to(&comp.ty) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_TYPE_MISMATCH",
                                Phase::Checker,
                                format!(
                                    "computed signal `{}` expects expression of type `{}`, found `{}`",
                                    node.id, comp.ty, actual
                                ),
                                comp.expr.span,
                            )
                            .with_node_id(node.id.as_str())
                            .with_expected(comp.ty.to_string())
                            .with_found(actual.to_string())
                            .with_fix_hint(format!(
                                "Update `{}` expression to evaluate to `{}`.",
                                node.id, comp.ty
                            )),
                        );
                    }
                }
            }
        }
    }

    pub(super) fn check_enums(&mut self) {
        for node in &self.program.nodes {
            if let NodeKind::Enum(e) = &node.kind {
                if e.variants.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_INVALID_ENUM",
                            Phase::Checker,
                            format!("enum `{}` must declare at least one variant", node.id),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_expected("at least one variant identifier")
                        .with_fix_hint(format!(
                            "Add variants to `{}:ENUM{{VariantA, VariantB}}`.",
                            node.id
                        )),
                    );
                    continue;
                }
                let mut seen: HashSet<&str> = HashSet::new();
                for v in &e.variants {
                    if !seen.insert(v.as_str()) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_INVALID_ENUM",
                                Phase::Checker,
                                format!("enum `{}` declares duplicate variant `{v}`", node.id),
                                node.span,
                            )
                            .with_node_id(node.id.as_str())
                            .with_found(v.clone())
                            .with_fix_hint(format!(
                                "Remove the duplicate variant `{v}` from `{}`.",
                                node.id
                            )),
                        );
                    }
                }
            }
        }
    }

    pub(super) fn check_themes(&mut self) {
        let themes = self.themes.clone();
        for (node_id, theme, span) in themes {
            if theme.tokens.is_empty() {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_INVALID_THEME",
                        Phase::Checker,
                        format!("theme `{node_id}` must declare at least one design token"),
                        span,
                    )
                    .with_node_id(node_id.as_str())
                    .with_expected("token: #HEX | #DARK_HEX")
                    .with_fix_hint("Add design tokens like `primary: #2563EB | #60A5FA`."),
                );
            }
            let mut seen: HashSet<&str> = HashSet::new();
            for tok in &theme.tokens {
                if !seen.insert(tok.name.as_str()) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_INVALID_THEME",
                            Phase::Checker,
                            format!("theme `{node_id}` declares duplicate token `{}`", tok.name),
                            tok.span,
                        )
                        .with_node_id(node_id.as_str())
                        .with_found(tok.name.clone()),
                    );
                }
            }
            if let Some(mode_sig) = &theme.mode_signal {
                match self.signal_or_computed_ty(mode_sig) {
                    Some(AionType::Bool) | Some(AionType::Any) => {}
                    Some(other) => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_TYPE_MISMATCH",
                                Phase::Checker,
                                format!(
                                    "`{node_id}` mode signal `{mode_sig}` must be `bool`, found `{other}`"
                                ),
                                span,
                            )
                            .with_node_id(node_id.as_str())
                            .with_expected("bool")
                            .with_found(other.to_string()),
                        );
                    }
                    None => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!(
                                    "`{node_id}` references undefined mode signal `{mode_sig}`"
                                ),
                                span,
                            )
                            .with_node_id(node_id.as_str())
                            .with_found(mode_sig.to_string()),
                        );
                    }
                }
            }
        }
    }

    pub(super) fn check_tests(&mut self) {
        let empty_locals: HashMap<String, AionType> = HashMap::new();
        for node in &self.program.nodes {
            if let NodeKind::Test(t) = &node.kind {
                if t.kind != "UI" && t.kind != "API" {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_INVALID_TEST",
                            Phase::Checker,
                            format!(
                                "test `{}` has unsupported kind `{}` (expected `UI` or `API`)",
                                node.id, t.kind
                            ),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_expected("UI | API")
                        .with_found(t.kind.clone()),
                    );
                    continue;
                }
                for step in &t.steps {
                    match step {
                        TestStmt::Tap { node: target, span, .. }
                        | TestStmt::Change { node: target, span, .. }
                        | TestStmt::Nav { target, span } => {
                            if !self.uis.contains_key(target) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNKNOWN_NODE",
                                        Phase::Checker,
                                        format!(
                                            "test `{}` references undefined UI node `{target}`",
                                            node.id
                                        ),
                                        *span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_found(target.to_string()),
                                );
                            }
                            if let TestStmt::Change { value, .. } = step {
                                let _ = self.eval_expr(node.id.as_str(), value, &empty_locals, None);
                            }
                        }
                        TestStmt::Set { signal, value, span } => {
                            if self.computed.contains_key(signal) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_READONLY_SIGNAL",
                                        Phase::Checker,
                                        format!(
                                            "test `{}` cannot assign to read-only computed signal `{signal}`",
                                            node.id
                                        ),
                                        *span,
                                    )
                                    .with_node_id(node.id.as_str()),
                                );
                            } else if let Some((sig, _)) = self.signals.get(signal).copied() {
                                let actual =
                                    self.eval_expr(node.id.as_str(), value, &empty_locals, None);
                                if actual != AionType::Unknown && !actual.is_assignable_to(&sig.ty)
                                {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "test `{}` set `{signal}` expects `{}`, found `{actual}`",
                                                node.id, sig.ty
                                            ),
                                            value.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected(sig.ty.to_string())
                                        .with_found(actual.to_string()),
                                    );
                                }
                            } else {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNKNOWN_NODE",
                                        Phase::Checker,
                                        format!(
                                            "test `{}` references undefined signal `{signal}`",
                                            node.id
                                        ),
                                        *span,
                                    )
                                    .with_node_id(node.id.as_str()),
                                );
                            }
                        }
                        TestStmt::Run { action, args, span } => {
                            if let Some((act, _)) = self.actions.get(action).copied() {
                                if args.len() != act.params.len() {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_ARG_COUNT",
                                            Phase::Checker,
                                            format!(
                                                "test `{}` `run {action}` expects {} arg(s), found {}",
                                                node.id,
                                                act.params.len(),
                                                args.len()
                                            ),
                                            *span,
                                        )
                                        .with_node_id(node.id.as_str()),
                                    );
                                } else {
                                    for (p, a) in act.params.iter().zip(args.iter()) {
                                        let actual =
                                            self.eval_expr(node.id.as_str(), a, &empty_locals, None);
                                        if actual != AionType::Unknown
                                            && !actual.is_assignable_to(&p.ty)
                                        {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_TYPE_MISMATCH",
                                                    Phase::Checker,
                                                    format!(
                                                        "test `{}` `run {action}` arg `{}` expects `{}`, found `{actual}`",
                                                        node.id, p.name, p.ty
                                                    ),
                                                    a.span,
                                                )
                                                .with_node_id(node.id.as_str())
                                                .with_expected(p.ty.to_string())
                                                .with_found(actual.to_string()),
                                            );
                                        }
                                    }
                                }
                            } else {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNKNOWN_NODE",
                                        Phase::Checker,
                                        format!(
                                            "test `{}` references undefined action `{action}`",
                                            node.id
                                        ),
                                        *span,
                                    )
                                    .with_node_id(node.id.as_str()),
                                );
                            }
                        }
                        TestStmt::Assert { expr, .. } => {
                            let ty = self.eval_expr(node.id.as_str(), expr, &empty_locals, None);
                            if ty != AionType::Unknown
                                && ty != AionType::Any
                                && ty != AionType::Bool
                            {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "test `{}` `assert` requires `bool`, found `{ty}`",
                                            node.id
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("bool")
                                    .with_found(ty.to_string()),
                                );
                            }
                        }
                        TestStmt::MockExt { value, .. } => {
                            let _ = self.eval_expr(node.id.as_str(), value, &empty_locals, None);
                        }
                        TestStmt::ApiCall {
                            payload, headers, ..
                        } => {
                            if let Some(p) = payload {
                                let _ = self.eval_expr(node.id.as_str(), p, &empty_locals, None);
                            }
                            if let Some(h) = headers {
                                let _ = self.eval_expr(node.id.as_str(), h, &empty_locals, None);
                            }
                        }
                        TestStmt::Tick { .. } => {}
                    }
                }
            }
        }
    }

    pub(super) fn check_models(&mut self) {
        for node in &self.program.nodes {
            if let NodeKind::Model(m) = &node.kind {
                self.check_field_defs(node.id.as_str(), &m.fields);
            }
        }
    }

    pub(super) fn check_field_defs(&mut self, node_id: &str, fields: &[FieldDef]) {
        let empty_locals: HashMap<String, AionType> = HashMap::new();
        let mut seen_tags: HashMap<u32, String> = HashMap::new();
        for (idx, f) in fields.iter().enumerate() {
            self.check_type_ref_exists(node_id, &f.ty, f.span);
            let effective_tag = f.effective_proto_tag(idx);
            if let Some(prev_field) = seen_tags.insert(effective_tag, f.name.clone()) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_DUPLICATE_PROTO_TAG",
                        Phase::Checker,
                        format!(
                            "duplicate Protobuf field tag `{effective_tag}` on field `{}` (already used by `{prev_field}`) in `{node_id}`",
                            f.name
                        ),
                        f.span,
                    )
                    .with_node_id(node_id)
                    .with_expected("unique positive Protobuf field tag")
                    .with_found(effective_tag.to_string())
                    .with_fix_hint("Assign distinct `[tag:N]` or `@tag(N)` numbers to each field."),
                );
            }
            if f.constraints.is_empty() {
                continue;
            }
            let base_ty = match &f.ty {
                AionType::Opt(inner) => inner.as_ref(),
                other => other,
            };
            let mut min_val: Option<(f64, Span)> = None;
            let mut max_val: Option<(f64, Span)> = None;
            let mut min_len_val: Option<(i64, Span)> = None;
            let mut max_len_val: Option<(i64, Span)> = None;

            for c in &f.constraints {
                match c.key.as_str() {
                    "min" | "max" => {
                        if !matches!(
                            base_ty,
                            AionType::I32 | AionType::U32 | AionType::I64 | AionType::U64 | AionType::F64 | AionType::Any
                        ) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "constraint `{}` on field `{}` requires numeric type (`i32` or `f64`), found `{}`",
                                        c.key, f.name, f.ty
                                    ),
                                    c.span,
                                )
                                .with_node_id(node_id)
                                .with_expected("i32 | f64")
                                .with_found(f.ty.to_string()),
                            );
                            continue;
                        }
                        let num = match &c.value.kind {
                            ExprKind::Int(n) => Some(*n as f64),
                            ExprKind::Float(x) => Some(*x),
                            _ => None,
                        };
                        if let Some(n) = num {
                            if c.key == "min" {
                                min_val = Some((n, c.span));
                            } else {
                                max_val = Some((n, c.span));
                            }
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "constraint `{}` on field `{}` expects a numeric literal",
                                        c.key, f.name
                                    ),
                                    c.value.span,
                                )
                                .with_node_id(node_id)
                                .with_expected("i32 | f64"),
                            );
                        }
                    }
                    "min_len" | "max_len" => {
                        if !matches!(base_ty, AionType::Str | AionType::List(_) | AionType::Any) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "constraint `{}` on field `{}` requires `str` or `list<T>`, found `{}`",
                                        c.key, f.name, f.ty
                                    ),
                                    c.span,
                                )
                                .with_node_id(node_id)
                                .with_expected("str | list<T>")
                                .with_found(f.ty.to_string()),
                            );
                            continue;
                        }
                        if let ExprKind::Int(n) = c.value.kind {
                            if n < 0 {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!(
                                            "constraint `{}` on field `{}` must be >= 0, found `{n}`",
                                            c.key, f.name
                                        ),
                                        c.value.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(">= 0")
                                    .with_found(n.to_string()),
                                );
                            } else if c.key == "min_len" {
                                min_len_val = Some((n, c.span));
                            } else {
                                max_len_val = Some((n, c.span));
                            }
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "constraint `{}` on field `{}` expects a non-negative integer literal",
                                        c.key, f.name
                                    ),
                                    c.value.span,
                                )
                                .with_node_id(node_id)
                                .with_expected("i32 >= 0"),
                            );
                        }
                    }
                    "pattern" => {
                        if !matches!(base_ty, AionType::Str | AionType::Any) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "constraint `pattern` on field `{}` requires `str`, found `{}`",
                                        f.name, f.ty
                                    ),
                                    c.span,
                                )
                                .with_node_id(node_id)
                                .with_expected("str")
                                .with_found(f.ty.to_string()),
                            );
                            continue;
                        }
                        if let ExprKind::Str(pat) = &c.value.kind {
                            if let Err(err) = regex::Regex::new(pat) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_REGEX",
                                        Phase::Checker,
                                        format!(
                                            "invalid regex in `pattern` constraint on field `{}`: {err}",
                                            f.name
                                        ),
                                        c.value.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_found(pat.clone())
                                    .with_fix_hint("Provide a valid regular expression string."),
                                );
                            }
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "constraint `pattern` on field `{}` expects a string literal",
                                        f.name
                                    ),
                                    c.value.span,
                                )
                                .with_node_id(node_id)
                                .with_expected("str"),
                            );
                        }
                    }
                    "default" => {
                        if !self.check_expr_compatible(node_id, &c.value, &f.ty, &empty_locals) {
                            let actual = self.eval_expr(node_id, &c.value, &empty_locals, None);
                            if actual != AionType::Unknown && !actual.is_assignable_to(&f.ty) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "`default` for field `{}` expects `{}`, found `{actual}`",
                                            f.name, f.ty
                                        ),
                                        c.value.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(f.ty.to_string())
                                    .with_found(actual.to_string()),
                                );
                            }
                        }
                    }
                    "tag" => {
                        if let ExprKind::Int(n) = c.value.kind {
                            if n <= 0 || n > 536_870_911 || (19_000..=19_999).contains(&n) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROTO_TAG",
                                        Phase::Checker,
                                        format!(
                                            "Protobuf field tag on `{}` must be in 1..=536870911 (excluding reserved 19000..=19999), found `{n}`",
                                            f.name
                                        ),
                                        c.value.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected("1..=536870911 (not 19000..=19999)")
                                    .with_found(n.to_string())
                                    .with_fix_hint("Use a valid Protobuf field number (e.g. `@tag(24)` or `[tag:24]`)."),
                                );
                            }
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "constraint `tag` on field `{}` expects a positive integer literal",
                                        f.name
                                    ),
                                    c.value.span,
                                )
                                .with_node_id(node_id)
                                .with_expected("i32 >= 1"),
                            );
                        }
                    }
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_FIELD_CONSTRAINT",
                                Phase::Checker,
                                format!(
                                    "unknown field constraint `{other}` on field `{}` in `{node_id}`",
                                    f.name
                                ),
                                c.span,
                            )
                            .with_node_id(node_id)
                            .with_expected("min, max, min_len, max_len, pattern, default, tag")
                            .with_found(other.to_string())
                            .with_fix_hint(
                                "Allowed field constraints: min, max, min_len, max_len, pattern, default, tag.",
                            ),
                        );
                    }
                }
            }

            if let (Some((lo, _)), Some((hi, hi_span))) = (min_val, max_val) {
                if lo > hi {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_INVALID_PROP",
                            Phase::Checker,
                            format!(
                                "field `{}` has `min:{lo}` greater than `max:{hi}`",
                                f.name
                            ),
                            hi_span,
                        )
                        .with_node_id(node_id)
                        .with_expected(format!("max >= {lo}"))
                        .with_found(hi.to_string()),
                    );
                }
            }
            if let (Some((lo, _)), Some((hi, hi_span))) = (min_len_val, max_len_val) {
                if lo > hi {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_INVALID_PROP",
                            Phase::Checker,
                            format!(
                                "field `{}` has `min_len:{lo}` greater than `max_len:{hi}`",
                                f.name
                            ),
                            hi_span,
                        )
                        .with_node_id(node_id)
                        .with_expected(format!("max_len >= {lo}"))
                        .with_found(hi.to_string()),
                    );
                }
            }
        }
    }

    pub(super) fn check_type_ref_exists(&mut self, node_id: &str, ty: &AionType, span: Span) {
        match ty {
            AionType::EnumRef(eid) => {
                if !self.enums.contains_key(eid) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_NODE",
                            Phase::Checker,
                            format!("undefined enum type `{eid}` referenced in `{node_id}`"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_found(eid.to_string())
                        .with_fix_hint(format!("Declare `{eid}:ENUM{{...}}` before using it.")),
                    );
                }
            }
            AionType::List(inner) | AionType::Opt(inner) => {
                self.check_type_ref_exists(node_id, inner, span);
            }
            AionType::Map(k, v) => {
                self.check_type_ref_exists(node_id, k, span);
                self.check_type_ref_exists(node_id, v, span);
            }
            _ => {}
        }
    }

    pub(super) fn check_actions(&mut self) {
        for node in &self.program.nodes {
            if let NodeKind::Action(act) = &node.kind {
                let mut act_locals: HashMap<String, AionType> = HashMap::new();
                for p in &act.params {
                    self.check_type_ref_exists(node.id.as_str(), &p.ty, p.span);
                    act_locals.insert(p.name.clone(), p.ty.clone());
                }
                self.check_ui_event_action_list(
                    node.id.as_str(),
                    "action",
                    &act.actions,
                    node.span,
                    true,
                    &act_locals,
                );
            }
        }
    }

    pub(super) fn action_contains_api_call(&self, action: &EventAction, visited: &mut HashSet<NodeId>) -> bool {
        match action {
            EventAction::Call { .. } => true,
            EventAction::Block { actions } | EventAction::For { actions, .. } => actions
                .iter()
                .any(|a| self.action_contains_api_call(a, visited)),
            EventAction::If {
                then_actions,
                else_actions,
                ..
            } => {
                then_actions
                    .iter()
                    .any(|a| self.action_contains_api_call(a, visited))
                    || else_actions.as_ref().is_some_and(|ea| {
                        ea.iter()
                            .any(|a| self.action_contains_api_call(a, visited))
                    })
            }
            EventAction::Generic { name, args } if name == "RUN" => {
                if let Some(Expr {
                    kind: ExprKind::NodeRef(act_id),
                    ..
                }) = args.first()
                {
                    if visited.insert(act_id.clone()) {
                        if let Some((act, _)) = self.actions.get(act_id) {
                            return act
                                .actions
                                .iter()
                                .any(|a| self.action_contains_api_call(a, visited));
                        }
                    }
                }
                false
            }
            _ => false,
        }
    }

    pub(super) fn expr_contains_async_ext_call(&self, expr: &Expr) -> Option<String> {
        match &expr.kind {
            ExprKind::Call { callee, args } => {
                if let ExprKind::Member { object, field } = &callee.kind {
                    if let ExprKind::Ident(alias) = &object.kind {
                        if let Some((_, Some(manifest), _)) = self.ext_nodes.get(alias.as_str()) {
                            if manifest.fns.get(field.as_str()).map(|s| s.is_async).unwrap_or(false)
                            {
                                return Some(format!("{alias}.{field}"));
                            }
                        }
                    }
                }
                if let Some(found) = self.expr_contains_async_ext_call(callee) {
                    return Some(found);
                }
                args.iter()
                    .find_map(|a| self.expr_contains_async_ext_call(a))
            }
            ExprKind::Member { object, .. } => self.expr_contains_async_ext_call(object),
            ExprKind::Object(pairs) => pairs
                .iter()
                .find_map(|(_, v)| self.expr_contains_async_ext_call(v)),
            ExprKind::List(items) => items
                .iter()
                .find_map(|e| self.expr_contains_async_ext_call(e)),
            ExprKind::Binary { left, right, .. } => self
                .expr_contains_async_ext_call(left)
                .or_else(|| self.expr_contains_async_ext_call(right)),
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => self
                .expr_contains_async_ext_call(cond)
                .or_else(|| self.expr_contains_async_ext_call(then_expr))
                .or_else(|| self.expr_contains_async_ext_call(else_expr)),
            ExprKind::Not(inner) => self.expr_contains_async_ext_call(inner),
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Bool(_)
            | ExprKind::Null
            | ExprKind::Ident(_)
            | ExprKind::NodeRef(_) => None,
        }
    }

    pub(super) fn action_async_ext_call(
        &self,
        action: &EventAction,
        visited: &mut HashSet<NodeId>,
    ) -> Option<String> {
        match action {
            EventAction::Set { value, .. }
            | EventAction::Let { value, .. }
            | EventAction::AssignLocal { value, .. } => self.expr_contains_async_ext_call(value),
            EventAction::Block { actions } => actions
                .iter()
                .find_map(|a| self.action_async_ext_call(a, visited)),
            EventAction::For { iter, actions, .. } => self
                .expr_contains_async_ext_call(iter)
                .or_else(|| actions.iter().find_map(|a| self.action_async_ext_call(a, visited))),
            EventAction::If {
                cond,
                then_actions,
                else_actions,
            } => self
                .expr_contains_async_ext_call(cond)
                .or_else(|| {
                    then_actions
                        .iter()
                        .find_map(|a| self.action_async_ext_call(a, visited))
                })
                .or_else(|| {
                    else_actions.as_ref().and_then(|ea| {
                        ea.iter()
                            .find_map(|a| self.action_async_ext_call(a, visited))
                    })
                }),
            EventAction::Generic { name, args } if name == "RUN" => {
                if let Some(Expr {
                    kind: ExprKind::NodeRef(act_id),
                    ..
                }) = args.first()
                {
                    if visited.insert(act_id.clone()) {
                        if let Some((act, _)) = self.actions.get(act_id) {
                            return act
                                .actions
                                .iter()
                                .find_map(|a| self.action_async_ext_call(a, visited));
                        }
                    }
                }
                None
            }
            EventAction::Generic { name, args } => {
                if name == "LOAD_MODULE" {
                    return Some("LOAD_MODULE".to_string());
                }
                if name == "NAV" {
                    if let Some(Expr {
                        kind: ExprKind::NodeRef(target),
                        ..
                    }) = args.first()
                    {
                        if let Some(mod_name) = self.deferred_entries.get(target) {
                            return Some(format!("NAV({target}) [deferred module `{mod_name}`]"));
                        }
                    }
                }
                if let Some((alias, method)) = name.split_once('.') {
                    if let Some((_, Some(manifest), _)) = self.ext_nodes.get(alias) {
                        if manifest.fns.get(method).map(|s| s.is_async).unwrap_or(false) {
                            return Some(name.clone());
                        }
                    }
                }
                args.iter()
                    .find_map(|a| self.expr_contains_async_ext_call(a))
            }
            EventAction::Call { .. } | EventAction::Toast { .. } => None,
        }
    }

    pub(super) fn emit_missing_err_handler(
        &mut self,
        node_id: &str,
        _event_name: &str,
        message: String,
        found: String,
        span: Span,
    ) {
        self.diagnostics.push(
            Diagnostic::error("E_MISSING_ERR_HANDLER", Phase::Checker, message, span)
                .with_node_id(node_id)
                .with_expected("@err->TOAST(\"...\")")
                .with_found(found)
                .with_fix_hint(format!("Append `@err->TOAST(\"Error\")` to node `{node_id}`."))
                .with_suggested_patch(serde_json::json!({
                    "op": "APPEND_EVENT",
                    "id": node_id,
                    "code": "@err->TOAST(\"Error\")"
                })),
        );
    }

    pub(super) fn is_client_context(&self, node_id: &str, api_ctx: Option<&ApiNode>) -> bool {
        if api_ctx.is_some() {
            return false;
        }
        if let Some(node) = self.program.get(&NodeId::new(node_id)) {
            return matches!(
                node.kind,
                NodeKind::Ui(_)
                    | NodeKind::Action(_)
                    | NodeKind::Signal(_)
                    | NodeKind::Computed(_)
            );
        }
        node_id.starts_with("#N")
            || node_id.starts_with("#ACT")
            || node_id.starts_with("#S")
            || node_id.starts_with("#C")
    }

    pub(super) fn check_canvas_signal_inits(&mut self) {
        let canvas_ids: Vec<NodeId> = self.canvas_signals.iter().cloned().collect();
        let empty_locals = HashMap::new();
        for sig_id in canvas_ids {
            if let Some((sig, _)) = self.signals.get(&sig_id).copied() {
                if let ExprKind::List(items) = &sig.init.kind {
                    for item in items {
                        self.validate_canvas_cmd_expr(sig_id.as_str(), item, &empty_locals);
                    }
                }
            }
        }
    }

    pub(super) fn validate_canvas_cmd_expr(
        &mut self,
        node_id: &str,
        expr: &Expr,
        locals: &HashMap<String, AionType>,
    ) {
        let ExprKind::Object(entries) = &expr.kind else {
            return;
        };
        let op_str = entries.iter().find_map(|(k, v)| {
            if k == "op" {
                if let ExprKind::Str(s) = &v.kind {
                    Some(s.as_str())
                } else {
                    None
                }
            } else {
                None
            }
        });
        let Some(op_name) = op_str else {
            let valid_ops: Vec<&str> = aion_ast::CANVAS_OPS.iter().map(|c| c.op).collect();
            let alias_op = entries.iter().find_map(|(k, v)| {
                if k == "type" || k == "kind" {
                    if let ExprKind::Str(s) = &v.kind {
                        if aion_ast::canvas_op_spec(s).is_some() {
                            return Some((k.as_str(), s.as_str()));
                        }
                    }
                }
                None
            });
            let hint = match alias_op {
                Some((bad_k, op_v)) => format!(
                    "Rename `{bad_k}: \"{op_v}\"` to `op: \"{op_v}\"` (and for `circle`/`arc`, use `cx`/`cy` instead of `x`/`y`)."
                ),
                None => format!(
                    "Include `op: \"<op>\"` where op is one of: {}.",
                    valid_ops.join(", ")
                ),
            };
            let mut diag = Diagnostic::error(
                "E_CANVAS_INVALID_OP",
                Phase::Checker,
                format!("CANVAS command in `{node_id}` is missing string field `op`"),
                expr.span,
            )
            .with_node_id(node_id)
            .with_expected(valid_ops.join(", "))
            .with_fix_hint(hint);
            if alias_op.is_some() {
                if let Some(orig_node) = self
                    .program
                    .nodes
                    .iter()
                    .find(|n| n.id.as_str() == node_id)
                {
                    let mut fixed_node = orig_node.clone();
                    if normalize_canvas_cmds_in_node(&mut fixed_node) {
                        let mut fixed_code = String::new();
                        aion_ast::format_flat_node(&fixed_node, &mut fixed_code);
                        diag = diag.with_suggested_patch(serde_json::json!({
                            "op": "UPSERT",
                            "code": fixed_code.trim()
                        }));
                    }
                }
            }
            self.diagnostics.push(diag);
            return;
        };

        let Some(spec) = aion_ast::canvas_op_spec(op_name) else {
            let valid_ops: Vec<&str> = aion_ast::CANVAS_OPS.iter().map(|c| c.op).collect();
            self.diagnostics.push(
                Diagnostic::error(
                    "E_CANVAS_INVALID_OP",
                    Phase::Checker,
                    format!("unknown CANVAS op `{op_name}` in `{node_id}`"),
                    expr.span,
                )
                .with_node_id(node_id)
                .with_expected(valid_ops.join(", "))
                .with_found(op_name.to_string())
                .with_fix_hint(format!(
                    "Use a valid CANVAS op: {}.",
                    valid_ops.join(", ")
                )),
            );
            return;
        };

        let provided: HashSet<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
        let mut allowed: Vec<&str> = spec.required_fields.to_vec();
        allowed.extend_from_slice(spec.optional_fields);

        for req in spec.required_fields {
            if !provided.contains(req) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_CANVAS_MISSING_FIELD",
                        Phase::Checker,
                        format!(
                            "CANVAS op `{op_name}` in `{node_id}` is missing required field `{req}`"
                        ),
                        expr.span,
                    )
                    .with_node_id(node_id)
                    .with_expected(spec.required_fields.join(", "))
                    .with_fix_hint(format!(
                        "Add `{req}: ...` to the `{op_name}` command object."
                    )),
                );
            }
        }

        for (k, v) in entries {
            if !allowed.contains(&k.as_str()) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_CANVAS_UNKNOWN_FIELD",
                        Phase::Checker,
                        format!(
                            "CANVAS op `{op_name}` in `{node_id}` has unknown field `{k}`"
                        ),
                        v.span,
                    )
                    .with_node_id(node_id)
                    .with_expected(allowed.join(", "))
                    .with_found(k.clone())
                    .with_fix_hint(format!(
                        "Allowed fields for CANVAS `{op_name}`: {}.",
                        allowed.join(", ")
                    )),
                );
                continue;
            }

            let actual_ty = self.eval_expr(node_id, v, locals, None);
            if actual_ty == AionType::Unknown || actual_ty == AionType::Any {
                continue;
            }
            let (expected_label, valid) = match k.as_str() {
                "x" | "y" | "w" | "h" | "r" | "cx" | "cy" | "start" | "sweep" | "x1" | "y1"
                | "x2" | "y2" | "sw" | "size" | "weight" => {
                    ("i32 | f64", actual_ty.is_assignable_to(&AionType::F64))
                }
                "op" | "fill" | "stroke" | "text" | "color" => {
                    ("str", actual_ty.is_assignable_to(&AionType::Str))
                }
                "closed" => ("bool", actual_ty.is_assignable_to(&AionType::Bool)),
                "pts" => ("list<any>", matches!(actual_ty, AionType::List(_))),
                _ => ("any", true),
            };
            if !valid {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_TYPE_MISMATCH",
                        Phase::Checker,
                        format!(
                            "CANVAS op `{op_name}` field `{k}` in `{node_id}` expects `{expected_label}`, found `{actual_ty}`"
                        ),
                        v.span,
                    )
                    .with_node_id(node_id)
                    .with_expected(expected_label)
                    .with_found(actual_ty.to_string())
                    .with_fix_hint(format!(
                        "Provide a `{expected_label}` value for CANVAS `{op_name}.{k}`."
                    )),
                );
            }
        }
    }

    pub(super) fn check_std_arity(&mut self, node_id: &str, fname: &str, args: &[Expr], span: Span) {
        if let Some(spec) = aion_ast::spec::std_fn_spec(fname) {
            if args.len() < spec.min_args || args.len() > spec.max_args {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_ARG_COUNT",
                        Phase::Checker,
                        format!(
                            "`{fname}` expects {}..={} argument(s), found {}",
                            spec.min_args,
                            spec.max_args,
                            args.len()
                        ),
                        span,
                    )
                    .with_node_id(node_id)
                    .with_expected(spec.signature.to_string())
                    .with_found(format!("{} argument(s)", args.len())),
                );
            }
        }
    }

    pub(super) fn check_std_arg_type(
        &mut self,
        node_id: &str,
        fname: &str,
        arg: &Expr,
        expected: &AionType,
        locals: &HashMap<String, AionType>,
        api_ctx: Option<&ApiNode>,
    ) -> AionType {
        let actual = self.eval_expr(node_id, arg, locals, api_ctx);
        if actual != AionType::Unknown && !actual.is_assignable_to(expected) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E_TYPE_MISMATCH",
                    Phase::Checker,
                    format!("`{fname}` in `{node_id}` expects `{expected}`, found `{actual}`"),
                    arg.span,
                )
                .with_node_id(node_id)
                .with_expected(expected.to_string())
                .with_found(actual.to_string()),
            );
        }
        actual
    }

    pub(super) fn validate_collection_list_arg(
        &mut self,
        node_id: &str,
        fn_name: &str,
        arg: &Expr,
        locals: &HashMap<String, AionType>,
        api_ctx: Option<&ApiNode>,
    ) -> Option<AionType> {
        let list_ty = self.eval_expr(node_id, arg, locals, api_ctx);
        match list_ty {
            AionType::List(elem_ty) => Some(*elem_ty),
            AionType::Any | AionType::Unknown => Some(AionType::Any),
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_TYPE_MISMATCH",
                        Phase::Checker,
                        format!(
                            "`{fn_name}` expects a `list<T>` as its first argument in `{node_id}`, found `{other}`"
                        ),
                        arg.span,
                    )
                    .with_node_id(node_id)
                    .with_expected("list<T>")
                    .with_found(other.to_string())
                    .with_fix_hint(format!(
                        "Pass a `list<...>` signal or expression as the first argument to `{fn_name}`."
                    )),
                );
                None
            }
        }
    }

    pub(super) fn validate_collection_field_arg(
        &mut self,
        node_id: &str,
        fn_name: &str,
        elem_ty: Option<&AionType>,
        field_expr: &Expr,
        require_numeric: bool,
        locals: &HashMap<String, AionType>,
        api_ctx: Option<&ApiNode>,
    ) -> Option<AionType> {
        let arg_ty = self.eval_expr(node_id, field_expr, locals, api_ctx);
        if !matches!(arg_ty, AionType::Str | AionType::Any | AionType::Unknown) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E_TYPE_MISMATCH",
                    Phase::Checker,
                    format!(
                        "`{fn_name}` field name argument in `{node_id}` expects `str`, found `{arg_ty}`"
                    ),
                    field_expr.span,
                )
                .with_node_id(node_id)
                .with_expected("str")
                .with_found(arg_ty.to_string()),
            );
            return None;
        }
        let ExprKind::Str(field_name) = &field_expr.kind else {
            return None;
        };
        let Some(AionType::ModelRef(model_id)) = elem_ty else {
            return None;
        };
        let Some((model, _)) = self.models.get(model_id).copied() else {
            return None;
        };
        if let Some(fdef) = model.fields.iter().find(|f| &f.name == field_name) {
            if require_numeric
                && !matches!(
                    fdef.ty,
                    AionType::I32
                        | AionType::U32
                        | AionType::I64
                        | AionType::U64
                        | AionType::F64
                        | AionType::Any
                        | AionType::Unknown
                )
            {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_TYPE_MISMATCH",
                        Phase::Checker,
                        format!(
                            "`{fn_name}` in `{node_id}` requires numeric field on `{}` ({model_id}), but `{field_name}` has type `{}`",
                            model.name, fdef.ty
                        ),
                        field_expr.span,
                    )
                    .with_node_id(node_id)
                    .with_expected("i32 | f64")
                    .with_found(fdef.ty.to_string())
                    .with_fix_hint(format!(
                        "Pass a numeric (`i32` or `f64`) field name on `{}` to `{fn_name}`.",
                        model.name
                    )),
                );
            }
            Some(fdef.ty.clone())
        } else {
            let known: Vec<&str> = model.fields.iter().map(|f| f.name.as_str()).collect();
            let suggestion = closest_match(field_name, &known, 2);
            let hint = match suggestion {
                Some(s) => format!(
                    "Did you mean `{s}`? Available fields on `{}` ({model_id}): {}.",
                    model.name,
                    known.join(", ")
                ),
                None => format!(
                    "Available fields on `{}` ({model_id}): {}.",
                    model.name,
                    known.join(", ")
                ),
            };
            self.diagnostics.push(
                Diagnostic::error(
                    "E_UNKNOWN_FIELD",
                    Phase::Checker,
                    format!(
                        "`{fn_name}` in `{node_id}` references unknown field `{field_name}` on `{}` ({model_id})",
                        model.name
                    ),
                    field_expr.span,
                )
                .with_node_id(node_id)
                .with_expected(known.join(", "))
                .with_found(field_name.clone())
                .with_fix_hint(hint),
            );
            None
        }
    }

    pub(super) fn validate_collection_match_arg(
        &mut self,
        node_id: &str,
        fn_name: &str,
        expected_field_ty: Option<&AionType>,
        match_expr: &Expr,
        locals: &HashMap<String, AionType>,
        api_ctx: Option<&ApiNode>,
    ) {
        let actual_ty = self.eval_expr(node_id, match_expr, locals, api_ctx);
        if let Some(field_ty) = expected_field_ty {
            if actual_ty != AionType::Unknown
                && *field_ty != AionType::Unknown
                && !actual_ty.is_assignable_to(field_ty)
                && !field_ty.is_assignable_to(&actual_ty)
            {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_TYPE_MISMATCH",
                        Phase::Checker,
                        format!(
                            "`{fn_name}` match value in `{node_id}` expects `{field_ty}`, found `{actual_ty}`"
                        ),
                        match_expr.span,
                    )
                    .with_node_id(node_id)
                    .with_expected(field_ty.to_string())
                    .with_found(actual_ty.to_string()),
                );
            }
        }
    }

    /// Validates `expr` against `expected` including structural object-literal matching against `#M` models.
    /// Returns `true` if `expr` was structurally validated (either valid or already emitted specific field errors).
    /// Go-style structural compatibility check: `actual` satisfies `expected` if directly
    /// assignable, OR if both are `#M_*` models and `actual` provides every field of `expected`
    /// with a compatible type.
    pub(super) fn is_type_compatible(&self, actual: &AionType, expected: &AionType) -> bool {
        if actual.is_assignable_to(expected) {
            return true;
        }
        match (actual, expected) {
            (AionType::List(a), AionType::List(b)) => self.is_type_compatible(a, b),
            (AionType::Opt(a), AionType::Opt(b)) => self.is_type_compatible(a, b),
            (a, AionType::Opt(b)) => self.is_type_compatible(a, b),
            (AionType::ModelRef(act_id), AionType::ModelRef(exp_id)) => {
                if act_id == exp_id {
                    return true;
                }
                let (Some((act_m, _)), Some((exp_m, _))) =
                    (self.models.get(act_id), self.models.get(exp_id))
                else {
                    return false;
                };
                exp_m.fields.iter().all(|ef| {
                    let is_opt = matches!(ef.ty, AionType::Opt(_))
                        || ef.constraints.iter().any(|c| c.key == "default");
                    match act_m.fields.iter().find(|af| af.name == ef.name) {
                        Some(af) => self.is_type_compatible(&af.ty, &ef.ty),
                        None => is_opt,
                    }
                })
            }
            _ => false,
        }
    }

    pub(super) fn check_expr_compatible(
        &mut self,
        node_id: &str,
        expr: &Expr,
        expected: &AionType,
        locals: &HashMap<String, AionType>,
    ) -> bool {
        match (&expr.kind, expected) {
            (ExprKind::List(items), AionType::List(elem_expected)) => {
                if items.is_empty() {
                    return true;
                }
                for item in items {
                    if !self.check_expr_compatible(node_id, item, elem_expected, locals) {
                        let actual = self.eval_expr(node_id, item, locals, None);
                        if actual != AionType::Unknown && !actual.is_assignable_to(elem_expected) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "list element in `{node_id}` expects `{elem_expected}`, found `{actual}`"
                                    ),
                                    item.span,
                                )
                                .with_node_id(node_id)
                                .with_expected(elem_expected.to_string())
                                .with_found(actual.to_string()),
                            );
                        }
                    }
                }
                true
            }
            (ExprKind::Object(entries), AionType::ModelRef(model_id)) => {
                let Some((model, _)) = self.models.get(model_id).copied() else {
                    return false;
                };
                let known: Vec<&str> = model.fields.iter().map(|f| f.name.as_str()).collect();
                let provided: HashSet<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
                for fdef in &model.fields {
                    let is_optional = matches!(fdef.ty, AionType::Opt(_))
                        || fdef.constraints.iter().any(|c| c.key == "default");
                    if !is_optional && !provided.contains(fdef.name.as_str()) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_MISSING_FIELD",
                                Phase::Checker,
                                format!(
                                    "object literal for model `{}` ({model_id}) is missing required field `{}`: `{}`",
                                    model.name, fdef.name, fdef.ty
                                ),
                                expr.span,
                            )
                            .with_node_id(node_id)
                            .with_expected(format!("{}: {}", fdef.name, fdef.ty))
                            .with_fix_hint(format!(
                                "Add `{}: <{}>` to the `{}` ({model_id}) object literal.",
                                fdef.name, fdef.ty, model.name
                            )),
                        );
                    }
                }
                for (k, v) in entries {
                    if let Some(fdef) = model.fields.iter().find(|f| &f.name == k) {
                        if !self.check_expr_compatible(node_id, v, &fdef.ty, locals) {
                            let actual = self.eval_expr(node_id, v, locals, None);
                            if actual != AionType::Unknown && !actual.is_assignable_to(&fdef.ty) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "field `{k}` on model `{}` ({model_id}) expects `{}`, found `{actual}`",
                                            model.name, fdef.ty
                                        ),
                                        v.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(fdef.ty.to_string())
                                    .with_found(actual.to_string()),
                                );
                            }
                        }
                    } else {
                        let _ = self.eval_expr(node_id, v, locals, None);
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_FIELD",
                                Phase::Checker,
                                format!(
                                    "object literal for model `{}` ({model_id}) has unknown field `{k}`",
                                    model.name
                                ),
                                v.span,
                            )
                            .with_node_id(node_id)
                            .with_expected(known.join(", "))
                            .with_found(k.clone())
                            .with_fix_hint(format!(
                                "Valid fields on `{}` ({model_id}): {}.",
                                model.name,
                                known.join(", ")
                            )),
                        );
                    }
                }
                true
            }
            _ => false,
        }
    }

}
