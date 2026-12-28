use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use aion_ast::{
    AionType, BinaryOp, EnumNode, Expr, ExprKind, FlowControl, FnNode, JobNode, ModelNode,
    NodeKind, Program, PropValue, SignalNode, Stmt,
};
use crate::codegen_util::sanitize_c_ident;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RtTarget {
    LinuxRt,
    Zephyr,
}

impl Default for RtTarget {
    fn default() -> Self {
        Self::LinuxRt
    }
}

impl RtTarget {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "linux-rt" | "linux" | "preempt-rt" | "posix" => Ok(Self::LinuxRt),
            "zephyr" | "stm32" | "rtos" => Ok(Self::Zephyr),
            other => Err(format!(
                "unsupported RT target `{other}` (expected `linux-rt` or `zephyr`; for ESP32 use `aion build esp32`)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::LinuxRt => "linux-rt",
            Self::Zephyr => "zephyr",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RtBuildOptions {
    pub app_name: String,
    pub target: RtTarget,
    pub out_dir: PathBuf,
    pub generate_only: bool,
}

impl Default for RtBuildOptions {
    fn default() -> Self {
        Self {
            app_name: "aion_rt_controller".to_string(),
            target: RtTarget::LinuxRt,
            out_dir: PathBuf::from("build/rt"),
            generate_only: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RtBenchResult {
    pub ok: bool,
    pub job_id: String,
    pub hz: u64,
    pub deadline_us: u64,
    pub ticks: u64,
    pub exec_min_us: i64,
    pub exec_p50_us: i64,
    pub exec_p99_us: i64,
    pub exec_max_us: i64,
    pub jitter_min_us: i64,
    pub jitter_p50_us: i64,
    pub jitter_p99_us: i64,
    pub jitter_max_us: i64,
    pub overruns: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct RtBuildResult {
    pub ok: bool,
    pub target: String,
    pub project_dir: String,
    pub main_c: String,
    pub ext_header: String,
    pub rt_jobs: usize,
    pub functions: usize,
    pub models: usize,
    pub built: bool,
}

struct RtJobCfg {
    hz: u64,
    deadline_us: u64,
    watchdog_ms: u64,
    core: u32,
    priority: u32,
    max_misses: u32,
    on_fault: Option<String>,
}

fn parse_rt_cfg(job: &JobNode) -> RtJobCfg {
    let mut cfg = RtJobCfg {
        hz: 500,
        deadline_us: 1000,
        watchdog_ms: 10,
        core: 0,
        priority: 80,
        max_misses: 1,
        on_fault: None,
    };
    for prop in &job.props {
        match prop.key.as_str() {
            "hz" => {
                if let PropValue::Int(v) = prop.value {
                    cfg.hz = v.clamp(1, 10_000) as u64;
                }
            }
            "deadline_us" => {
                if let PropValue::Int(v) = prop.value {
                    if v > 0 {
                        cfg.deadline_us = v as u64;
                    }
                }
            }
            "watchdog_ms" => {
                if let PropValue::Int(v) = prop.value {
                    if v > 0 {
                        cfg.watchdog_ms = v as u64;
                    }
                }
            }
            "core" => {
                if let PropValue::Int(v) = prop.value {
                    if v >= 0 {
                        cfg.core = v as u32;
                    }
                }
            }
            "priority" => {
                if let PropValue::Int(v) = prop.value {
                    if v > 0 {
                        cfg.priority = v.clamp(1, 99) as u32;
                    }
                }
            }
            "max_misses" => {
                if let PropValue::Int(v) = prop.value {
                    if v > 0 {
                        cfg.max_misses = v.clamp(1, 1000) as u32;
                    }
                }
            }
            "on_fault" => {
                if let PropValue::Ident(ref s) | PropValue::Str(ref s) = prop.value {
                    cfg.on_fault = Some(s.clone());
                }
            }
            _ => {}
        }
    }
    cfg
}

fn c_type(ty: &AionType, models: &BTreeMap<String, &ModelNode>, enums: &BTreeMap<String, &EnumNode>) -> String {
    match ty {
        AionType::I32 | AionType::Ts => "int32_t".to_string(),
        AionType::U32 => "uint32_t".to_string(),
        AionType::I64 => "int64_t".to_string(),
        AionType::U64 => "uint64_t".to_string(),
        AionType::F64 => "double".to_string(),
        AionType::Bool => "bool".to_string(),
        AionType::Void => "void".to_string(),
        AionType::ModelRef(id) => {
            if let Some(m) = models.get(id.as_str()) {
                format!("Aion_{}", sanitize_c_ident(&m.name))
            } else {
                "int32_t".to_string()
            }
        }
        AionType::EnumRef(id) => {
            if enums.contains_key(id.as_str()) {
                format!("AionEnum_{}", sanitize_c_ident(id.as_str().trim_start_matches('#')))
            } else {
                "int32_t".to_string()
            }
        }
        _ => "double".to_string(),
    }
}

fn is_zero_heap_rt_type(
    ty: &AionType,
    models: &BTreeMap<String, &ModelNode>,
    seen: &mut BTreeSet<String>,
) -> bool {
    match ty {
        AionType::I32
        | AionType::U32
        | AionType::I64
        | AionType::U64
        | AionType::F64
        | AionType::Bool
        | AionType::Ts
        | AionType::EnumRef(_) => true,
        AionType::ModelRef(id) => {
            if !seen.insert(id.as_str().to_string()) {
                return true;
            }
            if let Some(m) = models.get(id.as_str()) {
                m.fields
                    .iter()
                    .all(|f| is_zero_heap_rt_type(&f.ty, models, seen))
            } else {
                false
            }
        }
        _ => false,
    }
}

fn collect_signals_in_stmts(stmts: &[Stmt], out: &mut BTreeSet<String>) {
    for stmt in stmts {
        match stmt {
            Stmt::Let { value, .. } => collect_signals_in_expr(value, out),
            Stmt::Assign { name, value, .. } => {
                if name.starts_with("#S") {
                    out.insert(name.clone());
                }
                collect_signals_in_expr(value, out);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                collect_signals_in_expr(cond, out);
                collect_signals_in_stmts(then_body, out);
                if let Some(eb) = else_body {
                    collect_signals_in_stmts(eb, out);
                }
            }
            Stmt::Expr { expr, .. } => collect_signals_in_expr(expr, out),
            _ => {}
        }
    }
}

fn collect_signals_in_expr(expr: &Expr, out: &mut BTreeSet<String>) {
    match &expr.kind {
        ExprKind::NodeRef(id) if id.as_str().starts_with("#S") => {
            out.insert(id.as_str().to_string());
        }
        ExprKind::Call { callee, args } => {
            collect_signals_in_expr(callee, out);
            for a in args {
                collect_signals_in_expr(a, out);
            }
        }
        ExprKind::Binary { left, right, .. } => {
            collect_signals_in_expr(left, out);
            collect_signals_in_expr(right, out);
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            collect_signals_in_expr(cond, out);
            collect_signals_in_expr(then_expr, out);
            collect_signals_in_expr(else_expr, out);
        }
        ExprKind::Not(inner) | ExprKind::Member { object: inner, .. } => {
            collect_signals_in_expr(inner, out);
        }
        ExprKind::Object(fields) => {
            for (_, v) in fields {
                collect_signals_in_expr(v, out);
            }
        }
        _ => {}
    }
}

fn collect_ext_calls_in_stmts(
    stmts: &[Stmt],
    ext_aliases: &HashMap<String, String>,
    calls: &mut BTreeSet<(String, String, usize)>,
) {
    for stmt in stmts {
        match stmt {
            Stmt::Let { value, .. } | Stmt::Assign { value, .. } => {
                collect_ext_calls_in_expr(value, ext_aliases, calls);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                collect_ext_calls_in_expr(cond, ext_aliases, calls);
                collect_ext_calls_in_stmts(then_body, ext_aliases, calls);
                if let Some(eb) = else_body {
                    collect_ext_calls_in_stmts(eb, ext_aliases, calls);
                }
            }
            Stmt::Expr { expr, .. } => collect_ext_calls_in_expr(expr, ext_aliases, calls),
            _ => {}
        }
    }
}

fn collect_ext_calls_in_expr(
    expr: &Expr,
    ext_aliases: &HashMap<String, String>,
    calls: &mut BTreeSet<(String, String, usize)>,
) {
    match &expr.kind {
        ExprKind::Call { callee, args } => {
            for a in args {
                collect_ext_calls_in_expr(a, ext_aliases, calls);
            }
            if let ExprKind::Member { object, field } = &callee.kind {
                if let ExprKind::Ident(alias) = &object.kind {
                    if ext_aliases.contains_key(alias) {
                        calls.insert((alias.clone(), field.clone(), args.len()));
                    }
                }
            }
        }
        ExprKind::Binary { left, right, .. } => {
            collect_ext_calls_in_expr(left, ext_aliases, calls);
            collect_ext_calls_in_expr(right, ext_aliases, calls);
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            collect_ext_calls_in_expr(cond, ext_aliases, calls);
            collect_ext_calls_in_expr(then_expr, ext_aliases, calls);
            collect_ext_calls_in_expr(else_expr, ext_aliases, calls);
        }
        ExprKind::Not(inner) | ExprKind::Member { object: inner, .. } => {
            collect_ext_calls_in_expr(inner, ext_aliases, calls);
        }
        ExprKind::Object(fields) => {
            for (_, v) in fields {
                collect_ext_calls_in_expr(v, ext_aliases, calls);
            }
        }
        _ => {}
    }
}

fn emit_rt_expr(
    expr: &Expr,
    ext_aliases: &HashMap<String, String>,
    enums: &BTreeMap<String, &EnumNode>,
    ret_c_ty: Option<&str>,
) -> String {
    match &expr.kind {
        ExprKind::Object(fields) => {
            let inits: Vec<String> = fields
                .iter()
                .map(|(k, v)| {
                    format!(
                        ".{} = {}",
                        sanitize_c_ident(k),
                        emit_rt_expr(v, ext_aliases, enums, None)
                    )
                })
                .collect();
            if let Some(ty_name) = ret_c_ty {
                format!("({ty_name}){{ {} }}", inits.join(", "))
            } else {
                format!("{{ {} }}", inits.join(", "))
            }
        }
        ExprKind::Int(n) => format!("{n}"),
        ExprKind::Float(f) => {
            if f.fract() == 0.0 {
                format!("{f:.1}")
            } else {
                format!("{f}")
            }
        }
        ExprKind::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        ExprKind::Ident(id) => sanitize_c_ident(id),
        ExprKind::NodeRef(id) => sanitize_c_ident(id.as_str().trim_start_matches('#')),
        ExprKind::Member { object, field } => {
            if let ExprKind::NodeRef(id) = &object.kind {
                if enums.contains_key(id.as_str()) {
                    return format!(
                        "AION_ENUM_{}_{}",
                        sanitize_c_ident(id.as_str().trim_start_matches('#')).to_ascii_uppercase(),
                        sanitize_c_ident(field).to_ascii_uppercase()
                    );
                }
            }
            format!(
                "{}.{}",
                emit_rt_expr(object, ext_aliases, enums, None),
                sanitize_c_ident(field)
            )
        }
        ExprKind::Not(inner) => format!("(!({}))", emit_rt_expr(inner, ext_aliases, enums, None)),
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => format!(
            "(({}) ? ({}) : ({}))",
            emit_rt_expr(cond, ext_aliases, enums, None),
            emit_rt_expr(then_expr, ext_aliases, enums, ret_c_ty),
            emit_rt_expr(else_expr, ext_aliases, enums, ret_c_ty),
        ),
        ExprKind::Binary { op, left, right } => {
            let l = emit_rt_expr(left, ext_aliases, enums, None);
            let r = emit_rt_expr(right, ext_aliases, enums, None);
            if matches!(op, BinaryOp::Coalesce) {
                return format!("(({l}) ? ({l}) : ({r}))");
            }
            if matches!(op, BinaryOp::Mod) {
                return format!("((int64_t)({r}) != 0 ? (int64_t)({l}) % (int64_t)({r}) : 0)");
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
                BinaryOp::Gt => ">",
                BinaryOp::Le => "<=",
                BinaryOp::Ge => ">=",
                BinaryOp::And => "&&",
                BinaryOp::Or => "||",
                BinaryOp::Coalesce => unreachable!(),
            };
            format!("({l} {sym} {r})")
        }
        ExprKind::Call { callee, args } => {
            let cargs: Vec<String> = args
                .iter()
                .map(|a| emit_rt_expr(a, ext_aliases, enums, None))
                .collect();
            if let ExprKind::NodeRef(target_id) = &callee.kind {
                if target_id.as_str().starts_with("#FN") {
                    let fn_name = format!(
                        "aion_fn_{}",
                        sanitize_c_ident(target_id.as_str().trim_start_matches('#'))
                    );
                    return format!("{fn_name}({})", cargs.join(", "));
                }
            }
            if let ExprKind::Member { object, field } = &callee.kind {
                if let ExprKind::Ident(alias) = &object.kind {
                    if alias == "ctx" {
                        match field.as_str() {
                            "tick" => return "aion_rt_tick".to_string(),
                            "dt_s" => return "aion_rt_dt_s".to_string(),
                            "overruns" => return "aion_rt_overruns".to_string(),
                            _ => {}
                        }
                    }
                    if ext_aliases.contains_key(alias) {
                        let hook = format!(
                            "aion_ext_{}_{}",
                            sanitize_c_ident(alias),
                            sanitize_c_ident(field)
                        );
                        return format!("{hook}({})", cargs.join(", "));
                    }
                }
            }
            if let ExprKind::Ident(name) = &callee.kind {
                let a0 = cargs.first().map(String::as_str).unwrap_or("0.0");
                let a1 = cargs.get(1).map(String::as_str).unwrap_or("0.0");
                let a2 = cargs.get(2).map(String::as_str).unwrap_or("0.0");
                match name.to_ascii_uppercase().as_str() {
                    "CLAMP" => return format!("aion_clamp({a0}, {a1}, {a2})"),
                    "ABS" => return format!("fabs({a0})"),
                    "FLOOR" => return format!("floor({a0})"),
                    "CEIL" => return format!("ceil({a0})"),
                    "ROUND" => return format!("round({a0})"),
                    "MIN" => return format!("fmin({a0}, {a1})"),
                    "MAX" => return format!("fmax({a0}, {a1})"),
                    "SQRT" => return format!("sqrt({a0})"),
                    "POW" => return format!("pow({a0}, {a1})"),
                    "HYPOT" => return format!("hypot({a0}, {a1})"),
                    "SIN" => return format!("sin({a0})"),
                    "COS" => return format!("cos({a0})"),
                    "TAN" => return format!("tan({a0})"),
                    "ASIN" => return format!("asin({a0})"),
                    "ACOS" => return format!("acos({a0})"),
                    "ATAN" => return format!("atan({a0})"),
                    "ATAN2" => return format!("atan2({a0}, {a1})"),
                    "LN" => return format!("log({a0})"),
                    "LOG10" => return format!("log10({a0})"),
                    "EXP" => return format!("exp({a0})"),
                    "LERP" => return format!("aion_lerp({a0}, {a1}, {a2})"),
                    "SIGN" => return format!("aion_sign({a0})"),
                    "RAD" => return format!("aion_rad({a0})"),
                    "DEG" => return format!("aion_deg({a0})"),
                    "PI" => return "3.14159265358979323846".to_string(),
                    "TO_INT" => return format!("((int32_t)({a0}))"),
                    "TO_FLOAT" => return format!("((double)({a0}))"),
                    _ => {}
                }
            }
            format!(
                "{}({})",
                emit_rt_expr(callee, ext_aliases, enums, None),
                cargs.join(", ")
            )
        }
        _ => "0".to_string(),
    }
}

fn infer_c_let_type(
    explicit_ty: Option<&AionType>,
    value: &Expr,
    models: &BTreeMap<String, &ModelNode>,
    enums: &BTreeMap<String, &EnumNode>,
    signals: &BTreeMap<String, &SignalNode>,
    fn_ret_types: &HashMap<String, String>,
) -> String {
    if let Some(t) = explicit_ty {
        return c_type(t, models, enums);
    }
    match &value.kind {
        ExprKind::Bool(_) | ExprKind::Not(_) => "bool".to_string(),
        ExprKind::Int(_) => "int32_t".to_string(),
        ExprKind::NodeRef(id) => {
            if let Some(sig) = signals.get(id.as_str()) {
                return c_type(&sig.ty, models, enums);
            }
            "double".to_string()
        }
        ExprKind::Call { callee, .. } => {
            if let ExprKind::NodeRef(id) = &callee.kind {
                if let Some(rt) = fn_ret_types.get(id.as_str()) {
                    return rt.clone();
                }
            }
            if let ExprKind::Member { object, field } = &callee.kind {
                if let ExprKind::Ident(alias) = &object.kind {
                    if alias == "ctx" {
                        return match field.as_str() {
                            "tick" => "int64_t".to_string(),
                            "overruns" => "int32_t".to_string(),
                            _ => "double".to_string(),
                        };
                    }
                }
            }
            "double".to_string()
        }
        ExprKind::Binary {
            op:
                BinaryOp::Eq
                | BinaryOp::Ne
                | BinaryOp::Lt
                | BinaryOp::Gt
                | BinaryOp::Le
                | BinaryOp::Ge
                | BinaryOp::And
                | BinaryOp::Or,
            ..
        } => "bool".to_string(),
        _ => "double".to_string(),
    }
}

fn emit_rt_stmts(
    stmts: &[Stmt],
    indent: &str,
    ext_aliases: &HashMap<String, String>,
    models: &BTreeMap<String, &ModelNode>,
    enums: &BTreeMap<String, &EnumNode>,
    signals: &BTreeMap<String, &SignalNode>,
    fn_ret_types: &HashMap<String, String>,
    ret_c_ty: Option<&str>,
    out: &mut String,
) {
    for stmt in stmts {
        match stmt {
            Stmt::Let {
                name, ty, value, ..
            } => {
                let c_name = sanitize_c_ident(name);
                let c_ty = infer_c_let_type(ty.as_ref(), value, models, enums, signals, fn_ret_types);
                let rhs = emit_rt_expr(value, ext_aliases, enums, Some(c_ty.as_str()));
                out.push_str(&format!("{indent}AION_UNUSED {c_ty} {c_name} = {rhs};\n"));
            }
            Stmt::Assign { name, value, .. } => {
                let c_name = sanitize_c_ident(name.trim_start_matches('#'));
                let target_ty = if name.starts_with("#S") {
                    signals
                        .get(name.as_str())
                        .map(|s| c_type(&s.ty, models, enums))
                } else {
                    None
                };
                let rhs = emit_rt_expr(value, ext_aliases, enums, target_ty.as_deref());
                out.push_str(&format!("{indent}{c_name} = {rhs};\n"));
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                let c_cond = emit_rt_expr(cond, ext_aliases, enums, None);
                out.push_str(&format!("{indent}if ({c_cond}) {{\n"));
                emit_rt_stmts(
                    then_body,
                    &format!("{indent}    "),
                    ext_aliases,
                    models,
                    enums,
                    signals,
                    fn_ret_types,
                    ret_c_ty,
                    out,
                );
                if let Some(eb) = else_body {
                    out.push_str(&format!("{indent}}} else {{\n"));
                    emit_rt_stmts(
                        eb,
                        &format!("{indent}    "),
                        ext_aliases,
                        models,
                        enums,
                        signals,
                        fn_ret_types,
                        ret_c_ty,
                        out,
                    );
                }
                out.push_str(&format!("{indent}}}\n"));
            }
            Stmt::Expr { expr, flow, .. } => {
                let c_expr = emit_rt_expr(
                    expr,
                    ext_aliases,
                    enums,
                    if matches!(flow, Some(FlowControl::Ret)) {
                        ret_c_ty
                    } else {
                        None
                    },
                );
                match flow {
                    Some(FlowControl::Ret) => out.push_str(&format!("{indent}return {c_expr};\n")),
                    _ => out.push_str(&format!("{indent}{c_expr};\n")),
                }
            }
            _ => {}
        }
    }
}

/// Generates a hardware-agnostic Hard Real-Time C99 project targeting either:
/// - `linux-rt` (`PREEMPT_RT` / POSIX: `mlockall`, `SCHED_FIFO`, `clock_nanosleep(TIMER_ABSTIME)`, CPU affinity)
/// - `zephyr` (Zephyr RTOS for STM32H7, Pixhawk-class flight controllers, RP2040, NXP, etc.)
pub fn generate_rt_project(
    program: &Program,
    opts: &RtBuildOptions,
) -> Result<RtBuildResult, String> {
    let proj_name = sanitize_c_ident(&opts.app_name).to_ascii_lowercase();
    fs::create_dir_all(&opts.out_dir)
        .map_err(|e| format!("failed to create {}: {e}", opts.out_dir.display()))?;

    let mut ext_aliases: HashMap<String, String> = HashMap::new();
    let mut enums: BTreeMap<String, &EnumNode> = BTreeMap::new();
    let mut models: BTreeMap<String, &ModelNode> = BTreeMap::new();
    let mut signals: BTreeMap<String, &SignalNode> = BTreeMap::new();
    let mut fns: Vec<(String, &FnNode)> = Vec::new();
    let mut rt_jobs: Vec<(String, &JobNode)> = Vec::new();

    for node in &program.nodes {
        match &node.kind {
            NodeKind::Ext(ext) => {
                ext_aliases.insert(ext.alias.clone(), ext.module_id.clone());
            }
            NodeKind::Enum(e) => {
                enums.insert(node.id.as_str().to_string(), e);
            }
            NodeKind::Model(m) => {
                models.insert(node.id.as_str().to_string(), m);
            }
            NodeKind::Signal(s) => {
                signals.insert(node.id.as_str().to_string(), s);
            }
            NodeKind::Fn(f) => {
                fns.push((node.id.as_str().to_string(), f));
            }
            NodeKind::Job(j) if j.kind.eq_ignore_ascii_case("RT") => {
                rt_jobs.push((node.id.as_str().to_string(), j));
            }
            _ => {}
        }
    }

    if rt_jobs.is_empty() {
        return Err(
            "no `#JOB_*:RT[...]` nodes found in program (define at least one hard real-time job)"
                .to_string(),
        );
    }

    // Collect all `#EXT` hardware hooks and zero-heap `#S_*` signals referenced from `#FN` or `#JOB:RT`
    let mut ext_hooks: BTreeSet<(String, String, usize)> = BTreeSet::new();
    let mut used_signal_ids: BTreeSet<String> = BTreeSet::new();
    for (_, f) in &fns {
        collect_ext_calls_in_stmts(&f.body, &ext_aliases, &mut ext_hooks);
        collect_signals_in_stmts(&f.body, &mut used_signal_ids);
    }
    for (_, j) in &rt_jobs {
        collect_ext_calls_in_stmts(&j.body, &ext_aliases, &mut ext_hooks);
        collect_signals_in_stmts(&j.body, &mut used_signal_ids);
    }
    let rt_signals: Vec<(String, &SignalNode)> = used_signal_ids
        .iter()
        .filter_map(|id| {
            let sig = signals.get(id).copied()?;
            let mut seen = BTreeSet::new();
            if is_zero_heap_rt_type(&sig.ty, &models, &mut seen) {
                Some((id.clone(), sig))
            } else {
                None
            }
        })
        .collect();

    // 1. Generate `aion_rt_ext.h` (hardware driver boundary for CANopen/EtherCAT/IMU/MAVLink/PWM)
    let mut ext_h = String::new();
    ext_h.push_str("/* Generated by AION (`aion build rt`) — Hardware-Agnostic #EXT Driver Hooks */\n");
    ext_h.push_str("#ifndef AION_RT_EXT_H\n#define AION_RT_EXT_H\n\n");
    ext_h.push_str("#include <stdbool.h>\n#include <stdint.h>\n\n");
    for (alias, method, arity) in &ext_hooks {
        let mod_id = ext_aliases.get(alias).map(String::as_str).unwrap_or(alias);
        let hook_name = format!(
            "aion_ext_{}_{}",
            sanitize_c_ident(alias),
            sanitize_c_ident(method)
        );
        let params = if *arity == 0 {
            "void".to_string()
        } else {
            (0..*arity)
                .map(|i| format!("double a{i}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        ext_h.push_str(&format!("/* #EXT `{alias}` ({mod_id}.{method}) */\n"));
        ext_h.push_str("#ifdef AION_RT_EXT_STUBS\n");
        ext_h.push_str(&format!("static inline double {hook_name}({params}) {{\n"));
        for i in 0..*arity {
            ext_h.push_str(&format!("    (void)a{i};\n"));
        }
        ext_h.push_str("    return 0.0;\n}\n#else\n");
        ext_h.push_str(&format!("extern double {hook_name}({params});\n"));
        ext_h.push_str("#endif\n\n");
    }
    ext_h.push_str("#endif /* AION_RT_EXT_H */\n");

    // 2. Generate platform-agnostic C99 core + selected RT HAL (`linux-rt` or `zephyr`)
    let mut c_src = String::new();
    c_src.push_str(&format!(
        "/* Generated by AION (`aion build rt --target {}`) — Zero-Heap C99 Hard Real-Time Controller */\n",
        opts.target.as_str()
    ));

    match opts.target {
        RtTarget::LinuxRt => {
            c_src.push_str("#define _GNU_SOURCE\n");
            c_src.push_str("#include <fcntl.h>\n");
            c_src.push_str("#include <limits.h>\n");
            c_src.push_str("#include <math.h>\n");
            c_src.push_str("#include <pthread.h>\n");
            c_src.push_str("#include <sched.h>\n");
            c_src.push_str("#include <signal.h>\n");
            c_src.push_str("#include <stdatomic.h>\n");
            c_src.push_str("#include <stdbool.h>\n");
            c_src.push_str("#include <stdint.h>\n");
            c_src.push_str("#include <stdio.h>\n");
            c_src.push_str("#include <string.h>\n");
            c_src.push_str("#include <sys/mman.h>\n");
            c_src.push_str("#include <time.h>\n");
            c_src.push_str("#include <unistd.h>\n");
            c_src.push_str("#ifdef __linux__\n");
            c_src.push_str("#include <sys/ioctl.h>\n");
            c_src.push_str("#include <linux/watchdog.h>\n");
            c_src.push_str("#endif\n");
            c_src.push_str("#include \"aion_rt_ext.h\"\n");
            c_src.push_str("#include \"aion_rt_shm.h\"\n\n");
            c_src.push_str("#if defined(__GNUC__) || defined(__clang__)\n");
            c_src.push_str("#define AION_UNUSED __attribute__((unused))\n");
            c_src.push_str("#else\n");
            c_src.push_str("#define AION_UNUSED\n");
            c_src.push_str("#endif\n\n");
            c_src.push_str("static volatile sig_atomic_t aion_rt_stop = 0;\n");
            c_src.push_str("static void aion_rt_handle_sig(int sig) { (void)sig; aion_rt_stop = 1; }\n\n");
            c_src.push_str("static inline int64_t aion_rt_ts_to_us(const struct timespec *ts) {\n");
            c_src.push_str("    return ((int64_t)ts->tv_sec * 1000000LL) + ((int64_t)ts->tv_nsec / 1000LL);\n");
            c_src.push_str("}\n\n");
            c_src.push_str("static inline int64_t aion_rt_now_us(void) {\n");
            c_src.push_str("    struct timespec ts;\n");
            c_src.push_str("    clock_gettime(CLOCK_MONOTONIC, &ts);\n");
            c_src.push_str("    return aion_rt_ts_to_us(&ts);\n");
            c_src.push_str("}\n\n");
            c_src.push_str("AION_UNUSED static inline void aion_rt_add_us(struct timespec *ts, int64_t us) {\n");
            c_src.push_str("    ts->tv_nsec += (long)(us * 1000LL);\n");
            c_src.push_str("    while (ts->tv_nsec >= 1000000000L) { ts->tv_nsec -= 1000000000L; ts->tv_sec += 1; }\n");
            c_src.push_str("}\n\n");
            c_src.push_str("static int aion_wdt_open(int timeout_ms) {\n");
            c_src.push_str("#ifdef __linux__\n");
            c_src.push_str("    int fd = open(\"/dev/watchdog\", O_WRONLY);\n");
            c_src.push_str("    if (fd >= 0) {\n");
            c_src.push_str("        int sec = (timeout_ms + 999) / 1000;\n");
            c_src.push_str("        if (sec < 1) sec = 1;\n");
            c_src.push_str("        (void)ioctl(fd, WDIOC_SETTIMEOUT, &sec);\n");
            c_src.push_str("    }\n");
            c_src.push_str("    return fd;\n");
            c_src.push_str("#else\n");
            c_src.push_str("    (void)timeout_ms;\n");
            c_src.push_str("    return -1;\n");
            c_src.push_str("#endif\n");
            c_src.push_str("}\n\n");
            c_src.push_str("static inline void aion_wdt_feed(int fd) {\n");
            c_src.push_str("#ifdef __linux__\n");
            c_src.push_str("    if (fd >= 0) { (void)ioctl(fd, WDIOC_KEEPALIVE, 0); }\n");
            c_src.push_str("#else\n");
            c_src.push_str("    (void)fd;\n");
            c_src.push_str("#endif\n");
            c_src.push_str("}\n\n");
            c_src.push_str("static void aion_wdt_close(int fd) {\n");
            c_src.push_str("#ifdef __linux__\n");
            c_src.push_str("    if (fd >= 0) {\n");
            c_src.push_str("        /* Linux Watchdog Magic Close ('V') disarms cleanly on graceful shutdown */\n");
            c_src.push_str("        ssize_t wr = write(fd, \"V\", 1);\n");
            c_src.push_str("        (void)wr;\n");
            c_src.push_str("        close(fd);\n");
            c_src.push_str("    }\n");
            c_src.push_str("#else\n");
            c_src.push_str("    (void)fd;\n");
            c_src.push_str("#endif\n");
            c_src.push_str("}\n\n");
        }
        RtTarget::Zephyr => {
            c_src.push_str("#include <limits.h>\n");
            c_src.push_str("#include <math.h>\n");
            c_src.push_str("#include <stdbool.h>\n");
            c_src.push_str("#include <stdint.h>\n");
            c_src.push_str("#include <zephyr/kernel.h>\n");
            c_src.push_str("#include <zephyr/sys/printk.h>\n");
            c_src.push_str("#ifdef CONFIG_WATCHDOG\n");
            c_src.push_str("#include <zephyr/device.h>\n");
            c_src.push_str("#include <zephyr/drivers/watchdog.h>\n");
            c_src.push_str("#endif\n");
            c_src.push_str("#include \"aion_rt_ext.h\"\n\n");
            c_src.push_str("#if defined(__GNUC__) || defined(__clang__)\n");
            c_src.push_str("#define AION_UNUSED __attribute__((unused))\n");
            c_src.push_str("#else\n");
            c_src.push_str("#define AION_UNUSED\n");
            c_src.push_str("#endif\n\n");
            c_src.push_str("static inline int64_t aion_rt_now_us(void) {\n");
            c_src.push_str("    return (int64_t)k_cyc_to_us_floor64(k_cycle_get_64());\n");
            c_src.push_str("}\n\n");
            c_src.push_str("#if defined(CONFIG_WATCHDOG) && DT_NODE_HAS_STATUS(DT_ALIAS(watchdog0), okay)\n");
            c_src.push_str("static const struct device *const aion_wdt_dev = DEVICE_DT_GET(DT_ALIAS(watchdog0));\n");
            c_src.push_str("static int aion_wdt_ch = -1;\n");
            c_src.push_str("static void aion_zephyr_wdt_init(uint32_t timeout_ms) {\n");
            c_src.push_str("    if (!device_is_ready(aion_wdt_dev)) return;\n");
            c_src.push_str("    struct wdt_timeout_cfg wdt_cfg = {\n");
            c_src.push_str("        .window = { .min = 0U, .max = timeout_ms },\n");
            c_src.push_str("        .callback = NULL,\n");
            c_src.push_str("        .flags = WDT_FLAG_RESET_SOC,\n");
            c_src.push_str("    };\n");
            c_src.push_str("    aion_wdt_ch = wdt_install_timeout(aion_wdt_dev, &wdt_cfg);\n");
            c_src.push_str("    if (aion_wdt_ch >= 0) { (void)wdt_setup(aion_wdt_dev, WDT_OPT_PAUSE_HALTED_BY_DBG); }\n");
            c_src.push_str("}\n");
            c_src.push_str("static inline void aion_zephyr_wdt_feed(void) {\n");
            c_src.push_str("    if (aion_wdt_ch >= 0) { (void)wdt_feed(aion_wdt_dev, aion_wdt_ch); }\n");
            c_src.push_str("}\n");
            c_src.push_str("#else\n");
            c_src.push_str("static void aion_zephyr_wdt_init(uint32_t timeout_ms) { (void)timeout_ms; }\n");
            c_src.push_str("static inline void aion_zephyr_wdt_feed(void) {}\n");
            c_src.push_str("#endif\n\n");
        }
    }

    // Pure C99 RT math helpers
    c_src.push_str("AION_UNUSED static inline double aion_clamp(double v, double lo, double hi) { return v < lo ? lo : (v > hi ? hi : v); }\n");
    c_src.push_str("AION_UNUSED static inline double aion_lerp(double a, double b, double t) { return a + (b - a) * t; }\n");
    c_src.push_str("AION_UNUSED static inline double aion_sign(double v) { return v > 0.0 ? 1.0 : (v < 0.0 ? -1.0 : 0.0); }\n");
    c_src.push_str("AION_UNUSED static inline double aion_rad(double deg) { return deg * (3.14159265358979323846 / 180.0); }\n");
    c_src.push_str("AION_UNUSED static inline double aion_deg(double rad) { return rad * (180.0 / 3.14159265358979323846); }\n\n");

    // Generate `aion_rt_shm.h` (for `linux-rt`) with `#E_*`, `#M_*`, and lock-free SPSC Seqlock structs
    let mut types_h = String::new();
    for (enum_id, e) in &enums {
        let ename = sanitize_c_ident(enum_id.trim_start_matches('#'));
        let prefix = ename.to_ascii_uppercase();
        types_h.push_str("typedef enum {\n");
        for (idx, v) in e.variants.iter().enumerate() {
            types_h.push_str(&format!(
                "    AION_ENUM_{prefix}_{} = {idx},\n",
                sanitize_c_ident(v).to_ascii_uppercase()
            ));
        }
        types_h.push_str(&format!("}} AionEnum_{ename};\n\n"));
    }
    for (_, m) in &models {
        let sname = sanitize_c_ident(&m.name);
        types_h.push_str("typedef struct {\n");
        for f in &m.fields {
            types_h.push_str(&format!(
                "    {} {};\n",
                c_type(&f.ty, &models, &enums),
                sanitize_c_ident(&f.name)
            ));
        }
        types_h.push_str(&format!("}} Aion_{sname};\n\n"));
    }

    let mut shm_h = String::new();
    if opts.target == RtTarget::LinuxRt {
        shm_h.push_str("/* Generated by AION (`aion build rt`) — Lock-Free SPSC Seqlock SHM Contract */\n");
        shm_h.push_str("#ifndef AION_RT_SHM_H\n#define AION_RT_SHM_H\n\n");
        shm_h.push_str("#include <stdbool.h>\n#include <stdint.h>\n\n");
        shm_h.push_str(&types_h);
        shm_h.push_str("/* Telemetry channel: strictly single-writer (RT job writes, HMI reads) */\n");
        shm_h.push_str("typedef struct {\n");
        shm_h.push_str("    uint32_t seq;\n");
        shm_h.push_str("    int64_t tick;\n");
        shm_h.push_str("    int32_t overruns;\n");
        shm_h.push_str("    int64_t min_us;\n");
        shm_h.push_str("    int64_t max_us;\n");
        shm_h.push_str("    int64_t last_us;\n");
        shm_h.push_str("    int64_t jitter_last_us;\n");
        shm_h.push_str("    int64_t jitter_max_us;\n");
        for (sig_id, sig) in &rt_signals {
            let cname = sanitize_c_ident(sig_id.trim_start_matches('#'));
            let cty = c_type(&sig.ty, &models, &enums);
            shm_h.push_str(&format!("    {cty} {cname};\n"));
        }
        shm_h.push_str("} AionRtTelem;\n\n");
        shm_h.push_str("/* Command channel: strictly single-writer (HMI writes setpoints, RT job polls lock-free) */\n");
        shm_h.push_str("typedef struct {\n");
        shm_h.push_str("    uint32_t cmd_seq;\n");
        shm_h.push_str("    uint32_t cmd_version;\n");
        for (sig_id, sig) in &rt_signals {
            let cname = sanitize_c_ident(sig_id.trim_start_matches('#'));
            let cty = c_type(&sig.ty, &models, &enums);
            shm_h.push_str(&format!("    {cty} {cname};\n"));
        }
        shm_h.push_str("} AionRtCmd;\n\n");
        shm_h.push_str("typedef struct {\n");
        shm_h.push_str("    AionRtTelem telem;\n");
        shm_h.push_str("    AionRtCmd cmd;\n");
        shm_h.push_str("} AionRtSharedMem;\n\n");
        shm_h.push_str("static inline void aion_rt_shm_read_telem(const AionRtSharedMem *shm, AionRtTelem *dst) {\n");
        shm_h.push_str("    uint32_t s1, s2;\n");
        shm_h.push_str("    do {\n");
        shm_h.push_str("        s1 = __atomic_load_n(&shm->telem.seq, __ATOMIC_ACQUIRE);\n");
        shm_h.push_str("        if (s1 & 1u) continue;\n");
        shm_h.push_str("        *dst = shm->telem;\n");
        shm_h.push_str("        s2 = __atomic_load_n(&shm->telem.seq, __ATOMIC_ACQUIRE);\n");
        shm_h.push_str("    } while ((s1 & 1u) || s1 != s2);\n");
        shm_h.push_str("}\n\n");
        shm_h.push_str("static inline void aion_rt_shm_write_cmd(AionRtSharedMem *shm, const AionRtCmd *src) {\n");
        shm_h.push_str("    uint32_t s = __atomic_load_n(&shm->cmd.cmd_seq, __ATOMIC_RELAXED);\n");
        shm_h.push_str("    __atomic_store_n(&shm->cmd.cmd_seq, s + 1u, __ATOMIC_RELEASE);\n");
        for (sig_id, _) in &rt_signals {
            let cname = sanitize_c_ident(sig_id.trim_start_matches('#'));
            shm_h.push_str(&format!("    shm->cmd.{cname} = src->{cname};\n"));
        }
        shm_h.push_str("    shm->cmd.cmd_version = src->cmd_version;\n");
        shm_h.push_str("    __atomic_store_n(&shm->cmd.cmd_seq, s + 2u, __ATOMIC_RELEASE);\n");
        shm_h.push_str("}\n\n");
        shm_h.push_str("#endif /* AION_RT_SHM_H */\n");
    } else {
        c_src.push_str(&types_h);
    }

    // Persistent zero-heap `#S_*` RT state globals
    for (sig_id, sig) in &rt_signals {
        let cname = sanitize_c_ident(sig_id.trim_start_matches('#'));
        let cty = c_type(&sig.ty, &models, &enums);
        let init = emit_rt_expr(&sig.init, &ext_aliases, &enums, None);
        c_src.push_str(&format!("static {cty} {cname} = {init};\n"));
    }
    if !rt_signals.is_empty() {
        c_src.push('\n');
    }

    // Per-job SPSC Seqlock SHM slots + watchdog heartbeat table (`linux-rt`)
    if opts.target == RtTarget::LinuxRt {
        let n_jobs = rt_jobs.len();
        c_src.push_str(&format!("#define AION_RT_JOB_COUNT {n_jobs}\n"));
        c_src.push_str("static AionRtSharedMem aion_rt_shm_fallback[AION_RT_JOB_COUNT];\n");
        c_src.push_str("static AionRtSharedMem *aion_rt_shm[AION_RT_JOB_COUNT];\n");
        c_src.push_str("static int64_t aion_job_heartbeat_us[AION_RT_JOB_COUNT];\n");
        c_src.push_str("static int32_t aion_job_done[AION_RT_JOB_COUNT];\n");
        let wdt_list: Vec<String> = rt_jobs
            .iter()
            .map(|(_, j)| format!("{}LL", parse_rt_cfg(j).watchdog_ms * 1000))
            .collect();
        c_src.push_str(&format!(
            "static const int64_t aion_job_wdt_us[AION_RT_JOB_COUNT] = {{ {} }};\n\n",
            wdt_list.join(", ")
        ));
        c_src.push_str("static void aion_rt_shm_open_slot(size_t slot, const char *shm_name) {\n");
        c_src.push_str("    aion_rt_shm[slot] = &aion_rt_shm_fallback[slot];\n");
        c_src.push_str("    memset(aion_rt_shm[slot], 0, sizeof(AionRtSharedMem));\n");
        c_src.push_str("    int fd = shm_open(shm_name, O_CREAT | O_RDWR, 0666);\n");
        c_src.push_str("    if (fd < 0) {\n");
        c_src.push_str("        char fpath[256];\n");
        c_src.push_str("        snprintf(fpath, sizeof(fpath), \"/tmp%s.shm\", shm_name);\n");
        c_src.push_str("        fd = open(fpath, O_CREAT | O_RDWR, 0666);\n");
        c_src.push_str("    }\n");
        c_src.push_str("    if (fd < 0) return;\n");
        c_src.push_str("    if (ftruncate(fd, (off_t)sizeof(AionRtSharedMem)) == 0) {\n");
        c_src.push_str("        void *ptr = mmap(NULL, sizeof(AionRtSharedMem), PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);\n");
        c_src.push_str("        if (ptr != MAP_FAILED) {\n");
        c_src.push_str("            aion_rt_shm[slot] = (AionRtSharedMem *)ptr;\n");
        c_src.push_str("            memset(aion_rt_shm[slot], 0, sizeof(AionRtSharedMem));\n");
        c_src.push_str("        }\n");
        c_src.push_str("    }\n");
        c_src.push_str("    close(fd);\n");
        c_src.push_str("}\n\n");
        c_src.push_str("static inline void aion_rt_shm_poll_cmd(size_t slot, uint32_t *last_ver) {\n");
        c_src.push_str("    const AionRtSharedMem *shm = aion_rt_shm[slot];\n");
        c_src.push_str("    uint32_t s1 = __atomic_load_n(&shm->cmd.cmd_seq, __ATOMIC_ACQUIRE);\n");
        c_src.push_str("    if (s1 & 1u) return;\n");
        c_src.push_str("    AionRtCmd snap = shm->cmd;\n");
        c_src.push_str("    uint32_t s2 = __atomic_load_n(&shm->cmd.cmd_seq, __ATOMIC_ACQUIRE);\n");
        c_src.push_str("    if (s1 != s2 || snap.cmd_version == *last_ver) return;\n");
        c_src.push_str("    *last_ver = snap.cmd_version;\n");
        for (sig_id, _) in &rt_signals {
            let cname = sanitize_c_ident(sig_id.trim_start_matches('#'));
            c_src.push_str(&format!("    {cname} = snap.{cname};\n"));
        }
        c_src.push_str("}\n\n");
        c_src.push_str("static inline void aion_rt_shm_publish(size_t slot, int64_t tick, int32_t overruns, int64_t min_us, int64_t max_us, int64_t last_us, int64_t jitter_last_us, int64_t jitter_max_us) {\n");
        c_src.push_str("    AionRtSharedMem *shm = aion_rt_shm[slot];\n");
        c_src.push_str("    uint32_t s = __atomic_load_n(&shm->telem.seq, __ATOMIC_RELAXED);\n");
        c_src.push_str("    __atomic_store_n(&shm->telem.seq, s + 1u, __ATOMIC_RELEASE);\n");
        c_src.push_str("    shm->telem.tick = tick;\n");
        c_src.push_str("    shm->telem.overruns = overruns;\n");
        c_src.push_str("    shm->telem.min_us = min_us;\n");
        c_src.push_str("    shm->telem.max_us = max_us;\n");
        c_src.push_str("    shm->telem.last_us = last_us;\n");
        c_src.push_str("    shm->telem.jitter_last_us = jitter_last_us;\n");
        c_src.push_str("    shm->telem.jitter_max_us = jitter_max_us;\n");
        for (sig_id, _) in &rt_signals {
            let cname = sanitize_c_ident(sig_id.trim_start_matches('#'));
            c_src.push_str(&format!("    shm->telem.{cname} = {cname};\n"));
        }
        c_src.push_str("    __atomic_store_n(&shm->telem.seq, s + 2u, __ATOMIC_RELEASE);\n");
        c_src.push_str("}\n\n");
    }

    let mut fn_ret_types: HashMap<String, String> = HashMap::new();
    for (fn_id, fnode) in &fns {
        fn_ret_types.insert(fn_id.clone(), c_type(&fnode.ret_ty, &models, &enums));
    }

    // `#FN_*` static C functions (including `on_fault` E-STOP handlers)
    for (fn_id, fnode) in &fns {
        let c_fn_name = format!(
            "aion_fn_{}",
            sanitize_c_ident(fn_id.trim_start_matches('#'))
        );
        let ret_c = c_type(&fnode.ret_ty, &models, &enums);
        let params: Vec<String> = fnode
            .params
            .iter()
            .map(|p| {
                format!(
                    "{} {}",
                    c_type(&p.ty, &models, &enums),
                    sanitize_c_ident(&p.name)
                )
            })
            .collect();
        let sig_params = if params.is_empty() {
            "void".to_string()
        } else {
            params.join(", ")
        };
        c_src.push_str(&format!("AION_UNUSED static {ret_c} {c_fn_name}({sig_params}) {{\n"));
        for p in &fnode.params {
            c_src.push_str(&format!("    (void){};\n", sanitize_c_ident(&p.name)));
        }
        emit_rt_stmts(
            &fnode.body,
            "    ",
            &ext_aliases,
            &models,
            &enums,
            &signals,
            &fn_ret_types,
            Some(ret_c.as_str()),
            &mut c_src,
        );
        c_src.push_str("}\n\n");
    }

    // `#JOB:RT` deterministic tasks
    for (job_idx, (job_id, job)) in rt_jobs.iter().enumerate() {
        let task_fn = format!(
            "aion_rt_task_{}",
            sanitize_c_ident(job_id.trim_start_matches('#'))
        );
        let cfg = parse_rt_cfg(job);
        let period_us = (1_000_000 / cfg.hz).max(1);
        let period_s = (period_us as f64) / 1_000_000.0;
        let fault_call = cfg
            .on_fault
            .as_deref()
            .map(|fid| {
                format!(
                    "aion_fn_{}(1);",
                    sanitize_c_ident(fid.trim_start_matches('#'))
                )
            })
            .unwrap_or_else(|| "/* no on_fault */".to_string());

        c_src.push_str(&format!(
            "/* Hard RT loop: {}Hz (period={}us), deadline={}us, max_misses={}, watchdog={}ms, core={}, prio={} */\n",
            cfg.hz, period_us, cfg.deadline_us, cfg.max_misses, cfg.watchdog_ms, cfg.core, cfg.priority
        ));

        match opts.target {
            RtTarget::LinuxRt => {
                c_src.push_str(&format!("static void *{task_fn}(void *arg) {{\n"));
                c_src.push_str("    (void)arg;\n");
                c_src.push_str("#ifdef __linux__\n");
                c_src.push_str("    cpu_set_t cpuset;\n");
                c_src.push_str("    CPU_ZERO(&cpuset);\n");
                c_src.push_str(&format!("    CPU_SET({}, &cpuset);\n", cfg.core));
                c_src.push_str("    pthread_setaffinity_np(pthread_self(), sizeof(cpu_set_t), &cpuset);\n");
                c_src.push_str(&format!(
                    "    struct sched_param sp = {{ .sched_priority = {} }};\n",
                    cfg.priority
                ));
                c_src.push_str("    pthread_setschedparam(pthread_self(), SCHED_FIFO, &sp);\n");
                c_src.push_str("#endif\n");
                c_src.push_str("    uint32_t aion_cmd_ver = 0;\n");
                c_src.push_str("    int64_t aion_rt_tick = 0;\n");
                c_src.push_str("    int32_t aion_rt_overruns = 0;\n");
                c_src.push_str("    int32_t aion_consecutive_misses = 0;\n");
                c_src.push_str("    int64_t aion_min_us = INT64_MAX;\n");
                c_src.push_str("    int64_t aion_max_us = 0;\n");
                c_src.push_str("    int64_t aion_jitter_max_us = 0;\n");
                c_src.push_str(&format!("    double aion_rt_dt_s = {period_s:.9};\n"));
                c_src.push_str("    struct timespec aion_next;\n");
                c_src.push_str("    clock_gettime(CLOCK_MONOTONIC, &aion_next);\n");
                c_src.push_str("    int64_t aion_expected_us = aion_rt_ts_to_us(&aion_next);\n");
                c_src.push_str("    int64_t aion_prev_t0 = aion_expected_us;\n");
                c_src.push_str("#ifdef AION_RT_BENCH_TICKS\n");
                c_src.push_str("    static int64_t aion_bench_exec[AION_RT_BENCH_TICKS];\n");
                c_src.push_str("    static int64_t aion_bench_jitter[AION_RT_BENCH_TICKS];\n");
                c_src.push_str("    int64_t aion_bench_n = 0;\n");
                c_src.push_str("#endif\n");
                c_src.push_str("    while (!aion_rt_stop) {\n");
                c_src.push_str("        int64_t aion_t0 = aion_rt_now_us();\n");
                c_src.push_str("        int64_t aion_jitter_us = (aion_rt_tick == 0) ? 0 : (aion_t0 - aion_expected_us);\n");
                c_src.push_str("        if (aion_jitter_us < 0) aion_jitter_us = 0;\n");
                c_src.push_str("        if (aion_jitter_us > aion_jitter_max_us) aion_jitter_max_us = aion_jitter_us;\n");
                c_src.push_str(&format!(
                    "        __atomic_store_n(&aion_job_heartbeat_us[{job_idx}], aion_t0, __ATOMIC_RELEASE);\n"
                ));
                c_src.push_str(&format!(
                    "        aion_rt_shm_poll_cmd({job_idx}, &aion_cmd_ver);\n"
                ));
                c_src.push_str(&format!(
                    "        aion_rt_dt_s = (aion_rt_tick == 0) ? {period_s:.9} : ((double)(aion_t0 - aion_prev_t0) * 1e-6);\n"
                ));
                c_src.push_str("        aion_prev_t0 = aion_t0;\n");
                c_src.push_str("        (void)aion_rt_tick; (void)aion_rt_dt_s; (void)aion_rt_overruns;\n");
                emit_rt_stmts(
                    &job.body,
                    "        ",
                    &ext_aliases,
                    &models,
                    &enums,
                    &signals,
                    &fn_ret_types,
                    None,
                    &mut c_src,
                );
                c_src.push_str("        int64_t aion_elapsed_us = aion_rt_now_us() - aion_t0;\n");
                c_src.push_str("#ifdef AION_RT_BENCH_TICKS\n");
                c_src.push_str("        if (aion_bench_n < AION_RT_BENCH_TICKS) {\n");
                c_src.push_str("            aion_bench_exec[aion_bench_n] = aion_elapsed_us;\n");
                c_src.push_str("            aion_bench_jitter[aion_bench_n] = aion_jitter_us;\n");
                c_src.push_str("            aion_bench_n++;\n");
                c_src.push_str("        }\n");
                c_src.push_str("#endif\n");
                c_src.push_str("        if (aion_elapsed_us < aion_min_us) aion_min_us = aion_elapsed_us;\n");
                c_src.push_str("        if (aion_elapsed_us > aion_max_us) aion_max_us = aion_elapsed_us;\n");
                c_src.push_str(&format!(
                    "        if (aion_elapsed_us > (int64_t){}) {{\n",
                    cfg.deadline_us
                ));
                c_src.push_str("            aion_rt_overruns++;\n");
                c_src.push_str("            aion_consecutive_misses++;\n");
                c_src.push_str(&format!(
                    "            if (aion_consecutive_misses >= {}) {{\n",
                    cfg.max_misses
                ));
                c_src.push_str(&format!("                {fault_call}\n"));
                c_src.push_str("                break;\n");
                c_src.push_str("            }\n");
                c_src.push_str("        } else {\n");
                c_src.push_str("            aion_consecutive_misses = 0;\n");
                c_src.push_str("        }\n");
                c_src.push_str("        aion_rt_tick++;\n");
                c_src.push_str(&format!(
                    "        aion_rt_shm_publish({job_idx}, aion_rt_tick, aion_rt_overruns, aion_min_us, aion_max_us, aion_elapsed_us, aion_jitter_us, aion_jitter_max_us);\n"
                ));
                c_src.push_str("#ifdef AION_RT_BENCH_TICKS\n");
                c_src.push_str("        if (aion_bench_n >= AION_RT_BENCH_TICKS) break;\n");
                c_src.push_str("#endif\n");
                c_src.push_str(&format!("        aion_rt_add_us(&aion_next, {period_us});\n"));
                c_src.push_str(&format!("        aion_expected_us += (int64_t){period_us};\n"));
                c_src.push_str("#ifdef __linux__\n");
                c_src.push_str("        clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &aion_next, NULL);\n");
                c_src.push_str("#else\n");
                c_src.push_str("        int64_t aion_sleep_us = aion_expected_us - aion_rt_now_us();\n");
                c_src.push_str("        if (aion_sleep_us > 0) { struct timespec rem = { (time_t)(aion_sleep_us / 1000000LL), (long)((aion_sleep_us % 1000000LL) * 1000LL) }; nanosleep(&rem, NULL); }\n");
                c_src.push_str("#endif\n");
                c_src.push_str("    }\n");
                c_src.push_str("#ifdef AION_RT_BENCH_TICKS\n");
                c_src.push_str("    for (int64_t bi = 1; bi < aion_bench_n; bi++) {\n");
                c_src.push_str("        int64_t ke = aion_bench_exec[bi]; int64_t bj = bi - 1;\n");
                c_src.push_str("        while (bj >= 0 && aion_bench_exec[bj] > ke) { aion_bench_exec[bj + 1] = aion_bench_exec[bj]; bj--; }\n");
                c_src.push_str("        aion_bench_exec[bj + 1] = ke;\n");
                c_src.push_str("        int64_t kj = aion_bench_jitter[bi]; bj = bi - 1;\n");
                c_src.push_str("        while (bj >= 0 && aion_bench_jitter[bj] > kj) { aion_bench_jitter[bj + 1] = aion_bench_jitter[bj]; bj--; }\n");
                c_src.push_str("        aion_bench_jitter[bj + 1] = kj;\n");
                c_src.push_str("    }\n");
                c_src.push_str("    int64_t e_min = aion_bench_n > 0 ? aion_bench_exec[0] : 0;\n");
                c_src.push_str("    int64_t e_p50 = aion_bench_n > 0 ? aion_bench_exec[(aion_bench_n * 50) / 100] : 0;\n");
                c_src.push_str("    int64_t e_p99 = aion_bench_n > 0 ? aion_bench_exec[(aion_bench_n * 99) / 100] : 0;\n");
                c_src.push_str("    int64_t e_max = aion_bench_n > 0 ? aion_bench_exec[aion_bench_n - 1] : 0;\n");
                c_src.push_str("    int64_t j_min = aion_bench_n > 0 ? aion_bench_jitter[0] : 0;\n");
                c_src.push_str("    int64_t j_p50 = aion_bench_n > 0 ? aion_bench_jitter[(aion_bench_n * 50) / 100] : 0;\n");
                c_src.push_str("    int64_t j_p99 = aion_bench_n > 0 ? aion_bench_jitter[(aion_bench_n * 99) / 100] : 0;\n");
                c_src.push_str("    int64_t j_max = aion_bench_n > 0 ? aion_bench_jitter[aion_bench_n - 1] : 0;\n");
                c_src.push_str(&format!(
                    "    printf(\"{{\\\"ok\\\":true,\\\"job_id\\\":\\\"{job_id}\\\",\\\"hz\\\":%llu,\\\"deadline_us\\\":%llu,\\\"ticks\\\":%lld,\\\"exec_min_us\\\":%lld,\\\"exec_p50_us\\\":%lld,\\\"exec_p99_us\\\":%lld,\\\"exec_max_us\\\":%lld,\\\"jitter_min_us\\\":%lld,\\\"jitter_p50_us\\\":%lld,\\\"jitter_p99_us\\\":%lld,\\\"jitter_max_us\\\":%lld,\\\"overruns\\\":%d}}\\n\", (unsigned long long){}ULL, (unsigned long long){}ULL, (long long)aion_bench_n, (long long)e_min, (long long)e_p50, (long long)e_p99, (long long)e_max, (long long)j_min, (long long)j_p50, (long long)j_p99, (long long)j_max, (int)aion_rt_overruns);\n",
                    cfg.hz, cfg.deadline_us
                ));
                c_src.push_str("    fflush(stdout);\n");
                c_src.push_str("#endif\n");
                c_src.push_str(&format!(
                    "    __atomic_store_n(&aion_job_done[{job_idx}], 1, __ATOMIC_RELEASE);\n"
                ));
                c_src.push_str("    return NULL;\n}\n\n");
            }
            RtTarget::Zephyr => {
                let stack_name = format!("{task_fn}_stack");
                let thread_name = format!("{task_fn}_thread");
                c_src.push_str(&format!("K_THREAD_STACK_DEFINE({stack_name}, 4096);\n"));
                c_src.push_str(&format!("static struct k_thread {thread_name};\n"));
                c_src.push_str(&format!(
                    "static void {task_fn}(void *p1, void *p2, void *p3) {{\n"
                ));
                c_src.push_str("    (void)p1; (void)p2; (void)p3;\n");
                c_src.push_str("    int64_t aion_rt_tick = 0;\n");
                c_src.push_str("    int32_t aion_rt_overruns = 0;\n");
                c_src.push_str("    int32_t aion_consecutive_misses = 0;\n");
                c_src.push_str(&format!("    double aion_rt_dt_s = {period_s:.9};\n"));
                c_src.push_str("    int64_t aion_prev_t0 = aion_rt_now_us();\n");
                c_src.push_str("    while (1) {\n");
                c_src.push_str("        int64_t aion_t0 = aion_rt_now_us();\n");
                c_src.push_str(&format!(
                    "        aion_rt_dt_s = (aion_rt_tick == 0) ? {period_s:.9} : ((double)(aion_t0 - aion_prev_t0) * 1e-6);\n"
                ));
                c_src.push_str("        aion_prev_t0 = aion_t0;\n");
                c_src.push_str("        (void)aion_rt_tick; (void)aion_rt_dt_s; (void)aion_rt_overruns;\n");
                emit_rt_stmts(
                    &job.body,
                    "        ",
                    &ext_aliases,
                    &models,
                    &enums,
                    &signals,
                    &fn_ret_types,
                    None,
                    &mut c_src,
                );
                c_src.push_str("        int64_t aion_elapsed_us = aion_rt_now_us() - aion_t0;\n");
                c_src.push_str(&format!(
                    "        if (aion_elapsed_us > (int64_t){}) {{\n",
                    cfg.deadline_us
                ));
                c_src.push_str("            aion_rt_overruns++;\n");
                c_src.push_str("            aion_consecutive_misses++;\n");
                c_src.push_str(&format!(
                    "            if (aion_consecutive_misses >= {}) {{\n",
                    cfg.max_misses
                ));
                c_src.push_str(&format!("                {fault_call}\n"));
                c_src.push_str("                break;\n");
                c_src.push_str("            }\n");
                c_src.push_str("        } else {\n");
                c_src.push_str("            aion_consecutive_misses = 0;\n");
                c_src.push_str("        }\n");
                c_src.push_str("        aion_rt_tick++;\n");
                c_src.push_str("        aion_zephyr_wdt_feed();\n");
                c_src.push_str(&format!(
                    "        if (aion_elapsed_us < (int64_t){period_us}) {{ k_sleep(K_USEC((int64_t){period_us} - aion_elapsed_us)); }}\n"
                ));
                c_src.push_str("    }\n}\n\n");
            }
        }
    }

    // Entry point (`main`)
    let min_wdt_ms: u64 = rt_jobs
        .iter()
        .map(|(_, j)| parse_rt_cfg(j).watchdog_ms)
        .min()
        .unwrap_or(10);
    match opts.target {
        RtTarget::LinuxRt => {
            c_src.push_str("int main(void) {\n");
            c_src.push_str("    signal(SIGINT, aion_rt_handle_sig);\n");
            c_src.push_str("    signal(SIGTERM, aion_rt_handle_sig);\n");
            c_src.push_str("    int64_t aion_boot_us = aion_rt_now_us();\n");
            for (idx, (job_id, _)) in rt_jobs.iter().enumerate() {
                let jname = sanitize_c_ident(job_id.trim_start_matches('#'));
                c_src.push_str(&format!(
                    "    aion_rt_shm_open_slot({idx}, \"/aion_rt_{proj_name}_{jname}\");\n"
                ));
                c_src.push_str(&format!(
                    "    __atomic_store_n(&aion_job_heartbeat_us[{idx}], aion_boot_us, __ATOMIC_RELEASE);\n"
                ));
                c_src.push_str(&format!(
                    "    __atomic_store_n(&aion_job_done[{idx}], 0, __ATOMIC_RELEASE);\n"
                ));
            }
            c_src.push_str(&format!("    int aion_wdt_fd = aion_wdt_open({min_wdt_ms});\n"));
            c_src.push_str("#ifdef __linux__\n");
            c_src.push_str("    mlockall(MCL_CURRENT | MCL_FUTURE);\n");
            c_src.push_str("#endif\n");
            c_src.push_str(&format!("    pthread_t threads[{}];\n", rt_jobs.len()));
            for (idx, (job_id, _)) in rt_jobs.iter().enumerate() {
                let task_fn = format!(
                    "aion_rt_task_{}",
                    sanitize_c_ident(job_id.trim_start_matches('#'))
                );
                c_src.push_str(&format!(
                    "    pthread_create(&threads[{idx}], NULL, {task_fn}, NULL);\n"
                ));
            }
            c_src.push_str("    while (!aion_rt_stop) {\n");
            c_src.push_str("        bool all_done = true;\n");
            c_src.push_str("        bool all_healthy = true;\n");
            c_src.push_str("        int64_t now_us = aion_rt_now_us();\n");
            c_src.push_str("        for (int i = 0; i < AION_RT_JOB_COUNT; i++) {\n");
            c_src.push_str("            if (!__atomic_load_n(&aion_job_done[i], __ATOMIC_ACQUIRE)) {\n");
            c_src.push_str("                all_done = false;\n");
            c_src.push_str("                int64_t beat = __atomic_load_n(&aion_job_heartbeat_us[i], __ATOMIC_ACQUIRE);\n");
            c_src.push_str("                if ((now_us - beat) > aion_job_wdt_us[i]) { all_healthy = false; }\n");
            c_src.push_str("            }\n");
            c_src.push_str("        }\n");
            c_src.push_str("        if (all_done) break;\n");
            c_src.push_str("        if (all_healthy) { aion_wdt_feed(aion_wdt_fd); }\n");
            c_src.push_str("        struct timespec sup_slp = { 0, 5000000L };\n");
            c_src.push_str("        nanosleep(&sup_slp, NULL);\n");
            c_src.push_str("    }\n");
            for idx in 0..rt_jobs.len() {
                c_src.push_str(&format!("    pthread_join(threads[{idx}], NULL);\n"));
            }
            c_src.push_str("    aion_wdt_close(aion_wdt_fd);\n");
            c_src.push_str("    return 0;\n}\n");
        }
        RtTarget::Zephyr => {
            c_src.push_str("int main(void) {\n");
            c_src.push_str(&format!("    aion_zephyr_wdt_init({min_wdt_ms}U);\n"));
            for (job_id, job) in &rt_jobs {
                let task_fn = format!(
                    "aion_rt_task_{}",
                    sanitize_c_ident(job_id.trim_start_matches('#'))
                );
                let stack_name = format!("{task_fn}_stack");
                let thread_name = format!("{task_fn}_thread");
                let cfg = parse_rt_cfg(job);
                let z_prio = (15i32 - ((cfg.priority as i32) / 7)).clamp(1, 14);
                c_src.push_str(&format!(
                    "    k_thread_create(&{thread_name}, {stack_name}, K_THREAD_STACK_SIZEOF({stack_name}), {task_fn}, NULL, NULL, NULL, K_PRIO_PREEMPT({z_prio}), 0, K_NO_WAIT);\n"
                ));
            }
            c_src.push_str("    printk(\"AION Zephyr RT controller started\\n\");\n");
            c_src.push_str("    return 0;\n}\n");
        }
    }

    // Write project files
    let (main_c_path, ext_h_path) = match opts.target {
        RtTarget::LinuxRt => {
            let main_c_path = opts.out_dir.join("aion_rt_main.c");
            let ext_h_path = opts.out_dir.join("aion_rt_ext.h");
            let shm_h_path = opts.out_dir.join("aion_rt_shm.h");
            let cmake = format!(
                "cmake_minimum_required(VERSION 3.16)\nproject({proj_name} C)\nset(CMAKE_C_STANDARD 99)\nadd_executable({proj_name} aion_rt_main.c)\ntarget_compile_options({proj_name} PRIVATE -O2 -Wall -Wextra)\ntarget_link_libraries({proj_name} PRIVATE m pthread)\n"
            );
            fs::write(opts.out_dir.join("CMakeLists.txt"), cmake)
                .map_err(|e| format!("failed to write CMakeLists.txt: {e}"))?;
            fs::write(&ext_h_path, &ext_h)
                .map_err(|e| format!("failed to write aion_rt_ext.h: {e}"))?;
            fs::write(&shm_h_path, &shm_h)
                .map_err(|e| format!("failed to write aion_rt_shm.h: {e}"))?;
            fs::write(&main_c_path, &c_src)
                .map_err(|e| format!("failed to write aion_rt_main.c: {e}"))?;
            (main_c_path, ext_h_path)
        }
        RtTarget::Zephyr => {
            let src_dir = opts.out_dir.join("src");
            fs::create_dir_all(&src_dir)
                .map_err(|e| format!("failed to create {}: {e}", src_dir.display()))?;
            let main_c_path = src_dir.join("aion_rt_main.c");
            let ext_h_path = src_dir.join("aion_rt_ext.h");
            let cmake = format!(
                "cmake_minimum_required(VERSION 3.20.0)\nfind_package(Zephyr REQUIRED HINTS $ENV{{ZEPHYR_BASE}})\nproject({proj_name})\ntarget_sources(app PRIVATE src/aion_rt_main.c)\n"
            );
            let prj_conf = "CONFIG_FPU=y\nCONFIG_WATCHDOG=y\nCONFIG_NEWLIB_LIBC=y\nCONFIG_PRINTK=y\n";
            fs::write(opts.out_dir.join("CMakeLists.txt"), cmake)
                .map_err(|e| format!("failed to write CMakeLists.txt: {e}"))?;
            fs::write(opts.out_dir.join("prj.conf"), prj_conf)
                .map_err(|e| format!("failed to write prj.conf: {e}"))?;
            fs::write(&ext_h_path, &ext_h)
                .map_err(|e| format!("failed to write src/aion_rt_ext.h: {e}"))?;
            fs::write(&main_c_path, &c_src)
                .map_err(|e| format!("failed to write src/aion_rt_main.c: {e}"))?;
            (main_c_path, ext_h_path)
        }
    };

    let mut built = false;
    if !opts.generate_only {
        match opts.target {
            RtTarget::LinuxRt => {
                let bin_path = opts.out_dir.join(&proj_name);
                let out = Command::new("cc")
                    .current_dir(&opts.out_dir)
                    .args([
                        "-O2",
                        "-std=c99",
                        "-Wall",
                        "-Wextra",
                        "-DAION_RT_EXT_STUBS",
                        "aion_rt_main.c",
                        "-lm",
                        "-lpthread",
                        "-o",
                        bin_path.to_string_lossy().as_ref(),
                    ])
                    .output()
                    .map_err(|e| format!("failed to invoke `cc` (pass --generate-only if no C compiler is installed): {e}"))?;
                if !out.status.success() {
                    return Err(format!(
                        "C compiler failed:\n{}",
                        String::from_utf8_lossy(&out.stderr)
                    ));
                }
                built = true;
            }
            RtTarget::Zephyr => {
                let out = Command::new("west")
                    .current_dir(&opts.out_dir)
                    .arg("build")
                    .output()
                    .map_err(|e| format!("failed to invoke `west build` (install Zephyr SDK or pass --generate-only): {e}"))?;
                if !out.status.success() {
                    return Err(format!(
                        "west build failed:\n{}",
                        String::from_utf8_lossy(&out.stderr)
                    ));
                }
                built = true;
            }
        }
    }

    Ok(RtBuildResult {
        ok: true,
        target: opts.target.as_str().to_string(),
        project_dir: opts.out_dir.display().to_string(),
        main_c: main_c_path.display().to_string(),
        ext_header: ext_h_path.display().to_string(),
        rt_jobs: rt_jobs.len(),
        functions: fns.len(),
        models: models.len(),
        built,
    })
}

/// Compiles the program's `#JOB:RT` C99 controller in benchmark mode and executes `ticks` iterations,
/// returning real native execution-time jitter percentiles (`min_us`, `p50_us`, `p99_us`, `max_us`, `overruns`).
pub fn run_rt_bench(program: &Program, ticks: u64) -> Result<Vec<RtBenchResult>, String> {
    let clamped_ticks = ticks.clamp(1, 50_000);
    let uniq = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let out_dir = std::env::temp_dir().join(format!("aion_rt_bench_{uniq}"));
    let opts = RtBuildOptions {
        app_name: "aion_rt_bench".to_string(),
        target: RtTarget::LinuxRt,
        out_dir: out_dir.clone(),
        generate_only: true,
    };
    generate_rt_project(program, &opts)?;

    let bin_path = out_dir.join("aion_rt_bench");
    let compile = Command::new("cc")
        .current_dir(&out_dir)
        .args([
            "-O2",
            "-std=c99",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-DAION_RT_EXT_STUBS",
            &format!("-DAION_RT_BENCH_TICKS={clamped_ticks}"),
            "aion_rt_main.c",
            "-lm",
            "-lpthread",
            "-o",
            bin_path.to_string_lossy().as_ref(),
        ])
        .output()
        .map_err(|e| format!("failed to invoke `cc` for `aion rt bench`: {e}"))?;
    if !compile.status.success() {
        let _ = fs::remove_dir_all(&out_dir);
        return Err(format!(
            "RT bench compilation failed:\n{}",
            String::from_utf8_lossy(&compile.stderr)
        ));
    }

    let run = Command::new(&bin_path)
        .output()
        .map_err(|e| format!("failed to execute RT bench binary: {e}"))?;
    let _ = fs::remove_dir_all(&out_dir);

    if !run.status.success() {
        return Err(format!(
            "RT bench binary exited with {}: {}",
            run.status,
            String::from_utf8_lossy(&run.stderr)
        ));
    }

    let stdout = String::from_utf8_lossy(&run.stdout);
    let mut results = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('{') && trimmed.ends_with('}') {
            if let Ok(r) = serde_json::from_str::<RtBenchResult>(trimmed) {
                results.push(r);
            }
        }
    }
    if results.is_empty() {
        return Err(format!("RT bench produced no JSON metrics (stdout: {stdout})"));
    }
    Ok(results)
}

/// Attaches read-only to a live POSIX SHM segment (`/aion_rt_<proj>_<job>`) created by a running
/// `aion build rt --target linux-rt` process, reading `samples` lock-free Seqlock telemetry snapshots.
pub fn run_rt_monitor(
    program: &Program,
    app_name: &str,
    job_filter: Option<&str>,
    samples: u64,
    interval_ms: u64,
) -> Result<Vec<serde_json::Value>, String> {
    let proj_name = sanitize_c_ident(app_name).to_ascii_lowercase();
    let mut rt_jobs: Vec<String> = Vec::new();
    let mut models: BTreeMap<String, &ModelNode> = BTreeMap::new();
    let mut signals: BTreeMap<String, &SignalNode> = BTreeMap::new();
    let mut used_signal_ids: BTreeSet<String> = BTreeSet::new();

    for node in &program.nodes {
        match &node.kind {
            NodeKind::Model(m) => {
                models.insert(node.id.as_str().to_string(), m);
            }
            NodeKind::Signal(s) => {
                signals.insert(node.id.as_str().to_string(), s);
            }
            NodeKind::Fn(f) => collect_signals_in_stmts(&f.body, &mut used_signal_ids),
            NodeKind::Job(j) if j.kind.eq_ignore_ascii_case("RT") => {
                rt_jobs.push(node.id.as_str().to_string());
                collect_signals_in_stmts(&j.body, &mut used_signal_ids);
            }
            _ => {}
        }
    }
    if rt_jobs.is_empty() {
        return Err("no `#JOB_*:RT` nodes found in program".to_string());
    }
    let target_job = if let Some(jf) = job_filter {
        rt_jobs
            .iter()
            .find(|id| id.as_str() == jf)
            .cloned()
            .ok_or_else(|| format!("RT job `{jf}` not found (available: {})", rt_jobs.join(", ")))?
    } else {
        rt_jobs[0].clone()
    };
    let jname = sanitize_c_ident(target_job.trim_start_matches('#'));
    let shm_name = format!("/aion_rt_{proj_name}_{jname}");

    let rt_signals: Vec<(String, &SignalNode)> = used_signal_ids
        .iter()
        .filter_map(|id| {
            let sig = signals.get(id).copied()?;
            let mut seen = BTreeSet::new();
            if is_zero_heap_rt_type(&sig.ty, &models, &mut seen) {
                Some((id.clone(), sig))
            } else {
                None
            }
        })
        .collect();

    let uniq = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let out_dir = std::env::temp_dir().join(format!("aion_rt_mon_{uniq}"));
    generate_rt_project(
        program,
        &RtBuildOptions {
            app_name: app_name.to_string(),
            target: RtTarget::LinuxRt,
            out_dir: out_dir.clone(),
            generate_only: true,
        },
    )?;

    let clamped_samples = samples.clamp(1, 10_000);
    let clamped_ms = interval_ms.clamp(1, 10_000);

    let mut mon_c = String::new();
    mon_c.push_str("#define _GNU_SOURCE\n");
    mon_c.push_str("#include <fcntl.h>\n");
    mon_c.push_str("#include <stdio.h>\n");
    mon_c.push_str("#include <sys/mman.h>\n");
    mon_c.push_str("#include <time.h>\n");
    mon_c.push_str("#include <unistd.h>\n");
    mon_c.push_str("#include \"aion_rt_shm.h\"\n\n");
    mon_c.push_str("int main(void) {\n");
    mon_c.push_str(&format!("    const char *shm_name = \"{shm_name}\";\n"));
    mon_c.push_str("    int fd = -1;\n");
    mon_c.push_str("    char fpath[256];\n");
    mon_c.push_str("    snprintf(fpath, sizeof(fpath), \"/tmp%s.shm\", shm_name);\n");
    mon_c.push_str("    for (int attempt = 0; attempt < 20 && fd < 0; attempt++) {\n");
    mon_c.push_str("        fd = shm_open(shm_name, O_RDONLY, 0);\n");
    mon_c.push_str("        if (fd < 0) { fd = open(fpath, O_RDONLY); }\n");
    mon_c.push_str("        if (fd < 0) { struct timespec s = {0, 10000000L}; nanosleep(&s, NULL); }\n");
    mon_c.push_str("    }\n");
    mon_c.push_str("    if (fd < 0) { fprintf(stderr, \"shm_open failed for %s\\n\", shm_name); return 2; }\n");
    mon_c.push_str("    const AionRtSharedMem *shm = (const AionRtSharedMem *)mmap(NULL, sizeof(AionRtSharedMem), PROT_READ, MAP_SHARED, fd, 0);\n");
    mon_c.push_str("    close(fd);\n");
    mon_c.push_str("    if (shm == MAP_FAILED) { fprintf(stderr, \"mmap failed\\n\"); return 3; }\n");
    mon_c.push_str(&format!("    for (int i = 0; i < {clamped_samples}; i++) {{\n"));
    mon_c.push_str("        AionRtTelem t;\n");
    mon_c.push_str("        aion_rt_shm_read_telem(shm, &t);\n");
    mon_c.push_str(&format!(
        "        printf(\"{{\\\"job_id\\\":\\\"{target_job}\\\",\\\"shm\\\":\\\"{shm_name}\\\",\\\"tick\\\":%lld,\\\"overruns\\\":%d,\\\"min_us\\\":%lld,\\\"max_us\\\":%lld,\\\"last_us\\\":%lld,\\\"jitter_last_us\\\":%lld,\\\"jitter_max_us\\\":%lld,\\\"signals\\\":{{\", (long long)t.tick, (int)t.overruns, (long long)t.min_us, (long long)t.max_us, (long long)t.last_us, (long long)t.jitter_last_us, (long long)t.jitter_max_us);\n"
    ));
    let mut first_sig = true;
    for (sig_id, sig) in &rt_signals {
        let cname = sanitize_c_ident(sig_id.trim_start_matches('#'));
        let comma = if first_sig { "" } else { "," };
        match &sig.ty {
            AionType::F64 => {
                mon_c.push_str(&format!(
                    "        printf(\"{comma}\\\"{sig_id}\\\":%.6f\", t.{cname});\n"
                ));
                first_sig = false;
            }
            AionType::I32 | AionType::Ts | AionType::EnumRef(_) => {
                mon_c.push_str(&format!(
                    "        printf(\"{comma}\\\"{sig_id}\\\":%d\", (int)t.{cname});\n"
                ));
                first_sig = false;
            }
            AionType::I64 => {
                mon_c.push_str(&format!(
                    "        printf(\"{comma}\\\"{sig_id}\\\":%lld\", (long long)t.{cname});\n"
                ));
                first_sig = false;
            }
            AionType::U64 => {
                mon_c.push_str(&format!(
                    "        printf(\"{comma}\\\"{sig_id}\\\":%llu\", (unsigned long long)t.{cname});\n"
                ));
                first_sig = false;
            }
            AionType::Bool => {
                mon_c.push_str(&format!(
                    "        printf(\"{comma}\\\"{sig_id}\\\":%s\", t.{cname} ? \"true\" : \"false\");\n"
                ));
                first_sig = false;
            }
            _ => {}
        }
    }
    mon_c.push_str("        printf(\"}}\\n\");\n");
    mon_c.push_str("        fflush(stdout);\n");
    mon_c.push_str(&format!(
        "        if (i + 1 < {clamped_samples}) {{ struct timespec slp = {{ (time_t)({clamped_ms} / 1000), (long)(({clamped_ms} % 1000) * 1000000L) }}; nanosleep(&slp, NULL); }}\n"
    ));
    mon_c.push_str("    }\n");
    mon_c.push_str("    munmap((void *)shm, sizeof(AionRtSharedMem));\n");
    mon_c.push_str("    return 0;\n}\n");

    let mon_c_path = out_dir.join("aion_rt_monitor.c");
    let mon_bin = out_dir.join("aion_rt_monitor");
    fs::write(&mon_c_path, &mon_c).map_err(|e| format!("write monitor c: {e}"))?;

    let compile = Command::new("cc")
        .current_dir(&out_dir)
        .args([
            "-O2",
            "-std=c99",
            "-Wall",
            "-Wextra",
            "-Werror",
            "aion_rt_monitor.c",
            "-o",
            mon_bin.to_string_lossy().as_ref(),
        ])
        .output()
        .map_err(|e| format!("failed to invoke `cc` for `aion rt monitor`: {e}"))?;
    if !compile.status.success() {
        let _ = fs::remove_dir_all(&out_dir);
        return Err(format!(
            "RT monitor compilation failed:\n{}",
            String::from_utf8_lossy(&compile.stderr)
        ));
    }

    let run = Command::new(&mon_bin)
        .output()
        .map_err(|e| format!("failed to run RT monitor: {e}"))?;
    let _ = fs::remove_dir_all(&out_dir);
    if !run.status.success() {
        return Err(format!(
            "RT monitor could not attach to `{shm_name}` (is the RT controller running?): {}",
            String::from_utf8_lossy(&run.stderr).trim()
        ));
    }

    let stdout = String::from_utf8_lossy(&run.stdout);
    let mut out = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('{') && trimmed.ends_with('}') {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
                out.push(v);
            }
        }
    }
    Ok(out)
}

/// Pushes zero-heap `#S_*` setpoint updates lock-free into a running `#JOB:RT` process via its
/// POSIX SHM command channel (`AionRtCmd`), preserving all untouched signals from current telemetry.
pub fn run_rt_set(
    program: &Program,
    app_name: &str,
    job_filter: Option<&str>,
    assignments: &[(String, String)],
) -> Result<serde_json::Value, String> {
    if assignments.is_empty() {
        return Err("provide at least one `#S_<id>=<value>` assignment".to_string());
    }
    let proj_name = sanitize_c_ident(app_name).to_ascii_lowercase();
    let mut rt_jobs: Vec<String> = Vec::new();
    let mut models: BTreeMap<String, &ModelNode> = BTreeMap::new();
    let mut signals: BTreeMap<String, &SignalNode> = BTreeMap::new();
    let mut used_signal_ids: BTreeSet<String> = BTreeSet::new();

    for node in &program.nodes {
        match &node.kind {
            NodeKind::Model(m) => {
                models.insert(node.id.as_str().to_string(), m);
            }
            NodeKind::Signal(s) => {
                signals.insert(node.id.as_str().to_string(), s);
            }
            NodeKind::Fn(f) => collect_signals_in_stmts(&f.body, &mut used_signal_ids),
            NodeKind::Job(j) if j.kind.eq_ignore_ascii_case("RT") => {
                rt_jobs.push(node.id.as_str().to_string());
                collect_signals_in_stmts(&j.body, &mut used_signal_ids);
            }
            _ => {}
        }
    }
    if rt_jobs.is_empty() {
        return Err("no `#JOB_*:RT` nodes found in program".to_string());
    }
    let target_job = if let Some(jf) = job_filter {
        rt_jobs
            .iter()
            .find(|id| id.as_str() == jf)
            .cloned()
            .ok_or_else(|| format!("RT job `{jf}` not found (available: {})", rt_jobs.join(", ")))?
    } else {
        rt_jobs[0].clone()
    };
    let jname = sanitize_c_ident(target_job.trim_start_matches('#'));
    let shm_name = format!("/aion_rt_{proj_name}_{jname}");

    let rt_signals: BTreeMap<String, &SignalNode> = used_signal_ids
        .iter()
        .filter_map(|id| {
            let sig = signals.get(id).copied()?;
            let mut seen = BTreeSet::new();
            if is_zero_heap_rt_type(&sig.ty, &models, &mut seen) {
                Some((id.clone(), sig))
            } else {
                None
            }
        })
        .collect();

    let mut overlay_lines = Vec::new();
    for (k, raw_v) in assignments {
        let sig = rt_signals.get(k).ok_or_else(|| {
            format!("signal `{k}` is not a zero-heap RT signal used by `{target_job}`")
        })?;
        let cname = sanitize_c_ident(k.trim_start_matches('#'));
        match &sig.ty {
            AionType::F64 => {
                let v: f64 = raw_v
                    .parse()
                    .map_err(|_| format!("invalid f64 `{raw_v}` for `{k}`"))?;
                overlay_lines.push(format!("    cmd.{cname} = {v:.12};"));
            }
            AionType::I32 | AionType::Ts => {
                let v: i32 = raw_v
                    .parse()
                    .map_err(|_| format!("invalid i32 `{raw_v}` for `{k}`"))?;
                overlay_lines.push(format!("    cmd.{cname} = {v};"));
            }
            AionType::I64 => {
                let v: i64 = raw_v
                    .parse()
                    .map_err(|_| format!("invalid i64 `{raw_v}` for `{k}`"))?;
                overlay_lines.push(format!("    cmd.{cname} = {v}LL;"));
            }
            AionType::U64 => {
                let v: u64 = raw_v
                    .parse()
                    .map_err(|_| format!("invalid u64 `{raw_v}` for `{k}`"))?;
                overlay_lines.push(format!("    cmd.{cname} = {v}ULL;"));
            }
            AionType::Bool => {
                let b = match raw_v.trim().to_ascii_lowercase().as_str() {
                    "true" | "1" => "true",
                    "false" | "0" => "false",
                    _ => return Err(format!("invalid bool `{raw_v}` for `{k}`")),
                };
                overlay_lines.push(format!("    cmd.{cname} = {b};"));
            }
            other => {
                return Err(format!(
                    "signal `{k}` has type `{other}` (CLI `aion rt set` supports scalar f64/i32/i64/u64/bool)"
                ));
            }
        }
    }

    let uniq = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let out_dir = std::env::temp_dir().join(format!("aion_rt_set_{uniq}"));
    generate_rt_project(
        program,
        &RtBuildOptions {
            app_name: app_name.to_string(),
            target: RtTarget::LinuxRt,
            out_dir: out_dir.clone(),
            generate_only: true,
        },
    )?;

    let mut set_c = String::new();
    set_c.push_str("#define _GNU_SOURCE\n");
    set_c.push_str("#include <fcntl.h>\n");
    set_c.push_str("#include <stdio.h>\n");
    set_c.push_str("#include <string.h>\n");
    set_c.push_str("#include <sys/mman.h>\n");
    set_c.push_str("#include <unistd.h>\n");
    set_c.push_str("#include \"aion_rt_shm.h\"\n\n");
    set_c.push_str("int main(void) {\n");
    set_c.push_str(&format!("    const char *shm_name = \"{shm_name}\";\n"));
    set_c.push_str("    char fpath[256];\n");
    set_c.push_str("    snprintf(fpath, sizeof(fpath), \"/tmp%s.shm\", shm_name);\n");
    set_c.push_str("    int fd = shm_open(shm_name, O_RDWR, 0);\n");
    set_c.push_str("    if (fd < 0) { fd = open(fpath, O_RDWR); }\n");
    set_c.push_str("    if (fd < 0) { fprintf(stderr, \"shm open failed for %s\\n\", shm_name); return 2; }\n");
    set_c.push_str("    AionRtSharedMem *shm = (AionRtSharedMem *)mmap(NULL, sizeof(AionRtSharedMem), PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);\n");
    set_c.push_str("    close(fd);\n");
    set_c.push_str("    if (shm == MAP_FAILED) { fprintf(stderr, \"mmap failed\\n\"); return 3; }\n");
    set_c.push_str("    AionRtTelem cur;\n");
    set_c.push_str("    aion_rt_shm_read_telem(shm, &cur);\n");
    set_c.push_str("    AionRtCmd cmd;\n");
    set_c.push_str("    memset(&cmd, 0, sizeof(cmd));\n");
    for sig_id in rt_signals.keys() {
        let cname = sanitize_c_ident(sig_id.trim_start_matches('#'));
        set_c.push_str(&format!("    cmd.{cname} = cur.{cname};\n"));
    }
    for line in &overlay_lines {
        set_c.push_str(line);
        set_c.push('\n');
    }
    set_c.push_str("    cmd.cmd_version = shm->cmd.cmd_version + 1u;\n");
    set_c.push_str("    aion_rt_shm_write_cmd(shm, &cmd);\n");
    set_c.push_str("    printf(\"{\\\"ok\\\":true,\\\"cmd_version\\\":%u}\\n\", cmd.cmd_version);\n");
    set_c.push_str("    munmap((void *)shm, sizeof(AionRtSharedMem));\n");
    set_c.push_str("    return 0;\n}\n");

    let set_c_path = out_dir.join("aion_rt_set.c");
    let set_bin = out_dir.join("aion_rt_set");
    fs::write(&set_c_path, &set_c).map_err(|e| format!("write set c: {e}"))?;

    let compile = Command::new("cc")
        .current_dir(&out_dir)
        .args([
            "-O2",
            "-std=c99",
            "-Wall",
            "-Wextra",
            "-Werror",
            "aion_rt_set.c",
            "-o",
            set_bin.to_string_lossy().as_ref(),
        ])
        .output()
        .map_err(|e| format!("failed to invoke `cc` for `aion rt set`: {e}"))?;
    if !compile.status.success() {
        let _ = fs::remove_dir_all(&out_dir);
        return Err(format!(
            "RT set compilation failed:\n{}",
            String::from_utf8_lossy(&compile.stderr)
        ));
    }
    let run = Command::new(&set_bin)
        .output()
        .map_err(|e| format!("failed to run RT set: {e}"))?;
    let _ = fs::remove_dir_all(&out_dir);
    if !run.status.success() {
        return Err(format!(
            "RT set could not attach to `{shm_name}`: {}",
            String::from_utf8_lossy(&run.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&run.stdout);
    let mut val: serde_json::Value =
        serde_json::from_str(stdout.trim()).unwrap_or_else(|_| serde_json::json!({"ok": true}));
    if let Some(obj) = val.as_object_mut() {
        obj.insert("job_id".to_string(), serde_json::json!(target_job));
        obj.insert("shm".to_string(), serde_json::json!(shm_name));
    }
    Ok(val)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aion_parser::parse_program;

    const ROBOT_RT_SRC: &str = r#"
#EXT:bus = "aion/can@1.0"
#E_Mode:ENUM{Idle, Active, Fault}
#M_JointCmd:JointCmd{j1:f64, j2:f64, torque:f64}
#FN_pid_step(target:f64, actual:f64, kp:f64) -> f64 {
  let err = target - actual
  let out = CLAMP(err * kp, -20.0, 20.0)
  out -> RET
}
#FN_estop(code:i32) -> void {
  bus.set_torque(0, 0.0)
}
#JOB_arm_ctrl:RT[hz:1000, deadline_us:500, watchdog_ms:5, core:1, priority:85, on_fault:#FN_estop] {
  let pos = bus.read_encoder(0)
  let tau = #FN_pid_step(1.57, pos, 12.0)
  bus.set_torque(0, tau)
}
"#;

    #[test]
    fn generates_linux_preempt_rt_c99_project_and_syntax_checks() {
        let prog = parse_program(ROBOT_RT_SRC).expect("parse rt program");
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let out_dir = std::env::temp_dir().join(format!("aion_rt_linux_test_{uniq}"));
        let opts = RtBuildOptions {
            app_name: "scara_ctrl".to_string(),
            target: RtTarget::LinuxRt,
            out_dir: out_dir.clone(),
            generate_only: true,
        };
        let res = generate_rt_project(&prog, &opts).expect("generate linux-rt");
        assert!(res.ok);
        assert_eq!(res.target, "linux-rt");
        assert_eq!(res.rt_jobs, 1);
        assert_eq!(res.functions, 2);
        assert_eq!(res.models, 1);

        let c_code = fs::read_to_string(&res.main_c).unwrap();
        let h_code = fs::read_to_string(&res.ext_header).unwrap();
        assert!(c_code.contains("mlockall(MCL_CURRENT | MCL_FUTURE)"));
        assert!(c_code.contains("SCHED_FIFO"));
        assert!(c_code.contains("pthread_setaffinity_np"));
        assert!(c_code.contains("clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME"));
        assert!(c_code.contains("if (aion_elapsed_us > (int64_t)500)"));
        assert!(c_code.contains("aion_fn_FN_estop(1);"));
        assert!(h_code.contains("aion_ext_bus_read_encoder"));
        assert!(h_code.contains("aion_ext_bus_set_torque"));

        // If a C compiler is installed on the host, syntax-check the generated C99 output with -Werror (zero warnings).
        if let Ok(status) = Command::new("cc")
            .current_dir(&out_dir)
            .args([
                "-std=c99",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-DAION_RT_EXT_STUBS",
                "-fsyntax-only",
                "aion_rt_main.c",
            ])
            .status()
        {
            assert!(status.success(), "generated linux-rt C99 failed zero-warning syntax check");
        }

        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn generates_zephyr_rtos_project_for_stm32_and_microcontrollers() {
        let prog = parse_program(ROBOT_RT_SRC).expect("parse rt program");
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let out_dir = std::env::temp_dir().join(format!("aion_rt_zephyr_test_{uniq}"));
        let opts = RtBuildOptions {
            app_name: "drone_fc".to_string(),
            target: RtTarget::Zephyr,
            out_dir: out_dir.clone(),
            generate_only: true,
        };
        let res = generate_rt_project(&prog, &opts).expect("generate zephyr");
        assert!(res.ok);
        assert_eq!(res.target, "zephyr");
        assert_eq!(res.rt_jobs, 1);

        let c_code = fs::read_to_string(&res.main_c).unwrap();
        let prj_conf = fs::read_to_string(out_dir.join("prj.conf")).unwrap();
        assert!(c_code.contains("#include <zephyr/kernel.h>"));
        assert!(c_code.contains("K_THREAD_STACK_DEFINE(aion_rt_task_JOB_arm_ctrl_stack, 4096)"));
        assert!(c_code.contains("k_thread_create("));
        assert!(c_code.contains("k_cyc_to_us_floor64(k_cycle_get_64())"));
        assert!(c_code.contains("aion_fn_FN_estop(1);"));
        assert!(prj_conf.contains("CONFIG_FPU=y"));
        assert!(prj_conf.contains("CONFIG_WATCHDOG=y"));

        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn robotics_stdlib_checks_simulates_scara_puma_pid_and_compiles_to_c99() {
        let src = r#"
#USE "aion/robotics"
#EXT:arm = "aion/can@1.0"

#FN_estop(code:i32) -> void {
  arm.set_torque(0, 0.0)
}

#JOB_scara_ctrl:RT[hz:1000, deadline_us:500, watchdog_ms:5, core:1, priority:85, on_fault:#FN_estop] {
  let target_j = #FN_scara_ik(0.3, 0.2, 0.1, 0.5, 0.25, 0.25, false)
  let fk = #FN_scara_fk(target_j.q1, target_j.q2, target_j.d3, target_j.q4, 0.25, 0.25)
  let puma = #FN_puma_ik(0.25, 0.15, 0.4, 0.2, 0.3, 0.3, true)
  let puma_pose = #FN_puma_fk(puma.q1, puma.q2, puma.q3, 0.2, 0.3, 0.3)
  let q_ref = #FN_traj_quintic(0.0, target_j.q1, 0.5, 1.0)
  let meas = arm.read_joint(0)
  let pid = #FN_pid_step(q_ref, meas, 10.0, 1.0, 0.1, 0.001, 0.0, 0.0, -20.0, 20.0)
  let mix = #FN_quad_mix_x(0.5, 0.05, -0.02, 0.01)
  arm.set_torque(0, pid.output)
  arm.report_check(fk.x, fk.y, puma_pose.z, mix.m1)
}
"#;
        let prog = aion_parser::parse_program_with_stdlib(src).expect("parse aion/robotics");

        // 1. Static RT verification with rt_safe #EXT manifest
        let mut reg = aion_ext::ExtRegistry::new();
        let can_manifest = aion_ext::ExtManifest::from_json_str(
            r#"{
              "abi": 1,
              "id": "aion/can",
              "ver": "1.0.0",
              "caps": [],
              "fns": {
                "read_joint": { "args": [{"n":"axis","t":"i32"}], "ret": "f64", "async": false, "rt_safe": true },
                "set_torque": { "args": [{"n":"axis","t":"i32"},{"n":"nm","t":"f64"}], "ret": "void", "async": false, "rt_safe": true },
                "report_check": { "args": [{"n":"x","t":"f64"},{"n":"y","t":"f64"},{"n":"z","t":"f64"},{"n":"m1","t":"f64"}], "ret": "void", "async": false, "rt_safe": true }
              }
            }"#,
        )
        .expect("parse can manifest");
        reg.register_manifest(can_manifest).expect("register can");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "aion/robotics under #JOB:RT failed checker: {rep:?}");

        // 2. Deterministic simulation in aion_sim: verify SCARA IK->FK (0.3, 0.2) and PUMA IK->FK (z=0.4) roundtrip
        let (sim_res, is_err) = crate::sim::run_sim(
            &prog,
            &serde_json::json!({
                "ext_mocks": { "arm.read_joint": 0.1 },
                "steps": [{ "rt_step": "#JOB_scara_ctrl", "ticks": 1 }],
                "assert": { "rt_ticks": 1, "rt_faults": 0, "rt_time_us": 1000 }
            }),
        )
        .expect("run robotics sim");
        assert!(!is_err, "robotics sim assertions failed: {sim_res}");
        let report_call = sim_res["ext_calls"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["method"] == "report_check")
            .expect("report_check called");
        let args = report_call["args"].as_array().unwrap();
        assert!((args[0].as_f64().unwrap() - 0.3).abs() < 1e-6, "SCARA FK x mismatch: {args:?}");
        assert!((args[1].as_f64().unwrap() - 0.2).abs() < 1e-6, "SCARA FK y mismatch: {args:?}");
        assert!((args[2].as_f64().unwrap() - 0.4).abs() < 1e-6, "PUMA FK z mismatch: {args:?}");
        assert!((args[3].as_f64().unwrap() - 0.42).abs() < 1e-6, "QuadMixer m1 mismatch: {args:?}");

        // 3. Compile full aion/robotics program to C99 (linux-rt) and syntax-check with `cc`
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let out_dir = std::env::temp_dir().join(format!("aion_robotics_c99_test_{uniq}"));
        let opts = RtBuildOptions {
            app_name: "scara_puma_rt".to_string(),
            target: RtTarget::LinuxRt,
            out_dir: out_dir.clone(),
            generate_only: true,
        };
        let build_res = generate_rt_project(&prog, &opts).expect("generate linux-rt for robotics");
        assert!(build_res.ok);
        if let Ok(status) = Command::new("cc")
            .current_dir(&out_dir)
            .args(["-std=c99", "-DAION_RT_EXT_STUBS", "-fsyntax-only", "aion_rt_main.c"])
            .status()
        {
            assert!(status.success(), "generated C99 with aion/robotics failed syntax check");
        }
        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn dist_robotics_exts_can_mavlink_ros2_check_sim_and_link_real_c_drivers() {
        let workspace_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let dist_dir = workspace_root.join("dist");

        let mut reg = aion_ext::ExtRegistry::new();
        for pkg in ["aion-ext-can", "aion-ext-mavlink", "aion-ext-ros2"] {
            let mpath = dist_dir.join(pkg).join("manifest.json");
            let manifest = aion_ext::ExtManifest::from_file(&mpath)
                .unwrap_or_else(|e| panic!("failed to load {}: {e}", mpath.display()));
            reg.register_manifest(manifest).expect("register manifest");
        }

        // 1. CANopen / CiA 402 manipulator/humanoid controller
        let can_src = r#"
#USE "aion/robotics"
#EXT:can = "aion/can@1.0"
#FN_estop(code:i32) -> void {
  can.estop_all()
}
#JOB_can_rt:RT[hz:1000, deadline_us:500, watchdog_ms:5, core:1, priority:85, on_fault:#FN_estop] {
  let pos = can.read_pos(1) ? ERR(1, "rx_timeout")
  let pid = #FN_pid_step(1.57, pos, 15.0, 1.0, 0.05, 0.001, 0.0, 0.0, -30.0, 30.0)
  can.set_torque(1, pid.output)
}
"#;
        let can_prog = aion_parser::parse_program_with_stdlib(can_src).expect("parse can");
        let rep = aion_checker::check_program(&can_prog, &reg);
        assert!(rep.ok, "aion/can RT check failed: {rep:?}");

        let (sim_can, is_err) = crate::sim::run_sim(
            &can_prog,
            &serde_json::json!({
                "ext_mocks": { "can.read_pos": [1.0, { "$err": "rx_timeout" }] },
                "steps": [{ "rt_step": "#JOB_can_rt", "ticks": 2 }],
                "assert": { "rt_ticks": 1, "rt_faults": 1, "rt_time_us": 1000 }
            }),
        )
        .expect("sim can");
        assert!(!is_err, "can sim failed: {sim_can}");
        assert!(
            sim_can["ext_calls"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["method"] == "estop_all"),
            "expected on_fault to invoke can.estop_all()"
        );

        // 2. MAVLink drone controller
        let mav_src = r#"
#USE "aion/robotics"
#EXT:mav = "aion/mavlink@1.0"
#FN_failsafe(code:i32) -> void {
  mav.rtl()
}
#JOB_drone_rt:RT[hz:200, deadline_us:2000, watchdog_ms:20, on_fault:#FN_failsafe] {
  let alt = mav.read_alt()
  let safe = #FN_in_geofence(10.0, 5.0, alt, 100.0, 50.0)
  if safe {
    mav.send_setpoint_ned(10.0, 5.0, -15.0, 0.0)
  } else {
    mav.rtl()
  }
}
"#;
        let mav_prog = aion_parser::parse_program_with_stdlib(mav_src).expect("parse mav");
        let rep_m = aion_checker::check_program(&mav_prog, &reg);
        assert!(rep_m.ok, "aion/mavlink RT check failed: {rep_m:?}");

        // 3. ROS 2 humanoid/arm bridge
        let ros_src = r#"
#USE "aion/robotics"
#EXT:ros = "aion/ros2@1.0"
#FN_estop(code:i32) -> void {
  ros.estop()
}
#JOB_ros_rt:RT[hz:500, deadline_us:1000, watchdog_ms:10, on_fault:#FN_estop] {
  let q = ros.sub_joint(0)
  let next_q = #FN_slew_limit(q, 1.0, 2.0, 0.002)
  ros.pub_joint(0, next_q)
}
"#;
        let ros_prog = aion_parser::parse_program_with_stdlib(ros_src).expect("parse ros");
        let rep_r = aion_checker::check_program(&ros_prog, &reg);
        assert!(rep_r.ok, "aion/ros2 RT check failed: {rep_r:?}");

        // 4. Non-rt_safe init functions MUST be rejected inside #JOB:RT
        let bad_rt = r#"
#EXT:can = "aion/can@1.0"
#EXT:mav = "aion/mavlink@1.0"
#EXT:ros = "aion/ros2@1.0"
#FN_estop(code:i32) -> void { can.estop_all() }
#JOB_bad:RT[hz:100, deadline_us:5000, watchdog_ms:20, on_fault:#FN_estop] {
  can.open(0, 1000000)
  mav.connect_udp(14540)
  ros.init(0)
}
"#;
        let bad_prog = aion_parser::parse_program(bad_rt).expect("parse bad_rt");
        let rep_bad = aion_checker::check_program(&bad_prog, &reg);
        let blocking_count = rep_bad
            .diagnostics
            .iter()
            .filter(|d| d.code == "E_RT_BLOCKING_CALL")
            .count();
        assert_eq!(
            blocking_count, 3,
            "expected 3 E_RT_BLOCKING_CALL for non-rt_safe init calls, got: {rep_bad:?}"
        );

