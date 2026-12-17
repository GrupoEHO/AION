use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aion_ast::{
    AionType, ApiNode, ApiOutput, BinaryOp, ErrAction, Expr, ExprKind, ExtNode, FlowControl,
    FnNode, HttpMethod, JobNode, ModelNode, NodeId, NodeKind, Program, PropValue, Stmt, TaskNode,
};
use aion_ext::{ExtManifest, RustExtSpec};
use aion_runtime_net::{
    write_bundled_binary, BundledWasmExtInput, BundledWebAssetInput, ServerBundleInput,
};
use serde::Serialize;

use crate::web_build::{build_web_bundle, WebBuildOptions};

#[derive(Debug, Clone)]
pub struct ServerBuildOptions {
    pub app_name: String,
    pub app_version: String,
    pub out_dir: PathBuf,
    pub debug: bool,
    pub generate_only: bool,
    pub target: Option<String>,
    pub offline: bool,
    pub ext_dir: Option<PathBuf>,
    pub embed_web: bool,
    pub codegen_rust: bool,
    pub stub_path: Option<PathBuf>,
}

impl Default for ServerBuildOptions {
    fn default() -> Self {
        Self {
            app_name: "aion_server".to_string(),
            app_version: "0.1.0+1".to_string(),
            out_dir: PathBuf::from("dist/server"),
            debug: false,
            generate_only: false,
            target: None,
            offline: false,
            ext_dir: None,
            embed_web: false,
            codegen_rust: false,
            stub_path: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ServerBuildResult {
    pub ok: bool,
    pub strategy: String,
    pub project_dir: String,
    pub main_rs: String,
    pub binary_path: Option<String>,
    pub stub_used: Option<String>,
    pub sha256: Option<String>,
    pub wasm_ext_count: usize,
    pub web_asset_count: usize,
    pub target: Option<String>,
    pub generated_routes: usize,
    pub generated_jobs: usize,
    pub generated_tasks: usize,
    pub mode: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RetMode {
    ApiResponse,
    FnValue,
    JsonValue,
    Middleware,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RType {
    I32,
    F64,
    Bool,
    Str,
    List(Box<RType>),
    Model(String),
    Value,
    Void,
}

impl RType {
    fn from_aion(ty: &AionType, model_names: &HashMap<String, String>) -> Self {
        match ty {
            AionType::I32 | AionType::Ts => RType::I32,
            AionType::F64 => RType::F64,
            AionType::Bool => RType::Bool,
            AionType::Str | AionType::EnumRef(_) => RType::Str,
            AionType::Void => RType::Void,
            AionType::List(inner) => RType::List(Box::new(Self::from_aion(inner, model_names))),
            AionType::ModelRef(id) => {
                let name = model_names
                    .get(id.as_str())
                    .cloned()
                    .unwrap_or_else(|| sanitize_ident(id.as_str().trim_start_matches('#')));
                RType::Model(name)
            }
            _ => RType::Value,
        }
    }

    fn rust_type(&self) -> String {
        match self {
            RType::I32 => "i32".to_string(),
            RType::F64 => "f64".to_string(),
            RType::Bool => "bool".to_string(),
            RType::Str => "String".to_string(),
            RType::List(inner) => format!("Vec<{}>", inner.rust_type()),
            RType::Model(name) => name.clone(),
            RType::Value => "serde_json::Value".to_string(),
            RType::Void => "()".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
struct ResolvedRustPlugin {
    mod_name: String,
    manifest: ExtManifest,
    spec: RustExtSpec,
    plugin_dir: PathBuf,
}

#[derive(Debug, Clone, Copy, Default)]
struct HandlerNeeds {
    state: bool,
    ctx: bool,
    headers: bool,
    params: bool,
    query: bool,
    raw_body: bool,
}

impl HandlerNeeds {
    fn merge(&mut self, other: HandlerNeeds) {
        self.state |= other.state;
        self.ctx |= other.ctx;
        self.headers |= other.headers;
        self.params |= other.params;
        self.query |= other.query;
        self.raw_body |= other.raw_body;
    }
}

struct CodegenCtx<'a> {
    program: &'a Program,
    cfg_vars: Vec<String>,
    ext_aliases: HashMap<String, String>, // alias -> module_id
    rust_plugins: HashMap<String, ResolvedRustPlugin>, // module_id -> resolved native Rust plugin
    model_names: HashMap<String, String>, // #M_id -> RustStructName
    models: HashMap<String, &'a ModelNode>, // RustStructName -> ModelNode
    fns: HashMap<String, &'a FnNode>,     // #FN_id -> FnNode
    async_fns: BTreeSet<String>,          // #FN_id that must be async fn
    ctx_fns: BTreeSet<String>,            // #FN_id that need `&AionCtx`
    fn_state_needed: HashMap<String, bool>, // #FN_id -> whether fn references AppState
    mw_needs: HashMap<String, HandlerNeeds>, // #MW_id -> static usage of state/ctx
    regex_literals: BTreeMap<String, String>, // pattern -> static fn name
    uses_crypto: bool,
    uses_fs: bool,
    uses_http: bool,
    uses_sqlite: bool,
    uses_regex: bool,
}

fn discover_rust_ext_plugin(
    module_id: &str,
    version_req: &str,
    extra_ext_dir: Option<&PathBuf>,
) -> Option<ResolvedRustPlugin> {
    let (org, pkg) = module_id.split_once('/')?;
    let mut roots = Vec::new();
    if let Some(d) = extra_ext_dir {
        roots.push(d.clone());
    }
    roots.push(PathBuf::from(".aion/ext"));
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        roots.push(PathBuf::from(home).join(".aion").join("ext"));
    }
    for root in roots {
        let pkg_dir = root.join(org).join(pkg);
        let Ok(entries) = fs::read_dir(&pkg_dir) else {
            continue;
        };
        let mut candidates: Vec<(String, PathBuf, ExtManifest)> = Vec::new();
        for entry in entries.flatten() {
            let dir = entry.path();
            let manifest_path = dir.join("manifest.json");
            if !manifest_path.is_file() {
                continue;
            }
            if let Ok(raw) = fs::read_to_string(&manifest_path) {
                if let Ok(m) = ExtManifest::from_json_str(&raw) {
                    if m.id == module_id && m.rust.is_some() {
                        let ver_match = version_req.is_empty()
                            || m.ver == version_req
                            || m.ver.starts_with(&format!("{version_req}."));
                        if ver_match {
                            candidates.push((m.ver.clone(), dir, m));
                        }
                    }
                }
            }
        }
        candidates.sort_by(|a, b| b.0.cmp(&a.0));
        if let Some((_, dir, manifest)) = candidates.into_iter().next() {
            let spec = manifest.rust.clone().unwrap();
            let mod_name = spec
                .module
                .clone()
                .map(|s| sanitize_ident(&s).to_ascii_lowercase())
                .unwrap_or_else(|| format!("ext_{}", sanitize_ident(pkg).to_ascii_lowercase()));
            return Some(ResolvedRustPlugin {
                mod_name,
                manifest,
                spec,
                plugin_dir: dir,
            });
        }
    }
    None
}

impl<'a> CodegenCtx<'a> {
    fn new(program: &'a Program, extra_ext_dir: Option<&PathBuf>) -> Result<Self, String> {
        let mut cfg_vars = Vec::new();
        let mut ext_aliases = HashMap::new();
        let mut rust_plugins = HashMap::new();
        let mut model_names = HashMap::new();
        let mut models = HashMap::new();
        let mut fns = HashMap::new();
        let mut uses_crypto = false;
        let mut uses_fs = false;
        let mut uses_http = false;
        let mut uses_sqlite = false;

        for node in &program.nodes {
            match &node.kind {
                NodeKind::Cfg(cfg) => {
                    for v in &cfg.vars {
                        if !cfg_vars.contains(&v.name) {
                            cfg_vars.push(v.name.clone());
                        }
                    }
                }
                NodeKind::Ext(ExtNode {
                    alias,
                    module_id,
                    version_req,
                    ..
                }) => {
                    match module_id.as_str() {
                        "aion/crypto" => uses_crypto = true,
                        "aion/fs" => uses_fs = true,
                        "aion/http" => uses_http = true,
                        "aion/sqlite" => uses_sqlite = true,
                        "aion/charts" | "aion/maps" | "aion/icons-brand" | "aion/camera"
                        | "aion/barcode" | "aion/desktop" | "aion/biometrics" => {}
                        other => {
                            if let Some(plugin) =
                                discover_rust_ext_plugin(other, version_req, extra_ext_dir)
                            {
                                rust_plugins.insert(other.to_string(), plugin);
                            } else {
                                return Err(format!(
                                    "`aion build server` supports built-in `aion/crypto`, `aion/fs`, `aion/http`, `aion/sqlite`, and external `#EXT` plugins declaring a `\"rust\"` section in `manifest.json` (no native Rust plugin found for `{other}@{version_req}`)."
                                ));
                            }
                        }
                    }
                    ext_aliases.insert(alias.clone(), module_id.clone());
                }
                NodeKind::Model(m) => {
                    let sname = sanitize_pascal(&m.name);
                    model_names.insert(node.id.as_str().to_string(), sname.clone());
                    models.insert(sname, m);
                }
                NodeKind::Fn(f) => {
                    fns.insert(node.id.as_str().to_string(), f);
                }
                _ => {}
            }
        }

        let mut ctx = Self {
            program,
            cfg_vars,
            ext_aliases,
            rust_plugins,
            model_names,
            models,
            fns,
            async_fns: BTreeSet::new(),
            ctx_fns: BTreeSet::new(),
            fn_state_needed: HashMap::new(),
            mw_needs: HashMap::new(),
            regex_literals: BTreeMap::new(),
            uses_crypto,
            uses_fs,
            uses_http,
            uses_sqlite,
            uses_regex: false,
        };
        ctx.scan_regexes();
        ctx.analyze_fns();
        ctx.analyze_handler_needs();
        Ok(ctx)
    }

    fn analyze_handler_needs(&mut self) {
        let fn_ids: Vec<String> = self.fns.keys().cloned().collect();
        for fid in fn_ids {
            let mut visited = HashSet::new();
            let needs = self.compute_fn_needs_state(&fid, &mut visited);
            self.fn_state_needed.insert(fid, needs);
        }
        for node in &self.program.nodes {
            if let NodeKind::Mw(mw) = &node.kind {
                let mut needs = HandlerNeeds {
                    ctx: true,
                    ..HandlerNeeds::default()
                };
                self.collect_usage_in_stmts(&mw.body, &mw.ctx_param, &mut needs);
                self.mw_needs.insert(node.id.as_str().to_string(), needs);
            }
        }
    }

    fn compute_fn_needs_state(&self, fn_id: &str, visited: &mut HashSet<String>) -> bool {
        if !visited.insert(fn_id.to_string()) {
            return false;
        }
        let Some(fn_node) = self.fns.get(fn_id) else {
            return false;
        };
        let mut needs = HandlerNeeds::default();
        self.collect_usage_in_stmts_with_fn_recursion(&fn_node.body, "ctx", &mut needs, visited);
        needs.state
    }

    fn compute_api_needs(&self, api: &ApiNode) -> HandlerNeeds {
        let mut needs = HandlerNeeds::default();
        for mw_id in &api.middlewares {
            needs.ctx = true;
            if let Some(mw_n) = self.mw_needs.get(mw_id.as_str()) {
                needs.merge(*mw_n);
            } else {
                needs.state = true;
            }
        }
        self.collect_usage_in_stmts(&api.body, "ctx", &mut needs);
        needs
    }

    fn collect_usage_in_stmts(
        &self,
        stmts: &[Stmt],
        ctx_ident: &str,
        needs: &mut HandlerNeeds,
    ) {
        let mut visited = HashSet::new();
        self.collect_usage_in_stmts_with_fn_recursion(stmts, ctx_ident, needs, &mut visited);
    }

    fn collect_usage_in_stmts_with_fn_recursion(
        &self,
        stmts: &[Stmt],
        ctx_ident: &str,
        needs: &mut HandlerNeeds,
        visited: &mut HashSet<String>,
    ) {
        for s in stmts {
            match s {
                Stmt::Let {
                    value,
                    fallback_err,
                    ..
                } => {
                    self.collect_usage_in_expr(value, ctx_ident, needs, visited);
                    if let Some(err) = fallback_err {
                        self.collect_usage_in_expr(&err.message, ctx_ident, needs, visited);
                    }
                }
                Stmt::Assign { value, .. } => {
                    self.collect_usage_in_expr(value, ctx_ident, needs, visited);
                }
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                    ..
                } => {
                    self.collect_usage_in_expr(cond, ctx_ident, needs, visited);
                    self.collect_usage_in_stmts_with_fn_recursion(
                        then_body, ctx_ident, needs, visited,
                    );
                    if let Some(eb) = else_body {
                        self.collect_usage_in_stmts_with_fn_recursion(
                            eb, ctx_ident, needs, visited,
                        );
                    }
                }
                Stmt::For { iter, body, .. } => {
                    self.collect_usage_in_expr(iter, ctx_ident, needs, visited);
                    self.collect_usage_in_stmts_with_fn_recursion(
                        body, ctx_ident, needs, visited,
                    );
                }
                Stmt::Expr {
                    expr,
                    fallback_err,
                    flow,
                    ..
                } => {
                    self.collect_usage_in_expr(expr, ctx_ident, needs, visited);
                    if let Some(err) = fallback_err {
                        self.collect_usage_in_expr(&err.message, ctx_ident, needs, visited);
                    }
                    if let Some(FlowControl::Err(err)) = flow {
                        self.collect_usage_in_expr(&err.message, ctx_ident, needs, visited);
                    }
                }
                Stmt::Break { .. } | Stmt::Continue { .. } => {}
            }
        }
    }

    fn collect_usage_in_expr(
        &self,
        expr: &Expr,
        ctx_ident: &str,
        needs: &mut HandlerNeeds,
        visited: &mut HashSet<String>,
    ) {
        match &expr.kind {
            ExprKind::Member { object, .. } => {
                if let ExprKind::Ident(ns) = &object.kind {
                    if ns == "CFG" {
                        needs.state = true;
                    }
                }
                self.collect_usage_in_expr(object, ctx_ident, needs, visited);
            }
            ExprKind::Call { callee, args } => {
                if let ExprKind::Member { object, field } = &callee.kind {
                    if let ExprKind::Ident(target) = &object.kind {
                        if target == ctx_ident || target == "ctx" {
                            needs.ctx = true;
                            match field.as_str() {
                                "hdr" => needs.headers = true,
                                "param" => needs.params = true,
                                "query" => needs.query = true,
                                "raw_body" | "raw_body_str" => needs.raw_body = true,
                                "form_field" | "file_bytes" | "file_name"
                                | "file_content_type" | "has_file" => {
                                    needs.headers = true;
                                    needs.raw_body = true;
                                }
                                _ => {}
                            }
                        } else if let Some(mod_id) = self.ext_aliases.get(target) {
                            if matches!(mod_id.as_str(), "aion/fs" | "aion/http" | "aion/sqlite") {
                                needs.state = true;
                            }
                        }
                    }
                } else if let ExprKind::NodeRef(fn_id) = &callee.kind {
                    if self.ctx_fns.contains(fn_id.as_str()) {
                        needs.ctx = true;
                    }
                    if let Some(&cached) = self.fn_state_needed.get(fn_id.as_str()) {
                        if cached {
                            needs.state = true;
                        }
                    } else if self.compute_fn_needs_state(fn_id.as_str(), visited) {
                        needs.state = true;
                    }
                } else if let ExprKind::Ident(fname) = &callee.kind {
                    if fname == "SLEEP" {
                        needs.ctx = true;
                    }
                }
                self.collect_usage_in_expr(callee, ctx_ident, needs, visited);
                for a in args {
                    self.collect_usage_in_expr(a, ctx_ident, needs, visited);
                }
            }
            ExprKind::Not(inner) => self.collect_usage_in_expr(inner, ctx_ident, needs, visited),
            ExprKind::Binary { left, right, .. } => {
                self.collect_usage_in_expr(left, ctx_ident, needs, visited);
                self.collect_usage_in_expr(right, ctx_ident, needs, visited);
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                self.collect_usage_in_expr(cond, ctx_ident, needs, visited);
                self.collect_usage_in_expr(then_expr, ctx_ident, needs, visited);
                self.collect_usage_in_expr(else_expr, ctx_ident, needs, visited);
            }
            ExprKind::List(items) => {
                for i in items {
                    self.collect_usage_in_expr(i, ctx_ident, needs, visited);
                }
            }
            ExprKind::Object(entries) => {
                for (_, v) in entries {
                    self.collect_usage_in_expr(v, ctx_ident, needs, visited);
                }
            }
            _ => {}
        }
    }

    fn scan_regexes(&mut self) {
        let mut pats = BTreeSet::new();
        for node in &self.program.nodes {
            match &node.kind {
                NodeKind::Api(a) => collect_regex_in_stmts(&a.body, &mut pats, &mut self.uses_regex),
                NodeKind::Mw(m) => collect_regex_in_stmts(&m.body, &mut pats, &mut self.uses_regex),
                NodeKind::Fn(f) => collect_regex_in_stmts(&f.body, &mut pats, &mut self.uses_regex),
                NodeKind::Job(j) => collect_regex_in_stmts(&j.body, &mut pats, &mut self.uses_regex),
                NodeKind::Task(t) => collect_regex_in_stmts(&t.body, &mut pats, &mut self.uses_regex),
                _ => {}
            }
        }
        for (idx, pat) in pats.into_iter().enumerate() {
            self.regex_literals.insert(pat, format!("aion_re_{idx}"));
        }
    }

    fn analyze_fns(&mut self) {
        let mut changed = true;
        while changed {
            changed = false;
            for (fn_id, fn_node) in &self.fns {
                let mut is_async = self.async_fns.contains(fn_id);
                let mut needs_ctx = self.ctx_fns.contains(fn_id);
                scan_fn_effects_in_stmts(
                    &fn_node.body,
                    &self.ext_aliases,
                    &self.rust_plugins,
                    &self.async_fns,
                    &self.ctx_fns,
                    &mut is_async,
                    &mut needs_ctx,
                );
                if is_async && self.async_fns.insert(fn_id.clone()) {
                    changed = true;
                }
                if needs_ctx && self.ctx_fns.insert(fn_id.clone()) {
                    changed = true;
                }
            }
        }
    }

    fn infer_expr_type(
        &self,
        expr: &Expr,
        locals: &HashMap<String, RType>,
        in_fields: &HashMap<String, RType>,
    ) -> RType {
        match &expr.kind {
            ExprKind::Int(_) => RType::I32,
            ExprKind::Float(_) => RType::F64,
            ExprKind::Str(_) | ExprKind::NodeRef(_) => RType::Str,
            ExprKind::Bool(_) | ExprKind::Not(_) => RType::Bool,
            ExprKind::Null => RType::Value,
            ExprKind::Ident(n) => locals.get(n).cloned().unwrap_or(RType::Value),
            ExprKind::Member { object, field } => {
                if let ExprKind::Ident(ns) = &object.kind {
                    if ns == "CFG" {
                        return RType::Str;
                    }
                    if ns == "in" {
                        return in_fields.get(field).cloned().unwrap_or(RType::Value);
                    }
                }
                let obj_ty = self.infer_expr_type(object, locals, in_fields);
                if let RType::Model(mname) = obj_ty {
                    if let Some(m) = self.models.get(&mname) {
                        if let Some(fd) = m.fields.iter().find(|f| f.name == *field) {
                            return RType::from_aion(&fd.ty, &self.model_names);
                        }
                    }
                }
                RType::Value
            }
            ExprKind::Binary { op, left, right } => match op {
                BinaryOp::Eq
                | BinaryOp::Ne
                | BinaryOp::Lt
                | BinaryOp::Le
                | BinaryOp::Gt
                | BinaryOp::Ge
                | BinaryOp::And
                | BinaryOp::Or => RType::Bool,
                BinaryOp::Coalesce => {
                    let rt = self.infer_expr_type(right, locals, in_fields);
                    if rt != RType::Value {
                        rt
                    } else {
                        self.infer_expr_type(left, locals, in_fields)
                    }
                }
                BinaryOp::Add => {
                    let lt = self.infer_expr_type(left, locals, in_fields);
                    let rt = self.infer_expr_type(right, locals, in_fields);
                    if lt == RType::Str || rt == RType::Str {
                        RType::Str
                    } else if lt == RType::F64 || rt == RType::F64 {
                        RType::F64
                    } else {
                        RType::I32
                    }
                }
                BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div => {
                    let lt = self.infer_expr_type(left, locals, in_fields);
                    let rt = self.infer_expr_type(right, locals, in_fields);
                    if lt == RType::F64 || rt == RType::F64 {
                        RType::F64
                    } else {
                        RType::I32
                    }
                }
            },
            ExprKind::Ternary { then_expr, .. } => self.infer_expr_type(then_expr, locals, in_fields),
            ExprKind::List(items) => {
                if let Some(first) = items.first() {
                    RType::List(Box::new(self.infer_expr_type(first, locals, in_fields)))
                } else {
                    RType::List(Box::new(RType::Str))
                }
            }
            ExprKind::Object(_) => RType::Value,
            ExprKind::Call { callee, args } => {
                if let ExprKind::Member { object, field } = &callee.kind {
                    if let ExprKind::Ident(target) = &object.kind {
                        if target == "ctx" {
                            return match field.as_str() {
                                "hdr" | "param" | "query" | "raw_body_str" | "form_field"
                                | "file_name" | "file_content_type" => RType::Str,
                                "raw_body" | "file_bytes" => RType::Value,
                                "is_cancelled" | "has_file" => RType::Bool,
                                "set" => RType::Void,
                                _ => RType::Str,
                            };
                        }
                        if let Some(mod_id) = self.ext_aliases.get(target) {
                            if let Some(rp) = self.rust_plugins.get(mod_id) {
                                if let Some(sig) = rp.manifest.fns.get(field) {
                                    if let Ok(parsed) = AionType::parse(&sig.ret) {
                                        return RType::from_aion(&parsed, &self.model_names);
                                    }
                                }
                                return RType::Value;
                            }
                            return match (mod_id.as_str(), field.as_str()) {
                                ("aion/crypto", "hmac_sha256_hex" | "hmac_sha256_b64" | "sha256_hex") => RType::Str,
                                ("aion/crypto", "verify_hmac_sha256") => RType::Bool,
                                ("aion/crypto", "assert_hmac_sha256") => RType::Void,
                                ("aion/fs", "read_text") => RType::Str,
                                ("aion/fs", "exists") => RType::Bool,
                                ("aion/fs", "write_text" | "append_line") => RType::Void,
                                ("aion/http", "get" | "post" | "put" | "patch" | "delete" | "request") => RType::Model("AionHttpResponse".to_string()),
                                ("aion/sqlite", "open" | "tx_begin" | "tx_commit" | "tx_rollback") => RType::Void,
                                ("aion/sqlite", "exec") => RType::I32,
                                ("aion/sqlite", "query") => RType::List(Box::new(RType::Value)),
                                ("aion/sqlite", "query_one") => RType::Value,
                                _ => RType::Value,
                            };
                        }
                    }
                }
                if let ExprKind::NodeRef(fn_id) = &callee.kind {
                    if let Some(fn_node) = self.fns.get(fn_id.as_str()) {
                        return RType::from_aion(&fn_node.ret_ty, &self.model_names);
                    }
                }
                if let ExprKind::Ident(fname) = &callee.kind {
                    return match fname.as_str() {
                        "TRIM" | "UPPER" | "LOWER" | "REPLACE" | "JOIN" | "TO_STR"
                        | "REGEX_REPLACE" | "UID" | "JSON_STRINGIFY" | "FMT_DATE"
                        | "SUBSTR" | "PAD_LEFT" | "PAD_RIGHT" | "URL_ENCODE" | "URL_DECODE"
                        | "BASE64_ENCODE" | "BASE64_DECODE" | "CSV_STRINGIFY" => RType::Str,
                        "LEN" | "COUNT" | "TO_INT" | "RAND_INT" => RType::I32,
                        "ROUND" | "ABS" | "FLOOR" | "CEIL" | "MIN" | "MAX" | "CLAMP"
                        | "SQRT" | "POW" | "HYPOT" | "SIN" | "COS" | "TAN" | "ASIN" | "ACOS"
                        | "ATAN" | "ATAN2" | "LN" | "LOG10" | "EXP" | "LERP" | "SIGN"
                        | "RAD" | "DEG" | "PI" | "AVG"
                        | "DATE_PARSE" | "DATE_ADD" | "DATE_DIFF" | "RAND"
                        | "TO_FLOAT" | "NOW" => RType::F64,
                        "CONTAINS" | "REGEX_MATCH" | "STARTS_WITH" | "ENDS_WITH" => RType::Bool,
                        "SPLIT" | "REGEX_FIND" | "KEYS" => RType::List(Box::new(RType::Str)),
                        "FILTER" | "FILTER_CONTAINS" | "SORT_BY" | "SLICE" | "REVERSE"
                        | "UNIQUE" | "PLUCK" | "CSV_PARSE" => {
                            RType::List(Box::new(RType::Value))
                        }
                        "LOG" | "SLEEP" => RType::Void,
                        "LIST_PUSH" => {
                            if let Some(elem) = args.get(1) {
                                RType::List(Box::new(self.infer_expr_type(elem, locals, in_fields)))
                            } else {
                                RType::List(Box::new(RType::Str))
                            }
                        }
                        _ => RType::Value,
                    };
                }
                RType::Value
            }
        }
    }

    fn coerce_json_value(code: String, expected: Option<&RType>) -> String {
        match expected {
            Some(RType::Str) => format!(
                "{{ let __v = {code}; __v.as_str().map(|s| s.to_string()).unwrap_or_else(|| if __v.is_null() {{ String::new() }} else {{ __v.to_string() }}) }}"
            ),
            Some(RType::F64) => format!("({code}.as_f64().unwrap_or(0.0))"),
            Some(RType::I32) => format!(
                "({code}.as_i64().map(|n| n as i32).or_else(|| {code}.as_f64().map(|n| n as i32)).unwrap_or(0))"
            ),
            Some(RType::Bool) => format!("({code}.as_bool().unwrap_or(false))"),
            Some(RType::List(inner)) if matches!(inner.as_ref(), RType::Value) => {
                format!("({code}.as_array().cloned().unwrap_or_default())")
            }
            Some(RType::Model(mname)) => {
                format!("(serde_json::from_value::<{mname}>({code}).unwrap_or_default())")
            }
            _ => code,
        }
    }

    /// Emits a Rust expression evaluating to `&str` without unnecessary `.clone()` or `.to_string()`.
    #[allow(clippy::too_many_arguments)]
    fn emit_str_ref(
        &self,
        expr: &Expr,
        locals: &HashMap<String, RType>,
        in_fields: &HashMap<String, RType>,
        ctx_ident: &str,
        in_fn: bool,
        borrowed_locals: &HashSet<String>,
    ) -> Result<String, String> {
        match &expr.kind {
            ExprKind::Str(s) => Ok(format!("{s:?}")),
            ExprKind::NodeRef(id) => Ok(format!("{:?}", id.as_str())),
            ExprKind::Ident(name) if locals.get(name) == Some(&RType::Str) => {
                Ok(format!("{}.as_str()", rust_ident(name)))
            }
            ExprKind::Member { object, field } => {
                if let ExprKind::Ident(ns) = &object.kind {
                    if ns == "CFG" {
                        return Ok(format!("state.cfg.{}.as_str()", rust_ident(field)));
                    }
                    if ns == "in" && in_fields.get(field) == Some(&RType::Str) {
                        return Ok(format!("input.{}.as_str()", rust_ident(field)));
                    }
                }
                let obj_ty = self.infer_expr_type(object, locals, in_fields);
                if let RType::Model(mname) = obj_ty {
                    let fty = self
                        .models
                        .get(&mname)
                        .and_then(|m| m.fields.iter().find(|f| f.name == *field))
                        .map(|f| RType::from_aion(&f.ty, &self.model_names));
                    if fty == Some(RType::Str) {
                        if let ExprKind::Ident(n) = &object.kind {
                            return Ok(format!("{}.{}.as_str()", rust_ident(n), rust_ident(field)));
                        }
                    }
                }
                let owned = self.emit_expr(
                    expr,
                    locals,
                    in_fields,
                    Some(&RType::Str),
                    ctx_ident,
                    in_fn,
                    borrowed_locals,
                )?;
                Ok(format!("({owned}).as_str()"))
            }
            ExprKind::Call { callee, args } => {
                if let ExprKind::Ident(fname) = &callee.kind {
                    if fname == "TRIM" && args.len() == 1 {
                        let inner = self.emit_str_ref(
                            &args[0],
                            locals,
                            in_fields,
                            ctx_ident,
                            in_fn,
                            borrowed_locals,
                        )?;
                        return Ok(format!("({inner}).trim()"));
                    }
                }
                let owned = self.emit_expr(
                    expr,
                    locals,
                    in_fields,
                    Some(&RType::Str),
                    ctx_ident,
                    in_fn,
                    borrowed_locals,
                )?;
                Ok(format!("({owned}).as_str()"))
            }
            _ => {
                let owned = self.emit_expr(
                    expr,
                    locals,
                    in_fields,
                    Some(&RType::Str),
                    ctx_ident,
                    in_fn,
                    borrowed_locals,
                )?;
                Ok(format!("({owned}).as_str()"))
            }
        }
    }

    fn collect_str_concat_parts<'e>(
        &self,
        expr: &'e Expr,
        locals: &HashMap<String, RType>,
        in_fields: &HashMap<String, RType>,
        out: &mut Vec<&'e Expr>,
    ) {
        if let ExprKind::Binary {
            op: BinaryOp::Add,
            left,
            right,
        } = &expr.kind
        {
            let lt = self.infer_expr_type(left, locals, in_fields);
            let rt = self.infer_expr_type(right, locals, in_fields);
            if lt == RType::Str || rt == RType::Str {
                self.collect_str_concat_parts(left, locals, in_fields, out);
                self.collect_str_concat_parts(right, locals, in_fields, out);
                return;
            }
        }
        out.push(expr);
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_expr(
        &self,
        expr: &Expr,
        locals: &HashMap<String, RType>,
        in_fields: &HashMap<String, RType>,
        expected: Option<&RType>,
        ctx_ident: &str,
        in_fn: bool,
        borrowed_locals: &HashSet<String>,
    ) -> Result<String, String> {
        match &expr.kind {
            ExprKind::Int(n) => {
                if matches!(expected, Some(RType::F64)) {
                    Ok(format!("{n}.0_f64"))
                } else {
                    Ok(format!("{n}_i32"))
                }
            }
            ExprKind::Float(f) => {
                let s = format!("{f}");
                if s.contains('.') || s.contains('e') || s.contains('E') {
                    Ok(format!("{s}_f64"))
                } else {
                    Ok(format!("{s}.0_f64"))
                }
            }
            ExprKind::Str(s) => Ok(format!("{:?}.to_string()", s)),
            ExprKind::Bool(b) => Ok(if *b { "true" } else { "false" }.to_string()),
            ExprKind::Null => Ok("serde_json::Value::Null".to_string()),
            ExprKind::NodeRef(id) => Ok(format!("{:?}.to_string()", id.as_str())),
            ExprKind::Ident(name) => {
                let rname = rust_ident(name);
                let ty = locals.get(name).cloned().unwrap_or(RType::Value);
                let is_borrowed = borrowed_locals.contains(name);
                match (&ty, expected) {
                    (RType::I32, Some(RType::F64)) => {
                        if is_borrowed {
                            Ok(format!("(*{rname} as f64)"))
                        } else {
                            Ok(format!("({rname} as f64)"))
                        }
                    }
                    (RType::Value, Some(RType::Str)) => Ok(format!("aion_val_to_str(&{rname})")),
                    (RType::Value, Some(RType::I32)) => Ok(format!("aion_val_as_i32(&{rname})")),
                    (RType::Value, Some(RType::F64)) => Ok(format!("aion_val_as_f64(&{rname})")),
                    (RType::Value, Some(RType::Bool)) => Ok(format!("aion_val_as_bool(&{rname})")),
                    (RType::I32 | RType::F64 | RType::Bool, _) => {
                        if is_borrowed {
                            Ok(format!("(*{rname})"))
                        } else {
                            Ok(rname)
                        }
                    }
                    (RType::Value, exp) => {
                        let base = if is_borrowed {
                            format!("(*{rname}).clone()")
                        } else {
                            format!("{rname}.clone()")
                        };
                        Ok(Self::coerce_json_value(base, exp))
                    }
                    _ => {
                        if is_borrowed {
                            Ok(format!("(*{rname}).clone()"))
                        } else {
                            Ok(format!("{rname}.clone()"))
                        }
                    }
                }
            }
            ExprKind::Member { object, field } => {
                if let ExprKind::Ident(ns) = &object.kind {
                    if ns == "CFG" {
                        let cname = rust_ident(field);
                        return Ok(format!("state.cfg.{cname}.clone()"));
                    }
                    if ns == "in" {
                        let fname = rust_ident(field);
                        let ty = in_fields.get(field).cloned().unwrap_or(RType::Value);
                        return match (&ty, expected) {
                            (RType::I32, Some(RType::F64)) => Ok(format!("(input.{fname} as f64)")),
                            (RType::I32 | RType::F64 | RType::Bool, _) => Ok(format!("input.{fname}")),
                            _ => Ok(format!("input.{fname}.clone()")),
                        };
                    }
                }
                let obj_ty = self.infer_expr_type(object, locals, in_fields);
                if let RType::Model(mname) = obj_ty {
                    let obj_code = if let ExprKind::Ident(n) = &object.kind {
                        rust_ident(n)
                    } else {
                        self.emit_expr(
                            object,
                            locals,
                            in_fields,
                            None,
                            ctx_ident,
                            in_fn,
                            borrowed_locals,
                        )?
                    };
                    let fname = rust_ident(field);
                    let fty = self
                        .models
                        .get(&mname)
                        .and_then(|m| m.fields.iter().find(|f| f.name == *field))
                        .map(|f| RType::from_aion(&f.ty, &self.model_names))
                        .unwrap_or(RType::Value);
                    return match (&fty, expected) {
                        (RType::I32, Some(RType::F64)) => Ok(format!("({obj_code}.{fname} as f64)")),
                        (RType::I32 | RType::F64 | RType::Bool, _) => Ok(format!("{obj_code}.{fname}")),
                        _ => Ok(format!("{obj_code}.{fname}.clone()")),
                    };
                }
                let obj_code = self.emit_expr(
                    object,
                    locals,
                    in_fields,
                    None,
                    ctx_ident,
                    in_fn,
                    borrowed_locals,
                )?;
                match expected {
                    Some(RType::Str) => Ok(format!("aion_val_to_str(&{obj_code}[{:?}])", field)),
                    Some(RType::I32) => Ok(format!("aion_val_as_i32(&{obj_code}[{:?}])", field)),
                    Some(RType::F64) => Ok(format!("aion_val_as_f64(&{obj_code}[{:?}])", field)),
                    Some(RType::Bool) => Ok(format!("aion_val_as_bool(&{obj_code}[{:?}])", field)),
                    _ => Ok(Self::coerce_json_value(
                        format!("{obj_code}[{:?}].clone()", field),
                        expected,
                    )),
                }
            }
            ExprKind::Not(inner) => {
                let c = self.emit_expr(
                    inner,
                    locals,
                    in_fields,
                    Some(&RType::Bool),
                    ctx_ident,
                    in_fn,
                    borrowed_locals,
                )?;
                Ok(format!("(!({c}))"))
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let c = self.emit_expr(
                    cond,
                    locals,
                    in_fields,
                    Some(&RType::Bool),
                    ctx_ident,
                    in_fn,
                    borrowed_locals,
                )?;
                let t = self.emit_expr(
                    then_expr,
                    locals,
                    in_fields,
                    expected,
                    ctx_ident,
                    in_fn,
                    borrowed_locals,
                )?;
                let e = self.emit_expr(
                    else_expr,
                    locals,
                    in_fields,
                    expected,
                    ctx_ident,
                    in_fn,
                    borrowed_locals,
                )?;
                Ok(format!("(if {c} {{ {t} }} else {{ {e} }})"))
            }
            ExprKind::Binary { op, left, right } => {
                let lt = self.infer_expr_type(left, locals, in_fields);
                let rt = self.infer_expr_type(right, locals, in_fields);
                if matches!(op, BinaryOp::Add) && (lt == RType::Str || rt == RType::Str) {
                    let mut concat_parts = Vec::new();
                    self.collect_str_concat_parts(expr, locals, in_fields, &mut concat_parts);
                    let mut fmt_placeholders = String::with_capacity(concat_parts.len() * 2);
                    let mut arg_codes = Vec::with_capacity(concat_parts.len());
                    for p in concat_parts {
                        fmt_placeholders.push_str("{}");
                        let pt = self.infer_expr_type(p, locals, in_fields);
                        if pt == RType::Str {
                            arg_codes.push(self.emit_str_ref(
                                p,
                                locals,
                                in_fields,
                                ctx_ident,
                                in_fn,
                                borrowed_locals,
                            )?);
                        } else {
                            arg_codes.push(self.emit_expr(
                                p,
                                locals,
                                in_fields,
                                None,
                                ctx_ident,
                                in_fn,
                                borrowed_locals,
                            )?);
                        }
                    }
                    return Ok(format!(
                        "format!({fmt_placeholders:?}, {})",
                        arg_codes.join(", ")
                    ));
                }
                let num_target = if matches!(
                    op,
                    BinaryOp::Add
                        | BinaryOp::Sub
                        | BinaryOp::Mul
                        | BinaryOp::Div
                        | BinaryOp::Lt
                        | BinaryOp::Le
                        | BinaryOp::Gt
                        | BinaryOp::Ge
                ) {
                    if lt == RType::F64 || rt == RType::F64 || matches!(expected, Some(RType::F64)) {
                        Some(RType::F64)
                    } else if lt == RType::I32 || rt == RType::I32 || matches!(expected, Some(RType::I32)) {
                        Some(RType::I32)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if matches!(op, BinaryOp::Eq | BinaryOp::Ne) && lt == RType::Str && rt == RType::Str {
                    let lc = self.emit_str_ref(
                        left,
                        locals,
                        in_fields,
                        ctx_ident,
                        in_fn,
                        borrowed_locals,
                    )?;
                    let rc = self.emit_str_ref(
                        right,
                        locals,
                        in_fields,
                        ctx_ident,
                        in_fn,
                        borrowed_locals,
                    )?;
                    let sym = if matches!(op, BinaryOp::Eq) { "==" } else { "!=" };
                    return Ok(format!("({lc} {sym} {rc})"));
                }
                let lc = self.emit_expr(
                    left,
                    locals,
                    in_fields,
                    num_target.as_ref(),
                    ctx_ident,
                    in_fn,
                    borrowed_locals,
                )?;
                let rc = self.emit_expr(
                    right,
                    locals,
                    in_fields,
                    num_target.as_ref(),
                    ctx_ident,
                    in_fn,
                    borrowed_locals,
                )?;
                if matches!(op, BinaryOp::Coalesce) {
                    return Ok(format!(
                        "{{ let __lv = serde_json::json!({lc}); if __lv.is_null() {{ {rc} }} else {{ serde_json::from_value(__lv).unwrap_or_else(|_| {rc}) }} }}"
                    ));
                }
                let sym = match op {
                    BinaryOp::Add => "+",
                    BinaryOp::Sub => "-",
                    BinaryOp::Mul => "*",
                    BinaryOp::Div => "/",
                    BinaryOp::Eq => "==",
                    BinaryOp::Ne => "!=",
                    BinaryOp::Lt => "<",
                    BinaryOp::Le => "<=",
                    BinaryOp::Gt => ">",
                    BinaryOp::Ge => ">=",
                    BinaryOp::And => "&&",
                    BinaryOp::Or => "||",
                    BinaryOp::Coalesce => unreachable!(),
                };
                Ok(format!("({lc} {sym} {rc})"))
            }
            ExprKind::List(items) => {
                let inner_exp = match expected {
                    Some(RType::List(inner)) => Some(inner.as_ref()),
                    _ => None,
                };
                if items.is_empty() {
                    if let Some(inner) = inner_exp {
                        return Ok(format!("Vec::<{}>::new()", inner.rust_type()));
                    }
                    return Ok("Vec::new()".to_string());
                }
                let mut parts = Vec::with_capacity(items.len());
                for it in items {
                    parts.push(self.emit_expr(
                        it,
                        locals,
                        in_fields,
                        inner_exp,
                        ctx_ident,
                        in_fn,
                        borrowed_locals,
                    )?);
                }
                if matches!(expected, Some(RType::Value)) {
                    Ok(format!("serde_json::json!([{}])", parts.join(", ")))
                } else {
                    Ok(format!("vec![{}]", parts.join(", ")))
                }
            }
            ExprKind::Object(entries) => {
                if let Some(RType::Model(mname)) = expected {
                    if let Some(model) = self.models.get(mname) {
                        let mut field_inits = Vec::new();
                        for fd in &model.fields {
                            let fty = RType::from_aion(&fd.ty, &self.model_names);
                            let val_code = if let Some((_, ex)) =
                                entries.iter().find(|(k, _)| k == &fd.name)
                            {
                                self.emit_expr(
                                    ex,
                                    locals,
                                    in_fields,
                                    Some(&fty),
                                    ctx_ident,
                                    in_fn,
                                    borrowed_locals,
                                )?
                            } else {
                                "Default::default()".to_string()
                            };
                            field_inits.push(format!("{}: {}", rust_ident(&fd.name), val_code));
                        }
                        return Ok(format!("{mname} {{ {} }}", field_inits.join(", ")));
                    }
                }
                let mut parts = Vec::new();
                for (k, v) in entries {
                    let vc = self.emit_expr(
                        v,
                        locals,
                        in_fields,
                        None,
                        ctx_ident,
                        in_fn,
                        borrowed_locals,
                    )?;
                    parts.push(format!("{:?}: {}", k, vc));
                }
                Ok(format!("serde_json::json!({{ {} }})", parts.join(", ")))
            }
            ExprKind::Call { callee, args } => {
                // 1. `ctx.<method>` or `<ext>.<fn>`
                if let ExprKind::Member { object, field } = &callee.kind {
                    if let ExprKind::Ident(target) = &object.kind {
                        if target == ctx_ident || target == "ctx" {
                            return self.emit_ctx_call(
                                field,
                                args,
                                locals,
                                in_fields,
                                ctx_ident,
                                in_fn,
                                borrowed_locals,
                            );
                        }
                        if let Some(mod_id) = self.ext_aliases.get(target) {
                            return self.emit_ext_call(
                                mod_id,
                                field,
                                args,
                                locals,
                                in_fields,
                                ctx_ident,
                                in_fn,
                                borrowed_locals,
                            );
                        }
                    }
                }
                // 2. `#FN_<name>(...)`
                if let ExprKind::NodeRef(fn_id) = &callee.kind {
                    if let Some(fn_node) = self.fns.get(fn_id.as_str()) {
                        let fname = format!("fn_{}", sanitize_ident(fn_id.as_str().trim_start_matches('#')));
                        let needs_state = self
                            .fn_state_needed
                            .get(fn_id.as_str())
                            .copied()
                            .unwrap_or(false);
                        let mut parts = Vec::new();
                        if needs_state {
                            parts.push("&state".to_string());
                        }
                        if self.ctx_fns.contains(fn_id.as_str()) {
                            parts.push("&ctx".to_string());
                        }
                        for (idx, p) in fn_node.params.iter().enumerate() {
                            let pty = RType::from_aion(&p.ty, &self.model_names);
                            let ac = if let Some(a) = args.get(idx) {
                                self.emit_expr(
                                    a,
                                    locals,
                                    in_fields,
                                    Some(&pty),
                                    ctx_ident,
                                    in_fn,
                                    borrowed_locals,
                                )?
                            } else {
                                "Default::default()".to_string()
                            };
                            parts.push(ac);
                        }
                        let await_suffix = if self.async_fns.contains(fn_id.as_str()) {
                            ".await"
                        } else {
                            ""
                        };
                        return Ok(format!("{fname}({}){await_suffix}", parts.join(", ")));
                    }
                }
                // 3. Built-in `aion/std` functions
                if let ExprKind::Ident(fname) = &callee.kind {
                    return self.emit_std_call(
                        fname,
                        args,
                        locals,
                        in_fields,
                        ctx_ident,
                        in_fn,
                        borrowed_locals,
                    );
                }
                Err(format!("unsupported call in `aion build server` at line {}", expr.span.line))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_ctx_call(
        &self,
        method: &str,
        args: &[Expr],
        locals: &HashMap<String, RType>,
        in_fields: &HashMap<String, RType>,
        ctx_ident: &str,
        in_fn: bool,
        borrowed_locals: &HashSet<String>,
    ) -> Result<String, String> {
        match method {
            "hdr" | "param" | "query" | "get" | "form_field" | "file_bytes" | "file_name"
            | "file_content_type" | "has_file" => {
                let a0 = if let Some(a) = args.first() {
                    self.emit_str_ref(a, locals, in_fields, ctx_ident, in_fn, borrowed_locals)?
                } else {
                    "\"\"".to_string()
                };
                Ok(format!("ctx.{method}({a0})"))
            }
            "set" => {
                let a0 = if let Some(a) = args.first() {
                    self.emit_expr(
                        a,
                        locals,
                        in_fields,
                        Some(&RType::Str),
                        ctx_ident,
                        in_fn,
                        borrowed_locals,
                    )?
                } else {
                    "String::new()".to_string()
                };
                let a1 = if let Some(a) = args.get(1) {
                    self.emit_expr(
                        a,
                        locals,
                        in_fields,
                        Some(&RType::Str),
                        ctx_ident,
                        in_fn,
                        borrowed_locals,
                    )?
                } else {
                    "String::new()".to_string()
                };
                Ok(format!("ctx.set({a0}, {a1})"))
            }
            "raw_body" => Ok("ctx.raw_body.to_vec()".to_string()),
            "raw_body_str" => Ok("String::from_utf8_lossy(&ctx.raw_body).into_owned()".to_string()),
            "is_cancelled" => Ok("false".to_string()),
            other => Err(format!("unsupported ctx.{other} in `aion build server`")),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_ext_call(
        &self,
        mod_id: &str,
        func: &str,
        args: &[Expr],
        locals: &HashMap<String, RType>,
        in_fields: &HashMap<String, RType>,
        ctx_ident: &str,
        in_fn: bool,
        borrowed_locals: &HashSet<String>,
    ) -> Result<String, String> {
        if let Some(rp) = self.rust_plugins.get(mod_id) {
            let sig = rp.manifest.fns.get(func);
            let mut emitted = Vec::new();
            for (idx, a) in args.iter().enumerate() {
                let exp = sig
                    .and_then(|s| s.args.get(idx))
                    .and_then(|arg| AionType::parse(&arg.t).ok())
                    .map(|t| RType::from_aion(&t, &self.model_names));
                emitted.push(self.emit_expr(
                    a,
                    locals,
                    in_fields,
                    exp.as_ref(),
                    ctx_ident,
                    in_fn,
                    borrowed_locals,
                )?);
            }
            if let Some(s) = sig {
                for missing in s.args.iter().skip(args.len()) {
                    if missing.opt {
                        emitted.push("Default::default()".to_string());
                    }
                }
            }
            let await_suffix = if sig.map(|s| s.is_async).unwrap_or(false) {
                ".await"
            } else {
                ""
            };
            return Ok(format!(
                "{}::{}({}){}",
                rp.mod_name,
                rust_ident(func),
                emitted.join(", "),
                await_suffix
            ));
        }
        match (mod_id, func) {
            ("aion/crypto", _) | ("aion/fs", _) => {
                let mut sargs = Vec::new();
                for a in args {
                    sargs.push(self.emit_str_ref(
                        a,
                        locals,
                        in_fields,
                        ctx_ident,
                        in_fn,
                        borrowed_locals,
                    )?);
                }
                match (mod_id, func) {
                    ("aion/crypto", "hmac_sha256_hex") => {
                        Ok(format!("aion_crypto_hmac_hex({}, {})", sargs[0], sargs[1]))
                    }
                    ("aion/crypto", "assert_hmac_sha256") => Ok(format!(
                        "aion_crypto_assert_hmac({}, {}, {}, {})",
                        sargs[0], sargs[1], sargs[2], sargs[3]
                    )),
                    ("aion/crypto", "verify_hmac_sha256") => Ok(format!(
                        "aion_crypto_verify_hmac({}, {}, {}, {})",
                        sargs[0], sargs[1], sargs[2], sargs[3]
                    )),
                    ("aion/crypto", "sha256_hex") => {
                        Ok(format!("aion_crypto_sha256_hex({})", sargs[0]))
                    }
                    ("aion/fs", "exists") => Ok(format!("aion_fs_exists({})", sargs[0])),
                    ("aion/fs", "read_text") => {
                        Ok(format!("aion_fs_read_text(&state.fs_lock, {})", sargs[0]))
                    }
                    ("aion/fs", "write_text") => Ok(format!(
                        "aion_fs_write_text(&state.fs_lock, {}, {})",
                        sargs[0], sargs[1]
                    )),
                    ("aion/fs", "append_line") => Ok(format!(
                        "aion_fs_append_line(&state.fs_lock, {}, {})",
                        sargs[0], sargs[1]
                    )),
                    _ => Err(format!(
                        "unsupported `#EXT` call `{mod_id}.{func}` in `aion build server`"
                    )),
                }
            }
            ("aion/http", "get" | "delete") => {
                let url = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let hdrs = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Value), ctx_ident, in_fn, borrowed_locals)?;
                let tmo = self.emit_expr(&args[2], locals, in_fields, Some(&RType::I32), ctx_ident, in_fn, borrowed_locals)?;
                let method = func.to_ascii_uppercase();
                Ok(format!(
                    "aion_http_send(&state.http_client, {method:?}, {url}, &{hdrs}, None, {tmo}).await"
                ))
            }
            ("aion/http", "post" | "put" | "patch") => {
                let url = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let hdrs = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Value), ctx_ident, in_fn, borrowed_locals)?;
                let body = self.emit_expr(&args[2], locals, in_fields, Some(&RType::Value), ctx_ident, in_fn, borrowed_locals)?;
                let tmo = self.emit_expr(&args[3], locals, in_fields, Some(&RType::I32), ctx_ident, in_fn, borrowed_locals)?;
                let method = func.to_ascii_uppercase();
                Ok(format!(
                    "aion_http_send(&state.http_client, {method:?}, {url}, &{hdrs}, Some(serde_json::json!({body})), {tmo}).await"
                ))
            }
            ("aion/sqlite", "open") => {
                let p = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("aion_sqlite_open(&state.sqlite, {p})"))
            }
            ("aion/sqlite", "exec") => {
                let sql = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let params = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Value), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!(
                    "aion_sqlite_exec(&state.sqlite, {sql}, &serde_json::json!({params}))"
                ))
            }
            ("aion/sqlite", "query") => {
                let sql = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let params = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Value), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!(
                    "aion_sqlite_query(&state.sqlite, {sql}, &serde_json::json!({params}))"
                ))
            }
            ("aion/sqlite", "query_one") => {
                let sql = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let params = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Value), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!(
                    "aion_sqlite_query_one(&state.sqlite, {sql}, &serde_json::json!({params}))"
                ))
            }
            ("aion/sqlite", "tx_begin") => Ok("aion_sqlite_tx(&state.sqlite, \"BEGIN\")".to_string()),
            ("aion/sqlite", "tx_commit") => Ok("aion_sqlite_tx(&state.sqlite, \"COMMIT\")".to_string()),
            ("aion/sqlite", "tx_rollback") => Ok("aion_sqlite_tx(&state.sqlite, \"ROLLBACK\")".to_string()),
            _ => Err(format!(
                "unsupported `#EXT` call `{mod_id}.{func}` in `aion build server`"
            )),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_std_call(
        &self,
        fname: &str,
        args: &[Expr],
        locals: &HashMap<String, RType>,
        in_fields: &HashMap<String, RType>,
        ctx_ident: &str,
        in_fn: bool,
        borrowed_locals: &HashSet<String>,
    ) -> Result<String, String> {
        match fname {
            "TRIM" => {
                let a = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("({a}).trim().to_string()"))
            }
            "UPPER" => {
                let a = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("({a}).to_uppercase()"))
            }
            "LOWER" => {
                let a = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("({a}).to_lowercase()"))
            }
            "LEN" | "COUNT" => {
                let ty = self.infer_expr_type(&args[0], locals, in_fields);
                if ty == RType::Str {
                    let a = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                    return Ok(format!("(({a}).len() as i32)"));
                }
                if matches!(ty, RType::List(_)) {
                    if let ExprKind::Ident(n) = &args[0].kind {
                        return Ok(format!("({}.len() as i32)", rust_ident(n)));
                    }
                    if let ExprKind::Member { object, field } = &args[0].kind {
                        if let ExprKind::Ident(ns) = &object.kind {
                            if ns == "in" {
                                return Ok(format!("(input.{}.len() as i32)", rust_ident(field)));
                            }
                        }
                    }
                }
                let a = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                if ty == RType::Value {
                    Ok(format!("aion_val_len(&{a})"))
                } else {
                    Ok(format!("({a}.len() as i32)"))
                }
            }
            "CONTAINS" => {
                let hty = self.infer_expr_type(&args[0], locals, in_fields);
                let n = self.emit_str_ref(&args[1], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                if hty == RType::Value {
                    let h = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                    Ok(format!("aion_val_contains(&{h}, {n})"))
                } else if hty == RType::Str {
                    let h = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                    Ok(format!("({h}).contains({n})"))
                } else {
                    let h = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                    Ok(format!("{h}.contains({n})"))
                }
            }
            "SPLIT" => {
                let s = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let sep = self.emit_str_ref(&args[1], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("({s}).split({sep}).map(|p| p.to_string()).collect::<Vec<String>>()"))
            }
            "JOIN" => {
                let list = if let ExprKind::Ident(n) = &args[0].kind {
                    if matches!(locals.get(n), Some(RType::List(_))) {
                        rust_ident(n)
                    } else {
                        self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?
                    }
                } else {
                    self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?
                };
                let sep = self.emit_str_ref(&args[1], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{list}.join({sep})"))
            }
            "REPLACE" => {
                let s = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let from = self.emit_str_ref(&args[1], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let to = self.emit_str_ref(&args[2], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("({s}).replace({from}, {to})"))
            }
            "ROUND" => {
                let n = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                let dec = if let Some(d) = args.get(1) {
                    self.emit_expr(d, locals, in_fields, Some(&RType::I32), ctx_ident, in_fn, borrowed_locals)?
                } else {
                    "0_i32".to_string()
                };
                Ok(format!("aion_round({n}, {dec})"))
            }
            "REGEX_MATCH" => {
                let txt = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                if let ExprKind::Str(pat) = &args[1].kind {
                    if let Some(re_fn) = self.regex_literals.get(pat) {
                        return Ok(format!("{re_fn}().is_match({txt})"));
                    }
                }
                let pat = self.emit_str_ref(&args[1], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("regex::Regex::new({pat}).map(|r| r.is_match({txt})).unwrap_or(false)"))
            }
            "REGEX_REPLACE" => {
                let txt = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let rep = self.emit_str_ref(&args[2], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                if let ExprKind::Str(pat) = &args[1].kind {
                    if let Some(re_fn) = self.regex_literals.get(pat) {
                        return Ok(format!("{re_fn}().replace_all({txt}, {rep}).into_owned()"));
                    }
                }
                let pat = self.emit_str_ref(&args[1], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("regex::Regex::new({pat}).map(|r| r.replace_all({txt}, {rep}).into_owned()).unwrap_or_else(|_| ({txt}).to_string())"))
            }
            "REGEX_FIND" => {
                let txt = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                if let ExprKind::Str(pat) = &args[1].kind {
                    if let Some(re_fn) = self.regex_literals.get(pat) {
                        return Ok(format!(
                            "{re_fn}().find_iter({txt}).map(|m| m.as_str().to_string()).collect::<Vec<String>>()"
                        ));
                    }
                }
                let pat = self.emit_str_ref(&args[1], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!(
                    "regex::Regex::new({pat}).map(|r| r.find_iter({txt}).map(|m| m.as_str().to_string()).collect::<Vec<String>>()).unwrap_or_default()"
                ))
            }
            "LIST_PUSH" => {
                let list_ty = self.infer_expr_type(&args[0], locals, in_fields);
                let elem_exp = match &list_ty {
                    RType::List(inner) => Some(inner.as_ref()),
                    _ => None,
                };
                let list = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                let elem = self.emit_expr(&args[1], locals, in_fields, elem_exp, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{{ let mut __v = {list}; __v.push({elem}); __v }}"))
            }
            "NOW" => Ok(
                "std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)".to_string(),
            ),
            "TO_STR" => {
                let ty = self.infer_expr_type(&args[0], locals, in_fields);
                let a = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                if ty == RType::Value {
                    Ok(format!("aion_val_to_str(&{a})"))
                } else {
                    Ok(format!("format!(\"{{}}\", {a})"))
                }
            }
            "TO_INT" => {
                let ty = self.infer_expr_type(&args[0], locals, in_fields);
                let a = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                match ty {
                    RType::I32 | RType::F64 => Ok(format!("({a} as i32)")),
                    RType::Str => Ok(format!("({a}.trim().parse::<f64>().unwrap_or(0.0).trunc() as i32)")),
                    RType::Value => Ok(format!("aion_val_as_i32(&{a})")),
                    _ => Ok(format!("aion_val_as_i32(&serde_json::json!({a}))")),
                }
            }
            "TO_FLOAT" => {
                let ty = self.infer_expr_type(&args[0], locals, in_fields);
                let a = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                match ty {
                    RType::I32 | RType::F64 => Ok(format!("({a} as f64)")),
                    RType::Str => Ok(format!("{a}.trim().parse::<f64>().unwrap_or(0.0)")),
                    RType::Value => Ok(format!("aion_val_as_f64(&{a})")),
                    _ => Ok(format!("aion_val_as_f64(&serde_json::json!({a}))")),
                }
            }
            "ABS" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.abs()"))
            }
            "FLOOR" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.floor()"))
            }
            "CEIL" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.ceil()"))
            }
            "MIN" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                let b = self.emit_expr(&args[1], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.min({b})"))
            }
            "MAX" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                let b = self.emit_expr(&args[1], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.max({b})"))
            }
            "CLAMP" => {
                let v = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                let lo = self.emit_expr(&args[1], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                let hi = self.emit_expr(&args[2], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{v}.clamp({lo}, {hi})"))
            }
            "SQRT" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.sqrt()"))
            }
            "POW" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                let b = self.emit_expr(&args[1], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.powf({b})"))
            }
            "HYPOT" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                let b = self.emit_expr(&args[1], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.hypot({b})"))
            }
            "SIN" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.sin()"))
            }
            "COS" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.cos()"))
            }
            "TAN" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.tan()"))
            }
            "ASIN" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.asin()"))
            }
            "ACOS" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.acos()"))
            }
            "ATAN" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.atan()"))
            }
            "ATAN2" => {
                let y = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                let x = self.emit_expr(&args[1], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{y}.atan2({x})"))
            }
            "LN" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.ln()"))
            }
            "LOG10" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.log10()"))
            }
            "EXP" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.exp()"))
            }
            "LERP" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                let b = self.emit_expr(&args[1], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                let t = self.emit_expr(&args[2], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("({a} + ({b} - {a}) * {t})"))
            }
            "SIGN" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("({{ let __x = {a}; if __x > 0.0 {{ 1.0_f64 }} else if __x < 0.0 {{ -1.0_f64 }} else {{ 0.0_f64 }} }})"))
            }
            "RAD" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.to_radians()"))
            }
            "DEG" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{a}.to_degrees()"))
            }
            "PI" => Ok("std::f64::consts::PI".to_string()),
            "AVG" => {
                let list_code = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                if let Some(fld_arg) = args.get(1) {
                    let fld_code = self.emit_expr(fld_arg, locals, in_fields, Some(&RType::Str), ctx_ident, in_fn, borrowed_locals)?;
                    Ok(format!("({{ let __arr = serde_json::json!({list_code}); let __f = {fld_code}; if let Some(__xs) = __arr.as_array() {{ if __xs.is_empty() {{ 0.0_f64 }} else {{ __xs.iter().map(|it| it.get(&__f).map(aion_val_as_f64).unwrap_or(0.0)).sum::<f64>() / (__xs.len() as f64) }} }} else {{ 0.0_f64 }} }})"))
                } else {
                    Ok(format!("({{ let __arr = serde_json::json!({list_code}); if let Some(__xs) = __arr.as_array() {{ if __xs.is_empty() {{ 0.0_f64 }} else {{ __xs.iter().map(aion_val_as_f64).sum::<f64>() / (__xs.len() as f64) }} }} else {{ 0.0_f64 }} }})"))
                }
            }
            "STARTS_WITH" => {
                let s = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn, borrowed_locals)?;
                let p = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{s}.starts_with(&{p})"))
            }
            "ENDS_WITH" => {
                let s = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn, borrowed_locals)?;
                let p = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("{s}.ends_with(&{p})"))
            }
            "SUBSTR" => {
                let s = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn, borrowed_locals)?;
                let st = self.emit_expr(&args[1], locals, in_fields, Some(&RType::I32), ctx_ident, in_fn, borrowed_locals)?;
                if let Some(len_arg) = args.get(2) {
                    let ln = self.emit_expr(len_arg, locals, in_fields, Some(&RType::I32), ctx_ident, in_fn, borrowed_locals)?;
                    Ok(format!("({{ let __cs: Vec<char> = {s}.chars().collect(); let __t = __cs.len() as i64; let mut __st = {st} as i64; if __st < 0 {{ __st = (__t + __st).max(0); }} let __si = __st.min(__t) as usize; let __ei = (__si + ({ln}.max(0) as usize)).min(__cs.len()); __cs[__si..__ei].iter().collect::<String>() }})"))
                } else {
                    Ok(format!("({{ let __cs: Vec<char> = {s}.chars().collect(); let __t = __cs.len() as i64; let mut __st = {st} as i64; if __st < 0 {{ __st = (__t + __st).max(0); }} let __si = __st.min(__t) as usize; __cs[__si..].iter().collect::<String>() }})"))
                }
            }
            "PAD_LEFT" | "PAD_RIGHT" => {
                let s = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn, borrowed_locals)?;
                let w = self.emit_expr(&args[1], locals, in_fields, Some(&RType::I32), ctx_ident, in_fn, borrowed_locals)?;
                let ch = if let Some(ca) = args.get(2) {
                    self.emit_expr(ca, locals, in_fields, Some(&RType::Str), ctx_ident, in_fn, borrowed_locals)?
                } else {
                    "\" \".to_string()".to_string()
                };
                if fname == "PAD_LEFT" {
                    Ok(format!("({{ let __s = {s}; let __w = ({w}).max(0) as usize; let __c = {ch}.chars().next().unwrap_or(' '); let __l = __s.chars().count(); if __l >= __w {{ __s }} else {{ format!(\"{{}}{{}}\", std::iter::repeat_n(__c, __w - __l).collect::<String>(), __s) }} }})"))
                } else {
                    Ok(format!("({{ let __s = {s}; let __w = ({w}).max(0) as usize; let __c = {ch}.chars().next().unwrap_or(' '); let __l = __s.chars().count(); if __l >= __w {{ __s }} else {{ format!(\"{{}}{{}}\", __s, std::iter::repeat_n(__c, __w - __l).collect::<String>()) }} }})"))
                }
            }
            "REVERSE" => {
                let l = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("({{ let mut __v = serde_json::json!({l}).as_array().cloned().unwrap_or_default(); __v.reverse(); __v }})"))
            }
            "KEYS" => {
                let m = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("({{ serde_json::json!({m}).as_object().map(|o| o.keys().cloned().collect::<Vec<String>>()).unwrap_or_default() }})"))
            }
            "MERGE" => {
                let a = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                let b = self.emit_expr(&args[1], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("({{ let mut __m = serde_json::json!({a}).as_object().cloned().unwrap_or_default(); if let Some(__b) = serde_json::json!({b}).as_object() {{ for (k, v) in __b {{ __m.insert(k.clone(), v.clone()); }} }} serde_json::Value::Object(__m) }})"))
            }
            "RAND" => Ok("((std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0) as f64) / 1_000_000_000.0_f64)".to_string()),
            "RAND_INT" => {
                let lo = self.emit_expr(&args[0], locals, in_fields, Some(&RType::I32), ctx_ident, in_fn, borrowed_locals)?;
                let hi = self.emit_expr(&args[1], locals, in_fields, Some(&RType::I32), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("({{ let __a = {lo}; let __b = {hi}; let (__lo, __hi) = if __a <= __b {{ (__a, __b) }} else {{ (__b, __a) }}; let __span = (__hi as i64 - __lo as i64 + 1).max(1) as u64; let __n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0); __lo + ((__n % __span) as i32) }})"))
            }
            "LOG" => {
                let msg = if let Some(m) = args.first() {
                    let mc = self.emit_expr(m, locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                    format!("serde_json::json!({mc})")
                } else {
                    "serde_json::Value::String(String::new())".to_string()
                };
                let lvl = if let Some(l) = args.get(1) {
                    self.emit_str_ref(l, locals, in_fields, ctx_ident, in_fn, borrowed_locals)?
                } else {
                    "\"INFO\"".to_string()
                };
                Ok(format!("aion_log(&{msg}, {lvl})"))
            }
            "SLEEP" => {
                let ms = if let Some(a) = args.first() {
                    self.emit_expr(a, locals, in_fields, Some(&RType::I32), ctx_ident, in_fn, borrowed_locals)?
                } else {
                    "0_i32".to_string()
                };
                Ok(format!("aion_sleep(&ctx.cancel, {ms}).await"))
            }
            "UID" => Ok("aion_uid()".to_string()),
            "JSON_PARSE" => {
                let raw = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!(
                    "serde_json::from_str::<serde_json::Value>({raw}).unwrap_or(serde_json::Value::Null)"
                ))
            }
            "JSON_STRINGIFY" => {
                let v = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("serde_json::to_string(&{v}).unwrap_or_default()"))
            }
            "MAP_GET" => {
                let m = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                let k = self.emit_str_ref(&args[1], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let def = if let Some(d) = args.get(2) {
                    let dc = self.emit_expr(d, locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                    format!("serde_json::json!({dc})")
                } else {
                    "serde_json::Value::Null".to_string()
                };
                Ok(format!("aion_map_get(&serde_json::json!({m}), {k}, {def})"))
            }
            "FMT_DATE" => {
                let v = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                let fmt = if let Some(f) = args.get(1) {
                    self.emit_str_ref(f, locals, in_fields, ctx_ident, in_fn, borrowed_locals)?
                } else {
                    "\"YYYY-MM-DD HH:mm\"".to_string()
                };
                Ok(format!("aion_fmt_date(&serde_json::json!({v}), {fmt})"))
            }
            "FILTER" => {
                let list = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                let field = self.emit_str_ref(&args[1], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let val = self.emit_str_ref(&args[2], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("aion_filter(&serde_json::json!({list}), {field}, {val})"))
            }
            "FILTER_CONTAINS" => {
                let list = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                let field = self.emit_str_ref(&args[1], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let q = self.emit_str_ref(&args[2], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("aion_filter_contains(&serde_json::json!({list}), {field}, {q})"))
            }
            "SORT_BY" => {
                let list = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn, borrowed_locals)?;
                let field = self.emit_str_ref(&args[1], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let dir = if let Some(d) = args.get(2) {
                    self.emit_str_ref(d, locals, in_fields, ctx_ident, in_fn, borrowed_locals)?
                } else {
                    "\"asc\"".to_string()
                };
                Ok(format!("aion_sort_by(&serde_json::json!({list}), {field}, {dir})"))
            }
            other => Err(format!("unsupported std function `{other}` in `aion build server`")),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_stmts(
        &self,
        stmts: &[Stmt],
        locals: &mut HashMap<String, RType>,
        in_fields: &HashMap<String, RType>,
        ret_ty: &RType,
        ctx_ident: &str,
        ret_mode: RetMode,
        borrowed_locals: &mut HashSet<String>,
        indent: usize,
        out: &mut String,
    ) -> Result<(), String> {
        let in_fn = ret_mode == RetMode::FnValue;
        let in_mw = ret_mode == RetMode::Middleware;
        let pad = " ".repeat(indent);
        for stmt in stmts {
            match stmt {
                Stmt::Let {
                    name,
                    mutable,
                    ty,
                    value,
                    fallback_err,
                    ..
                } => {
                    let inferred = if let Some(t) = ty {
                        RType::from_aion(t, &self.model_names)
                    } else {
                        self.infer_expr_type(value, locals, in_fields)
                    };
                    let val_code = self.emit_expr(
                        value,
                        locals,
                        in_fields,
                        Some(&inferred),
                        ctx_ident,
                        in_fn,
                        borrowed_locals,
                    )?;
                    let mut_kw = if *mutable { "mut " } else { "" };
                    let rname = rust_ident(name);
                    if let Some(err_act) = fallback_err {
                        let err_ret = self.emit_err_return(
                            err_act,
                            locals,
                            in_fields,
                            ctx_ident,
                            in_fn,
                            borrowed_locals,
                        )?;
                        out.push_str(&format!(
                            "{pad}let {mut_kw}{rname} = match {val_code} {{ Ok(__v) => __v, Err(_) => {err_ret} }};\n"
                        ));
                    } else {
                        out.push_str(&format!("{pad}let {mut_kw}{rname} = {val_code};\n"));
                    }
                    locals.insert(name.clone(), inferred);
                    borrowed_locals.remove(name);
                }
                Stmt::Assign { name, value, .. } => {
                    // Fast path: `xs = LIST_PUSH(xs, elem)` -> `xs.push(elem);`
                    if let ExprKind::Call { callee, args } = &value.kind {
                        if args.len() == 2 {
                            if let (ExprKind::Ident(fname), ExprKind::Ident(target)) =
                                (&callee.kind, &args[0].kind)
                            {
                                if fname == "LIST_PUSH" && target == name {
                                    let elem_exp = match locals.get(target) {
                                        Some(RType::List(inner)) => Some(inner.as_ref()),
                                        _ => None,
                                    };
                                    let elem_code = self.emit_expr(
                                        &args[1],
                                        locals,
                                        in_fields,
                                        elem_exp,
                                        ctx_ident,
                                        in_fn,
                                        borrowed_locals,
                                    )?;
                                    out.push_str(&format!(
                                        "{pad}{}.push({elem_code});\n",
                                        rust_ident(name)
                                    ));
                                    continue;
                                }
                            }
                        }
                    }
                    let expected = locals.get(name);
                    let val_code = self.emit_expr(
                        value,
                        locals,
                        in_fields,
                        expected,
                        ctx_ident,
                        in_fn,
                        borrowed_locals,
                    )?;
                    out.push_str(&format!("{pad}{} = {val_code};\n", rust_ident(name)));
                }
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                    ..
                } => {
                    let c = self.emit_expr(
                        cond,
                        locals,
                        in_fields,
                        Some(&RType::Bool),
                        ctx_ident,
                        in_fn,
                        borrowed_locals,
                    )?;
                    out.push_str(&format!("{pad}if {c} {{\n"));
                    let mut then_locals = locals.clone();
                    let mut then_borrowed = borrowed_locals.clone();
                    self.emit_stmts(
                        then_body,
                        &mut then_locals,
                        in_fields,
                        ret_ty,
                        ctx_ident,
                        ret_mode,
                        &mut then_borrowed,
                        indent + 4,
                        out,
                    )?;
                    if let Some(eb) = else_body {
                        out.push_str(&format!("{pad}}} else {{\n"));
                        let mut else_locals = locals.clone();
                        let mut else_borrowed = borrowed_locals.clone();
                        self.emit_stmts(
                            eb,
                            &mut else_locals,
                            in_fields,
                            ret_ty,
                            ctx_ident,
                            ret_mode,
                            &mut else_borrowed,
                            indent + 4,
                            out,
                        )?;
                    }
                    out.push_str(&format!("{pad}}}\n"));
                }
                Stmt::For {
                    item,
                    index,
                    iter,
                    body,
                    ..
                } => {
                    let iter_ty = self.infer_expr_type(iter, locals, in_fields);
                    let elem_ty = match &iter_ty {
                        RType::List(inner) => (**inner).clone(),
                        _ => RType::Value,
                    };
                    let borrow_in_list = match &iter.kind {
                        ExprKind::Member { object, field } => {
                            matches!(&object.kind, ExprKind::Ident(ns) if ns == "in")
                                && matches!(in_fields.get(field), Some(RType::List(_)))
                        }
                        _ => false,
                    };
                    let (iter_code, is_borrowed_item) = if borrow_in_list {
                        if let ExprKind::Member { field, .. } = &iter.kind {
                            (format!("&input.{}", rust_ident(field)), true)
                        } else {
                            unreachable!()
                        }
                    } else {
                        let raw_iter_code = self.emit_expr(
                            iter,
                            locals,
                            in_fields,
                            None,
                            ctx_ident,
                            in_fn,
                            borrowed_locals,
                        )?;
                        if iter_ty == RType::Value {
                            (format!("aion_iter_values(&({raw_iter_code}))"), false)
                        } else {
                            (raw_iter_code, false)
                        }
                    };
                    let ritem = rust_ident(item);
                    let mut loop_locals = locals.clone();
                    loop_locals.insert(item.clone(), elem_ty);
                    let mut loop_borrowed = borrowed_locals.clone();
                    if is_borrowed_item {
                        loop_borrowed.insert(item.clone());
                    } else {
                        loop_borrowed.remove(item);
                    }
                    if let Some(idx_name) = index {
                        let ridx = rust_ident(idx_name);
                        loop_locals.insert(idx_name.clone(), RType::I32);
                        loop_borrowed.remove(idx_name);
                        out.push_str(&format!(
                            "{pad}for ({ridx}_usize, {ritem}) in ({iter_code}).into_iter().enumerate() {{\n"
                        ));
                        out.push_str(&format!("{pad}    let {ridx} = {ridx}_usize as i32;\n"));
                    } else {
                        out.push_str(&format!("{pad}for {ritem} in {iter_code} {{\n"));
                    }
                    self.emit_stmts(
                        body,
                        &mut loop_locals,
                        in_fields,
                        ret_ty,
                        ctx_ident,
                        ret_mode,
                        &mut loop_borrowed,
                        indent + 4,
                        out,
                    )?;
                    out.push_str(&format!("{pad}}}\n"));
                }
                Stmt::Break { .. } => out.push_str(&format!("{pad}break;\n")),
                Stmt::Continue { .. } => out.push_str(&format!("{pad}continue;\n")),
                Stmt::Expr {
                    expr,
                    fallback_err,
                    flow,
                    ..
                } => match flow {
                    Some(FlowControl::Err(err_act)) => {
                        let err_ret = self.emit_err_return(
                            err_act,
                            locals,
                            in_fields,
                            ctx_ident,
                            in_fn,
                            borrowed_locals,
                        )?;
                        out.push_str(&format!("{pad}{err_ret};\n"));
                    }
                    Some(FlowControl::Next) => {
                        if !matches!(expr.kind, ExprKind::Null) {
                            let ec = self.emit_expr(
                                expr,
                                locals,
                                in_fields,
                                None,
                                ctx_ident,
                                in_fn,
                                borrowed_locals,
                            )?;
                            if let Some(err_act) = fallback_err {
                                let err_ret = self.emit_err_return(
                                    err_act,
                                    locals,
                                    in_fields,
                                    ctx_ident,
                                    in_fn,
                                    borrowed_locals,
                                )?;
                                out.push_str(&format!(
                                    "{pad}if ({ec}).is_err() {{ {err_ret}; }}\n"
                                ));
                            } else {
                                out.push_str(&format!("{pad}{ec};\n"));
                            }
                        }
                        if in_mw {
                            out.push_str(&format!("{pad}return Ok(());\n"));
                        }
                    }
                    Some(FlowControl::Ret) => {
                        let ec = self.emit_expr(
                            expr,
                            locals,
                            in_fields,
                            Some(ret_ty),
                            ctx_ident,
                            in_fn,
                            borrowed_locals,
                        )?;
                        match ret_mode {
                            RetMode::FnValue => {
                                out.push_str(&format!("{pad}return {ec};\n"));
                            }
                            RetMode::ApiResponse => {
                                out.push_str(&format!(
                                    "{pad}return Ok(axum::Json({ec}).into_response());\n"
                                ));
                            }
                            RetMode::JsonValue => {
                                out.push_str(&format!(
                                    "{pad}return Ok(serde_json::json!({ec}));\n"
                                ));
                            }
                            RetMode::Middleware => {
                                out.push_str(&format!("{pad}return Ok(());\n"));
                            }
                        }
                    }
                    None => {
                        let ec = self.emit_expr(
                            expr,
                            locals,
                            in_fields,
                            None,
                            ctx_ident,
                            in_fn,
                            borrowed_locals,
                        )?;
                        if let Some(err_act) = fallback_err {
                            let err_ret = self.emit_err_return(
                                err_act,
                                locals,
                                in_fields,
                                ctx_ident,
                                in_fn,
                                borrowed_locals,
                            )?;
                            out.push_str(&format!(
                                "{pad}if ({ec}).is_err() {{ {err_ret}; }}\n"
                            ));
                        } else {
                            out.push_str(&format!("{pad}let _ = {ec};\n"));
                        }
                    }
                },
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_err_return(
        &self,
        err_act: &ErrAction,
        locals: &HashMap<String, RType>,
        in_fields: &HashMap<String, RType>,
        ctx_ident: &str,
        in_fn: bool,
        borrowed_locals: &HashSet<String>,
    ) -> Result<String, String> {
        let msg = self.emit_expr(
            &err_act.message,
            locals,
            in_fields,
            Some(&RType::Str),
            ctx_ident,
            in_fn,
            borrowed_locals,
        )?;
        let status = err_act.status.clamp(100, 599) as u16;
        if in_fn {
            Ok(format!("panic!(\"ERR({status}, {{}})\", {msg})"))
        } else {
            Ok(format!("return Err(aion_err({status}, {msg}))"))
        }
    }
}

fn collect_regex_in_stmts(stmts: &[Stmt], pats: &mut BTreeSet<String>, uses_regex: &mut bool) {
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

fn scan_fn_effects_in_stmts(
    stmts: &[Stmt],
    ext_aliases: &HashMap<String, String>,
    rust_plugins: &HashMap<String, ResolvedRustPlugin>,
    async_fns: &BTreeSet<String>,
    ctx_fns: &BTreeSet<String>,
    is_async: &mut bool,
    needs_ctx: &mut bool,
) {
    for s in stmts {
        match s {
            Stmt::Let { value, .. } | Stmt::Assign { value, .. } => {
                scan_fn_effects_in_expr(
                    value,
                    ext_aliases,
                    rust_plugins,
                    async_fns,
                    ctx_fns,
                    is_async,
                    needs_ctx,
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
                    is_async,
                    needs_ctx,
                );
                scan_fn_effects_in_stmts(
                    then_body,
                    ext_aliases,
                    rust_plugins,
                    async_fns,
                    ctx_fns,
                    is_async,
                    needs_ctx,
                );
                if let Some(eb) = else_body {
                    scan_fn_effects_in_stmts(
                        eb,
                        ext_aliases,
                        rust_plugins,
                        async_fns,
                        ctx_fns,
                        is_async,
                        needs_ctx,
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
                    is_async,
                    needs_ctx,
                );
                scan_fn_effects_in_stmts(
                    body,
                    ext_aliases,
                    rust_plugins,
                    async_fns,
                    ctx_fns,
                    is_async,
                    needs_ctx,
                );
            }
            Stmt::Expr { expr, .. } => scan_fn_effects_in_expr(
                expr,
                ext_aliases,
                rust_plugins,
                async_fns,
                ctx_fns,
                is_async,
                needs_ctx,
            ),
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }
}

fn scan_fn_effects_in_expr(
    expr: &Expr,
    ext_aliases: &HashMap<String, String>,
    rust_plugins: &HashMap<String, ResolvedRustPlugin>,
    async_fns: &BTreeSet<String>,
    ctx_fns: &BTreeSet<String>,
    is_async: &mut bool,
    needs_ctx: &mut bool,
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
                is_async,
                needs_ctx,
            );
            for a in args {
                scan_fn_effects_in_expr(
                    a,
                    ext_aliases,
                    rust_plugins,
                    async_fns,
                    ctx_fns,
                    is_async,
                    needs_ctx,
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
                is_async,
                needs_ctx,
            );
        }
        ExprKind::Binary { left, right, .. } => {
            scan_fn_effects_in_expr(
                left,
                ext_aliases,
                rust_plugins,
                async_fns,
                ctx_fns,
                is_async,
                needs_ctx,
            );
            scan_fn_effects_in_expr(
                right,
                ext_aliases,
                rust_plugins,
                async_fns,
                ctx_fns,
                is_async,
                needs_ctx,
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
                is_async,
                needs_ctx,
            );
            scan_fn_effects_in_expr(
                then_expr,
                ext_aliases,
                rust_plugins,
                async_fns,
                ctx_fns,
                is_async,
                needs_ctx,
            );
            scan_fn_effects_in_expr(
                else_expr,
                ext_aliases,
                rust_plugins,
                async_fns,
                ctx_fns,
                is_async,
                needs_ctx,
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
                    is_async,
                    needs_ctx,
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
                    is_async,
                    needs_ctx,
                );
            }
        }
        _ => {}
    }
}

fn collect_regex_in_expr(expr: &Expr, pats: &mut BTreeSet<String>, uses_regex: &mut bool) {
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

fn sanitize_ident(raw: &str) -> String {
    let mut s: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if s.is_empty() || s.chars().next().unwrap().is_ascii_digit() {
        s.insert(0, '_');
    }
    s
}

fn sanitize_pascal(raw: &str) -> String {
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

fn rust_ident(raw: &str) -> String {
    match raw {
        "type" | "match" | "in" | "ref" | "mod" | "fn" | "let" | "mut" | "loop" | "move"
        | "pub" | "use" | "where" | "async" | "await" | "self" | "Self" | "super" | "crate" => {
            format!("r#{raw}")
        }
        _ => sanitize_ident(raw),
    }
}

fn normalize_axum_path(path: &str) -> String {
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

fn extract_port(program: &Program) -> u16 {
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

struct SrvLimits {
    max_body: usize,
    timeout_ms: u64,
    cors: Option<String>,
    cors_env: Option<String>,
    cors_credentials: bool,
    cors_headers: Option<String>,
    rate_limit: Option<u32>,
    rate_window_ms: u64,
}

fn extract_srv_limits(program: &Program) -> SrvLimits {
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

fn generate_cargo_dependencies(ctx: &CodegenCtx<'_>) -> String {
    let mut deps = String::from(
        r#"axum = "0.8"
tokio = { version = "1", features = ["macros", "rt-multi-thread", "net", "time"] }
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"
"#,
    );
    if ctx.uses_crypto {
        deps.push_str(
            r#"hmac = "0.12"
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

fn generate_cargo_toml(pkg_name: &str, ctx: &CodegenCtx<'_>) -> String {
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

struct GeneratedServerBundle {
    cargo_toml: String,
    dependencies_toml: String,
    main_rs: String,
    routes: usize,
    jobs: usize,
    tasks: usize,
    extra_files: Vec<(String, String)>, // (relative path under src/, contents)
}

fn job_prop_str(job: &JobNode, key: &str) -> Option<String> {
    job.props.iter().find(|p| p.key == key).and_then(|p| match &p.value {
        PropValue::Str(s) | PropValue::Ident(s) => Some(s.clone()),
        _ => None,
    })
}

fn task_prop_str(task: &TaskNode, key: &str) -> Option<String> {
    task.props.iter().find(|p| p.key == key).and_then(|p| match &p.value {
        PropValue::Str(s) | PropValue::Ident(s) => Some(s.clone()),
        _ => None,
    })
}

pub fn generate_server_rust_source(program: &Program) -> Result<(String, String, usize), String> {
    let b = generate_server_bundle(program, None)?;
    Ok((b.cargo_toml, b.main_rs, b.routes))
}

/// Generates a reusable `embedded_server.rs` module exposing `pub fn start_embedded_server() -> u16`
/// bound strictly to `127.0.0.1:0` with desktop WebView CORS support.
pub fn generate_embedded_server_module(
    program: &Program,
    extra_ext_dir: Option<&PathBuf>,
) -> Result<EmbeddedServerBundle, String> {
    let b = generate_server_core(program, extra_ext_dir, true)?;
    Ok(EmbeddedServerBundle {
        dependencies_toml: b.dependencies_toml,
        module_rs: b.main_rs,
        routes: b.routes,
        extra_files: b.extra_files,
    })
}

fn generate_server_bundle(
    program: &Program,
    extra_ext_dir: Option<&PathBuf>,
) -> Result<GeneratedServerBundle, String> {
    generate_server_core(program, extra_ext_dir, false)
}

fn generate_server_core(
    program: &Program,
    extra_ext_dir: Option<&PathBuf>,
    embedded: bool,
) -> Result<GeneratedServerBundle, String> {
    let ctx = CodegenCtx::new(program, extra_ext_dir)?;
    let port = extract_port(program);
    let srv_limits = extract_srv_limits(program);
    let max_body = srv_limits.max_body;
    let timeout_ms = srv_limits.timeout_ms;

    let remote_srvs: BTreeSet<NodeId> = program
        .nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Srv(srv) if srv.protocol.eq_ignore_ascii_case("REMOTE") => Some(n.id.clone()),
            _ => None,
        })
        .collect();

    let mut apis: Vec<(&NodeId, &ApiNode)> = Vec::new();
    let mut jobs: Vec<(&NodeId, &JobNode)> = Vec::new();
    let mut tasks: Vec<(&NodeId, &TaskNode)> = Vec::new();
    for node in &program.nodes {
        match &node.kind {
            NodeKind::Api(api) if !remote_srvs.contains(&api.srv_ref) => {
                apis.push((&node.id, api));
            }
            NodeKind::Job(job) => {
                jobs.push((&node.id, job));
            }
            NodeKind::Task(task) if task.kind.eq_ignore_ascii_case("CLI") => {
                tasks.push((&node.id, task));
            }
            _ => {}
        }
    }
    if apis.is_empty() && jobs.is_empty() && tasks.is_empty() {
        return Err(
            "program has no local `#API`, `#JOB`, or `#TASK` nodes to compile into a server"
                .to_string(),
        );
    }

    let mut src = String::with_capacity(8192);
    src.push_str("// DO NOT EDIT THIS FILE — AUTO-GENERATED BY AION.\n// Changes here will be overwritten on the next `aion build server`.\n// Fix your `.aion` source instead (or the AION generator in `crates/aion-cli/src/server_build.rs` if it is a runtime bug).\n#![allow(warnings)]\n");
    let mut extra_files: Vec<(String, String)> = Vec::new();
    for rp in ctx.rust_plugins.values() {
        let mut combined = String::new();
        for rel in &rp.spec.sources {
            let full = rp.plugin_dir.join(rel);
            let content = fs::read_to_string(&full).map_err(|e| {
                format!(
                    "failed to read native rust `#EXT` source {}: {e}",
                    full.display()
                )
            })?;
            combined.push_str(&format!("// source: {rel}\n"));
            combined.push_str(&content);
            combined.push('\n');
        }
        src.push_str(&format!("mod {};\n", rp.mod_name));
        extra_files.push((format!("{}.rs", rp.mod_name), combined));
    }
    src.push_str(
        "use axum::{\n    body::Bytes,\n    extract::{DefaultBodyLimit, Path, Query, Request, State},\n    http::{header, HeaderMap, HeaderValue, Method, StatusCode},\n    middleware::{self, Next},\n    response::{IntoResponse, Response},\n    routing::{delete, get, patch, post, put},\n    Json, Router,\n};\n",
    );
    src.push_str("use serde::{Deserialize, Serialize};\n");
    src.push_str("use std::collections::HashMap;\n");
    src.push_str("use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};\n");
    src.push_str("use std::sync::Arc;\n");
    if ctx.uses_fs || ctx.uses_sqlite || !jobs.is_empty() {
        src.push_str("use std::sync::Mutex;\n");
    }
    if ctx.uses_fs {
        src.push_str("use std::fs::{self, OpenOptions};\n");
        src.push_str("use std::io::Write;\n");
        src.push_str("use std::path::Path as FsPath;\n");
    }
    if ctx.uses_regex {
        src.push_str("use std::sync::OnceLock;\n");
    }
    if ctx.uses_crypto {
        src.push_str("use hmac::{Hmac, Mac};\n");
        src.push_str("use sha2::{Digest, Sha256};\n");
        src.push_str("use subtle::ConstantTimeEq;\n");
    }
    src.push('\n');

    // AppCfg & AppState
    src.push_str("#[derive(Clone, Default)]\nstruct AppCfg {\n");
    for v in &ctx.cfg_vars {
        src.push_str(&format!("    {}: String,\n", rust_ident(v)));
    }
    src.push_str("}\n\n#[derive(Clone)]\nstruct AppState {\n    cfg: Arc<AppCfg>,\n");
    if ctx.uses_fs {
        src.push_str("    fs_lock: Arc<Mutex<()>>,\n");
    }
    if ctx.uses_http {
        src.push_str("    http_client: reqwest::Client,\n");
    }
    if ctx.uses_sqlite {
        src.push_str("    sqlite: Arc<Mutex<Option<rusqlite::Connection>>>,\n");
    }
    src.push_str("}\n\n");

    // AionCtx & Error/std helpers
    src.push_str(
        r#"struct AionCtx {
    headers: HeaderMap,
    params: HashMap<String, String>,
    query: HashMap<String, String>,
    raw_body: Bytes,
    vars: HashMap<String, String>,
    cancel: Arc<AtomicBool>,
}

impl AionCtx {
    fn hdr(&self, name: &str) -> String {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    }
    fn param(&self, name: &str) -> String {
        self.params.get(name).cloned().unwrap_or_default()
    }
    fn query(&self, name: &str) -> String {
        self.query.get(name).cloned().unwrap_or_default()
    }
    fn get(&self, key: &str) -> String {
        self.vars.get(key).cloned().unwrap_or_default()
    }
    fn set(&mut self, key: String, val: String) {
        self.vars.insert(key, val);
    }
    fn parse_multipart(&self) -> (HashMap<String, String>, HashMap<String, (String, String, Vec<u8>)>) {
        let mut fields = HashMap::new();
        let mut files = HashMap::new();
        let ct = self.hdr("content-type");
        if !ct.to_ascii_lowercase().starts_with("multipart/form-data") {
            return (fields, files);
        }
        let boundary = ct.split(';').skip(1).find_map(|p| {
            let t = p.trim();
            if t.len() >= 9 && t[..9].eq_ignore_ascii_case("boundary=") {
                let b = t[9..].trim().trim_matches('"');
                if !b.is_empty() { Some(b.to_string()) } else { None }
            } else { None }
        });
        let Some(boundary) = boundary else { return (fields, files); };
        let body = self.raw_body.as_ref();
        let delim = format!("--{boundary}").into_bytes();
        let find_b = |h: &[u8], n: &[u8]| -> Option<usize> {
            if n.is_empty() || n.len() > h.len() { return None; }
            h.windows(n.len()).position(|w| w == n)
        };
        let extract_p = |hv: &str, key: &str| -> Option<String> {
            let needle = format!("{key}=");
            for seg in hv.split(';') {
                let t = seg.trim();
                if t.len() >= needle.len() && t[..needle.len()].eq_ignore_ascii_case(&needle) {
                    return Some(t[needle.len()..].trim().trim_matches('"').to_string());
                }
            }
            None
        };
        let mut pos = match find_b(body, &delim) { Some(i) => i + delim.len(), None => return (fields, files) };
        while pos < body.len() {
            if body[pos..].starts_with(b"--") { break; }
            if body[pos..].starts_with(b"\r\n") { pos += 2; } else if body[pos..].starts_with(b"\n") { pos += 1; }
            let rest = &body[pos..];
            let Some(next_rel) = find_b(rest, &delim) else { break; };
            let mut part = &rest[..next_rel];
            if part.ends_with(b"\r\n") { part = &part[..part.len() - 2]; } else if part.ends_with(b"\n") { part = &part[..part.len() - 1]; }
            let (hdr_b, content_b) = if let Some(s) = find_b(part, b"\r\n\r\n") { (&part[..s], &part[s + 4..]) }
                else if let Some(s) = find_b(part, b"\n\n") { (&part[..s], &part[s + 2..]) }
                else { pos += next_rel + delim.len(); continue; };
            let mut name = None;
            let mut filename = None;
            let mut part_ct = String::new();
            for line in String::from_utf8_lossy(hdr_b).lines() {
                if let Some((k, v)) = line.split_once(':') {
                    let kl = k.trim().to_ascii_lowercase();
                    if kl == "content-disposition" {
                        name = extract_p(v.trim(), "name");
                        filename = extract_p(v.trim(), "filename");
                    } else if kl == "content-type" {
                        part_ct = v.trim().to_string();
                    }
                }
            }
            if let Some(n) = name {
                if let Some(fnm) = filename {
                    files.insert(n, (fnm, part_ct, content_b.to_vec()));
                } else {
                    fields.insert(n, String::from_utf8_lossy(content_b).into_owned());
                }
            }
            pos += next_rel + delim.len();
        }
        (fields, files)
    }
    fn form_field(&self, name: &str) -> String {
        self.parse_multipart().0.remove(name).unwrap_or_default()
    }
    fn file_bytes(&self, name: &str) -> Vec<u8> {
        self.parse_multipart().1.remove(name).map(|f| f.2).unwrap_or_default()
    }
    fn file_name(&self, name: &str) -> String {
        self.parse_multipart().1.remove(name).map(|f| f.0).unwrap_or_default()
    }
    fn file_content_type(&self, name: &str) -> String {
        self.parse_multipart().1.remove(name).map(|f| f.1).unwrap_or_default()
    }
    fn has_file(&self, name: &str) -> bool {
        self.parse_multipart().1.contains_key(name)
    }
}

type AionResult<T> = Result<T, (StatusCode, Json<serde_json::Value>)>;

fn aion_err(status: u16, msg: String) -> (StatusCode, Json<serde_json::Value>) {
    let sc = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (sc, Json(serde_json::json!({ "error": msg, "status": status })))
}

fn aion_round(val: f64, decimals: i32) -> f64 {
    let factor = 10_f64.powi(decimals.clamp(0, 12));
    (val * factor).round() / factor
}

static AION_UID_COUNTER: AtomicU64 = AtomicU64::new(1);

fn aion_uid() -> String {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = AION_UID_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("id_{ts}_{seq}")
}

fn aion_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn aion_val_to_str(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

fn aion_val_as_f64(v: &serde_json::Value) -> f64 {
    match v {
        serde_json::Value::Number(n) => n.as_f64().unwrap_or(0.0),
        serde_json::Value::String(s) => s.trim().parse::<f64>().unwrap_or(0.0),
        serde_json::Value::Bool(b) => if *b { 1.0 } else { 0.0 },
        _ => 0.0,
    }
}

fn aion_val_as_i32(v: &serde_json::Value) -> i32 {
    aion_val_as_f64(v).trunc() as i32
}

fn aion_val_as_bool(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
        serde_json::Value::String(s) => matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes"),
        _ => false,
    }
}

fn aion_val_len(v: &serde_json::Value) -> i32 {
    match v {
        serde_json::Value::Array(a) => a.len() as i32,
        serde_json::Value::Object(m) => m.len() as i32,
        serde_json::Value::String(s) => s.len() as i32,
        _ => 0,
    }
}

fn aion_val_contains(hay: &serde_json::Value, needle: &str) -> bool {
    match hay {
        serde_json::Value::String(s) => s.contains(needle),
        serde_json::Value::Array(a) => a.iter().any(|el| aion_val_to_str(el) == needle),
        serde_json::Value::Object(m) => m.contains_key(needle),
        _ => false,
    }
}

fn aion_iter_values(v: &serde_json::Value) -> Vec<serde_json::Value> {
    match v {
        serde_json::Value::Array(a) => a.clone(),
        _ => Vec::new(),
    }
}

fn aion_map_get(map: &serde_json::Value, key: &str, default: serde_json::Value) -> serde_json::Value {
    match map {
        serde_json::Value::Object(m) => m.get(key).cloned().unwrap_or(default),
        _ => default,
    }
}

fn aion_log(msg: &serde_json::Value, level: &str) {
    let text = match msg {
        serde_json::Value::Object(_) | serde_json::Value::Array(_) => {
            serde_json::to_string(msg).unwrap_or_default()
        }
        other => aion_val_to_str(other),
    };
    let trimmed = level.trim();
    let lvl = if trimmed.is_empty() {
        "INFO".to_string()
    } else {
        trimmed.to_ascii_uppercase()
    };
    eprintln!("[AION][{lvl}] {text}");
}

async fn aion_sleep(cancel: &AtomicBool, ms: i32) {
    if ms <= 0 {
        return;
    }
    let mut remaining = ms as u64;
    while remaining > 0 {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let chunk = remaining.min(50);
        tokio::time::sleep(std::time::Duration::from_millis(chunk)).await;
        remaining -= chunk;
    }
}

fn aion_fmt_date(val: &serde_json::Value, fmt: &str) -> String {
    let raw = aion_val_to_str(val);
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let secs = if let Ok(f) = trimmed.parse::<f64>() {
        if f > 1e12 { (f / 1000.0) as u64 } else { f.max(0.0) as u64 }
    } else {
        return trimmed.to_string();
    };
    let (minute, hour, dom, month, year) = aion_unix_secs_to_ymd_hm(secs);
    fmt.replace("YYYY", &format!("{year:04}"))
        .replace("MM", &format!("{month:02}"))
        .replace("DD", &format!("{dom:02}"))
        .replace("HH", &format!("{hour:02}"))
        .replace("mm", &format!("{minute:02}"))
}

fn aion_unix_secs_to_ymd_hm(secs: u64) -> (u32, u32, u32, u32, i64) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = (rem / 3600) as u32;
    let minute = ((rem % 3600) / 60) as u32;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dom = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if month <= 2 { 1 } else { 0 };
    (minute, hour, dom, month, year)
}

fn aion_filter(list: &serde_json::Value, field: &str, expected: &str) -> Vec<serde_json::Value> {
    aion_iter_values(list)
        .into_iter()
        .filter(|el| el.get(field).map(aion_val_to_str).as_deref() == Some(expected))
        .collect()
}

fn aion_filter_contains(list: &serde_json::Value, field: &str, q: &str) -> Vec<serde_json::Value> {
    let needle = q.trim().to_lowercase();
    let items = aion_iter_values(list);
    if needle.is_empty() {
        return items;
    }
    items
        .into_iter()
        .filter(|el| {
            if let Some(v) = el.get(field) {
                aion_val_to_str(v).to_lowercase().contains(&needle)
            } else {
                aion_val_to_str(el).to_lowercase().contains(&needle)
            }
        })
        .collect()
}

fn aion_sort_by(list: &serde_json::Value, field: &str, dir: &str) -> Vec<serde_json::Value> {
    let desc = dir.eq_ignore_ascii_case("desc");
    let mut items = aion_iter_values(list);
    items.sort_by(|a, b| {
        let av = a.get(field).unwrap_or(a);
        let bv = b.get(field).unwrap_or(b);
        let ord = if av.is_number() && bv.is_number() {
            aion_val_as_f64(av)
                .partial_cmp(&aion_val_as_f64(bv))
                .unwrap_or(std::cmp::Ordering::Equal)
        } else {
            aion_val_to_str(av).cmp(&aion_val_to_str(bv))
        };
        if desc { ord.reverse() } else { ord }
    });
    items
}

"#,
    );

    // Optional precompiled regexes
    for (pat, fn_name) in &ctx.regex_literals {
        src.push_str(&format!(
            "fn {fn_name}() -> &'static regex::Regex {{\n    static RE: OnceLock<regex::Regex> = OnceLock::new();\n    RE.get_or_init(|| regex::Regex::new({pat:?}).unwrap())\n}}\n\n"
        ));
    }

    // Optional crypto helpers
    if ctx.uses_crypto {
        src.push_str(
            r#"type HmacSha256 = Hmac<Sha256>;

#[inline]
fn aion_hex_encode_32(bytes: &[u8]) -> [u8; 64] {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = [0u8; 64];
    for (i, &b) in bytes.iter().take(32).enumerate() {
        out[i * 2] = HEX[(b >> 4) as usize];
        out[i * 2 + 1] = HEX[(b & 0x0f) as usize];
    }
    out
}

fn aion_crypto_hmac_hex(data: &str, secret: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("valid key");
    mac.update(data.as_bytes());
    let hex = aion_hex_encode_32(&mac.finalize().into_bytes());
    String::from_utf8(hex.to_vec()).unwrap()
}

fn aion_crypto_verify_hmac(data: &str, secret: &str, sig: &str, _enc: &str) -> bool {
    if sig.len() != 64 {
        return false;
    }
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("valid key");
    mac.update(data.as_bytes());
    let expected = aion_hex_encode_32(&mac.finalize().into_bytes());
    bool::from(sig.as_bytes().ct_eq(&expected))
}

fn aion_crypto_assert_hmac(data: &str, secret: &str, sig: &str, enc: &str) -> Result<(), &'static str> {
    if aion_crypto_verify_hmac(data, secret, sig, enc) {
        Ok(())
    } else {
        Err("invalid_signature")
    }
}

fn aion_crypto_sha256_hex(data: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data.as_bytes());
    let hex = aion_hex_encode_32(&hasher.finalize());
    String::from_utf8(hex.to_vec()).unwrap()
}

"#,
        );
    }

    // Optional fs helpers
    if ctx.uses_fs {
        src.push_str(
            r#"fn aion_fs_safe(path: &str) -> Result<std::path::PathBuf, &'static str> {
    use std::path::{Component, PathBuf};
    if path.is_empty() || path.contains('\0') {
        return Err("path_traversal");
    }
    let p = FsPath::new(path);
    for comp in p.components() {
        if matches!(comp, Component::ParentDir) {
            return Err("path_traversal");
        }
    }
    if let Ok(root_str) = std::env::var("AION_FS_ROOT") {
        let root_trim = root_str.trim();
        if !root_trim.is_empty() {
            if p.is_absolute() {
                return Err("path_traversal");
            }
            let root = PathBuf::from(root_trim);
            let canon_root = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
            let joined = root.join(p);
            let check = if joined.exists() {
                fs::canonicalize(&joined).map_err(|_| "path_traversal")?
            } else if let Some(parent) = joined.parent() {
                let cp = if parent.exists() {
                    fs::canonicalize(parent).map_err(|_| "path_traversal")?
                } else {
                    canon_root.clone()
                };
                cp.join(joined.file_name().unwrap_or_default())
            } else {
                joined.clone()
            };
            if !check.starts_with(&canon_root) {
                return Err("path_traversal");
            }
            return Ok(joined);
        }
    }
    Ok(p.to_path_buf())
}

fn aion_fs_exists(path: &str) -> Result<bool, &'static str> {
    Ok(aion_fs_safe(path)?.exists())
}

fn aion_fs_read_text(lock: &Mutex<()>, path: &str) -> Result<String, &'static str> {
    let p = aion_fs_safe(path)?;
    let _g = lock.lock().unwrap();
    fs::read_to_string(&p).map_err(|_| "io_error")
}

fn aion_fs_write_text(lock: &Mutex<()>, path: &str, content: &str) -> Result<(), &'static str> {
    let p = aion_fs_safe(path)?;
    let _g = lock.lock().unwrap();
    fs::write(&p, content).map_err(|_| "io_error")
}

fn aion_fs_append_line(lock: &Mutex<()>, path: &str, line: &str) -> Result<(), &'static str> {
    let p = aion_fs_safe(path)?;
    let _g = lock.lock().unwrap();
    let mut f = OpenOptions::new().create(true).append(true).open(&p).map_err(|_| "io_error")?;
    writeln!(f, "{line}").map_err(|_| "io_error")
}

"#,
        );
    }

    // Optional http helpers
    if ctx.uses_http {
        src.push_str(
            r#"#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct AionHttpResponse {
    status: i32,
    ok: bool,
    body: String,
    json: serde_json::Value,
    headers: HashMap<String, String>,
}

fn aion_http_is_private_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0b1100_0000) == 64)
        }
        std::net::IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| aion_http_is_private_ip(std::net::IpAddr::V4(v4)))
        }
    }
}

