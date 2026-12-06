<<<<<<< HEAD
use std::collections::{BTreeMap, HashMap, HashSet};

use aion_ast::{
    ActionNode, AionType, ApiNode, ApiOutput, BinaryOp, CfgVar, ComputedNode, Diagnostic,
    DiagnosticReport, EventAction, Expr, ExprKind, ExtNode, FlowControl, FnNode, JobNode,
    ModelNode, MwNode, NodeId, NodeKind, NodePrefix, Phase, Program, PropValue, SignalNode, Span,
    SrvNode, Stmt, TaskNode, UiArg, UiBody, UiNode,
};
use aion_ext::{ExtManifest, ExtRegistry};

/// Checks a parsed AION [`Program`] against type rules, cycle constraints, `#EXT` ABI manifests,
/// mandatory `@err` handlers on `#API` calls, `#C`/`#ACT`/`#CMP` semantics, strict booleans,
/// `CANVAS` op schemas, and Taffy UI layout overflow.
pub fn check_program(program: &Program, registry: &ExtRegistry) -> DiagnosticReport {
    let mut pre_diags = Vec::new();
    let expanded = match aion_ast::expand_components(program) {
        Ok(p) => p,
        Err(diags) => {
            pre_diags = diags;
            program.clone()
        }
    };
    let mut checker = Checker::new(&expanded, registry);
    checker.diagnostics.extend(pre_diags);
    checker.run();
    collect_positional_ui_warnings(program, &mut checker.diagnostics);
    collect_orphan_ui_warnings(program, &mut checker.diagnostics);
    DiagnosticReport::from_diagnostics(checker.diagnostics)
}

/// Emits `W_POSITIONAL_UI_ARGS` deprecation warnings (with deterministic `UPSERT` patches)
/// on top-level UI nodes and `#CMP` definitions that still use legacy positional UI arguments.
fn collect_positional_ui_warnings(program: &Program, diagnostics: &mut Vec<Diagnostic>) {
    for node in &program.nodes {
        match &node.kind {
            NodeKind::Ui(ui) if aion_ast::has_positional_ui_args(ui) => {
                let Some(spec) = aion_ast::base_widget_spec(&ui.widget) else {
                    continue;
                };
                let mut canonical_code = String::new();
                aion_ast::format_flat_node(node, &mut canonical_code);
                let pos_count = ui
                    .args
                    .iter()
                    .filter(|a| !matches!(a, UiArg::Named { .. }))
                    .count();
                diagnostics.push(
                    Diagnostic::warning(
                        "W_POSITIONAL_UI_ARGS",
                        Phase::Checker,
                        format!(
                            "UI node `{}` uses deprecated positional arguments on `{}`; use canonical `key:value` properties",
                            node.id, spec.name
                        ),
                        node.span,
                    )
                    .with_node_id(node.id.as_str())
                    .with_expected(spec.canonical_syntax)
                    .with_found(format!(
                        "{pos_count} positional argument(s) on `{}`",
                        ui.widget
                    ))
                    .with_fix_hint(format!(
                        "Run `aion fmt --write` or apply `suggested_patch` to rewrite `{}` with explicit `key:value` properties ({}).",
                        node.id,
                        spec.positional_keys.join(", ")
                    ))
                    .with_suggested_patch(serde_json::json!({
                        "op": "UPSERT",
                        "code": canonical_code
                    })),
                );
            }
            NodeKind::Component(cmp) => {
                let positional_inner: Vec<&str> = cmp
                    .nodes
                    .iter()
                    .filter_map(|inner| match &inner.kind {
                        NodeKind::Ui(ui) if aion_ast::has_positional_ui_args(ui) => {
                            Some(inner.id.as_str())
                        }
                        _ => None,
                    })
                    .collect();
                if !positional_inner.is_empty() {
                    let mut canonical_code = String::new();
                    aion_ast::format_flat_node(node, &mut canonical_code);
                    diagnostics.push(
                        Diagnostic::warning(
                            "W_POSITIONAL_UI_ARGS",
                            Phase::Checker,
                            format!(
                                "component `{}` uses deprecated positional UI arguments in {}; use canonical `key:value` properties",
                                node.id,
                                positional_inner.join(", ")
                            ),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_expected("explicit key:value UI properties inside #CMP")
                        .with_found(positional_inner.join(", "))
                        .with_fix_hint(format!(
                            "Run `aion fmt --write` or apply `suggested_patch` to rewrite `{}` with canonical `key:value` properties.",
                            node.id
                        ))
                        .with_suggested_patch(serde_json::json!({
                            "op": "UPSERT",
                            "code": canonical_code
                        })),
                    );
                }
            }
            _ => {}
        }
    }
}

/// Emits `W_ORPHAN_UI_NODE` warnings (with deterministic `DEL` patches) for top-level UI nodes
/// that are never referenced by any container, `ROUTER`, or `NAV(...)` action when a `ROOT` exists.
fn collect_orphan_ui_warnings(program: &Program, diagnostics: &mut Vec<Diagnostic>) {
    let has_root = program
        .nodes
        .iter()
        .any(|n| matches!(&n.kind, NodeKind::Ui(ui) if ui.widget == "ROOT"));
    if !has_root {
        return;
    }

    fn walk_action_refs(action: &EventAction, refs: &mut HashSet<NodeId>) {
        match action {
            EventAction::Generic { name, args } if name == "NAV" => {
                if let Some(Expr {
                    kind: ExprKind::NodeRef(target),
                    ..
                }) = args.first()
                {
                    refs.insert(target.clone());
                }
            }
            EventAction::Block { actions } => {
                for s in actions {
                    walk_action_refs(s, refs);
                }
            }
            _ => {}
        }
    }

    let mut referenced: HashSet<NodeId> = HashSet::new();

    for node in &program.nodes {
        match &node.kind {
            NodeKind::Ui(ui) => {
                if let UiBody::Children(children) = &ui.body {
                    for child in children {
                        referenced.insert(child.clone());
                    }
                }
                for arg in &ui.args {
                    match arg {
                        UiArg::NodeRef(id) => {
                            referenced.insert(id.clone());
                        }
                        UiArg::Named { value, .. } => {
                            if let UiArg::NodeRef(id) = value.as_ref() {
                                referenced.insert(id.clone());
                            }
                        }
                        _ => {}
                    }
                }
                for ev in &ui.events {
                    walk_action_refs(&ev.action, &mut referenced);
                }
            }
            NodeKind::Action(act) => {
                for a in &act.actions {
                    walk_action_refs(a, &mut referenced);
                }
            }
            _ => {}
        }
    }

    for node in &program.nodes {
        if let NodeKind::Ui(ui) = &node.kind {
            if ui.widget == "ROOT" || ui.widget == "MODAL" {
                continue;
            }
            if !referenced.contains(&node.id) {
                diagnostics.push(
                    Diagnostic::warning(
                        "W_ORPHAN_UI_NODE",
                        Phase::Checker,
                        format!(
                            "UI node `{}` (`{}`) is never referenced by any container, ROUTER, or NAV action",
                            node.id, ui.widget
                        ),
                        node.span,
                    )
                    .with_node_id(node.id.as_str())
                    .with_fix_hint(format!(
                        "Attach `{}` as a child of a container (e.g. `#N_root` or a `FLEX`/`ROUTER`), or remove it if unused.",
                        node.id
                    ))
                    .with_suggested_patch(serde_json::json!({
                        "op": "DEL",
                        "id": node.id.as_str()
                    })),
                );
            }
        }
    }
}

/// Checks a parsed [`Program`] and returns `Ok(())` or a JSON-formatted error report string.
pub fn check_to_json_report(program: &Program, registry: &ExtRegistry) -> Result<(), String> {
    let report = check_program(program, registry);
    if report.ok {
        Ok(())
    } else {
        Err(report
            .to_json_pretty()
            .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"{e}\"}}")))
    }
}