        // 5. Compile & link generated C99 directly against the real C drivers (no stub macro!)
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        for (name, prog, driver_rel) in [
            ("can_rt", &can_prog, "aion-ext-can/c/aion_ext_can.c"),
            ("mav_rt", &mav_prog, "aion-ext-mavlink/c/aion_ext_mavlink.c"),
            ("ros_rt", &ros_prog, "aion-ext-ros2/c/aion_ext_ros2.c"),
        ] {
            let out_dir = std::env::temp_dir().join(format!("aion_ext_{name}_{uniq}"));
            let opts = RtBuildOptions {
                app_name: name.to_string(),
                target: RtTarget::LinuxRt,
                out_dir: out_dir.clone(),
                generate_only: true,
            };
            generate_rt_project(prog, &opts).expect("generate rt project");
            let driver_c = dist_dir.join(driver_rel);
            if let Ok(status) = Command::new("cc")
                .current_dir(&out_dir)
                .args([
                    "-std=c99",
                    "-O2",
                    "aion_rt_main.c",
                    driver_c.to_string_lossy().as_ref(),
                    "-lm",
                    "-lpthread",
                    "-o",
                    name,
                ])
                .status()
            {
                assert!(
                    status.success(),
                    "failed to compile & link {name} against {}",
                    driver_c.display()
                );
            }
            let _ = fs::remove_dir_all(&out_dir);
        }
    }

    #[test]
    fn stateful_scara_rt_signals_seqlock_shm_max_misses_and_zero_warnings() {
        let scara_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("examples/scara_teach_pendant.aion");
        let src = fs::read_to_string(&scara_path).expect("read scara_teach_pendant.aion");
        let prog = aion_parser::parse_program_with_stdlib(&src).expect("parse scara");
        let reg = aion_ext::ExtRegistry::new();
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "scara_teach_pendant.aion check failed: {rep:?}");

        // 1. Verify persistent `#S_pid_q1` and `#S_q1_cmd` evolve across RT ticks in `aion sim`
        let (sim_res, is_err) = crate::sim::run_sim(
            &prog,
            &serde_json::json!({
                "steps": [{ "rt_step": "#JOB_scara_rt", "ticks": 5 }],
                "assert": { "rt_ticks": 5, "rt_faults": 0, "rt_overruns": 0, "rt_time_us": 5000 }
            }),
        )
        .expect("sim scara rt");
        assert!(!is_err, "scara rt sim failed: {sim_res}");
        let pid_integral = sim_res["signals"]["#S_pid_q1"]["integral"]
            .as_f64()
            .unwrap_or(0.0);
        let q1_cmd = sim_res["signals"]["#S_q1_cmd"].as_f64().unwrap_or(0.0);
        assert!(
            pid_integral.abs() > 1e-6,
            "expected persistent #S_pid_q1.integral to accumulate across ticks, got {sim_res}"
        );
        assert!(
            q1_cmd.abs() > 1e-6,
            "expected #S_q1_cmd to update across ticks, got {sim_res}"
        );

        // 2. Verify Linux PREEMPT_RT C99 generation (static #S_* globals, Seqlock SHM, max_misses, watchdog, -Werror)
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let out_dir = std::env::temp_dir().join(format!("aion_scara_rt_h15_{uniq}"));
        let opts = RtBuildOptions {
            app_name: "scara_h15".to_string(),
            target: RtTarget::LinuxRt,
            out_dir: out_dir.clone(),
            generate_only: true,
        };
        let res = generate_rt_project(&prog, &opts).expect("generate scara rt");
        let c_code = fs::read_to_string(&res.main_c).unwrap();
        let shm_code = fs::read_to_string(out_dir.join("aion_rt_shm.h")).unwrap();
        assert!(c_code.contains("static Aion_PidState S_pid_q1 ="));
        assert!(shm_code.contains("typedef struct {\n    uint32_t seq;"));
        assert!(shm_code.contains("AionRtCmd"));
        assert!(shm_code.contains("aion_rt_shm_write_cmd"));
        assert!(c_code.contains("aion_rt_shm_poll_cmd("));
        assert!(c_code.contains("aion_rt_shm_publish("));
        assert!(c_code.contains("__atomic_store_n(&shm->telem.seq"));
        assert!(c_code.contains("if (aion_consecutive_misses >= 3)"));
        assert!(c_code.contains("aion_wdt_feed(aion_wdt_fd)"));
        assert!(c_code.contains("write(fd, \"V\", 1)"));

        if let Ok(status) = Command::new("cc")
            .current_dir(&out_dir)
            .args([
                "-std=c99",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-DAION_RT_EXT_STUBS",
                "-fsyntax-only",
                "aion_rt_main.c",
            ])
            .status()
        {
            assert!(
                status.success(),
                "generated scara_teach_pendant C99 failed -Wall -Wextra -Werror syntax check"
            );
        }
        let _ = fs::remove_dir_all(&out_dir);

        // 3. Negative test: heap-typed `#S_*` (`str`/`list`) in `#JOB:RT` MUST emit `E_RT_HEAP_ALLOC`
        let bad_heap_sig = r#"
