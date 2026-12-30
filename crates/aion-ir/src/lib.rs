use std::collections::{BTreeMap, BTreeSet};

use aion_ast::{
    canonical_ui_args, expand_components, expand_parameterized_actions, expand_theme, AionType,
    Diagnostic, EventAction, Expr, ExprKind, FlatNode, NodeId, NodeKind, Program, UiArg, UiBody,
};
use serde::{Deserialize, Serialize};

/// Lowering options controlling which normalization passes run when building [`LoweredProgram`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LowerOptions {
    /// Expand `#CMP_*` flat components with default params and `#SLOT` forwarding.
    pub expand_components: bool,
    /// Lower `#THEME` tokens (`theme.<tok>`) to static hex colors or reactive `#C___theme_*` signals.
    pub expand_theme: bool,
    /// Inline parameterized `RUN(#ACT_id, arg1, ...)` calls into `EventAction::Block`.
    pub expand_param_actions: bool,
    /// Rewrite legacy positional UI arguments into canonical `key:value` `UiArg::Named` entries.
    pub canonicalize_ui_args: bool,
}

impl Default for LowerOptions {
    fn default() -> Self {
        Self {
            expand_components: true,
            expand_theme: true,
            expand_param_actions: false,
            canonicalize_ui_args: true,
        }
    }
}

impl LowerOptions {
    /// Options for UI bundle targets (Web, Android, iOS, Desktop, Embedded).
    pub fn ui_target() -> Self {
        Self::default()
    }

    /// Options for `aion_sim` headless simulator (keeps parameterized `#ACT` intact for trace clarity).
    pub fn simulator() -> Self {
        Self {
            expand_components: true,
            expand_theme: true,
            expand_param_actions: false,
            canonicalize_ui_args: false,
        }
    }
}

/// Static least-privilege capability summary inferred from a lowered AION program.
/// Used by platform generators (e.g. Android `AndroidManifest.xml`, iOS `Info.plist`) to emit
/// only the OS permissions actually required by the app.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramCapabilities {
    pub uses_network: bool,
    pub uses_notifications: bool,
    pub uses_vibration: bool,
    pub uses_sqlite: bool,
    pub uses_clipboard: bool,
    pub uses_local_persist: bool,
}

/// Normalized, target-agnostic intermediate representation shared by Web, Android, iOS,
/// Desktop, Embedded, and `aion_sim`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoweredProgram {
    /// Fully lowered flat-graph [`Program`].
    pub program: Program,
    /// Declared `#S_*` mutable signals and their static types.
    pub signal_types: BTreeMap<NodeId, AionType>,
    /// Declared `#C_*` computed signals (including synthesized `#C___theme_*` signals).
    pub computed_ids: BTreeSet<NodeId>,
    /// Declared `#E_*` nominal enum variants (`#E_Status` -> `["Idle", "Done"]`).
    pub enums: BTreeMap<NodeId, Vec<String>>,
    /// Initial `ROUTER` screen node ID if a `ROUTER` exists.
    pub initial_route: Option<NodeId>,
    /// External module aliases (`alias` -> `module_id`).
    pub ext_aliases: BTreeMap<String, String>,
    /// Whether the program declares a local `#SRV:HTTP` backend (as opposed to `#SRV:REMOTE` or local-only).
    pub has_local_http_server: bool,
    /// Least-privilege runtime capabilities statically inferred from the program graph.
    #[serde(default)]
    pub capabilities: ProgramCapabilities,
}

impl LoweredProgram {
    /// Lowers a parsed [`Program`] into a canonical [`LoweredProgram`] using `opts`.
    pub fn lower(program: &Program, opts: LowerOptions) -> Result<Self, Vec<Diagnostic>> {
        let mut current = if opts.expand_components {
            expand_components(program)?
        } else {
            program.clone()
        };

        if opts.expand_theme {
            current = expand_theme(&current);
        }

        if opts.expand_param_actions {
            current = expand_parameterized_actions(&current);
        }

        if opts.canonicalize_ui_args {
            canonicalize_program_ui_args(&mut current);
        }

        Ok(Self::from_lowered_program(current))
    }