fn aion_http_check_ssrf(url: &str) -> Result<(), String> {
    let allow_priv = std::env::var("AION_HTTP_ALLOW_PRIVATE_NET")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let parsed = reqwest::Url::parse(url).map_err(|_| "invalid_url".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("invalid_url".to_string());
    }
    if allow_priv {
        return Ok(());
    }
    let host = parsed.host_str().ok_or_else(|| "invalid_url".to_string())?.to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") || host == "metadata.google.internal" {
        return Err("ssrf_blocked".to_string());
    }
    let clean = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = clean.parse::<std::net::IpAddr>() {
        if aion_http_is_private_ip(ip) {
            return Err("ssrf_blocked".to_string());
        }
    } else {
        let port = parsed.port_or_known_default().unwrap_or(80);
        if let Ok(addrs) = std::net::ToSocketAddrs::to_socket_addrs(&(clean, port)) {
            for addr in addrs {
                if aion_http_is_private_ip(addr.ip()) {
                    return Err("ssrf_blocked".to_string());
                }
            }
        }
    }
    Ok(())
}

async fn aion_http_send(
    client: &reqwest::Client,
    method: &str,
    url: &str,
    headers_val: &serde_json::Value,
    body_val: Option<serde_json::Value>,
    timeout_ms: i32,
) -> Result<AionHttpResponse, String> {
    aion_http_check_ssrf(url)?;
    let m = reqwest::Method::from_bytes(method.as_bytes()).map_err(|_| "invalid_method".to_string())?;
    let mut req = client.request(m, url);
    if timeout_ms > 0 {
        req = req.timeout(std::time::Duration::from_millis(timeout_ms as u64));
    }
    if let Some(map) = headers_val.as_object() {
        for (k, v) in map {
            let s = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
            req = req.header(k.as_str(), s);
        }
    }
    if let Some(b) = body_val {
        req = req.json(&b);
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status().as_u16() as i32;
    let ok = resp.status().is_success();
    let mut hdrs = HashMap::new();
    for (k, v) in resp.headers() {
        if let Ok(s) = v.to_str() {
            hdrs.insert(k.as_str().to_string(), s.to_string());
        }
    }
    let body = resp.text().await.unwrap_or_default();
    let json = serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
    Ok(AionHttpResponse { status, ok, body, json, headers: hdrs })
}

"#,
        );
    }

    // Optional sqlite helpers
    if ctx.uses_sqlite {
        src.push_str(
            r#"fn aion_json_to_sql(v: &serde_json::Value) -> rusqlite::types::Value {
    match v {
        serde_json::Value::Null => rusqlite::types::Value::Null,
        serde_json::Value::Bool(b) => rusqlite::types::Value::Integer(if *b { 1 } else { 0 }),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                rusqlite::types::Value::Integer(i)
            } else {
                rusqlite::types::Value::Real(n.as_f64().unwrap_or(0.0))
            }
        }
        serde_json::Value::String(s) => rusqlite::types::Value::Text(s.clone()),
        other => rusqlite::types::Value::Text(other.to_string()),
    }
}