struct Checker<'a> {
    program: &'a Program,
    registry: &'a ExtRegistry,
    diagnostics: Vec<Diagnostic>,
    cfg_vars: HashMap<String, AionType>,
    ext_nodes: HashMap<String, (&'a ExtNode, Option<&'a ExtManifest>, Span)>,
    srvs: HashMap<NodeId, (&'a SrvNode, Span)>,
    mws: HashMap<NodeId, (&'a MwNode, Span)>,
    models: HashMap<NodeId, (&'a ModelNode, Span)>,
    apis: HashMap<NodeId, (&'a ApiNode, Span)>,
    fns: HashMap<NodeId, (&'a FnNode, Span)>,
    jobs: HashMap<NodeId, (&'a JobNode, Span)>,
    tasks: HashMap<NodeId, (&'a TaskNode, Span)>,
    signals: HashMap<NodeId, (&'a SignalNode, Span)>,
    computed: HashMap<NodeId, (&'a ComputedNode, Span)>,
    actions: HashMap<NodeId, (&'a ActionNode, Span)>,
    uis: HashMap<NodeId, (&'a UiNode, Span)>,
    canvas_signals: HashSet<NodeId>,
}

impl<'a> Checker<'a> {
    fn new(program: &'a Program, registry: &'a ExtRegistry) -> Self {
        Self {
            program,
            registry,
            diagnostics: Vec::new(),
            cfg_vars: HashMap::new(),
            ext_nodes: HashMap::new(),
            srvs: HashMap::new(),
            mws: HashMap::new(),
            models: HashMap::new(),
            apis: HashMap::new(),
            fns: HashMap::new(),
            jobs: HashMap::new(),
            tasks: HashMap::new(),
            signals: HashMap::new(),
            computed: HashMap::new(),
            actions: HashMap::new(),
            uis: HashMap::new(),
            canvas_signals: HashSet::new(),
        }
    }

    fn run(&mut self) {
        self.collect_symbols();
        self.check_circular_ui_refs();
        self.check_circular_model_refs();
        self.check_circular_computed_refs();
        self.check_circular_action_refs();
        self.check_signals();
        self.check_computed_signals();
        self.check_actions();
        self.check_servers();
        self.check_middlewares();
        self.check_fns();
        self.check_apis();
        self.check_jobs();
        self.check_tasks();
        self.check_ui_nodes();
        self.check_canvas_signal_inits();
        self.check_ui_layout();
    }

    fn signal_or_computed_ty(&self, id: &NodeId) -> Option<&'a AionType> {
        if let Some((sig, _)) = self.signals.get(id) {
            Some(&sig.ty)
        } else if let Some((comp, _)) = self.computed.get(id) {
            Some(&comp.ty)
        } else {
            None
        }
    }

    fn collect_symbols(&mut self) {
        let mut seen_ids: HashMap<NodeId, Option<String>> = HashMap::new();

        for node in &self.program.nodes {
            if let Some(first_file) = seen_ids.get(&node.id) {
                let (msg, fix_hint) = match (first_file.as_deref(), node.source_file.as_deref()) {
                    (Some(f1), Some(f2)) if f1 != f2 => {
                        let stem = std::path::Path::new(f2)
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("mod");
                        let suggested_id = suggest_prefixed_node_id(node.id.as_str(), stem);
                        (
                            format!(
                                "duplicate node id `{}` (declared in `{f1}` and `{f2}`)",
                                node.id
                            ),
                            format!(
                                "Prefix module-local IDs in `{f2}` with `{stem}_` (e.g. `{suggested_id}`) to keep 1:1 literal traceability across `#USE` files."
                            ),
                        )
                    }
                    (_, Some(f2)) => (
                        format!("duplicate node id `{}` in `{f2}`", node.id),
                        format!(
                            "Rename or remove the duplicate declaration of `{}` in `{f2}`.",
                            node.id
                        ),
                    ),
                    _ => (
                        format!("duplicate node id `{}`", node.id),
                        format!(
                            "Rename or remove the duplicate declaration of `{}`.",
                            node.id
                        ),
                    ),
                };
                self.diagnostics.push(
                    Diagnostic::error("E_DUPLICATE_NODE", Phase::Checker, msg, node.span)
                        .with_node_id(node.id.as_str())
                        .with_fix_hint(fix_hint),
                );
                continue;
            }
            seen_ids.insert(node.id.clone(), node.source_file.clone());

            match &node.kind {
                NodeKind::Cfg(cfg) => {
                    for var in &cfg.vars {
                        self.cfg_vars.insert(var.name.clone(), var.ty.clone());
                    }
                }
                NodeKind::Ext(ext) => {
                    let manifest = self.registry.resolve(&ext.module_id, &ext.version_req);
                    if manifest.is_none() {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_EXT_NOT_FOUND",
                                Phase::Ext,
                                format!(
                                    "external module `{}@{}` (alias `{}`) was not found in registry",
                                    ext.module_id, ext.version_req, ext.alias
                                ),
                                node.span,
                            )
                            .with_node_id(node.id.as_str())
                            .with_found(ext.raw_spec.clone())
                            .with_fix_hint(format!(
                                "Register an ABI manifest for `{}@{}` or update `#EXT:{}` to an available version.",
                                ext.module_id, ext.version_req, ext.alias
                            )),
                        );
                    }
                    self.ext_nodes
                        .insert(ext.alias.clone(), (ext, manifest, node.span));
                }
                NodeKind::Use(_) => {}
                NodeKind::Srv(srv) => {
                    self.srvs.insert(node.id.clone(), (srv, node.span));
                }
                NodeKind::Mw(mw) => {
                    self.mws.insert(node.id.clone(), (mw, node.span));
                }
                NodeKind::Model(m) => {
                    self.models.insert(node.id.clone(), (m, node.span));
                }
                NodeKind::Api(api) => {
                    self.apis.insert(node.id.clone(), (api, node.span));
                }
                NodeKind::Fn(f) => {
                    self.fns.insert(node.id.clone(), (f, node.span));
                }
                NodeKind::Job(job) => {
                    self.jobs.insert(node.id.clone(), (job, node.span));
                }
                NodeKind::Task(task) => {
                    self.tasks.insert(node.id.clone(), (task, node.span));
                }
                NodeKind::Signal(sig) => {
                    self.signals.insert(node.id.clone(), (sig, node.span));
                }
                NodeKind::Computed(comp) => {
                    self.computed.insert(node.id.clone(), (comp, node.span));
                }
                NodeKind::Action(act) => {
                    self.actions.insert(node.id.clone(), (act, node.span));
                }
                NodeKind::Component(_) => {}
                NodeKind::Ui(ui) => {
                    if ui.widget == "CANVAS" {
                        if let Some(UiArg::NodeRef(sig_id)) = ui.get_arg("bind", 3) {
                            self.canvas_signals.insert(sig_id.clone());
                        }
                    }
                    self.uis.insert(node.id.clone(), (ui, node.span));
                }
            }
        }
    }

    fn check_circular_ui_refs(&mut self) {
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

    fn check_circular_model_refs(&mut self) {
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

    fn check_signals(&mut self) {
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

    fn check_circular_computed_refs(&mut self) {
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

    fn check_circular_action_refs(&mut self) {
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
                EventAction::Block { actions } => {
                    for a in actions {
                        collect_run_targets(a, out);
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

    fn check_computed_signals(&mut self) {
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

    fn check_actions(&mut self) {
        let empty_locals = HashMap::new();
        for node in &self.program.nodes {
            if let NodeKind::Action(act) = &node.kind {
                for action in &act.actions {
                    self.check_ui_event_action(
                        node.id.as_str(),
                        "action",
                        action,
                        node.span,
                        true,
                        &empty_locals,
                    );
                }
            }
        }
    }

    fn action_contains_api_call(&self, action: &EventAction, visited: &mut HashSet<NodeId>) -> bool {
        match action {
            EventAction::Call { .. } => true,
            EventAction::Block { actions } => actions
                .iter()
                .any(|a| self.action_contains_api_call(a, visited)),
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

    fn check_canvas_signal_inits(&mut self) {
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

    fn validate_canvas_cmd_expr(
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

    fn check_std_arity(&mut self, node_id: &str, fname: &str, args: &[Expr], span: Span) {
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

    fn check_std_arg_type(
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

    fn validate_collection_list_arg(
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

    fn validate_collection_field_arg(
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
                    AionType::I32 | AionType::F64 | AionType::Any | AionType::Unknown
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

    fn validate_collection_match_arg(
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
    fn check_expr_compatible(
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
                    if !provided.contains(fdef.name.as_str()) {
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

    fn check_middlewares(&mut self) {
        for node in &self.program.nodes {
            if let NodeKind::Mw(mw) = &node.kind {
                let mut locals = HashMap::new();
                let mut mut_locals = HashSet::new();
                locals.insert(mw.ctx_param.clone(), AionType::Named("__ctx__".to_string()));
                for stmt in &mw.body {
                    self.check_stmt(node.id.as_str(), stmt, &mut locals, &mut mut_locals, None, false, None);
                }
                let has_flow = Self::stmts_always_terminate_mw(&mw.body);
                if !has_flow {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_MW_MISSING_FLOW",
                            Phase::Checker,
                            format!(
                                "middleware `{}` must terminate with `-> NEXT` or `-> ERR(...)` on all control-flow paths",
                                node.id
                            ),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_expected("-> NEXT | -> ERR(status, msg)")
                        .with_fix_hint(format!(
                            "Ensure every path (including `if`/`else` branches) in `{}` ends with `-> NEXT` or `-> ERR(status, msg)`.",
                            node.id
                        )),
                    );
                }
            }
        }
    }

    fn stmts_always_terminate_mw(stmts: &[Stmt]) -> bool {
        for stmt in stmts {
            match stmt {
                Stmt::Expr {
                    flow: Some(FlowControl::Next | FlowControl::Err(_)),
                    ..
                } => return true,
                Stmt::If {
                    then_body,
                    else_body: Some(else_stmts),
                    ..
                } => {
                    if Self::stmts_always_terminate_mw(then_body)
                        && Self::stmts_always_terminate_mw(else_stmts)
                    {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    fn check_apis(&mut self) {
        let mut seen_routes: HashMap<(String, String, String), String> = HashMap::new();
        for node in &self.program.nodes {
            if let NodeKind::Api(api) = &node.kind {
                let route_key = (
                    api.srv_ref.to_string(),
                    format!("{:?}", api.method),
                    api.path.trim_end_matches('/').to_string(),
                );
                if let Some(prev_id) = seen_routes.get(&route_key) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_DUPLICATE_ROUTE",
                            Phase::Checker,
                            format!(
                                "endpoint `{}` duplicates route {:?} `{}` on `{}` (already defined by `{prev_id}`)",
                                node.id, api.method, api.path, api.srv_ref
                            ),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_found(format!("{:?} {}", api.method, api.path))
                        .with_fix_hint(format!(
                            "Use a distinct HTTP method or route path on `{}`, or merge with `{prev_id}`.",
                            api.srv_ref
                        )),
                    );
                } else {
                    seen_routes.insert(route_key, node.id.to_string());
                }

                if !self.srvs.contains_key(&api.srv_ref) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_NODE",
                            Phase::Checker,
                            format!(
                                "endpoint `{}` references undefined server `{}`",
                                node.id, api.srv_ref
                            ),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_fix_hint(format!("Declare `{}` (e.g. `{}:HTTP[port:8080]`).", api.srv_ref, api.srv_ref)),
                    );
                }

                for mw_id in &api.middlewares {
                    if !self.mws.contains_key(mw_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!(
                                    "endpoint `{}` references undefined middleware `{}`",
                                    node.id, mw_id
                                ),
                                node.span,
                            )
                            .with_node_id(node.id.as_str())
                            .with_fix_hint(format!("Declare middleware `{mw_id}` or remove it from `{}`.", node.id)),
                        );
                    }
                }

                if let Some(ApiOutput::ModelRef(model_id)) = &api.output {
                    if !self.models.contains_key(model_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!(
                                    "endpoint `{}` OUT references undefined model `{}`",
                                    node.id, model_id
                                ),
                                node.span,
                            )
                            .with_node_id(node.id.as_str())
                            .with_fix_hint(format!("Declare model `{model_id}` before referencing it in `OUT{{{model_id}}}`.")),
                        );
                    }
                }

                let mut locals = HashMap::new();
                let mut mut_locals = HashSet::new();
                locals.insert("ctx".to_string(), AionType::Named("__ctx__".to_string()));
                locals.insert("in".to_string(), AionType::Named("__api_in__".to_string()));
                for stmt in &api.body {
                    self.check_stmt(node.id.as_str(), stmt, &mut locals, &mut mut_locals, Some(api), false, None);
                }
            }
        }
    }

    fn check_fns(&mut self) {
        for node in &self.program.nodes {
            if let NodeKind::Fn(f) = &node.kind {
                let mut locals = HashMap::new();
                let mut mut_locals = HashSet::new();
                locals.insert("ctx".to_string(), AionType::Named("__ctx__".to_string()));
                for p in &f.params {
                    locals.insert(p.name.clone(), p.ty.clone());
                }
                let expected_ret = if f.ret_ty == AionType::Void {
                    None
                } else {
                    Some(&f.ret_ty)
                };
                for stmt in &f.body {
                    self.check_stmt(
                        node.id.as_str(),
                        stmt,
                        &mut locals,
                        &mut mut_locals,
                        None,
                        false,
                        expected_ret,
                    );
                }
                if f.ret_ty != AionType::Void && !Self::stmts_always_return(&f.body) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_FN_MISSING_RETURN",
                            Phase::Checker,
                            format!(
                                "function `{}` declares return type `{}` but does not return via `-> RET` on all paths",
                                node.id, f.ret_ty
                            ),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_expected(format!("<{}> -> RET", f.ret_ty))
                        .with_fix_hint(format!(
                            "Ensure every control-flow path in `{}` ends with `<expr> -> RET`.",
                            node.id
                        )),
                    );
                }
            }
        }
    }

    fn stmts_always_return(stmts: &[Stmt]) -> bool {
        for stmt in stmts {
            match stmt {
                Stmt::Expr {
                    flow: Some(FlowControl::Ret | FlowControl::Err(_)),
                    ..
                } => return true,
                Stmt::If {
                    then_body,
                    else_body: Some(else_stmts),
                    ..
                } => {
                    if Self::stmts_always_return(then_body) && Self::stmts_always_return(else_stmts)
                    {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    fn check_servers(&mut self) {
        for node in &self.program.nodes {
            if let NodeKind::Srv(srv) = &node.kind {
                if srv.protocol.eq_ignore_ascii_case("REMOTE") {
                    let mut has_url = false;
                    for prop in &srv.props {
                        match prop.key.as_str() {
                            "url" => match &prop.value {
                                PropValue::Str(u)
                                    if u.starts_with("http://") || u.starts_with("https://") =>
                                {
                                    has_url = true;
                                }
                                _ => {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_PROP",
                                            Phase::Checker,
                                            format!(
                                                "remote server `{}` `url` must be an http:// or https:// string",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("http(s)://... string")
                                        .with_fix_hint("Use e.g. url:\"https://api.example.com\""),
                                    );
                                }
                            },
                            "auth" => match &prop.value {
                                PropValue::Str(_) => {}
                                PropValue::Ident(sig) if sig.starts_with("#S") => {
                                    let sig_id = NodeId::new(sig.clone());
                                    if !self.signals.contains_key(&sig_id)
                                        && !self.computed.contains_key(&sig_id)
                                    {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_UNKNOWN_NODE",
                                                Phase::Checker,
                                                format!(
                                                    "remote server `{}` `auth` references undefined signal `{sig}`",
                                                    node.id
                                                ),
                                                prop.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_fix_hint(format!("Declare `{sig}:str = \"\"` before referencing it in `auth:{sig}`.")),
                                        );
                                    }
                                }
                                _ => {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_PROP",
                                            Phase::Checker,
                                            format!(
                                                "remote server `{}` `auth` must be a signal (`#S_token`) or header string",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("#S_<id> | string")
                                        .with_fix_hint("Use e.g. auth:#S_token or auth:\"Bearer {#S_token}\""),
                                    );
                                }
                            },
                            other => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!("remote server `{}` has unknown property `{other}`", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("url, auth")
                                    .with_found(other.to_string()),
                                );
                            }
                        }
                    }
                    if !has_url {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_MISSING_PROP",
                                Phase::Checker,
                                format!("remote server `{}` requires a `url` property", node.id),
                                node.span,
                            )
                            .with_node_id(node.id.as_str())
                            .with_expected("url:\"https://...\"")
                            .with_fix_hint(format!(
                                "Add `url:\"https://api.example.com\"` to `{}:REMOTE[...]`.",
                                node.id
                            )),
                        );
                    }
                    continue;
                }

                for prop in &srv.props {
                    match prop.key.as_str() {
                        "port" => match prop.value {
                            PropValue::Int(p) if (1..=65535).contains(&p) => {}
                            _ => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!("server `{}` `port` must be an integer between 1 and 65535", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("integer 1..=65535")
                                    .with_fix_hint("Use e.g. port:8080"),
                                );
                            }
                        },
                        "proto" => {
                            if !matches!(prop.value, PropValue::Bool(_)) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!("server `{}` `proto` must be `on` or `off`", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("on | off")
                                    .with_fix_hint("Use proto:on or proto:off"),
                                );
                            }
                        }
                        "mode" => {
                            let val = match &prop.value {
                                PropValue::Str(s) | PropValue::Ident(s) => s.as_str(),
                                _ => "",
                            };
                            if !matches!(val, "debug" | "prod" | "release") {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!("server `{}` has invalid `mode` `{val}`", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("debug | prod")
                                    .with_found(val.to_string())
                                    .with_fix_hint("Use mode:debug (request logs on) or mode:prod (silent in production)"),
                                );
                            }
                        }
                        other => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_INVALID_PROP",
                                    Phase::Checker,
                                    format!("server `{}` has unknown property `{other}`", node.id),
                                    prop.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("port, proto, mode")
                                .with_found(other.to_string()),
                            );
                        }
                    }
                }
            }
        }
    }

    fn check_jobs(&mut self) {
        let defined_jobs: HashSet<&str> = self
            .program
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                NodeKind::Job(_) => Some(n.id.as_str()),
                _ => None,
            })
            .collect();

        for node in &self.program.nodes {
            if let NodeKind::Job(job) = &node.kind {
                let kind_upper = job.kind.to_ascii_uppercase();
                let mut has_schedule = false;
                let mut has_interval = false;
                for prop in &job.props {
                    match prop.key.as_str() {
                        "schedule" => {
                            has_schedule = true;
                            if let PropValue::Str(s) = &prop.value {
                                let parts: Vec<&str> = s.split_whitespace().collect();
                                if parts.len() != 5 && parts.len() != 6 {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_CRON",
                                            Phase::Checker,
                                            format!(
                                                "job `{}` has invalid cron schedule `{s}` (expected 5 or 6 whitespace-separated fields)",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("5-field or 6-field cron expression, e.g. \"30 12 */2 * *\"")
                                        .with_found(s.clone()),
                                    );
                                }
                            } else {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_CRON",
                                        Phase::Checker,
                                        format!("job `{}` `schedule` must be a string literal", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str()),
                                );
                            }
                        }
                        "interval" => {
                            has_interval = true;
                            if let PropValue::Str(s) = &prop.value {
                                if !is_valid_duration_str(s) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_DURATION",
                                            Phase::Checker,
                                            format!(
                                                "job `{}` has invalid interval `{s}` (expected e.g. \"30s\", \"15m\", \"12h\", \"1d\")",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("<positive_int>(ms|s|m|h|d)")
                                        .with_found(s.clone()),
                                    );
                                }
                            } else {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_DURATION",
                                        Phase::Checker,
                                        format!("job `{}` `interval` must be a string literal", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str()),
                                );
                            }
                        }
                        "overlap" => {
                            let val = match &prop.value {
                                PropValue::Str(s) | PropValue::Ident(s) => s.as_str(),
                                _ => "",
                            };
                            if !matches!(val, "skip" | "cancel_prev" | "allow") {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!(
                                            "job `{}` has invalid `overlap` policy `{val}`",
                                            node.id
                                        ),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("skip | cancel_prev | allow")
                                    .with_found(val.to_string()),
                                );
                            }
                        }
                        "cancels" => {
                            let raw = match &prop.value {
                                PropValue::Str(s) | PropValue::Ident(s) => s.as_str(),
                                _ => "",
                            };
                            let targets: Vec<&str> = raw
                                .split(',')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .collect();
                            if targets.is_empty() {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!("job `{}` `cancels` must reference at least one `#JOB` id", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("#JOB_<id> or comma-separated \"#JOB_a,#JOB_b\"")
                                    .with_found(raw.to_string())
                                    .with_fix_hint("Specify an existing #JOB id, e.g. cancels:#JOB_inv"),
                                );
                            }
                            for target in targets {
                                if target == node.id.as_str() {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_PROP",
                                            Phase::Checker,
                                            format!(
                                                "job `{}` cannot reference itself in `cancels` (use `overlap:cancel_prev` instead)",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("another #JOB id")
                                        .with_found(target.to_string())
                                        .with_fix_hint("Use overlap:cancel_prev for self-cancellation, or reference a different #JOB id"),
                                    );
                                } else if !defined_jobs.contains(target) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_UNDEF_REF",
                                            Phase::Checker,
                                            format!(
                                                "job `{}` `cancels` references unknown `#JOB` `{target}`",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("defined #JOB id")
                                        .with_found(target.to_string())
                                        .with_fix_hint("Define the target #JOB node or fix the referenced ID"),
                                    );
                                }
                            }
                        }
                        other => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_INVALID_PROP",
                                    Phase::Checker,
                                    format!("job `{}` has unknown property `{other}`", node.id),
                                    prop.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("schedule, interval, overlap, cancels")
                                .with_found(other.to_string()),
                            );
                        }
                    }
                }
                match kind_upper.as_str() {
                    "CRON" if !has_schedule => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_INVALID_CRON",
                                Phase::Checker,
                                format!("CRON job `{}` requires `schedule:\"...\"` property", node.id),
                                node.span,
                            )
                            .with_node_id(node.id.as_str()),
                        );
                    }
                    "EVERY" if !has_interval => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_INVALID_DURATION",
                                Phase::Checker,
                                format!("EVERY job `{}` requires `interval:\"...\"` property", node.id),
                                node.span,
                            )
                            .with_node_id(node.id.as_str()),
                        );
                    }
                    "CRON" | "EVERY" => {}
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_INVALID_PROP",
                                Phase::Checker,
                                format!("job `{}` has unknown kind `{other}` (expected CRON or EVERY)", node.id),
                                node.span,
                            )
                            .with_node_id(node.id.as_str())
                            .with_expected("CRON | EVERY")
                            .with_found(other.to_string()),
                        );
                    }
                }
                let mut locals = HashMap::new();
                let mut mut_locals = HashSet::new();
                locals.insert("ctx".to_string(), AionType::Named("__ctx__".to_string()));
                for stmt in &job.body {
                    self.check_stmt(node.id.as_str(), stmt, &mut locals, &mut mut_locals, None, false, None);
                }
            }
        }
    }

    fn check_tasks(&mut self) {
        let mut seen_flags: HashSet<String> = HashSet::new();
        for node in &self.program.nodes {
            if let NodeKind::Task(task) = &node.kind {
                if !task.kind.eq_ignore_ascii_case("CLI") {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_INVALID_PROP",
                            Phase::Checker,
                            format!("task `{}` has unknown kind `{}` (expected CLI)", node.id, task.kind),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_expected("CLI")
                        .with_found(task.kind.clone()),
                    );
                }
                let mut has_flag = false;
                for prop in &task.props {
                    match prop.key.as_str() {
                        "flag" => {
                            has_flag = true;
                            if let PropValue::Str(flag) = &prop.value {
                                if !flag.starts_with("--") || flag.len() < 3 {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_PROP",
                                            Phase::Checker,
                                            format!("task `{}` flag `{flag}` must start with `--`", node.id),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("\"--<flag-name>\"")
                                        .with_found(flag.clone()),
                                    );
                                } else if !seen_flags.insert(flag.clone()) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_DUPLICATE_NODE",
                                            Phase::Checker,
                                            format!("duplicate CLI flag `{flag}` declared on `{}`", node.id),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str()),
                                    );
                                }
                            }
                        }
                        "desc" => {}
                        other => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_INVALID_PROP",
                                    Phase::Checker,
                                    format!("task `{}` has unknown property `{other}`", node.id),
                                    prop.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("flag, desc")
                                .with_found(other.to_string()),
                            );
                        }
                    }
                }
                if !has_flag {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_INVALID_PROP",
                            Phase::Checker,
                            format!("CLI task `{}` requires `flag:\"--...\"` property", node.id),
                            node.span,
                        )
                        .with_node_id(node.id.as_str()),
                    );
                }
                let mut locals = HashMap::new();
                let mut mut_locals = HashSet::new();
                locals.insert("ctx".to_string(), AionType::Named("__ctx__".to_string()));
                for stmt in &task.body {
                    self.check_stmt(node.id.as_str(), stmt, &mut locals, &mut mut_locals, None, false, None);
                }
            }
        }
    }

    fn collect_list_item_scopes(&mut self) -> HashMap<NodeId, AionType> {
        let mut item_scopes: HashMap<NodeId, AionType> = HashMap::new();

        fn propagate(
            id: &NodeId,
            elem_ty: &AionType,
            uis: &HashMap<NodeId, (&UiNode, Span)>,
            out: &mut HashMap<NodeId, AionType>,
            visited: &mut HashSet<NodeId>,
        ) {
            if !visited.insert(id.clone()) {
                return;
            }
            out.insert(id.clone(), elem_ty.clone());
            if let Some((ui, _)) = uis.get(id) {
                // Stop if nested LIST defines its own data source
                let own_list_sig = ui.widget == "LIST"
                    && ui
                        .all_arg_values()
                        .into_iter()
                        .any(|a| matches!(a, UiArg::NodeRef(r) if r.prefix() == Some(NodePrefix::Signal)));
                if !own_list_sig {
                    if let UiBody::Children(children) = &ui.body {
                        for ch in children {
                            propagate(ch, elem_ty, uis, out, visited);
                        }
                    }
                }
            }
        }

        let list_bindings: Vec<(NodeId, Span, NodeId, Vec<NodeId>)> = self
            .program
            .nodes
            .iter()
            .filter_map(|n| {
                let NodeKind::Ui(ui) = &n.kind else {
                    return None;
                };
                if ui.widget != "LIST" {
                    return None;
                }
                let sig_id = ui.all_arg_values().into_iter().find_map(|a| match a {
                    UiArg::NodeRef(id) => Some(id.clone()),
                    _ => None,
                })?;
                let children = match &ui.body {
                    UiBody::Children(ch) => ch.clone(),
                    _ => Vec::new(),
                };
                Some((n.id.clone(), n.span, sig_id, children))
            })
            .collect();

        for (list_id, span, sig_id, children) in list_bindings {
            match self.signal_or_computed_ty(&sig_id) {
                Some(AionType::List(elem_ty)) => {
                    let mut visited = HashSet::new();
                    for ch in &children {
                        propagate(ch, elem_ty, &self.uis, &mut item_scopes, &mut visited);
                    }
                }
                Some(other) => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!(
                                "dynamic `LIST` `{list_id}` requires a `list<T>` signal, but `{sig_id}` has type `{other}`"
                            ),
                            span,
                        )
                        .with_node_id(list_id.as_str())
                        .with_expected("list<T>")
                        .with_found(other.to_string()),
                    );
                }
                None => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_NODE",
                            Phase::Checker,
                            format!(
                                "dynamic `LIST` `{list_id}` references undefined signal `{sig_id}`"
                            ),
                            span,
                        )
                        .with_node_id(list_id.as_str())
                        .with_fix_hint(format!(
                            "Declare `{sig_id}:list<#M0>=[]` before referencing it in `{list_id}`."
                        )),
                    );
                }
            }
        }

        item_scopes
    }

    fn check_item_template_interpolations(
        &mut self,
        node_id: &NodeId,
        template: &str,
        item_ty: Option<&AionType>,
        span: Span,
    ) {
        let mut rest = template;
        while let Some(open) = rest.find("{item") {
            let after = &rest[open + 1..];
            let Some(close) = after.find('}') else {
                break;
            };
            let expr_str = after[..close].trim();
            rest = &after[close + 1..];

            if expr_str != "item" && !expr_str.starts_with("item.") {
                continue;
            }
            let Some(elem_ty) = item_ty else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_UNKNOWN_IDENT",
                        Phase::Checker,
                        format!(
                            "UI node `{node_id}` uses `{{{expr_str}}}` outside of a dynamic `LIST[dir:col, gap:8, bind:#S_list]`"
                        ),
                        span,
                    )
                    .with_node_id(node_id.as_str())
                    .with_fix_hint(
                        "Place this node inside a `LIST[dir:col, gap:8, bind:#S_items]{...}` bound to a `list<T>` signal.",
                    ),
                );
                continue;
            };

            if let Some(field) = expr_str.strip_prefix("item.") {
                if let AionType::ModelRef(model_id) = elem_ty {
                    if let Some((model, _)) = self.models.get(model_id) {
                        if !model.fields.iter().any(|f| f.name == field) {
                            let known: Vec<&str> =
                                model.fields.iter().map(|f| f.name.as_str()).collect();
                            let suggestion = closest_match(field, &known, 2);
                            let hint = match suggestion {
                                Some(s) => format!(
                                    "Did you mean `{{item.{s}}}`? Available fields on `{}`: {}.",
                                    model.name,
                                    known.join(", ")
                                ),
                                None => format!(
                                    "Available fields on `{}`: {}.",
                                    model.name,
                                    known.join(", ")
                                ),
                            };
                            let mut diag = Diagnostic::error(
                                "E_UNKNOWN_FIELD",
                                Phase::Checker,
                                format!(
                                    "UI template `{{item.{field}}}` in `{node_id}` references unknown field `{field}` on `{}` ({model_id})",
                                    model.name
                                ),
                                span,
                            )
                            .with_node_id(node_id.as_str())
                            .with_expected(known.join(", "))
                            .with_found(field.to_string())
                            .with_fix_hint(hint);
                            if let Some(suggested_field) = suggestion {
                                if let Some(orig_node) = self.program.get(node_id) {
                                    let mut fixed_node = orig_node.clone();
                                    if let NodeKind::Ui(ref mut fixed_ui) = fixed_node.kind {
                                        if let UiBody::Text {
                                            template: ref mut txt,
                                            ..
                                        } = fixed_ui.body
                                        {
                                            *txt = txt.replace(
                                                &format!("{{item.{field}}}"),
                                                &format!("{{item.{suggested_field}}}"),
                                            );
                                        }
                                    }
                                    let mut fixed_code = String::new();
                                    aion_ast::format_flat_node(&fixed_node, &mut fixed_code);
                                    diag = diag.with_suggested_patch(serde_json::json!({
                                        "op": "UPSERT",
                                        "code": fixed_code.trim()
                                    }));
                                }
                            }
                            self.diagnostics.push(diag);
                        }
                    }
                }
            }
        }
    }

    fn check_ui_nodes(&mut self) {
        let item_scopes = self.collect_list_item_scopes();

        for node in &self.program.nodes {
            if let NodeKind::Ui(ui) = &node.kind {
                let mut ui_locals: HashMap<String, AionType> = HashMap::new();
                if let Some(elem_ty) = item_scopes.get(&node.id) {
                    ui_locals.insert("item".to_string(), elem_ty.clone());
                    ui_locals.insert("index".to_string(), AionType::I32);
                } else if ui.widget == "CANVAS" {
                    ui_locals.insert(
                        "item".to_string(),
                        AionType::Map(Box::new(AionType::Str), Box::new(AionType::F64)),
                    );
                }

                match &ui.body {
                    UiBody::Children(children) => {
                        for child in children {
                            if !self.uis.contains_key(child) {
                                let msg = if self.program.get(child).is_some() {
                                    format!(
                                        "UI node `{}` child `{child}` is not a `#N` UI node",
                                        node.id
                                    )
                                } else {
                                    format!(
                                        "UI node `{}` references undefined child node `{child}`",
                                        node.id
                                    )
                                };
                                self.diagnostics.push(
                                    Diagnostic::error("E_UNKNOWN_NODE", Phase::Checker, msg, node.span)
                                        .with_node_id(node.id.as_str())
                                        .with_fix_hint(format!(
                                            "Declare `{child}` as a `#N` node or remove it from `{}`.",
                                            node.id
                                        )),
                                );
                            }
                        }
                    }
                    UiBody::Text {
                        template,
                        interpolations,
                    } => {
                        for sig_id in interpolations {
                            if self.signal_or_computed_ty(sig_id).is_none() {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNKNOWN_NODE",
                                        Phase::Checker,
                                        format!(
                                            "UI node `{}` text interpolation references undefined signal `{sig_id}`",
                                            node.id
                                        ),
                                        node.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_fix_hint(format!(
                                        "Declare signal `{sig_id}` (e.g. `{sig_id}:str=\"\"`) or computed signal `{sig_id}:str=...`."
                                    )),
                                );
                            }
                        }
                        self.check_item_template_interpolations(
                            &node.id,
                            template,
                            item_scopes.get(&node.id),
                            node.span,
                        );
                    }
                    UiBody::Empty | UiBody::Options(_) => {}
                }

                // Validate widget is either one of the 16 frozen base primitives or a declared #EXT widget (`alias.Widget`).
                let mut ext_widget_ctx: Option<(&str, &aion_ext::ExtWidgetSpec)> = None;
                if let Some((alias, widget_name)) = ui.widget.split_once('.') {
                    match self.ext_nodes.get(alias).copied() {
                        Some((_, Some(manifest), _)) => {
                            if let Some(wspec) = manifest.widgets.get(widget_name) {
                                ext_widget_ctx = Some((alias, wspec));
                                let min_args = wspec.args.iter().filter(|a| !a.opt).count();
                                let max_args = wspec.args.len();
                                if ui.args.len() < min_args || ui.args.len() > max_args {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_EXT_ARG_COUNT",
                                            Phase::Ext,
                                            format!(
                                                "external widget `{alias}.{widget_name}` in `{}` expects {min_args}..={max_args} args, found {}",
                                                node.id, ui.args.len()
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str()),
                                    );
                                }
                                let allowed_keys: Vec<&str> =
                                    wspec.args.iter().map(|a| a.n.as_str()).collect();
                                for arg in &ui.args {
                                    match arg {
                                        UiArg::Named { key, value } => {
                                            if !allowed_keys.contains(&key.as_str()) {
                                                self.diagnostics.push(
                                                    Diagnostic::error(
                                                        "E_UNKNOWN_UI_PROP",
                                                        Phase::Ext,
                                                        format!(
                                                            "unknown property `{key}` on external widget `{alias}.{widget_name}` in `{}`",
                                                            node.id
                                                        ),
                                                        node.span,
                                                    )
                                                    .with_node_id(node.id.as_str())
                                                    .with_expected(allowed_keys.join(", "))
                                                    .with_found(key.clone())
                                                    .with_fix_hint(format!(
                                                        "Use a supported property on `{alias}.{widget_name}`: {}.",
                                                        allowed_keys.join(", ")
                                                    )),
                                                );
                                            }
                                            if let UiArg::NodeRef(sig_id) = value.as_ref() {
                                                if self.signal_or_computed_ty(sig_id).is_none() {
                                                    self.diagnostics.push(
                                                        Diagnostic::error(
                                                            "E_UNKNOWN_NODE",
                                                            Phase::Checker,
                                                            format!(
                                                                "external widget `{}` ({alias}.{widget_name}) binds property `{key}` to undefined signal `{sig_id}`",
                                                                node.id
                                                            ),
                                                            node.span,
                                                        )
                                                        .with_node_id(node.id.as_str())
                                                        .with_fix_hint(format!(
                                                            "Declare signal `{sig_id}` before binding it to `{}`.",
                                                            node.id
                                                        )),
                                                    );
                                                }
                                            }
                                        }
                                        UiArg::NodeRef(sig_id) => {
                                            if self.signal_or_computed_ty(sig_id).is_none() {
                                                self.diagnostics.push(
                                                    Diagnostic::error(
                                                        "E_UNKNOWN_NODE",
                                                        Phase::Checker,
                                                        format!(
                                                            "external widget `{}` ({alias}.{widget_name}) binds to undefined signal `{sig_id}`",
                                                            node.id
                                                        ),
                                                        node.span,
                                                    )
                                                    .with_node_id(node.id.as_str())
                                                    .with_fix_hint(format!(
                                                        "Declare signal `{sig_id}` before binding it to `{}`.",
                                                        node.id
                                                    )),
                                                );
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            } else {
                                let known: Vec<&str> = manifest.widgets.keys().map(String::as_str).collect();
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_EXT_WIDGET_NOT_FOUND",
                                        Phase::Ext,
                                        format!(
                                            "widget `{widget_name}` does not exist on external module `{}@{}` (alias `{alias}`)",
                                            manifest.id, manifest.ver
                                        ),
                                        node.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected(known.join(", "))
                                    .with_found(ui.widget.clone())
                                    .with_fix_hint(format!(
                                        "Use a widget declared in `{}` manifest ({}) or compose from the 16 base primitives.",
                                        manifest.id, known.join(", ")
                                    )),
                                );
                            }
                        }
                        Some((_, None, _)) => {}
                        None => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_EXT",
                                    Phase::Ext,
                                    format!("UI node `{}` references undeclared `#EXT` alias `{alias}`", node.id),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_fix_hint(format!("Declare `#EXT:{alias} = \"org/pkg@1.0\"` at the top of the file.")),
                            );
                        }
                    }
                } else if !aion_ast::is_base_widget(&ui.widget) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_WIDGET",
                            Phase::Checker,
                            format!(
                                "unknown widget `{}` in `{}` (not one of the 16 base primitives)",
                                ui.widget, node.id
                            ),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_expected("ROOT, FLEX, LIST, ROUTER, MODAL, NAV, BTN, INP, SEL, SW, TXT, IMG, ICON, PROG, RING, CANVAS, or alias.ExtWidget")
                        .with_found(ui.widget.clone())
                        .with_fix_hint("Use one of the 16 base primitives, import a pure-AION library with `#USE`, or declare a native `#EXT` widget."),
                    );
                } else if let Some(wspec) = aion_ast::base_widget_spec(&ui.widget) {
                    // Validate named key:value property names against the canonical spec.
                    for arg in &ui.args {
                        if let UiArg::Named { key, value } = arg {
                            if key == "visible" {
                                match value.as_ref() {
                                    UiArg::Bool(_) => {}
                                    UiArg::NodeRef(sig_id) => {
                                        if let Some(ty) = self.signal_or_computed_ty(sig_id) {
                                            if *ty != AionType::Bool
                                                && *ty != AionType::Any
                                                && *ty != AionType::Unknown
                                            {
                                                self.diagnostics.push(
                                                    Diagnostic::error(
                                                        "E_TYPE_MISMATCH",
                                                        Phase::Checker,
                                                        format!(
                                                            "UI node `{}` `visible` requires a `bool` signal, found `{}` (`{ty}`)",
                                                            node.id, sig_id
                                                        ),
                                                        node.span,
                                                    )
                                                    .with_node_id(node.id.as_str())
                                                    .with_expected("bool")
                                                    .with_found(ty.to_string())
                                                    .with_fix_hint(format!(
                                                        "Bind `visible` to a `bool` signal (e.g. `#S_show:bool = true` or `#C_show:bool = ...`)."
                                                    )),
                                                );
                                            }
                                        } else {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_UNKNOWN_NODE",
                                                    Phase::Checker,
                                                    format!(
                                                        "UI node `{}` `visible` references undefined signal `{}`",
                                                        node.id, sig_id
                                                    ),
                                                    node.span,
                                                )
                                                .with_node_id(node.id.as_str())
                                                .with_fix_hint(format!("Declare `{sig_id}:bool = true` before using it in `visible:{sig_id}`.")),
                                            );
                                        }
                                    }
                                    _ => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "UI node `{}` `visible` must be `bool` or `#S_bool` / `#C_bool`",
                                                    node.id
                                                ),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_expected("bool | #S_<id>:bool | #C_<id>:bool"),
                                        );
                                    }
                                }
                                continue;
                            }
                            let valid = wspec.positional_keys.contains(&key.as_str())
                                || wspec.extra_keys.contains(&key.as_str());
                            if !valid {
                                let mut allowed: Vec<&str> = wspec.positional_keys.to_vec();
                                allowed.extend_from_slice(wspec.extra_keys);
                                let suggestion = canonical_ui_prop_alias(key)
                                    .filter(|alias| allowed.contains(alias))
                                    .or_else(|| closest_match(key, &allowed, 2));
                                let hint = match suggestion {
                                    Some(s) => format!(
                                        "Did you mean `{s}`? Supported properties on `{}`: {}.",
                                        wspec.name,
                                        allowed.join(", ")
                                    ),
                                    None => format!(
                                        "Use a supported property on `{}`: {}.",
                                        wspec.name,
                                        allowed.join(", ")
                                    ),
                                };
                                let mut diag = Diagnostic::error(
                                    "E_UNKNOWN_UI_PROP",
                                    Phase::Checker,
                                    format!(
                                        "unknown property `{key}` on `{}` widget `{}`",
                                        wspec.name, node.id
                                    ),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected(allowed.join(", "))
                                .with_found(key.clone())
                                .with_fix_hint(hint);
                                if let Some(suggested_key) = suggestion {
                                    let mut fixed_node = node.clone();
                                    if let NodeKind::Ui(ref mut fixed_ui) = fixed_node.kind {
                                        for a in &mut fixed_ui.args {
                                            if let UiArg::Named { key: k, .. } = a {
                                                if k == key {
                                                    *k = suggested_key.to_string();
                                                }
                                            }
                                        }
                                    }
                                    let mut fixed_code = String::new();
                                    aion_ast::format_flat_node(&fixed_node, &mut fixed_code);
                                    diag = diag.with_suggested_patch(serde_json::json!({
                                        "op": "UPSERT",
                                        "code": fixed_code.trim()
                                    }));
                                }
                                self.diagnostics.push(diag);
                            } else if key == "shadow" {
                                let sval = match value.as_ref() {
                                    UiArg::Ident(s) | UiArg::Str(s) => Some(s.as_str()),
                                    _ => None,
                                };
                                if !matches!(sval, Some("none" | "sm" | "md" | "lg")) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "invalid `shadow` value on `{}`: expected one of none, sm, md, lg",
                                                node.id
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("none | sm | md | lg")
                                        .with_found(format!("{value:?}"))
                                        .with_fix_hint("Use `shadow:none`, `shadow:sm`, `shadow:md`, or `shadow:lg`."),
                                    );
                                }
                            }
                        }
                    }
                }

                if ui.widget == "ICON" {
                    if let UiBody::Text { template, .. } = &ui.body {
                        if !template.contains('{') {
                            let icon_ref = template.trim();
                            if let Some((alias, icon_name)) = icon_ref.split_once(':') {
                                match self.ext_nodes.get(alias) {
                                    Some((_, Some(manifest), _)) => {
                                        if !manifest.icons.contains_key(icon_name) {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_UNKNOWN_ICON",
                                                    Phase::Ext,
                                                    format!(
                                                        "icon `{icon_name}` is not exported by `#EXT:{alias}` ({})",
                                                        manifest.id
                                                    ),
                                                    node.span,
                                                )
                                                .with_node_id(node.id.as_str())
                                                .with_found(icon_ref.to_string())
                                                .with_fix_hint(format!(
                                                    "Add `{icon_name}` to `icons` in `{}` or use an available icon.",
                                                    manifest.id
                                                )),
                                            );
                                        }
                                    }
                                    Some((_, None, _)) => {}
                                    None => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_UNKNOWN_EXT",
                                                Phase::Ext,
                                                format!(
                                                    "ICON `{}` references undeclared `#EXT` icon pack alias `{alias}`",
                                                    node.id
                                                ),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_fix_hint(format!(
                                                "Declare `#EXT:{alias} = \"org/icons@1.0\"` at the top of the file."
                                            )),
                                        );
                                    }
                                }
                            } else if !icon_ref.is_empty() && !aion_ext::is_std_icon(icon_ref) {
                                let std_map = aion_ext::std_icons();
                                let std_names: Vec<&str> = std_map.keys().copied().collect();
                                let suggestion = std_icon_alias(icon_ref)
                                    .filter(|a| aion_ext::is_std_icon(a))
                                    .or_else(|| closest_match(icon_ref, &std_names, 2));
                                let hint = match suggestion {
                                    Some(s) => format!(
                                        "Did you mean `\"{s}\"`? Use a standard icon from `aion/std` or an external pack `\"alias:name\"`."
                                    ),
                                    None => "Use a standard icon from `aion/std` (e.g. `home`, `add`, `edit`, `trash`, `play`, `settings`) or an external pack `\"alias:name\"`.".to_string(),
                                };
                                let mut diag = Diagnostic::error(
                                    "E_UNKNOWN_ICON",
                                    Phase::Checker,
                                    format!(
                                        "unknown built-in icon `{icon_ref}` in `{}`",
                                        node.id
                                    ),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_found(icon_ref.to_string())
                                .with_fix_hint(hint);
                                if let Some(suggested_icon) = suggestion {
                                    let mut fixed_node = node.clone();
                                    if let NodeKind::Ui(ref mut fixed_ui) = fixed_node.kind {
                                        fixed_ui.body = UiBody::Text {
                                            template: suggested_icon.to_string(),
                                            interpolations: Vec::new(),
                                        };
                                    }
                                    let mut fixed_code = String::new();
                                    aion_ast::format_flat_node(&fixed_node, &mut fixed_code);
                                    diag = diag.with_suggested_patch(serde_json::json!({
                                        "op": "UPSERT",
                                        "code": fixed_code.trim()
                                    }));
                                }
                                self.diagnostics.push(diag);
                            }
                        }
                    }
                }

                let bound_spec: Option<(&str, usize, bool)> = match ui.widget.as_str() {
                    "INP" | "SEL" | "SELECT" | "SW" | "SWITCH" => Some(("bind", 4, true)),
                    "RING" => Some(("bind", 4, false)),
                    "PROG" => Some(("bind", 5, false)),
                    "CANVAS" => Some(("bind", 3, false)),
                    "MODAL" => Some(("open", 0, false)),
                    _ => None,
                };
                if let Some((bkey, bi, must_be_mutable)) = bound_spec {
                    if let Some(UiArg::NodeRef(sig_id)) = ui.get_arg(bkey, bi) {
                        if must_be_mutable && self.computed.contains_key(sig_id) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_READONLY_SIGNAL",
                                    Phase::Checker,
                                    format!(
                                        "input widget `{}` ({}) cannot bind to read-only computed signal `{sig_id}`",
                                        node.id, ui.widget
                                    ),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("mutable #S signal")
                                .with_found(sig_id.as_str())
                                .with_fix_hint(format!(
                                    "Bind `{}` to a mutable `#S_*` signal instead of `{sig_id}`.",
                                    node.id
                                )),
                            );
                        } else if let Some(bound_ty) = self.signal_or_computed_ty(sig_id) {
                            // Strict boolean rule for SW / SWITCH and MODAL (DESIGN_GUIDELINES.md Rule 2).
                            if matches!(ui.widget.as_str(), "SW" | "SWITCH" | "MODAL")
                                && *bound_ty != AionType::Bool
                                && *bound_ty != AionType::Any
                                && *bound_ty != AionType::Unknown
                            {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "`{}` widget `{}` requires a `bool` signal, but `{sig_id}` has type `{bound_ty}`",
                                            ui.widget, node.id
                                        ),
                                        node.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("bool")
                                    .with_found(bound_ty.to_string())
                                    .with_fix_hint(format!(
                                        "Change `{sig_id}` to `bool` (e.g. `{sig_id}:bool = false`)."
                                    )),
                                );
                            }
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_NODE",
                                    Phase::Checker,
                                    format!(
                                        "UI widget `{}` ({}) binds to undefined signal `{sig_id}`",
                                        node.id, ui.widget
                                    ),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_fix_hint(format!(
                                    "Declare signal `{sig_id}` before binding it to `{}`.",
                                    node.id
                                )),
                            );
                        }
                    }
                }

                if matches!(ui.widget.as_str(), "SEL" | "SELECT") {
                    if let Some(s_arg) = ui.get_named("searchable") {
                        if !matches!(s_arg, UiArg::Bool(_)) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "`SEL` widget `{}` prop `searchable` requires strict `bool` (`true` or `false`)",
                                        node.id
                                    ),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("bool")
                                .with_found(format!("{s_arg:?}"))
                                .with_fix_hint("Use `searchable:true` or `searchable:false`."),
                            );
                        }
                    }
                    if let Some(opt_arg) = ui.get_named("options") {
                        match opt_arg {
                            UiArg::NodeRef(opt_sig) => {
                                let opt_ty = self
                                    .signals
                                    .get(opt_sig)
                                    .map(|(s, _)| s.ty.clone())
                                    .or_else(|| self.computed.get(opt_sig).map(|(c, _)| c.ty.clone()));
                                match opt_ty {
                                    Some(AionType::List(elem_ty)) => {
                                        if let AionType::ModelRef(mid) = elem_ty.as_ref() {
                                            if let Some((model, _)) = self.models.get(mid).copied() {
                                                let valid_fields: Vec<&str> = model
                                                    .fields
                                                    .iter()
                                                    .map(|f| f.name.as_str())
                                                    .collect();
                                                for prop_key in ["value_field", "label_field"] {
                                                    if let Some(UiArg::Str(fname)) =
                                                        ui.get_named(prop_key)
                                                    {
                                                        if !model
                                                            .fields
                                                            .iter()
                                                            .any(|f| f.name == *fname)
                                                        {
                                                            self.diagnostics.push(
                                                                Diagnostic::error(
                                                                    "E_UNKNOWN_FIELD",
                                                                    Phase::Checker,
                                                                    format!(
                                                                        "`SEL` `{}` prop `{prop_key}` references unknown field `{fname}` on model `{mid}`",
                                                                        node.id
                                                                    ),
                                                                    node.span,
                                                                )
                                                                .with_node_id(node.id.as_str())
                                                                .with_expected(valid_fields.join(", "))
                                                                .with_found(fname.clone()),
                                                            );
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    Some(other) => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "`SEL` `{}` prop `options` expects `list<T>`, found `{other}` on `{opt_sig}`",
                                                    node.id
                                                ),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_expected("list<T>")
                                            .with_found(other.to_string()),
                                        );
                                    }
                                    None => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_UNKNOWN_NODE",
                                                Phase::Checker,
                                                format!(
                                                    "`SEL` `{}` prop `options` references undefined signal `{opt_sig}`",
                                                    node.id
                                                ),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str()),
                                        );
                                    }
                                }
                            }
                            other => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "`SEL` `{}` prop `options` expects a signal reference `#S_*` or `#C_*` of type `list<T>`",
                                            node.id
                                        ),
                                        node.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("#S_list | #C_list")
                                    .with_found(format!("{other:?}")),
                                );
                            }
                        }
                    }
                }

                let has_err_handler = ui.events.iter().any(|h| h.event == "err");

                for handler in &ui.events {
                    let mut event_locals = ui_locals.clone();
                    if let Some((alias, wspec)) = ext_widget_ctx {
                        let is_builtin_ev = matches!(
                            handler.event.as_str(),
                            "err" | "loading" | "init" | "tap" | "change"
                        ) || handler.event.starts_with("tick");
                        if !wspec.events.is_empty()
                            && !is_builtin_ev
                            && !wspec.events.iter().any(|e| e == &handler.event)
                        {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_EXT_EVENT",
                                    Phase::Ext,
                                    format!(
                                        "event `@{}` is not declared on external widget `{}` in `{}`",
                                        handler.event, ui.widget, node.id
                                    ),
                                    handler.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected(wspec.events.join(", "))
                                .with_found(format!("@{}", handler.event))
                                .with_fix_hint(format!(
                                    "Use a declared event on `{}`: {}.",
                                    ui.widget,
                                    wspec.events.join(", ")
                                )),
                            );
                        }
                        if let Some(raw_ty) = wspec.event_payloads.get(&handler.event) {
                            if let Ok(mut parsed) = AionType::parse(raw_ty) {
                                attach_ext_alias(&mut parsed, alias);
                                event_locals.insert("item".to_string(), parsed);
                            }
                        } else if !event_locals.contains_key("item") {
                            event_locals.insert(
                                "item".to_string(),
                                AionType::Map(Box::new(AionType::Str), Box::new(AionType::Any)),
                            );
                        }
                    }

                    if let Some(g) = &handler.guard {
                        let guard_ty = self.eval_expr(node.id.as_str(), g, &event_locals, None);
                        if guard_ty != AionType::Bool
                            && guard_ty != AionType::Any
                            && guard_ty != AionType::Unknown
                        {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "event guard `if ...` on `{}` (`@{}`) must evaluate to `bool`, found `{guard_ty}`",
                                        node.id, handler.event
                                    ),
                                    g.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("bool")
                                .with_found(guard_ty.to_string())
                                .with_fix_hint("Use a strict boolean expression in `if <bool_expr>` (e.g. `#S_running` or `#S_left > 0`)."),
                            );
                        }
                    }
                    self.check_ui_event_action(
                        node.id.as_str(),
                        &handler.event,
                        &handler.action,
                        handler.span,
                        has_err_handler,
                        &event_locals,
                    );
                }
            }
        }
    }

    fn check_ui_event_action(
        &mut self,
        node_id: &str,
        event_name: &str,
        action: &EventAction,
        span: Span,
        has_err_handler: bool,
        ui_locals: &HashMap<String, AionType>,
    ) {
        match action {
            EventAction::Block { actions } => {
                for inner in actions {
                    self.check_ui_event_action(
                        node_id,
                        event_name,
                        inner,
                        span,
                        has_err_handler,
                        ui_locals,
                    );
                }
            }
            EventAction::Call { api, payload, bind } => {
                if !has_err_handler {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_MISSING_ERR_HANDLER",
                            Phase::Checker,
                            format!(
                                "UI node `{node_id}` invokes API `{api}` in `@{event_name}` without a mandatory `@err` handler"
                            ),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("@err->TOAST(\"...\")")
                        .with_found(format!("@{event_name}->CALL({api}, ...)"))
                        .with_fix_hint(format!(
                            "Append `@err->TOAST(\"Error\")` to node `{node_id}`."
                        ))
                        .with_suggested_patch(serde_json::json!({
                            "op": "APPEND_EVENT",
                            "id": node_id,
                            "code": "@err->TOAST(\"Error\")"
                        })),
                    );
                }

                if let Some((api_node, _)) = self.apis.get(api).copied() {
                    self.check_api_call_payload(node_id, api, api_node, payload, ui_locals);
                    if let Some(assign) = bind {
                        self.check_api_bind(
                            node_id,
                            api_node,
                            &assign.signal,
                            &assign.value,
                            assign.span,
                            ui_locals,
                        );
                    }
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_NODE",
                            Phase::Checker,
                            format!("UI node `{node_id}` calls undefined API `{api}`"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_fix_hint(format!(
                            "Declare `{api}` as an `#API` node or reference an existing endpoint."
                        )),
                    );
                }
            }
            EventAction::Set { signal, value } => {
                if self.computed.contains_key(signal) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_READONLY_SIGNAL",
                            Phase::Checker,
                            format!(
                                "cannot assign to read-only computed signal `{signal}` in `{node_id}`"
                            ),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("mutable #S signal")
                        .with_found(signal.as_str())
                        .with_fix_hint(format!(
                            "`{signal}` is derived automatically; mutate its source `#S_*` signals instead."
                        )),
                    );
                } else if let Some((sig, _)) = self.signals.get(signal).copied() {
                    if self.canvas_signals.contains(signal) {
                        if let ExprKind::List(items) = &value.kind {
                            for item in items {
                                self.validate_canvas_cmd_expr(node_id, item, ui_locals);
                            }
                        }
                    }
                    if !self.check_expr_compatible(node_id, value, &sig.ty, ui_locals) {
                        let val_ty = self.eval_expr(node_id, value, ui_locals, None);
                        if val_ty != AionType::Unknown && !val_ty.is_assignable_to(&sig.ty) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "cannot assign `{val_ty}` to signal `{signal}` of type `{}`",
                                        sig.ty
                                    ),
                                    span,
                                )
                                .with_node_id(node_id)
                                .with_expected(sig.ty.to_string())
                                .with_found(val_ty.to_string()),
                            );
                        }
                    }
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_NODE",
                            Phase::Checker,
                            format!("UI node `{node_id}` assigns to undefined signal `{signal}`"),
                            span,
                        )
                        .with_node_id(node_id),
                    );
                }
            }
            EventAction::Toast { message } => {
                let msg_ty = self.eval_expr(node_id, message, ui_locals, None);
                if msg_ty != AionType::Unknown && !msg_ty.is_assignable_to(&AionType::Str) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("TOAST expects `str`, found `{msg_ty}`"),
                            message.span,
                        )
                        .with_node_id(node_id)
                        .with_expected("str")
                        .with_found(msg_ty.to_string()),
                    );
                }
                self.warn_if_sensitive_exposure(node_id, "TOAST", message);
            }
            EventAction::Generic { name, args } => {
                if name == "RUN" && !has_err_handler {
                    let mut visited = HashSet::new();
                    if self.action_contains_api_call(action, &mut visited) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_MISSING_ERR_HANDLER",
                                Phase::Checker,
                                format!(
                                    "UI node `{node_id}` runs an `#ACT` containing `CALL` in `@{event_name}` without a mandatory `@err` handler"
                                ),
                                span,
                            )
                            .with_node_id(node_id)
                            .with_expected("@err->TOAST(\"...\")")
                            .with_fix_hint(format!(
                                "Append `@err->TOAST(\"Error\")` to node `{node_id}`."
                            ))
                            .with_suggested_patch(serde_json::json!({
                                "op": "APPEND_EVENT",
                                "id": node_id,
                                "code": "@err->TOAST(\"Error\")"
                            })),
                        );
                    }
                }
                if name == "NOTIFY" {
                    for arg in args {
                        self.warn_if_sensitive_exposure(node_id, "NOTIFY", arg);
                    }
                }
                self.check_generic_ui_action(node_id, name, args, span, ui_locals);
            }
        }
    }

    fn check_generic_ui_action(
        &mut self,
        node_id: &str,
        name: &str,
        args: &[Expr],
        span: Span,
        ui_locals: &HashMap<String, AionType>,
    ) {
        if let Some((alias, method)) = name.split_once('.') {
            let synthetic_call = Expr {
                kind: ExprKind::Call {
                    callee: Box::new(Expr {
                        kind: ExprKind::Member {
                            object: Box::new(Expr {
                                kind: ExprKind::Ident(alias.to_string()),
                                span,
                            }),
                            field: method.to_string(),
                        },
                        span,
                    }),
                    args: args.to_vec(),
                },
                span,
            };
            let _ = self.eval_expr(node_id, &synthetic_call, ui_locals, None);
            return;
        }
        match name {
            "NAV" => {
                if let Some(first) = args.first() {
                    if let ExprKind::NodeRef(target) = &first.kind {
                        if !self.uis.contains_key(target) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_NODE",
                                    Phase::Checker,
                                    format!("NAV in `{node_id}` targets undefined UI screen `{target}`"),
                                    first.span,
                                )
                                .with_node_id(node_id)
                                .with_fix_hint(format!(
                                    "Declare `{target}` as a `#N` screen inside a `ROUTER`."
                                )),
                            );
                        }
                    }
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`NAV` in `{node_id}` expects 1 screen node argument"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("NAV(#N_screen)"),
                    );
                }
            }
            "RUN" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`RUN` in `{node_id}` expects 1 `#ACT` argument"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("RUN(#ACT_name)"),
                    );
                    return;
                }
                if let ExprKind::NodeRef(act_id) = &args[0].kind {
                    if !self.actions.contains_key(act_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!("`RUN` in `{node_id}` references undefined action `{act_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id)
                            .with_fix_hint(format!(
                                "Declare `{act_id} {{ ... }}` before calling `RUN({act_id})`."
                            )),
                        );
                    }
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("`RUN` in `{node_id}` expects an `#ACT_*` node reference"),
                            args[0].span,
                        )
                        .with_node_id(node_id)
                        .with_expected("#ACT_name"),
                    );
                }
            }
            "PUSH" => {
                if args.len() != 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`PUSH` in `{node_id}` expects 2 arguments `(#S_list, item)`"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("PUSH(#S_list, value)"),
                    );
                    return;
                }
                if let ExprKind::NodeRef(sig_id) = &args[0].kind {
                    if self.computed.contains_key(sig_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_READONLY_SIGNAL",
                                Phase::Checker,
                                format!("cannot `PUSH` into read-only computed signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                        return;
                    }
                    if self.canvas_signals.contains(sig_id) {
                        self.validate_canvas_cmd_expr(node_id, &args[1], ui_locals);
                    }
                    if let Some((sig, _)) = self.signals.get(sig_id).copied() {
                        if let AionType::List(elem_ty) = &sig.ty {
                            if !self.check_expr_compatible(node_id, &args[1], elem_ty, ui_locals) {
                                let actual = self.eval_expr(node_id, &args[1], ui_locals, None);
                                if actual != AionType::Unknown && !actual.is_assignable_to(elem_ty) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "`PUSH({sig_id}, ...)` expects element of type `{elem_ty}`, found `{actual}`"
                                            ),
                                            args[1].span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(elem_ty.to_string())
                                        .with_found(actual.to_string()),
                                    );
                                }
                            }
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "`PUSH` target `{sig_id}` must be `list<T>`, found `{}`",
                                        sig.ty
                                    ),
                                    args[0].span,
                                )
                                .with_node_id(node_id)
                                .with_expected("list<T>")
                                .with_found(sig.ty.to_string()),
                            );
                        }
                    } else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!("`PUSH` in `{node_id}` references undefined signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                    }
                }
            }
            "REMOVE" => {
                if args.len() != 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`REMOVE` in `{node_id}` expects 2 arguments `(#S_list, index_or_item)`"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("REMOVE(#S_list, index)"),
                    );
                    return;
                }
                if let ExprKind::NodeRef(sig_id) = &args[0].kind {
                    if let Some((sig, _)) = self.signals.get(sig_id).copied() {
                        if !matches!(sig.ty, AionType::List(_)) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "`REMOVE` target `{sig_id}` must be `list<T>`, found `{}`",
                                        sig.ty
                                    ),
                                    args[0].span,
                                )
                                .with_node_id(node_id),
                            );
                        }
                    } else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!("`REMOVE` in `{node_id}` references undefined signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                    }
                }
                let _ = self.eval_expr(node_id, &args[1], ui_locals, None);
            }
            "BEEP" => {}
            "CLIPBOARD" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`CLIPBOARD` expects 1 argument (text), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("CLIPBOARD(text: str)"),
                    );
                }
                for a in args {
                    let _ = self.eval_expr(node_id, a, ui_locals, None);
                }
            }
            "NOTIFY" => {
                if args.len() != 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`NOTIFY` in `{node_id}` expects 2 arguments `(title, body)`"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("NOTIFY(\"Title\", \"Body\")"),
                    );
                }
                for a in args {
                    let _ = self.eval_expr(node_id, a, ui_locals, None);
                }
            }
            "SETAT" => {
                if args.len() != 3 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`SETAT` in `{node_id}` expects 3 arguments `(#S_list, index, value)`"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("SETAT(#S_list, index, value)"),
                    );
                    return;
                }
                if let ExprKind::NodeRef(sig_id) = &args[0].kind {
                    if self.computed.contains_key(sig_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_READONLY_SIGNAL",
                                Phase::Checker,
                                format!("cannot `SETAT` on read-only computed signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                        return;
                    }
                    if self.canvas_signals.contains(sig_id) {
                        self.validate_canvas_cmd_expr(node_id, &args[2], ui_locals);
                    }
                    match self.signals.get(sig_id).copied() {
                        Some((sig, _)) => match &sig.ty {
                            AionType::List(elem_ty) => {
                                if !self.check_expr_compatible(node_id, &args[2], elem_ty, ui_locals) {
                                    let actual = self.eval_expr(node_id, &args[2], ui_locals, None);
                                    if actual != AionType::Unknown && !actual.is_assignable_to(elem_ty) {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!("`SETAT({sig_id}, ...)` expects `{elem_ty}`, found `{actual}`"),
                                                args[2].span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected(elem_ty.to_string())
                                            .with_found(actual.to_string()),
                                        );
                                    }
                                }
                            }
                            other => self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!("`SETAT` target `{sig_id}` must be `list<T>`, found `{other}`"),
                                    args[0].span,
                                )
                                .with_node_id(node_id),
                            ),
                        },
                        None => self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!("`SETAT` in `{node_id}` references undefined signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        ),
                    }
                }
                let _ = self.eval_expr(node_id, &args[1], ui_locals, None);
            }
            "UPDATE_WHERE" => {
                if args.len() != 4 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!(
                                "`UPDATE_WHERE` in `{node_id}` expects 4 arguments `(#S_list, \"where_field\", match_val, {{field: val}})`"
                            ),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("UPDATE_WHERE(#S_list, \"field\", match_val, { field: val })"),
                    );
                    return;
                }
                let mut elem_model_id: Option<NodeId> = None;
                if let ExprKind::NodeRef(sig_id) = &args[0].kind {
                    if self.computed.contains_key(sig_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_READONLY_SIGNAL",
                                Phase::Checker,
                                format!("cannot `UPDATE_WHERE` on read-only computed signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                        return;
                    }
                    match self.signals.get(sig_id).copied() {
                        Some((sig, _)) => match &sig.ty {
                            AionType::List(elem_ty) => {
                                if let AionType::ModelRef(mid) = elem_ty.as_ref() {
                                    elem_model_id = Some(mid.clone());
                                }
                            }
                            other => self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "`UPDATE_WHERE` target `{sig_id}` must be `list<T>`, found `{other}`"
                                    ),
                                    args[0].span,
                                )
                                .with_node_id(node_id),
                            ),
                        },
                        None => self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!(
                                    "`UPDATE_WHERE` in `{node_id}` references undefined signal `{sig_id}`"
                                ),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        ),
                    }
                }
                let field_ty = self.eval_expr(node_id, &args[1], ui_locals, None);
                if field_ty != AionType::Unknown && !field_ty.is_assignable_to(&AionType::Str) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("`UPDATE_WHERE` field name must be `str`, found `{field_ty}`"),
                            args[1].span,
                        )
                        .with_node_id(node_id)
                        .with_expected("str")
                        .with_found(field_ty.to_string()),
                    );
                }
                let match_ty = self.eval_expr(node_id, &args[2], ui_locals, None);
                if let Some(mid) = &elem_model_id {
                    if let Some((model, _)) = self.models.get(mid).copied() {
                        if let ExprKind::Str(where_field) = &args[1].kind {
                            match model.fields.iter().find(|f| f.name == *where_field) {
                                Some(mf) => {
                                    if match_ty != AionType::Unknown
                                        && !match_ty.is_assignable_to(&mf.ty)
                                    {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "`UPDATE_WHERE` match value for `{mid}.{where_field}` expects `{}`, found `{match_ty}`",
                                                    mf.ty
                                                ),
                                                args[2].span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected(mf.ty.to_string())
                                            .with_found(match_ty.to_string()),
                                        );
                                    }
                                }
                                None => {
                                    let valid_fields: Vec<&str> =
                                        model.fields.iter().map(|f| f.name.as_str()).collect();
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_UNKNOWN_FIELD",
                                            Phase::Checker,
                                            format!(
                                                "`UPDATE_WHERE` field `{where_field}` does not exist on model `{mid}`"
                                            ),
                                            args[1].span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(valid_fields.join(", "))
                                        .with_found(where_field.clone()),
                                    );
                                }
                            }
                        }
                        if let ExprKind::Object(pairs) = &args[3].kind {
                            let valid_fields: Vec<&str> =
                                model.fields.iter().map(|f| f.name.as_str()).collect();
                            for (k, v_expr) in pairs {
                                match model.fields.iter().find(|f| f.name == *k) {
                                    Some(mf) => {
                                        let v_ty = self.eval_expr(node_id, v_expr, ui_locals, None);
                                        if v_ty != AionType::Unknown
                                            && !v_ty.is_assignable_to(&mf.ty)
                                        {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_TYPE_MISMATCH",
                                                    Phase::Checker,
                                                    format!(
                                                        "`UPDATE_WHERE` patch field `{mid}.{k}` expects `{}`, found `{v_ty}`",
                                                        mf.ty
                                                    ),
                                                    v_expr.span,
                                                )
                                                .with_node_id(node_id)
                                                .with_expected(mf.ty.to_string())
                                                .with_found(v_ty.to_string()),
                                            );
                                        }
                                    }
                                    None => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_UNKNOWN_FIELD",
                                                Phase::Checker,
                                                format!(
                                                    "`UPDATE_WHERE` patch field `{k}` does not exist on model `{mid}`"
                                                ),
                                                v_expr.span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected(valid_fields.join(", "))
                                            .with_found(k.clone()),
                                        );
                                    }
                                }
                            }
                        } else {
                            let _ = self.eval_expr(node_id, &args[3], ui_locals, None);
                        }
                    } else {
                        let _ = self.eval_expr(node_id, &args[3], ui_locals, None);
                    }
                } else {
                    let _ = self.eval_expr(node_id, &args[3], ui_locals, None);
                }
            }
            "REMOVE_WHERE" => {
                if args.len() != 3 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!(
                                "`REMOVE_WHERE` in `{node_id}` expects 3 arguments `(#S_list, \"where_field\", match_val)`"
                            ),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("REMOVE_WHERE(#S_list, \"field\", match_val)"),
                    );
                    return;
                }
                let mut elem_model_id: Option<NodeId> = None;
                if let ExprKind::NodeRef(sig_id) = &args[0].kind {
                    if self.computed.contains_key(sig_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_READONLY_SIGNAL",
                                Phase::Checker,
                                format!("cannot `REMOVE_WHERE` on read-only computed signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                        return;
                    }
                    match self.signals.get(sig_id).copied() {
                        Some((sig, _)) => match &sig.ty {
                            AionType::List(elem_ty) => {
                                if let AionType::ModelRef(mid) = elem_ty.as_ref() {
                                    elem_model_id = Some(mid.clone());
                                }
                            }
                            other => self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "`REMOVE_WHERE` target `{sig_id}` must be `list<T>`, found `{other}`"
                                    ),
                                    args[0].span,
                                )
                                .with_node_id(node_id),
                            ),
                        },
                        None => self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!(
                                    "`REMOVE_WHERE` in `{node_id}` references undefined signal `{sig_id}`"
                                ),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        ),
                    }
                }
                let field_ty = self.eval_expr(node_id, &args[1], ui_locals, None);
                if field_ty != AionType::Unknown && !field_ty.is_assignable_to(&AionType::Str) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("`REMOVE_WHERE` field name must be `str`, found `{field_ty}`"),
                            args[1].span,
                        )
                        .with_node_id(node_id)
                        .with_expected("str")
                        .with_found(field_ty.to_string()),
                    );
                }
                let match_ty = self.eval_expr(node_id, &args[2], ui_locals, None);
                if let Some(mid) = &elem_model_id {
                    if let Some((model, _)) = self.models.get(mid).copied() {
                        if let ExprKind::Str(where_field) = &args[1].kind {
                            match model.fields.iter().find(|f| f.name == *where_field) {
                                Some(mf) => {
                                    if match_ty != AionType::Unknown
                                        && !match_ty.is_assignable_to(&mf.ty)
                                    {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "`REMOVE_WHERE` match value for `{mid}.{where_field}` expects `{}`, found `{match_ty}`",
                                                    mf.ty
                                                ),
                                                args[2].span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected(mf.ty.to_string())
                                            .with_found(match_ty.to_string()),
                                        );
                                    }
                                }
                                None => {
                                    let valid_fields: Vec<&str> =
                                        model.fields.iter().map(|f| f.name.as_str()).collect();
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_UNKNOWN_FIELD",
                                            Phase::Checker,
                                            format!(
                                                "`REMOVE_WHERE` field `{where_field}` does not exist on model `{mid}`"
                                            ),
                                            args[1].span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(valid_fields.join(", "))
                                        .with_found(where_field.clone()),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            _ => {
                for a in args {
                    let _ = self.eval_expr(node_id, a, ui_locals, None);
                }
            }
        }
    }

    fn check_api_call_payload(
        &mut self,
        node_id: &str,
        api_id: &NodeId,
        api: &ApiNode,
        payload: &Expr,
        ui_locals: &HashMap<String, AionType>,
    ) {
        if let ExprKind::Object(entries) = &payload.kind {
            let provided: HashMap<&str, &Expr> =
                entries.iter().map(|(k, v)| (k.as_str(), v)).collect();

            for field in &api.input_fields {
                match provided.get(field.name.as_str()) {
                    None => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_API_INPUT_MISSING",
                                Phase::Checker,
                                format!(
                                    "CALL({api_id}, ...) in `{node_id}` is missing required input field `{}`: `{}`",
                                    field.name, field.ty
                                ),
                                payload.span,
                            )
                            .with_node_id(node_id)
                            .with_expected(format!("{}: {}", field.name, field.ty))
                            .with_fix_hint(format!(
                                "Add `{}: <{}>` to the payload passed to `{api_id}`.",
                                field.name, field.ty
                            )),
                        );
                    }
                    Some(val_expr) => {
                        if !self.check_expr_compatible(node_id, val_expr, &field.ty, ui_locals) {
                            let actual_ty =
                                self.eval_expr(node_id, val_expr, ui_locals, None);
                            if actual_ty != AionType::Unknown && !actual_ty.is_assignable_to(&field.ty)
                            {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "CALL({api_id}, ...) field `{}` expects `{}`, found `{actual_ty}`",
                                            field.name, field.ty
                                        ),
                                        val_expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(field.ty.to_string())
                                    .with_found(actual_ty.to_string()),
                                );
                            }
                        }
                    }
                }
            }
            for (k, v) in entries {
                if !api.input_fields.iter().any(|f| &f.name == k) {
                    let _ = self.eval_expr(node_id, v, ui_locals, None);
                    let known: Vec<&str> = api
                        .input_fields
                        .iter()
                        .map(|f| f.name.as_str())
                        .collect();
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_INPUT_FIELD",
                            Phase::Checker,
                            format!(
                                "CALL({api_id}, ...) in `{node_id}` passes unknown input field `{k}`"
                            ),
                            v.span,
                        )
                        .with_node_id(node_id)
                        .with_expected(if known.is_empty() {
                            "<none>".to_string()
                        } else {
                            known.join(", ")
                        })
                        .with_found(k.clone())
                        .with_fix_hint(if known.is_empty() {
                            format!("`{api_id}` declares no `IN{{...}}` fields; pass `{{}}`.")
                        } else {
                            format!(
                                "Allowed `IN{{...}}` fields for `{api_id}`: {}.",
                                known.join(", ")
                            )
                        }),
                    );
                }
            }
        } else {
            let _ = self.eval_expr(node_id, payload, ui_locals, None);
        }
    }

    fn check_api_bind(
        &mut self,
        node_id: &str,
        api: &ApiNode,
        signal_id: &NodeId,
        value_expr: &Expr,
        span: Span,
        ui_locals: &HashMap<String, AionType>,
    ) {
        let Some((sig, _)) = self.signals.get(signal_id).copied() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "E_UNKNOWN_NODE",
                    Phase::Checker,
                    format!(
                        "UI node `{node_id}` binds result to undefined signal `{signal_id}`"
                    ),
                    span,
                )
                .with_node_id(node_id)
                .with_fix_hint(format!("Declare signal `{signal_id}` before binding to it.")),
            );
            return;
        };

        let mut scope = ui_locals.clone();
        let res_ty = match &api.output {
            Some(ApiOutput::ModelRef(id)) => AionType::ModelRef(id.clone()),
            Some(ApiOutput::Type(ty)) => ty.clone(),
            Some(ApiOutput::Fields(_)) => AionType::Named("__api_out__".to_string()),
            None => AionType::Void,
        };
        scope.insert("res".to_string(), res_ty);

        let val_ty = self.eval_expr(node_id, value_expr, &scope, Some(api));
        let is_compat = match &val_ty {
            AionType::Named(t) if t == "__api_out__" => {
                matches!(&sig.ty, AionType::Any | AionType::Map(_, _))
            }
            _ => val_ty.is_assignable_to(&sig.ty),
        };
        if val_ty != AionType::Unknown && !is_compat {
            self.diagnostics.push(
                Diagnostic::error(
                    "E_TYPE_MISMATCH",
                    Phase::Checker,
                    format!(
                        "cannot bind `{val_ty}` to signal `{signal_id}` of type `{}`",
                        sig.ty
                    ),
                    span,
                )
                .with_node_id(node_id)
                .with_expected(sig.ty.to_string())
                .with_found(val_ty.to_string()),
            );
        }
    }

    fn check_stmt(
        &mut self,
        node_id: &str,
        stmt: &Stmt,
        locals: &mut HashMap<String, AionType>,
        mut_locals: &mut HashSet<String>,
        api_ctx: Option<&ApiNode>,
        in_loop: bool,
        expected_ret: Option<&AionType>,
    ) {
        match stmt {
            Stmt::Let {
                name,
                mutable,
                ty,
                value,
                fallback_err,
                span,
            } => {
                let val_ty = self.eval_expr(node_id, value, locals, api_ctx);
                if let Some(annotated) = ty {
                    if val_ty != AionType::Unknown && !val_ty.is_assignable_to(annotated) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_TYPE_MISMATCH",
                                Phase::Checker,
                                format!(
                                    "let `{name}` annotated as `{annotated}`, but expression has type `{val_ty}`"
                                ),
                                *span,
                            )
                            .with_node_id(node_id)
                            .with_expected(annotated.to_string())
                            .with_found(val_ty.to_string()),
                        );
                    }
                    locals.insert(name.clone(), annotated.clone());
                } else {
                    locals.insert(name.clone(), val_ty);
                }
                if *mutable {
                    mut_locals.insert(name.clone());
                }
                if let Some(err) = fallback_err {
                    let msg_ty = self.eval_expr(node_id, &err.message, locals, api_ctx);
                    if msg_ty != AionType::Unknown && !msg_ty.is_assignable_to(&AionType::Str) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_TYPE_MISMATCH",
                                Phase::Checker,
                                format!("ERR message must be `str`, found `{msg_ty}`"),
                                err.message.span,
                            )
                            .with_node_id(node_id),
                        );
                    }
                }
            }
            Stmt::Assign { name, value, span } => {
                let val_ty = self.eval_expr(node_id, value, locals, api_ctx);
                match locals.get(name).cloned() {
                    None => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_IDENT",
                                Phase::Checker,
                                format!("cannot assign to undefined variable `{name}` in `{node_id}`"),
                                *span,
                            )
                            .with_node_id(node_id)
                            .with_fix_hint(format!("Declare `let mut {name} = ...` before assigning to it.")),
                        );
                    }
                    Some(existing_ty) => {
                        if !mut_locals.contains(name) {
                            let mut diag = Diagnostic::error(
                                "E_IMMUTABLE_VAR",
                                Phase::Checker,
                                format!("cannot reassign immutable variable `{name}` in `{node_id}`"),
                                *span,
                            )
                            .with_node_id(node_id)
                            .with_fix_hint(format!(
                                "Declare `{name}` as mutable: `let mut {name} = ...`."
                            ));
                            if let Some(orig_node) = self
                                .program
                                .nodes
                                .iter()
                                .find(|n| n.id.as_str() == node_id)
                            {
                                let mut fixed_node = orig_node.clone();
                                let patched = match &mut fixed_node.kind {
                                    NodeKind::Api(api) => {
                                        mark_let_mutable_in_stmts(&mut api.body, name)
                                    }
                                    NodeKind::Fn(f) => mark_let_mutable_in_stmts(&mut f.body, name),
                                    NodeKind::Mw(mw) => {
                                        mark_let_mutable_in_stmts(&mut mw.body, name)
                                    }
                                    NodeKind::Job(job) => {
                                        mark_let_mutable_in_stmts(&mut job.body, name)
                                    }
                                    NodeKind::Task(task) => {
                                        mark_let_mutable_in_stmts(&mut task.body, name)
                                    }
                                    _ => false,
                                };
                                if patched {
                                    let mut fixed_code = String::new();
                                    aion_ast::format_flat_node(&fixed_node, &mut fixed_code);
                                    diag = diag.with_suggested_patch(serde_json::json!({
                                        "op": "UPSERT",
                                        "code": fixed_code.trim()
                                    }));
                                }
                            }
                            self.diagnostics.push(diag);
                        }
                        if val_ty != AionType::Unknown
                            && existing_ty != AionType::Unknown
                            && !val_ty.is_assignable_to(&existing_ty)
                        {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "cannot assign `{val_ty}` to `{name}` of type `{existing_ty}`"
                                    ),
                                    *span,
                                )
                                .with_node_id(node_id)
                                .with_expected(existing_ty.to_string())
                                .with_found(val_ty.to_string()),
                            );
                        }
                    }
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                let cond_ty = self.eval_expr(node_id, cond, locals, api_ctx);
                if cond_ty != AionType::Unknown
                    && cond_ty != AionType::Any
                    && cond_ty != AionType::Bool
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("`if` condition in `{node_id}` must be `bool`, found `{cond_ty}`"),
                            cond.span,
                        )
                        .with_node_id(node_id)
                        .with_expected("bool")
                        .with_found(cond_ty.to_string()),
                    );
                }
                let mut then_locals = locals.clone();
                let mut then_muts = mut_locals.clone();
                for s in then_body {
                    self.check_stmt(node_id, s, &mut then_locals, &mut then_muts, api_ctx, in_loop, expected_ret);
                }
                if let Some(eb) = else_body {
                    let mut else_locals = locals.clone();
                    let mut else_muts = mut_locals.clone();
                    for s in eb {
                        self.check_stmt(node_id, s, &mut else_locals, &mut else_muts, api_ctx, in_loop, expected_ret);
                    }
                }
            }
            Stmt::For {
                item,
                index,
                iter,
                body,
                ..
            } => {
                let iter_ty = self.eval_expr(node_id, iter, locals, api_ctx);
                let elem_ty = match iter_ty {
                    AionType::List(inner) => *inner,
                    AionType::Any | AionType::Unknown => AionType::Any,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_TYPE_MISMATCH",
                                Phase::Checker,
                                format!("`for` loop in `{node_id}` requires `list<T>`, found `{other}`"),
                                iter.span,
                            )
                            .with_node_id(node_id)
                            .with_expected("list<T>")
                            .with_found(other.to_string()),
                        );
                        AionType::Any
                    }
                };
                let mut loop_locals = locals.clone();
                let mut loop_muts = mut_locals.clone();
                loop_locals.insert(item.clone(), elem_ty);
                if let Some(idx_name) = index {
                    loop_locals.insert(idx_name.clone(), AionType::I32);
                }
                for s in body {
                    self.check_stmt(node_id, s, &mut loop_locals, &mut loop_muts, api_ctx, true, expected_ret);
                }
            }
            Stmt::Break { span } | Stmt::Continue { span } => {
                if !in_loop {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_OUTSIDE_LOOP",
                            Phase::Checker,
                            format!("`break`/`continue` in `{node_id}` is only valid inside a `for` loop"),
                            *span,
                        )
                        .with_node_id(node_id),
                    );
                }
            }
            Stmt::Expr {
                expr,
                fallback_err,
                flow,
                ..
            } => {
                if matches!(flow, Some(FlowControl::Ret)) {
                    if let Some(ret_ty) = expected_ret {
                        if !self.check_expr_compatible(node_id, expr, ret_ty, locals) {
                            let actual = self.eval_expr(node_id, expr, locals, api_ctx);
                            if actual != AionType::Unknown && !actual.is_assignable_to(ret_ty) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "`-> RET` in `{node_id}` expects `{ret_ty}`, found `{actual}`"
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(ret_ty.to_string())
                                    .with_found(actual.to_string()),
                                );
                            }
                        }
                    } else {
                        let _ = self.eval_expr(node_id, expr, locals, api_ctx);
                    }
                } else {
                    let _ = self.eval_expr(node_id, expr, locals, api_ctx);
                }
                if let Some(err) = fallback_err {
                    let _ = self.eval_expr(node_id, &err.message, locals, api_ctx);
                }
                if let Some(FlowControl::Err(err)) = flow {
                    let _ = self.eval_expr(node_id, &err.message, locals, api_ctx);
                }
            }
        }
    }

    fn eval_expr(
        &mut self,
        node_id: &str,
        expr: &Expr,
        locals: &HashMap<String, AionType>,
        api_ctx: Option<&ApiNode>,
    ) -> AionType {
        match &expr.kind {
            ExprKind::Int(_) => AionType::I32,
            ExprKind::Float(_) => AionType::F64,
            ExprKind::Str(_) => AionType::Str,
            ExprKind::Bool(_) => AionType::Bool,
            ExprKind::Null => AionType::Any,
            ExprKind::NodeRef(id) => {
                if let Some(ty) = self.signal_or_computed_ty(id) {
                    ty.clone()
                } else if id.prefix() == Some(NodePrefix::Model) && self.models.contains_key(id) {
                    AionType::ModelRef(id.clone())
                } else {
                    AionType::Unknown
                }
            }
            ExprKind::Ident(name) => {
                if name == "CFG" {
                    AionType::Named("__cfg__".to_string())
                } else if let Some(ty) = locals.get(name) {
                    ty.clone()
                } else if self.ext_nodes.contains_key(name) {
                    AionType::Named(format!("__ext__:{name}"))
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_IDENT",
                            Phase::Checker,
                            format!("undefined identifier `{name}` in `{node_id}`"),
                            expr.span,
                        )
                        .with_node_id(node_id)
                        .with_found(name.clone())
                        .with_fix_hint(format!(
                            "Declare `{name}` with `let {name} = ...` or check spelling."
                        )),
                    );
                    AionType::Unknown
                }
            }
            ExprKind::Member { object, field } => {
                let obj_ty = self.eval_expr(node_id, object, locals, api_ctx);
                match obj_ty {
                    AionType::Named(ref tag) if tag == "__cfg__" => {
                        if let Some(ty) = self.cfg_vars.get(field) {
                            ty.clone()
                        } else {
                            let known: Vec<&str> =
                                self.cfg_vars.keys().map(String::as_str).collect();
                            let cfg_patch_code = if let Some(cfg_node) = self
                                .program
                                .nodes
                                .iter()
                                .find(|n| matches!(n.kind, NodeKind::Cfg(_)))
                            {
                                let mut fixed_cfg = cfg_node.clone();
                                if let NodeKind::Cfg(ref mut c) = fixed_cfg.kind {
                                    c.vars.push(CfgVar {
                                        name: field.clone(),
                                        ty: AionType::Str,
                                        span: Span::default(),
                                    });
                                }
                                let mut out = String::new();
                                aion_ast::format_flat_node(&fixed_cfg, &mut out);
                                out.trim().to_string()
                            } else {
                                format!("#CFG:ENV{{{field}}}")
                            };
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_CFG_VAR",
                                    Phase::Checker,
                                    format!(
                                        "configuration variable `CFG.{field}` is not declared in `#CFG`"
                                    ),
                                    expr.span,
                                )
                                .with_node_id(node_id)
                                .with_expected(known.join(", "))
                                .with_found(field.clone())
                                .with_fix_hint(format!(
                                    "Add `{field}` to `#CFG:ENV{{...}}` or use one of: {}.",
                                    known.join(", ")
                                ))
                                .with_suggested_patch(serde_json::json!({
                                    "op": "UPSERT",
                                    "code": cfg_patch_code
                                })),
                            );
                            AionType::Unknown
                        }
                    }
                    AionType::Named(ref tag) if tag == "__api_in__" => {
                        if let Some(api) = api_ctx {
                            if let Some(f) = api.input_fields.iter().find(|f| &f.name == field) {
                                f.ty.clone()
                            } else {
                                let known: Vec<&str> = api
                                    .input_fields
                                    .iter()
                                    .map(|f| f.name.as_str())
                                    .collect();
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNKNOWN_INPUT_FIELD",
                                        Phase::Checker,
                                        format!(
                                            "input field `in.{field}` is not declared in `{node_id}` IN{{...}}"
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(known.join(", "))
                                    .with_found(field.clone()),
                                );
                                AionType::Unknown
                            }
                        } else {
                            AionType::Unknown
                        }
                    }
                    AionType::Named(ref tag) if tag == "__api_out__" => {
                        if let Some(api) = api_ctx {
                            if let Some(ApiOutput::Fields(fields)) = &api.output {
                                if let Some(f) = fields.iter().find(|f| &f.name == field) {
                                    f.ty.clone()
                                } else {
                                    let known: Vec<&str> =
                                        fields.iter().map(|f| f.name.as_str()).collect();
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_UNKNOWN_FIELD",
                                            Phase::Checker,
                                            format!(
                                                "API response field `res.{field}` is not declared in OUT{{...}}"
                                            ),
                                            expr.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(known.join(", "))
                                        .with_found(field.clone())
                                        .with_fix_hint(format!(
                                            "Available fields on `res`: {}.",
                                            known.join(", ")
                                        )),
                                    );
                                    AionType::Unknown
                                }
                            } else {
                                AionType::Unknown
                            }
                        } else {
                            AionType::Unknown
                        }
                    }
                    AionType::ModelRef(ref model_id) => {
                        if let Some((model, _)) = self.models.get(model_id) {
                            if let Some(f) = model.fields.iter().find(|f| &f.name == field) {
                                f.ty.clone()
                            } else {
                                let known: Vec<&str> =
                                    model.fields.iter().map(|f| f.name.as_str()).collect();
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNKNOWN_FIELD",
                                        Phase::Checker,
                                        format!(
                                            "model `{}` ({model_id}) has no field `{field}`",
                                            model.name
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(known.join(", "))
                                    .with_found(field.clone())
                                    .with_fix_hint(format!(
                                        "Use an existing field on `{}` ({}) or add `{field}: <type>` to `{model_id}`.",
                                        model.name,
                                        known.join(", ")
                                    )),
                                );
                                AionType::Unknown
                            }
                        } else {
                            AionType::Unknown
                        }
                    }
                    AionType::ExtType {
                        ext_alias: Some(ref alias),
                        ref name,
                    } => {
                        if let Some((_, Some(manifest), _)) = self.ext_nodes.get(alias) {
                            if let Some(fields) = manifest.types.get(name) {
                                if let Some(raw_ty) = fields.get(field) {
                                    return AionType::parse(raw_ty).unwrap_or(AionType::Unknown);
                                }
                                let known: Vec<&str> =
                                    fields.keys().map(String::as_str).collect();
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNKNOWN_FIELD",
                                        Phase::Ext,
                                        format!(
                                            "external type `@{name}` in `{}` has no field `{field}`",
                                            manifest.id
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(known.join(", "))
                                    .with_found(field.clone())
                                    .with_fix_hint(format!(
                                        "Available fields on `@{name}`: {}.",
                                        known.join(", ")
                                    )),
                                );
                            }
                        }
                        AionType::Unknown
                    }
                    AionType::Any => AionType::Any,
                    AionType::Unknown => AionType::Unknown,
                    _ => AionType::Unknown,
                }
            }
            ExprKind::Call { callee, args } => {
                // Check `<alias>.<method>(...)` or `ctx.<method>(...)`
                if let ExprKind::Member { object, field } = &callee.kind {
                    if let ExprKind::Ident(obj_name) = &object.kind {
                        if obj_name == "ctx"
                            || matches!(locals.get(obj_name), Some(AionType::Named(t)) if t == "__ctx__")
                        {
                            return self.check_ctx_call(node_id, field, args, expr.span, locals, api_ctx);
                        }
                        if self.ext_nodes.contains_key(obj_name) {
                            return self.check_ext_call(
                                node_id, obj_name, field, args, expr.span, locals, api_ctx,
                            );
                        }
                    }
                }
                // Check `#FN_name(args...)` flat backend function call
                if let ExprKind::NodeRef(fn_id) = &callee.kind {
                    if fn_id.prefix() == Some(NodePrefix::Fn) {
                        if let Some((fn_node, _)) = self.fns.get(fn_id).copied() {
                            if args.len() != fn_node.params.len() {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_ARG_COUNT",
                                        Phase::Checker,
                                        format!(
                                            "`{fn_id}` expects {} argument(s), found {}",
                                            fn_node.params.len(),
                                            args.len()
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(format!("{} argument(s)", fn_node.params.len()))
                                    .with_found(format!("{} argument(s)", args.len())),
                                );
                            }
                            for (idx, arg) in args.iter().enumerate() {
                                let actual = self.eval_expr(node_id, arg, locals, api_ctx);
                                if let Some(param) = fn_node.params.get(idx) {
                                    if actual != AionType::Unknown
                                        && !actual.is_assignable_to(&param.ty)
                                    {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "`{fn_id}` argument `{}` expects `{}`, found `{actual}`",
                                                    param.name, param.ty
                                                ),
                                                arg.span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected(param.ty.to_string())
                                            .with_found(actual.to_string()),
                                        );
                                    }
                                }
                            }
                            return fn_node.ret_ty.clone();
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_NODE",
                                    Phase::Checker,
                                    format!("call to undefined function `{fn_id}` in `{node_id}`"),
                                    expr.span,
                                )
                                .with_node_id(node_id),
                            );
                            return AionType::Unknown;
                        }
                    }
                }
                if let ExprKind::Ident(fname) = &callee.kind {
                    match fname.as_str() {
                        "UID" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "NOW" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::F64;
                        }
                        "TRIM" | "LOWER" | "UPPER" | "REPLACE" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                self.check_std_arg_type(node_id, fname, arg, &AionType::Str, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "JOIN" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(first) = args.first() {
                                let _ = self.validate_collection_list_arg(node_id, fname, first, locals, api_ctx);
                            }
                            if let Some(sep) = args.get(1) {
                                self.check_std_arg_type(node_id, fname, sep, &AionType::Str, locals, api_ctx);
                            }
                            for arg in args.iter().skip(2) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "FMT_TIME" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(secs) = args.first() {
                                self.check_std_arg_type(node_id, fname, secs, &AionType::F64, locals, api_ctx);
                            }
                            for arg in args.iter().skip(1) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "FMT_MONEY" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(amt) = args.first() {
                                self.check_std_arg_type(node_id, fname, amt, &AionType::F64, locals, api_ctx);
                            }
                            if let Some(sym) = args.get(1) {
                                self.check_std_arg_type(node_id, fname, sym, &AionType::Str, locals, api_ctx);
                            }
                            for arg in args.iter().skip(2) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "FMT_DATE" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(v) = args.first() {
                                let actual = self.eval_expr(node_id, v, locals, api_ctx);
                                if !matches!(
                                    actual,
                                    AionType::Str
                                        | AionType::I32
                                        | AionType::F64
                                        | AionType::Ts
                                        | AionType::Any
                                        | AionType::Unknown
                                ) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "`FMT_DATE` first argument in `{node_id}` expects `str | i32 | f64 | ts`, found `{actual}`"
                                            ),
                                            v.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected("str | i32 | f64 | ts")
                                        .with_found(actual.to_string()),
                                    );
                                }
                            }
                            if let Some(fmt) = args.get(1) {
                                self.check_std_arg_type(node_id, fname, fmt, &AionType::Str, locals, api_ctx);
                            }
                            for arg in args.iter().skip(2) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "JSON_STRINGIFY" | "TO_STR" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "SPLIT" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                self.check_std_arg_type(node_id, fname, arg, &AionType::Str, locals, api_ctx);
                            }
                            return AionType::List(Box::new(AionType::Str));
                        }
                        "CONTAINS" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Bool;
                        }
                        "LIST_PUSH" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            let mut list_ty = AionType::List(Box::new(AionType::Any));
                            if let Some(first) = args.first() {
                                list_ty = self.eval_expr(node_id, first, locals, api_ctx);
                            }
                            for arg in args.iter().skip(1) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return list_ty;
                        }
                        "FILTER" | "FILTER_CONTAINS" | "SORT_BY" => {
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
                                            expr.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(spec.signature.to_string())
                                        .with_found(format!("{} argument(s)", args.len())),
                                    );
                                }
                            }
                            let elem_ty = args.first().and_then(|first| {
                                self.validate_collection_list_arg(node_id, fname, first, locals, api_ctx)
                            });
                            let field_ty = args.get(1).and_then(|f_arg| {
                                self.validate_collection_field_arg(
                                    node_id,
                                    fname,
                                    elem_ty.as_ref(),
                                    f_arg,
                                    false,
                                    locals,
                                    api_ctx,
                                )
                            });
                            if let Some(arg2) = args.get(2) {
                                match fname.as_str() {
                                    "FILTER" => {
                                        self.validate_collection_match_arg(
                                            node_id,
                                            fname,
                                            field_ty.as_ref(),
                                            arg2,
                                            locals,
                                            api_ctx,
                                        );
                                    }
                                    "FILTER_CONTAINS" => {
                                        let q_ty = self.eval_expr(node_id, arg2, locals, api_ctx);
                                        if !matches!(
                                            q_ty,
                                            AionType::Str | AionType::Any | AionType::Unknown
                                        ) {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_TYPE_MISMATCH",
                                                    Phase::Checker,
                                                    format!(
                                                        "`FILTER_CONTAINS` query in `{node_id}` expects `str`, found `{q_ty}`"
                                                    ),
                                                    arg2.span,
                                                )
                                                .with_node_id(node_id)
                                                .with_expected("str")
                                                .with_found(q_ty.to_string()),
                                            );
                                        }
                                    }
                                    "SORT_BY" => {
                                        let dir_ty = self.eval_expr(node_id, arg2, locals, api_ctx);
                                        if !matches!(
                                            dir_ty,
                                            AionType::Str | AionType::Any | AionType::Unknown
                                        ) {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_TYPE_MISMATCH",
                                                    Phase::Checker,
                                                    format!(
                                                        "`SORT_BY` direction in `{node_id}` expects `str` (`\"asc\"` or `\"desc\"`), found `{dir_ty}`"
                                                    ),
                                                    arg2.span,
                                                )
                                                .with_node_id(node_id)
                                                .with_expected("\"asc\" | \"desc\"")
                                                .with_found(dir_ty.to_string()),
                                            );
                                        } else if let ExprKind::Str(dir_str) = &arg2.kind {
                                            if !dir_str.eq_ignore_ascii_case("asc")
                                                && !dir_str.eq_ignore_ascii_case("desc")
                                            {
                                                self.diagnostics.push(
                                                    Diagnostic::error(
                                                        "E_INVALID_PROP",
                                                        Phase::Checker,
                                                        format!(
                                                            "`SORT_BY` direction in `{node_id}` must be `\"asc\"` or `\"desc\"`, found `\"{dir_str}\"`"
                                                        ),
                                                        arg2.span,
                                                    )
                                                    .with_node_id(node_id)
                                                    .with_expected("asc | desc")
                                                    .with_found(dir_str.clone()),
                                                );
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            for arg in args.iter().skip(3) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::List(Box::new(elem_ty.unwrap_or(AionType::Any)));
                        }
                        "JSON_PARSE" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(raw) = args.first() {
                                self.check_std_arg_type(node_id, fname, raw, &AionType::Str, locals, api_ctx);
                            }
                            for arg in args.iter().skip(1) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Any;
                        }
                        "SUM" | "SUM_WHERE" => {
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
                                            expr.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(spec.signature.to_string())
                                        .with_found(format!("{} argument(s)", args.len())),
                                    );
                                }
                            }
                            let elem_ty = args.first().and_then(|first| {
                                self.validate_collection_list_arg(node_id, fname, first, locals, api_ctx)
                            });
                            if fname == "SUM" {
                                if let Some(field_arg) = args.get(1) {
                                    let _ = self.validate_collection_field_arg(
                                        node_id,
                                        fname,
                                        elem_ty.as_ref(),
                                        field_arg,
                                        true,
                                        locals,
                                        api_ctx,
                                    );
                                } else if let Some(ref et) = elem_ty {
                                    if !matches!(
                                        et,
                                        AionType::I32
                                            | AionType::F64
                                            | AionType::Any
                                            | AionType::Unknown
                                    ) {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "`SUM` without a field name in `{node_id}` requires `list<i32|f64>`, found `list<{et}>`"
                                                ),
                                                args[0].span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected("list<i32> | list<f64>")
                                            .with_found(format!("list<{et}>"))
                                            .with_fix_hint(
                                                "Pass a numeric field name as the second argument: `SUM(#S_list, \"amount\")`.",
                                            ),
                                        );
                                    }
                                }
                                for arg in args.iter().skip(2) {
                                    let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                                }
                            } else {
                                // SUM_WHERE(#S_list, sum_field, where_field, match_val)
                                if let Some(sum_field_arg) = args.get(1) {
                                    let _ = self.validate_collection_field_arg(
                                        node_id,
                                        fname,
                                        elem_ty.as_ref(),
                                        sum_field_arg,
                                        true,
                                        locals,
                                        api_ctx,
                                    );
                                }
                                let where_field_ty = args.get(2).and_then(|wf_arg| {
                                    self.validate_collection_field_arg(
                                        node_id,
                                        fname,
                                        elem_ty.as_ref(),
                                        wf_arg,
                                        false,
                                        locals,
                                        api_ctx,
                                    )
                                });
                                if let Some(match_arg) = args.get(3) {
                                    self.validate_collection_match_arg(
                                        node_id,
                                        fname,
                                        where_field_ty.as_ref(),
                                        match_arg,
                                        locals,
                                        api_ctx,
                                    );
                                }
                                for arg in args.iter().skip(4) {
                                    let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                                }
                            }
                            return AionType::F64;
                        }
                        "ROUND" | "MIN" | "MAX" | "CLAMP" | "ABS" | "FLOOR" | "CEIL" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for (idx, arg) in args.iter().enumerate() {
                                let expected = if fname == "ROUND" && idx == 1 {
                                    &AionType::I32
                                } else {
                                    &AionType::F64
                                };
                                self.check_std_arg_type(node_id, fname, arg, expected, locals, api_ctx);
                            }
                            return AionType::F64;
                        }
                        "TO_FLOAT" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::F64;
                        }
                        "COUNT" | "COUNT_WHERE" => {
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
                                            expr.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(spec.signature.to_string())
                                        .with_found(format!("{} argument(s)", args.len())),
                                    );
                                }
                            }
                            let elem_ty = args.first().and_then(|first| {
                                self.validate_collection_list_arg(node_id, fname, first, locals, api_ctx)
                            });
                            if fname == "COUNT_WHERE" {
                                let where_field_ty = args.get(1).and_then(|wf_arg| {
                                    self.validate_collection_field_arg(
                                        node_id,
                                        fname,
                                        elem_ty.as_ref(),
                                        wf_arg,
                                        false,
                                        locals,
                                        api_ctx,
                                    )
                                });
                                if let Some(match_arg) = args.get(2) {
                                    self.validate_collection_match_arg(
                                        node_id,
                                        fname,
                                        where_field_ty.as_ref(),
                                        match_arg,
                                        locals,
                                        api_ctx,
                                    );
                                }
                                for arg in args.iter().skip(3) {
                                    let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                                }
                            } else {
                                for arg in args.iter().skip(1) {
                                    let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                                }
                            }
                            return AionType::I32;
                        }
                        "LEN" | "TO_INT" => {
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
                                            expr.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(spec.signature.to_string())
                                        .with_found(format!("{} argument(s)", args.len())),
                                    );
                                }
                            }
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::I32;
                        }
                        "MAP_GET" => {
                            if args.len() < 2 || args.len() > 3 {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_ARG_COUNT",
                                        Phase::Checker,
                                        format!("`MAP_GET` expects 2..=3 arguments, found {}", args.len()),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected("MAP_GET(map, key, default?)".to_string())
                                    .with_found(format!("{} argument(s)", args.len())),
                                );
                            }
                            let mut default_ty = AionType::Any;
                            for (idx, arg) in args.iter().enumerate() {
                                let ty = self.eval_expr(node_id, arg, locals, api_ctx);
                                if idx == 2 && ty != AionType::Unknown {
                                    default_ty = ty;
                                }
                            }
                            return default_ty;
                        }
                        "REGEX_MATCH" | "REGEX_FIND" | "REGEX_REPLACE" => {
                            let expected_arity = if fname == "REGEX_REPLACE" { 3 } else { 2 };
                            if args.len() != expected_arity {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_ARG_COUNT",
                                        Phase::Checker,
                                        format!(
                                            "`{fname}` expects {expected_arity} arguments, found {}",
                                            args.len()
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(format!("{expected_arity} arguments"))
                                    .with_found(format!("{} arguments", args.len())),
                                );
                            }
                            if let Some(pat_arg) = args.get(1) {
                                if let ExprKind::Str(pat) = &pat_arg.kind {
                                    if let Err(err) = regex::Regex::new(pat) {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_INVALID_REGEX",
                                                Phase::Checker,
                                                format!("invalid regex pattern `{pat}` in `{fname}`: {err}"),
                                                pat_arg.span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected("valid regular expression pattern")
                                            .with_found(pat.clone())
                                            .with_fix_hint("Fix the regex syntax (Rust `regex` flavor)"),
                                        );
                                    }
                                }
                            }
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return match fname.as_str() {
                                "REGEX_MATCH" => AionType::Bool,
                                "REGEX_FIND" => AionType::List(Box::new(AionType::Str)),
                                _ => AionType::Str,
                            };
                        }
                        "SLEEP" => {
                            if args.len() != 1 {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_ARG_COUNT",
                                        Phase::Checker,
                                        format!("`SLEEP` expects 1 argument (milliseconds), found {}", args.len()),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected("1 argument (ms: i32)")
                                    .with_found(format!("{} arguments", args.len()))
                                    .with_fix_hint("Call SLEEP(1000) with duration in milliseconds"),
                                );
                            } else {
                                let arg_ty = self.eval_expr(node_id, &args[0], locals, api_ctx);
                                if !matches!(arg_ty, AionType::I32 | AionType::F64 | AionType::Any | AionType::Unknown) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!("`SLEEP` expects numeric milliseconds (`i32`), found `{arg_ty}`"),
                                            args[0].span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected("i32")
                                        .with_found(arg_ty.to_string())
                                        .with_fix_hint("Pass an integer number of milliseconds, e.g. SLEEP(1500)"),
                                    );
                                }
                            }
                            return AionType::Void;
                        }
                        "LOG" => {
                            if args.is_empty() || args.len() > 2 {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_ARG_COUNT",
                                        Phase::Checker,
                                        format!("`LOG` expects 1 or 2 arguments (msg, level?), found {}", args.len()),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected("1 or 2 arguments (msg: any, level?: str)")
                                    .with_found(format!("{} arguments", args.len()))
                                    .with_fix_hint("Call LOG(\"Procesando...\") or LOG(\"Advertencia\", \"WARN\")"),
                                );
                            } else {
                                let _ = self.eval_expr(node_id, &args[0], locals, api_ctx);
                                if let Some(lvl_arg) = args.get(1) {
                                    let lvl_ty = self.eval_expr(node_id, lvl_arg, locals, api_ctx);
                                    if !matches!(lvl_ty, AionType::Str | AionType::Any | AionType::Unknown) {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!("`LOG` level argument expects `str`, found `{lvl_ty}`"),
                                                lvl_arg.span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected("str")
                                            .with_found(lvl_ty.to_string())
                                            .with_fix_hint("Pass a string log level such as \"INFO\", \"WARN\", \"ERROR\", or \"DEBUG\""),
                                        );
                                    }
                                }
                            }
                            return AionType::Void;
                        }
                        _ => {}
                    }
                }
                let _ = self.eval_expr(node_id, callee, locals, api_ctx);
                for arg in args {
                    let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                }
                AionType::Any
            }
            ExprKind::Object(entries) => {
                for (_, val) in entries {
                    let _ = self.eval_expr(node_id, val, locals, api_ctx);
                }
                AionType::Map(Box::new(AionType::Str), Box::new(AionType::Any))
            }
            ExprKind::List(items) => {
                let mut elem_ty = AionType::Any;
                if let Some(first) = items.first() {
                    elem_ty = self.eval_expr(node_id, first, locals, api_ctx);
                }
                for item in items.iter().skip(1) {
                    let _ = self.eval_expr(node_id, item, locals, api_ctx);
                }
                AionType::List(Box::new(elem_ty))
            }
            ExprKind::Binary { op, left, right } => {
                let lty = self.eval_expr(node_id, left, locals, api_ctx);
                let rty = self.eval_expr(node_id, right, locals, api_ctx);
                match op {
                    BinaryOp::Eq
                    | BinaryOp::Ne
                    | BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge
                    | BinaryOp::And
                    | BinaryOp::Or => AionType::Bool,
                    BinaryOp::Add if lty == AionType::Str || rty == AionType::Str => AionType::Str,
                    BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div
                        if lty == AionType::F64 || rty == AionType::F64 =>
                    {
                        AionType::F64
                    }
                    _ => lty,
                }
            }
            ExprKind::Not(inner) => {
                let inner_ty = self.eval_expr(node_id, inner, locals, api_ctx);
                if inner_ty != AionType::Unknown
                    && inner_ty != AionType::Any
                    && inner_ty != AionType::Bool
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("unary `!` requires `bool`, found `{inner_ty}`"),
                            inner.span,
                        )
                        .with_node_id(node_id)
                        .with_expected("bool")
                        .with_found(inner_ty.to_string()),
                    );
                }
                AionType::Bool
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let cond_ty = self.eval_expr(node_id, cond, locals, api_ctx);
                if cond_ty != AionType::Unknown
                    && cond_ty != AionType::Any
                    && cond_ty != AionType::Bool
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("ternary condition requires `bool`, found `{cond_ty}`"),
                            cond.span,
                        )
                        .with_node_id(node_id)
                        .with_expected("bool")
                        .with_found(cond_ty.to_string())
                        .with_fix_hint("Use a boolean expression before `?` (e.g. `#S_ok ? \"OK\" : \"ERR\"`)."),
                    );
                }
                let then_ty = self.eval_expr(node_id, then_expr, locals, api_ctx);
                let else_ty = self.eval_expr(node_id, else_expr, locals, api_ctx);
                let numeric_pair = matches!(
                    (&then_ty, &else_ty),
                    (AionType::I32, AionType::F64) | (AionType::F64, AionType::I32)
                );
                if then_ty != AionType::Unknown
                    && then_ty != AionType::Any
                    && else_ty != AionType::Unknown
                    && else_ty != AionType::Any
                    && then_ty != else_ty
                    && !numeric_pair
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("ternary branches have incompatible types `{then_ty}` and `{else_ty}`"),
                            else_expr.span,
                        )
                        .with_node_id(node_id)
                        .with_expected(then_ty.to_string())
                        .with_found(else_ty.to_string()),
                    );
                }
                if then_ty == AionType::F64 || else_ty == AionType::F64 {
                    AionType::F64
                } else if then_ty != AionType::Unknown && then_ty != AionType::Any {
                    then_ty
                } else {
                    else_ty
                }
            }
        }
    }

    fn check_ctx_call(
        &mut self,
        node_id: &str,
        method: &str,
        args: &[Expr],
        span: Span,
        locals: &HashMap<String, AionType>,
        api_ctx: Option<&ApiNode>,
    ) -> AionType {
        for arg in args {
            let _ = self.eval_expr(node_id, arg, locals, api_ctx);
        }
        match method {
            "hdr" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.hdr` expects 1 argument (header name), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.hdr(name: str) -> str"),
                    );
                }
                AionType::Str
            }
            "get" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.get` expects 1 argument (key), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.get(key: str) -> any"),
                    );
                }
                AionType::Any
            }
            "set" => {
                if args.len() != 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.set` expects 2 arguments (key, value), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.set(key: str, value: any) -> void"),
                    );
                }
                AionType::Void
            }
            "param" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.param` expects 1 argument (route param name), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.param(name: str) -> str"),
                    );
                }
                AionType::Str
            }
            "query" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.query` expects 1 argument (query param name), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.query(name: str) -> str"),
                    );
                }
                AionType::Str
            }
            "raw_body" => {
                if !args.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.raw_body` expects 0 arguments, found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.raw_body() -> bytes"),
                    );
                }
                AionType::Bytes
            }
            "raw_body_str" => {
                if !args.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.raw_body_str` expects 0 arguments, found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.raw_body_str() -> str"),
                    );
                }
                AionType::Str
            }
            "is_cancelled" => {
                if !args.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.is_cancelled` expects 0 arguments, found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.is_cancelled() -> bool"),
                    );
                }
                AionType::Bool
            }
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_UNKNOWN_METHOD",
                        Phase::Checker,
                        format!("context `ctx` has no method `{other}`"),
                        span,
                    )
                    .with_node_id(node_id)
                    .with_expected("hdr, get, set, param, query, raw_body, raw_body_str, is_cancelled")
                    .with_found(other.to_string())
                    .with_fix_hint("Use one of `ctx.hdr(name)`, `ctx.get(key)`, `ctx.set(key, value)`, `ctx.param(name)`, or `ctx.query(name)`."),
                );
                AionType::Unknown
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_ext_call(
        &mut self,
        node_id: &str,
        alias: &str,
        method: &str,
        args: &[Expr],
        span: Span,
        locals: &HashMap<String, AionType>,
        api_ctx: Option<&ApiNode>,
    ) -> AionType {
        let arg_types: Vec<AionType> = args
            .iter()
            .map(|a| self.eval_expr(node_id, a, locals, api_ctx))
            .collect();

        let Some((ext_node, manifest_opt, _)) = self.ext_nodes.get(alias).copied() else {
            return AionType::Unknown;
        };

        let Some(manifest) = manifest_opt else {
            // Already reported E_EXT_NOT_FOUND in collect_symbols.
            return AionType::Unknown;
        };

        let Some(sig) = manifest.fns.get(method) else {
            let available: BTreeMap<&str, String> = manifest
                .fns
                .iter()
                .map(|(name, s)| (name.as_str(), s.format_signature(name)))
                .collect();
            let sig_list: Vec<String> = available.values().cloned().collect();
            let names_list: Vec<&str> = available.keys().copied().collect();

            self.diagnostics.push(
                Diagnostic::error(
                    "E_EXT_METHOD_NOT_FOUND",
                    Phase::Ext,
                    format!(
                        "method `{method}` does not exist on external module `{}@{}` (alias `{alias}`)",
                        ext_node.module_id, manifest.ver
                    ),
                    span,
                )
                .with_node_id(node_id)
                .with_expected(sig_list.join("; "))
                .with_found(format!("{alias}.{method}"))
                .with_fix_hint(format!(
                    "Replace `{alias}.{method}` with a valid method from `{}`: {}.",
                    manifest.id,
                    names_list.join(", ")
                )),
            );
            return AionType::Unknown;
        };

        let min_args = sig.args.iter().filter(|a| !a.opt).count();
        let max_args = sig.args.len();
        if args.len() < min_args || args.len() > max_args {
            self.diagnostics.push(
                Diagnostic::error(
                    "E_EXT_ARG_COUNT",
                    Phase::Ext,
                    format!(
                        "`{alias}.{method}` expects {min_args}..={max_args} argument(s), found {}",
                        args.len()
                    ),
                    span,
                )
                .with_node_id(node_id)
                .with_expected(sig.format_signature(method))
                .with_found(format!("{} argument(s)", args.len()))
                .with_fix_hint(format!(
                    "Update call to match `{}`.",
                    sig.format_signature(method)
                )),
            );
            return AionType::Unknown;
        }

        for (idx, (arg_expr, actual_ty)) in args.iter().zip(arg_types.iter()).enumerate() {
            let expected_spec = &sig.args[idx];
            if let Ok(mut expected_ty) = AionType::parse(&expected_spec.t) {
                attach_ext_alias(&mut expected_ty, alias);
                if *actual_ty != AionType::Unknown && !actual_ty.is_assignable_to(&expected_ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_EXT_ARG_TYPE",
                            Phase::Ext,
                            format!(
                                "argument `{}` (#{}) of `{alias}.{method}` expects `{}`, found `{}`",
                                expected_spec.n,
                                idx + 1,
                                expected_spec.t,
                                actual_ty
                            ),
                            arg_expr.span,
                        )
                        .with_node_id(node_id)
                        .with_expected(sig.format_signature(method))
                        .with_found(format!("{}: {}", expected_spec.n, actual_ty))
                        .with_fix_hint(format!(
                            "Pass a `{}` value for `{}` in `{alias}.{method}`.",
                            expected_spec.t, expected_spec.n
                        )),
                    );
                }
            }
        }

        let mut ret_ty = AionType::parse(&sig.ret).unwrap_or(AionType::Unknown);
        attach_ext_alias(&mut ret_ty, alias);
        ret_ty
    }

    fn check_ui_layout(&mut self) {
        if self.uis.is_empty() {
            return;
        }
        // Skip layout calculation if a UI cycle was already reported.
        if self
            .diagnostics
            .iter()
            .any(|d| d.code == "E_CIRCULAR_REF")
        {
            return;
        }

        let signals = aion_runtime_ui::SignalStore::from_program(self.program);
        for viewport in [
            aion_runtime_ui::Viewport::MOBILE,
            aion_runtime_ui::Viewport::DESKTOP,
        ] {
            if let Ok(layout_tree) =
                aion_runtime_ui::compute_layout(self.program, viewport, Some(&signals))
            {
                for issue in layout_tree.detect_overflows() {
                    let span = self
                        .uis
                        .get(&issue.child_id)
                        .map(|(_, s)| *s)
                        .unwrap_or_default();
                    let parent_desc = issue
                        .parent_id
                        .as_ref()
                        .map(|p| format!("container `{p}`"))
                        .unwrap_or_else(|| format!("viewport `{}`", issue.viewport_name));
                    let fix_hint = match &issue.parent_id {
                        Some(pid) => format!(
                            "Reduce `{}` size (currently {:.0}x{:.0}px) to fit within {:.0}x{:.0}px on {} viewport, use percentage width, or add `scroll` to `{pid}`.",
                            issue.child_id,
                            issue.child_width,
                            issue.child_height,
                            issue.container_width,
                            issue.container_height,
                            issue.viewport_name
                        ),
                        None => format!(
                            "Reduce `{}` size (currently {:.0}x{:.0}px) to fit within {:.0}x{:.0}px on {} viewport.",
                            issue.child_id,
                            issue.child_width,
                            issue.child_height,
                            issue.container_width,
                            issue.container_height,
                            issue.viewport_name
                        ),
                    };

                    let suggested_patch = if issue.axis == "vertical" {
                        issue.parent_id.as_ref().map(|pid| {
                            serde_json::json!({
                                "op": "SET_PROP",
                                "id": pid.as_str(),
                                "prop": "scroll",
                                "value": true
                            })
                        })
                    } else {
                        Some(serde_json::json!({
                            "op": "SET_PROP",
                            "id": issue.child_id.as_str(),
                            "prop": "w",
                            "value": (issue.container_width.floor() as i64).max(1)
                        }))
                    };

                    let mut diag = Diagnostic::error(
                        "E_UI_OVERFLOW",
                        Phase::Checker,
                        format!(
                            "UI node `{}` overflows {} ({}) on {} viewport ({:.0}x{:.0}px > {:.0}x{:.0}px)",
                            issue.child_id,
                            parent_desc,
                            issue.axis,
                            issue.viewport_name,
                            issue.child_width,
                            issue.child_height,
                            issue.container_width,
                            issue.container_height,
                        ),
                        span,
                    )
                    .with_node_id(issue.child_id.as_str())
                    .with_expected(format!(
                        "<= {:.0}x{:.0}px",
                        issue.container_width, issue.container_height
                    ))
                    .with_found(format!("{:.0}x{:.0}px", issue.child_width, issue.child_height))
                    .with_fix_hint(fix_hint);
                    if let Some(patch) = suggested_patch {
                        diag = diag.with_suggested_patch(patch);
                    }
                    self.diagnostics.push(diag);
                }
            }
        }
    }

    fn warn_if_sensitive_exposure(&mut self, node_id: &str, sink: &str, expr: &Expr) {
        let mut exposed: Vec<String> = Vec::new();
        self.collect_sensitive_refs_in_expr(expr, &mut exposed);
        for sig_id in exposed {
            self.diagnostics.push(
                Diagnostic::warning(
                    "W_SENSITIVE_EXPOSURE",
                    Phase::Checker,
                    format!(
                        "sensitive signal `{sig_id}` is exposed in `{sink}` on node `{node_id}`"
                    ),
                    expr.span,
                )
                .with_node_id(node_id)
                .with_expected("non-sensitive display message")
                .with_found(sig_id)
                .with_fix_hint(format!(
                    "Avoid interpolating or passing `@sensitive` signals into `{sink}` messages."
                )),
            );
        }
    }

    fn collect_sensitive_refs_in_expr(&self, expr: &Expr, out: &mut Vec<String>) {
        match &expr.kind {
            ExprKind::NodeRef(id) => {
                if let Some((sig, _)) = self.signals.get(id) {
                    if sig.sensitive && !out.contains(&id.as_str().to_string()) {
                        out.push(id.as_str().to_string());
                    }
                }
            }
            ExprKind::Str(s) => {
                let mut rest = s.as_str();
                while let Some(open) = rest.find('{') {
                    let after = &rest[open + 1..];
                    if let Some(close) = after.find('}') {
                        let inner = &after[..close];
                        let sig_name = inner.split('.').next().unwrap_or(inner);
                        if sig_name.starts_with("#S") {
                            let nid = NodeId::new(sig_name);
                            if let Some((sig, _)) = self.signals.get(&nid) {
                                if sig.sensitive && !out.contains(&sig_name.to_string()) {
                                    out.push(sig_name.to_string());
                                }
                            }
                        }
                        rest = &after[close + 1..];
                    } else {
                        break;
                    }
                }
            }
            ExprKind::Binary { left, right, .. } => {
                self.collect_sensitive_refs_in_expr(left, out);
                self.collect_sensitive_refs_in_expr(right, out);
            }
            ExprKind::Not(inner) => self.collect_sensitive_refs_in_expr(inner, out),
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                self.collect_sensitive_refs_in_expr(cond, out);
                self.collect_sensitive_refs_in_expr(then_expr, out);
                self.collect_sensitive_refs_in_expr(else_expr, out);
            }
            ExprKind::Call { args, .. } => {
                for a in args {
                    self.collect_sensitive_refs_in_expr(a, out);
                }
            }
            ExprKind::Member { object, .. } => self.collect_sensitive_refs_in_expr(object, out),
            ExprKind::List(items) => {
                for it in items {
                    self.collect_sensitive_refs_in_expr(it, out);
                }
            }
            ExprKind::Object(entries) => {
                for (_, v) in entries {
                    self.collect_sensitive_refs_in_expr(v, out);
                }
            }
            _ => {}
        }
    }
}

