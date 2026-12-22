use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

use aion_ast::{BinaryOp, Expr, ExprKind, NodeId, NodeKind, Program, UiArg, UiBody};
use serde::{Deserialize, Serialize};

use crate::UiError;

static UID_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Runtime value stored in a reactive `#S` signal or `#C` computed signal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SignalValue {
    I32(i32),
    F64(f64),
    Str(String),
    Bool(bool),
    List(Vec<SignalValue>),
    Map(BTreeMap<String, SignalValue>),
    Null,
}

impl SignalValue {
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            SignalValue::I32(n) => Some(*n as f64),
            SignalValue::F64(v) => Some(*v),
            SignalValue::Str(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        }
    }

    pub fn is_truthy(&self) -> bool {
        match self {
            SignalValue::Bool(b) => *b,
            SignalValue::I32(n) => *n != 0,
            SignalValue::F64(v) => *v != 0.0,
            SignalValue::Str(s) => !s.is_empty(),
            SignalValue::List(l) => !l.is_empty(),
            SignalValue::Map(m) => !m.is_empty(),
            SignalValue::Null => false,
        }
    }
}

impl fmt::Display for SignalValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SignalValue::I32(n) => write!(f, "{n}"),
            SignalValue::F64(v) => {
                if (v - v.round()).abs() < f64::EPSILON {
                    write!(f, "{}", *v as i64)
                } else {
                    write!(f, "{v}")
                }
            }
            SignalValue::Str(s) => f.write_str(s),
            SignalValue::Bool(b) => write!(f, "{b}"),
            SignalValue::List(items) => {
                let s = serde_json::to_string(items).unwrap_or_else(|_| "[]".to_string());
                f.write_str(&s)
            }
            SignalValue::Map(map) => {
                let s = serde_json::to_string(map).unwrap_or_else(|_| "{}".to_string());
                f.write_str(&s)
            }
            SignalValue::Null => f.write_str("null"),
        }
    }
}

/// Reactive state graph mapping `#S` source signals and `#C` computed signals to subscribed `#N` UI nodes.
///
/// Mutating a source signal automatically recomputes dependent `#C` signals and marks *only*
/// affected subscribed `#N` nodes as dirty.
#[derive(Debug, Clone, Default)]
pub struct SignalStore {
    values: BTreeMap<NodeId, SignalValue>,
    computed_exprs: BTreeMap<NodeId, Expr>,
    subscribers: BTreeMap<NodeId, BTreeSet<NodeId>>,
    dirty_nodes: BTreeSet<NodeId>,
}

impl SignalStore {
    pub fn from_program(program: &Program) -> Self {
        let mut store = Self::default();

        for node in &program.nodes {
            match &node.kind {
                NodeKind::Signal(sig) => {
                    let initial = eval_signal_expr(&sig.init, &store.values, &BTreeMap::new());
                    store.values.insert(node.id.clone(), initial);
                    store.subscribers.entry(node.id.clone()).or_default();
                }
                NodeKind::Computed(comp) => {
                    store.computed_exprs.insert(node.id.clone(), comp.expr.clone());
                    store.values.insert(node.id.clone(), SignalValue::Null);
                    store.subscribers.entry(node.id.clone()).or_default();
                }
                _ => {}
            }
        }

        // Compute initial derived `#C` values (supporting chained `#C` dependencies).
        let _ = store.recompute_all();

        for node in &program.nodes {
            if let NodeKind::Ui(ui) = &node.kind {
                if let UiBody::Text { interpolations, .. } = &ui.body {
                    for sig_id in interpolations {
                        store
                            .subscribers
                            .entry(sig_id.clone())
                            .or_default()
                            .insert(node.id.clone());
                    }
                }
                for arg in ui.all_arg_values() {
                    if let UiArg::NodeRef(sig_id) = arg {
                        if store.values.contains_key(sig_id) {
                            store
                                .subscribers
                                .entry(sig_id.clone())
                                .or_default()
                                .insert(node.id.clone());
                        }
                    }
                }
            }
        }

        store
    }

    pub fn get(&self, signal_id: &NodeId) -> Option<&SignalValue> {
        self.values.get(signal_id)
    }

    pub fn all_values(&self) -> &BTreeMap<NodeId, SignalValue> {
        &self.values
    }

    pub fn is_computed(&self, signal_id: &NodeId) -> bool {
        self.computed_exprs.contains_key(signal_id)
    }

    /// Evaluates an expression against current `#S` and `#C` signal values plus local bindings.
    pub fn eval_expr(
        &self,
        expr: &Expr,
        locals: &BTreeMap<String, SignalValue>,
    ) -> SignalValue {
        eval_signal_expr(expr, &self.values, locals)
    }