fn aion_sql_row_to_json(row: &rusqlite::Row<'_>, cols: &[String]) -> serde_json::Value {
    let mut obj = serde_json::Map::new();
    for (idx, name) in cols.iter().enumerate() {
        let val = match row.get_ref_unwrap(idx) {
            rusqlite::types::ValueRef::Null => serde_json::Value::Null,
            rusqlite::types::ValueRef::Integer(i) => serde_json::json!(i),
            rusqlite::types::ValueRef::Real(f) => serde_json::json!(f),
            rusqlite::types::ValueRef::Text(b) => serde_json::json!(String::from_utf8_lossy(b)),
            rusqlite::types::ValueRef::Blob(b) => serde_json::json!(b),
        };
        obj.insert(name.clone(), val);
    }
    serde_json::Value::Object(obj)
}

fn aion_sqlite_open(slot: &Mutex<Option<rusqlite::Connection>>, path: &str) -> Result<(), String> {
    let conn = if path == ":memory:" {
        rusqlite::Connection::open_in_memory()
    } else {
        rusqlite::Connection::open(path)
    }
    .map_err(|e| e.to_string())?;
    *slot.lock().unwrap() = Some(conn);
    Ok(())
}

fn aion_sqlite_exec(slot: &Mutex<Option<rusqlite::Connection>>, sql: &str, params: &serde_json::Value) -> Result<i32, String> {
    let guard = slot.lock().unwrap();
    let conn = guard.as_ref().ok_or_else(|| "not_connected".to_string())?;
    let vals: Vec<rusqlite::types::Value> = params
        .as_array()
        .map(|a| a.iter().map(aion_json_to_sql).collect())
        .unwrap_or_default();
    let n = conn.execute(sql, rusqlite::params_from_iter(vals)).map_err(|e| e.to_string())?;
    Ok(n as i32)
}

