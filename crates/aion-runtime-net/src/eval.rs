use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use aion_ast::{
    BinaryOp, ErrAction, Expr, ExprKind, ExtNode, FlowControl, FnNode, NodeId, NodeKind,
    NodePrefix, Program, Stmt,
};
use aion_ext::{ExtRegistry, ExtValue};

use crate::proto::{ext_value_to_json, json_to_ext_value, ExtValueJson};
use crate::{RuntimeConfig, RuntimeNetError};

static UID_COUNTER: AtomicU64 = AtomicU64::new(1);
const MAX_REGEX_CACHE_ENTRIES: usize = 512;
const MAX_CALL_DEPTH: usize = 64;
const MAX_LOOP_ITERS: usize = 100_000;

thread_local! {
    static TL_REGEX_CACHE: RefCell<HashMap<String, regex::Regex>> = RefCell::new(HashMap::new());
}

fn with_cached_regex<R>(
    fn_name: &str,
    pattern: &str,
    f: impl FnOnce(&regex::Regex) -> R,
) -> Result<R, RuntimeNetError> {
    TL_REGEX_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if !cache.contains_key(pattern) {
            let compiled = regex::Regex::new(pattern).map_err(|e| {
                RuntimeNetError::Eval(format!("{fn_name} invalid pattern `{pattern}`: {e}"))
            })?;
            if cache.len() >= MAX_REGEX_CACHE_ENTRIES {
                cache.clear();
            }
            cache.insert(pattern.to_string(), compiled);
        }
        let re = cache.get(pattern).expect("pattern just inserted");
        Ok(f(re))
    })
}

#[inline]
fn set_local(locals: &mut HashMap<String, ExtValue>, name: &str, val: ExtValue) {
    if let Some(slot) = locals.get_mut(name) {
        *slot = val;
    } else {
        locals.insert(name.to_string(), val);
    }
}

#[inline]
fn ext_value_as_cow_str(v: &ExtValue) -> Cow<'_, str> {
    match v {
        ExtValue::Str(s) => Cow::Borrowed(s.as_str()),
        other => Cow::Owned(ext_value_to_string(other)),
    }
}