    /// Updates `signal_id`, recomputes all dependent `#C` computed signals, and marks only
    /// subscribed `#N` nodes as dirty.
    pub fn set(
        &mut self,
        signal_id: &NodeId,
        value: SignalValue,
    ) -> Result<Vec<NodeId>, UiError> {
        if self.computed_exprs.contains_key(signal_id) {
            return Err(UiError::Bridge(format!(
                "cannot assign to read-only computed signal `{signal_id}`"
            )));
        }
        let Some(slot) = self.values.get_mut(signal_id) else {
            return Err(UiError::UnknownSignal(signal_id.clone()));
        };
        if *slot == value {
            return Ok(Vec::new());
        }
        *slot = value;

        let mut dirtied = Vec::new();
        if let Some(subs) = self.subscribers.get(signal_id) {
            for ui_id in subs {
                self.dirty_nodes.insert(ui_id.clone());
                dirtied.push(ui_id.clone());
            }
        }

        let computed_dirtied = self.recompute_all();
        for ui_id in computed_dirtied {
            if !dirtied.contains(&ui_id) {
                dirtied.push(ui_id);
            }
        }

        Ok(dirtied)
    }

    fn recompute_all(&mut self) -> Vec<NodeId> {
        if self.computed_exprs.is_empty() {
            return Vec::new();
        }
        let mut dirtied = Vec::new();
        let max_passes = self.computed_exprs.len() + 1;
        let keys: Vec<NodeId> = self.computed_exprs.keys().cloned().collect();
        let empty = BTreeMap::new();

        for _ in 0..max_passes {
            let mut changed_any = false;
            for cid in &keys {
                let expr = self.computed_exprs[cid].clone();
                let next_val = eval_signal_expr(&expr, &self.values, &empty);
                let prev = self.values.get(cid);
                if prev != Some(&next_val) {
                    self.values.insert(cid.clone(), next_val);
                    changed_any = true;
                    if let Some(subs) = self.subscribers.get(cid) {
                        for ui_id in subs {
                            self.dirty_nodes.insert(ui_id.clone());
                            if !dirtied.contains(ui_id) {
                                dirtied.push(ui_id.clone());
                            }
                        }
                    }
                }
            }
            if !changed_any {
                break;
            }
        }
        dirtied
    }