fn aion_sqlite_query(slot: &Mutex<Option<rusqlite::Connection>>, sql: &str, params: &serde_json::Value) -> Result<Vec<serde_json::Value>, String> {
    let guard = slot.lock().unwrap();
    let conn = guard.as_ref().ok_or_else(|| "not_connected".to_string())?;
    let vals: Vec<rusqlite::types::Value> = params
        .as_array()
        .map(|a| a.iter().map(aion_json_to_sql).collect())
        .unwrap_or_default();
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let cols: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let rows = stmt
        .query_map(rusqlite::params_from_iter(vals), |row| Ok(aion_sql_row_to_json(row, &cols)))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

fn aion_sqlite_query_one(slot: &Mutex<Option<rusqlite::Connection>>, sql: &str, params: &serde_json::Value) -> Result<serde_json::Value, String> {
    let mut rows = aion_sqlite_query(slot, sql, params)?;
    if rows.is_empty() {
        Err("not_found".to_string())
    } else {
        Ok(rows.remove(0))
    }
}

fn aion_sqlite_tx(slot: &Mutex<Option<rusqlite::Connection>>, sql: &str) -> Result<(), String> {
    let guard = slot.lock().unwrap();
    let conn = guard.as_ref().ok_or_else(|| "not_connected".to_string())?;
    conn.execute_batch(sql).map_err(|e| e.to_string())
}

"#,
        );
    }

    // Models (`#M_*`)
    for node in &program.nodes {
        if let NodeKind::Model(m) = &node.kind {
            let sname = sanitize_pascal(&m.name);
            src.push_str("#[derive(Debug, Clone, Default, Serialize, Deserialize)]\n");
            src.push_str(&format!("struct {sname} {{\n"));
            for fd in &m.fields {
                let rty = RType::from_aion(&fd.ty, &ctx.model_names).rust_type();
                src.push_str(&format!("    {}: {rty},\n", rust_ident(&fd.name)));
            }
            src.push_str("}\n\n");
        }
    }

    // Functions (`#FN_*`)
    for node in &program.nodes {
        if let NodeKind::Fn(f) = &node.kind {
            let fname = format!("fn_{}", sanitize_ident(node.id.as_str().trim_start_matches('#')));
            let ret_ty = RType::from_aion(&f.ret_ty, &ctx.model_names);
            let is_async = ctx.async_fns.contains(node.id.as_str());
            let needs_ctx = ctx.ctx_fns.contains(node.id.as_str());
            let fn_needs_state = ctx
                .fn_state_needed
                .get(node.id.as_str())
                .copied()
                .unwrap_or(false);
            let async_kw = if is_async { "async " } else { "" };
            let mut params_code = Vec::new();
            if fn_needs_state {
                params_code.push("state: &AppState".to_string());
            }
            if needs_ctx {
                params_code.push("ctx: &AionCtx".to_string());
            }
            let mut locals = HashMap::new();
            for p in &f.params {
                let pty = RType::from_aion(&p.ty, &ctx.model_names);
                params_code.push(format!("{}: {}", rust_ident(&p.name), pty.rust_type()));
                locals.insert(p.name.clone(), pty);
            }
            src.push_str(&format!(
                "{async_kw}fn {fname}({}) -> {} {{\n",
                params_code.join(", "),
                ret_ty.rust_type()
            ));
            let empty_in = HashMap::new();
            let mut borrowed = HashSet::new();
            ctx.emit_stmts(
                &f.body,
                &mut locals,
                &empty_in,
                &ret_ty,
                "ctx",
                RetMode::FnValue,
                &mut borrowed,
                4,
                &mut src,
            )?;
            src.push_str("}\n\n");
        }
    }

    // Middlewares (`#MW_*`)
    for node in &program.nodes {
        if let NodeKind::Mw(mw) = &node.kind {
            let mname = format!("mw_{}", sanitize_ident(node.id.as_str().trim_start_matches('#')));
            let mw_needs_state = ctx
                .mw_needs
                .get(node.id.as_str())
                .map(|n| n.state)
                .unwrap_or(true);
            if mw_needs_state {
                src.push_str(&format!(
                    "fn {mname}(state: &AppState, ctx: &mut AionCtx) -> AionResult<()> {{\n"
                ));
            } else {
                src.push_str(&format!(
                    "fn {mname}(ctx: &mut AionCtx) -> AionResult<()> {{\n"
                ));
            }
            let mut locals = HashMap::new();
            let empty_in = HashMap::new();
            let mut borrowed = HashSet::new();
            ctx.emit_stmts(
                &mw.body,
                &mut locals,
                &empty_in,
                &RType::Void,
                &mw.ctx_param,
                RetMode::Middleware,
                &mut borrowed,
                4,
                &mut src,
            )?;
            src.push_str("    Ok(())\n}\n\n");
        }
    }

    // API handlers (`#API_*`)
    let mut route_regs = Vec::new();
    let mut any_needs_state = false;
    src.push_str(
        "static AION_NEVER_CANCEL: std::sync::OnceLock<Arc<AtomicBool>> = std::sync::OnceLock::new();\n\n",
    );
    for (api_id, api) in &apis {
        let base_ident = sanitize_ident(api_id.as_str().trim_start_matches('#'));
        let handler_name = format!("api_{base_ident}");

        let mut in_fields_map = HashMap::new();
        let has_in = !api.input_fields.is_empty();
        let in_struct_name = format!("In_{base_ident}");
        if has_in {
            src.push_str("#[derive(Debug, Clone, Deserialize)]\n");
            src.push_str(&format!("struct {in_struct_name} {{\n"));
            for fd in &api.input_fields {
                let rty = RType::from_aion(&fd.ty, &ctx.model_names);
                src.push_str(&format!("    {}: {},\n", rust_ident(&fd.name), rty.rust_type()));
                in_fields_map.insert(fd.name.clone(), rty);
            }
            src.push_str("}\n\n");
        }

        let ret_ty = match &api.output {
            Some(ApiOutput::ModelRef(mid)) => {
                RType::from_aion(&AionType::ModelRef(mid.clone()), &ctx.model_names)
            }
            Some(ApiOutput::Type(t)) => RType::from_aion(t, &ctx.model_names),
            _ => RType::Value,
        };

        let needs = ctx.compute_api_needs(api);
        any_needs_state |= needs.state;

        let mut extractors = Vec::new();
        if needs.state {
            extractors.push("State(state): State<AppState>".to_string());
        }
        if needs.params {
            extractors.push("Path(params): Path<HashMap<String, String>>".to_string());
        }
        if needs.query {
            extractors.push("Query(query): Query<HashMap<String, String>>".to_string());
        }
        if needs.headers {
            extractors.push("headers: HeaderMap".to_string());
        }
        if has_in && !needs.raw_body {
            extractors.push(format!("Json(input): Json<{in_struct_name}>"));
        } else if needs.raw_body {
            extractors.push("raw_body: Bytes".to_string());
        }

        if extractors.is_empty() {
            src.push_str(&format!(
                "async fn {handler_name}() -> AionResult<Response> {{\n"
            ));
        } else {
            src.push_str(&format!(
                "async fn {handler_name}(\n    {},\n) -> AionResult<Response> {{\n",
                extractors.join(",\n    ")
            ));
        }
        if needs.ctx {
            let hdr_expr = if needs.headers { "headers" } else { "HeaderMap::new()" };
            let params_expr = if needs.params { "params" } else { "HashMap::new()" };
            let query_expr = if needs.query { "query" } else { "HashMap::new()" };
            let raw_expr = if needs.raw_body { "raw_body" } else { "Bytes::new()" };
            src.push_str(&format!(
                "    let mut ctx = AionCtx {{ headers: {hdr_expr}, params: {params_expr}, query: {query_expr}, raw_body: {raw_expr}, vars: HashMap::new(), cancel: Arc::clone(AION_NEVER_CANCEL.get_or_init(|| Arc::new(AtomicBool::new(false)))) }};\n"
            ));
        }
        for mw_id in &api.middlewares {
            let mname = format!("mw_{}", sanitize_ident(mw_id.as_str().trim_start_matches('#')));
            let mw_needs_state = ctx
                .mw_needs
                .get(mw_id.as_str())
                .map(|n| n.state)
                .unwrap_or(true);
            if mw_needs_state {
                src.push_str(&format!("    {mname}(&state, &mut ctx)?;\n"));
            } else {
                src.push_str(&format!("    {mname}(&mut ctx)?;\n"));
            }
        }
        if has_in && needs.raw_body {
            src.push_str(&format!(
                "    let input: {in_struct_name} = serde_json::from_slice(&ctx.raw_body).map_err(|e| aion_err(400, format!(\"invalid json body: {{e}}\")))?;\n"
            ));
        }
        let mut locals = HashMap::new();
        let mut borrowed = HashSet::new();
        ctx.emit_stmts(
            &api.body,
            &mut locals,
            &in_fields_map,
            &ret_ty,
            "ctx",
            RetMode::ApiResponse,
            &mut borrowed,
            4,
            &mut src,
        )?;
        src.push_str("    Ok(StatusCode::OK.into_response())\n}\n\n");

        let axum_path = normalize_axum_path(&api.path);
        let method_fn = match api.method {
            HttpMethod::Get => "get",
            HttpMethod::Post => "post",
            HttpMethod::Put => "put",
            HttpMethod::Patch => "patch",
            HttpMethod::Delete => "delete",
        };
        route_regs.push((axum_path, method_fn, handler_name));
    }

    // Scheduled jobs (`#JOB_*`)
    if !jobs.is_empty() {
        for (job_id, job) in &jobs {
            let base_ident = sanitize_ident(job_id.as_str().trim_start_matches('#'));
            let fn_name = format!("job_{base_ident}");
            src.push_str(&format!(
                "async fn {fn_name}(state: AppState, cancel: Arc<AtomicBool>) -> AionResult<serde_json::Value> {{\n"
            ));
            src.push_str(
                "    let mut ctx = AionCtx { headers: HeaderMap::new(), params: HashMap::new(), query: HashMap::new(), raw_body: Bytes::new(), vars: HashMap::new(), cancel };\n",
            );
            let mut locals = HashMap::new();
            let empty_in = HashMap::new();
            let mut borrowed = HashSet::new();
            ctx.emit_stmts(
                &job.body,
                &mut locals,
                &empty_in,
                &RType::Value,
                "ctx",
                RetMode::JsonValue,
                &mut borrowed,
                4,
                &mut src,
            )?;
            src.push_str("    Ok(serde_json::Value::Null)\n}\n\n");
        }

        src.push_str(
            r#"fn aion_parse_duration(raw: &str) -> Option<std::time::Duration> {
    let s = raw.trim();
    if let Some(n) = s.strip_suffix("ms") {
        return n.parse::<u64>().ok().map(std::time::Duration::from_millis);
    }
    if let Some(n) = s.strip_suffix('s') {
        return n.parse::<u64>().ok().map(std::time::Duration::from_secs);
    }
    if let Some(n) = s.strip_suffix('m') {
        return n.parse::<u64>().ok().map(|v| std::time::Duration::from_secs(v.saturating_mul(60)));
    }
    if let Some(n) = s.strip_suffix('h') {
        return n.parse::<u64>().ok().map(|v| std::time::Duration::from_secs(v.saturating_mul(3600)));
    }
    if let Some(n) = s.strip_suffix('d') {
        return n.parse::<u64>().ok().map(|v| std::time::Duration::from_secs(v.saturating_mul(86_400)));
    }
    None
}

fn aion_cron_field_matches(field: &str, value: u32) -> bool {
    for part in field.split(',') {
        let p = part.trim();
        if p == "*" {
            return true;
        }
        if let Some(step_str) = p.strip_prefix("*/") {
            if let Ok(step) = step_str.parse::<u32>() {
                if step > 0 && value % step == 0 {
                    return true;
                }
            }
            continue;
        }
        if let Some((range_part, step_part)) = p.split_once('/') {
            let Ok(step) = step_part.parse::<u32>() else { continue; };
            if step == 0 { continue; }
            if let Some((a, b)) = range_part.split_once('-') {
                if let (Ok(start), Ok(end)) = (a.parse::<u32>(), b.parse::<u32>()) {
                    if value >= start && value <= end && (value - start) % step == 0 {
                        return true;
                    }
                }
            }
            continue;
        }
        if let Some((a, b)) = p.split_once('-') {
            if let (Ok(start), Ok(end)) = (a.parse::<u32>(), b.parse::<u32>()) {
                if value >= start && value <= end {
                    return true;
                }
            }
            continue;
        }
        if let Ok(exact) = p.parse::<u32>() {
            if value == exact {
                return true;
            }
        }
    }
    false
}

fn aion_cron_matches_utc(expr: &str, minute: u32, hour: u32, dom: u32, month: u32, dow: u32) -> bool {
    let parts: Vec<&str> = expr.split_whitespace().collect();
    let fields = if parts.len() == 6 {
        &parts[1..6]
    } else if parts.len() == 5 {
        &parts[0..5]
    } else {
        return false;
    };
    aion_cron_field_matches(fields[0], minute)
        && aion_cron_field_matches(fields[1], hour)
        && aion_cron_field_matches(fields[2], dom)
        && aion_cron_field_matches(fields[3], month)
        && aion_cron_field_matches(fields[4], dow)
}

fn aion_unix_secs_to_utc_fields(secs: u64) -> (u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let (minute, hour, dom, month, _) = aion_unix_secs_to_ymd_hm(secs);
    let dow = ((days + 4).rem_euclid(7)) as u32;
    (minute, hour, dom, month, dow)
}

type AionJobCancelSlot = Arc<Mutex<Option<Arc<AtomicBool>>>>;
type AionJobCancelMap = Arc<HashMap<&'static str, AionJobCancelSlot>>;

fn aion_cancel_targets(cancel_map: &AionJobCancelMap, targets: &[&str]) {
    for target in targets {
        if let Some(slot) = cancel_map.get(target) {
            if let Some(flag) = slot.lock().unwrap().as_ref() {
                flag.store(true, Ordering::SeqCst);
            }
        }
    }
}

fn aion_spawn_jobs(state: AppState) {
    let mut slots: HashMap<&'static str, AionJobCancelSlot> = HashMap::new();
"#,
        );
        for (job_id, _) in &jobs {
            src.push_str(&format!(
                "    slots.insert({:?}, Arc::new(Mutex::new(None)));\n",
                job_id.as_str()
            ));
        }
        src.push_str("    let cancel_map: AionJobCancelMap = Arc::new(slots);\n");

        for (job_id, job) in &jobs {
            let base_ident = sanitize_ident(job_id.as_str().trim_start_matches('#'));
            let fn_name = format!("job_{base_ident}");
            let kind = job.kind.to_ascii_uppercase();
            let overlap = job_prop_str(job, "overlap").unwrap_or_else(|| "skip".to_string());
            let cancels: Vec<String> = job_prop_str(job, "cancels")
                .map(|raw| {
                    raw.split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let cancels_lit = cancels
                .iter()
                .map(|c| format!("{c:?}"))
                .collect::<Vec<_>>()
                .join(", ");

            let spawn_trigger = format!(
                r#"if running.load(Ordering::SeqCst) {{
                    match {overlap:?} {{
                        "skip" => continue,
                        "cancel_prev" => {{
                            if let Some(prev) = active_cancel.lock().unwrap().as_ref() {{
                                prev.store(true, Ordering::SeqCst);
                            }}
                        }}
                        _ => {{}}
                    }}
                }}
                aion_cancel_targets(&all_cancels, &[{cancels_lit}]);
                let cancel = Arc::new(AtomicBool::new(false));
                *active_cancel.lock().unwrap() = Some(Arc::clone(&cancel));
                running.store(true, Ordering::SeqCst);
                let run_st = st.clone();
                let run_flag = Arc::clone(&running);
                tokio::spawn(async move {{
                    let _ = {fn_name}(run_st, cancel).await;
                    run_flag.store(false, Ordering::SeqCst);
                }});"#
            );

            if kind == "EVERY" {
                let iv = job_prop_str(job, "interval").unwrap_or_else(|| "1m".to_string());
                src.push_str(&format!(
                    r#"    {{
        let st = state.clone();
        let all_cancels = Arc::clone(&cancel_map);
        let active_cancel = Arc::clone(cancel_map.get({job_id_str:?}).unwrap());
        tokio::spawn(async move {{
            let Some(dur) = aion_parse_duration({iv:?}) else {{ return; }};
            let running = Arc::new(AtomicBool::new(false));
            let mut ticker = tokio::time::interval(dur);
            ticker.tick().await;
            loop {{
                ticker.tick().await;
                {spawn_trigger}
            }}
        }});
    }}
"#,
                    job_id_str = job_id.as_str()
                ));
            } else if kind == "CRON" {
                let sched = job_prop_str(job, "schedule").unwrap_or_default();
                src.push_str(&format!(
                    r#"    {{
        let st = state.clone();
        let all_cancels = Arc::clone(&cancel_map);
        let active_cancel = Arc::clone(cancel_map.get({job_id_str:?}).unwrap());
        tokio::spawn(async move {{
            let running = Arc::new(AtomicBool::new(false));
            let mut last_minute_bucket: Option<u64> = None;
            let mut ticker = tokio::time::interval(std::time::Duration::from_secs(15));
            loop {{
                ticker.tick().await;
                let secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let minute_bucket = secs / 60;
                if last_minute_bucket == Some(minute_bucket) {{
                    continue;
                }}
                let (minute, hour, dom, month, dow) = aion_unix_secs_to_utc_fields(secs);
                if aion_cron_matches_utc({sched:?}, minute, hour, dom, month, dow) {{
                    last_minute_bucket = Some(minute_bucket);
                    {spawn_trigger}
                }}
            }}
        }});
    }}
"#,
                    job_id_str = job_id.as_str()
                ));
            }
        }
        src.push_str("}\n\n");
    }

    // CLI tasks (`#TASK:CLI`)
    let mut task_entries: Vec<(String, String, String)> = Vec::new(); // (flag, desc, fn_name)
    for (task_id, task) in &tasks {
        let base_ident = sanitize_ident(task_id.as_str().trim_start_matches('#'));
        let fn_name = format!("task_{base_ident}");
        let flag = task_prop_str(task, "flag").unwrap_or_default();
        let desc = task_prop_str(task, "desc").unwrap_or_default();
        if flag.is_empty() {
            continue;
        }
        src.push_str(&format!(
            "async fn {fn_name}(state: AppState, cancel: Arc<AtomicBool>) -> AionResult<serde_json::Value> {{\n"
        ));
        src.push_str(
            "    let mut ctx = AionCtx { headers: HeaderMap::new(), params: HashMap::new(), query: HashMap::new(), raw_body: Bytes::new(), vars: HashMap::new(), cancel };\n",
        );
        let mut locals = HashMap::new();
        let empty_in = HashMap::new();
        let mut borrowed = HashSet::new();
        ctx.emit_stmts(
            &task.body,
            &mut locals,
            &empty_in,
            &RType::Value,
            "ctx",
            RetMode::JsonValue,
            &mut borrowed,
            4,
            &mut src,
        )?;
        src.push_str("    Ok(serde_json::Value::Null)\n}\n\n");
        task_entries.push((flag, desc, fn_name));
    }

    // Group routes by path so Axum doesn't panic on GET+POST on the same path (e.g. `/v1/events`)
    let mut by_path: BTreeMap<String, Vec<(&str, String)>> = BTreeMap::new();
    for (p, m, h) in route_regs {
        by_path.entry(p).or_default().push((m, h));
    }

    let cors_default_lit = match &srv_limits.cors {
        Some(c) => format!("Some({c:?}.to_string())"),
        None => "None::<String>".to_string(),
    };
    let cors_env_lit = match &srv_limits.cors_env {
        Some(v) => format!("std::env::var({v:?}).ok().or_else(|| std::env::var(\"AION_CORS_ORIGINS\").ok())"),
        None => "std::env::var(\"AION_CORS_ORIGINS\").ok()".to_string(),
    };
    let cors_headers_lit = srv_limits
        .cors_headers
        .as_deref()
        .unwrap_or("Content-Type, Authorization, X-User, X-Timestamp, X-Signature");
    let cors_credentials = srv_limits.cors_credentials;
    let rate_limit_max = srv_limits.rate_limit.unwrap_or(0);
    let rate_window_ms = srv_limits.rate_window_ms;
    src.push_str(&format!(
        r#"const HDR_X_CONTENT_TYPE_OPTIONS: header::HeaderName = header::HeaderName::from_static("x-content-type-options");
const HDR_X_FRAME_OPTIONS: header::HeaderName = header::HeaderName::from_static("x-frame-options");
const HDR_REFERRER_POLICY: header::HeaderName = header::HeaderName::from_static("referrer-policy");
const HDR_X_RATELIMIT_LIMIT: header::HeaderName = header::HeaderName::from_static("x-ratelimit-limit");
const HDR_X_RATELIMIT_REMAINING: header::HeaderName = header::HeaderName::from_static("x-ratelimit-remaining");

struct AionCorsPolicy {{
    origins: Vec<String>,
    credentials: bool,
    wildcard_only: bool,
}}

impl AionCorsPolicy {{
    fn resolve_origin(&self, req_origin: Option<&str>) -> (Option<HeaderValue>, bool) {{
        for pat in &self.origins {{
            if pat == "*" {{
                if self.credentials {{
                    return (req_origin.and_then(|o| HeaderValue::from_str(o).ok()), !self.wildcard_only);
                }}
                return (Some(HeaderValue::from_static("*")), false);
            }}
        }}
        let Some(req_o) = req_origin else {{ return (None, !self.wildcard_only); }};
        for pat in &self.origins {{
            if aion_origin_matches(pat, req_o) {{
                return (HeaderValue::from_str(req_o).ok(), true);
            }}
        }}
        (None, true)
    }}
}}

fn aion_origin_matches(pattern: &str, origin: &str) -> bool {{
    if pattern == origin {{ return true; }}
    if let Some((prefix, suffix)) = pattern.split_once('*') {{
        return origin.starts_with(prefix) && origin.ends_with(suffix) && origin.len() >= prefix.len() + suffix.len();
    }}
    false
}}

static AION_CORS_POLICY: std::sync::OnceLock<Option<AionCorsPolicy>> = std::sync::OnceLock::new();
static AION_RATE_BUCKETS: std::sync::OnceLock<std::sync::Mutex<HashMap<String, (u32, std::time::Instant)>>> = std::sync::OnceLock::new();

#[inline]
fn aion_cors_policy() -> Option<&'static AionCorsPolicy> {{
    AION_CORS_POLICY
        .get_or_init(|| {{
            let raw = {cors_env_lit}.or_else(|| {cors_default_lit})?;
            let origins: Vec<String> = raw
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if origins.is_empty() {{
                return None;
            }}
            let credentials = {cors_credentials};
            let wildcard_only = origins.len() == 1 && origins[0] == "*" && !credentials;
            Some(AionCorsPolicy {{
                origins,
                credentials,
                wildcard_only,
            }})
        }})
        .as_ref()
}}

