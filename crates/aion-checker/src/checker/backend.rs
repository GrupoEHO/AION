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
    pub(super) fn check_middlewares(&mut self) {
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

    pub(super) fn stmts_always_terminate_mw(stmts: &[Stmt]) -> bool {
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

    pub(super) fn check_apis(&mut self) {
        let mut seen_routes: HashMap<(String, String, String), String> = HashMap::new();
        for node in &self.program.nodes {
            if let NodeKind::Api(api) = &node.kind {
                self.check_field_defs(node.id.as_str(), &api.input_fields);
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

                for prop in &api.props {
                    match prop.key.as_str() {
                        "accept_status" => match &prop.value {
                            PropValue::List(codes) if !codes.is_empty() => {
                                for c in codes {
                                    if !matches!(c, PropValue::Int(n) if (100..=599).contains(n)) {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_INVALID_PROP",
                                                Phase::Checker,
                                                format!(
                                                    "endpoint `{}` `accept_status` entries must be HTTP status integers (100..599)",
                                                    node.id
                                                ),
                                                prop.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_expected("[200, 403]"),
                                        );
                                    }
                                }
                            }
                            _ => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!(
                                            "endpoint `{}` `accept_status` must be a non-empty list of HTTP status codes, e.g. `[200, 403]`",
                                            node.id
                                        ),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("[200, 403]"),
                                );
                            }
                        },
                        "headers" => match &prop.value {
                            PropValue::Map(entries) => {
                                for (hk, hv) in entries {
                                    match hv {
                                        PropValue::Str(_) => {}
                                        PropValue::Ident(sig)
                                            if sig.starts_with("#S") || sig.starts_with("#C") =>
                                        {
                                            let sid = NodeId::new(sig.clone());
                                            if !self.signals.contains_key(&sid)
                                                && !self.computed.contains_key(&sid)
                                            {
                                                self.diagnostics.push(
                                                    Diagnostic::error(
                                                        "E_UNKNOWN_NODE",
                                                        Phase::Checker,
                                                        format!(
                                                            "endpoint `{}` header `{hk}` references undefined signal `{sig}`",
                                                            node.id
                                                        ),
                                                        prop.span,
                                                    )
                                                    .with_node_id(node.id.as_str()),
                                                );
                                            }
                                        }
                                        _ => {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_INVALID_PROP",
                                                    Phase::Checker,
                                                    format!(
                                                        "endpoint `{}` header `{hk}` must be a string literal or signal (`#S_*`/`#C_*`)",
                                                        node.id
                                                    ),
                                                    prop.span,
                                                )
                                                .with_node_id(node.id.as_str()),
                                            );
                                        }
                                    }
                                }
                            }
                            _ => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!(
                                            "endpoint `{}` `headers` must be a map `{{\"Header\": #S_sig}}`",
                                            node.id
                                        ),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str()),
                                );
                            }
                        },
                        "proto" => {
                            if !matches!(prop.value, PropValue::Bool(_)) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!(
                                            "endpoint `{}` `proto` must be `on` or `off`",
                                            node.id
                                        ),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("on | off"),
                                );
                            }
                        }
                        other => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_INVALID_PROP",
                                    Phase::Checker,
                                    format!(
                                        "endpoint `{}` has unknown property `{other}`",
                                        node.id
                                    ),
                                    prop.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("accept_status, headers, proto")
                                .with_found(other.to_string()),
                            );
                        }
                    }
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

    pub(super) fn check_fns(&mut self) {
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

    pub(super) fn stmts_always_return(stmts: &[Stmt]) -> bool {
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

    pub(super) fn check_servers(&mut self) {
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
                            "headers" => match &prop.value {
                                PropValue::Map(entries) => {
                                    for (hk, hv) in entries {
                                        match hv {
                                            PropValue::Str(_) => {}
                                            PropValue::Ident(sig)
                                                if sig.starts_with("#S") || sig.starts_with("#C") =>
                                            {
                                                let sid = NodeId::new(sig.clone());
                                                if !self.signals.contains_key(&sid)
                                                    && !self.computed.contains_key(&sid)
                                                {
                                                    self.diagnostics.push(
                                                        Diagnostic::error(
                                                            "E_UNKNOWN_NODE",
                                                            Phase::Checker,
                                                            format!(
                                                                "remote server `{}` header `{hk}` references undefined signal `{sig}`",
                                                                node.id
                                                            ),
                                                            prop.span,
                                                        )
                                                        .with_node_id(node.id.as_str())
                                                        .with_fix_hint(format!(
                                                            "Declare `{sig}:str = \"\"` before referencing it in `headers`."
                                                        )),
                                                    );
                                                }
                                            }
                                            _ => {
                                                self.diagnostics.push(
                                                    Diagnostic::error(
                                                        "E_INVALID_PROP",
                                                        Phase::Checker,
                                                        format!(
                                                            "remote server `{}` header `{hk}` must be a string literal or signal (`#S_*`/`#C_*`)",
                                                            node.id
                                                        ),
                                                        prop.span,
                                                    )
                                                    .with_node_id(node.id.as_str())
                                                    .with_expected("str | #S_<id> | #C_<id>"),
                                                );
                                            }
                                        }
                                    }
                                }
                                _ => {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_PROP",
                                            Phase::Checker,
                                            format!(
                                                "remote server `{}` `headers` must be a map `{{\"Header-Name\": #S_sig}}`",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("{\"Header-Name\": \"value\" | #S_sig}"),
                                    );
                                }
                            },
                            "proto" => {
                                if !matches!(prop.value, PropValue::Bool(_)) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_PROP",
                                            Phase::Checker,
                                            format!(
                                                "remote server `{}` `proto` must be `on` or `off`",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("on | off"),
                                    );
                                }
                            }
                            other => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!("remote server `{}` has unknown property `{other}`", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("url, auth, headers, proto")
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
                        "cors" | "cors_env" | "cors_headers" => {
                            if !matches!(&prop.value, PropValue::Str(_) | PropValue::Ident(_)) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!("server `{}` property `{}` must be a string", node.id, prop.key),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("str"),
                                );
                            }
                        }
                        "cors_credentials" => {
                            if !matches!(&prop.value, PropValue::Bool(_)) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!("server `{}` property `cors_credentials` must be a bool", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("bool"),
                                );
                            }
                        }
                        "rate_limit" | "rate_window_ms" | "max_body" | "timeout_ms" => {
                            let valid = matches!(&prop.value, PropValue::Int(n) if *n > 0);
                            if !valid {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!("server `{}` property `{}` must be a positive integer", node.id, prop.key),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("positive i32"),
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
                                .with_expected("port, proto, mode, cors, cors_env, cors_credentials, cors_headers, rate_limit, rate_window_ms, max_body, timeout_ms")
                                .with_found(other.to_string()),
                            );
                        }
                    }
                }
            }
        }
    }

    pub(super) fn check_jobs(&mut self) {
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

    pub(super) fn check_tasks(&mut self) {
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

}