/// An uploaded file parsed from a `multipart/form-data` request body.
#[derive(Debug, Clone, Default)]
pub struct UploadedFile {
    pub filename: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// Per-request execution context passed through `#MW` middlewares, `#API` handlers, `#JOB`, and `#TASK`.
#[derive(Debug, Clone)]
pub struct RequestContext {
    pub headers: HashMap<String, String>,
    pub params: HashMap<String, String>,
    pub query: HashMap<String, String>,
    pub raw_body: Vec<u8>,
    pub form_fields: HashMap<String, String>,
    pub files: HashMap<String, UploadedFile>,
    pub vars: BTreeMap<String, ExtValue>,
    pub cancelled: Arc<AtomicBool>,
}

impl Default for RequestContext {
    fn default() -> Self {
        Self {
            headers: HashMap::new(),
            params: HashMap::new(),
            query: HashMap::new(),
            raw_body: Vec::new(),
            form_fields: HashMap::new(),
            files: HashMap::new(),
            vars: BTreeMap::new(),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl RequestContext {
    pub fn from_request(
        headers: &axum::http::HeaderMap,
        params: HashMap<String, String>,
        query: HashMap<String, String>,
    ) -> Self {
        let mut map = HashMap::with_capacity(headers.len());
        for (name, val) in headers {
            if let Ok(s) = val.to_str() {
                map.insert(name.as_str().to_string(), s.to_string());
            }
        }
        Self {
            headers: map,
            params,
            query,
            raw_body: Vec::new(),
            form_fields: HashMap::new(),
            files: HashMap::new(),
            vars: BTreeMap::new(),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Lightweight HTTP request context builder that skips header cloning, raw body copying,
    /// and per-request `Arc<AtomicBool>` allocation when unused by the target route/middlewares.
    pub fn for_http_request(
        headers: &axum::http::HeaderMap,
        params: HashMap<String, String>,
        query: HashMap<String, String>,
        body: &[u8],
        needs_headers: bool,
        needs_raw_body: bool,
        is_multipart: bool,
        cancelled: Arc<AtomicBool>,
    ) -> Self {
        let hdr_map = if needs_headers || is_multipart {
            let mut map = HashMap::with_capacity(headers.len());
            for (name, val) in headers {
                if let Ok(s) = val.to_str() {
                    map.insert(name.as_str().to_string(), s.to_string());
                }
            }
            map
        } else {
            HashMap::new()
        };

        let (form_fields, files) = if is_multipart {
            if let Some(ct) = hdr_map.get("content-type") {
                if let Some(boundary) = extract_multipart_boundary(ct) {
                    parse_multipart_body(body, &boundary)
                } else {
                    (HashMap::new(), HashMap::new())
                }
            } else {
                (HashMap::new(), HashMap::new())
            }
        } else {
            (HashMap::new(), HashMap::new())
        };

        let raw_body = if needs_raw_body || is_multipart {
            body.to_vec()
        } else {
            Vec::new()
        };

        Self {
            headers: hdr_map,
            params,
            query,
            raw_body,
            form_fields,
            files,
            vars: BTreeMap::new(),
            cancelled,
        }
    }

    pub fn with_raw_body(mut self, raw_body: Vec<u8>) -> Self {
        if let Some(ct) = self.headers.get("content-type").cloned() {
            if let Some(boundary) = extract_multipart_boundary(&ct) {
                let (fields, files) = parse_multipart_body(&raw_body, &boundary);
                self.form_fields = fields;
                self.files = files;
            }
        }
        self.raw_body = raw_body;
        self
    }

    pub fn with_cancel_flag(mut self, cancelled: Arc<AtomicBool>) -> Self {
        self.cancelled = cancelled;
        self
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn from_headers(headers: &axum::http::HeaderMap) -> Self {
        Self::from_request(headers, HashMap::new(), HashMap::new())
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum EvalOutcome {
    Next,
    Ret(ExtValue),
    Err { status: u16, message: String },
}

enum StmtSignal {
    Outcome(EvalOutcome),
    Break,
    Continue,
}

/// Precomputed `#EXT` and `#FN` lookup index, built once per server startup to avoid
/// per-request AST scans and `HashMap` allocations.
#[derive(Debug, Clone)]
pub struct ProgramIndex {
    pub ext_map: HashMap<String, ExtNode>,
    pub fn_map: HashMap<String, FnNode>,
}

impl ProgramIndex {
    pub fn from_program(program: &Program) -> Self {
        let mut ext_map = HashMap::new();
        let mut fn_map = HashMap::new();
        for node in &program.nodes {
            match &node.kind {
                NodeKind::Ext(ext) => {
                    ext_map.insert(ext.alias.clone(), ext.clone());
                }
                NodeKind::Fn(f) => {
                    fn_map.insert(node.id.as_str().to_string(), f.clone());
                }
                _ => {}
            }
        }
        Self { ext_map, fn_map }
    }
}

enum EvalLookup<'a> {
    Indexed(&'a ProgramIndex),
    Dynamic {
        ext_map: HashMap<&'a str, &'a ExtNode>,
        fn_map: HashMap<&'a str, &'a FnNode>,
    },
}

struct EvalEnv<'a> {
    registry: &'a ExtRegistry,
    config: &'a RuntimeConfig,
    lookup: EvalLookup<'a>,
}

impl<'a> EvalEnv<'a> {
    fn new(program: &'a Program, registry: &'a ExtRegistry, config: &'a RuntimeConfig) -> Self {
        Self {
            registry,
            config,
            lookup: EvalLookup::Dynamic {
                ext_map: collect_ext_map(program),
                fn_map: collect_fn_map(program),
            },
        }
    }

    fn from_index(
        index: &'a ProgramIndex,
        registry: &'a ExtRegistry,
        config: &'a RuntimeConfig,
    ) -> Self {
        Self {
            registry,
            config,
            lookup: EvalLookup::Indexed(index),
        }
    }

    #[inline]
    fn get_ext(&self, alias: &str) -> Option<&ExtNode> {
        match &self.lookup {
            EvalLookup::Indexed(idx) => idx.ext_map.get(alias),
            EvalLookup::Dynamic { ext_map, .. } => ext_map.get(alias).copied(),
        }
    }

    #[inline]
    fn get_fn(&self, id: &str) -> Option<&FnNode> {
        match &self.lookup {
            EvalLookup::Indexed(idx) => idx.fn_map.get(id),
            EvalLookup::Dynamic { fn_map, .. } => fn_map.get(id).copied(),
        }
    }
}

/// Evaluates a `#MW` middleware body.
pub fn eval_middleware(
    program: &Program,
    registry: &ExtRegistry,
    config: &RuntimeConfig,
    ctx_param: &str,
    body: &[Stmt],
    ctx: &mut RequestContext,
) -> Result<EvalOutcome, RuntimeNetError> {
    let env = EvalEnv::new(program, registry, config);
    eval_middleware_with_env(&env, ctx_param, body, ctx)
}

/// Evaluates a `#MW` middleware body using a precomputed [`ProgramIndex`].
pub fn eval_middleware_indexed(
    index: &ProgramIndex,
    registry: &ExtRegistry,
    config: &RuntimeConfig,
    ctx_param: &str,
    body: &[Stmt],
    ctx: &mut RequestContext,
) -> Result<EvalOutcome, RuntimeNetError> {
    let env = EvalEnv::from_index(index, registry, config);
    eval_middleware_with_env(&env, ctx_param, body, ctx)
}

fn eval_middleware_with_env(
    env: &EvalEnv<'_>,
    ctx_param: &str,
    body: &[Stmt],
    ctx: &mut RequestContext,
) -> Result<EvalOutcome, RuntimeNetError> {
    let mut locals: HashMap<String, ExtValue> = HashMap::new();
    let mut last_val = ExtValue::Void;

    match eval_block(env, ctx_param, ctx, None, &mut locals, body, &mut last_val, 0)? {
        Some(StmtSignal::Outcome(outcome)) => Ok(outcome),
        _ => Ok(EvalOutcome::Next),
    }
}

/// Evaluates an `#API` handler body with decoded `IN` payload.
pub fn eval_api(
    program: &Program,
    registry: &ExtRegistry,
    config: &RuntimeConfig,
    body: &[Stmt],
    ctx: &mut RequestContext,
    input: &BTreeMap<String, ExtValue>,
) -> Result<EvalOutcome, RuntimeNetError> {
    let env = EvalEnv::new(program, registry, config);
    eval_api_with_env(&env, body, ctx, input)
}

/// Evaluates an `#API` handler body using a precomputed [`ProgramIndex`].
pub fn eval_api_indexed(
    index: &ProgramIndex,
    registry: &ExtRegistry,
    config: &RuntimeConfig,
    body: &[Stmt],
    ctx: &mut RequestContext,
    input: &BTreeMap<String, ExtValue>,
) -> Result<EvalOutcome, RuntimeNetError> {
    let env = EvalEnv::from_index(index, registry, config);
    eval_api_with_env(&env, body, ctx, input)
}

fn eval_api_with_env(
    env: &EvalEnv<'_>,
    body: &[Stmt],
    ctx: &mut RequestContext,
    input: &BTreeMap<String, ExtValue>,
) -> Result<EvalOutcome, RuntimeNetError> {
    let mut locals: HashMap<String, ExtValue> = HashMap::new();
    let mut last_val = ExtValue::Void;

    match eval_block(env, "ctx", ctx, Some(input), &mut locals, body, &mut last_val, 0)? {
        Some(StmtSignal::Outcome(outcome)) => Ok(outcome),
        _ => Ok(EvalOutcome::Ret(last_val)),
    }
}

/// Evaluates a `#JOB` or `#TASK` body with the provided [`RequestContext`].
pub fn eval_block_entry(
    program: &Program,
    registry: &ExtRegistry,
    config: &RuntimeConfig,
    body: &[Stmt],
    ctx: &mut RequestContext,
) -> Result<EvalOutcome, RuntimeNetError> {
    let env = EvalEnv::new(program, registry, config);
    let mut locals: HashMap<String, ExtValue> = HashMap::new();
    let mut last_val = ExtValue::Void;

    match eval_block(&env, "ctx", ctx, None, &mut locals, body, &mut last_val, 0)? {
        Some(StmtSignal::Outcome(outcome)) => Ok(outcome),
        _ => Ok(EvalOutcome::Ret(last_val)),
    }
}

#[allow(clippy::too_many_arguments)]
fn eval_block(
    env: &EvalEnv<'_>,
    ctx_param: &str,
    ctx: &mut RequestContext,
    input: Option<&BTreeMap<String, ExtValue>>,
    locals: &mut HashMap<String, ExtValue>,
    stmts: &[Stmt],
    last_val: &mut ExtValue,
    depth: usize,
) -> Result<Option<StmtSignal>, RuntimeNetError> {
    for stmt in stmts {
        if let Some(sig) = eval_stmt(env, ctx_param, ctx, input, locals, stmt, last_val, depth)? {
            return Ok(Some(sig));
        }
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
fn eval_stmt(
    env: &EvalEnv<'_>,
    ctx_param: &str,
    ctx: &mut RequestContext,
    input: Option<&BTreeMap<String, ExtValue>>,
    locals: &mut HashMap<String, ExtValue>,
    stmt: &Stmt,
    last_val: &mut ExtValue,
    depth: usize,
) -> Result<Option<StmtSignal>, RuntimeNetError> {
    match stmt {
        Stmt::Let {
            name,
            value,
            fallback_err,
            ..
        } => match eval_expr(env, ctx_param, ctx, input, locals, value, depth) {
            Ok(val) => {
                set_local(locals, name, val);
                Ok(None)
            }
            Err(err) => {
                if let Some(err_act) = fallback_err {
                    let outcome =
                        resolve_err_action(env, ctx_param, ctx, input, locals, err_act, depth)?;
                    Ok(Some(StmtSignal::Outcome(outcome)))
                } else {
                    Err(err)
                }
            }
        },
        Stmt::Assign { name, value, .. } => {
            // Fast path: `xs = LIST_PUSH(xs, elem)` mutates the Vec in-place without O(N) cloning.
            if let ExprKind::Call { callee, args } = &value.kind {
                if args.len() == 2 {
                    if let (ExprKind::Ident(fname), ExprKind::Ident(target)) =
                        (&callee.kind, &args[0].kind)
                    {
                        if fname == "LIST_PUSH" && target == name {
                            let elem =
                                eval_expr(env, ctx_param, ctx, input, locals, &args[1], depth)?;
                            if let Some(ExtValue::List(list)) = locals.get_mut(name) {
                                list.push(elem);
                            } else {
                                set_local(locals, name, ExtValue::List(vec![elem]));
                            }
                            return Ok(None);
                        }
                    }
                }
            }
            let val = eval_expr(env, ctx_param, ctx, input, locals, value, depth)?;
            set_local(locals, name, val);
            Ok(None)
        }
        Stmt::If {
            cond,
            then_body,
            else_body,
            ..
        } => {
            let cond_val = eval_expr(env, ctx_param, ctx, input, locals, cond, depth)?;
            let truthy = match cond_val {
                ExtValue::Bool(b) => b,
                other => {
                    return Err(RuntimeNetError::Eval(format!(
                        "`if` condition must evaluate to bool, found {other:?}"
                    )));
                }
            };
            if truthy {
                eval_block(env, ctx_param, ctx, input, locals, then_body, last_val, depth)
            } else if let Some(eb) = else_body {
                eval_block(env, ctx_param, ctx, input, locals, eb, last_val, depth)
            } else {
                Ok(None)
            }
        }
        Stmt::For {
            item,
            index,
            iter,
            body,
            ..
        } => {
            let iter_val = eval_expr(env, ctx_param, ctx, input, locals, iter, depth)?;
            let items = match iter_val {
                ExtValue::List(v) => v,
                other => {
                    return Err(RuntimeNetError::Eval(format!(
                        "`for` iterable must evaluate to list, found {other:?}"
                    )));
                }
            };
            let prev_item = locals.get(item).cloned();
            let prev_idx = index.as_ref().and_then(|k| locals.get(k).cloned());

            let mut exit_signal = None;
            for (idx, elem) in items.into_iter().enumerate() {
                if idx >= MAX_LOOP_ITERS {
                    return Err(RuntimeNetError::Eval(format!(
                        "`for` loop exceeded safety limit of {MAX_LOOP_ITERS} iterations"
                    )));
                }
                set_local(locals, item, elem);
                if let Some(idx_name) = index {
                    set_local(locals, idx_name, ExtValue::I32(idx as i32));
                }
                match eval_block(env, ctx_param, ctx, input, locals, body, last_val, depth)? {
                    Some(StmtSignal::Break) => break,
                    Some(StmtSignal::Continue) => continue,
                    Some(sig @ StmtSignal::Outcome(_)) => {
                        exit_signal = Some(sig);
                        break;
                    }
                    None => {}
                }
            }

            match prev_item {
                Some(v) => {
                    locals.insert(item.clone(), v);
                }
                None => {
                    locals.remove(item);
                }
            }
            if let Some(idx_name) = index {
                match prev_idx {
                    Some(v) => {
                        locals.insert(idx_name.clone(), v);
                    }
                    None => {
                        locals.remove(idx_name);
                    }
                }
            }
            Ok(exit_signal)
        }
        Stmt::Break { .. } => Ok(Some(StmtSignal::Break)),
        Stmt::Continue { .. } => Ok(Some(StmtSignal::Continue)),
        Stmt::Expr {
            expr,
            fallback_err,
            flow,
            ..
        } => match eval_expr(env, ctx_param, ctx, input, locals, expr, depth) {
            Ok(val) => {
                if let Some(f) = flow {
                    match f {
                        FlowControl::Next => {
                            *last_val = val;
                            Ok(Some(StmtSignal::Outcome(EvalOutcome::Next)))
                        }
                        FlowControl::Ret => Ok(Some(StmtSignal::Outcome(EvalOutcome::Ret(val)))),
                        FlowControl::Err(err_act) => Ok(Some(StmtSignal::Outcome(
                            resolve_err_action(env, ctx_param, ctx, input, locals, err_act, depth)?,
                        ))),
                    }
                } else {
                    *last_val = val;
                    Ok(None)
                }
            }
            Err(err) => {
                if let Some(err_act) = fallback_err {
                    let outcome =
                        resolve_err_action(env, ctx_param, ctx, input, locals, err_act, depth)?;
                    Ok(Some(StmtSignal::Outcome(outcome)))
                } else {
                    Err(err)
                }
            }
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_err_action(
    env: &EvalEnv<'_>,
    ctx_param: &str,
    ctx: &mut RequestContext,
    input: Option<&BTreeMap<String, ExtValue>>,
    locals: &HashMap<String, ExtValue>,
    err_act: &ErrAction,
    depth: usize,
) -> Result<EvalOutcome, RuntimeNetError> {
    let msg_val = eval_expr(env, ctx_param, ctx, input, locals, &err_act.message, depth)?;
    let message = ext_value_to_string(&msg_val);
    let status = u16::try_from(err_act.status).unwrap_or(500);
    Ok(EvalOutcome::Err { status, message })
}

#[allow(clippy::too_many_arguments)]
fn eval_expr(
    env: &EvalEnv<'_>,
    ctx_param: &str,
    ctx: &mut RequestContext,
    input: Option<&BTreeMap<String, ExtValue>>,
    locals: &HashMap<String, ExtValue>,
    expr: &Expr,
    depth: usize,
) -> Result<ExtValue, RuntimeNetError> {
    match &expr.kind {
        ExprKind::Int(n) => Ok(ExtValue::I32(*n as i32)),
        ExprKind::Float(f) => Ok(ExtValue::F64(*f)),
        ExprKind::Str(s) => Ok(ExtValue::Str(s.clone())),
        ExprKind::Bool(b) => Ok(ExtValue::Bool(*b)),
        ExprKind::Null => Ok(ExtValue::Void),
        ExprKind::NodeRef(NodeId(id)) => Ok(ExtValue::Str(id.clone())),
        ExprKind::Ident(name) => {
            if let Some(v) = locals.get(name) {
                Ok(v.clone())
            } else {
                Err(RuntimeNetError::Eval(format!(
                    "undefined identifier `{name}` at line {}",
                    expr.span.line
                )))
            }
        }
        ExprKind::Member { object, field } => {
            if let ExprKind::NodeRef(id) = &object.kind {
                if id.prefix() == Some(aion_ast::NodePrefix::Enum) {
                    return Ok(ExtValue::Str(field.clone()));
                }
            }
            if let ExprKind::Ident(ns) = &object.kind {
                if ns == "CFG" {
                    return env
                        .config
                        .get_env(field)
                        .map(ExtValue::Str)
                        .ok_or_else(|| {
                            RuntimeNetError::Eval(format!(
                                "missing config/env variable `CFG.{field}`"
                            ))
                        });
                }
                if ns == "in" {
                    let map = input.ok_or_else(|| {
                        RuntimeNetError::Eval("`in` referenced outside `#API` handler".to_string())
                    })?;
                    return Ok(map.get(field).cloned().unwrap_or(ExtValue::Void));
                }
                if let Some(local_val) = locals.get(ns) {
                    return match local_val {
                        ExtValue::Map(map) => Ok(map.get(field).cloned().unwrap_or(ExtValue::Void)),
                        other => Err(RuntimeNetError::Eval(format!(
                            "cannot access field `{field}` on non-map value {other:?}"
                        ))),
                    };
                }
            }

            let obj_val = eval_expr(env, ctx_param, ctx, input, locals, object, depth)?;
            match obj_val {
                ExtValue::Map(map) => Ok(map.get(field).cloned().unwrap_or(ExtValue::Void)),
                other => Err(RuntimeNetError::Eval(format!(
                    "cannot access field `{field}` on non-map value {other:?}"
                ))),
            }
        }
        ExprKind::Call { callee, args } => {
            let mut eval_args = Vec::with_capacity(args.len());
            for arg in args {
                eval_args.push(eval_expr(env, ctx_param, ctx, input, locals, arg, depth)?);
            }

            // 1. `ctx.<method>(...)` or `<ext_alias>.<fn>(...)`
            if let ExprKind::Member { object, field } = &callee.kind {
                if let ExprKind::Ident(target) = &object.kind {
                    if target == ctx_param || target == "ctx" {
                        return eval_ctx_method(ctx, field, eval_args);
                    }
                    if let Some(ext_node) = env.get_ext(target.as_str()) {
                        return env
                            .registry
                            .invoke(&ext_node.module_id, &ext_node.version_req, field, eval_args)
                            .map_err(|e| RuntimeNetError::Ext(e.to_string()));
                    }
                }
            }

            // 2. `#FN_<name>(args...)`
            if let ExprKind::NodeRef(fn_id) = &callee.kind {
                if fn_id.prefix() == Some(NodePrefix::Fn) {
                    if depth >= MAX_CALL_DEPTH {
                        return Err(RuntimeNetError::Eval(format!(
                            "maximum function call depth ({MAX_CALL_DEPTH}) exceeded calling `{fn_id}`"
                        )));
                    }
                    let Some(fn_node) = env.get_fn(fn_id.as_str()) else {
                        return Err(RuntimeNetError::Eval(format!(
                            "undefined function `{fn_id}`"
                        )));
                    };
                    let mut fn_locals: HashMap<String, ExtValue> =
                        HashMap::with_capacity(fn_node.params.len());
                    let mut args_iter = eval_args.into_iter();
                    for param in &fn_node.params {
                        let val = args_iter.next().unwrap_or(ExtValue::Void);
                        fn_locals.insert(param.name.clone(), val);
                    }
                    let mut fn_last = ExtValue::Void;
                    return match eval_block(
                        env,
                        "ctx",
                        ctx,
                        None,
                        &mut fn_locals,
                        &fn_node.body,
                        &mut fn_last,
                        depth + 1,
                    )? {
                        Some(StmtSignal::Outcome(EvalOutcome::Ret(v))) => Ok(v),
                        Some(StmtSignal::Outcome(EvalOutcome::Err { status, message })) => {
                            Err(RuntimeNetError::Eval(format!("ERR({status}, {message})")))
                        }
                        _ => Ok(fn_last),
                    };
                }
            }

            // 3. Built-in `aion/std` backend functions
            if let ExprKind::Ident(fname) = &callee.kind {
                if let Some(res) = eval_std_fn(fname, eval_args, ctx, env.config)? {
                    return Ok(res);
                }
            }

            Err(RuntimeNetError::Eval(format!(
                "unsupported call expression at line {}",
                expr.span.line
            )))
        }
        ExprKind::Object(entries) => {
            let mut map = BTreeMap::new();
            for (k, v) in entries {
                let val = eval_expr(env, ctx_param, ctx, input, locals, v, depth)?;
                map.insert(k.clone(), val);
            }
            Ok(ExtValue::Map(map))
        }
        ExprKind::List(items) => {
            let mut list = Vec::with_capacity(items.len());
            for item in items {
                list.push(eval_expr(env, ctx_param, ctx, input, locals, item, depth)?);
            }
            Ok(ExtValue::List(list))
        }
        ExprKind::Binary { op, left, right } => {
            if matches!(op, BinaryOp::Coalesce) {
                let l = eval_expr(env, ctx_param, ctx, input, locals, left, depth)?;
                return if matches!(l, ExtValue::Void) {
                    eval_expr(env, ctx_param, ctx, input, locals, right, depth)
                } else {
                    Ok(l)
                };
            }
            if matches!(op, BinaryOp::And | BinaryOp::Or) {
                let l = eval_expr(env, ctx_param, ctx, input, locals, left, depth)?;
                let lb = match l {
                    ExtValue::Bool(b) => b,
                    _ => {
                        return Err(RuntimeNetError::Eval(
                            "incompatible operand types for binary operator".to_string(),
                        ))
                    }
                };
                if matches!(op, BinaryOp::And) && !lb {
                    return Ok(ExtValue::Bool(false));
                }
                if matches!(op, BinaryOp::Or) && lb {
                    return Ok(ExtValue::Bool(true));
                }
                let r = eval_expr(env, ctx_param, ctx, input, locals, right, depth)?;
                return match r {
                    ExtValue::Bool(rb) => Ok(ExtValue::Bool(rb)),
                    _ => Err(RuntimeNetError::Eval(
                        "incompatible operand types for binary operator".to_string(),
                    )),
                };
            }
            let l = eval_expr(env, ctx_param, ctx, input, locals, left, depth)?;
            let r = eval_expr(env, ctx_param, ctx, input, locals, right, depth)?;
            eval_binary(*op, l, r)
        }
        ExprKind::Not(inner) => {
            let v = eval_expr(env, ctx_param, ctx, input, locals, inner, depth)?;
            match v {
                ExtValue::Bool(b) => Ok(ExtValue::Bool(!b)),
                other => Err(RuntimeNetError::Eval(format!(
                    "unary `!` expects bool, found {other:?}"
                ))),
            }
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            let cv = eval_expr(env, ctx_param, ctx, input, locals, cond, depth)?;
            let is_true = match cv {
                ExtValue::Bool(b) => b,
                other => {
                    return Err(RuntimeNetError::Eval(format!(
                        "ternary condition expects bool, found {other:?}"
                    )))
                }
            };
            if is_true {
                eval_expr(env, ctx_param, ctx, input, locals, then_expr, depth)
            } else {
                eval_expr(env, ctx_param, ctx, input, locals, else_expr, depth)
            }
        }
    }
}

fn eval_std_fn(
    name: &str,
    args: Vec<ExtValue>,
    ctx: &RequestContext,
    config: &RuntimeConfig,
) -> Result<Option<ExtValue>, RuntimeNetError> {
    let res = match name {
        "TRIM" => {
            let s = args
                .first()
                .map(ext_value_as_cow_str)
                .unwrap_or(Cow::Borrowed(""));
            ExtValue::Str(s.trim().to_string())
        }
        "LOWER" => {
            let s = args
                .first()
                .map(ext_value_as_cow_str)
                .unwrap_or(Cow::Borrowed(""));
            ExtValue::Str(s.to_lowercase())
        }
        "UPPER" => {
            let s = args
                .first()
                .map(ext_value_as_cow_str)
                .unwrap_or(Cow::Borrowed(""));
            ExtValue::Str(s.to_uppercase())
        }
        "FMT_DATE" => {
            let raw = args.first().map(ext_value_to_string).unwrap_or_default();
            let fmt = args
                .get(1)
                .map(ext_value_to_string)
                .unwrap_or_else(|| "YYYY-MM-DD HH:mm".to_string());
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                ExtValue::Str(String::new())
            } else {
                let (date_part, time_part) = trimmed
                    .split_once('T')
                    .or_else(|| trimmed.split_once(' '))
                    .unwrap_or((trimmed, ""));
                let d: Vec<&str> = date_part.split('-').collect();
                if d.len() < 3 {
                    ExtValue::Str(trimmed.to_string())
                } else {
                    let clean_time = time_part
                        .trim_end_matches('Z')
                        .split('.')
                        .next()
                        .unwrap_or("");
                    let t: Vec<&str> = clean_time.split(':').collect();
                    let formatted = fmt
                        .replace("YYYY", d[0])
                        .replace("MM", d[1])
                        .replace("DD", d[2].get(..2).unwrap_or(d[2]))
                        .replace("HH", t.first().copied().unwrap_or("00"))
                        .replace("mm", t.get(1).copied().unwrap_or("00"))
                        .replace("ss", t.get(2).and_then(|s| s.get(..2)).unwrap_or("00"));
                    ExtValue::Str(formatted)
                }
            }
        }
        "REPLACE" => {
            let s = args.first().map(ext_value_to_string).unwrap_or_default();
            let from = args.get(1).map(ext_value_to_string).unwrap_or_default();
            let to = args.get(2).map(ext_value_to_string).unwrap_or_default();
            ExtValue::Str(s.replace(&from, &to))
        }
        "SPLIT" => {
            let s = args.first().map(ext_value_to_string).unwrap_or_default();
            let sep = args.get(1).map(ext_value_to_string).unwrap_or_default();
            let parts = s
                .split(&sep)
                .map(|p| ExtValue::Str(p.to_string()))
                .collect();
            ExtValue::List(parts)
        }
        "JOIN" => {
            let sep = args.get(1).map(ext_value_to_string).unwrap_or_default();
            let joined = match args.first() {
                Some(ExtValue::List(items)) => items
                    .iter()
                    .map(ext_value_to_string)
                    .collect::<Vec<_>>()
                    .join(&sep),
                _ => String::new(),
            };
            ExtValue::Str(joined)
        }
        "CONTAINS" => {
            let hay = args.first();
            let needle = args.get(1);
            let found = match (hay, needle) {
                (Some(ExtValue::Str(s)), Some(n)) => s.contains(&ext_value_to_string(n)),
                (Some(ExtValue::List(items)), Some(n)) => items.iter().any(|x| x == n),
                (Some(ExtValue::Map(map)), Some(n)) => map.contains_key(&ext_value_to_string(n)),
                _ => false,
            };
            ExtValue::Bool(found)
        }
        "LEN" | "COUNT" => {
            let n = match args.first() {
                Some(ExtValue::List(v)) => v.len() as i32,
                Some(ExtValue::Str(s)) => s.chars().count() as i32,
                Some(ExtValue::Map(m)) => m.len() as i32,
                Some(ExtValue::Bytes(b)) => b.len() as i32,
                _ => 0,
            };
            ExtValue::I32(n)
        }
        "LIST_PUSH" => {
            let mut list = match args.first() {
                Some(ExtValue::List(v)) => v.clone(),
                _ => Vec::new(),
            };
            if let Some(item) = args.get(1) {
                list.push(item.clone());
            }
            ExtValue::List(list)
        }
        "ROUND" => {
            let n = match args.first() {
                Some(ExtValue::F64(f)) => *f,
                Some(ExtValue::I32(i)) => *i as f64,
                _ => 0.0,
            };
            let decimals = match args.get(1) {
                Some(ExtValue::I32(d)) if *d >= 0 => *d as i32,
                _ => 0,
            };
            let factor = 10f64.powi(decimals);
            ExtValue::F64((n * factor).round() / factor)
        }
        "ABS" => {
            let n = args.first().map(ext_as_f64).unwrap_or(0.0);
            ExtValue::F64(n.abs())
        }
        "FLOOR" => {
            let n = args.first().map(ext_as_f64).unwrap_or(0.0);
            ExtValue::F64(n.floor())
        }
        "CEIL" => {
            let n = args.first().map(ext_as_f64).unwrap_or(0.0);
            ExtValue::F64(n.ceil())
        }
        "MIN" => {
            let a = args.first().map(ext_as_f64).unwrap_or(0.0);
            let b = args.get(1).map(ext_as_f64).unwrap_or(0.0);
            ExtValue::F64(a.min(b))
        }
        "MAX" => {
            let a = args.first().map(ext_as_f64).unwrap_or(0.0);
            let b = args.get(1).map(ext_as_f64).unwrap_or(0.0);
            ExtValue::F64(a.max(b))
        }
        "CLAMP" => {
            let v = args.first().map(ext_as_f64).unwrap_or(0.0);
            let lo = args.get(1).map(ext_as_f64).unwrap_or(0.0);
            let hi = args.get(2).map(ext_as_f64).unwrap_or(lo);
            let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };
            ExtValue::F64(v.clamp(lo, hi))
        }
        "SQRT" => ExtValue::F64(args.first().map(ext_as_f64).unwrap_or(0.0).sqrt()),
        "POW" => {
            let a = args.first().map(ext_as_f64).unwrap_or(0.0);
            let b = args.get(1).map(ext_as_f64).unwrap_or(0.0);
            ExtValue::F64(a.powf(b))
        }
        "HYPOT" => {
            let a = args.first().map(ext_as_f64).unwrap_or(0.0);
            let b = args.get(1).map(ext_as_f64).unwrap_or(0.0);
            ExtValue::F64(a.hypot(b))
        }
        "SIN" => ExtValue::F64(args.first().map(ext_as_f64).unwrap_or(0.0).sin()),
        "COS" => ExtValue::F64(args.first().map(ext_as_f64).unwrap_or(0.0).cos()),
        "TAN" => ExtValue::F64(args.first().map(ext_as_f64).unwrap_or(0.0).tan()),
        "ASIN" => ExtValue::F64(args.first().map(ext_as_f64).unwrap_or(0.0).asin()),
        "ACOS" => ExtValue::F64(args.first().map(ext_as_f64).unwrap_or(0.0).acos()),
        "ATAN" => ExtValue::F64(args.first().map(ext_as_f64).unwrap_or(0.0).atan()),
        "ATAN2" => {
            let y = args.first().map(ext_as_f64).unwrap_or(0.0);
            let x = args.get(1).map(ext_as_f64).unwrap_or(0.0);
            ExtValue::F64(y.atan2(x))
        }
        "LN" => ExtValue::F64(args.first().map(ext_as_f64).unwrap_or(0.0).ln()),
        "LOG10" => ExtValue::F64(args.first().map(ext_as_f64).unwrap_or(0.0).log10()),
        "EXP" => ExtValue::F64(args.first().map(ext_as_f64).unwrap_or(0.0).exp()),
        "LERP" => {
            let a = args.first().map(ext_as_f64).unwrap_or(0.0);
            let b = args.get(1).map(ext_as_f64).unwrap_or(0.0);
            let t = args.get(2).map(ext_as_f64).unwrap_or(0.0);
            ExtValue::F64(a + (b - a) * t)
        }
        "SIGN" => {
            let x = args.first().map(ext_as_f64).unwrap_or(0.0);
            ExtValue::F64(if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 })
        }
        "RAD" => ExtValue::F64(args.first().map(ext_as_f64).unwrap_or(0.0).to_radians()),
        "DEG" => ExtValue::F64(args.first().map(ext_as_f64).unwrap_or(0.0).to_degrees()),
        "PI" => ExtValue::F64(std::f64::consts::PI),
        "AVG" => {
            let field = args.get(1).map(ext_value_to_string);
            if let Some(ExtValue::List(items)) = args.first() {
                if items.is_empty() {
                    ExtValue::F64(0.0)
                } else {
                    let total: f64 = items
                        .iter()
                        .map(|it| match (&field, it) {
                            (Some(f), ExtValue::Map(m)) => m.get(f).map(ext_as_f64).unwrap_or(0.0),
                            _ => ext_as_f64(it),
                        })
                        .sum();
                    ExtValue::F64(total / (items.len() as f64))
                }
            } else {
                ExtValue::F64(0.0)
            }
        }
        "DATE_PARSE" => {
            let s = args.first().map(ext_value_to_string).unwrap_or_default();
            ExtValue::Ts(aion_ast::stdlib_helpers::date_parse_ms(&s))
        }
        "PARSE_DATE" => {
            let s = args.first().map(ext_value_to_string).unwrap_or_default();
            let fmt = args.get(1).map(ext_value_to_string);
            ExtValue::Ts(aion_ast::stdlib_helpers::parse_date_ms(&s, fmt.as_deref()))
        }
        "DATE_ADD" => {
            let ts = args.first().map(ext_as_f64).unwrap_or(0.0) as i64;
            let amt = args.get(1).map(ext_as_f64).unwrap_or(0.0) as i64;
            let unit = args.get(2).map(ext_value_to_string).unwrap_or_else(|| "days".to_string());
            ExtValue::Ts(aion_ast::stdlib_helpers::date_add_ms(ts, amt, &unit))
        }
        "DATE_DIFF" => {
            let t1 = args.first().map(ext_as_f64).unwrap_or(0.0) as i64;
            let t2 = args.get(1).map(ext_as_f64).unwrap_or(0.0) as i64;
            let unit = args.get(2).map(ext_value_to_string).unwrap_or_else(|| "days".to_string());
            ExtValue::F64(aion_ast::stdlib_helpers::date_diff(t1, t2, &unit))
        }
        "DATE_PARTS" => {
            let ts = args.first().map(ext_as_f64).unwrap_or(0.0) as i64;
            let (y, m, d, h, min, s, wd) = aion_ast::stdlib_helpers::date_parts_utc(ts);
            let mut map = BTreeMap::new();
            map.insert("year".to_string(), ExtValue::I32(y));
            map.insert("month".to_string(), ExtValue::I32(m));
            map.insert("day".to_string(), ExtValue::I32(d));
            map.insert("hour".to_string(), ExtValue::I32(h));
            map.insert("minute".to_string(), ExtValue::I32(min));
            map.insert("second".to_string(), ExtValue::I32(s));
            map.insert("weekday".to_string(), ExtValue::I32(wd));
            ExtValue::Map(map)
        }
        "SLICE" => {
            if let Some(ExtValue::List(items)) = args.first() {
                let len = items.len() as i64;
                let mut start = args.get(1).map(ext_as_f64).unwrap_or(0.0) as i64;
                let mut end = args.get(2).map(|v| ext_as_f64(v) as i64).unwrap_or(len);
                if start < 0 { start = (len + start).max(0); }
                if end < 0 { end = (len + end).max(0); }
                let s = (start.min(len)) as usize;
                let e = (end.min(len).max(s as i64)) as usize;
                ExtValue::List(items[s..e].to_vec())
            } else {
                ExtValue::List(Vec::new())
            }
        }
        "REVERSE" => {
            if let Some(ExtValue::List(items)) = args.first() {
                let mut out = items.clone();
                out.reverse();
                ExtValue::List(out)
            } else {
                ExtValue::List(Vec::new())
            }
        }
        "UNIQUE" => {
            let field = args.get(1).map(ext_value_to_string);
            if let Some(ExtValue::List(items)) = args.first() {
                let mut seen = std::collections::HashSet::new();
                let mut out = Vec::new();
                for it in items {
                    let key = match (&field, it) {
                        (Some(f), ExtValue::Map(m)) => m.get(f).map(ext_value_to_string).unwrap_or_default(),
                        _ => ext_value_to_string(it),
                    };
                    if seen.insert(key) {
                        out.push(it.clone());
                    }
                }
                ExtValue::List(out)
            } else {
                ExtValue::List(Vec::new())
            }
        }
        "PLUCK" => {
            let field = args.get(1).map(ext_value_to_string).unwrap_or_default();
            if let Some(ExtValue::List(items)) = args.first() {
                let out = items
                    .iter()
                    .map(|it| match it {
                        ExtValue::Map(m) => m.get(&field).cloned().unwrap_or(ExtValue::Void),
                        _ => ExtValue::Void,
                    })
                    .collect();
                ExtValue::List(out)
            } else {
                ExtValue::List(Vec::new())
            }
        }
        "GROUP_BY" => {
            let field = args.get(1).map(ext_value_to_string).unwrap_or_default();
            let mut groups: BTreeMap<String, Vec<ExtValue>> = BTreeMap::new();
            if let Some(ExtValue::List(items)) = args.first() {
                for it in items {
                    let k = match it {
                        ExtValue::Map(m) => m.get(&field).map(ext_value_to_string).unwrap_or_default(),
                        _ => ext_value_to_string(it),
                    };
                    groups.entry(k).or_default().push(it.clone());
                }
            }
            ExtValue::Map(groups.into_iter().map(|(k, v)| (k, ExtValue::List(v))).collect())
        }
        "KEYS" => {
            if let Some(ExtValue::Map(m)) = args.first() {
                ExtValue::List(m.keys().cloned().map(ExtValue::Str).collect())
            } else {
                ExtValue::List(Vec::new())
            }
        }
        "MERGE" => {
            let mut out = match args.first() {
                Some(ExtValue::Map(m)) => m.clone(),
                _ => BTreeMap::new(),
            };
            if let Some(ExtValue::Map(m2)) = args.get(1) {
                for (k, v) in m2 {
                    out.insert(k.clone(), v.clone());
                }
            }
            ExtValue::Map(out)
        }
        "STARTS_WITH" => {
            let s = args.first().map(ext_value_to_string).unwrap_or_default();
            let p = args.get(1).map(ext_value_to_string).unwrap_or_default();
            ExtValue::Bool(s.starts_with(&p))
        }
        "ENDS_WITH" => {
            let s = args.first().map(ext_value_to_string).unwrap_or_default();
            let p = args.get(1).map(ext_value_to_string).unwrap_or_default();
            ExtValue::Bool(s.ends_with(&p))
        }
        "SUBSTR" => {
            let s = args.first().map(ext_value_to_string).unwrap_or_default();
            let chars: Vec<char> = s.chars().collect();
            let total = chars.len() as i64;
            let mut start = args.get(1).map(ext_as_f64).unwrap_or(0.0) as i64;
            if start < 0 { start = (total + start).max(0); }
            let s_idx = (start.min(total)) as usize;
            let len = args.get(2).map(|v| (ext_as_f64(v) as i64).max(0) as usize).unwrap_or(chars.len().saturating_sub(s_idx));
            let e_idx = (s_idx + len).min(chars.len());
            ExtValue::Str(chars[s_idx..e_idx].iter().collect())
        }
        "PAD_LEFT" | "PAD_RIGHT" => {
            let s = args.first().map(ext_value_to_string).unwrap_or_default();
            let width = args.get(1).map(ext_as_f64).unwrap_or(0.0).max(0.0) as usize;
            let pad_ch = args.get(2).map(ext_value_to_string).and_then(|p| p.chars().next()).unwrap_or(' ');
            let cur_len = s.chars().count();
            if cur_len >= width {
                ExtValue::Str(s)
            } else {
                let pad: String = std::iter::repeat_n(pad_ch, width - cur_len).collect();
                if name == "PAD_LEFT" {
                    ExtValue::Str(format!("{pad}{s}"))
                } else {
                    ExtValue::Str(format!("{s}{pad}"))
                }
            }
        }
        "URL_ENCODE" => {
            let s = args.first().map(ext_value_to_string).unwrap_or_default();
            ExtValue::Str(aion_ast::stdlib_helpers::url_encode(&s))
        }
        "URL_DECODE" => {
            let s = args.first().map(ext_value_to_string).unwrap_or_default();
            ExtValue::Str(aion_ast::stdlib_helpers::url_decode(&s))
        }
        "BASE64_ENCODE" => {
            fn ext_to_bytes(v: &ExtValue) -> Vec<u8> {
                match v {
                    ExtValue::Bytes(b) => b.clone(),
                    ExtValue::Str(s) => s.as_bytes().to_vec(),
                    ExtValue::List(items) => items
                        .iter()
                        .filter_map(|it| match it {
                            ExtValue::I32(n) => Some((*n & 0xFF) as u8),
                            ExtValue::F64(f) => Some((*f as i64 & 0xFF) as u8),
                            _ => None,
                        })
                        .collect(),
                    ExtValue::Map(m) => m.get("bytes").map(ext_to_bytes).unwrap_or_default(),
                    ExtValue::Void => Vec::new(),
                    other => ext_value_to_string(other).into_bytes(),
                }
            }
            let bytes = args.first().map(ext_to_bytes).unwrap_or_default();
            ExtValue::Str(aion_ast::stdlib_helpers::base64_encode_bytes(&bytes))
        }
        "BASE64_DECODE" => {
            let s = args.first().map(ext_value_to_string).unwrap_or_default();
            ExtValue::Bytes(aion_ast::stdlib_helpers::base64_decode_bytes(&s))
        }
        "CSV_PARSE" => {
            let s = args.first().map(ext_value_to_string).unwrap_or_default();
            let rows = aion_ast::stdlib_helpers::csv_parse(&s)
                .into_iter()
                .map(|m| ExtValue::Map(m.into_iter().map(|(k, v)| (k, ExtValue::Str(v))).collect()))
                .collect();
            ExtValue::List(rows)
        }
        "CSV_STRINGIFY" => {
            let rows: Vec<BTreeMap<String, String>> = match args.first() {
                Some(ExtValue::List(items)) => items
                    .iter()
                    .filter_map(|it| match it {
                        ExtValue::Map(m) => Some(m.iter().map(|(k, v)| (k.clone(), ext_value_to_string(v))).collect()),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            ExtValue::Str(aion_ast::stdlib_helpers::csv_stringify(&rows))
        }
        "RAND" => ExtValue::F64(aion_ast::stdlib_helpers::rand_f64()),
        "RAND_INT" => {
            let lo = args.first().map(ext_as_f64).unwrap_or(0.0) as i32;
            let hi = args.get(1).map(ext_as_f64).unwrap_or(100.0) as i32;
            ExtValue::I32(aion_ast::stdlib_helpers::rand_int(lo, hi))
        }
        "TO_INT" => {
            let n = args.first().map(ext_as_f64).unwrap_or(0.0);
            ExtValue::I32(n.trunc() as i32)
        }
        "TO_FLOAT" => {
            let n = args.first().map(ext_as_f64).unwrap_or(0.0);
            ExtValue::F64(n)
        }
        "TO_STR" => ExtValue::Str(args.first().map(ext_value_to_string).unwrap_or_default()),
        "MAP_GET" => {
            let key = args.get(1).map(ext_value_to_string).unwrap_or_default();
            let def = args.get(2).cloned().unwrap_or(ExtValue::Void);
            match args.first() {
                Some(ExtValue::Map(m)) => m.get(&key).cloned().unwrap_or(def),
                _ => def,
            }
        }
        "FILTER" => {
            let wf = args.get(1).map(ext_value_to_string).unwrap_or_default();
            let mv = args.get(2).map(ext_value_to_string).unwrap_or_default();
            let out = match args.first() {
                Some(ExtValue::List(items)) => items
                    .iter()
                    .filter(|el| match el {
                        ExtValue::Map(m) => m.get(&wf).map(ext_value_to_string).as_deref() == Some(mv.as_str()),
                        _ => false,
                    })
                    .cloned()
                    .collect(),
                _ => Vec::new(),
            };
            ExtValue::List(out)
        }
        "FIND" => {
            let wf = args.get(1).map(ext_value_to_string).unwrap_or_default();
            let mv = args.get(2).map(ext_value_to_string).unwrap_or_default();
            let mut found = ExtValue::Void;
            if let Some(ExtValue::List(items)) = args.first() {
                for el in items {
                    if let ExtValue::Map(m) = el {
                        if m.get(&wf).map(ext_value_to_string).as_deref() == Some(mv.as_str()) {
                            found = el.clone();
                            break;
                        }
                    }
                }
            }
            found
        }
        "AT" => {
            let idx = args
                .get(1)
                .and_then(|v| match v {
                    ExtValue::I32(n) => Some(*n),
                    ExtValue::F64(f) => Some(*f as i32),
                    ExtValue::Str(s) => s.parse::<i32>().ok(),
                    _ => None,
                })
                .unwrap_or(-1);
            let mut found = ExtValue::Void;
            if idx >= 0 {
                if let Some(ExtValue::List(items)) = args.first() {
                    if let Some(el) = items.get(idx as usize) {
                        found = el.clone();
                    }
                }
            }
            found
        }
        "FILTER_CONTAINS" => {
            let field = args.get(1).map(ext_value_to_string).unwrap_or_default();
            let q = args
                .get(2)
                .map(|v| ext_value_to_string(v).trim().to_lowercase())
                .unwrap_or_default();
            let out = match args.first() {
                Some(ExtValue::List(items)) if q.is_empty() => items.clone(),
                Some(ExtValue::List(items)) => items
                    .iter()
                    .filter(|el| match el {
                        ExtValue::Map(m) => m
                            .get(&field)
                            .map(|v| ext_value_to_string(v).to_lowercase().contains(&q))
                            .unwrap_or(false),
                        other => ext_value_to_string(other).to_lowercase().contains(&q),
                    })
                    .cloned()
                    .collect(),
                _ => Vec::new(),
            };
            ExtValue::List(out)
        }
        "SORT_BY" => {
            let field = args.get(1).map(ext_value_to_string).unwrap_or_default();
            let desc = args
                .get(2)
                .map(|v| ext_value_to_string(v).eq_ignore_ascii_case("desc"))
                .unwrap_or(false);
            let mut out = match args.first() {
                Some(ExtValue::List(items)) => items.clone(),
                _ => Vec::new(),
            };
            out.sort_by(|a, b| {
                let av = match a {
                    ExtValue::Map(m) => m.get(&field),
                    other => Some(other),
                };
                let bv = match b {
                    ExtValue::Map(m) => m.get(&field),
                    other => Some(other),
                };
                let ord = match (av, bv) {
                    (Some(ExtValue::I32(x)), Some(ExtValue::I32(y))) => x.cmp(y),
                    (Some(x), Some(y))
                        if matches!(x, ExtValue::I32(_) | ExtValue::F64(_))
                            && matches!(y, ExtValue::I32(_) | ExtValue::F64(_)) =>
                    {
                        ext_as_f64(x)
                            .partial_cmp(&ext_as_f64(y))
                            .unwrap_or(std::cmp::Ordering::Equal)
                    }
                    _ => {
                        let as_ = av.map(ext_value_to_string).unwrap_or_default();
                        let bs_ = bv.map(ext_value_to_string).unwrap_or_default();
                        as_.cmp(&bs_)
                    }
                };
                if desc { ord.reverse() } else { ord }
            });
            ExtValue::List(out)
        }
        "JSON_PARSE" => {
            let raw = args.first().map(ext_value_to_string).unwrap_or_default();
            let val: serde_json::Value = serde_json::from_str(&raw)
                .map_err(|e| RuntimeNetError::Eval(format!("JSON_PARSE failed: {e}")))?;
            if args.len() >= 2 && !val.is_object() {
                return Err(RuntimeNetError::Eval(
                    "JSON_PARSE with target model expects a JSON object".to_string(),
                ));
            }
            json_to_ext_value(&val)
        }
        "JSON_STRINGIFY" => {
            let v = args.first().cloned().unwrap_or(ExtValue::Void);
            let j = ext_value_to_json(&v);
            ExtValue::Str(serde_json::to_string(&j).unwrap_or_default())
        }
        "UID" => {
            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let seq = UID_COUNTER.fetch_add(1, Ordering::Relaxed);
            ExtValue::Str(format!("id_{ts}_{seq}"))
        }
        "NOW" => {
            let ts = config
                .get_env("AION_TEST_NOW_MS")
                .and_then(|raw| {
                    let trimmed = raw.trim();
                    trimmed.parse::<f64>().ok().filter(|v| v.is_finite()).or_else(|| {
                        let ms = aion_ast::stdlib_helpers::date_parse_ms(trimmed);
                        if ms > 0 || trimmed.starts_with("1970-01-01") {
                            Some(ms as f64)
                        } else {
                            None
                        }
                    })
                })
                .map(|ms| ms / 1000.0)
                .unwrap_or_else(|| {
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs_f64())
                        .unwrap_or(0.0)
                });
            ExtValue::F64(ts)
        }
        "REGEX_MATCH" => {
            let text = args
                .first()
                .map(ext_value_as_cow_str)
                .unwrap_or(Cow::Borrowed(""));
            let pattern = args
                .get(1)
                .map(ext_value_as_cow_str)
                .unwrap_or(Cow::Borrowed(""));
            let matched = with_cached_regex("REGEX_MATCH", &pattern, |re| re.is_match(&text))?;
            ExtValue::Bool(matched)
        }
        "REGEX_REPLACE" => {
            let text = args
                .first()
                .map(ext_value_as_cow_str)
                .unwrap_or(Cow::Borrowed(""));
            let pattern = args
                .get(1)
                .map(ext_value_as_cow_str)
                .unwrap_or(Cow::Borrowed(""));
            let repl = args
                .get(2)
                .map(ext_value_as_cow_str)
                .unwrap_or(Cow::Borrowed(""));
            let replaced = with_cached_regex("REGEX_REPLACE", &pattern, |re| {
                re.replace_all(&text, repl.as_ref()).into_owned()
            })?;
            ExtValue::Str(replaced)
        }
        "REGEX_FIND" => {
            let text = args
                .first()
                .map(ext_value_as_cow_str)
                .unwrap_or(Cow::Borrowed(""));
            let pattern = args
                .get(1)
                .map(ext_value_as_cow_str)
                .unwrap_or(Cow::Borrowed(""));
            let matches = with_cached_regex("REGEX_FIND", &pattern, |re| {
                re.find_iter(&text)
                    .map(|m| ExtValue::Str(m.as_str().to_string()))
                    .collect()
            })?;
            ExtValue::List(matches)
        }
        "SLEEP" => {
            let ms = match args.first() {
                Some(ExtValue::I32(v)) if *v > 0 => *v as u64,
                Some(ExtValue::F64(v)) if *v > 0.0 => *v as u64,
                _ => 0,
            };
            if ms > 0 {
                let mut remaining = ms;
                while remaining > 0 {
                    if ctx.is_cancelled() {
                        break;
                    }
                    let chunk = remaining.min(50);
                    std::thread::sleep(std::time::Duration::from_millis(chunk));
                    remaining -= chunk;
                }
            }
            ExtValue::Void
        }
        "LOG" => {
            let msg = match args.first() {
                Some(ExtValue::Map(_)) | Some(ExtValue::List(_)) => {
                    serde_json::to_string(&ExtValueJson(args.first().unwrap())).unwrap_or_default()
                }
                Some(v) => ext_value_to_string(v),
                None => String::new(),
            };
            let level = args
                .get(1)
                .map(|v| {
                    let s = ext_value_to_string(v);
                    let trimmed = s.trim();
                    if trimmed.is_empty() {
                        "INFO".to_string()
                    } else {
                        trimmed.to_ascii_uppercase()
                    }
                })
                .unwrap_or_else(|| "INFO".to_string());
            eprintln!("[AION][{level}] {msg}");
            ExtValue::Void
        }
        _ => return Ok(None),
    };
    Ok(Some(res))
}

fn eval_ctx_method(
    ctx: &mut RequestContext,
    method: &str,
    args: Vec<ExtValue>,
) -> Result<ExtValue, RuntimeNetError> {
    match method {
        "hdr" => {
            let key = args
                .first()
                .map(ext_value_to_string)
                .unwrap_or_default();
            Ok(ExtValue::Str(
                ctx.header(&key).unwrap_or_default().to_string(),
            ))
        }
        "get" => {
            let key = args
                .first()
                .map(ext_value_to_string)
                .unwrap_or_default();
            Ok(ctx.vars.get(&key).cloned().unwrap_or(ExtValue::Void))
        }
        "set" => {
            let key = args
                .first()
                .map(ext_value_to_string)
                .unwrap_or_default();
            let val = args.get(1).cloned().unwrap_or(ExtValue::Void);
            ctx.vars.insert(key, val);
            Ok(ExtValue::Void)
        }
        "param" => {
            let key = args
                .first()
                .map(ext_value_to_string)
                .unwrap_or_default();
            Ok(ExtValue::Str(
                ctx.params.get(&key).cloned().unwrap_or_default(),
            ))
        }
        "query" => {
            let key = args
                .first()
                .map(ext_value_to_string)
                .unwrap_or_default();
            Ok(ExtValue::Str(
                ctx.query.get(&key).cloned().unwrap_or_default(),
            ))
        }
        "raw_body" => Ok(ExtValue::Bytes(ctx.raw_body.clone())),
        "raw_body_str" => Ok(ExtValue::Str(
            String::from_utf8_lossy(&ctx.raw_body).into_owned(),
        )),
        "form_field" => {
            let key = args
                .first()
                .map(ext_value_to_string)
                .unwrap_or_default();
            Ok(ExtValue::Str(
                ctx.form_fields.get(&key).cloned().unwrap_or_default(),
            ))
        }
        "file_bytes" => {
            let key = args
                .first()
                .map(ext_value_to_string)
                .unwrap_or_default();
            Ok(ExtValue::Bytes(
                ctx.files
                    .get(&key)
                    .map(|f| f.bytes.clone())
                    .unwrap_or_default(),
            ))
        }
        "file_name" => {
            let key = args
                .first()
                .map(ext_value_to_string)
                .unwrap_or_default();
            Ok(ExtValue::Str(
                ctx.files
                    .get(&key)
                    .map(|f| f.filename.clone())
                    .unwrap_or_default(),
            ))
        }
        "file_content_type" => {
            let key = args
                .first()
                .map(ext_value_to_string)
                .unwrap_or_default();
            Ok(ExtValue::Str(
                ctx.files
                    .get(&key)
                    .map(|f| f.content_type.clone())
                    .unwrap_or_default(),
            ))
        }
        "has_file" => {
            let key = args
                .first()
                .map(ext_value_to_string)
                .unwrap_or_default();
            Ok(ExtValue::Bool(ctx.files.contains_key(&key)))
        }
        "is_cancelled" => Ok(ExtValue::Bool(ctx.is_cancelled())),
        other => Err(RuntimeNetError::Eval(format!(
            "unknown `ctx.{other}` method"
        ))),
    }
}

fn eval_binary(op: BinaryOp, l: ExtValue, r: ExtValue) -> Result<ExtValue, RuntimeNetError> {
    match (op, l, r) {
        (BinaryOp::Add, ExtValue::I32(a), ExtValue::I32(b)) => Ok(ExtValue::I32(a + b)),
        (BinaryOp::Sub, ExtValue::I32(a), ExtValue::I32(b)) => Ok(ExtValue::I32(a - b)),
        (BinaryOp::Mul, ExtValue::I32(a), ExtValue::I32(b)) => Ok(ExtValue::I32(a * b)),
        (BinaryOp::Div, ExtValue::I32(a), ExtValue::I32(b)) if b != 0 => {
            Ok(ExtValue::I32(a / b))
        }
        (BinaryOp::Mod, ExtValue::I32(a), ExtValue::I32(b)) => {
            Ok(ExtValue::I32(if b != 0 { a.checked_rem(b).unwrap_or(0) } else { 0 }))
        }
        (BinaryOp::Add, ExtValue::F64(a), ExtValue::F64(b)) => Ok(ExtValue::F64(a + b)),
        (BinaryOp::Sub, ExtValue::F64(a), ExtValue::F64(b)) => Ok(ExtValue::F64(a - b)),
        (BinaryOp::Mul, ExtValue::F64(a), ExtValue::F64(b)) => Ok(ExtValue::F64(a * b)),
        (BinaryOp::Div, ExtValue::F64(a), ExtValue::F64(b)) if b != 0.0 => {
            Ok(ExtValue::F64(a / b))
        }
        (BinaryOp::Mod, ExtValue::F64(a), ExtValue::F64(b)) => {
            Ok(ExtValue::F64(if b != 0.0 && b.is_finite() { let r = a % b; if r.is_finite() { r } else { 0.0 } } else { 0.0 }))
        }
        (BinaryOp::Add, ExtValue::I32(a), ExtValue::F64(b)) => Ok(ExtValue::F64(a as f64 + b)),
        (BinaryOp::Add, ExtValue::F64(a), ExtValue::I32(b)) => Ok(ExtValue::F64(a + b as f64)),
        (BinaryOp::Sub, ExtValue::I32(a), ExtValue::F64(b)) => Ok(ExtValue::F64(a as f64 - b)),
        (BinaryOp::Sub, ExtValue::F64(a), ExtValue::I32(b)) => Ok(ExtValue::F64(a - b as f64)),
        (BinaryOp::Mul, ExtValue::I32(a), ExtValue::F64(b)) => Ok(ExtValue::F64(a as f64 * b)),
        (BinaryOp::Mul, ExtValue::F64(a), ExtValue::I32(b)) => Ok(ExtValue::F64(a * b as f64)),
        (BinaryOp::Div, ExtValue::I32(a), ExtValue::F64(b)) if b != 0.0 => {
            Ok(ExtValue::F64(a as f64 / b))
        }
        (BinaryOp::Div, ExtValue::F64(a), ExtValue::I32(b)) if b != 0 => {
            Ok(ExtValue::F64(a / b as f64))
        }
        (BinaryOp::Mod, ExtValue::I32(a), ExtValue::F64(b)) => {
            Ok(ExtValue::F64(if b != 0.0 && b.is_finite() { let r = a as f64 % b; if r.is_finite() { r } else { 0.0 } } else { 0.0 }))
        }
        (BinaryOp::Mod, ExtValue::F64(a), ExtValue::I32(b)) => {
            Ok(ExtValue::F64(if b != 0 { let r = a % b as f64; if r.is_finite() { r } else { 0.0 } } else { 0.0 }))
        }
        (BinaryOp::Add, ExtValue::Str(a), b) => {
            Ok(ExtValue::Str(format!("{a}{}", ext_value_to_string(&b))))
        }
        (BinaryOp::Add, a, ExtValue::Str(b)) => {
            Ok(ExtValue::Str(format!("{}{b}", ext_value_to_string(&a))))
        }
        (BinaryOp::Eq, a, b) => Ok(ExtValue::Bool(a == b)),
        (BinaryOp::Ne, a, b) => Ok(ExtValue::Bool(a != b)),
        (BinaryOp::Lt, ExtValue::I32(a), ExtValue::I32(b)) => Ok(ExtValue::Bool(a < b)),
        (BinaryOp::Le, ExtValue::I32(a), ExtValue::I32(b)) => Ok(ExtValue::Bool(a <= b)),
        (BinaryOp::Gt, ExtValue::I32(a), ExtValue::I32(b)) => Ok(ExtValue::Bool(a > b)),
        (BinaryOp::Ge, ExtValue::I32(a), ExtValue::I32(b)) => Ok(ExtValue::Bool(a >= b)),
        (BinaryOp::Lt, ExtValue::F64(a), ExtValue::F64(b)) => Ok(ExtValue::Bool(a < b)),
        (BinaryOp::Le, ExtValue::F64(a), ExtValue::F64(b)) => Ok(ExtValue::Bool(a <= b)),
        (BinaryOp::Gt, ExtValue::F64(a), ExtValue::F64(b)) => Ok(ExtValue::Bool(a > b)),
        (BinaryOp::Ge, ExtValue::F64(a), ExtValue::F64(b)) => Ok(ExtValue::Bool(a >= b)),
        (BinaryOp::Lt, ExtValue::I32(a), ExtValue::F64(b)) => Ok(ExtValue::Bool((a as f64) < b)),
        (BinaryOp::Le, ExtValue::I32(a), ExtValue::F64(b)) => Ok(ExtValue::Bool((a as f64) <= b)),
        (BinaryOp::Gt, ExtValue::I32(a), ExtValue::F64(b)) => Ok(ExtValue::Bool((a as f64) > b)),
        (BinaryOp::Ge, ExtValue::I32(a), ExtValue::F64(b)) => Ok(ExtValue::Bool((a as f64) >= b)),
        (BinaryOp::Lt, ExtValue::F64(a), ExtValue::I32(b)) => Ok(ExtValue::Bool(a < (b as f64))),
        (BinaryOp::Le, ExtValue::F64(a), ExtValue::I32(b)) => Ok(ExtValue::Bool(a <= (b as f64))),
        (BinaryOp::Gt, ExtValue::F64(a), ExtValue::I32(b)) => Ok(ExtValue::Bool(a > (b as f64))),
        (BinaryOp::Ge, ExtValue::F64(a), ExtValue::I32(b)) => Ok(ExtValue::Bool(a >= (b as f64))),
        (BinaryOp::And, ExtValue::Bool(a), ExtValue::Bool(b)) => Ok(ExtValue::Bool(a && b)),
        (BinaryOp::Or, ExtValue::Bool(a), ExtValue::Bool(b)) => Ok(ExtValue::Bool(a || b)),
        _ => Err(RuntimeNetError::Eval(
            "incompatible operand types for binary operator".to_string(),
        )),
    }
}

fn ext_value_to_string(v: &ExtValue) -> String {
    match v {
        ExtValue::Str(s) => s.clone(),
        ExtValue::I32(n) => n.to_string(),
        ExtValue::F64(f) => f.to_string(),
        ExtValue::Bool(b) => b.to_string(),
        ExtValue::Ts(t) => t.to_string(),
        ExtValue::Void => String::new(),
        other => format!("{other:?}"),
    }
}

fn ext_as_f64(v: &ExtValue) -> f64 {
    match v {
        ExtValue::F64(f) => *f,
        ExtValue::I32(i) => *i as f64,
        ExtValue::Str(s) => s.trim().parse::<f64>().unwrap_or(0.0),
        ExtValue::Bool(b) => if *b { 1.0 } else { 0.0 },
        _ => 0.0,
    }
}

fn collect_ext_map(program: &Program) -> HashMap<&str, &ExtNode> {
    let mut map = HashMap::new();
    for node in &program.nodes {
        if let NodeKind::Ext(ext) = &node.kind {
            map.insert(ext.alias.as_str(), ext);
        }
    }
    map
}

fn collect_fn_map(program: &Program) -> HashMap<&str, &FnNode> {
    let mut map = HashMap::new();
    for node in &program.nodes {
        if let NodeKind::Fn(f) = &node.kind {
            map.insert(node.id.as_str(), f);
        }
    }
    map
}

fn extract_multipart_boundary(content_type: &str) -> Option<String> {
    let lower = content_type.to_ascii_lowercase();
    if !lower.starts_with("multipart/form-data") {
        return None;
    }
    for part in content_type.split(';').skip(1) {
        let trimmed = part.trim();
        if let Some(rest) = trimmed.strip_prefix("boundary=").or_else(|| {
            if trimmed.len() >= 9 && trimmed[..9].eq_ignore_ascii_case("boundary=") {
                Some(&trimmed[9..])
            } else {
                None
            }
        }) {
            let unquoted = rest.trim().trim_matches('"');
            if !unquoted.is_empty() {
                return Some(unquoted.to_string());
            }
        }
    }
    None
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn extract_quoted_param(header_val: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=");
    for seg in header_val.split(';') {
        let trimmed = seg.trim();
        if trimmed.len() >= needle.len() && trimmed[..needle.len()].eq_ignore_ascii_case(&needle) {
            let val = trimmed[needle.len()..].trim().trim_matches('"');
            return Some(val.to_string());
        }
    }
    None
}

fn parse_multipart_body(
    body: &[u8],
    boundary: &str,
) -> (HashMap<String, String>, HashMap<String, UploadedFile>) {
    let mut fields = HashMap::new();
    let mut files = HashMap::new();
    let delim = format!("--{boundary}").into_bytes();
    let mut pos = match find_bytes(body, &delim) {
        Some(i) => i + delim.len(),
        None => return (fields, files),
    };

    loop {
        if pos >= body.len() {
            break;
        }
        // Closing boundary "--"
        if body[pos..].starts_with(b"--") {
            break;
        }
        // Skip CRLF or LF after boundary
        if body[pos..].starts_with(b"\r\n") {
            pos += 2;
        } else if body[pos..].starts_with(b"\n") {
            pos += 1;
        }

        let rest = &body[pos..];
        let next_delim_rel = match find_bytes(rest, &delim) {
            Some(i) => i,
            None => break,
        };
        let mut part = &rest[..next_delim_rel];
        // Strip trailing CRLF or LF before the next boundary
        if part.ends_with(b"\r\n") {
            part = &part[..part.len() - 2];
        } else if part.ends_with(b"\n") {
            part = &part[..part.len() - 1];
        }

        let (hdr_bytes, content_bytes) = if let Some(sep) = find_bytes(part, b"\r\n\r\n") {
            (&part[..sep], &part[sep + 4..])
        } else if let Some(sep) = find_bytes(part, b"\n\n") {
            (&part[..sep], &part[sep + 2..])
        } else {
            pos += next_delim_rel + delim.len();
            continue;
        };

        let hdr_str = String::from_utf8_lossy(hdr_bytes);
        let mut name: Option<String> = None;
        let mut filename: Option<String> = None;
        let mut part_ct = String::new();
        for line in hdr_str.lines() {
            if let Some((k, v)) = line.split_once(':') {
                let k_low = k.trim().to_ascii_lowercase();
                let v_trim = v.trim();
                if k_low == "content-disposition" {
                    name = extract_quoted_param(v_trim, "name");
                    filename = extract_quoted_param(v_trim, "filename");
                } else if k_low == "content-type" {
                    part_ct = v_trim.to_string();
                }
            }
        }

        if let Some(field_name) = name {
            if let Some(fname) = filename {
                files.insert(
                    field_name,
                    UploadedFile {
                        filename: fname,
                        content_type: part_ct,
                        bytes: content_bytes.to_vec(),
                    },
                );
            } else {
                fields.insert(
                    field_name,
                    String::from_utf8_lossy(content_bytes).into_owned(),
                );
            }
        }

        pos += next_delim_rel + delim.len();
    }

    (fields, files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multipart_form_fields_and_binary_files() {
        let ct = "multipart/form-data; boundary=----AionBoundary";
        let boundary = extract_multipart_boundary(ct).unwrap();
        assert_eq!(boundary, "----AionBoundary");

        let mut body = Vec::new();
        body.extend_from_slice(b"------AionBoundary\r\n");
        body.extend_from_slice(b"Content-Disposition: form-data; name=\"title\"\r\n\r\n");
        body.extend_from_slice(b"Factura 123\r\n");
        body.extend_from_slice(b"------AionBoundary\r\n");
        body.extend_from_slice(
            b"Content-Disposition: form-data; name=\"doc\"; filename=\"inv.pdf\"\r\n",
        );
        body.extend_from_slice(b"Content-Type: application/pdf\r\n\r\n");
        body.extend_from_slice(&[0x25, 0x50, 0x44, 0x46, 0x00, 0xFF]);
        body.extend_from_slice(b"\r\n------AionBoundary--\r\n");

        let (fields, files) = parse_multipart_body(&body, &boundary);
        assert_eq!(fields.get("title").map(|s| s.as_str()), Some("Factura 123"));
        let f = files.get("doc").unwrap();
        assert_eq!(f.filename, "inv.pdf");
        assert_eq!(f.content_type, "application/pdf");
        assert_eq!(f.bytes, vec![0x25, 0x50, 0x44, 0x46, 0x00, 0xFF]);
    }

    #[test]
    fn mixed_i32_f64_comparisons_support_le_and_ge() {
        assert_eq!(
            eval_binary(BinaryOp::Ge, ExtValue::I32(10), ExtValue::F64(0.0)).unwrap(),
            ExtValue::Bool(true)
        );
        assert_eq!(
            eval_binary(BinaryOp::Le, ExtValue::I32(10), ExtValue::F64(10.0)).unwrap(),
            ExtValue::Bool(true)
        );
        assert_eq!(
            eval_binary(BinaryOp::Ge, ExtValue::F64(0.0), ExtValue::I32(0)).unwrap(),
            ExtValue::Bool(true)
        );
        assert_eq!(
            eval_binary(BinaryOp::Le, ExtValue::F64(9.5), ExtValue::I32(10)).unwrap(),
            ExtValue::Bool(true)
        );
    }

    #[test]
    fn cached_regex_reuses_compiled_patterns() {
        let pat = "^[A-Z]{2,4}-[0-9]{3,5}$";
        assert!(with_cached_regex("REGEX_MATCH", pat, |re| re.is_match("AB-100")).unwrap());
        assert!(with_cached_regex("REGEX_MATCH", pat, |re| re.is_match("XYZ-9999")).unwrap());
        assert!(!with_cached_regex("REGEX_MATCH", pat, |re| re.is_match("BADSKU")).unwrap());
    }
}
