mod analysis;
mod bundle;

pub use analysis::{EmbeddedServerBundle, has_local_http_backend};
pub use bundle::*;
use analysis::*;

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
    FnResult,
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
    fallible_fns: BTreeSet<String>,       // #FN_id that return AionResult<T>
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
            fallible_fns: BTreeSet::new(),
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
                let mut is_fallible = self.fallible_fns.contains(fn_id);
                scan_fn_effects_in_stmts(
                    &fn_node.body,
                    &self.ext_aliases,
                    &self.rust_plugins,
                    &self.async_fns,
                    &self.ctx_fns,
                    &self.fallible_fns,
                    &mut is_async,
                    &mut needs_ctx,
                    &mut is_fallible,
                );
                if is_async && self.async_fns.insert(fn_id.clone()) {
                    changed = true;
                }
                if needs_ctx && self.ctx_fns.insert(fn_id.clone()) {
                    changed = true;
                }
                if is_fallible && self.fallible_fns.insert(fn_id.clone()) {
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
                BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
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
                                ("aion/crypto", "hmac_sha256_hex" | "hmac_sha256_b64" | "sha256_hex" | "encrypt_aes_256_gcm" | "decrypt_aes_256_gcm") => RType::Str,
                                ("aion/crypto", "verify_hmac_sha256") => RType::Bool,
                                ("aion/crypto", "assert_hmac_sha256") => RType::Void,
                                ("aion/crypto", "derive_key_pbkdf2_sha256" | "generate_random_bytes") => RType::Value,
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
                        | "BASE64_ENCODE" | "CSV_STRINGIFY" => RType::Str,
                        "LEN" | "COUNT" | "TO_INT" | "RAND_INT" => RType::I32,
                        "ROUND" | "ABS" | "FLOOR" | "CEIL" | "MIN" | "MAX" | "CLAMP"
                        | "SQRT" | "POW" | "HYPOT" | "SIN" | "COS" | "TAN" | "ASIN" | "ACOS"
                        | "ATAN" | "ATAN2" | "LN" | "LOG10" | "EXP" | "LERP" | "SIGN"
                        | "RAD" | "DEG" | "PI" | "AVG"
                        | "DATE_PARSE" | "PARSE_DATE" | "DATE_ADD" | "DATE_DIFF" | "RAND"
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
                        | BinaryOp::Mod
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
                if matches!(op, BinaryOp::Mod) {
                    return Ok(if matches!(num_target, Some(RType::F64)) {
                        format!("{{ let __r = {rc}; if __r == 0.0 {{ 0.0 }} else {{ {lc} % __r }} }}")
                    } else {
                        format!("{{ let __r = {rc}; if __r == 0 {{ 0 }} else {{ {lc} % __r }} }}")
                    });
                }
                let sym = match op {
                    BinaryOp::Add => "+",
                    BinaryOp::Sub => "-",
                    BinaryOp::Mul => "*",
                    BinaryOp::Div => "/",
                    BinaryOp::Mod => unreachable!(),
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
                        let try_suffix = if self.fallible_fns.contains(fn_id.as_str()) {
                            "?"
                        } else {
                            ""
                        };
                        return Ok(format!("{fname}({}){await_suffix}{try_suffix}", parts.join(", ")));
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
            ("aion/crypto", "hmac_sha256_hex") => {
                let data = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let secret = self.emit_str_ref(&args[1], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("aion_crypto_hmac_hex({data}, {secret})"))
            }
            ("aion/crypto", "hmac_sha256_b64") => {
                let data = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let secret = self.emit_str_ref(&args[1], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("aion_crypto_hmac_b64({data}, {secret})"))
            }
            ("aion/crypto", "assert_hmac_sha256") => {
                let data = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let secret = self.emit_str_ref(&args[1], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let sig = self.emit_str_ref(&args[2], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let enc = self.emit_str_ref(&args[3], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("aion_crypto_assert_hmac({data}, {secret}, {sig}, {enc})"))
            }
            ("aion/crypto", "verify_hmac_sha256") => {
                let data = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let secret = self.emit_str_ref(&args[1], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let sig = self.emit_str_ref(&args[2], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let enc = self.emit_str_ref(&args[3], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("aion_crypto_verify_hmac({data}, {secret}, {sig}, {enc})"))
            }
            ("aion/crypto", "sha256_hex") => {
                let data = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("aion_crypto_sha256_hex({data})"))
            }
            ("aion/crypto", "derive_key_pbkdf2_sha256") => {
                let secret = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let salt = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Value), ctx_ident, in_fn, borrowed_locals)?;
                let iters = self.emit_expr(&args[2], locals, in_fields, Some(&RType::I32), ctx_ident, in_fn, borrowed_locals)?;
                let klen = self.emit_expr(&args[3], locals, in_fields, Some(&RType::I32), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!(
                    "aion_crypto_derive_key_pbkdf2_sha256({secret}, &serde_json::json!({salt}), {iters}, {klen})"
                ))
            }
            ("aion/crypto", "encrypt_aes_256_gcm") => {
                let pt = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let key = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Value), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!(
                    "aion_crypto_encrypt_aes_256_gcm({pt}, &serde_json::json!({key}))"
                ))
            }
            ("aion/crypto", "decrypt_aes_256_gcm") => {
                let ct = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let key = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Value), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!(
                    "aion_crypto_decrypt_aes_256_gcm({ct}, &serde_json::json!({key}))"
                ))
            }
            ("aion/crypto", "generate_random_bytes") => {
                let len = self.emit_expr(&args[0], locals, in_fields, Some(&RType::I32), ctx_ident, in_fn, borrowed_locals)?;
                Ok(format!("aion_crypto_generate_random_bytes({len})"))
            }
            ("aion/fs", _) => {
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
                match func {
                    "exists" => Ok(format!("aion_fs_exists({})", sargs[0])),
                    "read_text" => Ok(format!("aion_fs_read_text(&state.fs_lock, {})", sargs[0])),
                    "write_text" => Ok(format!(
                        "aion_fs_write_text(&state.fs_lock, {}, {})",
                        sargs[0], sargs[1]
                    )),
                    "append_line" => Ok(format!(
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
            "PARSE_DATE" | "DATE_PARSE" => {
                let v = self.emit_str_ref(&args[0], locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                let fmt = if let Some(f) = args.get(1) {
                    let fs = self.emit_str_ref(f, locals, in_fields, ctx_ident, in_fn, borrowed_locals)?;
                    format!("Some({fs})")
                } else {
                    "None".to_string()
                };
                Ok(format!("(aion_parse_date({v}, {fmt}) as f64)"))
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
        let in_fn = matches!(ret_mode, RetMode::FnValue | RetMode::FnResult);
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
                            RetMode::FnResult => {
                                out.push_str(&format!("{pad}return Ok({ec});\n"));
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
        Ok(format!("return Err(aion_err({status}, {msg}))"))
    }
}


#[cfg(test)]
mod tests;