#S_label:str = "arm"
#S_items:list<i32> = [1, 2]
#FN_estop(code:i32) -> void {
  let x = code
}
#JOB_bad_sig:RT[hz:100, deadline_us:5000, watchdog_ms:20, on_fault:#FN_estop] {
  let a = #S_label
  #S_items = [3]
}
"#;
        let bad_prog = aion_parser::parse_program(bad_heap_sig).expect("parse bad_heap_sig");
        let bad_rep = aion_checker::check_program(&bad_prog, &reg);
        let heap_errs = bad_rep
            .diagnostics
            .iter()
            .filter(|d| d.code == "E_RT_HEAP_ALLOC")
            .count();
        assert!(
            heap_errs >= 2,
            "expected E_RT_HEAP_ALLOC for heap #S_* read/write in #JOB:RT, got: {bad_rep:?}"
        );
    }

    #[test]
    fn hito_16_robotics_v2_ethercat_hil_injection_and_rt_bench() {
        let dist_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("dist");
        let mut reg = aion_ext::ExtRegistry::new();
        for folder in ["aion-ext-can", "aion-ext-ros2", "aion-ext-ethercat"] {
            let mpath = dist_dir.join(folder).join("manifest.json");
            let raw = fs::read_to_string(&mpath).expect("read robotics ext manifest");
            let manifest: aion_ext::ExtManifest = serde_json::from_str(&raw).expect("parse manifest");
            reg.register_manifest(manifest).expect("register manifest");
        }

        // 1. All new stdlib/robotics.aion functions + EtherCAT PDO + CiA 402 + ROS2 spin_once
        let src = r#"
#USE "aion/robotics"
#EXT:ecat = "aion/ethercat@1.0"
#EXT:can = "aion/can@1.0"
#EXT:ros = "aion/ros2@1.0"

#S_kf:#M_Kalman1D = {x: 0.0, p: 1.0, k: 0.0}
#S_pose:#M_Pose2D = {x: 0.0, y: 0.0, theta: 0.0}
#S_estop_hit:bool = false

#FN_estop(code:i32) -> void {
  #S_estop_hit = true
  ecat.estop_all()
  can.estop_all()
  ros.estop()
}

