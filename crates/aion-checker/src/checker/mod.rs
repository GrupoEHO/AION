mod backend;
mod deferred;
mod expr;
mod layout_and_security;
mod types_and_cycles;
mod ui;

use layout_and_security::*;

use std::collections::{HashMap, HashSet};

use aion_ast::{
    ActionNode, AionType, ApiNode, ComputedNode, Diagnostic, DiagnosticReport, EnumNode,
    EventAction, Expr, ExprKind, ExtNode, FnNode, JobNode, ModelNode, MwNode, NodeId, NodeKind,
    Phase, Program, SignalNode, Span, SrvNode, TaskNode, TestNode, ThemeNode, ThemeToken, UiArg,
    UiBody, UiNode,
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
    collect_explicit_any_warnings(program, &mut checker.diagnostics);
    DiagnosticReport::from_diagnostics(checker.diagnostics)
}

fn type_contains_any(ty: &AionType) -> bool {
    match ty {
        AionType::Any => true,
        AionType::List(inner) | AionType::Opt(inner) => type_contains_any(inner),
        AionType::Map(k, v) => {
            if matches!(k.as_ref(), AionType::Str) && matches!(v.as_ref(), AionType::Any) {
                false // `map<str, any>` is the explicit JSON/EXT object map type
            } else {
                type_contains_any(k) || type_contains_any(v)
            }
        }
        _ => false,
    }
}