fn is_sensitive_signal_name(sig_id: &str) -> bool {
    let raw = sig_id
        .strip_prefix("#S_")
        .or_else(|| sig_id.strip_prefix("#S"))
        .unwrap_or(sig_id)
        .to_ascii_lowercase();
    if raw.is_empty() {
        return false;
    }
    const SENSITIVE_TOKENS: &[&str] = &[
        "password",
        "passwd",
        "pwd",
        "passphrase",
        "secret",
        "token",
        "jwt",
        "apikey",
        "pin",
        "cvv",
        "ssn",
        "privatekey",
    ];
    if matches!(
        raw.as_str(),
        "api_key" | "private_key" | "auth_token" | "access_token" | "refresh_token"
    ) {
        return true;
    }
    raw.split('_').any(|tok| SENSITIVE_TOKENS.contains(&tok))
}

fn attach_ext_alias(ty: &mut AionType, alias: &str) {
    match ty {
        AionType::ExtType { ext_alias, .. } => {
            *ext_alias = Some(alias.to_string());
        }
        AionType::List(inner) => attach_ext_alias(inner, alias),
        AionType::Map(k, v) => {
            attach_ext_alias(k, alias);
            attach_ext_alias(v, alias);
        }
        _ => {}
    }
}

fn is_valid_duration_str(s: &str) -> bool {
    let trimmed = s.trim();
    for suffix in ["ms", "s", "m", "h", "d"] {
        if let Some(num) = trimmed.strip_suffix(suffix) {
            return num.parse::<u64>().map(|v| v > 0).unwrap_or(false);
        }
    }
    false
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, &ac) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1)
                .min(curr[j] + 1)
                .min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