#[inline]
fn aion_apply_base_security_headers(resp: &mut Response) {{
    let h = resp.headers_mut();
    h.insert(HDR_X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(HDR_X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(HDR_REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
}}

/// Polls `next.run(req)` eagerly and only arms a Tokio timer if the handler yields (`Poll::Pending`).
#[inline]
async fn aion_run_with_lazy_timeout(req: Request, next: Next) -> Result<Response, ()> {{
    const TIMEOUT_MS: u64 = {timeout_ms};
    if TIMEOUT_MS == 0 {{
        return Ok(next.run(req).await);
    }}
    let fut = next.run(req);
    tokio::pin!(fut);
    let mut sleep: Option<std::pin::Pin<Box<tokio::time::Sleep>>> = None;
    std::future::poll_fn(|cx| {{
        if let std::task::Poll::Ready(resp) = std::future::Future::poll(fut.as_mut(), cx) {{
            return std::task::Poll::Ready(Ok(resp));
        }}
        let sl = sleep.get_or_insert_with(|| {{
            Box::pin(tokio::time::sleep(std::time::Duration::from_millis(TIMEOUT_MS)))
        }});
        if std::future::Future::poll(sl.as_mut(), cx).is_ready() {{
            return std::task::Poll::Ready(Err(()));
        }}
        std::task::Poll::Pending
    }})
    .await
}}

async fn aion_security_mw(req: Request, next: Next) -> Response {{
    let cors_policy = aion_cors_policy();
    let rl_max: u32 = {rate_limit_max};
    if cors_policy.is_none() && !{embedded} && rl_max == 0 {{
        let mut resp = match aion_run_with_lazy_timeout(req, next).await {{
            Ok(r) => r,
            Err(_) => (StatusCode::REQUEST_TIMEOUT, Json(serde_json::json!({{ "status": 408, "error": "request_timeout" }}))).into_response(),
        }};
        aion_apply_base_security_headers(&mut resp);
        return resp;
    }}

    let req_origin = req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()).map(|s| s.to_string());
    let desktop_origin: Option<HeaderValue> = if {embedded} {{
        req_origin.as_deref().and_then(|o| match o {{
            "http://aion.localhost" | "https://aion.localhost" | "aion://localhost" => HeaderValue::from_str(o).ok(),
            _ => None,
        }})
    }} else {{
        None
    }};
    let (policy_origin, vary_origin) = match cors_policy {{
        Some(p) => p.resolve_origin(req_origin.as_deref()),
        None => (None, false),
    }};
    let cors_origin: Option<HeaderValue> = desktop_origin.or(policy_origin);
    let apply_hdrs = |resp: &mut Response| {{
        aion_apply_base_security_headers(resp);
        if let Some(ref origin) = cors_origin {{
            let h = resp.headers_mut();
            h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin.clone());
            h.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"));
            h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static({cors_headers_lit:?}));
            if {cors_credentials} {{
                h.insert(header::ACCESS_CONTROL_ALLOW_CREDENTIALS, HeaderValue::from_static("true"));
            }}
            if vary_origin {{
                h.append(header::VARY, HeaderValue::from_static("Origin"));
            }}
        }}
    }};
    if req.method() == Method::OPTIONS && cors_origin.is_some() {{
        let mut resp = StatusCode::NO_CONTENT.into_response();
        apply_hdrs(&mut resp);
        return resp;
    }}
    let mut rl_hdrs: Option<(u32, u32)> = None;
    if rl_max > 0 {{
        let ip = req.headers().get("x-forwarded-for").and_then(|v| v.to_str().ok()).and_then(|s| s.split(',').next()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "unknown".to_string());
        let window = std::time::Duration::from_millis({rate_window_ms});
        let now = std::time::Instant::now();
        let buckets = AION_RATE_BUCKETS.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
        let mut guard = buckets.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() > 4096 {{
            guard.retain(|_, (_, started)| now.duration_since(*started) < window);
        }}
        let entry = guard.entry(ip).or_insert((0, now));
        if now.duration_since(entry.1) >= window {{
            entry.0 = 0;
            entry.1 = now;
        }}
        if entry.0 >= rl_max {{
            let retry_after = window.saturating_sub(now.duration_since(entry.1)).as_secs().max(1);
            drop(guard);
            let mut resp = (StatusCode::TOO_MANY_REQUESTS, Json(serde_json::json!({{ "status": 429, "error": "rate_limit_exceeded" }}))).into_response();
            if let Ok(hv) = HeaderValue::from_str(&retry_after.to_string()) {{
                resp.headers_mut().insert(header::RETRY_AFTER, hv);
            }}
            if let Ok(hv) = HeaderValue::from_str(&rl_max.to_string()) {{
                resp.headers_mut().insert(HDR_X_RATELIMIT_LIMIT, hv);
            }}
            resp.headers_mut().insert(HDR_X_RATELIMIT_REMAINING, HeaderValue::from_static("0"));
            apply_hdrs(&mut resp);
            return resp;
        }}
        entry.0 += 1;
        rl_hdrs = Some((rl_max, rl_max.saturating_sub(entry.0)));
    }}
    let mut resp = match aion_run_with_lazy_timeout(req, next).await {{
        Ok(r) => r,
        Err(_) => (StatusCode::REQUEST_TIMEOUT, Json(serde_json::json!({{ "status": 408, "error": "request_timeout" }}))).into_response(),
    }};
    if let Some((limit, remaining)) = rl_hdrs {{
        if let Ok(hv) = HeaderValue::from_str(&limit.to_string()) {{
            resp.headers_mut().insert(HDR_X_RATELIMIT_LIMIT, hv);
        }}
        if let Ok(hv) = HeaderValue::from_str(&remaining.to_string()) {{
            resp.headers_mut().insert(HDR_X_RATELIMIT_REMAINING, hv);
        }}
    }}
    apply_hdrs(&mut resp);
    resp
}}