    /// Convenience wrapper using [`LowerOptions::ui_target()`].
    pub fn for_ui_target(program: &Program) -> Result<Self, Vec<Diagnostic>> {
        Self::lower(program, LowerOptions::ui_target())
    }

    /// Convenience wrapper using [`LowerOptions::simulator()`].
    pub fn for_simulator(program: &Program) -> Result<Self, Vec<Diagnostic>> {
        Self::lower(program, LowerOptions::simulator())
    }

    fn from_lowered_program(program: Program) -> Self {
        let mut signal_types = BTreeMap::new();
        let mut computed_ids = BTreeSet::new();
        let mut enums = BTreeMap::new();
        let mut initial_route = None;
        let mut ext_aliases = BTreeMap::new();
        let mut has_local_http_server = false;
        let mut capabilities = ProgramCapabilities::default();

        for node in &program.nodes {
            match &node.kind {
                NodeKind::Signal(s) => {
                    signal_types.insert(node.id.clone(), s.ty.clone());
                    if s.persist {
                        capabilities.uses_local_persist = true;
                    }
                }
                NodeKind::Computed(_) => {
                    computed_ids.insert(node.id.clone());
                }
                NodeKind::Enum(e) => {
                    enums.insert(node.id.clone(), e.variants.clone());
                }
                NodeKind::Ext(e) => {
                    ext_aliases.insert(e.alias.clone(), e.module_id.clone());
                    match e.module_id.as_str() {
                        "aion/sqlite" => capabilities.uses_sqlite = true,
                        "aion/fcm" => {
                            capabilities.uses_network = true;
                            capabilities.uses_notifications = true;
                        }
                        "aion/http"
                        | "aion/ws"
                        | "aion/mongo"
                        | "aion/network"
                        | "aion/offline"
                        | "aion/maps"
                        | "aion/firebase"
                        | "aion/firebase-analytics"
                        | "aion/firebase-auth"
                        | "aion/firebase-storage"
                        | "aion/firestore" => {
                            capabilities.uses_network = true;
                        }
                        _ => {}
                    }
                }
                NodeKind::Srv(srv) => {
                    capabilities.uses_network = true;
                    if !srv.protocol.eq_ignore_ascii_case("REMOTE") {
                        has_local_http_server = true;
                    }
                }
                NodeKind::Api(_) => {
                    capabilities.uses_network = true;
                }
                NodeKind::Action(act) => {
                    for a in &act.actions {
                        scan_event_action_caps(a, &mut capabilities);
                    }
                }
                NodeKind::Ui(ui) => {
                    if ui.widget == "ROUTER" && initial_route.is_none() {
                        if let Some(UiArg::NodeRef(init)) = ui.get_arg("initial", 0) {
                            initial_route = Some(init.clone());
                        }
                    }
                    if ui.widget == "IMG" {
                        if let UiBody::Text {
                            template,
                            interpolations,
                        } = &ui.body
                        {
                            if !interpolations.is_empty()
                                || template.starts_with("http://")
                                || template.starts_with("https://")
                            {
                                capabilities.uses_network = true;
                            }
                        }
                    }
                    for ev in &ui.events {
                        scan_event_action_caps(&ev.action, &mut capabilities);
                    }
                }
                _ => {}
            }
        }

        Self {
            program,
            signal_types,
            computed_ids,
            enums,
            initial_route,
            ext_aliases,
            has_local_http_server,
            capabilities,
        }
    }

    /// Returns a reference to the lowered flat [`Program`].
    pub fn as_program(&self) -> &Program {
        &self.program
    }

    /// Consumes the IR and returns the lowered [`Program`].
    pub fn into_program(self) -> Program {
        self.program
    }

    /// Looks up a flat node by ID.
    pub fn get(&self, id: &NodeId) -> Option<&FlatNode> {
        self.program.get(id)
    }
}

fn canonicalize_program_ui_args(program: &mut Program) {
    for node in &mut program.nodes {
        if let NodeKind::Ui(ui) = &mut node.kind {
            ui.args = canonical_ui_args(ui);
        }
    }
}