fn closest_match<'a>(needle: &str, candidates: &[&'a str], max_dist: usize) -> Option<&'a str> {
    let needle_lc = needle.to_ascii_lowercase();
    let mut best: Option<(&'a str, usize)> = None;
    let mut tied = false;
    for &cand in candidates {
        let d = levenshtein(&needle_lc, &cand.to_ascii_lowercase());
        if d > max_dist {
            continue;
        }
        match best {
            None => {
                best = Some((cand, d));
                tied = false;
            }
            Some((_, best_d)) if d < best_d => {
                best = Some((cand, d));
                tied = false;
            }
            Some((_, best_d)) if d == best_d => {
                tied = true;
            }
            _ => {}
        }
    }
    if tied {
        None
    } else {
        best.map(|(c, _)| c)
    }
}

fn canonical_ui_prop_alias(key: &str) -> Option<&'static str> {
    match key.to_ascii_lowercase().as_str() {
        "width" => Some("w"),
        "height" => Some("h"),
        "background" | "background_color" | "bgcolor" => Some("bg"),
        "radius" | "border_radius" => Some("r"),
        "padding" => Some("pad"),
        "padding_x" | "px" => Some("pad_x"),
        "padding_y" | "py" => Some("pad_y"),
        "direction" => Some("dir"),
        "font_size" => Some("size"),
        "font_weight" => Some("weight"),
        "scrollable" => Some("scroll"),
        "max_width" => Some("max_w"),
        _ => None,
    }
}

fn std_icon_alias(icon: &str) -> Option<&'static str> {
    match icon.to_ascii_lowercase().as_str() {
        "delete" | "remove" | "bin" => Some("trash"),
        "plus" => Some("add"),
        "gear" | "cog" => Some("settings"),
        "cancel" | "x" => Some("close"),
        "pencil" => Some("edit"),
        _ => None,
    }
}