    pub fn subscribers(&self, signal_id: &NodeId) -> Vec<NodeId> {
        self.subscribers
            .get(signal_id)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn is_dirty(&self, ui_id: &NodeId) -> bool {
        self.dirty_nodes.contains(ui_id)
    }

    pub fn dirty_nodes(&self) -> &BTreeSet<NodeId> {
        &self.dirty_nodes
    }

    pub fn take_dirty(&mut self) -> BTreeSet<NodeId> {
        std::mem::take(&mut self.dirty_nodes)
    }

    /// Resolves `{#S0}`, `{#C_pct}`, dotted `{#S_obj.field}`, `{item}`, and `{item.field}`
    /// interpolations inside a text template using current signal values and optional locals.
    pub fn resolve_text(&self, template: &str) -> String {
        self.resolve_text_with_locals(template, &BTreeMap::new())
    }

    pub fn resolve_text_with_locals(
        &self,
        template: &str,
        locals: &BTreeMap<String, SignalValue>,
    ) -> String {
        let mut out = String::with_capacity(template.len());
        let mut rest = template;
        while let Some(open) = rest.find('{') {
            out.push_str(&rest[..open]);
            let after = &rest[open + 1..];
            if let Some(close) = after.find('}') {
                let expr = &after[..close];
                if let Some((sig_str, path)) = expr.split_once('.') {
                    let root_val = if sig_str.starts_with('#') {
                        self.values.get(&NodeId::new(sig_str))
                    } else {
                        locals.get(sig_str)
                    };
                    if let Some(mut cur) = root_val {
                        let mut found = true;
                        for part in path.split('.') {
                            if let SignalValue::Map(map) = cur {
                                if let Some(next) = map.get(part) {
                                    cur = next;
                                } else {
                                    found = false;
                                    break;
                                }
                            } else {
                                found = false;
                                break;
                            }
                        }
                        if found {
                            out.push_str(&cur.to_string());
                        } else {
                            out.push('{');
                            out.push_str(expr);
                            out.push('}');
                        }
                    } else {
                        out.push('{');
                        out.push_str(expr);
                        out.push('}');
                    }
                } else {
                    let val_opt = if expr.starts_with('#') {
                        self.values.get(&NodeId::new(expr))
                    } else {
                        locals.get(expr)
                    };
                    if let Some(val) = val_opt {
                        out.push_str(&val.to_string());
                    } else {
                        out.push('{');
                        out.push_str(expr);
                        out.push('}');
                    }
                }
                rest = &after[close + 1..];
            } else {
                out.push_str(&rest[open..]);
                rest = "";
                break;
            }
        }
        out.push_str(rest);
        out
    }
}

pub fn eval_signal_expr(
    expr: &Expr,
    values: &BTreeMap<NodeId, SignalValue>,
    locals: &BTreeMap<String, SignalValue>,
) -> SignalValue {
    match &expr.kind {
        ExprKind::Int(n) => SignalValue::I32(*n as i32),
        ExprKind::Float(f) => SignalValue::F64(*f),
        ExprKind::Str(s) => SignalValue::Str(s.clone()),
        ExprKind::Bool(b) => SignalValue::Bool(*b),
        ExprKind::Null => SignalValue::Null,
        ExprKind::NodeRef(id) => values.get(id).cloned().unwrap_or(SignalValue::Null),
        ExprKind::Ident(name) => locals.get(name).cloned().unwrap_or(SignalValue::Null),
        ExprKind::List(items) => SignalValue::List(
            items
                .iter()
                .map(|i| eval_signal_expr(i, values, locals))
                .collect(),
        ),
        ExprKind::Object(entries) => {
            let mut m = BTreeMap::new();
            for (k, v) in entries {
                m.insert(k.clone(), eval_signal_expr(v, values, locals));
            }
            SignalValue::Map(m)
        }
        ExprKind::Member { object, field } => {
            if let ExprKind::NodeRef(id) = &object.kind {
                if id.prefix() == Some(aion_ast::NodePrefix::Enum) {
                    return SignalValue::Str(field.clone());
                }
            }
            match eval_signal_expr(object, values, locals) {
                SignalValue::Map(m) => m.get(field).cloned().unwrap_or(SignalValue::Null),
                _ => SignalValue::Null,
            }
        }
        ExprKind::Call { callee, args } => {
            if let ExprKind::Ident(fname) = &callee.kind {
                let eval_args: Vec<SignalValue> = args
                    .iter()
                    .map(|a| eval_signal_expr(a, values, locals))
                    .collect();
                match fname.as_str() {
                    "UID" => {
                        let id = UID_COUNTER.fetch_add(1, Ordering::Relaxed);
                        return SignalValue::Str(format!("id_{id}"));
                    }
                    "NOW" => return SignalValue::F64(0.0),
                    "FMT_TIME" => {
                        let total = eval_args
                            .first()
                            .and_then(SignalValue::as_f64)
                            .unwrap_or(0.0)
                            .max(0.0) as i64;
                        let h = total / 3600;
                        let m = (total % 3600) / 60;
                        let s = total % 60;
                        let text = if h > 0 {
                            format!("{h:02}:{m:02}:{s:02}")
                        } else {
                            format!("{m:02}:{s:02}")
                        };
                        return SignalValue::Str(text);
                    }
                    "FMT_MONEY" => {
                        let amt = eval_args
                            .first()
                            .and_then(SignalValue::as_f64)
                            .unwrap_or(0.0);
                        let sym = eval_args
                            .get(1)
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "$".to_string());
                        return SignalValue::Str(format_money_us(amt, &sym));
                    }
                    "FMT_DATE" => {
                        let raw = eval_args
                            .first()
                            .map(|v| v.to_string())
                            .unwrap_or_default();
                        let fmt = eval_args
                            .get(1)
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "YYYY-MM-DD HH:mm".to_string());
                        return SignalValue::Str(format_iso_date(&raw, &fmt));
                    }
                    "COUNT" => {
                        let len = match eval_args.first() {
                            Some(SignalValue::List(items)) => items.len() as i32,
                            Some(SignalValue::Str(s)) => s.chars().count() as i32,
                            _ => 0,
                        };
                        return SignalValue::I32(len);
                    }
                    "SUM" => {
                        let field = eval_args.get(1).and_then(|v| match v {
                            SignalValue::Str(s) => Some(s.as_str()),
                            _ => None,
                        });
                        let mut sum = 0.0;
                        if let Some(SignalValue::List(items)) = eval_args.first() {
                            for item in items {
                                let v = match (item, field) {
                                    (SignalValue::Map(m), Some(f)) => {
                                        m.get(f).and_then(SignalValue::as_f64).unwrap_or(0.0)
                                    }
                                    (other, None) => other.as_f64().unwrap_or(0.0),
                                    _ => 0.0,
                                };
                                sum += v;
                            }
                        }
                        return SignalValue::F64(sum);
                    }
                    "COUNT_WHERE" => {
                        let where_field = eval_args.get(1).map(|v| v.to_string()).unwrap_or_default();
                        let target_val = eval_args.get(2);
                        let mut count = 0i32;
                        if let (Some(SignalValue::List(items)), Some(tv)) =
                            (eval_args.first(), target_val)
                        {
                            for item in items {
                                if let SignalValue::Map(m) = item {
                                    if m.get(&where_field).map(|v| signal_eq(v, tv)).unwrap_or(false) {
                                        count += 1;
                                    }
                                }
                            }
                        }
                        return SignalValue::I32(count);
                    }
                    "SUM_WHERE" => {
                        let sum_field = eval_args.get(1).map(|v| v.to_string()).unwrap_or_default();
                        let where_field = eval_args.get(2).map(|v| v.to_string()).unwrap_or_default();
                        let target_val = eval_args.get(3);
                        let mut sum = 0.0;
                        if let (Some(SignalValue::List(items)), Some(tv)) =
                            (eval_args.first(), target_val)
                        {
                            for item in items {
                                if let SignalValue::Map(m) = item {
                                    if m.get(&where_field).map(|v| signal_eq(v, tv)).unwrap_or(false) {
                                        sum += m.get(&sum_field).and_then(SignalValue::as_f64).unwrap_or(0.0);
                                    }
                                }
                            }
                        }
                        return SignalValue::F64(sum);
                    }
                    "MIN" => {
                        let a = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        let b = eval_args.get(1).and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(a.min(b));
                    }
                    "MAX" => {
                        let a = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        let b = eval_args.get(1).and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(a.max(b));
                    }
                    "CLAMP" => {
                        let v = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        let lo = eval_args.get(1).and_then(SignalValue::as_f64).unwrap_or(0.0);
                        let hi = eval_args.get(2).and_then(SignalValue::as_f64).unwrap_or(lo);
                        let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };
                        return SignalValue::F64(v.clamp(lo, hi));
                    }
                    "CANVAS_TO_PNG" => {
                        return SignalValue::List(vec![
                            SignalValue::I32(137),
                            SignalValue::I32(80),
                            SignalValue::I32(78),
                            SignalValue::I32(71),
                            SignalValue::I32(13),
                            SignalValue::I32(10),
                            SignalValue::I32(26),
                            SignalValue::I32(10),
                        ]);
                    }
                    "PICK_FILE" => {
                        let mut m = BTreeMap::new();
                        m.insert("name".to_string(), SignalValue::Str("selected.bin".to_string()));
                        m.insert(
                            "mime".to_string(),
                            SignalValue::Str("application/octet-stream".to_string()),
                        );
                        m.insert("bytes".to_string(), SignalValue::List(vec![]));
                        return SignalValue::Map(m);
                    }
                    "PICK_FILES" => {
                        return SignalValue::List(vec![]);
                    }
                    "MAP_GET" => {
                        let key = eval_args.get(1).map(|v| v.to_string()).unwrap_or_default();
                        let default_val = eval_args.get(2).cloned().unwrap_or(SignalValue::Null);
                        if let Some(SignalValue::Map(m)) = eval_args.first() {
                            return m.get(&key).cloned().unwrap_or(default_val);
                        }
                        return default_val;
                    }
                    "FILTER" => {
                        let where_field = eval_args.get(1).map(|v| v.to_string()).unwrap_or_default();
                        let target_val = eval_args.get(2);
                        let mut out = Vec::new();
                        if let (Some(SignalValue::List(items)), Some(tv)) =
                            (eval_args.first(), target_val)
                        {
                            for item in items {
                                if let SignalValue::Map(m) = item {
                                    if m.get(&where_field).map(|v| signal_eq(v, tv)).unwrap_or(false) {
                                        out.push(item.clone());
                                    }
                                }
                            }
                        }
                        return SignalValue::List(out);
                    }
                    "FIND" => {
                        let where_field = eval_args.get(1).map(|v| v.to_string()).unwrap_or_default();
                        let target_val = eval_args.get(2);
                        if let (Some(SignalValue::List(items)), Some(tv)) =
                            (eval_args.first(), target_val)
                        {
                            for item in items {
                                if let SignalValue::Map(m) = item {
                                    if m.get(&where_field).map(|v| signal_eq(v, tv)).unwrap_or(false) {
                                        return item.clone();
                                    }
                                }
                            }
                        }
                        return SignalValue::Null;
                    }
                    "AT" => {
                        let idx = eval_args
                            .get(1)
                            .and_then(|v| match v {
                                SignalValue::I32(n) => Some(*n),
                                SignalValue::F64(f) => Some(*f as i32),
                                SignalValue::Str(s) => s.parse::<i32>().ok(),
                                _ => None,
                            })
                            .unwrap_or(-1);
                        if idx >= 0 {
                            if let Some(SignalValue::List(items)) = eval_args.first() {
                                if let Some(found) = items.get(idx as usize) {
                                    return found.clone();
                                }
                            }
                        }
                        return SignalValue::Null;
                    }
                    "FILTER_CONTAINS" => {
                        let field = eval_args.get(1).map(|v| v.to_string()).unwrap_or_default();
                        let query = eval_args
                            .get(2)
                            .map(|v| v.to_string().trim().to_lowercase())
                            .unwrap_or_default();
                        if let Some(SignalValue::List(items)) = eval_args.first() {
                            if query.is_empty() {
                                return SignalValue::List(items.clone());
                            }
                            let out = items
                                .iter()
                                .filter(|item| match item {
                                    SignalValue::Map(m) => m
                                        .get(&field)
                                        .map(|v| v.to_string().to_lowercase().contains(&query))
                                        .unwrap_or(false),
                                    other => other.to_string().to_lowercase().contains(&query),
                                })
                                .cloned()
                                .collect();
                            return SignalValue::List(out);
                        }
                        return SignalValue::List(Vec::new());
                    }
                    "SORT_BY" => {
                        let field = eval_args.get(1).map(|v| v.to_string()).unwrap_or_default();
                        let desc = eval_args
                            .get(2)
                            .map(|v| v.to_string().eq_ignore_ascii_case("desc"))
                            .unwrap_or(false);
                        if let Some(SignalValue::List(items)) = eval_args.first() {
                            let mut out = items.clone();
                            out.sort_by(|a, b| {
                                let av = match a {
                                    SignalValue::Map(m) => m.get(&field),
                                    other => Some(other),
                                };
                                let bv = match b {
                                    SignalValue::Map(m) => m.get(&field),
                                    other => Some(other),
                                };
                                let ord = match (
                                    av.and_then(SignalValue::as_f64),
                                    bv.and_then(SignalValue::as_f64),
                                ) {
                                    (Some(an), Some(bn)) => {
                                        an.partial_cmp(&bn).unwrap_or(std::cmp::Ordering::Equal)
                                    }
                                    _ => {
                                        let as_ = av.map(|v| v.to_string()).unwrap_or_default();
                                        let bs_ = bv.map(|v| v.to_string()).unwrap_or_default();
                                        as_.cmp(&bs_)
                                    }
                                };
                                if desc { ord.reverse() } else { ord }
                            });
                            return SignalValue::List(out);
                        }
                        return SignalValue::List(Vec::new());
                    }
                    "ABS" => {
                        let n = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(n.abs());
                    }
                    "FLOOR" => {
                        let n = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(n.floor());
                    }
                    "CEIL" => {
                        let n = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(n.ceil());
                    }
                    "SQRT" => {
                        let n = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(n.sqrt());
                    }
                    "POW" => {
                        let a = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        let b = eval_args.get(1).and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(a.powf(b));
                    }
                    "HYPOT" => {
                        let a = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        let b = eval_args.get(1).and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(a.hypot(b));
                    }
                    "SIN" => {
                        let n = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(n.sin());
                    }
                    "COS" => {
                        let n = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(n.cos());
                    }
                    "TAN" => {
                        let n = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(n.tan());
                    }
                    "ASIN" => {
                        let n = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(n.asin());
                    }
                    "ACOS" => {
                        let n = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(n.acos());
                    }
                    "ATAN" => {
                        let n = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(n.atan());
                    }
                    "ATAN2" => {
                        let y = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        let x = eval_args.get(1).and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(y.atan2(x));
                    }
                    "LN" => {
                        let n = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(n.ln());
                    }
                    "LOG10" => {
                        let n = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(n.log10());
                    }
                    "EXP" => {
                        let n = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(n.exp());
                    }
                    "LERP" => {
                        let a = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        let b = eval_args.get(1).and_then(SignalValue::as_f64).unwrap_or(0.0);
                        let t = eval_args.get(2).and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(a + (b - a) * t);
                    }
                    "SIGN" => {
                        let x = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 });
                    }
                    "RAD" => {
                        let n = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(n.to_radians());
                    }
                    "DEG" => {
                        let n = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(n.to_degrees());
                    }
                    "PI" => {
                        return SignalValue::F64(std::f64::consts::PI);
                    }
                    "AVG" => {
                        let field = eval_args.get(1).map(|v| v.to_string());
                        if let Some(SignalValue::List(items)) = eval_args.first() {
                            if items.is_empty() {
                                return SignalValue::F64(0.0);
                            }
                            let total: f64 = items
                                .iter()
                                .map(|it| match (&field, it) {
                                    (Some(f), SignalValue::Map(m)) => {
                                        m.get(f).and_then(SignalValue::as_f64).unwrap_or(0.0)
                                    }
                                    _ => it.as_f64().unwrap_or(0.0),
                                })
                                .sum();
                            return SignalValue::F64(total / (items.len() as f64));
                        }
                        return SignalValue::F64(0.0);
                    }
                    "DATE_PARSE" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        return SignalValue::F64(aion_ast::stdlib_helpers::date_parse_ms(&s) as f64);
                    }
                    "DATE_ADD" => {
                        let ts = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0) as i64;
                        let amt = eval_args.get(1).and_then(SignalValue::as_f64).unwrap_or(0.0) as i64;
                        let unit = eval_args.get(2).map(|v| v.to_string()).unwrap_or_else(|| "days".to_string());
                        return SignalValue::F64(aion_ast::stdlib_helpers::date_add_ms(ts, amt, &unit) as f64);
                    }
                    "DATE_DIFF" => {
                        let t1 = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0) as i64;
                        let t2 = eval_args.get(1).and_then(SignalValue::as_f64).unwrap_or(0.0) as i64;
                        let unit = eval_args.get(2).map(|v| v.to_string()).unwrap_or_else(|| "days".to_string());
                        return SignalValue::F64(aion_ast::stdlib_helpers::date_diff(t1, t2, &unit));
                    }
                    "DATE_PARTS" => {
                        let ts = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0) as i64;
                        let (y, m, d, h, min, s, wd) = aion_ast::stdlib_helpers::date_parts_utc(ts);
                        let mut map = BTreeMap::new();
                        map.insert("year".to_string(), SignalValue::I32(y));
                        map.insert("month".to_string(), SignalValue::I32(m));
                        map.insert("day".to_string(), SignalValue::I32(d));
                        map.insert("hour".to_string(), SignalValue::I32(h));
                        map.insert("minute".to_string(), SignalValue::I32(min));
                        map.insert("second".to_string(), SignalValue::I32(s));
                        map.insert("weekday".to_string(), SignalValue::I32(wd));
                        return SignalValue::Map(map);
                    }
                    "SLICE" => {
                        if let Some(SignalValue::List(items)) = eval_args.first() {
                            let len = items.len() as i64;
                            let mut start = eval_args.get(1).and_then(SignalValue::as_f64).unwrap_or(0.0) as i64;
                            let mut end = eval_args.get(2).and_then(SignalValue::as_f64).map(|v| v as i64).unwrap_or(len);
                            if start < 0 { start = (len + start).max(0); }
                            if end < 0 { end = (len + end).max(0); }
                            let s = (start.min(len)) as usize;
                            let e = (end.min(len).max(s as i64)) as usize;
                            return SignalValue::List(items[s..e].to_vec());
                        }
                        return SignalValue::List(Vec::new());
                    }
                    "REVERSE" => {
                        if let Some(SignalValue::List(items)) = eval_args.first() {
                            let mut out = items.clone();
                            out.reverse();
                            return SignalValue::List(out);
                        }
                        return SignalValue::List(Vec::new());
                    }
                    "UNIQUE" => {
                        let field = eval_args.get(1).map(|v| v.to_string());
                        if let Some(SignalValue::List(items)) = eval_args.first() {
                            let mut seen = std::collections::HashSet::new();
                            let mut out = Vec::new();
                            for it in items {
                                let key = match (&field, it) {
                                    (Some(f), SignalValue::Map(m)) => m.get(f).map(|v| v.to_string()).unwrap_or_default(),
                                    _ => it.to_string(),
                                };
                                if seen.insert(key) {
                                    out.push(it.clone());
                                }
                            }
                            return SignalValue::List(out);
                        }
                        return SignalValue::List(Vec::new());
                    }
                    "PLUCK" => {
                        let field = eval_args.get(1).map(|v| v.to_string()).unwrap_or_default();
                        if let Some(SignalValue::List(items)) = eval_args.first() {
                            let out = items
                                .iter()
                                .map(|it| match it {
                                    SignalValue::Map(m) => m.get(&field).cloned().unwrap_or(SignalValue::Null),
                                    _ => SignalValue::Null,
                                })
                                .collect();
                            return SignalValue::List(out);
                        }
                        return SignalValue::List(Vec::new());
                    }
                    "GROUP_BY" => {
                        let field = eval_args.get(1).map(|v| v.to_string()).unwrap_or_default();
                        let mut groups: BTreeMap<String, Vec<SignalValue>> = BTreeMap::new();
                        if let Some(SignalValue::List(items)) = eval_args.first() {
                            for it in items {
                                let k = match it {
                                    SignalValue::Map(m) => m.get(&field).map(|v| v.to_string()).unwrap_or_default(),
                                    _ => it.to_string(),
                                };
                                groups.entry(k).or_default().push(it.clone());
                            }
                        }
                        return SignalValue::Map(groups.into_iter().map(|(k, v)| (k, SignalValue::List(v))).collect());
                    }
                    "KEYS" => {
                        if let Some(SignalValue::Map(m)) = eval_args.first() {
                            return SignalValue::List(m.keys().cloned().map(SignalValue::Str).collect());
                        }
                        return SignalValue::List(Vec::new());
                    }
                    "MERGE" => {
                        let mut out = match eval_args.first() {
                            Some(SignalValue::Map(m)) => m.clone(),
                            _ => BTreeMap::new(),
                        };
                        if let Some(SignalValue::Map(m2)) = eval_args.get(1) {
                            for (k, v) in m2 {
                                out.insert(k.clone(), v.clone());
                            }
                        }
                        return SignalValue::Map(out);
                    }
                    "STARTS_WITH" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        let p = eval_args.get(1).map(|v| v.to_string()).unwrap_or_default();
                        return SignalValue::Bool(s.starts_with(&p));
                    }
                    "ENDS_WITH" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        let p = eval_args.get(1).map(|v| v.to_string()).unwrap_or_default();
                        return SignalValue::Bool(s.ends_with(&p));
                    }
                    "SUBSTR" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        let chars: Vec<char> = s.chars().collect();
                        let total = chars.len() as i64;
                        let mut start = eval_args.get(1).and_then(SignalValue::as_f64).unwrap_or(0.0) as i64;
                        if start < 0 { start = (total + start).max(0); }
                        let s_idx = (start.min(total)) as usize;
                        let len = eval_args.get(2).and_then(SignalValue::as_f64).map(|v| (v as i64).max(0) as usize).unwrap_or(chars.len().saturating_sub(s_idx));
                        let e_idx = (s_idx + len).min(chars.len());
                        return SignalValue::Str(chars[s_idx..e_idx].iter().collect());
                    }
                    "PAD_LEFT" | "PAD_RIGHT" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        let width = eval_args.get(1).and_then(SignalValue::as_f64).unwrap_or(0.0).max(0.0) as usize;
                        let pad_ch = eval_args.get(2).map(|v| v.to_string()).and_then(|p| p.chars().next()).unwrap_or(' ');
                        let cur_len = s.chars().count();
                        if cur_len >= width {
                            return SignalValue::Str(s);
                        }
                        let pad: String = std::iter::repeat_n(pad_ch, width - cur_len).collect();
                        if fname == "PAD_LEFT" {
                            return SignalValue::Str(format!("{pad}{s}"));
                        } else {
                            return SignalValue::Str(format!("{s}{pad}"));
                        }
                    }
                    "URL_ENCODE" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        return SignalValue::Str(aion_ast::stdlib_helpers::url_encode(&s));
                    }
                    "URL_DECODE" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        return SignalValue::Str(aion_ast::stdlib_helpers::url_decode(&s));
                    }
                    "BASE64_ENCODE" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        return SignalValue::Str(aion_ast::stdlib_helpers::base64_encode(&s));
                    }
                    "BASE64_DECODE" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        return SignalValue::Str(aion_ast::stdlib_helpers::base64_decode(&s));
                    }
                    "CSV_PARSE" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        let rows = aion_ast::stdlib_helpers::csv_parse(&s)
                            .into_iter()
                            .map(|m| SignalValue::Map(m.into_iter().map(|(k, v)| (k, SignalValue::Str(v))).collect()))
                            .collect();
                        return SignalValue::List(rows);
                    }
                    "CSV_STRINGIFY" => {
                        let rows: Vec<BTreeMap<String, String>> = match eval_args.first() {
                            Some(SignalValue::List(items)) => items
                                .iter()
                                .filter_map(|it| match it {
                                    SignalValue::Map(m) => Some(m.iter().map(|(k, v)| (k.clone(), v.to_string())).collect()),
                                    _ => None,
                                })
                                .collect(),
                            _ => Vec::new(),
                        };
                        return SignalValue::Str(aion_ast::stdlib_helpers::csv_stringify(&rows));
                    }
                    "RAND" => return SignalValue::F64(aion_ast::stdlib_helpers::rand_f64()),
                    "RAND_INT" => {
                        let lo = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0) as i32;
                        let hi = eval_args.get(1).and_then(SignalValue::as_f64).unwrap_or(100.0) as i32;
                        return SignalValue::I32(aion_ast::stdlib_helpers::rand_int(lo, hi));
                    }
                    "TO_INT" => {
                        let n = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::I32(n.trunc() as i32);
                    }
                    "TO_FLOAT" => {
                        let n = eval_args.first().and_then(SignalValue::as_f64).unwrap_or(0.0);
                        return SignalValue::F64(n);
                    }
                    "TO_STR" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        return SignalValue::Str(s);
                    }
                    "TRIM" => {
                        let s = eval_args.first().map(|v| v.to_string().trim().to_string()).unwrap_or_default();
                        return SignalValue::Str(s);
                    }
                    "LOWER" => {
                        let s = eval_args.first().map(|v| v.to_string().to_lowercase()).unwrap_or_default();
                        return SignalValue::Str(s);
                    }
                    "UPPER" => {
                        let s = eval_args.first().map(|v| v.to_string().to_uppercase()).unwrap_or_default();
                        return SignalValue::Str(s);
                    }
                    "LEN" => {
                        let len = match eval_args.first() {
                            Some(SignalValue::List(items)) => items.len() as i32,
                            Some(SignalValue::Map(m)) => m.len() as i32,
                            Some(SignalValue::Str(s)) => s.chars().count() as i32,
                            _ => 0,
                        };
                        return SignalValue::I32(len);
                    }
                    "CONTAINS" => {
                        let found = match (eval_args.first(), eval_args.get(1)) {
                            (Some(SignalValue::Str(h)), Some(n)) => h.contains(&n.to_string()),
                            (Some(SignalValue::List(items)), Some(n)) => {
                                items.iter().any(|x| signal_eq(x, n))
                            }
                            (Some(SignalValue::Map(m)), Some(n)) => m.contains_key(&n.to_string()),
                            _ => false,
                        };
                        return SignalValue::Bool(found);
                    }
                    "ROUND" => {
                        let n = eval_args
                            .first()
                            .and_then(SignalValue::as_f64)
                            .unwrap_or(0.0);
                        let dec = eval_args
                            .get(1)
                            .and_then(SignalValue::as_f64)
                            .unwrap_or(0.0) as i32;
                        let factor = 10_f64.powi(dec.clamp(0, 10));
                        return SignalValue::F64((n * factor).round() / factor);
                    }
                    _ => {}
                }
            }
            SignalValue::Null
        }
        ExprKind::Binary { op, left, right } => {
            if matches!(op, BinaryOp::Coalesce) {
                let lv = eval_signal_expr(left, values, locals);
                return if matches!(lv, SignalValue::Null) {
                    eval_signal_expr(right, values, locals)
                } else {
                    lv
                };
            }
            let lv = eval_signal_expr(left, values, locals);
            let rv = eval_signal_expr(right, values, locals);
            match op {
                BinaryOp::Coalesce => unreachable!(),
                BinaryOp::Add => {
                    if matches!(lv, SignalValue::Str(_)) || matches!(rv, SignalValue::Str(_)) {
                        SignalValue::Str(format!("{lv}{rv}"))
                    } else if let (SignalValue::I32(a), SignalValue::I32(b)) = (&lv, &rv) {
                        SignalValue::I32(a.saturating_add(*b))
                    } else {
                        SignalValue::F64(lv.as_f64().unwrap_or(0.0) + rv.as_f64().unwrap_or(0.0))
                    }
                }
                BinaryOp::Sub => {
                    if let (SignalValue::I32(a), SignalValue::I32(b)) = (&lv, &rv) {
                        SignalValue::I32(a.saturating_sub(*b))
                    } else {
                        SignalValue::F64(lv.as_f64().unwrap_or(0.0) - rv.as_f64().unwrap_or(0.0))
                    }
                }
                BinaryOp::Mul => {
                    if let (SignalValue::I32(a), SignalValue::I32(b)) = (&lv, &rv) {
                        SignalValue::I32(a.saturating_mul(*b))
                    } else {
                        SignalValue::F64(lv.as_f64().unwrap_or(0.0) * rv.as_f64().unwrap_or(0.0))
                    }
                }
                BinaryOp::Div => {
                    let denom = rv.as_f64().unwrap_or(0.0);
                    if denom.abs() < f64::EPSILON {
                        SignalValue::F64(0.0)
                    } else {
                        SignalValue::F64(lv.as_f64().unwrap_or(0.0) / denom)
                    }
                }
                BinaryOp::Eq => SignalValue::Bool(signal_eq(&lv, &rv)),
                BinaryOp::Ne => SignalValue::Bool(!signal_eq(&lv, &rv)),
                BinaryOp::Lt => SignalValue::Bool(lv.as_f64().unwrap_or(0.0) < rv.as_f64().unwrap_or(0.0)),
                BinaryOp::Le => SignalValue::Bool(lv.as_f64().unwrap_or(0.0) <= rv.as_f64().unwrap_or(0.0)),
                BinaryOp::Gt => SignalValue::Bool(lv.as_f64().unwrap_or(0.0) > rv.as_f64().unwrap_or(0.0)),
                BinaryOp::Ge => SignalValue::Bool(lv.as_f64().unwrap_or(0.0) >= rv.as_f64().unwrap_or(0.0)),
                BinaryOp::And => SignalValue::Bool(lv.is_truthy() && rv.is_truthy()),
                BinaryOp::Or => SignalValue::Bool(lv.is_truthy() || rv.is_truthy()),
            }
        }
        ExprKind::Not(inner) => SignalValue::Bool(!eval_signal_expr(inner, values, locals).is_truthy()),
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            if eval_signal_expr(cond, values, locals).is_truthy() {
                eval_signal_expr(then_expr, values, locals)
            } else {
                eval_signal_expr(else_expr, values, locals)
            }
        }
    }
}