fn scan_event_action_caps(action: &EventAction, caps: &mut ProgramCapabilities) {
    match action {
        EventAction::Call { payload, bind, .. } => {
            caps.uses_network = true;
            scan_expr_caps(payload, caps);
            if let Some(b) = bind {
                scan_expr_caps(&b.value, caps);
            }
        }
        EventAction::Toast { message } => scan_expr_caps(message, caps),
        EventAction::Set { value, .. } => scan_expr_caps(value, caps),
        EventAction::Generic { name, args } => {
            match name.as_str() {
                "BEEP" => caps.uses_vibration = true,
                "NOTIFY" => caps.uses_notifications = true,
                "CLIPBOARD" => caps.uses_clipboard = true,
                _ => {}
            }
            for a in args {
                scan_expr_caps(a, caps);
            }
        }
        EventAction::Block { actions } => {
            for a in actions {
                scan_event_action_caps(a, caps);
            }
        }
        EventAction::For { iter, actions, .. } => {
            scan_expr_caps(iter, caps);
            for a in actions {
                scan_event_action_caps(a, caps);
            }
        }
        EventAction::Let { value, .. } | EventAction::AssignLocal { value, .. } => {
            scan_expr_caps(value, caps);
        }
        EventAction::If {
            cond,
            then_actions,
            else_actions,
        } => {
            scan_expr_caps(cond, caps);
            for a in then_actions {
                scan_event_action_caps(a, caps);
            }
            if let Some(ea) = else_actions {
                for a in ea {
                    scan_event_action_caps(a, caps);
                }
            }
        }
    }
}

