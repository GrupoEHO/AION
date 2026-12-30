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
                        "multipart" => {
                            if !matches!(prop.value, PropValue::Bool(_)) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!(
                                            "endpoint `{}` `multipart` must be `true`/`false` (or `on`/`off`)",
                                            node.id
                                        ),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("true | false"),
                                );
                            }
                        }
                        "response" => {
                            let valid = matches!(
                                &prop.value,
                                PropValue::Str(s) | PropValue::Ident(s)
                                    if matches!(s.as_str(), "json" | "proto" | "blob" | "bytes" | "text")
                            );
                            if !valid {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!(
                                            "endpoint `{}` `response` must be `json`, `proto`, `blob`, `bytes`, or `text`",
                                            node.id
                                        ),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("json | proto | blob | bytes | text"),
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
                                .with_expected("accept_status, headers, proto, multipart, response")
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
                            "on_401" | "refresh" => match &prop.value {
                                PropValue::Ident(act) if act.starts_with("#ACT") => {
                                    let act_id = NodeId::new(act.clone());
                                    if !self.actions.contains_key(&act_id) {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_UNKNOWN_NODE",
                                                Phase::Checker,
                                                format!(
                                                    "remote server `{}` `{}` references undefined action `{act}`",
                                                    node.id, prop.key
                                                ),
                                                prop.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_fix_hint(format!(
                                                "Declare `{act} {{ ... }}` before referencing it in `{}:{act}`.",
                                                prop.key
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
                                                "remote server `{}` `{}` must reference an `#ACT_*` action (e.g. `on_401:#ACT_refresh_token`)",
                                                node.id, prop.key
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("#ACT_<id>"),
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
                                    .with_expected("url, auth, headers, proto, on_401, refresh")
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
                let mut rt_hz: Option<i64> = None;
                let mut rt_deadline_us: Option<(i64, Span)> = None;
                let mut rt_watchdog_ms: Option<i64> = None;
                let mut rt_on_fault: Option<(String, Span)> = None;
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
                        "hz" => {
                            if let PropValue::Int(v) = &prop.value {
                                if *v <= 0 || *v > 10_000 {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_RT_INVALID_CONFIG",
                                            Phase::Checker,
                                            format!(
                                                "RT job `{}` `hz` must be between 1 and 10000 (got {v})",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("integer in 1..=10000")
                                        .with_found(v.to_string())
                                        .with_fix_hint("Set hz to a valid loop frequency in Hz, e.g. hz:1000"),
                                    );
                                } else {
                                    rt_hz = Some(*v);
                                }
                            } else {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_RT_INVALID_CONFIG",
                                        Phase::Checker,
                                        format!("RT job `{}` `hz` must be a positive integer", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("positive integer")
                                    .with_fix_hint("Set hz to an integer, e.g. hz:1000"),
                                );
                            }
                        }
                        "deadline_us" => {
                            if let PropValue::Int(v) = &prop.value {
                                if *v <= 0 {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_RT_INVALID_CONFIG",
                                            Phase::Checker,
                                            format!(
                                                "RT job `{}` `deadline_us` must be positive (got {v})",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("positive integer microseconds")
                                        .with_found(v.to_string())
                                        .with_fix_hint("Set deadline_us <= 1_000_000 / hz, e.g. deadline_us:500"),
                                    );
                                } else {
                                    rt_deadline_us = Some((*v, prop.span));
                                }
                            } else {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_RT_INVALID_CONFIG",
                                        Phase::Checker,
                                        format!(
                                            "RT job `{}` `deadline_us` must be a positive integer",
                                            node.id
                                        ),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("positive integer microseconds"),
                                );
                            }
                        }
                        "watchdog_ms" => {
                            if let PropValue::Int(v) = &prop.value {
                                if *v <= 0 || *v > 60_000 {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_RT_INVALID_CONFIG",
                                            Phase::Checker,
                                            format!(
                                                "RT job `{}` `watchdog_ms` must be between 1 and 60000 (got {v})",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("integer in 1..=60000")
                                        .with_found(v.to_string())
                                        .with_fix_hint("Set watchdog_ms to a positive millisecond timeout, e.g. watchdog_ms:5"),
                                    );
                                } else {
                                    rt_watchdog_ms = Some(*v);
                                }
                            } else {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_RT_INVALID_CONFIG",
                                        Phase::Checker,
                                        format!(
                                            "RT job `{}` `watchdog_ms` must be a positive integer",
                                            node.id
                                        ),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("positive integer milliseconds"),
                                );
                            }
                        }
                        "core" => {
                            if let PropValue::Int(v) = &prop.value {
                                if *v < 0 || *v > 63 {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_RT_INVALID_CONFIG",
                                            Phase::Checker,
                                            format!("RT job `{}` `core` must be in 0..=63 (got {v})", node.id),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("integer in 0..=63")
                                        .with_found(v.to_string()),
                                    );
                                }
                            } else {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_RT_INVALID_CONFIG",
                                        Phase::Checker,
                                        format!("RT job `{}` `core` must be a non-negative integer", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("non-negative integer"),
                                );
                            }
                        }
                        "priority" => {
                            if let PropValue::Int(v) = &prop.value {
                                if *v <= 0 || *v > 99 {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_RT_INVALID_CONFIG",
                                            Phase::Checker,
                                            format!(
                                                "RT job `{}` `priority` must be in 1..=99 (got {v})",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("integer in 1..=99")
                                        .with_found(v.to_string()),
                                    );
                                }
                            } else {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_RT_INVALID_CONFIG",
                                        Phase::Checker,
                                        format!("RT job `{}` `priority` must be a positive integer", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("integer in 1..=99"),
                                );
                            }
                        }
                        "max_misses" => {
                            if let PropValue::Int(v) = &prop.value {
                                if *v <= 0 || *v > 1000 {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_RT_INVALID_CONFIG",
                                            Phase::Checker,
                                            format!(
                                                "RT job `{}` `max_misses` must be in 1..=1000 (got {v})",
                                                node.id
                                            ),
                                            prop.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("integer in 1..=1000")
                                        .with_found(v.to_string()),
                                    );
                                }
                            } else {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_RT_INVALID_CONFIG",
                                        Phase::Checker,
                                        format!("RT job `{}` `max_misses` must be a positive integer", node.id),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("integer in 1..=1000"),
                                );
                            }
                        }
                        "on_fault" => {
                            let target = match &prop.value {
                                PropValue::Ident(s) | PropValue::Str(s) => s.as_str(),
                                _ => "",
                            };
                            if target.is_empty() || !target.starts_with("#FN") {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_RT_MISSING_FAULT_HANDLER",
                                        Phase::Checker,
                                        format!(
                                            "RT job `{}` `on_fault` must reference a `#FN_<id>` handler",
                                            node.id
                                        ),
                                        prop.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("#FN_<id>")
                                    .with_found(target.to_string())
                                    .with_fix_hint("Point on_fault to a defined RT-safe #FN handler, e.g. on_fault:#FN_estop"),
                                );
                            } else {
                                rt_on_fault = Some((target.to_string(), prop.span));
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
                                .with_expected("schedule, interval, overlap, cancels, hz, deadline_us, watchdog_ms, core, priority, max_misses, on_fault")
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
                    "RT" => {
                        if rt_hz.is_none() {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_RT_INVALID_CONFIG",
                                    Phase::Checker,
                                    format!("RT job `{}` requires `hz:<int>` property", node.id),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("hz:<1..=10000>")
                                .with_fix_hint("Add `hz:1000` (or target frequency in Hz) to the #JOB:RT header"),
                            );
                        }
                        if rt_deadline_us.is_none() {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_RT_INVALID_CONFIG",
                                    Phase::Checker,
                                    format!("RT job `{}` requires `deadline_us:<int>` property", node.id),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("deadline_us:<positive_int>")
                                .with_fix_hint("Add `deadline_us:<us>` <= 1_000_000 / hz"),
                            );
                        }
                        if let (Some(hz), Some((deadline_us, d_span))) = (rt_hz, rt_deadline_us) {
                            let period_us = 1_000_000 / hz;
                            if deadline_us > period_us {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_RT_INVALID_CONFIG",
                                        Phase::Checker,
                                        format!(
                                            "RT job `{}` `deadline_us` ({deadline_us}us) exceeds loop period ({period_us}us at {hz}Hz)",
                                            node.id
                                        ),
                                        d_span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected(format!("deadline_us <= {period_us}"))
                                    .with_found(deadline_us.to_string())
                                    .with_fix_hint(format!(
                                        "Reduce deadline_us to at most {period_us}us or lower hz"
                                    )),
                                );
                            }
                        }
                        if rt_watchdog_ms.is_none() {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_RT_INVALID_CONFIG",
                                    Phase::Checker,
                                    format!("RT job `{}` requires `watchdog_ms:<int>` property", node.id),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("watchdog_ms:<1..=60000>")
                                .with_fix_hint("Add `watchdog_ms:5` to enable hardware/RTOS watchdog supervision"),
                            );
                        }
                        match &rt_on_fault {
                            None => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_RT_MISSING_FAULT_HANDLER",
                                        Phase::Checker,
                                        format!(
                                            "RT job `{}` requires `on_fault:#FN_<id>` safety/E-STOP handler",
                                            node.id
                                        ),
                                        node.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("on_fault:#FN_<id>")
                                    .with_fix_hint("Define an RT-safe #FN_estop handler and set `on_fault:#FN_estop`"),
                                );
                            }
                            Some((fn_id, f_span)) => {
                                let target_id = NodeId::new(fn_id.clone());
                                if !self.fns.contains_key(&target_id) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_RT_MISSING_FAULT_HANDLER",
                                            Phase::Checker,
                                            format!(
                                                "RT job `{}` `on_fault` references undefined function `{fn_id}`",
                                                node.id
                                            ),
                                            *f_span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("defined #FN_<id>")
                                        .with_found(fn_id.clone())
                                        .with_fix_hint(format!("Define `{fn_id}(code:i32) -> void {{ ... }}`")),
                                    );
                                }
                            }
                        }
                    }
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_INVALID_PROP",
                                Phase::Checker,
                                format!("job `{}` has unknown kind `{other}` (expected CRON, EVERY, or RT)", node.id),
                                node.span,
                            )
                            .with_node_id(node.id.as_str())
                            .with_expected("CRON | EVERY | RT")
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
                if kind_upper == "RT" {
                    let mut visited_fns: HashSet<String> = HashSet::new();
                    self.check_rt_stmts(node.id.as_str(), &job.body, &mut visited_fns);
                    if let Some((fault_fn_id, _)) = &rt_on_fault {
                        self.check_rt_fn(node.id.as_str(), fault_fn_id, &mut visited_fns);
                    }
                }
            }
        }
    }

    fn type_needs_heap(&self, ty: &AionType, seen_models: &mut HashSet<String>) -> bool {
        match ty {
            AionType::Str | AionType::Bytes | AionType::List(_) | AionType::Map(_, _) => true,
            AionType::Opt(inner) => self.type_needs_heap(inner, seen_models),
            AionType::ModelRef(id) => {
                if !seen_models.insert(id.as_str().to_string()) {
                    return false;
                }
                if let Some((model, _)) = self.models.get(id) {
                    model
                        .fields
                        .iter()
                        .any(|f| self.type_needs_heap(&f.ty, seen_models))
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    fn check_rt_fn(&mut self, rt_job_id: &str, fn_id: &str, visited_fns: &mut HashSet<String>) {
        if !visited_fns.insert(fn_id.to_string()) {
            return;
        }
        let target_id = NodeId::new(fn_id);
        let Some((fn_node, fn_span)) = self.fns.get(&target_id).copied() else {
            return;
        };
        for p in &fn_node.params {
            let mut seen = HashSet::new();
            if self.type_needs_heap(&p.ty, &mut seen) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_RT_HEAP_ALLOC",
                        Phase::Checker,
                        format!(
                            "RT-reachable function `{fn_id}` (from `{rt_job_id}`) parameter `{}` has heap type `{}`",
                            p.name, p.ty
                        ),
                        p.span,
                    )
                    .with_node_id(fn_id)
                    .with_expected("fixed-size RT type (i32, f64, bool, #E_*, or fixed-size #M_*)")
                    .with_found(p.ty.to_string())
                    .with_fix_hint("Replace heap types (`str`, `list<T>`, `map<K,V>`) with fixed-size numeric/model types in RT paths"),
                );
            }
        }
        let mut seen = HashSet::new();
        if self.type_needs_heap(&fn_node.ret_ty, &mut seen) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E_RT_HEAP_ALLOC",
                    Phase::Checker,
                    format!(
                        "RT-reachable function `{fn_id}` (from `{rt_job_id}`) returns heap type `{}`",
                        fn_node.ret_ty
                    ),
                    fn_span,
                )
                .with_node_id(fn_id)
                .with_expected("fixed-size RT return type (void, i32, f64, bool, #E_*, or fixed-size #M_*)")
                .with_found(fn_node.ret_ty.to_string())
                .with_fix_hint("Return a fixed-size scalar or fixed-field #M_* struct from RT functions"),
            );
        }
        self.check_rt_stmts(rt_job_id, &fn_node.body, visited_fns);
    }

    fn check_rt_stmts(&mut self, rt_job_id: &str, stmts: &[Stmt], visited_fns: &mut HashSet<String>) {
        for stmt in stmts {
            match stmt {
                Stmt::Let { ty, value, span, .. } => {
                    if let Some(t) = ty {
                        let mut seen = HashSet::new();
                        if self.type_needs_heap(t, &mut seen) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_RT_HEAP_ALLOC",
                                    Phase::Checker,
                                    format!(
                                        "RT job `{rt_job_id}` declares heap-allocated variable of type `{t}`"
                                    ),
                                    *span,
                                )
                                .with_node_id(rt_job_id)
                                .with_expected("fixed-size RT type (i32, f64, bool, #E_*, fixed-size #M_*)")
                                .with_found(t.to_string())
                                .with_fix_hint("Avoid `str`, `list<T>`, and `map<K,V>` inside `#JOB:RT`"),
                            );
                        }
                    }
                    self.check_rt_expr(rt_job_id, value, visited_fns);
                }
                Stmt::Assign { name, value, span } => {
                    if name.starts_with("#S") {
                        let sig_id = NodeId::new(name.clone());
                        if let Some((sig_node, _)) = self.signals.get(&sig_id).copied() {
                            let mut seen = HashSet::new();
                            if self.type_needs_heap(&sig_node.ty, &mut seen) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_RT_HEAP_ALLOC",
                                        Phase::Checker,
                                        format!(
                                            "RT job `{rt_job_id}` cannot mutate heap-allocated signal `{name}` of type `{}`",
                                            sig_node.ty
                                        ),
                                        *span,
                                    )
                                    .with_node_id(rt_job_id)
                                    .with_expected("fixed-size RT signal (i32, i64, u64, f64, bool, #E_*, or fixed-size #M_*)")
                                    .with_found(sig_node.ty.to_string())
                                    .with_fix_hint("Store only fixed-size numeric/enum/struct signals in `#JOB:RT`"),
                                );
                            }
                        }
                    }
                    self.check_rt_expr(rt_job_id, value, visited_fns);
                }
                Stmt::If { cond, then_body, else_body, .. } => {
                    self.check_rt_expr(rt_job_id, cond, visited_fns);
                    self.check_rt_stmts(rt_job_id, then_body, visited_fns);
                    if let Some(eb) = else_body {
                        self.check_rt_stmts(rt_job_id, eb, visited_fns);
                    }
                }
                Stmt::For { span, .. } => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_RT_UNBOUNDED_LOOP",
                            Phase::Checker,
                            format!(
                                "RT job `{rt_job_id}` cannot use unbounded `for ... in` loops over dynamic lists"
                            ),
                            *span,
                        )
                        .with_node_id(rt_job_id)
                        .with_expected("bounded straight-line RT control step")
                        .with_found("for loop")
                        .with_fix_hint("Unroll fixed-axis calculations (e.g. J1..J6 / M1..M4) or move collection iteration to a non-RT #JOB:EVERY"),
                    );
                }
                Stmt::Expr { expr, .. } => {
                    self.check_rt_expr(rt_job_id, expr, visited_fns);
                }
                Stmt::Break { .. } | Stmt::Continue { .. } => {}
            }
        }
    }

    fn check_rt_expr(&mut self, rt_job_id: &str, expr: &Expr, visited_fns: &mut HashSet<String>) {
        match &expr.kind {
            ExprKind::Str(s) => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_RT_HEAP_ALLOC",
                        Phase::Checker,
                        format!(
                            "RT job `{rt_job_id}` uses dynamic string literal `\"{s}\"` (strings are heap-allocated)"
                        ),
                        expr.span,
                    )
                    .with_node_id(rt_job_id)
                    .with_expected("numeric, bool, enum, or fixed-size struct expression")
                    .with_found("str")
                    .with_fix_hint("Use numeric codes or #E_* enum variants instead of strings in `#JOB:RT`"),
                );
            }
            ExprKind::List(_) => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_RT_HEAP_ALLOC",
                        Phase::Checker,
                        format!("RT job `{rt_job_id}` constructs a dynamic `list` literal (heap allocation)"),
                        expr.span,
                    )
                    .with_node_id(rt_job_id)
                    .with_expected("fixed-size #M_* struct or scalar")
                    .with_found("list")
                    .with_fix_hint("Use a fixed-field `#M_*` model (e.g. `#M_MotorCmd{m1, m2, m3, m4}`) instead of a dynamic list"),
                );
            }
            ExprKind::NodeRef(id) if id.as_str().starts_with("#S") => {
                if let Some((sig_node, _)) = self.signals.get(id).copied() {
                    let mut seen = HashSet::new();
                    if self.type_needs_heap(&sig_node.ty, &mut seen) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_RT_HEAP_ALLOC",
                                Phase::Checker,
                                format!(
                                    "RT job `{rt_job_id}` cannot read heap-allocated signal `{}` of type `{}`",
                                    id, sig_node.ty
                                ),
                                expr.span,
                            )
                            .with_node_id(rt_job_id)
                            .with_expected("fixed-size RT signal (i32, i64, u64, f64, bool, #E_*, or fixed-size #M_*)")
                            .with_found(sig_node.ty.to_string())
                            .with_fix_hint("Avoid reading `str`, `list<T>`, `map<K,V>`, or `bytes` signals inside `#JOB:RT`"),
                        );
                    }
                }
            }
            ExprKind::Object(fields) => {
                for (_, v) in fields {
                    self.check_rt_expr(rt_job_id, v, visited_fns);
                }
            }
            ExprKind::Member { object, .. } => {
                self.check_rt_expr(rt_job_id, object, visited_fns);
            }
            ExprKind::Binary { left, right, .. } => {
                self.check_rt_expr(rt_job_id, left, visited_fns);
                self.check_rt_expr(rt_job_id, right, visited_fns);
            }
            ExprKind::Ternary { cond, then_expr, else_expr } => {
                self.check_rt_expr(rt_job_id, cond, visited_fns);
                self.check_rt_expr(rt_job_id, then_expr, visited_fns);
                self.check_rt_expr(rt_job_id, else_expr, visited_fns);
            }
            ExprKind::Not(inner) => {
                self.check_rt_expr(rt_job_id, inner, visited_fns);
            }
            ExprKind::Call { callee, args } => {
                for a in args {
                    self.check_rt_expr(rt_job_id, a, visited_fns);
                }
                match &callee.kind {
                    ExprKind::Ident(fn_name) => {
                        let upper = fn_name.to_ascii_uppercase();
                        if upper == "SLEEP" {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_RT_BLOCKING_CALL",
                                    Phase::Checker,
                                    format!("RT job `{rt_job_id}` cannot call blocking `SLEEP(...)`"),
                                    expr.span,
                                )
                                .with_node_id(rt_job_id)
                                .with_expected("non-blocking RT computation (loop pacing is controlled by `hz`)")
                                .with_found("SLEEP")
                                .with_fix_hint("Remove `SLEEP(...)`; the RT scheduler paces the loop automatically using `hz`"),
                            );
                        } else if matches!(
                            upper.as_str(),
                            "JSON_PARSE"
                                | "JSON_STRINGIFY"
                                | "REGEX_MATCH"
                                | "REGEX_REPLACE"
                                | "REGEX_FIND"
                                | "SPLIT"
                                | "JOIN"
                                | "TRIM"
                                | "LOWER"
                                | "UPPER"
                                | "REPLACE"
                                | "SUBSTR"
                                | "PAD_LEFT"
                                | "PAD_RIGHT"
                                | "URL_ENCODE"
                                | "URL_DECODE"
                                | "BASE64_ENCODE"
                                | "BASE64_DECODE"
                                | "CSV_PARSE"
                                | "CSV_STRINGIFY"
                                | "LIST_PUSH"
                                | "SLICE"
                                | "REVERSE"
                                | "UNIQUE"
                                | "PLUCK"
                                | "GROUP_BY"
                                | "KEYS"
                                | "MERGE"
                                | "UID"
                                | "FMT_TIME"
                                | "FMT_MONEY"
                                | "FMT_DATE"
                                | "PARSE_DATE"
                                | "DATE_PARSE"
                                | "TO_STR"
                                | "LOG"
                        ) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_RT_HEAP_ALLOC",
                                    Phase::Checker,
                                    format!(
                                        "RT job `{rt_job_id}` cannot call allocating/I/O stdlib function `{fn_name}`"
                                    ),
                                    expr.span,
                                )
                                .with_node_id(rt_job_id)
                                .with_expected("pure numeric RT stdlib function (ABS, CLAMP, SIN, COS, SQRT, LERP, etc.)")
                                .with_found(fn_name.clone())
                                .with_fix_hint("Move logging/formatting/JSON parsing to a non-RT `#JOB:EVERY`"),
                            );
                        }
                    }
                    ExprKind::NodeRef(target) if target.as_str().starts_with("#API") => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_RT_BLOCKING_CALL",
                                Phase::Checker,
                                format!(
                                    "RT job `{rt_job_id}` cannot invoke network endpoint `{}`",
                                    target
                                ),
                                expr.span,
                            )
                            .with_node_id(rt_job_id)
                            .with_expected("RT-safe #FN or rt_safe #EXT hardware call")
                            .with_found(target.as_str().to_string())
                            .with_fix_hint("Move HTTP/network calls to a non-RT `#JOB:EVERY` telemetry job"),
                        );
                    }
                    ExprKind::NodeRef(target) if target.as_str().starts_with("#FN") => {
                        self.check_rt_fn(rt_job_id, target.as_str(), visited_fns);
                    }
                    ExprKind::Member { object, field } => {
                        if let ExprKind::Ident(alias) = &object.kind {
                            if let Some((ext_node, Some(manifest), _)) = self.ext_nodes.get(alias) {
                                if let Some(sig) = manifest.fns.get(field) {
                                    if !sig.is_rt_safe() {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_RT_BLOCKING_CALL",
                                                Phase::Checker,
                                                format!(
                                                    "RT job `{rt_job_id}` calls `{alias}.{field}` (`{}`), which is not marked `rt_safe: true` (or is `async`)",
                                                    ext_node.module_id
                                                ),
                                                expr.span,
                                            )
                                            .with_node_id(rt_job_id)
                                            .with_expected("synchronous #EXT function with `rt_safe: true`")
                                            .with_found(format!("{alias}.{field}"))
                                            .with_fix_hint("Use an `rt_safe: true` hardware #EXT driver or move this call to a non-RT `#JOB:EVERY`"),
                                        );
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Null
            | ExprKind::Ident(_)
            | ExprKind::NodeRef(_) => {}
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