"#
    ));

    if embedded {
        src.push_str("fn build_embedded_router() -> Router {\n");
    } else {
        src.push_str("#[tokio::main]\nasync fn main() {\n");
    }
    if any_needs_state {
        src.push_str("    let cfg = AppCfg {\n");
        for v in &ctx.cfg_vars {
            src.push_str(&format!(
                "        {}: std::env::var({v:?}).unwrap_or_default(),\n",
                rust_ident(v)
            ));
        }
        src.push_str("    };\n    let state = AppState {\n        cfg: Arc::new(cfg),\n");
        if ctx.uses_fs {
            src.push_str("        fs_lock: Arc::new(Mutex::new(())),\n");
        }
        if ctx.uses_http {
            src.push_str(
                "        http_client: reqwest::Client::builder().redirect(reqwest::redirect::Policy::custom(|attempt| {\n            if attempt.previous().len() >= 10 { return attempt.error(\"too_many_redirects\"); }\n            match aion_http_check_ssrf(attempt.url().as_str()) {\n                Ok(()) => attempt.follow(),\n                Err(code) => attempt.error(code),\n            }\n        })).build().expect(\"create http client\"),\n",
            );
        }
        if ctx.uses_sqlite {
            src.push_str("        sqlite: Arc::new(Mutex::new(None)),\n");
        }
        src.push_str("    };\n    let app = Router::<AppState>::new()\n");
    } else {
        src.push_str("    let app = Router::new()\n");
    }
    for (path, handlers) in &by_path {
        let mut chain = String::new();
        for (idx, (m, h)) in handlers.iter().enumerate() {
            if idx == 0 {
                chain.push_str(&format!("{m}({h})"));
            } else {
                chain.push_str(&format!(".{m}({h})"));
            }
        }
        src.push_str(&format!("        .route({path:?}, {chain})\n"));
    }
    src.push_str(&format!("        .layer(DefaultBodyLimit::max({max_body}))\n"));
    src.push_str("        .layer(middleware::from_fn(aion_security_mw))");
    if any_needs_state {
        src.push_str("\n        .with_state(state);\n");
    } else {
        src.push_str(";\n");
    }
    if embedded {
        src.push_str("    app\n}\n\n");
        src.push_str(
            r#"pub fn start_embedded_server() -> u16 {
    let (tx, rx) = std::sync::mpsc::sync_channel::<u16>(1);
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("failed to build embedded tokio runtime");
        rt.block_on(async move {
            let app = build_embedded_router();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("failed to bind embedded desktop server on 127.0.0.1:0");
            let port = listener
                .local_addr()
                .expect("failed to read local_addr")
                .port();
            let _ = tx.send(port);
            let _ = axum::serve(listener, app).await;
        });
    });
    rx.recv()
        .expect("embedded desktop server failed to start")
}
"#,
        );
    } else {
        src.push_str(&format!(
            "    let port = std::env::var(\"PORT\").ok().and_then(|s| s.parse::<u16>().ok()).unwrap_or({port});\n"
        ));
        src.push_str("    let listener = tokio::net::TcpListener::bind(format!(\"0.0.0.0:{port}\")).await.expect(\"bind failed\");\n");
        src.push_str("    axum::serve(listener, app).await.expect(\"server failed\");\n}\n");
    }

    let pkg_name = sanitize_ident("aion_server").to_ascii_lowercase();
    let dependencies_toml = generate_cargo_dependencies(&ctx);
    let cargo_toml = generate_cargo_toml(&pkg_name, &ctx);
    Ok(GeneratedServerBundle {
        cargo_toml,
        dependencies_toml,
        main_rs: src,
        routes: apis.len(),
        jobs: jobs.len(),
        tasks: task_entries.len(),
        extra_files,
    })
}