fn format_money_us(amt: f64, sym: &str) -> String {
    let neg = amt.is_sign_negative() && amt != 0.0;
    let abs_str = format!("{:.2}", amt.abs());
    let (int_part, frac_part) = abs_str.split_once('.').unwrap_or((&abs_str, "00"));
    let mut grouped = String::with_capacity(int_part.len() + int_part.len() / 3);
    for (i, ch) in int_part.chars().enumerate() {
        let rem = int_part.len() - i;
        if i > 0 && rem % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    if neg {
        format!("{sym}-{grouped}.{frac_part}")
    } else {
        format!("{sym}{grouped}.{frac_part}")
    }
}

fn format_iso_date(raw: &str, fmt: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if !trimmed.contains('-') {
        if let Ok(ms) = trimmed.parse::<f64>() {
            if ms.is_finite() {
                let secs = (ms / 1000.0).floor() as i64;
                let days = secs.div_euclid(86_400);
                let rem = secs.rem_euclid(86_400);
                let hh = rem / 3600;
                let min = (rem % 3600) / 60;
                let ss = rem % 60;
                // Howard Hinnant civil-from-days algorithm (UTC)
                let z = days + 719_468;
                let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
                let doe = (z - era * 146_097) as u64;
                let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
                let y = yoe as i64 + era * 400;
                let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
                let mp = (5 * doy + 2) / 153;
                let dd = doy - (153 * mp + 2) / 5 + 1;
                let mm = if mp < 10 { mp + 3 } else { mp - 9 };
                let yyyy = y + if mm <= 2 { 1 } else { 0 };
                return fmt
                    .replace("YYYY", &format!("{yyyy:04}"))
                    .replace("MM", &format!("{mm:02}"))
                    .replace("DD", &format!("{dd:02}"))
                    .replace("HH", &format!("{hh:02}"))
                    .replace("mm", &format!("{min:02}"))
                    .replace("ss", &format!("{ss:02}"));
            }
        }
    }
    let (date_part, time_part) = trimmed
        .split_once('T')
        .or_else(|| trimmed.split_once(' '))
        .unwrap_or((trimmed, ""));
    let d: Vec<&str> = date_part.split('-').collect();
    if d.len() < 3 {
        return trimmed.to_string();
    }
    let yyyy = d[0];
    let mm = d[1];
    let dd = d[2].get(..2).unwrap_or(d[2]);
    let clean_time = time_part
        .trim_end_matches('Z')
        .split('.')
        .next()
        .unwrap_or("");
    let t: Vec<&str> = clean_time.split(':').collect();
    let hh = t.first().copied().unwrap_or("00");
    let min = t.get(1).copied().unwrap_or("00");
    let ss = t.get(2).and_then(|s| s.get(..2)).unwrap_or("00");
    fmt.replace("YYYY", yyyy)
        .replace("MM", mm)
        .replace("DD", dd)
        .replace("HH", hh)
        .replace("mm", min)
        .replace("ss", ss)
}

fn signal_eq(a: &SignalValue, b: &SignalValue) -> bool {
    if a == b {
        return true;
    }
    if let (Some(fa), Some(fb)) = (a.as_f64(), b.as_f64()) {
        if matches!(a, SignalValue::I32(_) | SignalValue::F64(_))
            && matches!(b, SignalValue::I32(_) | SignalValue::F64(_))
        {
            return (fa - fb).abs() < f64::EPSILON;
        }
    }
    false
}