fn scan_expr_caps(expr: &Expr, caps: &mut ProgramCapabilities) {
    match &expr.kind {
        ExprKind::Call { callee, args } => {
            if let ExprKind::Ident(name) = &callee.kind {
                match name.as_str() {
                    "BEEP" => caps.uses_vibration = true,
                    "NOTIFY" => caps.uses_notifications = true,
                    "CLIPBOARD" => caps.uses_clipboard = true,
                    _ => {}
                }
            }
            scan_expr_caps(callee, caps);
            for a in args {
                scan_expr_caps(a, caps);
            }
        }
        ExprKind::Member { object, .. } => scan_expr_caps(object, caps),
        ExprKind::Object(entries) => {
            for (_, v) in entries {
                scan_expr_caps(v, caps);
            }
        }
        ExprKind::List(items) => {
            for item in items {
                scan_expr_caps(item, caps);
            }
        }
        ExprKind::Binary { left, right, .. } => {
            scan_expr_caps(left, caps);
            scan_expr_caps(right, caps);
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            scan_expr_caps(cond, caps);
            scan_expr_caps(then_expr, caps);
            scan_expr_caps(else_expr, caps);
        }
        ExprKind::Not(inner) => scan_expr_caps(inner, caps),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aion_ast::{
        ActionNode, ComputedNode, EnumNode, EventAction, EventHandler, Expr, ExprKind, FieldDef,
        SignalNode, Span, ThemeNode, ThemeToken, UiBody, UiNode,
    };

    #[test]
    fn lowers_theme_param_actions_and_positional_args_consistently() {
        let s = Span::default();
        let prog = Program::new(vec![
            FlatNode::new(
                NodeId::new("#E_Tab"),
                s,
                NodeKind::Enum(EnumNode {
                    variants: vec!["Home".into(), "Settings".into()],
                }),
            ),
            FlatNode::new(
                NodeId::new("#S_dark"),
                s,
                NodeKind::Signal(SignalNode {
                    ty: AionType::Bool,
                    init: Expr {
                        kind: ExprKind::Bool(false),
                        span: s,
                    },
                    persist: false,
                    sensitive: false,
                }),
            ),
            FlatNode::new(
                NodeId::new("#S_tab"),
                s,
                NodeKind::Signal(SignalNode {
                    ty: AionType::EnumRef(NodeId::new("#E_Tab")),
                    init: Expr {
                        kind: ExprKind::Str("Home".into()),
                        span: s,
                    },
                    persist: false,
                    sensitive: false,
                }),
            ),
            FlatNode::new(
                NodeId::new("#THEME"),
                s,
                NodeKind::Theme(ThemeNode {
                    mode_signal: Some(NodeId::new("#S_dark")),
                    tokens: vec![ThemeToken {
                        name: "surface".into(),
                        light: "#FFFFFF".into(),
                        dark: Some("#0F172A".into()),
                        span: s,
                    }],
                }),
            ),
            FlatNode::new(
                NodeId::new("#ACT_go"),
                s,
                NodeKind::Action(ActionNode {
                    params: vec![FieldDef {
                        name: "t".into(),
                        ty: AionType::EnumRef(NodeId::new("#E_Tab")),
                        constraints: vec![],
                        span: s,
                    }],
                    actions: vec![EventAction::Set {
                        signal: NodeId::new("#S_tab"),
                        value: Expr {
                            kind: ExprKind::Ident("t".into()),
                            span: s,
                        },
                    }],
                }),
            ),
            FlatNode::new(
                NodeId::new("#N_btn"),
                s,
                NodeKind::Ui(UiNode {
                    widget: "BTN".into(),
                    args: vec![
                        UiArg::Int(120),
                        UiArg::Int(40),
                        UiArg::Int(8),
                        UiArg::ThemeToken("surface".into()),
                    ],
                    body: UiBody::Empty,
                    events: vec![EventHandler {
                        event: "tap".into(),
                        guard: None,
                        action: EventAction::Generic {
                            name: "RUN".into(),
                            args: vec![
                                Expr {
                                    kind: ExprKind::NodeRef(NodeId::new("#ACT_go")),
                                    span: s,
                                },
                                Expr {
                                    kind: ExprKind::Str("Settings".into()),
                                    span: s,
                                },
                            ],
                        },
                        span: s,
                    }],
                }),
            ),
            FlatNode::new(
                NodeId::new("#C_bg"),
                s,
                NodeKind::Computed(ComputedNode {
                    ty: AionType::Str,
                    expr: Expr {
                        kind: ExprKind::Member {
                            object: Box::new(Expr {
                                kind: ExprKind::Ident("theme".into()),
                                span: s,
                            }),
                            field: "surface".into(),
                        },
                        span: s,
                    },
                }),
            ),
        ]);

        let ir = LoweredProgram::for_ui_target(&prog).expect("lowering should succeed");
        assert!(ir.computed_ids.contains(&NodeId::new("#C___theme_surface")));
        assert_eq!(ir.enums.get(&NodeId::new("#E_Tab")).unwrap().len(), 2);

        // Positional BTN args should be canonicalized and theme token rewritten to #C___theme_surface
        let btn = match &ir.get(&NodeId::new("#N_btn")).unwrap().kind {
            NodeKind::Ui(u) => u,
            _ => panic!("expected UI node"),
        };
        assert_eq!(
            btn.get_arg("bg", 3),
            Some(&UiArg::NodeRef(NodeId::new("#C___theme_surface")))
        );
        // Parameterized RUN is kept by reference (no AST inlining bloat)
        assert!(matches!(
            &btn.events[0].action,
            EventAction::Generic { name, args } if name == "RUN" && args.len() == 2
        ));
    }

    #[test]
    fn infers_least_privilege_capabilities_for_local_and_feature_rich_programs() {
        let s = Span::default();

        // 1. Strictly local app with local asset IMG should require zero special capabilities.
        let local_prog = Program::new(vec![
            FlatNode::new(
                NodeId::new("#S_count"),
                s,
                NodeKind::Signal(SignalNode {
                    ty: AionType::I32,
                    init: Expr {
                        kind: ExprKind::Int(0),
                        span: s,
                    },
                    persist: false,
                    sensitive: false,
                }),
            ),
            FlatNode::new(
                NodeId::new("#N_logo"),
                s,
                NodeKind::Ui(UiNode {
                    widget: "IMG".into(),
                    args: vec![],
                    body: UiBody::Text {
                        template: "assets/logo.png".into(),
                        interpolations: vec![],
                    },
                    events: vec![],
                }),
            ),
        ]);
        let local_ir = LoweredProgram::for_ui_target(&local_prog).expect("local lowering");
        assert_eq!(local_ir.capabilities, ProgramCapabilities::default());
        assert!(!local_ir.has_local_http_server);
        assert!(local_ir.initial_route.is_none());

        // 2. Feature-rich app should statically infer every used capability including nested actions.
        let rich_prog = Program::new(vec![
            FlatNode::new(
                NodeId::new("#S_tok"),
                s,
                NodeKind::Signal(SignalNode {
                    ty: AionType::Str,
                    init: Expr {
                        kind: ExprKind::Str(String::new()),
                        span: s,
                    },
                    persist: true,
                    sensitive: true,
                }),
            ),
            FlatNode::new(
                NodeId::new("#EXT:db"),
                s,
                NodeKind::Ext(aion_ast::ExtNode {
                    alias: "db".into(),
                    module_id: "aion/sqlite".into(),
                    version_req: "1.0".into(),
                    raw_spec: "aion/sqlite@1.0".into(),
                }),
            ),
            FlatNode::new(
                NodeId::new("#EXT:push"),
                s,
                NodeKind::Ext(aion_ast::ExtNode {
                    alias: "push".into(),
                    module_id: "aion/fcm".into(),
                    version_req: "1.0".into(),
                    raw_spec: "aion/fcm@1.0".into(),
                }),
            ),
            FlatNode::new(
                NodeId::new("#ACT_ops"),
                s,
                NodeKind::Action(ActionNode {
                    params: vec![],
                    actions: vec![EventAction::If {
                        cond: Expr {
                            kind: ExprKind::Bool(true),
                            span: s,
                        },
                        then_actions: vec![EventAction::Block {
                            actions: vec![EventAction::Generic {
                                name: "BEEP".into(),
                                args: vec![],
                            }],
                        }],
                        else_actions: Some(vec![EventAction::For {
                            item: "x".into(),
                            index: None,
                            iter: Expr {
                                kind: ExprKind::List(vec![]),
                                span: s,
                            },
                            actions: vec![EventAction::Generic {
                                name: "CLIPBOARD".into(),
                                args: vec![Expr {
                                    kind: ExprKind::Str("ok".into()),
                                    span: s,
                                }],
                            }],
                        }]),
                    }],
                }),
            ),
            FlatNode::new(
                NodeId::new("#N_avatar"),
                s,
                NodeKind::Ui(UiNode {
                    widget: "IMG".into(),
                    args: vec![],
                    body: UiBody::Text {
                        template: "https://cdn.example.com/avatar.png".into(),
                        interpolations: vec![],
                    },
                    events: vec![],
                }),
            ),
        ]);

        let rich_ir = LoweredProgram::for_ui_target(&rich_prog).expect("rich lowering");
        assert_eq!(
            rich_ir.capabilities,
            ProgramCapabilities {
                uses_network: true,
                uses_notifications: true,
                uses_vibration: true,
                uses_sqlite: true,
                uses_clipboard: true,
                uses_local_persist: true,
            }
        );
        assert_eq!(
            rich_ir.ext_aliases.get("db").map(String::as_str),
            Some("aion/sqlite")
        );
        assert_eq!(
            rich_ir.ext_aliases.get("push").map(String::as_str),
            Some("aion/fcm")
        );
    }

    #[test]
    fn distinguishes_local_http_server_from_remote_and_extracts_initial_route() {
        let s = Span::default();
        let http_prog = Program::new(vec![
            FlatNode::new(
                NodeId::new("#SRV_http"),
                s,
                NodeKind::Srv(aion_ast::SrvNode {
                    protocol: "HTTP".into(),
                    props: vec![],
                }),
            ),
            FlatNode::new(
                NodeId::new("#N_router"),
                s,
                NodeKind::Ui(UiNode {
                    widget: "ROUTER".into(),
                    args: vec![UiArg::Named {
                        key: "initial".into(),
                        value: Box::new(UiArg::NodeRef(NodeId::new("#N_home"))),
                    }],
                    body: UiBody::Children(vec![NodeId::new("#N_home")]),
                    events: vec![],
                }),
            ),
            FlatNode::new(
                NodeId::new("#N_home"),
                s,
                NodeKind::Ui(UiNode {
                    widget: "TXT".into(),
                    args: vec![],
                    body: UiBody::Text {
                        template: "Home".into(),
                        interpolations: vec![],
                    },
                    events: vec![],
                }),
            ),
        ]);

        let http_ir = LoweredProgram::for_ui_target(&http_prog).expect("http lowering");
        assert!(http_ir.has_local_http_server);
        assert!(http_ir.capabilities.uses_network);
        assert_eq!(http_ir.initial_route, Some(NodeId::new("#N_home")));
        assert_eq!(http_ir.as_program().nodes.len(), 3);
        assert_eq!(http_ir.into_program().nodes.len(), 3);

        let remote_prog = Program::new(vec![FlatNode::new(
            NodeId::new("#SRV_api"),
            s,
            NodeKind::Srv(aion_ast::SrvNode {
                protocol: "REMOTE".into(),
                props: vec![],
            }),
        )]);
        let remote_ir = LoweredProgram::for_ui_target(&remote_prog).expect("remote lowering");
        assert!(!remote_ir.has_local_http_server);
        assert!(remote_ir.capabilities.uses_network);
    }

    #[test]
    fn respects_simulator_and_inline_param_action_lowering_options() {
        let s = Span::default();
        let prog = Program::new(vec![
            FlatNode::new(
                NodeId::new("#S_val"),
                s,
                NodeKind::Signal(SignalNode {
                    ty: AionType::I32,
                    init: Expr {
                        kind: ExprKind::Int(0),
                        span: s,
                    },
                    persist: false,
                    sensitive: false,
                }),
            ),
            FlatNode::new(
                NodeId::new("#ACT_set"),
                s,
                NodeKind::Action(ActionNode {
                    params: vec![FieldDef {
                        name: "v".into(),
                        ty: AionType::I32,
                        constraints: vec![],
                        span: s,
                    }],
                    actions: vec![EventAction::Set {
                        signal: NodeId::new("#S_val"),
                        value: Expr {
                            kind: ExprKind::Ident("v".into()),
                            span: s,
                        },
                    }],
                }),
            ),
            FlatNode::new(
                NodeId::new("#N_btn"),
                s,
                NodeKind::Ui(UiNode {
                    widget: "BTN".into(),
                    args: vec![UiArg::Int(120), UiArg::Int(40)],
                    body: UiBody::Empty,
                    events: vec![EventHandler {
                        event: "tap".into(),
                        guard: None,
                        action: EventAction::Generic {
                            name: "RUN".into(),
                            args: vec![
                                Expr {
                                    kind: ExprKind::NodeRef(NodeId::new("#ACT_set")),
                                    span: s,
                                },
                                Expr {
                                    kind: ExprKind::Int(7),
                                    span: s,
                                },
                            ],
                        },
                        span: s,
                    }],
                }),
            ),
        ]);

        // Simulator lowering leaves positional args un-canonicalized and keeps RUN by reference.
        let sim_ir = LoweredProgram::for_simulator(&prog).expect("simulator lowering");
        let sim_btn = match &sim_ir.get(&NodeId::new("#N_btn")).unwrap().kind {
            NodeKind::Ui(u) => u,
            _ => panic!("expected UI node"),
        };
        assert_eq!(sim_btn.args, vec![UiArg::Int(120), UiArg::Int(40)]);
        assert!(matches!(
            &sim_btn.events[0].action,
            EventAction::Generic { name, .. } if name == "RUN"
        ));

        // Explicit `expand_param_actions: true` inlines `RUN(#ACT_set, 7)` into a Block.
        let inlined_ir = LoweredProgram::lower(
            &prog,
            LowerOptions {
                expand_param_actions: true,
                ..LowerOptions::default()
            },
        )
        .expect("inlined lowering");
        let inlined_btn = match &inlined_ir.get(&NodeId::new("#N_btn")).unwrap().kind {
            NodeKind::Ui(u) => u,
            _ => panic!("expected UI node"),
        };
        assert!(
            matches!(&inlined_btn.events[0].action, EventAction::Block { actions } if !actions.is_empty()),
            "expected RUN to be inlined into Block, got: {:?}",
            inlined_btn.events[0].action
        );
    }
}