pub fn build_server_native(
    program: &Program,
    opts: &ServerBuildOptions,
) -> Result<ServerBuildResult, String> {
    let pkg_name = sanitize_ident(&opts.app_name).to_ascii_lowercase();
    let bundle = generate_server_bundle(program, opts.ext_dir.as_ref())?;
    let cargo_toml = bundle
        .cargo_toml
        .replace("name = \"aion_server\"", &format!("name = \"{pkg_name}\""));

    let src_dir = opts.out_dir.join("src");
    fs::create_dir_all(&src_dir).map_err(|e| format!("failed to create {}: {e}", src_dir.display()))?;
    fs::write(opts.out_dir.join("Cargo.toml"), cargo_toml)
        .map_err(|e| format!("failed to write Cargo.toml: {e}"))?;
    let main_rs_path = src_dir.join("main.rs");
    fs::write(&main_rs_path, bundle.main_rs).map_err(|e| format!("failed to write main.rs: {e}"))?;
    for (rel, content) in bundle.extra_files {
        let p = src_dir.join(&rel);
        fs::write(&p, content).map_err(|e| format!("failed to write {}: {e}", p.display()))?;
    }
    let routes = bundle.routes;
    let jobs = bundle.jobs;
    let tasks = bundle.tasks;

    let mode = if opts.debug { "debug" } else { "release" }.to_string();

    if opts.generate_only {
        return Ok(ServerBuildResult {
            ok: true,
            strategy: "rust-codegen".to_string(),
            project_dir: opts.out_dir.display().to_string(),
            main_rs: main_rs_path.display().to_string(),
            binary_path: None,
            stub_used: None,
            sha256: None,
            wasm_ext_count: 0,
            web_asset_count: 0,
            target: opts.target.clone(),
            generated_routes: routes,
            generated_jobs: jobs,
            generated_tasks: tasks,
            mode,
        });
    }

    let mut cmd = Command::new("cargo");
    cmd.arg("build").current_dir(&opts.out_dir);
    if !opts.debug {
        cmd.arg("--release");
    }
    if opts.offline {
        cmd.arg("--offline");
    }
    if let Some(ref target) = opts.target {
        cmd.arg("--target").arg(target);
    }

    let output = cmd
        .output()
        .map_err(|e| format!("failed to invoke `cargo build`: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("cargo build failed:\n{stderr}"));
    }

    let exe_suffix = if let Some(ref t) = opts.target {
        if t.contains("windows") { ".exe" } else { "" }
    } else if cfg!(windows) {
        ".exe"
    } else {
        ""
    };
    let bin_path = if let Some(ref t) = opts.target {
        opts.out_dir
            .join("target")
            .join(t)
            .join(&mode)
            .join(format!("{pkg_name}{exe_suffix}"))
    } else {
        opts.out_dir
            .join("target")
            .join(&mode)
            .join(format!("{pkg_name}{exe_suffix}"))
    };

    Ok(ServerBuildResult {
        ok: true,
        strategy: "rust-codegen".to_string(),
        project_dir: opts.out_dir.display().to_string(),
        main_rs: main_rs_path.display().to_string(),
        binary_path: Some(bin_path.display().to_string()),
        stub_used: None,
        sha256: None,
        wasm_ext_count: 0,
        web_asset_count: 0,
        target: opts.target.clone(),
        generated_routes: routes,
        generated_jobs: jobs,
        generated_tasks: tasks,
        mode,
    })
}

/// Unified entry point for `aion build server`:
/// - By default, packages a standalone native binary in <100ms via `AIONBIN1` without requiring
///   `rustc` or `cargo`.
/// - When `opts.codegen_rust` or `opts.generate_only` is set, runs the legacy Rust/Axum Cargo codegen.
pub fn build_server(
    program: &Program,
    opts: &ServerBuildOptions,
) -> Result<ServerBuildResult, String> {
    if opts.codegen_rust || opts.generate_only {
        build_server_native(program, opts)
    } else {
        build_server_standalone(program, opts)
    }
}

pub(crate) fn current_host_triple() -> &'static str {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "aarch64-apple-darwin"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "x86_64-apple-darwin"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "x86_64-unknown-linux-gnu"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "aarch64-unknown-linux-gnu"
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "x86_64-pc-windows-msvc"
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        "aarch64-pc-windows-msvc"
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "aarch64"),
    )))]
    {
        "unknown"
    }
}

fn target_is_host(target: Option<&str>) -> bool {
    match target {
        None => true,
        Some(t) => t.eq_ignore_ascii_case(current_host_triple()),
    }
}