fn mark_let_mutable_in_stmts(stmts: &mut [Stmt], target: &str) -> bool {
    for stmt in stmts.iter_mut() {
        match stmt {
            Stmt::Let { name, mutable, .. } if name == target => {
                *mutable = true;
                return true;
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                if mark_let_mutable_in_stmts(then_body, target) {
                    return true;
                }
                if let Some(eb) = else_body {
                    if mark_let_mutable_in_stmts(eb, target) {
                        return true;
                    }
                }
            }
            Stmt::For { body, .. } => {
                if mark_let_mutable_in_stmts(body, target) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn normalize_canvas_cmd_expr(expr: &mut Expr) -> bool {
    let mut changed = false;
    match &mut expr.kind {
        ExprKind::Object(entries) => {
            let has_op = entries.iter().any(|(k, _)| k == "op");
            if !has_op {
                let mut detected_op: Option<String> = None;
                for (k, v) in entries.iter_mut() {
                    if k == "type" || k == "kind" {
                        if let ExprKind::Str(s) = &v.kind {
                            if aion_ast::canvas_op_spec(s).is_some() {
                                *k = "op".to_string();
                                detected_op = Some(s.clone());
                                changed = true;
                                break;
                            }
                        }
                    }
                }
                if let Some(op_val) = detected_op {
                    if op_val == "circle" || op_val == "arc" {
                        let has_cx = entries.iter().any(|(k, _)| k == "cx");
                        let has_cy = entries.iter().any(|(k, _)| k == "cy");
                        let has_r = entries.iter().any(|(k, _)| k == "r");
                        for (k, _) in entries.iter_mut() {
                            if k == "x" && !has_cx {
                                *k = "cx".to_string();
                                changed = true;
                            } else if k == "y" && !has_cy {
                                *k = "cy".to_string();
                                changed = true;
                            } else if k == "radius" && !has_r {
                                *k = "r".to_string();
                                changed = true;
                            }
                        }
                    }
                }
            }
        }
        ExprKind::List(items) => {
            for it in items {
                if normalize_canvas_cmd_expr(it) {
                    changed = true;
                }
            }
        }
        _ => {}
    }
    changed
}

fn normalize_canvas_cmds_in_action(action: &mut EventAction) -> bool {
    let mut changed = false;
    match action {
        EventAction::Set { value, .. } => {
            changed |= normalize_canvas_cmd_expr(value);
        }
        EventAction::Generic { name, args } if name == "PUSH" || name == "SETAT" => {
            for a in args.iter_mut().skip(1) {
                changed |= normalize_canvas_cmd_expr(a);
            }
        }
        EventAction::Block { actions } => {
            for a in actions {
                changed |= normalize_canvas_cmds_in_action(a);
            }
        }
        _ => {}
    }
    changed
}

fn suggest_prefixed_node_id(node_id: &str, module_stem: &str) -> String {
    let clean_stem: String = module_stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    let stem = if clean_stem.is_empty() {
        "mod".to_string()
    } else {
        clean_stem.to_ascii_lowercase()
    };
    if let Some((prefix, rest)) = node_id.split_once('_') {
        format!("{prefix}_{stem}_{rest}")
    } else {
        format!("{node_id}_{stem}")
    }
}

fn normalize_canvas_cmds_in_node(node: &mut aion_ast::FlatNode) -> bool {
    let mut changed = false;
    match &mut node.kind {
        NodeKind::Signal(sig) => {
            changed |= normalize_canvas_cmd_expr(&mut sig.init);
        }
        NodeKind::Ui(ui) => {
            for ev in &mut ui.events {
                changed |= normalize_canvas_cmds_in_action(&mut ev.action);
            }
        }
        NodeKind::Action(act) => {
            for a in &mut act.actions {
                changed |= normalize_canvas_cmds_in_action(a);
            }
        }
        _ => {}
    }
    changed
}
=======
use std::collections::{BTreeMap, HashMap, HashSet};

use aion_ast::{
    ActionNode, AionType, ApiNode, ApiOutput, BinaryOp, CfgVar, ComputedNode, Diagnostic,
    DiagnosticReport, EventAction, Expr, ExprKind, ExtNode, FlowControl, FnNode, JobNode,
    ModelNode, MwNode, NodeId, NodeKind, NodePrefix, Phase, Program, PropValue, SignalNode, Span,
    SrvNode, Stmt, TaskNode, UiArg, UiBody, UiNode,
};
use aion_ext::{ExtManifest, ExtRegistry};

/// Checks a parsed AION [`Program`] against type rules, cycle constraints, `#EXT` ABI manifests,
/// mandatory `@err` handlers on `#API` calls, `#C`/`#ACT`/`#CMP` semantics, strict booleans,
/// `CANVAS` op schemas, and Taffy UI layout overflow.
pub fn check_program(program: &Program, registry: &ExtRegistry) -> DiagnosticReport {
    let mut pre_diags = Vec::new();
    let expanded = match aion_ast::expand_components(program) {
        Ok(p) => p,
        Err(diags) => {
            pre_diags = diags;
            program.clone()
        }
    };
    let mut checker = Checker::new(&expanded, registry);
    checker.diagnostics.extend(pre_diags);
    checker.run();
    collect_positional_ui_warnings(program, &mut checker.diagnostics);
    collect_orphan_ui_warnings(program, &mut checker.diagnostics);
    DiagnosticReport::from_diagnostics(checker.diagnostics)
}

/// Emits `W_POSITIONAL_UI_ARGS` deprecation warnings (with deterministic `UPSERT` patches)
/// on top-level UI nodes and `#CMP` definitions that still use legacy positional UI arguments.
fn collect_positional_ui_warnings(program: &Program, diagnostics: &mut Vec<Diagnostic>) {
    for node in &program.nodes {
        match &node.kind {
            NodeKind::Ui(ui) if aion_ast::has_positional_ui_args(ui) => {
                let Some(spec) = aion_ast::base_widget_spec(&ui.widget) else {
                    continue;
                };
                let mut canonical_code = String::new();
                aion_ast::format_flat_node(node, &mut canonical_code);
                let pos_count = ui
                    .args
                    .iter()
                    .filter(|a| !matches!(a, UiArg::Named { .. }))
                    .count();
                diagnostics.push(
                    Diagnostic::warning(
                        "W_POSITIONAL_UI_ARGS",
                        Phase::Checker,
                        format!(
                            "UI node `{}` uses deprecated positional arguments on `{}`; use canonical `key:value` properties",
                            node.id, spec.name
                        ),
                        node.span,
                    )
                    .with_node_id(node.id.as_str())
                    .with_expected(spec.canonical_syntax)
                    .with_found(format!(
                        "{pos_count} positional argument(s) on `{}`",
                        ui.widget
                    ))
                    .with_fix_hint(format!(
                        "Run `aion fmt --write` or apply `suggested_patch` to rewrite `{}` with explicit `key:value` properties ({}).",
                        node.id,
                        spec.positional_keys.join(", ")
                    ))
                    .with_suggested_patch(serde_json::json!({
                        "op": "UPSERT",
                        "code": canonical_code
                    })),
                );
            }
            NodeKind::Component(cmp) => {
                let positional_inner: Vec<&str> = cmp
                    .nodes
                    .iter()
                    .filter_map(|inner| match &inner.kind {
                        NodeKind::Ui(ui) if aion_ast::has_positional_ui_args(ui) => {
                            Some(inner.id.as_str())
                        }
                        _ => None,
                    })
                    .collect();
                if !positional_inner.is_empty() {
                    let mut canonical_code = String::new();
                    aion_ast::format_flat_node(node, &mut canonical_code);
                    diagnostics.push(
                        Diagnostic::warning(
                            "W_POSITIONAL_UI_ARGS",
                            Phase::Checker,
                            format!(
                                "component `{}` uses deprecated positional UI arguments in {}; use canonical `key:value` properties",
                                node.id,
                                positional_inner.join(", ")
                            ),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_expected("explicit key:value UI properties inside #CMP")
                        .with_found(positional_inner.join(", "))
                        .with_fix_hint(format!(
                            "Run `aion fmt --write` or apply `suggested_patch` to rewrite `{}` with canonical `key:value` properties.",
                            node.id
                        ))
                        .with_suggested_patch(serde_json::json!({
                            "op": "UPSERT",
                            "code": canonical_code
                        })),
                    );
                }
            }
            _ => {}
        }
    }
}

/// Emits `W_ORPHAN_UI_NODE` warnings (with deterministic `DEL` patches) for top-level UI nodes
/// that are never referenced by any container, `ROUTER`, or `NAV(...)` action when a `ROOT` exists.
fn collect_orphan_ui_warnings(program: &Program, diagnostics: &mut Vec<Diagnostic>) {
    let has_root = program
        .nodes
        .iter()
        .any(|n| matches!(&n.kind, NodeKind::Ui(ui) if ui.widget == "ROOT"));
    if !has_root {
        return;
    }

    fn walk_action_refs(action: &EventAction, refs: &mut HashSet<NodeId>) {
        match action {
            EventAction::Generic { name, args } if name == "NAV" => {
                if let Some(Expr {
                    kind: ExprKind::NodeRef(target),
                    ..
                }) = args.first()
                {
                    refs.insert(target.clone());
                }
            }
            EventAction::Block { actions } => {
                for s in actions {
                    walk_action_refs(s, refs);
                }
            }
            _ => {}
        }
    }

    let mut referenced: HashSet<NodeId> = HashSet::new();

    for node in &program.nodes {
        match &node.kind {
            NodeKind::Ui(ui) => {
                if let UiBody::Children(children) = &ui.body {
                    for child in children {
                        referenced.insert(child.clone());
                    }
                }
                for arg in &ui.args {
                    match arg {
                        UiArg::NodeRef(id) => {
                            referenced.insert(id.clone());
                        }
                        UiArg::Named { value, .. } => {
                            if let UiArg::NodeRef(id) = value.as_ref() {
                                referenced.insert(id.clone());
                            }
                        }
                        _ => {}
                    }
                }
                for ev in &ui.events {
                    walk_action_refs(&ev.action, &mut referenced);
                }
            }
            NodeKind::Action(act) => {
                for a in &act.actions {
                    walk_action_refs(a, &mut referenced);
                }
            }
            _ => {}
        }
    }

    for node in &program.nodes {
        if let NodeKind::Ui(ui) = &node.kind {
            if ui.widget == "ROOT" || ui.widget == "MODAL" {
                continue;
            }
            if !referenced.contains(&node.id) {
                diagnostics.push(
                    Diagnostic::warning(
                        "W_ORPHAN_UI_NODE",
                        Phase::Checker,
                        format!(
                            "UI node `{}` (`{}`) is never referenced by any container, ROUTER, or NAV action",
                            node.id, ui.widget
                        ),
                        node.span,
                    )
                    .with_node_id(node.id.as_str())
                    .with_fix_hint(format!(
                        "Attach `{}` as a child of a container (e.g. `#N_root` or a `FLEX`/`ROUTER`), or remove it if unused.",
                        node.id
                    ))
                    .with_suggested_patch(serde_json::json!({
                        "op": "DEL",
                        "id": node.id.as_str()
                    })),
                );
            }
        }
    }
}

/// Checks a parsed [`Program`] and returns `Ok(())` or a JSON-formatted error report string.
pub fn check_to_json_report(program: &Program, registry: &ExtRegistry) -> Result<(), String> {
    let report = check_program(program, registry);
    if report.ok {
        Ok(())
    } else {
        Err(report
            .to_json_pretty()
            .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"{e}\"}}")))
    }
}

struct Checker<'a> {
    program: &'a Program,
    registry: &'a ExtRegistry,
    diagnostics: Vec<Diagnostic>,
    cfg_vars: HashMap<String, AionType>,
    ext_nodes: HashMap<String, (&'a ExtNode, Option<&'a ExtManifest>, Span)>,
    srvs: HashMap<NodeId, (&'a SrvNode, Span)>,
    mws: HashMap<NodeId, (&'a MwNode, Span)>,
    models: HashMap<NodeId, (&'a ModelNode, Span)>,
    apis: HashMap<NodeId, (&'a ApiNode, Span)>,
    fns: HashMap<NodeId, (&'a FnNode, Span)>,
    jobs: HashMap<NodeId, (&'a JobNode, Span)>,
    tasks: HashMap<NodeId, (&'a TaskNode, Span)>,
    signals: HashMap<NodeId, (&'a SignalNode, Span)>,
    computed: HashMap<NodeId, (&'a ComputedNode, Span)>,
    actions: HashMap<NodeId, (&'a ActionNode, Span)>,
    uis: HashMap<NodeId, (&'a UiNode, Span)>,
    canvas_signals: HashSet<NodeId>,
}

impl<'a> Checker<'a> {
    fn new(program: &'a Program, registry: &'a ExtRegistry) -> Self {
        Self {
            program,
            registry,
            diagnostics: Vec::new(),
            cfg_vars: HashMap::new(),
            ext_nodes: HashMap::new(),
            srvs: HashMap::new(),
            mws: HashMap::new(),
            models: HashMap::new(),
            apis: HashMap::new(),
            fns: HashMap::new(),
            jobs: HashMap::new(),
            tasks: HashMap::new(),
            signals: HashMap::new(),
            computed: HashMap::new(),
            actions: HashMap::new(),
            uis: HashMap::new(),
            canvas_signals: HashSet::new(),
        }
    }

    fn run(&mut self) {
        self.collect_symbols();
        self.check_circular_ui_refs();
        self.check_circular_model_refs();
        self.check_circular_computed_refs();
        self.check_circular_action_refs();
        self.check_signals();
        self.check_computed_signals();
        self.check_actions();
        self.check_servers();
        self.check_middlewares();
        self.check_fns();
        self.check_apis();
        self.check_jobs();
        self.check_tasks();
        self.check_ui_nodes();
        self.check_canvas_signal_inits();
        self.check_ui_layout();
    }

    fn signal_or_computed_ty(&self, id: &NodeId) -> Option<&'a AionType> {
        if let Some((sig, _)) = self.signals.get(id) {
            Some(&sig.ty)
        } else if let Some((comp, _)) = self.computed.get(id) {
            Some(&comp.ty)
        } else {
            None
        }
    }

    fn collect_symbols(&mut self) {
        let mut seen_ids: HashMap<NodeId, Option<String>> = HashMap::new();

        for node in &self.program.nodes {
            if let Some(first_file) = seen_ids.get(&node.id) {
                let (msg, fix_hint) = match (first_file.as_deref(), node.source_file.as_deref()) {
                    (Some(f1), Some(f2)) if f1 != f2 => {
                        let stem = std::path::Path::new(f2)
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("mod");
                        let suggested_id = suggest_prefixed_node_id(node.id.as_str(), stem);
                        (
                            format!(
                                "duplicate node id `{}` (declared in `{f1}` and `{f2}`)",
                                node.id
                            ),
                            format!(
                                "Prefix module-local IDs in `{f2}` with `{stem}_` (e.g. `{suggested_id}`) to keep 1:1 literal traceability across `#USE` files."
                            ),
                        )
                    }
                    (_, Some(f2)) => (
                        format!("duplicate node id `{}` in `{f2}`", node.id),
                        format!(
                            "Rename or remove the duplicate declaration of `{}` in `{f2}`.",
                            node.id
                        ),
                    ),
                    _ => (
                        format!("duplicate node id `{}`", node.id),
                        format!(
                            "Rename or remove the duplicate declaration of `{}`.",
                            node.id
                        ),
                    ),
                };
                self.diagnostics.push(
                    Diagnostic::error("E_DUPLICATE_NODE", Phase::Checker, msg, node.span)
                        .with_node_id(node.id.as_str())
                        .with_fix_hint(fix_hint),
                );
                continue;
            }
            seen_ids.insert(node.id.clone(), node.source_file.clone());

            match &node.kind {
                NodeKind::Cfg(cfg) => {
                    for var in &cfg.vars {
                        self.cfg_vars.insert(var.name.clone(), var.ty.clone());
                    }
                }
                NodeKind::Ext(ext) => {
                    let manifest = self.registry.resolve(&ext.module_id, &ext.version_req);
                    if manifest.is_none() {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_EXT_NOT_FOUND",
                                Phase::Ext,
                                format!(
                                    "external module `{}@{}` (alias `{}`) was not found in registry",
                                    ext.module_id, ext.version_req, ext.alias
                                ),
                                node.span,
                            )
                            .with_node_id(node.id.as_str())
                            .with_found(ext.raw_spec.clone())
                            .with_fix_hint(format!(
                                "Register an ABI manifest for `{}@{}` or update `#EXT:{}` to an available version.",
                                ext.module_id, ext.version_req, ext.alias
                            )),
                        );
                    }
                    self.ext_nodes
                        .insert(ext.alias.clone(), (ext, manifest, node.span));
                }
                NodeKind::Use(_) => {}
                NodeKind::Srv(srv) => {
                    self.srvs.insert(node.id.clone(), (srv, node.span));
                }
                NodeKind::Mw(mw) => {
                    self.mws.insert(node.id.clone(), (mw, node.span));
                }
                NodeKind::Model(m) => {
                    self.models.insert(node.id.clone(), (m, node.span));
                }
                NodeKind::Api(api) => {
                    self.apis.insert(node.id.clone(), (api, node.span));
                }
                NodeKind::Fn(f) => {
                    self.fns.insert(node.id.clone(), (f, node.span));
                }
                NodeKind::Job(job) => {
                    self.jobs.insert(node.id.clone(), (job, node.span));
                }
                NodeKind::Task(task) => {
                    self.tasks.insert(node.id.clone(), (task, node.span));
                }
                NodeKind::Signal(sig) => {
                    self.signals.insert(node.id.clone(), (sig, node.span));
                }
                NodeKind::Computed(comp) => {
                    self.computed.insert(node.id.clone(), (comp, node.span));
                }
                NodeKind::Action(act) => {
                    self.actions.insert(node.id.clone(), (act, node.span));
                }
                NodeKind::Component(_) => {}
                NodeKind::Ui(ui) => {
                    if ui.widget == "CANVAS" {
                        if let Some(UiArg::NodeRef(sig_id)) = ui.get_arg("bind", 3) {
                            self.canvas_signals.insert(sig_id.clone());
                        }
                    }
                    self.uis.insert(node.id.clone(), (ui, node.span));
                }
            }
        }
    }

    fn check_circular_ui_refs(&mut self) {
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

    fn check_circular_model_refs(&mut self) {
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

    fn check_signals(&mut self) {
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

    fn check_circular_computed_refs(&mut self) {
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

    fn check_circular_action_refs(&mut self) {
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
                EventAction::Block { actions } => {
                    for a in actions {
                        collect_run_targets(a, out);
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

    fn check_computed_signals(&mut self) {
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

    fn check_actions(&mut self) {
        let empty_locals = HashMap::new();
        for node in &self.program.nodes {
            if let NodeKind::Action(act) = &node.kind {
                for action in &act.actions {
                    self.check_ui_event_action(
                        node.id.as_str(),
                        "action",
                        action,
                        node.span,
                        true,
                        &empty_locals,
                    );
                }
            }
        }
    }

    fn action_contains_api_call(&self, action: &EventAction, visited: &mut HashSet<NodeId>) -> bool {
        match action {
            EventAction::Call { .. } => true,
            EventAction::Block { actions } => actions
                .iter()
                .any(|a| self.action_contains_api_call(a, visited)),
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

    fn check_canvas_signal_inits(&mut self) {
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

    fn validate_canvas_cmd_expr(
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

    fn check_std_arity(&mut self, node_id: &str, fname: &str, args: &[Expr], span: Span) {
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

    fn check_std_arg_type(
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

    fn validate_collection_list_arg(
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

    fn validate_collection_field_arg(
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
                    AionType::I32 | AionType::F64 | AionType::Any | AionType::Unknown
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

    fn validate_collection_match_arg(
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
    fn check_expr_compatible(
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
                    if !provided.contains(fdef.name.as_str()) {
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

    fn check_middlewares(&mut self) {
        for node in &self.program.nodes {
            if let NodeKind::Mw(mw) = &node.kind {
                let mut locals = HashMap::new();
                let mut mut_locals = HashSet::new();
                locals.insert(mw.ctx_param.clone(), AionType::Named("__ctx__".to_string()));
                for stmt in &mw.body {
                    self.check_stmt(node.id.as_str(), stmt, &mut locals, &mut mut_locals, None, false, None);
                }
                let has_flow = Self::stmts_always_terminate_mw(&mw.body);
                if !has_flow {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_MW_MISSING_FLOW",
                            Phase::Checker,
                            format!(
                                "middleware `{}` must terminate with `-> NEXT` or `-> ERR(...)` on all control-flow paths",
                                node.id
                            ),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_expected("-> NEXT | -> ERR(status, msg)")
                        .with_fix_hint(format!(
                            "Ensure every path (including `if`/`else` branches) in `{}` ends with `-> NEXT` or `-> ERR(status, msg)`.",
                            node.id
                        )),
                    );
                }
            }
        }
    }

    fn stmts_always_terminate_mw(stmts: &[Stmt]) -> bool {
        for stmt in stmts {
            match stmt {
                Stmt::Expr {
                    flow: Some(FlowControl::Next | FlowControl::Err(_)),
                    ..
                } => return true,
                Stmt::If {
                    then_body,
                    else_body: Some(else_stmts),
                    ..
                } => {
                    if Self::stmts_always_terminate_mw(then_body)
                        && Self::stmts_always_terminate_mw(else_stmts)
                    {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    fn check_apis(&mut self) {
        let mut seen_routes: HashMap<(String, String, String), String> = HashMap::new();
        for node in &self.program.nodes {
            if let NodeKind::Api(api) = &node.kind {
                let route_key = (
                    api.srv_ref.to_string(),
                    format!("{:?}", api.method),
                    api.path.trim_end_matches('/').to_string(),
                );
                if let Some(prev_id) = seen_routes.get(&route_key) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_DUPLICATE_ROUTE",
                            Phase::Checker,
                            format!(
                                "endpoint `{}` duplicates route {:?} `{}` on `{}` (already defined by `{prev_id}`)",
                                node.id, api.method, api.path, api.srv_ref
                            ),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_found(format!("{:?} {}", api.method, api.path))
                        .with_fix_hint(format!(
                            "Use a distinct HTTP method or route path on `{}`, or merge with `{prev_id}`.",
                            api.srv_ref
                        )),
                    );
                } else {
                    seen_routes.insert(route_key, node.id.to_string());
                }

                if !self.srvs.contains_key(&api.srv_ref) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_NODE",
                            Phase::Checker,
                            format!(
                                "endpoint `{}` references undefined server `{}`",
                                node.id, api.srv_ref
                            ),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_fix_hint(format!("Declare `{}` (e.g. `{}:HTTP[port:8080]`).", api.srv_ref, api.srv_ref)),
                    );
                }

                for mw_id in &api.middlewares {
                    if !self.mws.contains_key(mw_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!(
                                    "endpoint `{}` references undefined middleware `{}`",
                                    node.id, mw_id
                                ),
                                node.span,
                            )
                            .with_node_id(node.id.as_str())
                            .with_fix_hint(format!("Declare middleware `{mw_id}` or remove it from `{}`.", node.id)),
                        );
                    }
                }

                if let Some(ApiOutput::ModelRef(model_id)) = &api.output {
                    if !self.models.contains_key(model_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!(
                                    "endpoint `{}` OUT references undefined model `{}`",
                                    node.id, model_id
                                ),
                                node.span,
                            )
                            .with_node_id(node.id.as_str())
                            .with_fix_hint(format!("Declare model `{model_id}` before referencing it in `OUT{{{model_id}}}`.")),
                        );
                    }
                }

                let mut locals = HashMap::new();
                let mut mut_locals = HashSet::new();
                locals.insert("ctx".to_string(), AionType::Named("__ctx__".to_string()));
                locals.insert("in".to_string(), AionType::Named("__api_in__".to_string()));
                for stmt in &api.body {
                    self.check_stmt(node.id.as_str(), stmt, &mut locals, &mut mut_locals, Some(api), false, None);
                }
            }
        }
    }

    fn check_fns(&mut self) {
        for node in &self.program.nodes {
            if let NodeKind::Fn(f) = &node.kind {
                let mut locals = HashMap::new();
                let mut mut_locals = HashSet::new();
                locals.insert("ctx".to_string(), AionType::Named("__ctx__".to_string()));
                for p in &f.params {
                    locals.insert(p.name.clone(), p.ty.clone());
                }
                let expected_ret = if f.ret_ty == AionType::Void {
                    None
                } else {
                    Some(&f.ret_ty)
                };
                for stmt in &f.body {
                    self.check_stmt(
                        node.id.as_str(),
                        stmt,
                        &mut locals,
                        &mut mut_locals,
                        None,
                        false,
                        expected_ret,
                    );
                }
                if f.ret_ty != AionType::Void && !Self::stmts_always_return(&f.body) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_FN_MISSING_RETURN",
                            Phase::Checker,
                            format!(
                                "function `{}` declares return type `{}` but does not return via `-> RET` on all paths",
                                node.id, f.ret_ty
                            ),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_expected(format!("<{}> -> RET", f.ret_ty))
                        .with_fix_hint(format!(
                            "Ensure every control-flow path in `{}` ends with `<expr> -> RET`.",
                            node.id
                        )),
                    );
                }
            }
        }
    }

    fn stmts_always_return(stmts: &[Stmt]) -> bool {
        for stmt in stmts {
            match stmt {
                Stmt::Expr {
                    flow: Some(FlowControl::Ret | FlowControl::Err(_)),
                    ..
                } => return true,
                Stmt::If {
                    then_body,
                    else_body: Some(else_stmts),
                    ..
                } => {
                    if Self::stmts_always_return(then_body) && Self::stmts_always_return(else_stmts)
                    {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    fn check_servers(&mut self) {
        for node in &self.program.nodes {
            if let NodeKind::Srv(srv) = &node.kind {
                if srv.protocol.eq_ignore_ascii_case("REMOTE") {
                    let mut has_url = false;
                    for prop in &srv.props {
                        match prop.key.as_str() {
                            "url" => match &prop.value {
                                PropValue::Str(u)
                                    if u.starts_with("http://") || u.starts_with("https://") =>
                                {
                                    has_url = true;
                                }
                                _ => {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_PROP",
                                            Phase::Checker,
                                            format!(
                                                "remote server `{}` `url` must be an http:// or https:// string",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("http(s)://... string")
                                        .with_fix_hint("Use e.g. url:\"https://api.example.com\""),
                                    );
                                }
                            },
                            "auth" => match &prop.value {
                                PropValue::Str(_) => {}
                                PropValue::Ident(sig) if sig.starts_with("#S") => {
                                    let sig_id = NodeId::new(sig.clone());
                                    if !self.signals.contains_key(&sig_id)
                                        && !self.computed.contains_key(&sig_id)
                                    {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_UNKNOWN_NODE",
                                                Phase::Checker,
                                                format!(
                                                    "remote server `{}` `auth` references undefined signal `{sig}`",
                                                    node.id
                                                ),
                                                prop.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_fix_hint(format!("Declare `{sig}:str = \"\"` before referencing it in `auth:{sig}`.")),
                                        );
                                    }
                                }
                                _ => {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_PROP",
                                            Phase::Checker,
                                            format!(
                                                "remote server `{}` `auth` must be a signal (`#S_token`) or header string",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("#S_<id> | string")
                                        .with_fix_hint("Use e.g. auth:#S_token or auth:\"Bearer {#S_token}\""),
                                    );
                                }
                            },
                            other => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!("remote server `{}` has unknown property `{other}`", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("url, auth")
                                    .with_found(other.to_string()),
                                );
                            }
                        }
                    }
                    if !has_url {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_MISSING_PROP",
                                Phase::Checker,
                                format!("remote server `{}` requires a `url` property", node.id),
                                node.span,
                            )
                            .with_node_id(node.id.as_str())
                            .with_expected("url:\"https://...\"")
                            .with_fix_hint(format!(
                                "Add `url:\"https://api.example.com\"` to `{}:REMOTE[...]`.",
                                node.id
                            )),
                        );
                    }
                    continue;
                }

                for prop in &srv.props {
                    match prop.key.as_str() {
                        "port" => match prop.value {
                            PropValue::Int(p) if (1..=65535).contains(&p) => {}
                            _ => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!("server `{}` `port` must be an integer between 1 and 65535", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("integer 1..=65535")
                                    .with_fix_hint("Use e.g. port:8080"),
                                );
                            }
                        },
                        "proto" => {
                            if !matches!(prop.value, PropValue::Bool(_)) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!("server `{}` `proto` must be `on` or `off`", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("on | off")
                                    .with_fix_hint("Use proto:on or proto:off"),
                                );
                            }
                        }
                        "mode" => {
                            let val = match &prop.value {
                                PropValue::Str(s) | PropValue::Ident(s) => s.as_str(),
                                _ => "",
                            };
                            if !matches!(val, "debug" | "prod" | "release") {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!("server `{}` has invalid `mode` `{val}`", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("debug | prod")
                                    .with_found(val.to_string())
                                    .with_fix_hint("Use mode:debug (request logs on) or mode:prod (silent in production)"),
                                );
                            }
                        }
                        other => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_INVALID_PROP",
                                    Phase::Checker,
                                    format!("server `{}` has unknown property `{other}`", node.id),
                                    prop.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("port, proto, mode")
                                .with_found(other.to_string()),
                            );
                        }
                    }
                }
            }
        }
    }

    fn check_jobs(&mut self) {
        let defined_jobs: HashSet<&str> = self
            .program
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                NodeKind::Job(_) => Some(n.id.as_str()),
                _ => None,
            })
            .collect();

        for node in &self.program.nodes {
            if let NodeKind::Job(job) = &node.kind {
                let kind_upper = job.kind.to_ascii_uppercase();
                let mut has_schedule = false;
                let mut has_interval = false;
                for prop in &job.props {
                    match prop.key.as_str() {
                        "schedule" => {
                            has_schedule = true;
                            if let PropValue::Str(s) = &prop.value {
                                let parts: Vec<&str> = s.split_whitespace().collect();
                                if parts.len() != 5 && parts.len() != 6 {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_CRON",
                                            Phase::Checker,
                                            format!(
                                                "job `{}` has invalid cron schedule `{s}` (expected 5 or 6 whitespace-separated fields)",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("5-field or 6-field cron expression, e.g. \"30 12 */2 * *\"")
                                        .with_found(s.clone()),
                                    );
                                }
                            } else {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_CRON",
                                        Phase::Checker,
                                        format!("job `{}` `schedule` must be a string literal", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str()),
                                );
                            }
                        }
                        "interval" => {
                            has_interval = true;
                            if let PropValue::Str(s) = &prop.value {
                                if !is_valid_duration_str(s) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_DURATION",
                                            Phase::Checker,
                                            format!(
                                                "job `{}` has invalid interval `{s}` (expected e.g. \"30s\", \"15m\", \"12h\", \"1d\")",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("<positive_int>(ms|s|m|h|d)")
                                        .with_found(s.clone()),
                                    );
                                }
                            } else {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_DURATION",
                                        Phase::Checker,
                                        format!("job `{}` `interval` must be a string literal", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str()),
                                );
                            }
                        }
                        "overlap" => {
                            let val = match &prop.value {
                                PropValue::Str(s) | PropValue::Ident(s) => s.as_str(),
                                _ => "",
                            };
                            if !matches!(val, "skip" | "cancel_prev" | "allow") {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!(
                                            "job `{}` has invalid `overlap` policy `{val}`",
                                            node.id
                                        ),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("skip | cancel_prev | allow")
                                    .with_found(val.to_string()),
                                );
                            }
                        }
                        "cancels" => {
                            let raw = match &prop.value {
                                PropValue::Str(s) | PropValue::Ident(s) => s.as_str(),
                                _ => "",
                            };
                            let targets: Vec<&str> = raw
                                .split(',')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .collect();
                            if targets.is_empty() {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!("job `{}` `cancels` must reference at least one `#JOB` id", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("#JOB_<id> or comma-separated \"#JOB_a,#JOB_b\"")
                                    .with_found(raw.to_string())
                                    .with_fix_hint("Specify an existing #JOB id, e.g. cancels:#JOB_inv"),
                                );
                            }
                            for target in targets {
                                if target == node.id.as_str() {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_PROP",
                                            Phase::Checker,
                                            format!(
                                                "job `{}` cannot reference itself in `cancels` (use `overlap:cancel_prev` instead)",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("another #JOB id")
                                        .with_found(target.to_string())
                                        .with_fix_hint("Use overlap:cancel_prev for self-cancellation, or reference a different #JOB id"),
                                    );
                                } else if !defined_jobs.contains(target) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_UNDEF_REF",
                                            Phase::Checker,
                                            format!(
                                                "job `{}` `cancels` references unknown `#JOB` `{target}`",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("defined #JOB id")
                                        .with_found(target.to_string())
                                        .with_fix_hint("Define the target #JOB node or fix the referenced ID"),
                                    );
                                }
                            }
                        }
                        other => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_INVALID_PROP",
                                    Phase::Checker,
                                    format!("job `{}` has unknown property `{other}`", node.id),
                                    prop.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("schedule, interval, overlap, cancels")
                                .with_found(other.to_string()),
                            );
                        }
                    }
                }
                match kind_upper.as_str() {
                    "CRON" if !has_schedule => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_INVALID_CRON",
                                Phase::Checker,
                                format!("CRON job `{}` requires `schedule:\"...\"` property", node.id),
                                node.span,
                            )
                            .with_node_id(node.id.as_str()),
                        );
                    }
                    "EVERY" if !has_interval => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_INVALID_DURATION",
                                Phase::Checker,
                                format!("EVERY job `{}` requires `interval:\"...\"` property", node.id),
                                node.span,
                            )
                            .with_node_id(node.id.as_str()),
                        );
                    }
                    "CRON" | "EVERY" => {}
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_INVALID_PROP",
                                Phase::Checker,
                                format!("job `{}` has unknown kind `{other}` (expected CRON or EVERY)", node.id),
                                node.span,
                            )
                            .with_node_id(node.id.as_str())
                            .with_expected("CRON | EVERY")
                            .with_found(other.to_string()),
                        );
                    }
                }
                let mut locals = HashMap::new();
                let mut mut_locals = HashSet::new();
                locals.insert("ctx".to_string(), AionType::Named("__ctx__".to_string()));
                for stmt in &job.body {
                    self.check_stmt(node.id.as_str(), stmt, &mut locals, &mut mut_locals, None, false, None);
                }
            }
        }
    }

    fn check_tasks(&mut self) {
        let mut seen_flags: HashSet<String> = HashSet::new();
        for node in &self.program.nodes {
            if let NodeKind::Task(task) = &node.kind {
                if !task.kind.eq_ignore_ascii_case("CLI") {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_INVALID_PROP",
                            Phase::Checker,
                            format!("task `{}` has unknown kind `{}` (expected CLI)", node.id, task.kind),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_expected("CLI")
                        .with_found(task.kind.clone()),
                    );
                }
                let mut has_flag = false;
                for prop in &task.props {
                    match prop.key.as_str() {
                        "flag" => {
                            has_flag = true;
                            if let PropValue::Str(flag) = &prop.value {
                                if !flag.starts_with("--") || flag.len() < 3 {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_PROP",
                                            Phase::Checker,
                                            format!("task `{}` flag `{flag}` must start with `--`", node.id),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("\"--<flag-name>\"")
                                        .with_found(flag.clone()),
                                    );
                                } else if !seen_flags.insert(flag.clone()) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_DUPLICATE_NODE",
                                            Phase::Checker,
                                            format!("duplicate CLI flag `{flag}` declared on `{}`", node.id),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str()),
                                    );
                                }
                            }
                        }
                        "desc" => {}
                        other => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_INVALID_PROP",
                                    Phase::Checker,
                                    format!("task `{}` has unknown property `{other}`", node.id),
                                    prop.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("flag, desc")
                                .with_found(other.to_string()),
                            );
                        }
                    }
                }
                if !has_flag {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_INVALID_PROP",
                            Phase::Checker,
                            format!("CLI task `{}` requires `flag:\"--...\"` property", node.id),
                            node.span,
                        )
                        .with_node_id(node.id.as_str()),
                    );
                }
                let mut locals = HashMap::new();
                let mut mut_locals = HashSet::new();
                locals.insert("ctx".to_string(), AionType::Named("__ctx__".to_string()));
                for stmt in &task.body {
                    self.check_stmt(node.id.as_str(), stmt, &mut locals, &mut mut_locals, None, false, None);
                }
            }
        }
    }

    fn collect_list_item_scopes(&mut self) -> HashMap<NodeId, AionType> {
        let mut item_scopes: HashMap<NodeId, AionType> = HashMap::new();

        fn propagate(
            id: &NodeId,
            elem_ty: &AionType,
            uis: &HashMap<NodeId, (&UiNode, Span)>,
            out: &mut HashMap<NodeId, AionType>,
            visited: &mut HashSet<NodeId>,
        ) {
            if !visited.insert(id.clone()) {
                return;
            }
            out.insert(id.clone(), elem_ty.clone());
            if let Some((ui, _)) = uis.get(id) {
                // Stop if nested LIST defines its own data source
                let own_list_sig = ui.widget == "LIST"
                    && ui
                        .all_arg_values()
                        .into_iter()
                        .any(|a| matches!(a, UiArg::NodeRef(r) if r.prefix() == Some(NodePrefix::Signal)));
                if !own_list_sig {
                    if let UiBody::Children(children) = &ui.body {
                        for ch in children {
                            propagate(ch, elem_ty, uis, out, visited);
                        }
                    }
                }
            }
        }

        let list_bindings: Vec<(NodeId, Span, NodeId, Vec<NodeId>)> = self
            .program
            .nodes
            .iter()
            .filter_map(|n| {
                let NodeKind::Ui(ui) = &n.kind else {
                    return None;
                };
                if ui.widget != "LIST" {
                    return None;
                }
                let sig_id = ui.all_arg_values().into_iter().find_map(|a| match a {
                    UiArg::NodeRef(id) => Some(id.clone()),
                    _ => None,
                })?;
                let children = match &ui.body {
                    UiBody::Children(ch) => ch.clone(),
                    _ => Vec::new(),
                };
                Some((n.id.clone(), n.span, sig_id, children))
            })
            .collect();

        for (list_id, span, sig_id, children) in list_bindings {
            match self.signal_or_computed_ty(&sig_id) {
                Some(AionType::List(elem_ty)) => {
                    let mut visited = HashSet::new();
                    for ch in &children {
                        propagate(ch, elem_ty, &self.uis, &mut item_scopes, &mut visited);
                    }
                }
                Some(other) => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!(
                                "dynamic `LIST` `{list_id}` requires a `list<T>` signal, but `{sig_id}` has type `{other}`"
                            ),
                            span,
                        )
                        .with_node_id(list_id.as_str())
                        .with_expected("list<T>")
                        .with_found(other.to_string()),
                    );
                }
                None => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_NODE",
                            Phase::Checker,
                            format!(
                                "dynamic `LIST` `{list_id}` references undefined signal `{sig_id}`"
                            ),
                            span,
                        )
                        .with_node_id(list_id.as_str())
                        .with_fix_hint(format!(
                            "Declare `{sig_id}:list<#M0>=[]` before referencing it in `{list_id}`."
                        )),
                    );
                }
            }
        }

        item_scopes
    }

    fn check_item_template_interpolations(
        &mut self,
        node_id: &NodeId,
        template: &str,
        item_ty: Option<&AionType>,
        span: Span,
    ) {
        let mut rest = template;
        while let Some(open) = rest.find("{item") {
            let after = &rest[open + 1..];
            let Some(close) = after.find('}') else {
                break;
            };
            let expr_str = after[..close].trim();
            rest = &after[close + 1..];

            if expr_str != "item" && !expr_str.starts_with("item.") {
                continue;
            }
            let Some(elem_ty) = item_ty else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_UNKNOWN_IDENT",
                        Phase::Checker,
                        format!(
                            "UI node `{node_id}` uses `{{{expr_str}}}` outside of a dynamic `LIST[dir:col, gap:8, bind:#S_list]`"
                        ),
                        span,
                    )
                    .with_node_id(node_id.as_str())
                    .with_fix_hint(
                        "Place this node inside a `LIST[dir:col, gap:8, bind:#S_items]{...}` bound to a `list<T>` signal.",
                    ),
                );
                continue;
            };

            if let Some(field) = expr_str.strip_prefix("item.") {
                if let AionType::ModelRef(model_id) = elem_ty {
                    if let Some((model, _)) = self.models.get(model_id) {
                        if !model.fields.iter().any(|f| f.name == field) {
                            let known: Vec<&str> =
                                model.fields.iter().map(|f| f.name.as_str()).collect();
                            let suggestion = closest_match(field, &known, 2);
                            let hint = match suggestion {
                                Some(s) => format!(
                                    "Did you mean `{{item.{s}}}`? Available fields on `{}`: {}.",
                                    model.name,
                                    known.join(", ")
                                ),
                                None => format!(
                                    "Available fields on `{}`: {}.",
                                    model.name,
                                    known.join(", ")
                                ),
                            };
                            let mut diag = Diagnostic::error(
                                "E_UNKNOWN_FIELD",
                                Phase::Checker,
                                format!(
                                    "UI template `{{item.{field}}}` in `{node_id}` references unknown field `{field}` on `{}` ({model_id})",
                                    model.name
                                ),
                                span,
                            )
                            .with_node_id(node_id.as_str())
                            .with_expected(known.join(", "))
                            .with_found(field.to_string())
                            .with_fix_hint(hint);
                            if let Some(suggested_field) = suggestion {
                                if let Some(orig_node) = self.program.get(node_id) {
                                    let mut fixed_node = orig_node.clone();
                                    if let NodeKind::Ui(ref mut fixed_ui) = fixed_node.kind {
                                        if let UiBody::Text {
                                            template: ref mut txt,
                                            ..
                                        } = fixed_ui.body
                                        {
                                            *txt = txt.replace(
                                                &format!("{{item.{field}}}"),
                                                &format!("{{item.{suggested_field}}}"),
                                            );
                                        }
                                    }
                                    let mut fixed_code = String::new();
                                    aion_ast::format_flat_node(&fixed_node, &mut fixed_code);
                                    diag = diag.with_suggested_patch(serde_json::json!({
                                        "op": "UPSERT",
                                        "code": fixed_code.trim()
                                    }));
                                }
                            }
                            self.diagnostics.push(diag);
                        }
                    }
                }
            }
        }
    }

    fn check_ui_nodes(&mut self) {
        let item_scopes = self.collect_list_item_scopes();

        for node in &self.program.nodes {
            if let NodeKind::Ui(ui) = &node.kind {
                let mut ui_locals: HashMap<String, AionType> = HashMap::new();
                if let Some(elem_ty) = item_scopes.get(&node.id) {
                    ui_locals.insert("item".to_string(), elem_ty.clone());
                    ui_locals.insert("index".to_string(), AionType::I32);
                } else if ui.widget == "CANVAS" {
                    ui_locals.insert(
                        "item".to_string(),
                        AionType::Map(Box::new(AionType::Str), Box::new(AionType::F64)),
                    );
                }

                match &ui.body {
                    UiBody::Children(children) => {
                        for child in children {
                            if !self.uis.contains_key(child) {
                                let msg = if self.program.get(child).is_some() {
                                    format!(
                                        "UI node `{}` child `{child}` is not a `#N` UI node",
                                        node.id
                                    )
                                } else {
                                    format!(
                                        "UI node `{}` references undefined child node `{child}`",
                                        node.id
                                    )
                                };
                                self.diagnostics.push(
                                    Diagnostic::error("E_UNKNOWN_NODE", Phase::Checker, msg, node.span)
                                        .with_node_id(node.id.as_str())
                                        .with_fix_hint(format!(
                                            "Declare `{child}` as a `#N` node or remove it from `{}`.",
                                            node.id
                                        )),
                                );
                            }
                        }
                    }
                    UiBody::Text {
                        template,
                        interpolations,
                    } => {
                        for sig_id in interpolations {
                            if self.signal_or_computed_ty(sig_id).is_none() {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNKNOWN_NODE",
                                        Phase::Checker,
                                        format!(
                                            "UI node `{}` text interpolation references undefined signal `{sig_id}`",
                                            node.id
                                        ),
                                        node.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_fix_hint(format!(
                                        "Declare signal `{sig_id}` (e.g. `{sig_id}:str=\"\"`) or computed signal `{sig_id}:str=...`."
                                    )),
                                );
                            }
                        }
                        self.check_item_template_interpolations(
                            &node.id,
                            template,
                            item_scopes.get(&node.id),
                            node.span,
                        );
                    }
                    UiBody::Empty | UiBody::Options(_) => {}
                }

                // Validate widget is either one of the 16 frozen base primitives or a declared #EXT widget (`alias.Widget`).
                let mut ext_widget_ctx: Option<(&str, &aion_ext::ExtWidgetSpec)> = None;
                if let Some((alias, widget_name)) = ui.widget.split_once('.') {
                    match self.ext_nodes.get(alias).copied() {
                        Some((_, Some(manifest), _)) => {
                            if let Some(wspec) = manifest.widgets.get(widget_name) {
                                ext_widget_ctx = Some((alias, wspec));
                                let min_args = wspec.args.iter().filter(|a| !a.opt).count();
                                let max_args = wspec.args.len();
                                if ui.args.len() < min_args || ui.args.len() > max_args {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_EXT_ARG_COUNT",
                                            Phase::Ext,
                                            format!(
                                                "external widget `{alias}.{widget_name}` in `{}` expects {min_args}..={max_args} args, found {}",
                                                node.id, ui.args.len()
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str()),
                                    );
                                }
                                let allowed_keys: Vec<&str> =
                                    wspec.args.iter().map(|a| a.n.as_str()).collect();
                                for arg in &ui.args {
                                    match arg {
                                        UiArg::Named { key, value } => {
                                            if !allowed_keys.contains(&key.as_str()) {
                                                self.diagnostics.push(
                                                    Diagnostic::error(
                                                        "E_UNKNOWN_UI_PROP",
                                                        Phase::Ext,
                                                        format!(
                                                            "unknown property `{key}` on external widget `{alias}.{widget_name}` in `{}`",
                                                            node.id
                                                        ),
                                                        node.span,
                                                    )
                                                    .with_node_id(node.id.as_str())
                                                    .with_expected(allowed_keys.join(", "))
                                                    .with_found(key.clone())
                                                    .with_fix_hint(format!(
                                                        "Use a supported property on `{alias}.{widget_name}`: {}.",
                                                        allowed_keys.join(", ")
                                                    )),
                                                );
                                            }
                                            if let UiArg::NodeRef(sig_id) = value.as_ref() {
                                                if self.signal_or_computed_ty(sig_id).is_none() {
                                                    self.diagnostics.push(
                                                        Diagnostic::error(
                                                            "E_UNKNOWN_NODE",
                                                            Phase::Checker,
                                                            format!(
                                                                "external widget `{}` ({alias}.{widget_name}) binds property `{key}` to undefined signal `{sig_id}`",
                                                                node.id
                                                            ),
                                                            node.span,
                                                        )
                                                        .with_node_id(node.id.as_str())
                                                        .with_fix_hint(format!(
                                                            "Declare signal `{sig_id}` before binding it to `{}`.",
                                                            node.id
                                                        )),
                                                    );
                                                }
                                            }
                                        }
                                        UiArg::NodeRef(sig_id) => {
                                            if self.signal_or_computed_ty(sig_id).is_none() {
                                                self.diagnostics.push(
                                                    Diagnostic::error(
                                                        "E_UNKNOWN_NODE",
                                                        Phase::Checker,
                                                        format!(
                                                            "external widget `{}` ({alias}.{widget_name}) binds to undefined signal `{sig_id}`",
                                                            node.id
                                                        ),
                                                        node.span,
                                                    )
                                                    .with_node_id(node.id.as_str())
                                                    .with_fix_hint(format!(
                                                        "Declare signal `{sig_id}` before binding it to `{}`.",
                                                        node.id
                                                    )),
                                                );
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            } else {
                                let known: Vec<&str> = manifest.widgets.keys().map(String::as_str).collect();
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_EXT_WIDGET_NOT_FOUND",
                                        Phase::Ext,
                                        format!(
                                            "widget `{widget_name}` does not exist on external module `{}@{}` (alias `{alias}`)",
                                            manifest.id, manifest.ver
                                        ),
                                        node.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected(known.join(", "))
                                    .with_found(ui.widget.clone())
                                    .with_fix_hint(format!(
                                        "Use a widget declared in `{}` manifest ({}) or compose from the 16 base primitives.",
                                        manifest.id, known.join(", ")
                                    )),
                                );
                            }
                        }
                        Some((_, None, _)) => {}
                        None => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_EXT",
                                    Phase::Ext,
                                    format!("UI node `{}` references undeclared `#EXT` alias `{alias}`", node.id),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_fix_hint(format!("Declare `#EXT:{alias} = \"org/pkg@1.0\"` at the top of the file.")),
                            );
                        }
                    }
                } else if !aion_ast::is_base_widget(&ui.widget) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_WIDGET",
                            Phase::Checker,
                            format!(
                                "unknown widget `{}` in `{}` (not one of the 16 base primitives)",
                                ui.widget, node.id
                            ),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_expected("ROOT, FLEX, LIST, ROUTER, MODAL, NAV, BTN, INP, SEL, SW, TXT, IMG, ICON, PROG, RING, CANVAS, or alias.ExtWidget")
                        .with_found(ui.widget.clone())
                        .with_fix_hint("Use one of the 16 base primitives, import a pure-AION library with `#USE`, or declare a native `#EXT` widget."),
                    );
                } else if let Some(wspec) = aion_ast::base_widget_spec(&ui.widget) {
                    // Validate named key:value property names against the canonical spec.
                    for arg in &ui.args {
                        if let UiArg::Named { key, value } = arg {
                            if key == "visible" {
                                match value.as_ref() {
                                    UiArg::Bool(_) => {}
                                    UiArg::NodeRef(sig_id) => {
                                        if let Some(ty) = self.signal_or_computed_ty(sig_id) {
                                            if *ty != AionType::Bool
                                                && *ty != AionType::Any
                                                && *ty != AionType::Unknown
                                            {
                                                self.diagnostics.push(
                                                    Diagnostic::error(
                                                        "E_TYPE_MISMATCH",
                                                        Phase::Checker,
                                                        format!(
                                                            "UI node `{}` `visible` requires a `bool` signal, found `{}` (`{ty}`)",
                                                            node.id, sig_id
                                                        ),
                                                        node.span,
                                                    )
                                                    .with_node_id(node.id.as_str())
                                                    .with_expected("bool")
                                                    .with_found(ty.to_string())
                                                    .with_fix_hint(format!(
                                                        "Bind `visible` to a `bool` signal (e.g. `#S_show:bool = true` or `#C_show:bool = ...`)."
                                                    )),
                                                );
                                            }
                                        } else {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_UNKNOWN_NODE",
                                                    Phase::Checker,
                                                    format!(
                                                        "UI node `{}` `visible` references undefined signal `{}`",
                                                        node.id, sig_id
                                                    ),
                                                    node.span,
                                                )
                                                .with_node_id(node.id.as_str())
                                                .with_fix_hint(format!("Declare `{sig_id}:bool = true` before using it in `visible:{sig_id}`.")),
                                            );
                                        }
                                    }
                                    _ => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "UI node `{}` `visible` must be `bool` or `#S_bool` / `#C_bool`",
                                                    node.id
                                                ),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_expected("bool | #S_<id>:bool | #C_<id>:bool"),
                                        );
                                    }
                                }
                                continue;
                            }
                            let valid = wspec.positional_keys.contains(&key.as_str())
                                || wspec.extra_keys.contains(&key.as_str());
                            if !valid {
                                let mut allowed: Vec<&str> = wspec.positional_keys.to_vec();
                                allowed.extend_from_slice(wspec.extra_keys);
                                let suggestion = canonical_ui_prop_alias(key)
                                    .filter(|alias| allowed.contains(alias))
                                    .or_else(|| closest_match(key, &allowed, 2));
                                let hint = match suggestion {
                                    Some(s) => format!(
                                        "Did you mean `{s}`? Supported properties on `{}`: {}.",
                                        wspec.name,
                                        allowed.join(", ")
                                    ),
                                    None => format!(
                                        "Use a supported property on `{}`: {}.",
                                        wspec.name,
                                        allowed.join(", ")
                                    ),
                                };
                                let mut diag = Diagnostic::error(
                                    "E_UNKNOWN_UI_PROP",
                                    Phase::Checker,
                                    format!(
                                        "unknown property `{key}` on `{}` widget `{}`",
                                        wspec.name, node.id
                                    ),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected(allowed.join(", "))
                                .with_found(key.clone())
                                .with_fix_hint(hint);
                                if let Some(suggested_key) = suggestion {
                                    let mut fixed_node = node.clone();
                                    if let NodeKind::Ui(ref mut fixed_ui) = fixed_node.kind {
                                        for a in &mut fixed_ui.args {
                                            if let UiArg::Named { key: k, .. } = a {
                                                if k == key {
                                                    *k = suggested_key.to_string();
                                                }
                                            }
                                        }
                                    }
                                    let mut fixed_code = String::new();
                                    aion_ast::format_flat_node(&fixed_node, &mut fixed_code);
                                    diag = diag.with_suggested_patch(serde_json::json!({
                                        "op": "UPSERT",
                                        "code": fixed_code.trim()
                                    }));
                                }
                                self.diagnostics.push(diag);
                            } else if key == "shadow" {
                                let sval = match value.as_ref() {
                                    UiArg::Ident(s) | UiArg::Str(s) => Some(s.as_str()),
                                    _ => None,
                                };
                                if !matches!(sval, Some("none" | "sm" | "md" | "lg")) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "invalid `shadow` value on `{}`: expected one of none, sm, md, lg",
                                                node.id
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("none | sm | md | lg")
                                        .with_found(format!("{value:?}"))
                                        .with_fix_hint("Use `shadow:none`, `shadow:sm`, `shadow:md`, or `shadow:lg`."),
                                    );
                                }
                            }
                        }
                    }
                }

                if ui.widget == "ICON" {
                    if let UiBody::Text { template, .. } = &ui.body {
                        if !template.contains('{') {
                            let icon_ref = template.trim();
                            if let Some((alias, icon_name)) = icon_ref.split_once(':') {
                                match self.ext_nodes.get(alias) {
                                    Some((_, Some(manifest), _)) => {
                                        if !manifest.icons.contains_key(icon_name) {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_UNKNOWN_ICON",
                                                    Phase::Ext,
                                                    format!(
                                                        "icon `{icon_name}` is not exported by `#EXT:{alias}` ({})",
                                                        manifest.id
                                                    ),
                                                    node.span,
                                                )
                                                .with_node_id(node.id.as_str())
                                                .with_found(icon_ref.to_string())
                                                .with_fix_hint(format!(
                                                    "Add `{icon_name}` to `icons` in `{}` or use an available icon.",
                                                    manifest.id
                                                )),
                                            );
                                        }
                                    }
                                    Some((_, None, _)) => {}
                                    None => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_UNKNOWN_EXT",
                                                Phase::Ext,
                                                format!(
                                                    "ICON `{}` references undeclared `#EXT` icon pack alias `{alias}`",
                                                    node.id
                                                ),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_fix_hint(format!(
                                                "Declare `#EXT:{alias} = \"org/icons@1.0\"` at the top of the file."
                                            )),
                                        );
                                    }
                                }
                            } else if !icon_ref.is_empty() && !aion_ext::is_std_icon(icon_ref) {
                                let std_map = aion_ext::std_icons();
                                let std_names: Vec<&str> = std_map.keys().copied().collect();
                                let suggestion = std_icon_alias(icon_ref)
                                    .filter(|a| aion_ext::is_std_icon(a))
                                    .or_else(|| closest_match(icon_ref, &std_names, 2));
                                let hint = match suggestion {
                                    Some(s) => format!(
                                        "Did you mean `\"{s}\"`? Use a standard icon from `aion/std` or an external pack `\"alias:name\"`."
                                    ),
                                    None => "Use a standard icon from `aion/std` (e.g. `home`, `add`, `edit`, `trash`, `play`, `settings`) or an external pack `\"alias:name\"`.".to_string(),
                                };
                                let mut diag = Diagnostic::error(
                                    "E_UNKNOWN_ICON",
                                    Phase::Checker,
                                    format!(
                                        "unknown built-in icon `{icon_ref}` in `{}`",
                                        node.id
                                    ),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_found(icon_ref.to_string())
                                .with_fix_hint(hint);
                                if let Some(suggested_icon) = suggestion {
                                    let mut fixed_node = node.clone();
                                    if let NodeKind::Ui(ref mut fixed_ui) = fixed_node.kind {
                                        fixed_ui.body = UiBody::Text {
                                            template: suggested_icon.to_string(),
                                            interpolations: Vec::new(),
                                        };
                                    }
                                    let mut fixed_code = String::new();
                                    aion_ast::format_flat_node(&fixed_node, &mut fixed_code);
                                    diag = diag.with_suggested_patch(serde_json::json!({
                                        "op": "UPSERT",
                                        "code": fixed_code.trim()
                                    }));
                                }
                                self.diagnostics.push(diag);
                            }
                        }
                    }
                }

                let bound_spec: Option<(&str, usize, bool)> = match ui.widget.as_str() {
                    "INP" | "SEL" | "SELECT" | "SW" | "SWITCH" => Some(("bind", 4, true)),
                    "RING" => Some(("bind", 4, false)),
                    "PROG" => Some(("bind", 5, false)),
                    "CANVAS" => Some(("bind", 3, false)),
                    "MODAL" => Some(("open", 0, false)),
                    _ => None,
                };
                if let Some((bkey, bi, must_be_mutable)) = bound_spec {
                    if let Some(UiArg::NodeRef(sig_id)) = ui.get_arg(bkey, bi) {
                        if must_be_mutable && self.computed.contains_key(sig_id) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_READONLY_SIGNAL",
                                    Phase::Checker,
                                    format!(
                                        "input widget `{}` ({}) cannot bind to read-only computed signal `{sig_id}`",
                                        node.id, ui.widget
                                    ),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("mutable #S signal")
                                .with_found(sig_id.as_str())
                                .with_fix_hint(format!(
                                    "Bind `{}` to a mutable `#S_*` signal instead of `{sig_id}`.",
                                    node.id
                                )),
                            );
                        } else if let Some(bound_ty) = self.signal_or_computed_ty(sig_id) {
                            // Strict boolean rule for SW / SWITCH and MODAL (DESIGN_GUIDELINES.md Rule 2).
                            if matches!(ui.widget.as_str(), "SW" | "SWITCH" | "MODAL")
                                && *bound_ty != AionType::Bool
                                && *bound_ty != AionType::Any
                                && *bound_ty != AionType::Unknown
                            {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "`{}` widget `{}` requires a `bool` signal, but `{sig_id}` has type `{bound_ty}`",
                                            ui.widget, node.id
                                        ),
                                        node.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("bool")
                                    .with_found(bound_ty.to_string())
                                    .with_fix_hint(format!(
                                        "Change `{sig_id}` to `bool` (e.g. `{sig_id}:bool = false`)."
                                    )),
                                );
                            }
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_NODE",
                                    Phase::Checker,
                                    format!(
                                        "UI widget `{}` ({}) binds to undefined signal `{sig_id}`",
                                        node.id, ui.widget
                                    ),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_fix_hint(format!(
                                    "Declare signal `{sig_id}` before binding it to `{}`.",
                                    node.id
                                )),
                            );
                        }
                    }
                }

                let has_err_handler = ui.events.iter().any(|h| h.event == "err");

                for handler in &ui.events {
                    let mut event_locals = ui_locals.clone();
                    if let Some((alias, wspec)) = ext_widget_ctx {
                        let is_builtin_ev = matches!(
                            handler.event.as_str(),
                            "err" | "loading" | "init" | "tap" | "change"
                        ) || handler.event.starts_with("tick");
                        if !wspec.events.is_empty()
                            && !is_builtin_ev
                            && !wspec.events.iter().any(|e| e == &handler.event)
                        {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_EXT_EVENT",
                                    Phase::Ext,
                                    format!(
                                        "event `@{}` is not declared on external widget `{}` in `{}`",
                                        handler.event, ui.widget, node.id
                                    ),
                                    handler.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected(wspec.events.join(", "))
                                .with_found(format!("@{}", handler.event))
                                .with_fix_hint(format!(
                                    "Use a declared event on `{}`: {}.",
                                    ui.widget,
                                    wspec.events.join(", ")
                                )),
                            );
                        }
                        if let Some(raw_ty) = wspec.event_payloads.get(&handler.event) {
                            if let Ok(mut parsed) = AionType::parse(raw_ty) {
                                attach_ext_alias(&mut parsed, alias);
                                event_locals.insert("item".to_string(), parsed);
                            }
                        } else if !event_locals.contains_key("item") {
                            event_locals.insert(
                                "item".to_string(),
                                AionType::Map(Box::new(AionType::Str), Box::new(AionType::Any)),
                            );
                        }
                    }

                    if let Some(g) = &handler.guard {
                        let guard_ty = self.eval_expr(node.id.as_str(), g, &event_locals, None);
                        if guard_ty != AionType::Bool
                            && guard_ty != AionType::Any
                            && guard_ty != AionType::Unknown
                        {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "event guard `if ...` on `{}` (`@{}`) must evaluate to `bool`, found `{guard_ty}`",
                                        node.id, handler.event
                                    ),
                                    g.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("bool")
                                .with_found(guard_ty.to_string())
                                .with_fix_hint("Use a strict boolean expression in `if <bool_expr>` (e.g. `#S_running` or `#S_left > 0`)."),
                            );
                        }
                    }
                    self.check_ui_event_action(
                        node.id.as_str(),
                        &handler.event,
                        &handler.action,
                        handler.span,
                        has_err_handler,
                        &event_locals,
                    );
                }
            }
        }
    }

    fn check_ui_event_action(
        &mut self,
        node_id: &str,
        event_name: &str,
        action: &EventAction,
        span: Span,
        has_err_handler: bool,
        ui_locals: &HashMap<String, AionType>,
    ) {
        match action {
            EventAction::Block { actions } => {
                for inner in actions {
                    self.check_ui_event_action(
                        node_id,
                        event_name,
                        inner,
                        span,
                        has_err_handler,
                        ui_locals,
                    );
                }
            }
            EventAction::Call { api, payload, bind } => {
                if !has_err_handler {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_MISSING_ERR_HANDLER",
                            Phase::Checker,
                            format!(
                                "UI node `{node_id}` invokes API `{api}` in `@{event_name}` without a mandatory `@err` handler"
                            ),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("@err->TOAST(\"...\")")
                        .with_found(format!("@{event_name}->CALL({api}, ...)"))
                        .with_fix_hint(format!(
                            "Append `@err->TOAST(\"Error\")` to node `{node_id}`."
                        ))
                        .with_suggested_patch(serde_json::json!({
                            "op": "APPEND_EVENT",
                            "id": node_id,
                            "code": "@err->TOAST(\"Error\")"
                        })),
                    );
                }

                if let Some((api_node, _)) = self.apis.get(api).copied() {
                    self.check_api_call_payload(node_id, api, api_node, payload, ui_locals);
                    if let Some(assign) = bind {
                        self.check_api_bind(
                            node_id,
                            api_node,
                            &assign.signal,
                            &assign.value,
                            assign.span,
                            ui_locals,
                        );
                    }
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_NODE",
                            Phase::Checker,
                            format!("UI node `{node_id}` calls undefined API `{api}`"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_fix_hint(format!(
                            "Declare `{api}` as an `#API` node or reference an existing endpoint."
                        )),
                    );
                }
            }
            EventAction::Set { signal, value } => {
                if self.computed.contains_key(signal) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_READONLY_SIGNAL",
                            Phase::Checker,
                            format!(
                                "cannot assign to read-only computed signal `{signal}` in `{node_id}`"
                            ),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("mutable #S signal")
                        .with_found(signal.as_str())
                        .with_fix_hint(format!(
                            "`{signal}` is derived automatically; mutate its source `#S_*` signals instead."
                        )),
                    );
                } else if let Some((sig, _)) = self.signals.get(signal).copied() {
                    if self.canvas_signals.contains(signal) {
                        if let ExprKind::List(items) = &value.kind {
                            for item in items {
                                self.validate_canvas_cmd_expr(node_id, item, ui_locals);
                            }
                        }
                    }
                    if !self.check_expr_compatible(node_id, value, &sig.ty, ui_locals) {
                        let val_ty = self.eval_expr(node_id, value, ui_locals, None);
                        if val_ty != AionType::Unknown && !val_ty.is_assignable_to(&sig.ty) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "cannot assign `{val_ty}` to signal `{signal}` of type `{}`",
                                        sig.ty
                                    ),
                                    span,
                                )
                                .with_node_id(node_id)
                                .with_expected(sig.ty.to_string())
                                .with_found(val_ty.to_string()),
                            );
                        }
                    }
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_NODE",
                            Phase::Checker,
                            format!("UI node `{node_id}` assigns to undefined signal `{signal}`"),
                            span,
                        )
                        .with_node_id(node_id),
                    );
                }
            }
            EventAction::Toast { message } => {
                let msg_ty = self.eval_expr(node_id, message, ui_locals, None);
                if msg_ty != AionType::Unknown && !msg_ty.is_assignable_to(&AionType::Str) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("TOAST expects `str`, found `{msg_ty}`"),
                            message.span,
                        )
                        .with_node_id(node_id)
                        .with_expected("str")
                        .with_found(msg_ty.to_string()),
                    );
                }
                self.warn_if_sensitive_exposure(node_id, "TOAST", message);
            }
            EventAction::Generic { name, args } => {
                if name == "RUN" && !has_err_handler {
                    let mut visited = HashSet::new();
                    if self.action_contains_api_call(action, &mut visited) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_MISSING_ERR_HANDLER",
                                Phase::Checker,
                                format!(
                                    "UI node `{node_id}` runs an `#ACT` containing `CALL` in `@{event_name}` without a mandatory `@err` handler"
                                ),
                                span,
                            )
                            .with_node_id(node_id)
                            .with_expected("@err->TOAST(\"...\")")
                            .with_fix_hint(format!(
                                "Append `@err->TOAST(\"Error\")` to node `{node_id}`."
                            ))
                            .with_suggested_patch(serde_json::json!({
                                "op": "APPEND_EVENT",
                                "id": node_id,
                                "code": "@err->TOAST(\"Error\")"
                            })),
                        );
                    }
                }
                if name == "NOTIFY" {
                    for arg in args {
                        self.warn_if_sensitive_exposure(node_id, "NOTIFY", arg);
                    }
                }
                self.check_generic_ui_action(node_id, name, args, span, ui_locals);
            }
        }
    }

    fn check_generic_ui_action(
        &mut self,
        node_id: &str,
        name: &str,
        args: &[Expr],
        span: Span,
        ui_locals: &HashMap<String, AionType>,
    ) {
        if let Some((alias, method)) = name.split_once('.') {
            let synthetic_call = Expr {
                kind: ExprKind::Call {
                    callee: Box::new(Expr {
                        kind: ExprKind::Member {
                            object: Box::new(Expr {
                                kind: ExprKind::Ident(alias.to_string()),
                                span,
                            }),
                            field: method.to_string(),
                        },
                        span,
                    }),
                    args: args.to_vec(),
                },
                span,
            };
            let _ = self.eval_expr(node_id, &synthetic_call, ui_locals, None);
            return;
        }
        match name {
            "NAV" => {
                if let Some(first) = args.first() {
                    if let ExprKind::NodeRef(target) = &first.kind {
                        if !self.uis.contains_key(target) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_NODE",
                                    Phase::Checker,
                                    format!("NAV in `{node_id}` targets undefined UI screen `{target}`"),
                                    first.span,
                                )
                                .with_node_id(node_id)
                                .with_fix_hint(format!(
                                    "Declare `{target}` as a `#N` screen inside a `ROUTER`."
                                )),
                            );
                        }
                    }
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`NAV` in `{node_id}` expects 1 screen node argument"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("NAV(#N_screen)"),
                    );
                }
            }
            "RUN" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`RUN` in `{node_id}` expects 1 `#ACT` argument"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("RUN(#ACT_name)"),
                    );
                    return;
                }
                if let ExprKind::NodeRef(act_id) = &args[0].kind {
                    if !self.actions.contains_key(act_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!("`RUN` in `{node_id}` references undefined action `{act_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id)
                            .with_fix_hint(format!(
                                "Declare `{act_id} {{ ... }}` before calling `RUN({act_id})`."
                            )),
                        );
                    }
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("`RUN` in `{node_id}` expects an `#ACT_*` node reference"),
                            args[0].span,
                        )
                        .with_node_id(node_id)
                        .with_expected("#ACT_name"),
                    );
                }
            }
            "PUSH" => {
                if args.len() != 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`PUSH` in `{node_id}` expects 2 arguments `(#S_list, item)`"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("PUSH(#S_list, value)"),
                    );
                    return;
                }
                if let ExprKind::NodeRef(sig_id) = &args[0].kind {
                    if self.computed.contains_key(sig_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_READONLY_SIGNAL",
                                Phase::Checker,
                                format!("cannot `PUSH` into read-only computed signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                        return;
                    }
                    if self.canvas_signals.contains(sig_id) {
                        self.validate_canvas_cmd_expr(node_id, &args[1], ui_locals);
                    }
                    if let Some((sig, _)) = self.signals.get(sig_id).copied() {
                        if let AionType::List(elem_ty) = &sig.ty {
                            if !self.check_expr_compatible(node_id, &args[1], elem_ty, ui_locals) {
                                let actual = self.eval_expr(node_id, &args[1], ui_locals, None);
                                if actual != AionType::Unknown && !actual.is_assignable_to(elem_ty) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "`PUSH({sig_id}, ...)` expects element of type `{elem_ty}`, found `{actual}`"
                                            ),
                                            args[1].span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(elem_ty.to_string())
                                        .with_found(actual.to_string()),
                                    );
                                }
                            }
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "`PUSH` target `{sig_id}` must be `list<T>`, found `{}`",
                                        sig.ty
                                    ),
                                    args[0].span,
                                )
                                .with_node_id(node_id)
                                .with_expected("list<T>")
                                .with_found(sig.ty.to_string()),
                            );
                        }
                    } else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!("`PUSH` in `{node_id}` references undefined signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                    }
                }
            }
            "REMOVE" => {
                if args.len() != 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`REMOVE` in `{node_id}` expects 2 arguments `(#S_list, index_or_item)`"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("REMOVE(#S_list, index)"),
                    );
                    return;
                }
                if let ExprKind::NodeRef(sig_id) = &args[0].kind {
                    if let Some((sig, _)) = self.signals.get(sig_id).copied() {
                        if !matches!(sig.ty, AionType::List(_)) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "`REMOVE` target `{sig_id}` must be `list<T>`, found `{}`",
                                        sig.ty
                                    ),
                                    args[0].span,
                                )
                                .with_node_id(node_id),
                            );
                        }
                    } else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!("`REMOVE` in `{node_id}` references undefined signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                    }
                }
                let _ = self.eval_expr(node_id, &args[1], ui_locals, None);
            }
            "BEEP" => {}
            "CLIPBOARD" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`CLIPBOARD` expects 1 argument (text), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("CLIPBOARD(text: str)"),
                    );
                }
                for a in args {
                    let _ = self.eval_expr(node_id, a, ui_locals, None);
                }
            }
            "NOTIFY" => {
                if args.len() != 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`NOTIFY` in `{node_id}` expects 2 arguments `(title, body)`"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("NOTIFY(\"Title\", \"Body\")"),
                    );
                }
                for a in args {
                    let _ = self.eval_expr(node_id, a, ui_locals, None);
                }
            }
            "SETAT" => {
                if args.len() != 3 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`SETAT` in `{node_id}` expects 3 arguments `(#S_list, index, value)`"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("SETAT(#S_list, index, value)"),
                    );
                    return;
                }
                if let ExprKind::NodeRef(sig_id) = &args[0].kind {
                    if self.computed.contains_key(sig_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_READONLY_SIGNAL",
                                Phase::Checker,
                                format!("cannot `SETAT` on read-only computed signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                        return;
                    }
                    if self.canvas_signals.contains(sig_id) {
                        self.validate_canvas_cmd_expr(node_id, &args[2], ui_locals);
                    }
                    match self.signals.get(sig_id).copied() {
                        Some((sig, _)) => match &sig.ty {
                            AionType::List(elem_ty) => {
                                if !self.check_expr_compatible(node_id, &args[2], elem_ty, ui_locals) {
                                    let actual = self.eval_expr(node_id, &args[2], ui_locals, None);
                                    if actual != AionType::Unknown && !actual.is_assignable_to(elem_ty) {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!("`SETAT({sig_id}, ...)` expects `{elem_ty}`, found `{actual}`"),
                                                args[2].span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected(elem_ty.to_string())
                                            .with_found(actual.to_string()),
                                        );
                                    }
                                }
                            }
                            other => self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!("`SETAT` target `{sig_id}` must be `list<T>`, found `{other}`"),
                                    args[0].span,
                                )
                                .with_node_id(node_id),
                            ),
                        },
                        None => self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!("`SETAT` in `{node_id}` references undefined signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        ),
                    }
                }
                let _ = self.eval_expr(node_id, &args[1], ui_locals, None);
            }
            "UPDATE_WHERE" => {
                if args.len() != 4 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!(
                                "`UPDATE_WHERE` in `{node_id}` expects 4 arguments `(#S_list, \"where_field\", match_val, {{field: val}})`"
                            ),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("UPDATE_WHERE(#S_list, \"field\", match_val, { field: val })"),
                    );
                    return;
                }
                let mut elem_model_id: Option<NodeId> = None;
                if let ExprKind::NodeRef(sig_id) = &args[0].kind {
                    if self.computed.contains_key(sig_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_READONLY_SIGNAL",
                                Phase::Checker,
                                format!("cannot `UPDATE_WHERE` on read-only computed signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                        return;
                    }
                    match self.signals.get(sig_id).copied() {
                        Some((sig, _)) => match &sig.ty {
                            AionType::List(elem_ty) => {
                                if let AionType::ModelRef(mid) = elem_ty.as_ref() {
                                    elem_model_id = Some(mid.clone());
                                }
                            }
                            other => self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "`UPDATE_WHERE` target `{sig_id}` must be `list<T>`, found `{other}`"
                                    ),
                                    args[0].span,
                                )
                                .with_node_id(node_id),
                            ),
                        },
                        None => self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!(
                                    "`UPDATE_WHERE` in `{node_id}` references undefined signal `{sig_id}`"
                                ),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        ),
                    }
                }
                let field_ty = self.eval_expr(node_id, &args[1], ui_locals, None);
                if field_ty != AionType::Unknown && !field_ty.is_assignable_to(&AionType::Str) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("`UPDATE_WHERE` field name must be `str`, found `{field_ty}`"),
                            args[1].span,
                        )
                        .with_node_id(node_id)
                        .with_expected("str")
                        .with_found(field_ty.to_string()),
                    );
                }
                let match_ty = self.eval_expr(node_id, &args[2], ui_locals, None);
                if let Some(mid) = &elem_model_id {
                    if let Some((model, _)) = self.models.get(mid).copied() {
                        if let ExprKind::Str(where_field) = &args[1].kind {
                            match model.fields.iter().find(|f| f.name == *where_field) {
                                Some(mf) => {
                                    if match_ty != AionType::Unknown
                                        && !match_ty.is_assignable_to(&mf.ty)
                                    {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "`UPDATE_WHERE` match value for `{mid}.{where_field}` expects `{}`, found `{match_ty}`",
                                                    mf.ty
                                                ),
                                                args[2].span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected(mf.ty.to_string())
                                            .with_found(match_ty.to_string()),
                                        );
                                    }
                                }
                                None => {
                                    let valid_fields: Vec<&str> =
                                        model.fields.iter().map(|f| f.name.as_str()).collect();
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_UNKNOWN_FIELD",
                                            Phase::Checker,
                                            format!(
                                                "`UPDATE_WHERE` field `{where_field}` does not exist on model `{mid}`"
                                            ),
                                            args[1].span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(valid_fields.join(", "))
                                        .with_found(where_field.clone()),
                                    );
                                }
                            }
                        }
                        if let ExprKind::Object(pairs) = &args[3].kind {
                            let valid_fields: Vec<&str> =
                                model.fields.iter().map(|f| f.name.as_str()).collect();
                            for (k, v_expr) in pairs {
                                match model.fields.iter().find(|f| f.name == *k) {
                                    Some(mf) => {
                                        let v_ty = self.eval_expr(node_id, v_expr, ui_locals, None);
                                        if v_ty != AionType::Unknown
                                            && !v_ty.is_assignable_to(&mf.ty)
                                        {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_TYPE_MISMATCH",
                                                    Phase::Checker,
                                                    format!(
                                                        "`UPDATE_WHERE` patch field `{mid}.{k}` expects `{}`, found `{v_ty}`",
                                                        mf.ty
                                                    ),
                                                    v_expr.span,
                                                )
                                                .with_node_id(node_id)
                                                .with_expected(mf.ty.to_string())
                                                .with_found(v_ty.to_string()),
                                            );
                                        }
                                    }
                                    None => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_UNKNOWN_FIELD",
                                                Phase::Checker,
                                                format!(
                                                    "`UPDATE_WHERE` patch field `{k}` does not exist on model `{mid}`"
                                                ),
                                                v_expr.span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected(valid_fields.join(", "))
                                            .with_found(k.clone()),
                                        );
                                    }
                                }
                            }
                        } else {
                            let _ = self.eval_expr(node_id, &args[3], ui_locals, None);
                        }
                    } else {
                        let _ = self.eval_expr(node_id, &args[3], ui_locals, None);
                    }
                } else {
                    let _ = self.eval_expr(node_id, &args[3], ui_locals, None);
                }
            }
            "REMOVE_WHERE" => {
                if args.len() != 3 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!(
                                "`REMOVE_WHERE` in `{node_id}` expects 3 arguments `(#S_list, \"where_field\", match_val)`"
                            ),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("REMOVE_WHERE(#S_list, \"field\", match_val)"),
                    );
                    return;
                }
                let mut elem_model_id: Option<NodeId> = None;
                if let ExprKind::NodeRef(sig_id) = &args[0].kind {
                    if self.computed.contains_key(sig_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_READONLY_SIGNAL",
                                Phase::Checker,
                                format!("cannot `REMOVE_WHERE` on read-only computed signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                        return;
                    }
                    match self.signals.get(sig_id).copied() {
                        Some((sig, _)) => match &sig.ty {
                            AionType::List(elem_ty) => {
                                if let AionType::ModelRef(mid) = elem_ty.as_ref() {
                                    elem_model_id = Some(mid.clone());
                                }
                            }
                            other => self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "`REMOVE_WHERE` target `{sig_id}` must be `list<T>`, found `{other}`"
                                    ),
                                    args[0].span,
                                )
                                .with_node_id(node_id),
                            ),
                        },
                        None => self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!(
                                    "`REMOVE_WHERE` in `{node_id}` references undefined signal `{sig_id}`"
                                ),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        ),
                    }
                }
                let field_ty = self.eval_expr(node_id, &args[1], ui_locals, None);
                if field_ty != AionType::Unknown && !field_ty.is_assignable_to(&AionType::Str) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("`REMOVE_WHERE` field name must be `str`, found `{field_ty}`"),
                            args[1].span,
                        )
                        .with_node_id(node_id)
                        .with_expected("str")
                        .with_found(field_ty.to_string()),
                    );
                }
                let match_ty = self.eval_expr(node_id, &args[2], ui_locals, None);
                if let Some(mid) = &elem_model_id {
                    if let Some((model, _)) = self.models.get(mid).copied() {
                        if let ExprKind::Str(where_field) = &args[1].kind {
                            match model.fields.iter().find(|f| f.name == *where_field) {
                                Some(mf) => {
                                    if match_ty != AionType::Unknown
                                        && !match_ty.is_assignable_to(&mf.ty)
                                    {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "`REMOVE_WHERE` match value for `{mid}.{where_field}` expects `{}`, found `{match_ty}`",
                                                    mf.ty
                                                ),
                                                args[2].span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected(mf.ty.to_string())
                                            .with_found(match_ty.to_string()),
                                        );
                                    }
                                }
                                None => {
                                    let valid_fields: Vec<&str> =
                                        model.fields.iter().map(|f| f.name.as_str()).collect();
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_UNKNOWN_FIELD",
                                            Phase::Checker,
                                            format!(
                                                "`REMOVE_WHERE` field `{where_field}` does not exist on model `{mid}`"
                                            ),
                                            args[1].span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(valid_fields.join(", "))
                                        .with_found(where_field.clone()),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            _ => {
                for a in args {
                    let _ = self.eval_expr(node_id, a, ui_locals, None);
                }
            }
        }
    }

    fn check_api_call_payload(
        &mut self,
        node_id: &str,
        api_id: &NodeId,
        api: &ApiNode,
        payload: &Expr,
        ui_locals: &HashMap<String, AionType>,
    ) {
        if let ExprKind::Object(entries) = &payload.kind {
            let provided: HashMap<&str, &Expr> =
                entries.iter().map(|(k, v)| (k.as_str(), v)).collect();

            for field in &api.input_fields {
                match provided.get(field.name.as_str()) {
                    None => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_API_INPUT_MISSING",
                                Phase::Checker,
                                format!(
                                    "CALL({api_id}, ...) in `{node_id}` is missing required input field `{}`: `{}`",
                                    field.name, field.ty
                                ),
                                payload.span,
                            )
                            .with_node_id(node_id)
                            .with_expected(format!("{}: {}", field.name, field.ty))
                            .with_fix_hint(format!(
                                "Add `{}: <{}>` to the payload passed to `{api_id}`.",
                                field.name, field.ty
                            )),
                        );
                    }
                    Some(val_expr) => {
                        if !self.check_expr_compatible(node_id, val_expr, &field.ty, ui_locals) {
                            let actual_ty =
                                self.eval_expr(node_id, val_expr, ui_locals, None);
                            if actual_ty != AionType::Unknown && !actual_ty.is_assignable_to(&field.ty)
                            {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "CALL({api_id}, ...) field `{}` expects `{}`, found `{actual_ty}`",
                                            field.name, field.ty
                                        ),
                                        val_expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(field.ty.to_string())
                                    .with_found(actual_ty.to_string()),
                                );
                            }
                        }
                    }
                }
            }
            for (k, v) in entries {
                if !api.input_fields.iter().any(|f| &f.name == k) {
                    let _ = self.eval_expr(node_id, v, ui_locals, None);
                    let known: Vec<&str> = api
                        .input_fields
                        .iter()
                        .map(|f| f.name.as_str())
                        .collect();
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_INPUT_FIELD",
                            Phase::Checker,
                            format!(
                                "CALL({api_id}, ...) in `{node_id}` passes unknown input field `{k}`"
                            ),
                            v.span,
                        )
                        .with_node_id(node_id)
                        .with_expected(if known.is_empty() {
                            "<none>".to_string()
                        } else {
                            known.join(", ")
                        })
                        .with_found(k.clone())
                        .with_fix_hint(if known.is_empty() {
                            format!("`{api_id}` declares no `IN{{...}}` fields; pass `{{}}`.")
                        } else {
                            format!(
                                "Allowed `IN{{...}}` fields for `{api_id}`: {}.",
                                known.join(", ")
                            )
                        }),
                    );
                }
            }
        } else {
            let _ = self.eval_expr(node_id, payload, ui_locals, None);
        }
    }

    fn check_api_bind(
        &mut self,
        node_id: &str,
        api: &ApiNode,
        signal_id: &NodeId,
        value_expr: &Expr,
        span: Span,
        ui_locals: &HashMap<String, AionType>,
    ) {
        let Some((sig, _)) = self.signals.get(signal_id).copied() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "E_UNKNOWN_NODE",
                    Phase::Checker,
                    format!(
                        "UI node `{node_id}` binds result to undefined signal `{signal_id}`"
                    ),
                    span,
                )
                .with_node_id(node_id)
                .with_fix_hint(format!("Declare signal `{signal_id}` before binding to it.")),
            );
            return;
        };

        let mut scope = ui_locals.clone();
        let res_ty = match &api.output {
            Some(ApiOutput::ModelRef(id)) => AionType::ModelRef(id.clone()),
            Some(ApiOutput::Type(ty)) => ty.clone(),
            Some(ApiOutput::Fields(_)) => AionType::Named("__api_out__".to_string()),
            None => AionType::Void,
        };
        scope.insert("res".to_string(), res_ty);

        let val_ty = self.eval_expr(node_id, value_expr, &scope, Some(api));
        let is_compat = match &val_ty {
            AionType::Named(t) if t == "__api_out__" => {
                matches!(&sig.ty, AionType::Any | AionType::Map(_, _))
            }
            _ => val_ty.is_assignable_to(&sig.ty),
        };
        if val_ty != AionType::Unknown && !is_compat {
            self.diagnostics.push(
                Diagnostic::error(
                    "E_TYPE_MISMATCH",
                    Phase::Checker,
                    format!(
                        "cannot bind `{val_ty}` to signal `{signal_id}` of type `{}`",
                        sig.ty
                    ),
                    span,
                )
                .with_node_id(node_id)
                .with_expected(sig.ty.to_string())
                .with_found(val_ty.to_string()),
            );
        }
    }

    fn check_stmt(
        &mut self,
        node_id: &str,
        stmt: &Stmt,
        locals: &mut HashMap<String, AionType>,
        mut_locals: &mut HashSet<String>,
        api_ctx: Option<&ApiNode>,
        in_loop: bool,
        expected_ret: Option<&AionType>,
    ) {
        match stmt {
            Stmt::Let {
                name,
                mutable,
                ty,
                value,
                fallback_err,
                span,
            } => {
                let val_ty = self.eval_expr(node_id, value, locals, api_ctx);
                if let Some(annotated) = ty {
                    if val_ty != AionType::Unknown && !val_ty.is_assignable_to(annotated) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_TYPE_MISMATCH",
                                Phase::Checker,
                                format!(
                                    "let `{name}` annotated as `{annotated}`, but expression has type `{val_ty}`"
                                ),
                                *span,
                            )
                            .with_node_id(node_id)
                            .with_expected(annotated.to_string())
                            .with_found(val_ty.to_string()),
                        );
                    }
                    locals.insert(name.clone(), annotated.clone());
                } else {
                    locals.insert(name.clone(), val_ty);
                }
                if *mutable {
                    mut_locals.insert(name.clone());
                }
                if let Some(err) = fallback_err {
                    let msg_ty = self.eval_expr(node_id, &err.message, locals, api_ctx);
                    if msg_ty != AionType::Unknown && !msg_ty.is_assignable_to(&AionType::Str) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_TYPE_MISMATCH",
                                Phase::Checker,
                                format!("ERR message must be `str`, found `{msg_ty}`"),
                                err.message.span,
                            )
                            .with_node_id(node_id),
                        );
                    }
                }
            }
            Stmt::Assign { name, value, span } => {
                let val_ty = self.eval_expr(node_id, value, locals, api_ctx);
                match locals.get(name).cloned() {
                    None => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_IDENT",
                                Phase::Checker,
                                format!("cannot assign to undefined variable `{name}` in `{node_id}`"),
                                *span,
                            )
                            .with_node_id(node_id)
                            .with_fix_hint(format!("Declare `let mut {name} = ...` before assigning to it.")),
                        );
                    }
                    Some(existing_ty) => {
                        if !mut_locals.contains(name) {
                            let mut diag = Diagnostic::error(
                                "E_IMMUTABLE_VAR",
                                Phase::Checker,
                                format!("cannot reassign immutable variable `{name}` in `{node_id}`"),
                                *span,
                            )
                            .with_node_id(node_id)
                            .with_fix_hint(format!(
                                "Declare `{name}` as mutable: `let mut {name} = ...`."
                            ));
                            if let Some(orig_node) = self
                                .program
                                .nodes
                                .iter()
                                .find(|n| n.id.as_str() == node_id)
                            {
                                let mut fixed_node = orig_node.clone();
                                let patched = match &mut fixed_node.kind {
                                    NodeKind::Api(api) => {
                                        mark_let_mutable_in_stmts(&mut api.body, name)
                                    }
                                    NodeKind::Fn(f) => mark_let_mutable_in_stmts(&mut f.body, name),
                                    NodeKind::Mw(mw) => {
                                        mark_let_mutable_in_stmts(&mut mw.body, name)
                                    }
                                    NodeKind::Job(job) => {
                                        mark_let_mutable_in_stmts(&mut job.body, name)
                                    }
                                    NodeKind::Task(task) => {
                                        mark_let_mutable_in_stmts(&mut task.body, name)
                                    }
                                    _ => false,
                                };
                                if patched {
                                    let mut fixed_code = String::new();
                                    aion_ast::format_flat_node(&fixed_node, &mut fixed_code);
                                    diag = diag.with_suggested_patch(serde_json::json!({
                                        "op": "UPSERT",
                                        "code": fixed_code.trim()
                                    }));
                                }
                            }
                            self.diagnostics.push(diag);
                        }
                        if val_ty != AionType::Unknown
                            && existing_ty != AionType::Unknown
                            && !val_ty.is_assignable_to(&existing_ty)
                        {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "cannot assign `{val_ty}` to `{name}` of type `{existing_ty}`"
                                    ),
                                    *span,
                                )
                                .with_node_id(node_id)
                                .with_expected(existing_ty.to_string())
                                .with_found(val_ty.to_string()),
                            );
                        }
                    }
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                let cond_ty = self.eval_expr(node_id, cond, locals, api_ctx);
                if cond_ty != AionType::Unknown
                    && cond_ty != AionType::Any
                    && cond_ty != AionType::Bool
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("`if` condition in `{node_id}` must be `bool`, found `{cond_ty}`"),
                            cond.span,
                        )
                        .with_node_id(node_id)
                        .with_expected("bool")
                        .with_found(cond_ty.to_string()),
                    );
                }
                let mut then_locals = locals.clone();
                let mut then_muts = mut_locals.clone();
                for s in then_body {
                    self.check_stmt(node_id, s, &mut then_locals, &mut then_muts, api_ctx, in_loop, expected_ret);
                }
                if let Some(eb) = else_body {
                    let mut else_locals = locals.clone();
                    let mut else_muts = mut_locals.clone();
                    for s in eb {
                        self.check_stmt(node_id, s, &mut else_locals, &mut else_muts, api_ctx, in_loop, expected_ret);
                    }
                }
            }
            Stmt::For {
                item,
                index,
                iter,
                body,
                ..
            } => {
                let iter_ty = self.eval_expr(node_id, iter, locals, api_ctx);
                let elem_ty = match iter_ty {
                    AionType::List(inner) => *inner,
                    AionType::Any | AionType::Unknown => AionType::Any,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_TYPE_MISMATCH",
                                Phase::Checker,
                                format!("`for` loop in `{node_id}` requires `list<T>`, found `{other}`"),
                                iter.span,
                            )
                            .with_node_id(node_id)
                            .with_expected("list<T>")
                            .with_found(other.to_string()),
                        );
                        AionType::Any
                    }
                };
                let mut loop_locals = locals.clone();
                let mut loop_muts = mut_locals.clone();
                loop_locals.insert(item.clone(), elem_ty);
                if let Some(idx_name) = index {
                    loop_locals.insert(idx_name.clone(), AionType::I32);
                }
                for s in body {
                    self.check_stmt(node_id, s, &mut loop_locals, &mut loop_muts, api_ctx, true, expected_ret);
                }
            }
            Stmt::Break { span } | Stmt::Continue { span } => {
                if !in_loop {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_OUTSIDE_LOOP",
                            Phase::Checker,
                            format!("`break`/`continue` in `{node_id}` is only valid inside a `for` loop"),
                            *span,
                        )
                        .with_node_id(node_id),
                    );
                }
            }
            Stmt::Expr {
                expr,
                fallback_err,
                flow,
                ..
            } => {
                if matches!(flow, Some(FlowControl::Ret)) {
                    if let Some(ret_ty) = expected_ret {
                        if !self.check_expr_compatible(node_id, expr, ret_ty, locals) {
                            let actual = self.eval_expr(node_id, expr, locals, api_ctx);
                            if actual != AionType::Unknown && !actual.is_assignable_to(ret_ty) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "`-> RET` in `{node_id}` expects `{ret_ty}`, found `{actual}`"
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(ret_ty.to_string())
                                    .with_found(actual.to_string()),
                                );
                            }
                        }
                    } else {
                        let _ = self.eval_expr(node_id, expr, locals, api_ctx);
                    }
                } else {
                    let _ = self.eval_expr(node_id, expr, locals, api_ctx);
                }
                if let Some(err) = fallback_err {
                    let _ = self.eval_expr(node_id, &err.message, locals, api_ctx);
                }
                if let Some(FlowControl::Err(err)) = flow {
                    let _ = self.eval_expr(node_id, &err.message, locals, api_ctx);
                }
            }
        }
    }

    fn eval_expr(
        &mut self,
        node_id: &str,
        expr: &Expr,
        locals: &HashMap<String, AionType>,
        api_ctx: Option<&ApiNode>,
    ) -> AionType {
        match &expr.kind {
            ExprKind::Int(_) => AionType::I32,
            ExprKind::Float(_) => AionType::F64,
            ExprKind::Str(_) => AionType::Str,
            ExprKind::Bool(_) => AionType::Bool,
            ExprKind::Null => AionType::Any,
            ExprKind::NodeRef(id) => {
                if let Some(ty) = self.signal_or_computed_ty(id) {
                    ty.clone()
                } else if id.prefix() == Some(NodePrefix::Model) && self.models.contains_key(id) {
                    AionType::ModelRef(id.clone())
                } else {
                    AionType::Unknown
                }
            }
            ExprKind::Ident(name) => {
                if name == "CFG" {
                    AionType::Named("__cfg__".to_string())
                } else if let Some(ty) = locals.get(name) {
                    ty.clone()
                } else if self.ext_nodes.contains_key(name) {
                    AionType::Named(format!("__ext__:{name}"))
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_IDENT",
                            Phase::Checker,
                            format!("undefined identifier `{name}` in `{node_id}`"),
                            expr.span,
                        )
                        .with_node_id(node_id)
                        .with_found(name.clone())
                        .with_fix_hint(format!(
                            "Declare `{name}` with `let {name} = ...` or check spelling."
                        )),
                    );
                    AionType::Unknown
                }
            }
            ExprKind::Member { object, field } => {
                let obj_ty = self.eval_expr(node_id, object, locals, api_ctx);
                match obj_ty {
                    AionType::Named(ref tag) if tag == "__cfg__" => {
                        if let Some(ty) = self.cfg_vars.get(field) {
                            ty.clone()
                        } else {
                            let known: Vec<&str> =
                                self.cfg_vars.keys().map(String::as_str).collect();
                            let cfg_patch_code = if let Some(cfg_node) = self
                                .program
                                .nodes
                                .iter()
                                .find(|n| matches!(n.kind, NodeKind::Cfg(_)))
                            {
                                let mut fixed_cfg = cfg_node.clone();
                                if let NodeKind::Cfg(ref mut c) = fixed_cfg.kind {
                                    c.vars.push(CfgVar {
                                        name: field.clone(),
                                        ty: AionType::Str,
                                        span: Span::default(),
                                    });
                                }
                                let mut out = String::new();
                                aion_ast::format_flat_node(&fixed_cfg, &mut out);
                                out.trim().to_string()
                            } else {
                                format!("#CFG:ENV{{{field}}}")
                            };
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_CFG_VAR",
                                    Phase::Checker,
                                    format!(
                                        "configuration variable `CFG.{field}` is not declared in `#CFG`"
                                    ),
                                    expr.span,
                                )
                                .with_node_id(node_id)
                                .with_expected(known.join(", "))
                                .with_found(field.clone())
                                .with_fix_hint(format!(
                                    "Add `{field}` to `#CFG:ENV{{...}}` or use one of: {}.",
                                    known.join(", ")
                                ))
                                .with_suggested_patch(serde_json::json!({
                                    "op": "UPSERT",
                                    "code": cfg_patch_code
                                })),
                            );
                            AionType::Unknown
                        }
                    }
                    AionType::Named(ref tag) if tag == "__api_in__" => {
                        if let Some(api) = api_ctx {
                            if let Some(f) = api.input_fields.iter().find(|f| &f.name == field) {
                                f.ty.clone()
                            } else {
                                let known: Vec<&str> = api
                                    .input_fields
                                    .iter()
                                    .map(|f| f.name.as_str())
                                    .collect();
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNKNOWN_INPUT_FIELD",
                                        Phase::Checker,
                                        format!(
                                            "input field `in.{field}` is not declared in `{node_id}` IN{{...}}"
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(known.join(", "))
                                    .with_found(field.clone()),
                                );
                                AionType::Unknown
                            }
                        } else {
                            AionType::Unknown
                        }
                    }
                    AionType::Named(ref tag) if tag == "__api_out__" => {
                        if let Some(api) = api_ctx {
                            if let Some(ApiOutput::Fields(fields)) = &api.output {
                                if let Some(f) = fields.iter().find(|f| &f.name == field) {
                                    f.ty.clone()
                                } else {
                                    let known: Vec<&str> =
                                        fields.iter().map(|f| f.name.as_str()).collect();
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_UNKNOWN_FIELD",
                                            Phase::Checker,
                                            format!(
                                                "API response field `res.{field}` is not declared in OUT{{...}}"
                                            ),
                                            expr.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(known.join(", "))
                                        .with_found(field.clone())
                                        .with_fix_hint(format!(
                                            "Available fields on `res`: {}.",
                                            known.join(", ")
                                        )),
                                    );
                                    AionType::Unknown
                                }
                            } else {
                                AionType::Unknown
                            }
                        } else {
                            AionType::Unknown
                        }
                    }
                    AionType::ModelRef(ref model_id) => {
                        if let Some((model, _)) = self.models.get(model_id) {
                            if let Some(f) = model.fields.iter().find(|f| &f.name == field) {
                                f.ty.clone()
                            } else {
                                let known: Vec<&str> =
                                    model.fields.iter().map(|f| f.name.as_str()).collect();
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNKNOWN_FIELD",
                                        Phase::Checker,
                                        format!(
                                            "model `{}` ({model_id}) has no field `{field}`",
                                            model.name
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(known.join(", "))
                                    .with_found(field.clone())
                                    .with_fix_hint(format!(
                                        "Use an existing field on `{}` ({}) or add `{field}: <type>` to `{model_id}`.",
                                        model.name,
                                        known.join(", ")
                                    )),
                                );
                                AionType::Unknown
                            }
                        } else {
                            AionType::Unknown
                        }
                    }
                    AionType::ExtType {
                        ext_alias: Some(ref alias),
                        ref name,
                    } => {
                        if let Some((_, Some(manifest), _)) = self.ext_nodes.get(alias) {
                            if let Some(fields) = manifest.types.get(name) {
                                if let Some(raw_ty) = fields.get(field) {
                                    return AionType::parse(raw_ty).unwrap_or(AionType::Unknown);
                                }
                                let known: Vec<&str> =
                                    fields.keys().map(String::as_str).collect();
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNKNOWN_FIELD",
                                        Phase::Ext,
                                        format!(
                                            "external type `@{name}` in `{}` has no field `{field}`",
                                            manifest.id
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(known.join(", "))
                                    .with_found(field.clone())
                                    .with_fix_hint(format!(
                                        "Available fields on `@{name}`: {}.",
                                        known.join(", ")
                                    )),
                                );
                            }
                        }
                        AionType::Unknown
                    }
                    AionType::Any => AionType::Any,
                    AionType::Unknown => AionType::Unknown,
                    _ => AionType::Unknown,
                }
            }
            ExprKind::Call { callee, args } => {
                // Check `<alias>.<method>(...)` or `ctx.<method>(...)`
                if let ExprKind::Member { object, field } = &callee.kind {
                    if let ExprKind::Ident(obj_name) = &object.kind {
                        if obj_name == "ctx"
                            || matches!(locals.get(obj_name), Some(AionType::Named(t)) if t == "__ctx__")
                        {
                            return self.check_ctx_call(node_id, field, args, expr.span, locals, api_ctx);
                        }
                        if self.ext_nodes.contains_key(obj_name) {
                            return self.check_ext_call(
                                node_id, obj_name, field, args, expr.span, locals, api_ctx,
                            );
                        }
                    }
                }
                // Check `#FN_name(args...)` flat backend function call
                if let ExprKind::NodeRef(fn_id) = &callee.kind {
                    if fn_id.prefix() == Some(NodePrefix::Fn) {
                        if let Some((fn_node, _)) = self.fns.get(fn_id).copied() {
                            if args.len() != fn_node.params.len() {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_ARG_COUNT",
                                        Phase::Checker,
                                        format!(
                                            "`{fn_id}` expects {} argument(s), found {}",
                                            fn_node.params.len(),
                                            args.len()
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(format!("{} argument(s)", fn_node.params.len()))
                                    .with_found(format!("{} argument(s)", args.len())),
                                );
                            }
                            for (idx, arg) in args.iter().enumerate() {
                                let actual = self.eval_expr(node_id, arg, locals, api_ctx);
                                if let Some(param) = fn_node.params.get(idx) {
                                    if actual != AionType::Unknown
                                        && !actual.is_assignable_to(&param.ty)
                                    {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "`{fn_id}` argument `{}` expects `{}`, found `{actual}`",
                                                    param.name, param.ty
                                                ),
                                                arg.span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected(param.ty.to_string())
                                            .with_found(actual.to_string()),
                                        );
                                    }
                                }
                            }
                            return fn_node.ret_ty.clone();
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_NODE",
                                    Phase::Checker,
                                    format!("call to undefined function `{fn_id}` in `{node_id}`"),
                                    expr.span,
                                )
                                .with_node_id(node_id),
                            );
                            return AionType::Unknown;
                        }
                    }
                }
                if let ExprKind::Ident(fname) = &callee.kind {
                    match fname.as_str() {
                        "UID" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "NOW" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::F64;
                        }
                        "TRIM" | "LOWER" | "UPPER" | "REPLACE" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                self.check_std_arg_type(node_id, fname, arg, &AionType::Str, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "JOIN" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(first) = args.first() {
                                let _ = self.validate_collection_list_arg(node_id, fname, first, locals, api_ctx);
                            }
                            if let Some(sep) = args.get(1) {
                                self.check_std_arg_type(node_id, fname, sep, &AionType::Str, locals, api_ctx);
                            }
                            for arg in args.iter().skip(2) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "FMT_TIME" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(secs) = args.first() {
                                self.check_std_arg_type(node_id, fname, secs, &AionType::F64, locals, api_ctx);
                            }
                            for arg in args.iter().skip(1) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "FMT_MONEY" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(amt) = args.first() {
                                self.check_std_arg_type(node_id, fname, amt, &AionType::F64, locals, api_ctx);
                            }
                            if let Some(sym) = args.get(1) {
                                self.check_std_arg_type(node_id, fname, sym, &AionType::Str, locals, api_ctx);
                            }
                            for arg in args.iter().skip(2) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "FMT_DATE" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(v) = args.first() {
                                let actual = self.eval_expr(node_id, v, locals, api_ctx);
                                if !matches!(
                                    actual,
                                    AionType::Str
                                        | AionType::I32
                                        | AionType::F64
                                        | AionType::Ts
                                        | AionType::Any
                                        | AionType::Unknown
                                ) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "`FMT_DATE` first argument in `{node_id}` expects `str | i32 | f64 | ts`, found `{actual}`"
                                            ),
                                            v.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected("str | i32 | f64 | ts")
                                        .with_found(actual.to_string()),
                                    );
                                }
                            }
                            if let Some(fmt) = args.get(1) {
                                self.check_std_arg_type(node_id, fname, fmt, &AionType::Str, locals, api_ctx);
                            }
                            for arg in args.iter().skip(2) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "JSON_STRINGIFY" | "TO_STR" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "SPLIT" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                self.check_std_arg_type(node_id, fname, arg, &AionType::Str, locals, api_ctx);
                            }
                            return AionType::List(Box::new(AionType::Str));
                        }
                        "CONTAINS" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Bool;
                        }
                        "LIST_PUSH" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            let mut list_ty = AionType::List(Box::new(AionType::Any));
                            if let Some(first) = args.first() {
                                list_ty = self.eval_expr(node_id, first, locals, api_ctx);
                            }
                            for arg in args.iter().skip(1) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return list_ty;
                        }
                        "FILTER" | "FILTER_CONTAINS" | "SORT_BY" => {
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
                                            expr.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(spec.signature.to_string())
                                        .with_found(format!("{} argument(s)", args.len())),
                                    );
                                }
                            }
                            let elem_ty = args.first().and_then(|first| {
                                self.validate_collection_list_arg(node_id, fname, first, locals, api_ctx)
                            });
                            let field_ty = args.get(1).and_then(|f_arg| {
                                self.validate_collection_field_arg(
                                    node_id,
                                    fname,
                                    elem_ty.as_ref(),
                                    f_arg,
                                    false,
                                    locals,
                                    api_ctx,
                                )
                            });
                            if let Some(arg2) = args.get(2) {
                                match fname.as_str() {
                                    "FILTER" => {
                                        self.validate_collection_match_arg(
                                            node_id,
                                            fname,
                                            field_ty.as_ref(),
                                            arg2,
                                            locals,
                                            api_ctx,
                                        );
                                    }
                                    "FILTER_CONTAINS" => {
                                        let q_ty = self.eval_expr(node_id, arg2, locals, api_ctx);
                                        if !matches!(
                                            q_ty,
                                            AionType::Str | AionType::Any | AionType::Unknown
                                        ) {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_TYPE_MISMATCH",
                                                    Phase::Checker,
                                                    format!(
                                                        "`FILTER_CONTAINS` query in `{node_id}` expects `str`, found `{q_ty}`"
                                                    ),
                                                    arg2.span,
                                                )
                                                .with_node_id(node_id)
                                                .with_expected("str")
                                                .with_found(q_ty.to_string()),
                                            );
                                        }
                                    }
                                    "SORT_BY" => {
                                        let dir_ty = self.eval_expr(node_id, arg2, locals, api_ctx);
                                        if !matches!(
                                            dir_ty,
                                            AionType::Str | AionType::Any | AionType::Unknown
                                        ) {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_TYPE_MISMATCH",
                                                    Phase::Checker,
                                                    format!(
                                                        "`SORT_BY` direction in `{node_id}` expects `str` (`\"asc\"` or `\"desc\"`), found `{dir_ty}`"
                                                    ),
                                                    arg2.span,
                                                )
                                                .with_node_id(node_id)
                                                .with_expected("\"asc\" | \"desc\"")
                                                .with_found(dir_ty.to_string()),
                                            );
                                        } else if let ExprKind::Str(dir_str) = &arg2.kind {
                                            if !dir_str.eq_ignore_ascii_case("asc")
                                                && !dir_str.eq_ignore_ascii_case("desc")
                                            {
                                                self.diagnostics.push(
                                                    Diagnostic::error(
                                                        "E_INVALID_PROP",
                                                        Phase::Checker,
                                                        format!(
                                                            "`SORT_BY` direction in `{node_id}` must be `\"asc\"` or `\"desc\"`, found `\"{dir_str}\"`"
                                                        ),
                                                        arg2.span,
                                                    )
                                                    .with_node_id(node_id)
                                                    .with_expected("asc | desc")
                                                    .with_found(dir_str.clone()),
                                                );
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            for arg in args.iter().skip(3) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::List(Box::new(elem_ty.unwrap_or(AionType::Any)));
                        }
                        "JSON_PARSE" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(raw) = args.first() {
                                self.check_std_arg_type(node_id, fname, raw, &AionType::Str, locals, api_ctx);
                            }
                            for arg in args.iter().skip(1) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Any;
                        }
                        "SUM" | "SUM_WHERE" => {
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
                                            expr.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(spec.signature.to_string())
                                        .with_found(format!("{} argument(s)", args.len())),
                                    );
                                }
                            }
                            let elem_ty = args.first().and_then(|first| {
                                self.validate_collection_list_arg(node_id, fname, first, locals, api_ctx)
                            });
                            if fname == "SUM" {
                                if let Some(field_arg) = args.get(1) {
                                    let _ = self.validate_collection_field_arg(
                                        node_id,
                                        fname,
                                        elem_ty.as_ref(),
                                        field_arg,
                                        true,
                                        locals,
                                        api_ctx,
                                    );
                                } else if let Some(ref et) = elem_ty {
                                    if !matches!(
                                        et,
                                        AionType::I32
                                            | AionType::F64
                                            | AionType::Any
                                            | AionType::Unknown
                                    ) {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "`SUM` without a field name in `{node_id}` requires `list<i32|f64>`, found `list<{et}>`"
                                                ),
                                                args[0].span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected("list<i32> | list<f64>")
                                            .with_found(format!("list<{et}>"))
                                            .with_fix_hint(
                                                "Pass a numeric field name as the second argument: `SUM(#S_list, \"amount\")`.",
                                            ),
                                        );
                                    }
                                }
                                for arg in args.iter().skip(2) {
                                    let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                                }
                            } else {
                                // SUM_WHERE(#S_list, sum_field, where_field, match_val)
                                if let Some(sum_field_arg) = args.get(1) {
                                    let _ = self.validate_collection_field_arg(
                                        node_id,
                                        fname,
                                        elem_ty.as_ref(),
                                        sum_field_arg,
                                        true,
                                        locals,
                                        api_ctx,
                                    );
                                }
                                let where_field_ty = args.get(2).and_then(|wf_arg| {
                                    self.validate_collection_field_arg(
                                        node_id,
                                        fname,
                                        elem_ty.as_ref(),
                                        wf_arg,
                                        false,
                                        locals,
                                        api_ctx,
                                    )
                                });
                                if let Some(match_arg) = args.get(3) {
                                    self.validate_collection_match_arg(
                                        node_id,
                                        fname,
                                        where_field_ty.as_ref(),
                                        match_arg,
                                        locals,
                                        api_ctx,
                                    );
                                }
                                for arg in args.iter().skip(4) {
                                    let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                                }
                            }
                            return AionType::F64;
                        }
                        "ROUND" | "MIN" | "MAX" | "CLAMP" | "ABS" | "FLOOR" | "CEIL" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for (idx, arg) in args.iter().enumerate() {
                                let expected = if fname == "ROUND" && idx == 1 {
                                    &AionType::I32
                                } else {
                                    &AionType::F64
                                };
                                self.check_std_arg_type(node_id, fname, arg, expected, locals, api_ctx);
                            }
                            return AionType::F64;
                        }
                        "TO_FLOAT" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::F64;
                        }
                        "COUNT" | "COUNT_WHERE" => {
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
                                            expr.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(spec.signature.to_string())
                                        .with_found(format!("{} argument(s)", args.len())),
                                    );
                                }
                            }
                            let elem_ty = args.first().and_then(|first| {
                                self.validate_collection_list_arg(node_id, fname, first, locals, api_ctx)
                            });
                            if fname == "COUNT_WHERE" {
                                let where_field_ty = args.get(1).and_then(|wf_arg| {
                                    self.validate_collection_field_arg(
                                        node_id,
                                        fname,
                                        elem_ty.as_ref(),
                                        wf_arg,
                                        false,
                                        locals,
                                        api_ctx,
                                    )
                                });
                                if let Some(match_arg) = args.get(2) {
                                    self.validate_collection_match_arg(
                                        node_id,
                                        fname,
                                        where_field_ty.as_ref(),
                                        match_arg,
                                        locals,
                                        api_ctx,
                                    );
                                }
                                for arg in args.iter().skip(3) {
                                    let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                                }
                            } else {
                                for arg in args.iter().skip(1) {
                                    let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                                }
                            }
                            return AionType::I32;
                        }
                        "LEN" | "TO_INT" => {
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
                                            expr.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(spec.signature.to_string())
                                        .with_found(format!("{} argument(s)", args.len())),
                                    );
                                }
                            }
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::I32;
                        }
                        "MAP_GET" => {
                            if args.len() < 2 || args.len() > 3 {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_ARG_COUNT",
                                        Phase::Checker,
                                        format!("`MAP_GET` expects 2..=3 arguments, found {}", args.len()),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected("MAP_GET(map, key, default?)".to_string())
                                    .with_found(format!("{} argument(s)", args.len())),
                                );
                            }
                            let mut default_ty = AionType::Any;
                            for (idx, arg) in args.iter().enumerate() {
                                let ty = self.eval_expr(node_id, arg, locals, api_ctx);
                                if idx == 2 && ty != AionType::Unknown {
                                    default_ty = ty;
                                }
                            }
                            return default_ty;
                        }
                        "REGEX_MATCH" | "REGEX_FIND" | "REGEX_REPLACE" => {
                            let expected_arity = if fname == "REGEX_REPLACE" { 3 } else { 2 };
                            if args.len() != expected_arity {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_ARG_COUNT",
                                        Phase::Checker,
                                        format!(
                                            "`{fname}` expects {expected_arity} arguments, found {}",
                                            args.len()
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(format!("{expected_arity} arguments"))
                                    .with_found(format!("{} arguments", args.len())),
                                );
                            }
                            if let Some(pat_arg) = args.get(1) {
                                if let ExprKind::Str(pat) = &pat_arg.kind {
                                    if let Err(err) = regex::Regex::new(pat) {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_INVALID_REGEX",
                                                Phase::Checker,
                                                format!("invalid regex pattern `{pat}` in `{fname}`: {err}"),
                                                pat_arg.span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected("valid regular expression pattern")
                                            .with_found(pat.clone())
                                            .with_fix_hint("Fix the regex syntax (Rust `regex` flavor)"),
                                        );
                                    }
                                }
                            }
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return match fname.as_str() {
                                "REGEX_MATCH" => AionType::Bool,
                                "REGEX_FIND" => AionType::List(Box::new(AionType::Str)),
                                _ => AionType::Str,
                            };
                        }
                        "SLEEP" => {
                            if args.len() != 1 {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_ARG_COUNT",
                                        Phase::Checker,
                                        format!("`SLEEP` expects 1 argument (milliseconds), found {}", args.len()),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected("1 argument (ms: i32)")
                                    .with_found(format!("{} arguments", args.len()))
                                    .with_fix_hint("Call SLEEP(1000) with duration in milliseconds"),
                                );
                            } else {
                                let arg_ty = self.eval_expr(node_id, &args[0], locals, api_ctx);
                                if !matches!(arg_ty, AionType::I32 | AionType::F64 | AionType::Any | AionType::Unknown) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!("`SLEEP` expects numeric milliseconds (`i32`), found `{arg_ty}`"),
                                            args[0].span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected("i32")
                                        .with_found(arg_ty.to_string())
                                        .with_fix_hint("Pass an integer number of milliseconds, e.g. SLEEP(1500)"),
                                    );
                                }
                            }
                            return AionType::Void;
                        }
                        "LOG" => {
                            if args.is_empty() || args.len() > 2 {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_ARG_COUNT",
                                        Phase::Checker,
                                        format!("`LOG` expects 1 or 2 arguments (msg, level?), found {}", args.len()),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected("1 or 2 arguments (msg: any, level?: str)")
                                    .with_found(format!("{} arguments", args.len()))
                                    .with_fix_hint("Call LOG(\"Procesando...\") or LOG(\"Advertencia\", \"WARN\")"),
                                );
                            } else {
                                let _ = self.eval_expr(node_id, &args[0], locals, api_ctx);
                                if let Some(lvl_arg) = args.get(1) {
                                    let lvl_ty = self.eval_expr(node_id, lvl_arg, locals, api_ctx);
                                    if !matches!(lvl_ty, AionType::Str | AionType::Any | AionType::Unknown) {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!("`LOG` level argument expects `str`, found `{lvl_ty}`"),
                                                lvl_arg.span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected("str")
                                            .with_found(lvl_ty.to_string())
                                            .with_fix_hint("Pass a string log level such as \"INFO\", \"WARN\", \"ERROR\", or \"DEBUG\""),
                                        );
                                    }
                                }
                            }
                            return AionType::Void;
                        }
                        _ => {}
                    }
                }
                let _ = self.eval_expr(node_id, callee, locals, api_ctx);
                for arg in args {
                    let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                }
                AionType::Any
            }
            ExprKind::Object(entries) => {
                for (_, val) in entries {
                    let _ = self.eval_expr(node_id, val, locals, api_ctx);
                }
                AionType::Map(Box::new(AionType::Str), Box::new(AionType::Any))
            }
            ExprKind::List(items) => {
                let mut elem_ty = AionType::Any;
                if let Some(first) = items.first() {
                    elem_ty = self.eval_expr(node_id, first, locals, api_ctx);
                }
                for item in items.iter().skip(1) {
                    let _ = self.eval_expr(node_id, item, locals, api_ctx);
                }
                AionType::List(Box::new(elem_ty))
            }
            ExprKind::Binary { op, left, right } => {
                let lty = self.eval_expr(node_id, left, locals, api_ctx);
                let rty = self.eval_expr(node_id, right, locals, api_ctx);
                match op {
                    BinaryOp::Eq
                    | BinaryOp::Ne
                    | BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge
                    | BinaryOp::And
                    | BinaryOp::Or => AionType::Bool,
                    BinaryOp::Add if lty == AionType::Str || rty == AionType::Str => AionType::Str,
                    BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div
                        if lty == AionType::F64 || rty == AionType::F64 =>
                    {
                        AionType::F64
                    }
                    _ => lty,
                }
            }
            ExprKind::Not(inner) => {
                let inner_ty = self.eval_expr(node_id, inner, locals, api_ctx);
                if inner_ty != AionType::Unknown
                    && inner_ty != AionType::Any
                    && inner_ty != AionType::Bool
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("unary `!` requires `bool`, found `{inner_ty}`"),
                            inner.span,
                        )
                        .with_node_id(node_id)
                        .with_expected("bool")
                        .with_found(inner_ty.to_string()),
                    );
                }
                AionType::Bool
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let cond_ty = self.eval_expr(node_id, cond, locals, api_ctx);
                if cond_ty != AionType::Unknown
                    && cond_ty != AionType::Any
                    && cond_ty != AionType::Bool
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("ternary condition requires `bool`, found `{cond_ty}`"),
                            cond.span,
                        )
                        .with_node_id(node_id)
                        .with_expected("bool")
                        .with_found(cond_ty.to_string())
                        .with_fix_hint("Use a boolean expression before `?` (e.g. `#S_ok ? \"OK\" : \"ERR\"`)."),
                    );
                }
                let then_ty = self.eval_expr(node_id, then_expr, locals, api_ctx);
                let else_ty = self.eval_expr(node_id, else_expr, locals, api_ctx);
                let numeric_pair = matches!(
                    (&then_ty, &else_ty),
                    (AionType::I32, AionType::F64) | (AionType::F64, AionType::I32)
                );
                if then_ty != AionType::Unknown
                    && then_ty != AionType::Any
                    && else_ty != AionType::Unknown
                    && else_ty != AionType::Any
                    && then_ty != else_ty
                    && !numeric_pair
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("ternary branches have incompatible types `{then_ty}` and `{else_ty}`"),
                            else_expr.span,
                        )
                        .with_node_id(node_id)
                        .with_expected(then_ty.to_string())
                        .with_found(else_ty.to_string()),
                    );
                }
                if then_ty == AionType::F64 || else_ty == AionType::F64 {
                    AionType::F64
                } else if then_ty != AionType::Unknown && then_ty != AionType::Any {
                    then_ty
                } else {
                    else_ty
                }
            }
        }
    }

    fn check_ctx_call(
        &mut self,
        node_id: &str,
        method: &str,
        args: &[Expr],
        span: Span,
        locals: &HashMap<String, AionType>,
        api_ctx: Option<&ApiNode>,
    ) -> AionType {
        for arg in args {
            let _ = self.eval_expr(node_id, arg, locals, api_ctx);
        }
        match method {
            "hdr" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.hdr` expects 1 argument (header name), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.hdr(name: str) -> str"),
                    );
                }
                AionType::Str
            }
            "get" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.get` expects 1 argument (key), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.get(key: str) -> any"),
                    );
                }
                AionType::Any
            }
            "set" => {
                if args.len() != 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.set` expects 2 arguments (key, value), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.set(key: str, value: any) -> void"),
                    );
                }
                AionType::Void
            }
            "param" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.param` expects 1 argument (route param name), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.param(name: str) -> str"),
                    );
                }
                AionType::Str
            }
            "query" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.query` expects 1 argument (query param name), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.query(name: str) -> str"),
                    );
                }
                AionType::Str
            }
            "raw_body" => {
                if !args.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.raw_body` expects 0 arguments, found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.raw_body() -> bytes"),
                    );
                }
                AionType::Bytes
            }
            "raw_body_str" => {
                if !args.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.raw_body_str` expects 0 arguments, found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.raw_body_str() -> str"),
                    );
                }
                AionType::Str
            }
            "is_cancelled" => {
                if !args.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.is_cancelled` expects 0 arguments, found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.is_cancelled() -> bool"),
                    );
                }
                AionType::Bool
            }
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_UNKNOWN_METHOD",
                        Phase::Checker,
                        format!("context `ctx` has no method `{other}`"),
                        span,
                    )
                    .with_node_id(node_id)
                    .with_expected("hdr, get, set, param, query, raw_body, raw_body_str, is_cancelled")
                    .with_found(other.to_string())
                    .with_fix_hint("Use one of `ctx.hdr(name)`, `ctx.get(key)`, `ctx.set(key, value)`, `ctx.param(name)`, or `ctx.query(name)`."),
                );
                AionType::Unknown
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_ext_call(
        &mut self,
        node_id: &str,
        alias: &str,
        method: &str,
        args: &[Expr],
        span: Span,
        locals: &HashMap<String, AionType>,
        api_ctx: Option<&ApiNode>,
    ) -> AionType {
        let arg_types: Vec<AionType> = args
            .iter()
            .map(|a| self.eval_expr(node_id, a, locals, api_ctx))
            .collect();

        let Some((ext_node, manifest_opt, _)) = self.ext_nodes.get(alias).copied() else {
            return AionType::Unknown;
        };

        let Some(manifest) = manifest_opt else {
            // Already reported E_EXT_NOT_FOUND in collect_symbols.
            return AionType::Unknown;
        };

        let Some(sig) = manifest.fns.get(method) else {
            let available: BTreeMap<&str, String> = manifest
                .fns
                .iter()
                .map(|(name, s)| (name.as_str(), s.format_signature(name)))
                .collect();
            let sig_list: Vec<String> = available.values().cloned().collect();
            let names_list: Vec<&str> = available.keys().copied().collect();

            self.diagnostics.push(
                Diagnostic::error(
                    "E_EXT_METHOD_NOT_FOUND",
                    Phase::Ext,
                    format!(
                        "method `{method}` does not exist on external module `{}@{}` (alias `{alias}`)",
                        ext_node.module_id, manifest.ver
                    ),
                    span,
                )
                .with_node_id(node_id)
                .with_expected(sig_list.join("; "))
                .with_found(format!("{alias}.{method}"))
                .with_fix_hint(format!(
                    "Replace `{alias}.{method}` with a valid method from `{}`: {}.",
                    manifest.id,
                    names_list.join(", ")
                )),
            );
            return AionType::Unknown;
        };

        let min_args = sig.args.iter().filter(|a| !a.opt).count();
        let max_args = sig.args.len();
        if args.len() < min_args || args.len() > max_args {
            self.diagnostics.push(
                Diagnostic::error(
                    "E_EXT_ARG_COUNT",
                    Phase::Ext,
                    format!(
                        "`{alias}.{method}` expects {min_args}..={max_args} argument(s), found {}",
                        args.len()
                    ),
                    span,
                )
                .with_node_id(node_id)
                .with_expected(sig.format_signature(method))
                .with_found(format!("{} argument(s)", args.len()))
                .with_fix_hint(format!(
                    "Update call to match `{}`.",
                    sig.format_signature(method)
                )),
            );
            return AionType::Unknown;
        }

        for (idx, (arg_expr, actual_ty)) in args.iter().zip(arg_types.iter()).enumerate() {
            let expected_spec = &sig.args[idx];
            if let Ok(mut expected_ty) = AionType::parse(&expected_spec.t) {
                attach_ext_alias(&mut expected_ty, alias);
                if *actual_ty != AionType::Unknown && !actual_ty.is_assignable_to(&expected_ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_EXT_ARG_TYPE",
                            Phase::Ext,
                            format!(
                                "argument `{}` (#{}) of `{alias}.{method}` expects `{}`, found `{}`",
                                expected_spec.n,
                                idx + 1,
                                expected_spec.t,
                                actual_ty
                            ),
                            arg_expr.span,
                        )
                        .with_node_id(node_id)
                        .with_expected(sig.format_signature(method))
                        .with_found(format!("{}: {}", expected_spec.n, actual_ty))
                        .with_fix_hint(format!(
                            "Pass a `{}` value for `{}` in `{alias}.{method}`.",
                            expected_spec.t, expected_spec.n
                        )),
                    );
                }
            }
        }

        let mut ret_ty = AionType::parse(&sig.ret).unwrap_or(AionType::Unknown);
        attach_ext_alias(&mut ret_ty, alias);
        ret_ty
    }

    fn check_ui_layout(&mut self) {
        if self.uis.is_empty() {
            return;
        }
        // Skip layout calculation if a UI cycle was already reported.
        if self
            .diagnostics
            .iter()
            .any(|d| d.code == "E_CIRCULAR_REF")
        {
            return;
        }

        let signals = aion_runtime_ui::SignalStore::from_program(self.program);
        for viewport in [
            aion_runtime_ui::Viewport::MOBILE,
            aion_runtime_ui::Viewport::DESKTOP,
        ] {
            if let Ok(layout_tree) =
                aion_runtime_ui::compute_layout(self.program, viewport, Some(&signals))
            {
                for issue in layout_tree.detect_overflows() {
                    let span = self
                        .uis
                        .get(&issue.child_id)
                        .map(|(_, s)| *s)
                        .unwrap_or_default();
                    let parent_desc = issue
                        .parent_id
                        .as_ref()
                        .map(|p| format!("container `{p}`"))
                        .unwrap_or_else(|| format!("viewport `{}`", issue.viewport_name));
                    let fix_hint = match &issue.parent_id {
                        Some(pid) => format!(
                            "Reduce `{}` size (currently {:.0}x{:.0}px) to fit within {:.0}x{:.0}px on {} viewport, use percentage width, or add `scroll` to `{pid}`.",
                            issue.child_id,
                            issue.child_width,
                            issue.child_height,
                            issue.container_width,
                            issue.container_height,
                            issue.viewport_name
                        ),
                        None => format!(
                            "Reduce `{}` size (currently {:.0}x{:.0}px) to fit within {:.0}x{:.0}px on {} viewport.",
                            issue.child_id,
                            issue.child_width,
                            issue.child_height,
                            issue.container_width,
                            issue.container_height,
                            issue.viewport_name
                        ),
                    };

                    let suggested_patch = if issue.axis == "vertical" {
                        issue.parent_id.as_ref().map(|pid| {
                            serde_json::json!({
                                "op": "SET_PROP",
                                "id": pid.as_str(),
                                "prop": "scroll",
                                "value": true
                            })
                        })
                    } else {
                        Some(serde_json::json!({
                            "op": "SET_PROP",
                            "id": issue.child_id.as_str(),
                            "prop": "w",
                            "value": (issue.container_width.floor() as i64).max(1)
                        }))
                    };

                    let mut diag = Diagnostic::error(
                        "E_UI_OVERFLOW",
                        Phase::Checker,
                        format!(
                            "UI node `{}` overflows {} ({}) on {} viewport ({:.0}x{:.0}px > {:.0}x{:.0}px)",
                            issue.child_id,
                            parent_desc,
                            issue.axis,
                            issue.viewport_name,
                            issue.child_width,
                            issue.child_height,
                            issue.container_width,
                            issue.container_height,
                        ),
                        span,
                    )
                    .with_node_id(issue.child_id.as_str())
                    .with_expected(format!(
                        "<= {:.0}x{:.0}px",
                        issue.container_width, issue.container_height
                    ))
                    .with_found(format!("{:.0}x{:.0}px", issue.child_width, issue.child_height))
                    .with_fix_hint(fix_hint);
                    if let Some(patch) = suggested_patch {
                        diag = diag.with_suggested_patch(patch);
                    }
                    self.diagnostics.push(diag);
                }
            }
        }
    }

    fn warn_if_sensitive_exposure(&mut self, node_id: &str, sink: &str, expr: &Expr) {
        let mut exposed: Vec<String> = Vec::new();
        self.collect_sensitive_refs_in_expr(expr, &mut exposed);
        for sig_id in exposed {
            self.diagnostics.push(
                Diagnostic::warning(
                    "W_SENSITIVE_EXPOSURE",
                    Phase::Checker,
                    format!(
                        "sensitive signal `{sig_id}` is exposed in `{sink}` on node `{node_id}`"
                    ),
                    expr.span,
                )
                .with_node_id(node_id)
                .with_expected("non-sensitive display message")
                .with_found(sig_id)
                .with_fix_hint(format!(
                    "Avoid interpolating or passing `@sensitive` signals into `{sink}` messages."
                )),
            );
        }
    }

    fn collect_sensitive_refs_in_expr(&self, expr: &Expr, out: &mut Vec<String>) {
        match &expr.kind {
            ExprKind::NodeRef(id) => {
                if let Some((sig, _)) = self.signals.get(id) {
                    if sig.sensitive && !out.contains(&id.as_str().to_string()) {
                        out.push(id.as_str().to_string());
                    }
                }
            }
            ExprKind::Str(s) => {
                let mut rest = s.as_str();
                while let Some(open) = rest.find('{') {
                    let after = &rest[open + 1..];
                    if let Some(close) = after.find('}') {
                        let inner = &after[..close];
                        let sig_name = inner.split('.').next().unwrap_or(inner);
                        if sig_name.starts_with("#S") {
                            let nid = NodeId::new(sig_name);
                            if let Some((sig, _)) = self.signals.get(&nid) {
                                if sig.sensitive && !out.contains(&sig_name.to_string()) {
                                    out.push(sig_name.to_string());
                                }
                            }
                        }
                        rest = &after[close + 1..];
                    } else {
                        break;
                    }
                }
            }
            ExprKind::Binary { left, right, .. } => {
                self.collect_sensitive_refs_in_expr(left, out);
                self.collect_sensitive_refs_in_expr(right, out);
            }
            ExprKind::Not(inner) => self.collect_sensitive_refs_in_expr(inner, out),
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                self.collect_sensitive_refs_in_expr(cond, out);
                self.collect_sensitive_refs_in_expr(then_expr, out);
                self.collect_sensitive_refs_in_expr(else_expr, out);
            }
            ExprKind::Call { args, .. } => {
                for a in args {
                    self.collect_sensitive_refs_in_expr(a, out);
                }
            }
            ExprKind::Member { object, .. } => self.collect_sensitive_refs_in_expr(object, out),
            ExprKind::List(items) => {
                for it in items {
                    self.collect_sensitive_refs_in_expr(it, out);
                }
            }
            ExprKind::Object(entries) => {
                for (_, v) in entries {
                    self.collect_sensitive_refs_in_expr(v, out);
                }
            }
            _ => {}
        }
    }
}

