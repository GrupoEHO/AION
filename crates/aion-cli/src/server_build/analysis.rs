use super::*;

pub(super) fn collect_regex_in_stmts(stmts: &[Stmt], pats: &mut BTreeSet<String>, uses_regex: &mut bool) {
    for s in stmts {
        match s {
            Stmt::Let { value, .. } | Stmt::Assign { value, .. } => {
                collect_regex_in_expr(value, pats, uses_regex);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                collect_regex_in_expr(cond, pats, uses_regex);
                collect_regex_in_stmts(then_body, pats, uses_regex);
                if let Some(eb) = else_body {
                    collect_regex_in_stmts(eb, pats, uses_regex);
                }
            }
            Stmt::For { iter, body, .. } => {
                collect_regex_in_expr(iter, pats, uses_regex);
                collect_regex_in_stmts(body, pats, uses_regex);
            }
            Stmt::Expr { expr, .. } => collect_regex_in_expr(expr, pats, uses_regex),
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn scan_fn_effects_in_stmts(
    stmts: &[Stmt],
    ext_aliases: &HashMap<String, String>,
    rust_plugins: &HashMap<String, ResolvedRustPlugin>,
    async_fns: &BTreeSet<String>,
    ctx_fns: &BTreeSet<String>,
    fallible_fns: &BTreeSet<String>,
    is_async: &mut bool,
    needs_ctx: &mut bool,
    is_fallible: &mut bool,
) {
    for s in stmts {
        match s {
            Stmt::Let {
                value,
                fallback_err,
                ..
            } => {
                scan_fn_effects_in_expr(
                    value,
                    ext_aliases,
                    rust_plugins,
                    async_fns,
                    ctx_fns,
                    fallible_fns,
                    is_async,
                    needs_ctx,
                    is_fallible,
                );
                if let Some(err_act) = fallback_err {
                    *is_fallible = true;
                    scan_fn_effects_in_expr(
                        &err_act.message,
                        ext_aliases,
                        rust_plugins,
                        async_fns,
                        ctx_fns,
                        fallible_fns,
                        is_async,
                        needs_ctx,
                        is_fallible,
                    );
                }
            }
            Stmt::Assign { value, .. } => {
                scan_fn_effects_in_expr(
                    value,
                    ext_aliases,
                    rust_plugins,
                    async_fns,
                    ctx_fns,
                    fallible_fns,
                    is_async,
                    needs_ctx,
                    is_fallible,
                );
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                scan_fn_effects_in_expr(
                    cond,
                    ext_aliases,
                    rust_plugins,
                    async_fns,
                    ctx_fns,
                    fallible_fns,
                    is_async,
                    needs_ctx,
                    is_fallible,
                );
                scan_fn_effects_in_stmts(
                    then_body,
                    ext_aliases,
                    rust_plugins,
                    async_fns,
                    ctx_fns,
                    fallible_fns,
                    is_async,
                    needs_ctx,
                    is_fallible,
                );
                if let Some(eb) = else_body {
                    scan_fn_effects_in_stmts(
                        eb,
                        ext_aliases,
                        rust_plugins,
                        async_fns,
                        ctx_fns,
                        fallible_fns,
                        is_async,
                        needs_ctx,
                        is_fallible,
                    );
                }
            }
            Stmt::For { iter, body, .. } => {
                scan_fn_effects_in_expr(
                    iter,
                    ext_aliases,
                    rust_plugins,
                    async_fns,
                    ctx_fns,
                    fallible_fns,
                    is_async,
                    needs_ctx,
                    is_fallible,
                );
                scan_fn_effects_in_stmts(
                    body,
                    ext_aliases,
                    rust_plugins,
                    async_fns,
                    ctx_fns,
                    fallible_fns,
                    is_async,
                    needs_ctx,
                    is_fallible,
                );
            }
            Stmt::Expr {
                expr,
                fallback_err,
                flow,
                ..
            } => {
                scan_fn_effects_in_expr(
                    expr,
                    ext_aliases,
                    rust_plugins,
                    async_fns,
                    ctx_fns,
                    fallible_fns,
                    is_async,
                    needs_ctx,
                    is_fallible,
                );
                if let Some(err_act) = fallback_err {
                    *is_fallible = true;
                    scan_fn_effects_in_expr(
                        &err_act.message,
                        ext_aliases,
                        rust_plugins,
                        async_fns,
                        ctx_fns,
                        fallible_fns,
                        is_async,
                        needs_ctx,
                        is_fallible,
                    );
                }
                if let Some(FlowControl::Err(err_act)) = flow {
                    *is_fallible = true;
                    scan_fn_effects_in_expr(
                        &err_act.message,
                        ext_aliases,
                        rust_plugins,
                        async_fns,
                        ctx_fns,
                        fallible_fns,
                        is_async,
                        needs_ctx,
                        is_fallible,
                    );
                }
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn scan_fn_effects_in_expr(
    expr: &Expr,
    ext_aliases: &HashMap<String, String>,
    rust_plugins: &HashMap<String, ResolvedRustPlugin>,
    async_fns: &BTreeSet<String>,
    ctx_fns: &BTreeSet<String>,
    fallible_fns: &BTreeSet<String>,
    is_async: &mut bool,
    needs_ctx: &mut bool,
    is_fallible: &mut bool,
) {
    match &expr.kind {
        ExprKind::Call { callee, args } => {
            if let ExprKind::Member { object, field } = &callee.kind {
                if let ExprKind::Ident(target) = &object.kind {
                    if target == "ctx" {
                        *needs_ctx = true;
                    }
                    if let Some(mod_id) = ext_aliases.get(target) {
                        if mod_id == "aion/http" {
                            *is_async = true;
                        }
                        if let Some(rp) = rust_plugins.get(mod_id) {
                            if rp.manifest.fns.get(field).map(|s| s.is_async).unwrap_or(false) {
                                *is_async = true;
                            }
                        }
                    }
                }
            }
            if let ExprKind::NodeRef(fn_id) = &callee.kind {
                if async_fns.contains(fn_id.as_str()) {
                    *is_async = true;
                }
                if ctx_fns.contains(fn_id.as_str()) {
                    *needs_ctx = true;
                }
                if fallible_fns.contains(fn_id.as_str()) {
                    *is_fallible = true;
                }
            }
            if let ExprKind::Ident(fname) = &callee.kind {
                if fname == "SLEEP" {
                    *is_async = true;
                    *needs_ctx = true;
                }
            }
            scan_fn_effects_in_expr(
                callee,
                ext_aliases,
                rust_plugins,
                async_fns,
                ctx_fns,
                fallible_fns,
                is_async,
                needs_ctx,
                is_fallible,
            );
            for a in args {
                scan_fn_effects_in_expr(
                    a,
                    ext_aliases,
                    rust_plugins,
                    async_fns,
                    ctx_fns,
                    fallible_fns,
                    is_async,
                    needs_ctx,
                    is_fallible,
                );
            }
        }
        ExprKind::Member { object, .. } | ExprKind::Not(object) => {
            scan_fn_effects_in_expr(
                object,
                ext_aliases,
                rust_plugins,
                async_fns,
                ctx_fns,
                fallible_fns,
                is_async,
                needs_ctx,
                is_fallible,
            );
        }
        ExprKind::Binary { left, right, .. } => {
            scan_fn_effects_in_expr(
                left,
                ext_aliases,
                rust_plugins,
                async_fns,
                ctx_fns,
                fallible_fns,
                is_async,
                needs_ctx,
                is_fallible,
            );
            scan_fn_effects_in_expr(
                right,
                ext_aliases,
                rust_plugins,
                async_fns,
                ctx_fns,
                fallible_fns,
                is_async,
                needs_ctx,
                is_fallible,
            );
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            scan_fn_effects_in_expr(
                cond,
                ext_aliases,
                rust_plugins,
                async_fns,
                ctx_fns,
                fallible_fns,
                is_async,
                needs_ctx,
                is_fallible,
            );
            scan_fn_effects_in_expr(
                then_expr,
                ext_aliases,
                rust_plugins,
                async_fns,
                ctx_fns,
                fallible_fns,
                is_async,
                needs_ctx,
                is_fallible,
            );
            scan_fn_effects_in_expr(
                else_expr,
                ext_aliases,
                rust_plugins,
                async_fns,
                ctx_fns,
                fallible_fns,
                is_async,
                needs_ctx,
                is_fallible,
            );
        }
        ExprKind::List(items) => {
            for i in items {
                scan_fn_effects_in_expr(
                    i,
                    ext_aliases,
                    rust_plugins,
                    async_fns,
                    ctx_fns,
                    fallible_fns,
                    is_async,
                    needs_ctx,
                    is_fallible,
                );
            }
        }
        ExprKind::Object(entries) => {
            for (_, v) in entries {
                scan_fn_effects_in_expr(
                    v,
                    ext_aliases,
                    rust_plugins,
                    async_fns,
                    ctx_fns,
                    fallible_fns,
                    is_async,
                    needs_ctx,
                    is_fallible,
                );
            }
        }
        _ => {}
    }
}

pub(super) fn collect_regex_in_expr(expr: &Expr, pats: &mut BTreeSet<String>, uses_regex: &mut bool) {
    match &expr.kind {
        ExprKind::Call { callee, args } => {
            if let ExprKind::Ident(fname) = &callee.kind {
                if matches!(fname.as_str(), "REGEX_MATCH" | "REGEX_REPLACE" | "REGEX_FIND") {
                    *uses_regex = true;
                    if let Some(Expr {
                        kind: ExprKind::Str(p),
                        ..
                    }) = args.get(1)
                    {
                        pats.insert(p.clone());
                    }
                }
            }
            collect_regex_in_expr(callee, pats, uses_regex);
            for a in args {
                collect_regex_in_expr(a, pats, uses_regex);
            }
        }
        ExprKind::Member { object, .. } | ExprKind::Not(object) => {
            collect_regex_in_expr(object, pats, uses_regex);
        }
        ExprKind::Binary { left, right, .. } => {
            collect_regex_in_expr(left, pats, uses_regex);
            collect_regex_in_expr(right, pats, uses_regex);
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            collect_regex_in_expr(cond, pats, uses_regex);
            collect_regex_in_expr(then_expr, pats, uses_regex);
            collect_regex_in_expr(else_expr, pats, uses_regex);
        }
        ExprKind::List(items) => {
            for i in items {
                collect_regex_in_expr(i, pats, uses_regex);
            }
        }
        ExprKind::Object(entries) => {
            for (_, v) in entries {
                collect_regex_in_expr(v, pats, uses_regex);
            }
        }
        _ => {}
    }
}

pub(super) fn sanitize_ident(raw: &str) -> String {
    let mut s: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if s.is_empty() || s.chars().next().unwrap().is_ascii_digit() {
        s.insert(0, '_');
    }
    s
}

pub(super) fn sanitize_pascal(raw: &str) -> String {
    let mut out = String::new();
    let mut cap = true;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            if cap {
                out.push(ch.to_ascii_uppercase());
                cap = false;
            } else {
                out.push(ch);
            }
        } else {
            cap = true;
        }
    }
    if out.is_empty() {
        "Model".to_string()
    } else {
        out
    }
}

pub(super) fn rust_ident(raw: &str) -> String {
    match raw {
        "type" | "match" | "in" | "ref" | "mod" | "fn" | "let" | "mut" | "loop" | "move"
        | "pub" | "use" | "where" | "async" | "await" | "self" | "Self" | "super" | "crate" => {
            format!("r#{raw}")
        }
        _ => sanitize_ident(raw),
    }
}

pub(super) fn normalize_axum_path(path: &str) -> String {
    path.split('/')
        .map(|seg| {
            if let Some(rest) = seg.strip_prefix(':') {
                format!("{{{rest}}}")
            } else {
                seg.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

pub(super) fn extract_port(program: &Program) -> u16 {
    for node in &program.nodes {
        if let NodeKind::Srv(srv) = &node.kind {
            if !srv.protocol.eq_ignore_ascii_case("REMOTE") {
                for p in &srv.props {
                    if p.key == "port" {
                        if let PropValue::Int(n) = p.value {
                            if (1..=65535).contains(&n) {
                                return n as u16;
                            }
                        }
                    }
                }
            }
        }
    }
    8080
}

pub(super) struct SrvLimits {
    pub(super) max_body: usize,
    pub(super) timeout_ms: u64,
    pub(super) cors: Option<String>,
    pub(super) cors_env: Option<String>,
    pub(super) cors_credentials: bool,
    pub(super) cors_headers: Option<String>,
    pub(super) rate_limit: Option<u32>,
    pub(super) rate_window_ms: u64,
}

pub(super) fn extract_srv_limits(program: &Program) -> SrvLimits {
    let mut limits = SrvLimits {
        max_body: 2 * 1024 * 1024,
        timeout_ms: 30_000,
        cors: None,
        cors_env: None,
        cors_credentials: false,
        cors_headers: None,
        rate_limit: None,
        rate_window_ms: 60_000,
    };
    for node in &program.nodes {
        if let NodeKind::Srv(srv) = &node.kind {
            if !srv.protocol.eq_ignore_ascii_case("REMOTE") {
                for p in &srv.props {
                    match p.key.as_str() {
                        "max_body" => {
                            if let PropValue::Int(n) = p.value {
                                if n > 0 {
                                    limits.max_body = n as usize;
                                }
                            }
                        }
                        "timeout_ms" => {
                            if let PropValue::Int(n) = p.value {
                                if n >= 0 {
                                    limits.timeout_ms = n as u64;
                                }
                            }
                        }
                        "cors" => {
                            if let PropValue::Str(ref s) = p.value {
                                limits.cors = Some(s.trim().to_string());
                            }
                        }
                        "cors_env" => {
                            if let PropValue::Str(ref s) = p.value {
                                limits.cors_env = Some(s.trim().to_string());
                            }
                        }
                        "cors_credentials" => {
                            if let PropValue::Bool(b) = p.value {
                                limits.cors_credentials = b;
                            }
                        }
                        "cors_headers" => {
                            if let PropValue::Str(ref s) = p.value {
                                limits.cors_headers = Some(s.trim().to_string());
                            }
                        }
                        "rate_limit" => {
                            if let PropValue::Int(n) = p.value {
                                if n > 0 {
                                    limits.rate_limit = Some(n as u32);
                                }
                            }
                        }
                        "rate_window_ms" => {
                            if let PropValue::Int(n) = p.value {
                                if n > 0 {
                                    limits.rate_window_ms = n as u64;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                break;
            }
        }
    }
    limits
}

pub(super) fn generate_cargo_dependencies(ctx: &CodegenCtx<'_>) -> String {
    let mut deps = String::from(
        r#"axum = "0.8"
tokio = { version = "1", features = ["macros", "rt-multi-thread", "net", "time"] }
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"
"#,
    );
    if ctx.uses_crypto {
        deps.push_str(
            r#"aes-gcm = "0.10"
base64 = "0.22"
getrandom = "0.2"
hmac = "0.12"
pbkdf2 = "0.12"
sha2 = "0.10"
subtle = "2"
"#,
        );
    }
    if ctx.uses_http {
        deps.push_str(
            "reqwest = { version = \"0.12\", default-features = false, features = [\"json\", \"rustls-tls\"] }\n",
        );
    }
    if ctx.uses_sqlite {
        deps.push_str("rusqlite = { version = \"0.32\", features = [\"bundled\"] }\n");
    }
    if ctx.uses_regex {
        deps.push_str("regex = \"1\"\n");
    }
    for rp in ctx.rust_plugins.values() {
        for (k, v) in &rp.spec.dependencies {
            let trimmed = v.trim();
            if trimmed.starts_with('{') {
                deps.push_str(&format!("{k} = {trimmed}\n"));
            } else {
                deps.push_str(&format!("{k} = {trimmed:?}\n"));
            }
        }
    }
    deps
}

pub(super) fn generate_cargo_toml(pkg_name: &str, ctx: &CodegenCtx<'_>) -> String {
    let deps = generate_cargo_dependencies(ctx);
    format!(
        r#"[workspace]

[package]
name = "{pkg_name}"
version = "0.1.0"
edition = "2021"

[profile.release]
lto = "thin"
codegen-units = 1
panic = "abort"

[dependencies]
{deps}"#
    )
}

/// Returns `true` when the program declares at least one local (non-`REMOTE`) `#API` endpoint
/// that can be compiled and embedded into a local-first desktop binary.
pub fn has_local_http_backend(program: &Program) -> bool {
    let remote_srvs: BTreeSet<&NodeId> = program
        .nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Srv(srv) if srv.protocol.eq_ignore_ascii_case("REMOTE") => Some(&n.id),
            _ => None,
        })
        .collect();
    program.nodes.iter().any(|n| match &n.kind {
        NodeKind::Api(api) => !remote_srvs.contains(&api.srv_ref),
        _ => false,
    })
}

/// Generated Rust module and dependency block for embedding a local AION `#SRV` + `#API`
/// backend inside a desktop application binary (`tao` + `wry`).
pub struct EmbeddedServerBundle {
    pub dependencies_toml: String,
    pub module_rs: String,
    pub routes: usize,
    pub extra_files: Vec<(String, String)>,
}

pub(super) struct GeneratedServerBundle {
    pub(super) cargo_toml: String,
    pub(super) dependencies_toml: String,
    pub(super) main_rs: String,
    pub(super) routes: usize,
    pub(super) jobs: usize,
    pub(super) tasks: usize,
    pub(super) extra_files: Vec<(String, String)>, // (relative path under src/, contents)
}

pub(super) fn job_prop_str(job: &JobNode, key: &str) -> Option<String> {
    job.props.iter().find(|p| p.key == key).and_then(|p| match &p.value {
        PropValue::Str(s) | PropValue::Ident(s) => Some(s.clone()),
        _ => None,
    })
}

pub(super) fn task_prop_str(task: &TaskNode, key: &str) -> Option<String> {
    task.props.iter().find(|p| p.key == key).and_then(|p| match &p.value {
        PropValue::Str(s) | PropValue::Ident(s) => Some(s.clone()),
        _ => None,
    })
}