#JOB_mobile_ecat:RT[hz:1000, deadline_us:500, watchdog_ms:5, max_misses:3, on_fault:#FN_estop] {
  let dt = ctx.dt_s()
  let wkc = ecat.pdo_exchange()
  let pos = ecat.read_pos(0)
  let kf = #FN_kalman_1d_step(#S_kf.x, #S_kf.p, pos + 1.0, 0.01, 0.1)
  #S_kf = kf
  let q_a = #FN_euler_to_quat(0.0, 0.0, 0.0)
  let q_b = #FN_euler_to_quat(0.0, 0.0, 1.57)
  let q_mid = #FN_quat_slerp(q_a, q_b, 0.5)
  let q_prod = #FN_quat_mul(q_a, q_mid)
  let eul = #FN_quat_to_euler(q_prod)
  let wv = #FN_diff_drive_ik(0.5, 0.2, 0.4, 0.1)
  #S_pose = #FN_diff_drive_fk(wv.left, wv.right, 0.4, 0.1, #S_pose.x, #S_pose.y, #S_pose.theta, dt)
  let mec = #FN_mecanum_ik(0.5, 0.1, 0.0, 0.2, 0.15, 0.05)
  let tr = #FN_traj_trapezoid(0.0, 2.0, 0.5, 1.0, 2.0)
  let safe_q = #FN_joint_limit_clamp(tr + eul.yaw + mec.fl * 0.0 + wkc * 0.0, -3.0, 3.0, 0.1)
  ecat.set_target_pos(0, safe_q)
  can.send_heartbeat(5)
  ros.spin_once(100)
}
"#;
        let prog = aion_parser::parse_program_with_stdlib(src).expect("parse hito16 rt");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "hito16 rt check failed: {rep:?}");

        // 2. HIL latency injection: 1 transient miss (600us), 1 ok (100us), then 3 consecutive misses -> faults on tick 5
        let (sim_res, is_err) = crate::sim::run_sim(
            &prog,
            &serde_json::json!({
                "steps": [{
                    "rt_step": "#JOB_mobile_ecat",
                    "ticks": 6,
                    "inject_elapsed_us": [600, 100, 600, 700, 800, 100]
                }],
                "assert": {
                    "rt_ticks": 5,
                    "rt_overruns": 4,
                    "rt_faults": 1,
                    "#S_estop_hit": true
                }
            }),
        )
        .expect("sim hil");
        assert!(!is_err, "HIL latency injection sim failed: {sim_res}");
        assert!(
            sim_res["signals"]["#S_kf"]["x"].as_f64().unwrap_or(0.0) > 0.5,
            "expected 1D Kalman estimate to converge toward measurement 1.0: {sim_res}"
        );
        assert!(
            sim_res["signals"]["#S_pose"]["x"].as_f64().unwrap_or(0.0) > 0.0,
            "expected diff_drive_fk odometry x to advance: {sim_res}"
        );

        // 3. Link generated C99 against real EtherCAT + CAN + ROS2 drivers with -Wall -Wextra -Werror
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let out_dir = std::env::temp_dir().join(format!("aion_hito16_link_{uniq}"));
        let opts = RtBuildOptions {
            app_name: "mobile_ecat".to_string(),
            target: RtTarget::LinuxRt,
            out_dir: out_dir.clone(),
            generate_only: true,
        };
        generate_rt_project(&prog, &opts).expect("generate hito16 rt");
        if let Ok(status) = Command::new("cc")
            .current_dir(&out_dir)
            .args([
                "-std=c99",
                "-O2",
                "-Wall",
                "-Wextra",
                "-Werror",
                "aion_rt_main.c",
                dist_dir.join("aion-ext-ethercat/c/aion_ext_ethercat.c").to_string_lossy().as_ref(),
                dist_dir.join("aion-ext-can/c/aion_ext_can.c").to_string_lossy().as_ref(),
                dist_dir.join("aion-ext-ros2/c/aion_ext_ros2.c").to_string_lossy().as_ref(),
                "-lm",
                "-lpthread",
                "-o",
                "mobile_ecat",
            ])
            .status()
        {
            assert!(status.success(), "failed to link hito16 against real EtherCAT/CAN/ROS2 C drivers");
        }
        let _ = fs::remove_dir_all(&out_dir);

        // 4. Native jitter benchmark (`aion rt bench`) on SCARA example (50 real 1kHz ticks = ~50ms)
        let scara_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("examples/scara_teach_pendant.aion");
        let scara_src = fs::read_to_string(&scara_path).expect("read scara");
        let scara_prog = aion_parser::parse_program_with_stdlib(&scara_src).expect("parse scara");
        let bench = run_rt_bench(&scara_prog, 50).expect("run_rt_bench");
        assert_eq!(bench.len(), 1);
        assert_eq!(bench[0].ticks, 50);
        assert!(
            bench[0].exec_min_us <= bench[0].exec_p50_us
                && bench[0].exec_p50_us <= bench[0].exec_p99_us
                && bench[0].exec_p99_us <= bench[0].exec_max_us
        );
        assert!(
            bench[0].jitter_min_us <= bench[0].jitter_p50_us
                && bench[0].jitter_p50_us <= bench[0].jitter_p99_us
                && bench[0].jitter_p99_us <= bench[0].jitter_max_us
        );
    }

    #[test]
    fn hito_18_multi_job_spsc_shm_magic_close_and_zephyr_wdt() {
        let multi_src = r#"
#S_target:f64 = 1.0
#FN_estop(code:i32) -> void { let x = code }
#JOB_fast:RT[hz:1000, deadline_us:500, watchdog_ms:5, core:1, priority:85, on_fault:#FN_estop] {
  let y = #S_target * 2.0
}
#JOB_slow:RT[hz:200, deadline_us:2000, watchdog_ms:20, core:2, priority:60, on_fault:#FN_estop] {
  let z = #S_target + 1.0
}
"#;
        let prog = aion_parser::parse_program(multi_src).expect("parse multi rt");
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        // Linux-RT: two distinct per-job SPSC SHM slots, single-owner watchdog, -Wall -Wextra -Werror
        let linux_dir = std::env::temp_dir().join(format!("aion_h18_linux_{uniq}"));
        let res_l = generate_rt_project(
            &prog,
            &RtBuildOptions {
                app_name: "dual_ctrl".to_string(),
                target: RtTarget::LinuxRt,
                out_dir: linux_dir.clone(),
                generate_only: true,
            },
        )
        .expect("generate dual linux-rt");
        let c_l = fs::read_to_string(&res_l.main_c).unwrap();
        assert!(c_l.contains("#define AION_RT_JOB_COUNT 2"));
        assert!(c_l.contains("/aion_rt_dual_ctrl_JOB_fast"));
        assert!(c_l.contains("/aion_rt_dual_ctrl_JOB_slow"));
        assert!(c_l.contains("aion_wdt_open(5)"));
        assert!(c_l.contains("aion_wdt_close(aion_wdt_fd)"));
        if let Ok(status) = Command::new("cc")
            .current_dir(&linux_dir)
            .args([
                "-std=c99",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-DAION_RT_EXT_STUBS",
                "-fsyntax-only",
                "aion_rt_main.c",
            ])
            .status()
        {
            assert!(status.success(), "dual-job linux-rt failed -Wall -Wextra -Werror");
        }
        let _ = fs::remove_dir_all(&linux_dir);

        // Zephyr: real wdt_install_timeout / wdt_setup / wdt_feed calls
        let z_dir = std::env::temp_dir().join(format!("aion_h18_zephyr_{uniq}"));
        let res_z = generate_rt_project(
            &prog,
            &RtBuildOptions {
                app_name: "dual_ctrl".to_string(),
                target: RtTarget::Zephyr,
                out_dir: z_dir.clone(),
                generate_only: true,
            },
        )
        .expect("generate dual zephyr");
        let c_z = fs::read_to_string(&res_z.main_c).unwrap();
        assert!(c_z.contains("wdt_install_timeout(aion_wdt_dev"));
        assert!(c_z.contains("wdt_setup(aion_wdt_dev"));
        assert!(c_z.contains("wdt_feed(aion_wdt_dev, aion_wdt_ch)"));
        let _ = fs::remove_dir_all(&z_dir);
    }

    #[test]
    fn hito_19_live_rt_monitor_reads_real_posix_shm_from_running_rt_binary() {
        let scara_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("examples/scara_teach_pendant.aion");
        let scara_src = fs::read_to_string(&scara_path).expect("read scara");
        let prog = aion_parser::parse_program_with_stdlib(&scara_src).expect("parse scara");

        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let app_name = format!("mon_e2e_{}", uniq % 1_000_000);
        let out_dir = std::env::temp_dir().join(format!("aion_h19_rt_{uniq}"));
        let res = generate_rt_project(
            &prog,
            &RtBuildOptions {
                app_name: app_name.clone(),
                target: RtTarget::LinuxRt,
                out_dir: out_dir.clone(),
                generate_only: false,
            },
        )
        .expect("build live scara rt binary");
        assert!(res.built);

        let bin_path = out_dir.join(app_name.to_ascii_lowercase());
        let mut child = Command::new(&bin_path)
            .spawn()
            .expect("spawn live RT controller");

        // Let the RT controller run ~40ms (~40 ticks at 1 kHz)
        std::thread::sleep(std::time::Duration::from_millis(40));

        let samples = run_rt_monitor(&prog, &app_name, Some("#JOB_scara_rt"), 3, 10);

        // Cleanly stop RT process
        let _ = child.kill();
        let _ = child.wait();
        let _ = fs::remove_dir_all(&out_dir);

        let samples = samples.expect("run_rt_monitor should read live POSIX SHM");
        assert_eq!(samples.len(), 3);
        let tick0 = samples[0]["tick"].as_i64().unwrap_or(0);
        let tick2 = samples[2]["tick"].as_i64().unwrap_or(0);
        assert!(
            tick0 > 0 && tick2 >= tick0,
            "expected monotonically advancing live RT ticks from SHM, got {samples:?}"
        );
        assert!(
            samples[2]["signals"]["#S_q1_cmd"].as_f64().unwrap_or(0.0).abs() > 1e-6,
            "expected live #S_q1_cmd telemetry in SHM, got {samples:?}"
        );
    }

    #[test]
    fn hito_20_bidirectional_rt_set_and_monitor_over_live_shm() {
        let scara_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("examples/scara_teach_pendant.aion");
        let scara_src = fs::read_to_string(&scara_path).expect("read scara");
        let prog = aion_parser::parse_program_with_stdlib(&scara_src).expect("parse scara");

        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let app_name = format!("set_e2e_{}", uniq % 1_000_000);
        let out_dir = std::env::temp_dir().join(format!("aion_h20_rt_{uniq}"));
        generate_rt_project(
            &prog,
            &RtBuildOptions {
                app_name: app_name.clone(),
                target: RtTarget::LinuxRt,
                out_dir: out_dir.clone(),
                generate_only: false,
            },
        )
        .expect("build live scara rt");

        let bin_path = out_dir.join(app_name.to_ascii_lowercase());
        let mut child = Command::new(&bin_path).spawn().expect("spawn live RT");
        std::thread::sleep(std::time::Duration::from_millis(30));

        // Push new setpoints (#S_tx=0.10, #S_ty=0.35) into live AionRtCmd SHM
        let set_res = run_rt_set(
            &prog,
            &app_name,
            Some("#JOB_scara_rt"),
            &[
                ("#S_tx".to_string(), "0.10".to_string()),
                ("#S_ty".to_string(), "0.35".to_string()),
            ],
        );

        std::thread::sleep(std::time::Duration::from_millis(30));
        let snaps = run_rt_monitor(&prog, &app_name, Some("#JOB_scara_rt"), 2, 10);

        let _ = child.kill();
        let _ = child.wait();
        let _ = fs::remove_dir_all(&out_dir);

        let set_val = set_res.expect("run_rt_set should succeed");
        assert_eq!(set_val["cmd_version"].as_u64(), Some(1));
        let snaps = snaps.expect("run_rt_monitor after set");
        let sigs = &snaps[1]["signals"];
        assert!((sigs["#S_tx"].as_f64().unwrap_or(0.0) - 0.10).abs() < 1e-4, "expected #S_tx=0.10, got {sigs}");
        assert!((sigs["#S_ty"].as_f64().unwrap_or(0.0) - 0.35).abs() < 1e-4, "expected #S_ty=0.35, got {sigs}");
        // Verify untouched #S_l1 was preserved (not zeroed!)
        assert!((sigs["#S_l1"].as_f64().unwrap_or(0.0) - 0.25).abs() < 1e-4, "expected #S_l1=0.25 preserved, got {sigs}");
    }

    #[test]
    fn hito_20_mavlink_v2_crc_and_cia402_state_machine() {
        let dist_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("dist");
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let out_dir = std::env::temp_dir().join(format!("aion_h20_proto_{uniq}"));
        fs::create_dir_all(&out_dir).unwrap();

        let test_c = r#"
#include <assert.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

/* Include drivers directly to unit-test internal CRC, RX decoder, and CiA 402 state machine */
#include "aion_ext_mavlink.c"
#include "aion_ext_can.c"

int main(void) {
    /* 1. Build a valid MAVLink v2 LOCAL_POSITION_NED (#32) packet with z = -12.5m (alt = 12.5m) */
    uint8_t pkt[32];
    memset(pkt, 0, sizeof(pkt));
    pkt[0] = 0xFDU;
    pkt[1] = 16U; /* payload_len = 16 bytes (time_boot_ms, x, y, z) */
    pkt[7] = 32U; /* msgid = 32 (LOCAL_POSITION_NED) */
    float z_ned = -12.5f;
    memcpy(&pkt[10 + 12], &z_ned, 4);
    uint16_t crc = aion_mav_compute_crc(pkt, 16U, 32U);
    pkt[10 + 16] = (uint8_t)(crc & 0xFFU);
    pkt[11 + 16] = (uint8_t)((crc >> 8) & 0xFFU);
    aion_mav_decode_packet(pkt, 28U);
    assert(fabs(aion_ext_mav_read_alt() - 12.5) < 1e-4);

    /* 2. Corrupt CRC -> packet MUST be dropped (altitude stays 12.5m, not 99.0m) */
    float bad_z = -99.0f;
    memcpy(&pkt[10 + 12], &bad_z, 4);
    pkt[10 + 16] ^= 0xFFU;
    aion_mav_decode_packet(pkt, 28U);
    assert(fabs(aion_ext_mav_read_alt() - 12.5) < 1e-4);

    /* 3. Valid MAVLink v2 ATTITUDE (#30) packet */
    uint8_t att[32];
    memset(att, 0, sizeof(att));
    att[0] = 0xFDU;
    att[1] = 16U;
    att[7] = 30U; /* ATTITUDE */
    float roll = 0.25f, pitch = -0.10f, yaw = 1.57f;
    memcpy(&att[10 + 4], &roll, 4);
    memcpy(&att[10 + 8], &pitch, 4);
    memcpy(&att[10 + 12], &yaw, 4);
    uint16_t acrc = aion_mav_compute_crc(att, 16U, 30U);
    att[10 + 16] = (uint8_t)(acrc & 0xFFU);
    att[11 + 16] = (uint8_t)((acrc >> 8) & 0xFFU);
    aion_mav_decode_packet(att, 28U);
    assert(fabs(aion_ext_mav_read_roll() - 0.25) < 1e-4);
    assert(fabs(aion_ext_mav_read_pitch() + 0.10) < 1e-4);
    assert(fabs(aion_ext_mav_read_yaw() - 1.57) < 1e-4);

    /* 4. CiA 402 full state machine transitions: 0x0000 -> 0x0021 -> 0x0023 -> 0x0027 */
    assert(aion_ext_can_enable_drive(1.0) == 0.0);
    assert((int)aion_ext_can_read_statusword(1.0) == 0x0021);
    assert(aion_ext_can_enable_drive(1.0) == 0.0);
    assert((int)aion_ext_can_read_statusword(1.0) == 0x0023);
    assert(aion_ext_can_enable_drive(1.0) == 1.0);
    assert((int)aion_ext_can_read_statusword(1.0) == 0x0027);
    assert(aion_ext_can_enable_drive(1.0) == 1.0); /* stays enabled */

    printf("HITO20_PROTO_OK\n");
    return 0;
}
"#;
        let test_c_path = out_dir.join("test_proto.c");
        let bin_path = out_dir.join("test_proto");
        fs::write(&test_c_path, test_c).unwrap();
        let compile = Command::new("cc")
            .current_dir(&out_dir)
            .args([
                "-std=c99",
                "-O2",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-I",
                dist_dir.join("aion-ext-mavlink/c").to_string_lossy().as_ref(),
                "-I",
                dist_dir.join("aion-ext-can/c").to_string_lossy().as_ref(),
                "test_proto.c",
                "-lm",
                "-o",
                "test_proto",
            ])
            .output()
            .expect("compile proto test");
        assert!(
            compile.status.success(),
            "proto test compile failed: {}",
            String::from_utf8_lossy(&compile.stderr)
        );
        let run = Command::new(&bin_path).output().expect("run proto test");
        let _ = fs::remove_dir_all(&out_dir);
        assert!(
            run.status.success() && String::from_utf8_lossy(&run.stdout).contains("HITO20_PROTO_OK"),
            "proto test failed: stdout={} stderr={}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
    }
}