fn is_sensitive_signal_name(sig_id: &str) -> bool {
    let raw = sig_id
        .strip_prefix("#S_")
        .or_else(|| sig_id.strip_prefix("#S"))
        .unwrap_or(sig_id)
        .to_ascii_lowercase();
    if raw.is_empty() {
        return false;
    }
    const SENSITIVE_TOKENS: &[&str] = &[
        "password",
        "passwd",
        "pwd",
        "passphrase",
        "secret",
        "token",
        "jwt",
        "apikey",
        "pin",
        "cvv",
        "ssn",
        "privatekey",
    ];
    if matches!(
        raw.as_str(),
        "api_key" | "private_key" | "auth_token" | "access_token" | "refresh_token"
    ) {
        return true;
    }
    raw.split('_').any(|tok| SENSITIVE_TOKENS.contains(&tok))
}

fn attach_ext_alias(ty: &mut AionType, alias: &str) {
    match ty {
        AionType::ExtType { ext_alias, .. } => {
            *ext_alias = Some(alias.to_string());
        }
        AionType::List(inner) => attach_ext_alias(inner, alias),
        AionType::Map(k, v) => {
            attach_ext_alias(k, alias);
            attach_ext_alias(v, alias);
        }
        _ => {}
    }
}

fn is_valid_duration_str(s: &str) -> bool {
    let trimmed = s.trim();
    for suffix in ["ms", "s", "m", "h", "d"] {
        if let Some(num) = trimmed.strip_suffix(suffix) {
            return num.parse::<u64>().map(|v| v > 0).unwrap_or(false);
        }
    }
    false
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, &ac) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1)
                .min(curr[j] + 1)
                .min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