/// Emits `W_EXPLICIT_ANY` warnings when user declarations use `any` instead of a concrete type,
/// `opt<T>`, or a structural `#M_*` model.
fn collect_explicit_any_warnings(program: &Program, diagnostics: &mut Vec<Diagnostic>) {
    let mut emit = |node_id: &str, ctx: &str, ty: &AionType, span: Span| {
        if type_contains_any(ty) {
            diagnostics.push(
                Diagnostic::warning(
                    "W_EXPLICIT_ANY",
                    Phase::Checker,
                    format!("{ctx} in `{node_id}` uses `{ty}`; prefer a concrete type, `opt<T>`, or a structural `#M_*` model"),
                    span,
                )
                .with_node_id(node_id)
                .with_expected("concrete type (str, i32, f64, bool, #M_*, opt<T>)")
                .with_found(ty.to_string())
                .with_fix_hint("Replace `any` with a concrete type, `opt<T>`, or a `#M_*` model (structural subtyping works like Go interfaces)."),
            );
        }
    };

    for node in &program.nodes {
        match &node.kind {
            NodeKind::Signal(s) => emit(node.id.as_str(), "signal", &s.ty, node.span),
            NodeKind::Computed(c) => emit(node.id.as_str(), "computed signal", &c.ty, node.span),
            NodeKind::Model(m) => {
                for f in &m.fields {
                    emit(node.id.as_str(), &format!("model field `{}`", f.name), &f.ty, f.span);
                }
            }
            NodeKind::Fn(f) => {
                for p in &f.params {
                    emit(node.id.as_str(), &format!("parameter `{}`", p.name), &p.ty, p.span);
                }
                emit(node.id.as_str(), "return type", &f.ret_ty, node.span);
            }
            NodeKind::Action(a) => {
                for p in &a.params {
                    emit(node.id.as_str(), &format!("action parameter `{}`", p.name), &p.ty, p.span);
                }
            }
            NodeKind::Api(api) => {
                for f in &api.input_fields {
                    emit(node.id.as_str(), &format!("API input `{}`", f.name), &f.ty, f.span);
                }
                if let Some(out) = &api.output {
                    match out {
                        aion_ast::ApiOutput::Fields(fs) => {
                            for f in fs {
                                emit(node.id.as_str(), &format!("API output `{}`", f.name), &f.ty, f.span);
                            }
                        }
                        aion_ast::ApiOutput::Type(t) => emit(node.id.as_str(), "API output", t, node.span),
                        aion_ast::ApiOutput::ModelRef(_) => {}
                    }
                }
            }
            _ => {}
        }
    }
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
            EventAction::Block { actions } | EventAction::For { actions, .. } => {
                for s in actions {
                    walk_action_refs(s, refs);
                }
            }
            EventAction::If {
                then_actions,
                else_actions,
                ..
            } => {
                for s in then_actions {
                    walk_action_refs(s, refs);
                }
                if let Some(ea) = else_actions {
                    for s in ea {
                        walk_action_refs(s, refs);
                    }
                }
            }
            _ => {}
        }
    }

    let mut referenced: HashSet<NodeId> = HashSet::new();

    for node in &program.nodes {
        match &node.kind {
            NodeKind::Use(u) if u.deferred => {
                if let Some(entry_id) = &u.entry {
                    referenced.insert(entry_id.clone());
                }
            }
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
    enums: HashMap<NodeId, (&'a EnumNode, Span)>,
    models: HashMap<NodeId, (&'a ModelNode, Span)>,
    apis: HashMap<NodeId, (&'a ApiNode, Span)>,
    fns: HashMap<NodeId, (&'a FnNode, Span)>,
    jobs: HashMap<NodeId, (&'a JobNode, Span)>,
    tasks: HashMap<NodeId, (&'a TaskNode, Span)>,
    signals: HashMap<NodeId, (&'a SignalNode, Span)>,
    computed: HashMap<NodeId, (&'a ComputedNode, Span)>,
    actions: HashMap<NodeId, (&'a ActionNode, Span)>,
    themes: Vec<(NodeId, &'a ThemeNode, Span)>,
    theme_tokens: HashMap<String, &'a ThemeToken>,
    tests: HashMap<NodeId, (&'a TestNode, Span)>,
    uis: HashMap<NodeId, (&'a UiNode, Span)>,
    canvas_signals: HashSet<NodeId>,
    deferred_modules: HashMap<String, (&'a aion_ast::UseNode, Span)>,
    node_modules: HashMap<NodeId, String>,
    deferred_entries: HashMap<NodeId, String>,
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
            enums: HashMap::new(),
            models: HashMap::new(),
            apis: HashMap::new(),
            fns: HashMap::new(),
            jobs: HashMap::new(),
            tasks: HashMap::new(),
            signals: HashMap::new(),
            computed: HashMap::new(),
            actions: HashMap::new(),
            themes: Vec::new(),
            theme_tokens: HashMap::new(),
            tests: HashMap::new(),
            uis: HashMap::new(),
            canvas_signals: HashSet::new(),
            deferred_modules: HashMap::new(),
            node_modules: HashMap::new(),
            deferred_entries: HashMap::new(),
        }
    }

    fn run(&mut self) {
        self.collect_symbols();
        self.check_deferred_modules();
        self.check_enums();
        self.check_themes();
        self.check_models();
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
        self.check_tests();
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
            if let Some(mod_id) = &node.module_id {
                self.node_modules.insert(node.id.clone(), mod_id.clone());
            }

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
                NodeKind::Use(u) => {
                    if u.deferred {
                        if let Some(alias) = &u.namespace {
                            self.deferred_modules.insert(alias.clone(), (u, node.span));
                            if let Some(entry_id) = &u.entry {
                                self.deferred_entries.insert(entry_id.clone(), alias.clone());
                            }
                        }
                    }
                }
                NodeKind::Srv(srv) => {
                    self.srvs.insert(node.id.clone(), (srv, node.span));
                }
                NodeKind::Mw(mw) => {
                    self.mws.insert(node.id.clone(), (mw, node.span));
                }
                NodeKind::Enum(e) => {
                    self.enums.insert(node.id.clone(), (e, node.span));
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
                NodeKind::Theme(theme) => {
                    for tok in &theme.tokens {
                        self.theme_tokens.entry(tok.name.clone()).or_insert(tok);
                    }
                    self.themes.push((node.id.clone(), theme, node.span));
                }
                NodeKind::Test(t) => {
                    self.tests.insert(node.id.clone(), (t, node.span));
                }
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

}