pub(crate) fn target_exe_suffix(target: Option<&str>) -> &'static str {
    if let Some(t) = target {
        if t.contains("windows") {
            ".exe"
        } else {
            ""
        }
    } else if cfg!(windows) {
        ".exe"
    } else {
        ""
    }
}

pub(crate) fn stubs_cache_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|h| {
            PathBuf::from(h)
                .join(".aion")
                .join("stubs")
                .join(env!("CARGO_PKG_VERSION"))
        })
}

const DEFAULT_STUBS_BASE_URL: &str = "https://github.com/GrupoEHO/AION/releases/download";

fn parse_sha256sums_for_file(sums_text: &str, filename: &str) -> Option<String> {
    for line in sums_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if name == filename && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub(crate) fn download_named_stub_to_cache(
    stub_prefix: &str,
    target_name: &str,
    suffix: &str,
    dest_path: &Path,
) -> Result<PathBuf, String> {
    use sha2::{Digest, Sha256};

    let version = env!("CARGO_PKG_VERSION");
    let base = std::env::var("AION_STUBS_BASE_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_STUBS_BASE_URL.to_string());
    let base = base.trim_end_matches('/');
    let filename = format!("{stub_prefix}-{target_name}{suffix}");
    let stub_url = format!("{base}/v{version}/{filename}");
    let sums_url = format!("{base}/v{version}/SHA256SUMS.txt");

    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| format!("failed to initialize HTTP client for stub download: {e}"))?;

    let resp = client
        .get(&stub_url)
        .send()
        .map_err(|e| format!("failed to download `{stub_url}`: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "HTTP {} downloading `{stub_url}`",
            resp.status().as_u16()
        ));
    }
    let bytes = resp
        .bytes()
        .map_err(|e| format!("failed to read `{stub_url}` body: {e}"))?;

    // Verify SHA-256 against SHA256SUMS.txt when available on the release.
    if let Ok(sums_resp) = client.get(&sums_url).send() {
        if sums_resp.status().is_success() {
            if let Ok(sums_text) = sums_resp.text() {
                if let Some(expected) = parse_sha256sums_for_file(&sums_text, &filename) {
                    let digest = Sha256::digest(&bytes);
                    let actual: String = digest.iter().map(|b| format!("{b:02x}")).collect();
                    if actual != expected {
                        return Err(format!(
                            "E_STUB_HASH_MISMATCH: `{filename}` sha256 `{actual}` != expected `{expected}` from `{sums_url}`"
                        ));
                    }
                }
            }
        }
    }

    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create stubs cache dir `{}`: {e}", parent.display()))?;
    }
    let tmp_path = dest_path.with_extension("download.tmp");
    fs::write(&tmp_path, &bytes)
        .map_err(|e| format!("failed to write stub cache `{}`: {e}", tmp_path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o755));
    }
    fs::rename(&tmp_path, dest_path)
        .map_err(|e| format!("failed to finalize stub cache `{}`: {e}", dest_path.display()))?;
    Ok(dest_path.to_path_buf())
}

fn resolve_server_stub(opts: &ServerBuildOptions) -> Result<PathBuf, String> {
    if let Some(ref p) = opts.stub_path {
        if p.is_file() {
            return Ok(p.clone());
        }
        return Err(format!("specified --stub `{}` does not exist", p.display()));
    }
    if let Ok(env_stub) = std::env::var("AION_SERVER_STUB") {
        let p = PathBuf::from(env_stub.trim());
        if p.is_file() {
            return Ok(p);
        }
    }

    let target_name = opts
        .target
        .as_deref()
        .unwrap_or_else(|| current_host_triple());
    let suffix = target_exe_suffix(opts.target.as_deref());

    let cached_candidate = stubs_cache_dir()
        .map(|cache| cache.join(format!("aion-server-stub-{target_name}{suffix}")));
    if let Some(ref candidate) = cached_candidate {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }

    if target_is_host(opts.target.as_deref()) {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let sibling = dir.join(format!("aion-server-stub{suffix}"));
                if sibling.is_file() {
                    return Ok(sibling);
                }
            }
            // Self-stub fallback: `aion` itself detects an appended AIONBIN1 bundle at startup.
            return Ok(exe);
        }
    }

    // For cross-targets not yet cached locally, auto-download from GitHub Releases unless --offline.
    if !opts.offline {
        if let Some(ref dest) = cached_candidate {
            if let Ok(downloaded) =
                download_named_stub_to_cache("aion-server-stub", target_name, suffix, dest)
            {
                return Ok(downloaded);
            }
        }
    }

    let expected = cached_candidate
        .map(|c| c.display().to_string())
        .unwrap_or_else(|| format!("~/.aion/stubs/aion-server-stub-{target_name}{suffix}"));
    Err(format!(
        "no prebuilt server stub found for target `{target_name}`. Place `aion-server-stub-{target_name}{suffix}` at `{expected}`, pass `--stub <path>`, or publish GitHub Release `v{}`.",
        env!("CARGO_PKG_VERSION")
    ))
}

pub(crate) fn collect_wasm_exts_for_program(
    program: &Program,
    ext_dir: Option<&Path>,
) -> Result<Vec<BundledWasmExtInput>, String> {
    let mut search_roots = Vec::new();
    if let Some(extra) = ext_dir {
        search_roots.push(extra.to_path_buf());
    }
    search_roots.push(crate::local_ext_dir());
    if let Some(gdir) = crate::global_ext_dir() {
        search_roots.push(gdir);
    }

    let mut bundled = Vec::new();
    let mut seen = BTreeSet::new();

    for node in &program.nodes {
        let NodeKind::Ext(ext) = &node.kind else {
            continue;
        };
        let mod_id = ext.module_id.as_str();
        let ver_req = ext.version_req.as_str();
        if matches!(
            mod_id,
            "aion/crypto" | "aion/fs" | "aion/http" | "aion/sqlite"
        ) {
            continue;
        }
        let key = format!("{mod_id}@{ver_req}");
        if !seen.insert(key) {
            continue;
        }

        let mut found: Option<(ExtManifest, String, Vec<u8>)> = None;
        for root in &search_roots {
            if let Some(hit) = find_wasm_ext_in_root(root, mod_id, ver_req) {
                found = Some(hit);
                break;
            }
        }
        if let Some((manifest, manifest_json, wasm_bytes)) = found {
            bundled.push(BundledWasmExtInput {
                id: manifest.id,
                ver: manifest.ver,
                manifest_json,
                wasm_bytes,
            });
        }
    }
    Ok(bundled)
}

fn find_wasm_ext_in_root(
    root: &Path,
    mod_id: &str,
    ver_req: &str,
) -> Option<(ExtManifest, String, Vec<u8>)> {
    if !root.is_dir() {
        return None;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let manifest_path = dir.join("manifest.json");
        let wasm_path = dir.join("plugin.wasm");
        if manifest_path.is_file() && wasm_path.is_file() {
            if let Ok(manifest_json) = fs::read_to_string(&manifest_path) {
                if let Ok(manifest) = ExtManifest::from_json_str(&manifest_json) {
                    if manifest.id == mod_id
                        && (manifest.ver == ver_req
                            || manifest.ver.starts_with(&format!("{ver_req}.")))
                    {
                        if let Ok(wasm_bytes) = fs::read(&wasm_path) {
                            return Some((manifest, manifest_json, wasm_bytes));
                        }
                    }
                }
            }
            continue;
        }
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    stack.push(p);
                }
            }
        }
    }
    None
}

pub(crate) fn collect_dir_files_recursive(
    base: &Path,
    cur: &Path,
    out: &mut Vec<BundledWebAssetInput>,
) -> Result<(), String> {
    let entries = fs::read_dir(cur).map_err(|e| format!("read {}: {e}", cur.display()))?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_dir_files_recursive(base, &p, out)?;
        } else if p.is_file() {
            let rel = p
                .strip_prefix(base)
                .map_err(|e| format!("strip_prefix {}: {e}", p.display()))?
                .to_string_lossy()
                .replace('\\', "/");
            let bytes = fs::read(&p).map_err(|e| format!("read {}: {e}", p.display()))?;
            out.push(BundledWebAssetInput {
                rel_path: rel,
                bytes,
            });
        }
    }
    Ok(())
}

fn sign_macos_binary_if_needed(_bin_path: &Path, _target: Option<&str>) -> Result<(), String> {
    // On macOS Apple Silicon, `aion-server-stub` (and `aion`) are already ad-hoc signed by `ld`.
    // Appending the `AIONBIN1` payload after the Mach-O `__LINKEDIT` segment preserves the
    // existing code signature over all executable pages, so the bundled binary executes directly
    // without re-running `codesign` (which would reject trailing data outside `__LINKEDIT`).
    Ok(())
}

/// Packages an AION backend directly into a standalone native executable using `AIONBIN1`,
/// requiring zero Rust/Cargo/C toolchains on the build machine.
pub fn build_server_standalone(
    program: &Program,
    opts: &ServerBuildOptions,
) -> Result<ServerBuildResult, String> {
    let pkg_name = sanitize_ident(&opts.app_name).to_ascii_lowercase();
    let stub = resolve_server_stub(opts)?;
    let suffix = target_exe_suffix(opts.target.as_deref());
    let bin_path = opts.out_dir.join(format!("{pkg_name}{suffix}"));

    let wasm_exts = collect_wasm_exts_for_program(program, opts.ext_dir.as_deref())?;

    let mut web_assets = Vec::new();
    if opts.embed_web {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp_web_dir = std::env::temp_dir().join(format!("aion_embed_web_{uniq}"));
        let web_opts = WebBuildOptions {
            app_name: opts.app_name.clone(),
            version_name: opts.app_version.clone(),
            out_dir: tmp_web_dir.clone(),
            ..WebBuildOptions::default()
        };
        let _ = build_web_bundle(program, &web_opts)?;
        collect_dir_files_recursive(&tmp_web_dir, &tmp_web_dir, &mut web_assets)?;
        let _ = fs::remove_dir_all(&tmp_web_dir);
    }

    let mode = if opts.debug { "debug" } else { "release" }.to_string();
    let default_mode = Some(if opts.debug { "debug" } else { "prod" }.to_string());

    let routes = program
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Api(_)))
        .count();
    let jobs = program
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Job(_)))
        .count();
    let tasks = program
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Task(_)))
        .count();

    let bundle_input = ServerBundleInput {
        app_name: opts.app_name.clone(),
        version: opts.app_version.clone(),
        default_mode,
        program: program.clone(),
        wasm_exts,
        web_assets,
        desktop: None,
    };

    let info = write_bundled_binary(&stub, &bin_path, &bundle_input)?;
    sign_macos_binary_if_needed(&bin_path, opts.target.as_deref())?;

    Ok(ServerBuildResult {
        ok: true,
        strategy: "standalone-bundle".to_string(),
        project_dir: opts.out_dir.display().to_string(),
        main_rs: String::new(),
        binary_path: Some(bin_path.display().to_string()),
        stub_used: Some(stub.display().to_string()),
        sha256: Some(info.sha256),
        wasm_ext_count: info.wasm_ext_count,
        web_asset_count: info.web_asset_count,
        target: opts.target.clone(),
        generated_routes: routes,
        generated_jobs: jobs,
        generated_tasks: tasks,
        mode,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use aion_parser::parse_program;

    #[test]
    fn generates_native_rust_server_for_api_mw_fn_and_models() {
        let src = r#"
#CFG:ENV{API_SECRET}
#EXT:crypto = "aion/crypto@1.0"
#SRV_main:HTTP[port:18082, mode:prod]
#M_Me:Me{user:str, verified:bool}
#MW_auth:PIPE(ctx) {
  let user = ctx.hdr("X-User")
  if LEN(user) == 0 {
    -> ERR(401, "missing")
  }
  ctx.set("user", user) -> NEXT
}
#API_me:#SRV_main.GET["/v1/me", #MW_auth] OUT{#M_Me} {
  {user:ctx.get("user"), verified:true} -> RET
}
"#;
        let prog = parse_program(src).expect("parse");
        let (cargo_toml, main_rs, routes) = generate_server_rust_source(&prog).expect("codegen");
        assert_eq!(routes, 1);
        assert!(cargo_toml.contains("hmac = \"0.12\""));
        assert!(main_rs.contains("struct Me {"));
        assert!(main_rs.contains("fn mw_MW_auth("));
        assert!(main_rs.contains("async fn api_API_me("));
    }

    #[test]
    fn builds_standalone_server_binary_without_cargo_and_embeds_web_opt_in() {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp = std::env::temp_dir().join(format!("aion_standalone_srv_{uniq}"));
        fs::create_dir_all(&tmp).unwrap();
        let fake_stub = tmp.join("fake-stub");
        fs::write(&fake_stub, b"STUB_BYTES_FOR_UNIT_TEST").unwrap();

        let src = r#"
#SRV_main:HTTP[port:18099, mode:prod]
#API_ping:#SRV_main.GET["/v1/ping"] OUT{ok:bool} {
  {ok:true} -> RET
}
#TASK_sync:CLI[flag:"--sync", desc:"One-shot sync"] {
  {synced:true} -> RET
}
#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:#F8FAFC]{#N_txt}
#N_txt:TXT[size:18, weight:700, color:#0F172A]{"Hola"}
"#;
        let prog = parse_program(src).expect("parse");

        // 1. Default: embed_web is false (opt-in).
        let opts_no_web = ServerBuildOptions {
            app_name: "demo_api".to_string(),
            app_version: "1.2.3+4".to_string(),
            out_dir: tmp.join("out_no_web"),
            stub_path: Some(fake_stub.clone()),
            target: Some("x86_64-unknown-linux-musl".to_string()),
            ..ServerBuildOptions::default()
        };
        let res1 = build_server(&prog, &opts_no_web).expect("build standalone without web");
        assert!(res1.ok);
        assert_eq!(res1.strategy, "standalone-bundle");
        assert_eq!(res1.web_asset_count, 0);
        assert_eq!(res1.generated_routes, 1);
        let bin1 = PathBuf::from(res1.binary_path.as_ref().unwrap());
        let loaded1 = aion_runtime_net::read_bundle_from_path(&bin1)
            .unwrap()
            .expect("bundle readable");
        assert_eq!(loaded1.manifest.app_name, "demo_api");
        assert!(loaded1.web_assets.is_empty());

        // 2. Opt-in --embed-web embeds index.html & aion_bundle.json in memory.
        let opts_web = ServerBuildOptions {
            embed_web: true,
            out_dir: tmp.join("out_with_web"),
            ..opts_no_web
        };
        let res2 = build_server(&prog, &opts_web).expect("build standalone with web");
        assert!(res2.ok);
        assert!(res2.web_asset_count >= 2);
        let bin2 = PathBuf::from(res2.binary_path.as_ref().unwrap());
        let loaded2 = aion_runtime_net::read_bundle_from_path(&bin2)
            .unwrap()
            .expect("bundle readable");
        assert!(loaded2.web_assets.contains_key("index.html"));
        assert!(loaded2.web_assets.contains_key("aion_bundle.json"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn generates_http_sqlite_and_native_rust_ext_plugin() {
        let tmp = std::env::temp_dir().join(format!(
            "aion_server_rust_ext_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let plugin_dir = tmp.join("ext/mi-org/sat-cfdi/1.0.0");
        fs::create_dir_all(plugin_dir.join("rust")).unwrap();
        fs::write(
            plugin_dir.join("manifest.json"),
            r#"{
              "abi": 1,
              "id": "mi-org/sat-cfdi",
              "ver": "1.0.0",
              "caps": ["crypto"],
              "errs": ["seal_failed"],
              "fns": {
                "sellar": {
                  "args": [{ "n": "xml", "t": "str" }],
                  "ret": "str",
                  "async": false,
                  "errs": ["seal_failed"]
                }
              },
              "rust": {
                "dependencies": { "quick-xml": "0.36" },
                "sources": ["rust/sat.rs"],
                "module": "sat_cfdi"
              }
            }"#,
        )
        .unwrap();
        fs::write(
            plugin_dir.join("rust/sat.rs"),
            "pub fn sellar(xml: String) -> Result<String, &'static str> { Ok(format!(\"<signed>{xml}</signed>\")) }\n",
        )
        .unwrap();

        let src = r#"
#EXT:db = "aion/sqlite@1.0"
#EXT:http = "aion/http@1.0"
#EXT:sat = "mi-org/sat-cfdi@1.0"
#SRV_main:HTTP[port:18090, mode:prod]
#M_Out:Out{sealed:str, status:i32}
#API_seal:#SRV_main.POST["/v1/seal"] IN{xml:str} OUT{#M_Out} {
  db.open(":memory:") ? ERR(500, "db_err")
  let resp = http.get("https://example.com", {}, 3000) ? ERR(502, "http_err")
  let s = sat.sellar(in.xml) ? ERR(500, "seal_failed")
  {sealed:s, status:resp.status} -> RET
}
"#;
        let prog = parse_program(src).expect("parse");
        let opts = ServerBuildOptions {
            app_name: "sat_api".to_string(),
            out_dir: tmp.join("out"),
            generate_only: true,
            ext_dir: Some(tmp.join("ext")),
            ..Default::default()
        };
        let res = build_server_native(&prog, &opts).expect("build_server_native");
        assert!(res.ok);
        let cargo = fs::read_to_string(tmp.join("out/Cargo.toml")).unwrap();
        let main_rs = fs::read_to_string(tmp.join("out/src/main.rs")).unwrap();
        let ext_rs = fs::read_to_string(tmp.join("out/src/sat_cfdi.rs")).unwrap();
        assert!(cargo.contains("reqwest ="));
        assert!(cargo.contains("rusqlite ="));
        assert!(cargo.contains("quick-xml = \"0.36\""));
        assert!(main_rs.contains("mod sat_cfdi;"));
        assert!(main_rs.contains("sat_cfdi::sellar("));
        assert!(main_rs.contains("aion_http_send("));
        assert!(main_rs.contains("aion_sqlite_open("));
        assert!(ext_rs.contains("pub fn sellar("));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn aot_server_prunes_unused_extractors_caches_cors_and_borrows_in_loops() {
        let quote_src = r#"
#SRV_main:HTTP[port:18081, mode:prod]
#M_Quote:Quote{sku:str, qty:i32, total:f64}
#FN_calc(sku:str, qty:i32, price:f64) -> #M_Quote {
  let tot = ROUND(qty * price, 2)
  {sku:sku, qty:qty, total:tot} -> RET
}
#API_quote:#SRV_main.POST["/v1/quote"] IN{sku:str, qty:i32, price:f64} OUT{#M_Quote} {
  let clean = UPPER(TRIM(in.sku))
  if LEN(clean) == 0 {
    -> ERR(400, "invalid")
  }
  #FN_calc(clean, in.qty, in.price) -> RET
}
"#;
        let prog = parse_program(quote_src).expect("parse quote");
        let (cargo_toml, main_rs, routes) = generate_server_rust_source(&prog).expect("codegen quote");
        assert_eq!(routes, 1);
        assert!(cargo_toml.contains("lto = \"thin\""));
        assert!(cargo_toml.contains("codegen-units = 1"));
        assert!(cargo_toml.contains("panic = \"abort\""));
        assert!(main_rs.contains("async fn api_API_quote(\n    Json(input): Json<In_API_quote>,\n)"));
        assert!(!main_rs.contains("let mut ctx = AionCtx"));
        assert!(!main_rs.contains("State(state): State<AppState>"));
        assert!(!main_rs.contains("Path(params): Path<HashMap<String, String>>"));
        assert!(!main_rs.contains("Query(query): Query<HashMap<String, String>>"));
        assert!(main_rs.contains("static AION_CORS_POLICY:"));
        assert!(main_rs.contains("async fn aion_run_with_lazy_timeout("));
        assert!(main_rs.contains("(input.sku.as_str()).trim()).to_uppercase()"));

        let order_src = r#"
#SRV_main:HTTP[port:18084, mode:prod]
#M_LineItem:LineItem{sku:str, qty:i32, price:f64}
#M_Out:Out{accepted:i32, skus:list<str>}
#API_process:#SRV_main.POST["/v1/orders/process"] IN{items:list<#M_LineItem>} OUT{#M_Out} {
  let mut accepted = 0
  let mut skus = []
  for item in in.items {
    let sku = UPPER(TRIM(item.sku))
    if REGEX_MATCH(sku, "^[A-Z]{2,4}-[0-9]{3,5}$") && item.qty > 0 {
      accepted = accepted + 1
      skus = LIST_PUSH(skus, sku)
    }
  }
  {accepted:accepted, skus:skus} -> RET
}
"#;
        let order_prog = parse_program(order_src).expect("parse order");
        let (_, order_rs, _) = generate_server_rust_source(&order_prog).expect("codegen order");
        assert!(order_rs.contains("for item in &input.items {"));
        assert!(order_rs.contains("skus.push(sku.clone());"));
        assert!(order_rs.contains("aion_re_0().is_match(sku.as_str())"));
    }
}