fn closest_match<'a>(needle: &str, candidates: &[&'a str], max_dist: usize) -> Option<&'a str> {
    let needle_lc = needle.to_ascii_lowercase();
    let mut best: Option<(&'a str, usize)> = None;
    let mut tied = false;
    for &cand in candidates {
        let d = levenshtein(&needle_lc, &cand.to_ascii_lowercase());
        if d > max_dist {
            continue;
        }
        match best {
            None => {
                best = Some((cand, d));
                tied = false;
            }
            Some((_, best_d)) if d < best_d => {
                best = Some((cand, d));
                tied = false;
            }
            Some((_, best_d)) if d == best_d => {
                tied = true;
            }
            _ => {}
        }
    }
    if tied {
        None
    } else {
        best.map(|(c, _)| c)
    }
}

fn canonical_ui_prop_alias(key: &str) -> Option<&'static str> {
    match key.to_ascii_lowercase().as_str() {
        "width" => Some("w"),
        "height" => Some("h"),
        "background" | "background_color" | "bgcolor" => Some("bg"),
        "radius" | "border_radius" => Some("r"),
        "padding" => Some("pad"),
        "padding_x" | "px" => Some("pad_x"),
        "padding_y" | "py" => Some("pad_y"),
        "direction" => Some("dir"),
        "font_size" => Some("size"),
        "font_weight" => Some("weight"),
        "scrollable" => Some("scroll"),
        "max_width" => Some("max_w"),
        _ => None,
    }
}

