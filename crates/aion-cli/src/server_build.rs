use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use aion_ast::{
    AionType, ApiNode, ApiOutput, BinaryOp, ErrAction, Expr, ExprKind, ExtNode, FlowControl,
    FnNode, HttpMethod, JobNode, ModelNode, NodeId, NodeKind, Program, PropValue, Stmt, TaskNode,
};
use aion_ext::{ExtManifest, RustExtSpec};
use serde::Serialize;

#[derive(Debug, Clone)]
pub struct ServerBuildOptions {
    pub app_name: String,
    pub out_dir: PathBuf,
    pub debug: bool,
    pub generate_only: bool,
    pub target: Option<String>,
    pub offline: bool,
    pub ext_dir: Option<PathBuf>,
}

impl Default for ServerBuildOptions {
    fn default() -> Self {
        Self {
            app_name: "aion_server".to_string(),
            out_dir: PathBuf::from("dist/server"),
            debug: false,
            generate_only: false,
            target: None,
            offline: false,
            ext_dir: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ServerBuildResult {
    pub ok: bool,
    pub project_dir: String,
    pub main_rs: String,
    pub binary_path: Option<String>,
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
            AionType::Str => RType::Str,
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
            regex_literals: BTreeMap::new(),
            uses_crypto,
            uses_fs,
            uses_http,
            uses_sqlite,
            uses_regex: false,
        };
        ctx.scan_regexes();
        ctx.analyze_fns();
        Ok(ctx)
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
                                "hdr" | "param" | "query" | "raw_body_str" => RType::Str,
                                "is_cancelled" => RType::Bool,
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
                        | "REGEX_REPLACE" | "UID" | "JSON_STRINGIFY" | "FMT_DATE" => RType::Str,
                        "LEN" | "COUNT" | "TO_INT" => RType::I32,
                        "ROUND" | "ABS" | "FLOOR" | "CEIL" | "MIN" | "MAX" | "CLAMP"
                        | "TO_FLOAT" | "NOW" => RType::F64,
                        "CONTAINS" | "REGEX_MATCH" => RType::Bool,
                        "SPLIT" | "REGEX_FIND" => RType::List(Box::new(RType::Str)),
                        "FILTER" | "FILTER_CONTAINS" | "SORT_BY" => {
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

    fn emit_expr(
        &self,
        expr: &Expr,
        locals: &HashMap<String, RType>,
        in_fields: &HashMap<String, RType>,
        expected: Option<&RType>,
        ctx_ident: &str,
        in_fn: bool,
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
                match (&ty, expected) {
                    (RType::I32, Some(RType::F64)) => Ok(format!("({rname} as f64)")),
                    (RType::Value, Some(RType::Str)) => Ok(format!("aion_val_to_str(&{rname})")),
                    (RType::Value, Some(RType::I32)) => Ok(format!("aion_val_as_i32(&{rname})")),
                    (RType::Value, Some(RType::F64)) => Ok(format!("aion_val_as_f64(&{rname})")),
                    (RType::Value, Some(RType::Bool)) => Ok(format!("aion_val_as_bool(&{rname})")),
                    (RType::I32 | RType::F64 | RType::Bool, _) => Ok(rname),
                    _ => Ok(format!("{rname}.clone()")),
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
                        self.emit_expr(object, locals, in_fields, None, ctx_ident, in_fn)?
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
                let obj_code = self.emit_expr(object, locals, in_fields, None, ctx_ident, in_fn)?;
                match expected {
                    Some(RType::Str) => Ok(format!("aion_val_to_str(&{obj_code}[{:?}])", field)),
                    Some(RType::I32) => Ok(format!("aion_val_as_i32(&{obj_code}[{:?}])", field)),
                    Some(RType::F64) => Ok(format!("aion_val_as_f64(&{obj_code}[{:?}])", field)),
                    Some(RType::Bool) => Ok(format!("aion_val_as_bool(&{obj_code}[{:?}])", field)),
                    _ => Ok(format!("{obj_code}[{:?}].clone()", field)),
                }
            }
            ExprKind::Not(inner) => {
                let c = self.emit_expr(inner, locals, in_fields, Some(&RType::Bool), ctx_ident, in_fn)?;
                Ok(format!("(!({c}))"))
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let c = self.emit_expr(cond, locals, in_fields, Some(&RType::Bool), ctx_ident, in_fn)?;
                let t = self.emit_expr(then_expr, locals, in_fields, expected, ctx_ident, in_fn)?;
                let e = self.emit_expr(else_expr, locals, in_fields, expected, ctx_ident, in_fn)?;
                Ok(format!("(if {c} {{ {t} }} else {{ {e} }})"))
            }
            ExprKind::Binary { op, left, right } => {
                let lt = self.infer_expr_type(left, locals, in_fields);
                let rt = self.infer_expr_type(right, locals, in_fields);
                if matches!(op, BinaryOp::Add) && (lt == RType::Str || rt == RType::Str) {
                    let lc = self.emit_expr(left, locals, in_fields, None, ctx_ident, in_fn)?;
                    let rc = self.emit_expr(right, locals, in_fields, None, ctx_ident, in_fn)?;
                    return Ok(format!("format!(\"{{}}{{}}\", {lc}, {rc})"));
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
                ) && (lt == RType::F64 || rt == RType::F64)
                {
                    Some(RType::F64)
                } else {
                    None
                };
                let lc = self.emit_expr(left, locals, in_fields, num_target.as_ref(), ctx_ident, in_fn)?;
                let rc = self.emit_expr(right, locals, in_fields, num_target.as_ref(), ctx_ident, in_fn)?;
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
                    parts.push(self.emit_expr(it, locals, in_fields, inner_exp, ctx_ident, in_fn)?);
                }
                Ok(format!("vec![{}]", parts.join(", ")))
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
                                self.emit_expr(ex, locals, in_fields, Some(&fty), ctx_ident, in_fn)?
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
                    let vc = self.emit_expr(v, locals, in_fields, None, ctx_ident, in_fn)?;
                    parts.push(format!("{:?}: {}", k, vc));
                }
                Ok(format!("serde_json::json!({{ {} }})", parts.join(", ")))
            }
            ExprKind::Call { callee, args } => {
                // 1. `ctx.<method>` or `<ext>.<fn>`
                if let ExprKind::Member { object, field } = &callee.kind {
                    if let ExprKind::Ident(target) = &object.kind {
                        if target == ctx_ident || target == "ctx" {
                            return self.emit_ctx_call(field, args, locals, in_fields, ctx_ident, in_fn);
                        }
                        if let Some(mod_id) = self.ext_aliases.get(target) {
                            return self.emit_ext_call(
                                mod_id, field, args, locals, in_fields, ctx_ident, in_fn,
                            );
                        }
                    }
                }
                // 2. `#FN_<name>(...)`
                if let ExprKind::NodeRef(fn_id) = &callee.kind {
                    if let Some(fn_node) = self.fns.get(fn_id.as_str()) {
                        let fname = format!("fn_{}", sanitize_ident(fn_id.as_str().trim_start_matches('#')));
                        let mut parts = vec!["&state".to_string()];
                        if self.ctx_fns.contains(fn_id.as_str()) {
                            parts.push("&ctx".to_string());
                        }
                        for (idx, p) in fn_node.params.iter().enumerate() {
                            let pty = RType::from_aion(&p.ty, &self.model_names);
                            let ac = if let Some(a) = args.get(idx) {
                                self.emit_expr(a, locals, in_fields, Some(&pty), ctx_ident, in_fn)?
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
                    return self.emit_std_call(fname, args, locals, in_fields, ctx_ident, in_fn);
                }
                Err(format!("unsupported call in `aion build server` at line {}", expr.span.line))
            }
        }
    }

    fn emit_ctx_call(
        &self,
        method: &str,
        args: &[Expr],
        locals: &HashMap<String, RType>,
        in_fields: &HashMap<String, RType>,
        ctx_ident: &str,
        in_fn: bool,
    ) -> Result<String, String> {
        let a0 = if let Some(a) = args.first() {
            self.emit_expr(a, locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?
        } else {
            "String::new()".to_string()
        };
        match method {
            "hdr" => Ok(format!("ctx.hdr(&{a0})")),
            "param" => Ok(format!("ctx.param(&{a0})")),
            "query" => Ok(format!("ctx.query(&{a0})")),
            "get" => Ok(format!("ctx.get(&{a0})")),
            "set" => {
                let a1 = if let Some(a) = args.get(1) {
                    self.emit_expr(a, locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?
                } else {
                    "String::new()".to_string()
                };
                Ok(format!("ctx.set({a0}, {a1})"))
            }
            "raw_body" => Ok("ctx.raw_body.to_vec()".to_string()),
            "raw_body_str" => Ok("String::from_utf8_lossy(&ctx.raw_body).into_owned()".to_string()),
            "is_cancelled" => Ok("ctx.is_cancelled()".to_string()),
            other => Err(format!("unsupported ctx.{other} in `aion build server`")),
        }
    }

    fn emit_ext_call(
        &self,
        mod_id: &str,
        func: &str,
        args: &[Expr],
        locals: &HashMap<String, RType>,
        in_fields: &HashMap<String, RType>,
        ctx_ident: &str,
        in_fn: bool,
    ) -> Result<String, String> {
        if let Some(rp) = self.rust_plugins.get(mod_id) {
            let sig = rp.manifest.fns.get(func);
            let mut emitted = Vec::new();
            for (idx, a) in args.iter().enumerate() {
                let exp = sig
                    .and_then(|s| s.args.get(idx))
                    .and_then(|arg| AionType::parse(&arg.t).ok())
                    .map(|t| RType::from_aion(&t, &self.model_names));
                emitted.push(self.emit_expr(a, locals, in_fields, exp.as_ref(), ctx_ident, in_fn)?);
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
                    sargs.push(self.emit_expr(
                        a,
                        locals,
                        in_fields,
                        Some(&RType::Str),
                        ctx_ident,
                        in_fn,
                    )?);
                }
                match (mod_id, func) {
                    ("aion/crypto", "hmac_sha256_hex") => {
                        Ok(format!("aion_crypto_hmac_hex(&{}, &{})", sargs[0], sargs[1]))
                    }
                    ("aion/crypto", "assert_hmac_sha256") => Ok(format!(
                        "aion_crypto_assert_hmac(&{}, &{}, &{}, &{})",
                        sargs[0], sargs[1], sargs[2], sargs[3]
                    )),
                    ("aion/crypto", "verify_hmac_sha256") => Ok(format!(
                        "aion_crypto_verify_hmac(&{}, &{}, &{}, &{})",
                        sargs[0], sargs[1], sargs[2], sargs[3]
                    )),
                    ("aion/crypto", "sha256_hex") => {
                        Ok(format!("aion_crypto_sha256_hex(&{})", sargs[0]))
                    }
                    ("aion/fs", "exists") => Ok(format!("aion_fs_exists(&{})", sargs[0])),
                    ("aion/fs", "read_text") => {
                        Ok(format!("aion_fs_read_text(&state.fs_lock, &{})", sargs[0]))
                    }
                    ("aion/fs", "write_text") => Ok(format!(
                        "aion_fs_write_text(&state.fs_lock, &{}, &{})",
                        sargs[0], sargs[1]
                    )),
                    ("aion/fs", "append_line") => Ok(format!(
                        "aion_fs_append_line(&state.fs_lock, &{}, &{})",
                        sargs[0], sargs[1]
                    )),
                    _ => Err(format!(
                        "unsupported `#EXT` call `{mod_id}.{func}` in `aion build server`"
                    )),
                }
            }
            ("aion/http", "get" | "delete") => {
                let url = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                let hdrs = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Value), ctx_ident, in_fn)?;
                let tmo = self.emit_expr(&args[2], locals, in_fields, Some(&RType::I32), ctx_ident, in_fn)?;
                let method = func.to_ascii_uppercase();
                Ok(format!(
                    "aion_http_send(&state.http_client, {method:?}, &{url}, &{hdrs}, None, {tmo}).await"
                ))
            }
            ("aion/http", "post" | "put" | "patch") => {
                let url = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                let hdrs = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Value), ctx_ident, in_fn)?;
                let body = self.emit_expr(&args[2], locals, in_fields, Some(&RType::Value), ctx_ident, in_fn)?;
                let tmo = self.emit_expr(&args[3], locals, in_fields, Some(&RType::I32), ctx_ident, in_fn)?;
                let method = func.to_ascii_uppercase();
                Ok(format!(
                    "aion_http_send(&state.http_client, {method:?}, &{url}, &{hdrs}, Some(serde_json::json!({body})), {tmo}).await"
                ))
            }
            ("aion/sqlite", "open") => {
                let p = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                Ok(format!("aion_sqlite_open(&state.sqlite, &{p})"))
            }
            ("aion/sqlite", "exec") => {
                let sql = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                let params = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Value), ctx_ident, in_fn)?;
                Ok(format!(
                    "aion_sqlite_exec(&state.sqlite, &{sql}, &serde_json::json!({params}))"
                ))
            }
            ("aion/sqlite", "query") => {
                let sql = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                let params = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Value), ctx_ident, in_fn)?;
                Ok(format!(
                    "aion_sqlite_query(&state.sqlite, &{sql}, &serde_json::json!({params}))"
                ))
            }
            ("aion/sqlite", "query_one") => {
                let sql = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                let params = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Value), ctx_ident, in_fn)?;
                Ok(format!(
                    "aion_sqlite_query_one(&state.sqlite, &{sql}, &serde_json::json!({params}))"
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

    fn emit_std_call(
        &self,
        fname: &str,
        args: &[Expr],
        locals: &HashMap<String, RType>,
        in_fields: &HashMap<String, RType>,
        ctx_ident: &str,
        in_fn: bool,
    ) -> Result<String, String> {
        match fname {
            "TRIM" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                Ok(format!("{a}.trim().to_string()"))
            }
            "UPPER" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                Ok(format!("{a}.to_uppercase()"))
            }
            "LOWER" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                Ok(format!("{a}.to_lowercase()"))
            }
            "LEN" | "COUNT" => {
                let ty = self.infer_expr_type(&args[0], locals, in_fields);
                let a = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn)?;
                if ty == RType::Value {
                    Ok(format!("aion_val_len(&{a})"))
                } else {
                    Ok(format!("({a}.len() as i32)"))
                }
            }
            "CONTAINS" => {
                let hty = self.infer_expr_type(&args[0], locals, in_fields);
                let h = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn)?;
                let n = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                if hty == RType::Value {
                    Ok(format!("aion_val_contains(&{h}, &{n})"))
                } else {
                    Ok(format!("{h}.contains(&{n})"))
                }
            }
            "SPLIT" => {
                let s = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                let sep = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                Ok(format!("{s}.split(&{sep}).map(|p| p.to_string()).collect::<Vec<String>>()"))
            }
            "JOIN" => {
                let list = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn)?;
                let sep = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                Ok(format!("{list}.join(&{sep})"))
            }
            "REPLACE" => {
                let s = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                let from = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                let to = self.emit_expr(&args[2], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                Ok(format!("{s}.replace(&{from}, &{to})"))
            }
            "ROUND" => {
                let n = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn)?;
                let dec = if let Some(d) = args.get(1) {
                    self.emit_expr(d, locals, in_fields, Some(&RType::I32), ctx_ident, in_fn)?
                } else {
                    "0_i32".to_string()
                };
                Ok(format!("aion_round({n}, {dec})"))
            }
            "REGEX_MATCH" => {
                let txt = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                if let ExprKind::Str(pat) = &args[1].kind {
                    if let Some(re_fn) = self.regex_literals.get(pat) {
                        return Ok(format!("{re_fn}().is_match(&{txt})"));
                    }
                }
                let pat = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                Ok(format!("regex::Regex::new(&{pat}).map(|r| r.is_match(&{txt})).unwrap_or(false)"))
            }
            "REGEX_REPLACE" => {
                let txt = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                let rep = self.emit_expr(&args[2], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                if let ExprKind::Str(pat) = &args[1].kind {
                    if let Some(re_fn) = self.regex_literals.get(pat) {
                        return Ok(format!("{re_fn}().replace_all(&{txt}, {rep}.as_str()).into_owned()"));
                    }
                }
                let pat = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                Ok(format!("regex::Regex::new(&{pat}).map(|r| r.replace_all(&{txt}, {rep}.as_str()).into_owned()).unwrap_or({txt})"))
            }
            "REGEX_FIND" => {
                let txt = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                if let ExprKind::Str(pat) = &args[1].kind {
                    if let Some(re_fn) = self.regex_literals.get(pat) {
                        return Ok(format!(
                            "{re_fn}().find_iter(&{txt}).map(|m| m.as_str().to_string()).collect::<Vec<String>>()"
                        ));
                    }
                }
                let pat = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                Ok(format!(
                    "regex::Regex::new(&{pat}).map(|r| r.find_iter(&{txt}).map(|m| m.as_str().to_string()).collect::<Vec<String>>()).unwrap_or_default()"
                ))
            }
            "LIST_PUSH" => {
                let list = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn)?;
                let elem = self.emit_expr(&args[1], locals, in_fields, None, ctx_ident, in_fn)?;
                Ok(format!("{{ let mut __v = {list}; __v.push({elem}); __v }}"))
            }
            "TO_STR" => {
                let ty = self.infer_expr_type(&args[0], locals, in_fields);
                let a = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn)?;
                if ty == RType::Value {
                    Ok(format!("aion_val_to_str(&{a})"))
                } else {
                    Ok(format!("format!(\"{{}}\", {a})"))
                }
            }
            "TO_INT" => {
                let ty = self.infer_expr_type(&args[0], locals, in_fields);
                let a = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn)?;
                match ty {
                    RType::I32 | RType::F64 => Ok(format!("({a} as i32)")),
                    RType::Str => Ok(format!("({a}.trim().parse::<f64>().unwrap_or(0.0).trunc() as i32)")),
                    RType::Value => Ok(format!("aion_val_as_i32(&{a})")),
                    _ => Ok(format!("aion_val_as_i32(&serde_json::json!({a}))")),
                }
            }
            "TO_FLOAT" => {
                let ty = self.infer_expr_type(&args[0], locals, in_fields);
                let a = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn)?;
                match ty {
                    RType::I32 | RType::F64 => Ok(format!("({a} as f64)")),
                    RType::Str => Ok(format!("{a}.trim().parse::<f64>().unwrap_or(0.0)")),
                    RType::Value => Ok(format!("aion_val_as_f64(&{a})")),
                    _ => Ok(format!("aion_val_as_f64(&serde_json::json!({a}))")),
                }
            }
            "ABS" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn)?;
                Ok(format!("{a}.abs()"))
            }
            "FLOOR" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn)?;
                Ok(format!("{a}.floor()"))
            }
            "CEIL" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn)?;
                Ok(format!("{a}.ceil()"))
            }
            "MIN" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn)?;
                let b = self.emit_expr(&args[1], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn)?;
                Ok(format!("{a}.min({b})"))
            }
            "MAX" => {
                let a = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn)?;
                let b = self.emit_expr(&args[1], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn)?;
                Ok(format!("{a}.max({b})"))
            }
            "CLAMP" => {
                let v = self.emit_expr(&args[0], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn)?;
                let lo = self.emit_expr(&args[1], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn)?;
                let hi = self.emit_expr(&args[2], locals, in_fields, Some(&RType::F64), ctx_ident, in_fn)?;
                Ok(format!("{v}.clamp({lo}, {hi})"))
            }
            "LOG" => {
                let msg = if let Some(m) = args.first() {
                    let mc = self.emit_expr(m, locals, in_fields, None, ctx_ident, in_fn)?;
                    format!("serde_json::json!({mc})")
                } else {
                    "serde_json::Value::String(String::new())".to_string()
                };
                let lvl = if let Some(l) = args.get(1) {
                    self.emit_expr(l, locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?
                } else {
                    "\"INFO\".to_string()".to_string()
                };
                Ok(format!("aion_log(&{msg}, &{lvl})"))
            }
            "SLEEP" => {
                let ms = if let Some(a) = args.first() {
                    self.emit_expr(a, locals, in_fields, Some(&RType::I32), ctx_ident, in_fn)?
                } else {
                    "0_i32".to_string()
                };
                Ok(format!("aion_sleep(&ctx.cancel, {ms}).await"))
            }
            "UID" => Ok("aion_uid()".to_string()),
            "NOW" => Ok("aion_now()".to_string()),
            "JSON_PARSE" => {
                let raw = self.emit_expr(&args[0], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                Ok(format!(
                    "serde_json::from_str::<serde_json::Value>(&{raw}).unwrap_or(serde_json::Value::Null)"
                ))
            }
            "JSON_STRINGIFY" => {
                let v = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn)?;
                Ok(format!("serde_json::to_string(&{v}).unwrap_or_default()"))
            }
            "MAP_GET" => {
                let m = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn)?;
                let k = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                let def = if let Some(d) = args.get(2) {
                    let dc = self.emit_expr(d, locals, in_fields, None, ctx_ident, in_fn)?;
                    format!("serde_json::json!({dc})")
                } else {
                    "serde_json::Value::Null".to_string()
                };
                Ok(format!("aion_map_get(&serde_json::json!({m}), &{k}, {def})"))
            }
            "FMT_DATE" => {
                let v = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn)?;
                let fmt = if let Some(f) = args.get(1) {
                    self.emit_expr(f, locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?
                } else {
                    "\"YYYY-MM-DD HH:mm\".to_string()".to_string()
                };
                Ok(format!("aion_fmt_date(&serde_json::json!({v}), &{fmt})"))
            }
            "FILTER" => {
                let list = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn)?;
                let field = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                let val = self.emit_expr(&args[2], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                Ok(format!("aion_filter(&serde_json::json!({list}), &{field}, &{val})"))
            }
            "FILTER_CONTAINS" => {
                let list = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn)?;
                let field = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                let q = self.emit_expr(&args[2], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                Ok(format!("aion_filter_contains(&serde_json::json!({list}), &{field}, &{q})"))
            }
            "SORT_BY" => {
                let list = self.emit_expr(&args[0], locals, in_fields, None, ctx_ident, in_fn)?;
                let field = self.emit_expr(&args[1], locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?;
                let dir = if let Some(d) = args.get(2) {
                    self.emit_expr(d, locals, in_fields, Some(&RType::Str), ctx_ident, in_fn)?
                } else {
                    "\"asc\".to_string()".to_string()
                };
                Ok(format!("aion_sort_by(&serde_json::json!({list}), &{field}, &{dir})"))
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
                    )?;
                    let mut_kw = if *mutable { "mut " } else { "" };
                    let rname = rust_ident(name);
                    if let Some(err_act) = fallback_err {
                        let err_ret = self.emit_err_return(err_act, locals, in_fields, ctx_ident, in_fn)?;
                        out.push_str(&format!(
                            "{pad}let {mut_kw}{rname} = match {val_code} {{ Ok(__v) => __v, Err(_) => {err_ret} }};\n"
                        ));
                    } else {
                        out.push_str(&format!("{pad}let {mut_kw}{rname} = {val_code};\n"));
                    }
                    locals.insert(name.clone(), inferred);
                }
                Stmt::Assign { name, value, .. } => {
                    // Fast path: `xs = LIST_PUSH(xs, elem)` -> `xs.push(elem);`
                    if let ExprKind::Call { callee, args } = &value.kind {
                        if args.len() == 2 {
                            if let (ExprKind::Ident(fname), ExprKind::Ident(target)) =
                                (&callee.kind, &args[0].kind)
                            {
                                if fname == "LIST_PUSH" && target == name {
                                    let elem_code = self.emit_expr(
                                        &args[1], locals, in_fields, None, ctx_ident, in_fn,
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
                    let val_code = self.emit_expr(value, locals, in_fields, expected, ctx_ident, in_fn)?;
                    out.push_str(&format!("{pad}{} = {val_code};\n", rust_ident(name)));
                }
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                    ..
                } => {
                    let c = self.emit_expr(cond, locals, in_fields, Some(&RType::Bool), ctx_ident, in_fn)?;
                    out.push_str(&format!("{pad}if {c} {{\n"));
                    let mut then_locals = locals.clone();
                    self.emit_stmts(
                        then_body,
                        &mut then_locals,
                        in_fields,
                        ret_ty,
                        ctx_ident,
                        ret_mode,
                        indent + 4,
                        out,
                    )?;
                    if let Some(eb) = else_body {
                        out.push_str(&format!("{pad}}} else {{\n"));
                        let mut else_locals = locals.clone();
                        self.emit_stmts(
                            eb,
                            &mut else_locals,
                            in_fields,
                            ret_ty,
                            ctx_ident,
                            ret_mode,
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
                    let raw_iter_code =
                        self.emit_expr(iter, locals, in_fields, None, ctx_ident, in_fn)?;
                    let iter_code = if iter_ty == RType::Value {
                        format!("aion_iter_values(&({raw_iter_code}))")
                    } else {
                        raw_iter_code
                    };
                    let ritem = rust_ident(item);
                    let mut loop_locals = locals.clone();
                    loop_locals.insert(item.clone(), elem_ty);
                    if let Some(idx_name) = index {
                        let ridx = rust_ident(idx_name);
                        loop_locals.insert(idx_name.clone(), RType::I32);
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
                        let err_ret =
                            self.emit_err_return(err_act, locals, in_fields, ctx_ident, in_fn)?;
                        out.push_str(&format!("{pad}{err_ret};\n"));
                    }
                    Some(FlowControl::Next) => {
                        if !matches!(expr.kind, ExprKind::Null) {
                            let ec = self.emit_expr(expr, locals, in_fields, None, ctx_ident, in_fn)?;
                            if let Some(err_act) = fallback_err {
                                let err_ret = self.emit_err_return(
                                    err_act, locals, in_fields, ctx_ident, in_fn,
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
                        let ec = self.emit_expr(expr, locals, in_fields, None, ctx_ident, in_fn)?;
                        if let Some(err_act) = fallback_err {
                            let err_ret = self.emit_err_return(
                                err_act, locals, in_fields, ctx_ident, in_fn,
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

    fn emit_err_return(
        &self,
        err_act: &ErrAction,
        locals: &HashMap<String, RType>,
        in_fields: &HashMap<String, RType>,
        ctx_ident: &str,
        in_fn: bool,
    ) -> Result<String, String> {
        let msg = self.emit_expr(
            &err_act.message,
            locals,
            in_fields,
            Some(&RType::Str),
            ctx_ident,
            in_fn,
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

fn extract_srv_limits(program: &Program) -> (usize, u64, Option<String>) {
    let mut max_body: usize = 2 * 1024 * 1024;
    let mut timeout_ms: u64 = 30_000;
    let mut cors: Option<String> = None;
    for node in &program.nodes {
        if let NodeKind::Srv(srv) = &node.kind {
            if !srv.protocol.eq_ignore_ascii_case("REMOTE") {
                for p in &srv.props {
                    match p.key.as_str() {
                        "max_body" => {
                            if let PropValue::Int(n) = p.value {
                                if n > 0 {
                                    max_body = n as usize;
                                }
                            }
                        }
                        "timeout_ms" => {
                            if let PropValue::Int(n) = p.value {
                                if n > 0 {
                                    timeout_ms = n as u64;
                                }
                            }
                        }
                        "cors" => {
                            if let PropValue::Str(ref s) = p.value {
                                cors = Some(s.trim().to_string());
                            }
                        }
                        _ => {}
                    }
                }
                break;
            }
        }
    }
    (max_body, timeout_ms, cors)
}

fn generate_cargo_toml(pkg_name: &str, ctx: &CodegenCtx<'_>) -> String {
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
    format!(
        r#"[workspace]

[package]
name = "{pkg_name}"
version = "0.1.0"
edition = "2021"

[dependencies]
{deps}"#
    )
}

struct GeneratedServerBundle {
    cargo_toml: String,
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

fn generate_server_bundle(
    program: &Program,
    extra_ext_dir: Option<&PathBuf>,
) -> Result<GeneratedServerBundle, String> {
    let ctx = CodegenCtx::new(program, extra_ext_dir)?;
    let port = extract_port(program);
    let (max_body, timeout_ms, cors_origin) = extract_srv_limits(program);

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
    src.push_str("#![allow(warnings)]\n");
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
            .get(name.to_ascii_lowercase())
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
    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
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

fn aion_crypto_hmac_hex(data: &str, secret: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("valid key");
    mac.update(data.as_bytes());
    mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

fn aion_crypto_verify_hmac(data: &str, secret: &str, sig: &str, _enc: &str) -> bool {
    let expected = aion_crypto_hmac_hex(data, secret);
    sig.len() == expected.len() && bool::from(sig.as_bytes().ct_eq(expected.as_bytes()))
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
    hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()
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
        let blocked = match ip {
            std::net::IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified() || v4.octets()[0] == 0,
            std::net::IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified() || (v6.segments()[0] & 0xfe00) == 0xfc00 || (v6.segments()[0] & 0xffc0) == 0xfe80,
        };
        if blocked {
            return Err("ssrf_blocked".to_string());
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
            let async_kw = if is_async { "async " } else { "" };
            let mut params_code = vec!["state: &AppState".to_string()];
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
            ctx.emit_stmts(
                &f.body,
                &mut locals,
                &empty_in,
                &ret_ty,
                "ctx",
                RetMode::FnValue,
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
            src.push_str(&format!(
                "fn {mname}(state: &AppState, ctx: &mut AionCtx) -> AionResult<()> {{\n"
            ));
            let mut locals = HashMap::new();
            let empty_in = HashMap::new();
            ctx.emit_stmts(
                &mw.body,
                &mut locals,
                &empty_in,
                &RType::Void,
                &mw.ctx_param,
                RetMode::Middleware,
                4,
                &mut src,
            )?;
            src.push_str("    Ok(())\n}\n\n");
        }
    }

    // API handlers (`#API_*`)
    let mut route_regs = Vec::new();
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

        let mut extractors = vec![
            "State(state): State<AppState>".to_string(),
            "Path(params): Path<HashMap<String, String>>".to_string(),
            "Query(query): Query<HashMap<String, String>>".to_string(),
            "headers: HeaderMap".to_string(),
        ];
        if has_in {
            extractors.push(format!("Json(input): Json<{in_struct_name}>"));
        } else {
            extractors.push("raw_body: Bytes".to_string());
        }

        src.push_str(&format!(
            "async fn {handler_name}(\n    {},\n) -> AionResult<Response> {{\n",
            extractors.join(",\n    ")
        ));
        src.push_str(&format!(
            "    let mut ctx = AionCtx {{ headers, params, query, raw_body: {}, vars: HashMap::new(), cancel: Arc::new(AtomicBool::new(false)) }};\n",
            if has_in { "Bytes::new()" } else { "raw_body" }
        ));
        for mw_id in &api.middlewares {
            let mname = format!("mw_{}", sanitize_ident(mw_id.as_str().trim_start_matches('#')));
            src.push_str(&format!("    {mname}(&state, &mut ctx)?;\n"));
        }
        let mut locals = HashMap::new();
        ctx.emit_stmts(
            &api.body,
            &mut locals,
            &in_fields_map,
            &ret_ty,
            "ctx",
            RetMode::ApiResponse,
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
            ctx.emit_stmts(
                &job.body,
                &mut locals,
                &empty_in,
                &RType::Value,
                "ctx",
                RetMode::JsonValue,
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
        ctx.emit_stmts(
            &task.body,
            &mut locals,
            &empty_in,
            &RType::Value,
            "ctx",
            RetMode::JsonValue,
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

    let cors_lit = match &cors_origin {
        Some(c) => format!("Some(HeaderValue::from_static({c:?}))"),
        None => "None".to_string(),
    };
    src.push_str(&format!(
        r#"async fn aion_security_mw(req: Request, next: Next) -> Response {{
    let cors_origin: Option<HeaderValue> = {cors_lit};
    let apply_hdrs = |resp: &mut Response| {{
        let h = resp.headers_mut();
        h.insert(header::HeaderName::from_static("x-content-type-options"), HeaderValue::from_static("nosniff"));
        h.insert(header::HeaderName::from_static("x-frame-options"), HeaderValue::from_static("DENY"));
        h.insert(header::HeaderName::from_static("referrer-policy"), HeaderValue::from_static("no-referrer"));
        if let Some(ref origin) = cors_origin {{
            h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin.clone());
            h.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"));
            h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("Content-Type, Authorization, X-User, X-Timestamp, X-Signature"));
        }}
    }};
    if req.method() == Method::OPTIONS && cors_origin.is_some() {{
        let mut resp = StatusCode::NO_CONTENT.into_response();
        apply_hdrs(&mut resp);
        return resp;
    }}
    let mut resp = match tokio::time::timeout(std::time::Duration::from_millis({timeout_ms}), next.run(req)).await {{
        Ok(r) => r,
        Err(_) => (StatusCode::REQUEST_TIMEOUT, Json(serde_json::json!({{ "status": 408, "error": "request_timeout" }}))).into_response(),
    }};
    apply_hdrs(&mut resp);
    resp
}}

"#
    ));

    src.push_str("#[tokio::main]\nasync fn main() {\n    let cfg = AppCfg {\n");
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
        src.push_str("        http_client: reqwest::Client::new(),\n");
    }
    if ctx.uses_sqlite {
        src.push_str("        sqlite: Arc::new(Mutex::new(None)),\n");
    }
    src.push_str("    };\n");

    if !task_entries.is_empty() {
        src.push_str("    let cli_args: Vec<String> = std::env::args().skip(1).collect();\n");
        src.push_str("    if cli_args.iter().any(|a| a == \"--help\" || a == \"-h\") {\n");
        src.push_str("        println!(\"Available tasks:\");\n");
        for (flag, desc, _) in &task_entries {
            if desc.is_empty() {
                src.push_str(&format!("        println!(\"  {}\");\n", flag));
            } else {
                src.push_str(&format!("        println!(\"  {}  {}\");\n", flag, desc.replace('"', "\\\"")));
            }
        }
        src.push_str("        return;\n    }\n");
        src.push_str("    let mut ran_task = false;\n");
        src.push_str("    for arg in &cli_args {\n");
        src.push_str("        match arg.as_str() {\n");
        for (flag, _, fn_name) in &task_entries {
            src.push_str(&format!(
                r#"            {flag:?} => {{
                ran_task = true;
                let cancel = Arc::new(AtomicBool::new(false));
                match {fn_name}(state.clone(), cancel).await {{
                    Ok(val) => {{
                        println!("{{}}", serde_json::to_string_pretty(&serde_json::json!({{
                            "ok": true,
                            "task": {flag:?},
                            "result": val
                        }})).unwrap());
                    }}
                    Err((status, Json(err))) => {{
                        println!("{{}}", serde_json::to_string_pretty(&serde_json::json!({{
                            "ok": false,
                            "task": {flag:?},
                            "status": status.as_u16(),
                            "error": err
                        }})).unwrap());
                        std::process::exit(1);
                    }}
                }}
            }}
"#
            ));
        }
        src.push_str("            _ => {}\n        }\n    }\n");
        src.push_str("    if ran_task {\n        return;\n    }\n");
    }

    if !jobs.is_empty() {
        src.push_str("    aion_spawn_jobs(state.clone());\n");
    }

    if !apis.is_empty() {
        src.push_str("    let app = Router::new()\n");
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
        src.push_str("        .layer(middleware::from_fn(aion_security_mw))\n");
        src.push_str("        .with_state(state);\n");
        src.push_str(&format!(
            "    let port = std::env::var(\"PORT\").ok().and_then(|s| s.parse::<u16>().ok()).unwrap_or({port});\n"
        ));
        src.push_str("    let listener = tokio::net::TcpListener::bind(format!(\"0.0.0.0:{port}\")).await.expect(\"bind failed\");\n");
        src.push_str("    axum::serve(listener, app).await.expect(\"server failed\");\n}\n");
    } else if !jobs.is_empty() {
        src.push_str("    std::future::pending::<()>().await;\n}\n");
    } else {
        src.push_str("    eprintln!(\"No task flag provided. Run with --help to list available tasks.\");\n}\n");
    }

    let pkg_name = sanitize_ident("aion_server").to_ascii_lowercase();
    let cargo_toml = generate_cargo_toml(&pkg_name, &ctx);
    Ok(GeneratedServerBundle {
        cargo_toml,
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
            project_dir: opts.out_dir.display().to_string(),
            main_rs: main_rs_path.display().to_string(),
            binary_path: None,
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
        project_dir: opts.out_dir.display().to_string(),
        main_rs: main_rs_path.display().to_string(),
        binary_path: Some(bin_path.display().to_string()),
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
}