fn std_icon_alias(icon: &str) -> Option<&'static str> {
    match icon.to_ascii_lowercase().as_str() {
        "delete" | "remove" | "bin" => Some("trash"),
        "plus" => Some("add"),
        "gear" | "cog" => Some("settings"),
        "cancel" | "x" => Some("close"),
        "pencil" => Some("edit"),
        _ => None,
    }
}

fn mark_let_mutable_in_stmts(stmts: &mut [Stmt], target: &str) -> bool {
    for stmt in stmts.iter_mut() {
        match stmt {
            Stmt::Let { name, mutable, .. } if name == target => {
                *mutable = true;
                return true;
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                if mark_let_mutable_in_stmts(then_body, target) {
                    return true;
                }
                if let Some(eb) = else_body {
                    if mark_let_mutable_in_stmts(eb, target) {
                        return true;
                    }
                }
            }
            Stmt::For { body, .. } => {
                if mark_let_mutable_in_stmts(body, target) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn normalize_canvas_cmd_expr(expr: &mut Expr) -> bool {
    let mut changed = false;
    match &mut expr.kind {
        ExprKind::Object(entries) => {
            let has_op = entries.iter().any(|(k, _)| k == "op");
            if !has_op {
                let mut detected_op: Option<String> = None;
                for (k, v) in entries.iter_mut() {
                    if k == "type" || k == "kind" {
                        if let ExprKind::Str(s) = &v.kind {
                            if aion_ast::canvas_op_spec(s).is_some() {
                                *k = "op".to_string();
                                detected_op = Some(s.clone());
                                changed = true;
                                break;
                            }
                        }
                    }
                }
                if let Some(op_val) = detected_op {
                    if op_val == "circle" || op_val == "arc" {
                        let has_cx = entries.iter().any(|(k, _)| k == "cx");
                        let has_cy = entries.iter().any(|(k, _)| k == "cy");
                        let has_r = entries.iter().any(|(k, _)| k == "r");
                        for (k, _) in entries.iter_mut() {
                            if k == "x" && !has_cx {
                                *k = "cx".to_string();
                                changed = true;
                            } else if k == "y" && !has_cy {
                                *k = "cy".to_string();
                                changed = true;
                            } else if k == "radius" && !has_r {
                                *k = "r".to_string();
                                changed = true;
                            }
                        }
                    }
                }
            }
        }
        ExprKind::List(items) => {
            for it in items {
                if normalize_canvas_cmd_expr(it) {
                    changed = true;
                }
            }
        }
        _ => {}
    }
    changed
}

fn normalize_canvas_cmds_in_action(action: &mut EventAction) -> bool {
    let mut changed = false;
    match action {
        EventAction::Set { value, .. } => {
            changed |= normalize_canvas_cmd_expr(value);
        }
        EventAction::Generic { name, args } if name == "PUSH" || name == "SETAT" => {
            for a in args.iter_mut().skip(1) {
                changed |= normalize_canvas_cmd_expr(a);
            }
        }
        EventAction::Block { actions } => {
            for a in actions {
                changed |= normalize_canvas_cmds_in_action(a);
            }
        }
        _ => {}
    }
    changed
}

fn suggest_prefixed_node_id(node_id: &str, module_stem: &str) -> String {
    let clean_stem: String = module_stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    let stem = if clean_stem.is_empty() {
        "mod".to_string()
    } else {
        clean_stem.to_ascii_lowercase()
    };
    if let Some((prefix, rest)) = node_id.split_once('_') {
        format!("{prefix}_{stem}_{rest}")
    } else {
        format!("{node_id}_{stem}")
    }
}

fn normalize_canvas_cmds_in_node(node: &mut aion_ast::FlatNode) -> bool {
    let mut changed = false;
    match &mut node.kind {
        NodeKind::Signal(sig) => {
            changed |= normalize_canvas_cmd_expr(&mut sig.init);
        }
        NodeKind::Ui(ui) => {
            for ev in &mut ui.events {
                changed |= normalize_canvas_cmds_in_action(&mut ev.action);
            }
        }
        NodeKind::Action(act) => {
            for a in &mut act.actions {
                changed |= normalize_canvas_cmds_in_action(a);
            }
        }
        _ => {}
    }
    changed
}
>>>>>>> 5f1bc0f21ce799cb0f8afc52593a55ca128324b2
