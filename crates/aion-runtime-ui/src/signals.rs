use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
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
    computed_deps: BTreeMap<NodeId, BTreeSet<NodeId>>,
    reverse_computed_deps: BTreeMap<NodeId, BTreeSet<NodeId>>,
    computed_topo: Vec<NodeId>,
    computed_topo_rank: BTreeMap<NodeId, usize>,
    has_computed_cycle: bool,
    active_computed: Option<BTreeSet<NodeId>>,
    stale_computed: BTreeSet<NodeId>,
    subscribers: BTreeMap<NodeId, BTreeSet<NodeId>>,
    dirty_nodes: BTreeSet<NodeId>,
    now_ms: Option<f64>,
    loaded_modules: BTreeSet<String>,
    module_signal_owners: BTreeMap<String, Vec<NodeId>>,
}

impl SignalStore {
    pub fn from_program(program: &Program) -> Self {
        Self::from_program_with_now(program, None)
    }

    pub fn from_program_with_now(program: &Program, now_ms: Option<f64>) -> Self {
        let mut store = Self::default();
        store.now_ms = now_ms;

        for node in &program.nodes {
            match &node.kind {
                NodeKind::Signal(sig) => {
                    let initial = eval_signal_expr_with_now(
                        &sig.init,
                        &store.values,
                        &BTreeMap::new(),
                        store.now_ms,
                    );
                    store.values.insert(node.id.clone(), initial);
                    store.subscribers.entry(node.id.clone()).or_default();
                }
                NodeKind::Computed(comp) => {
                    let mut deps = BTreeSet::new();
                    collect_expr_signal_refs(&comp.expr, &mut deps);
                    deps.remove(&node.id);
                    for dep in &deps {
                        store
                            .reverse_computed_deps
                            .entry(dep.clone())
                            .or_default()
                            .insert(node.id.clone());
                    }
                    store.computed_deps.insert(node.id.clone(), deps);
                    store.computed_exprs.insert(node.id.clone(), comp.expr.clone());
                    store.values.insert(node.id.clone(), SignalValue::Null);
                    store.subscribers.entry(node.id.clone()).or_default();
                }
                _ => {}
            }
        }

        store.build_topological_order();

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

    /// Returns `true` if deferred module `module_name` is currently merged into this store.
    pub fn is_module_loaded(&self, module_name: &str) -> bool {
        self.loaded_modules.contains(module_name)
    }

    /// Returns the set of currently loaded deferred module names.
    pub fn loaded_modules(&self) -> &BTreeSet<String> {
        &self.loaded_modules
    }

    /// Incrementally merges `#S_*`, `#C_*`, and UI subscriptions from a deferred module chunk
    /// without disturbing existing `core` signal values. Rebuilds the `#C_*` topological graph
    /// and evaluates newly added computed signals.
    pub fn merge_module_nodes(
        &mut self,
        module_name: &str,
        nodes: &[aion_ast::FlatNode],
    ) -> Vec<NodeId> {
        let mut added: Vec<NodeId> = Vec::new();
        for node in nodes {
            match &node.kind {
                NodeKind::Signal(sig) => {
                    if !self.values.contains_key(&node.id) {
                        let initial = eval_signal_expr_with_now(
                            &sig.init,
                            &self.values,
                            &BTreeMap::new(),
                            self.now_ms,
                        );
                        self.values.insert(node.id.clone(), initial);
                        self.subscribers.entry(node.id.clone()).or_default();
                        added.push(node.id.clone());
                    }
                }
                NodeKind::Computed(comp) => {
                    let mut deps = BTreeSet::new();
                    collect_expr_signal_refs(&comp.expr, &mut deps);
                    deps.remove(&node.id);
                    for dep in &deps {
                        self.reverse_computed_deps
                            .entry(dep.clone())
                            .or_default()
                            .insert(node.id.clone());
                    }
                    self.computed_deps.insert(node.id.clone(), deps);
                    self.computed_exprs.insert(node.id.clone(), comp.expr.clone());
                    self.values.insert(node.id.clone(), SignalValue::Null);
                    self.subscribers.entry(node.id.clone()).or_default();
                    self.stale_computed.insert(node.id.clone());
                    added.push(node.id.clone());
                }
                _ => {}
            }
        }

        for node in nodes {
            if let NodeKind::Ui(ui) = &node.kind {
                if let UiBody::Text { interpolations, .. } = &ui.body {
                    for sig_id in interpolations {
                        self.subscribers
                            .entry(sig_id.clone())
                            .or_default()
                            .insert(node.id.clone());
                    }
                }
                for arg in ui.all_arg_values() {
                    if let UiArg::NodeRef(sig_id) = arg {
                        if self.values.contains_key(sig_id) {
                            self.subscribers
                                .entry(sig_id.clone())
                                .or_default()
                                .insert(node.id.clone());
                        }
                    }
                }
            }
        }

        self.loaded_modules.insert(module_name.to_string());
        self.module_signal_owners
            .entry(module_name.to_string())
            .or_default()
            .extend(added.iter().cloned());

        self.build_topological_order();
        let _ = self.recompute_all();
        added
    }

    /// Purges all `#S_*`, `#C_*`, computed dependencies, and UI subscriptions belonging to
    /// deferred module `module_name`, leaving `core` signals intact.
    pub fn unload_module(&mut self, module_name: &str) -> Vec<NodeId> {
        self.loaded_modules.remove(module_name);
        let Some(owned_ids) = self.module_signal_owners.remove(module_name) else {
            return Vec::new();
        };
        let owned_set: BTreeSet<NodeId> = owned_ids.iter().cloned().collect();

        for id in &owned_ids {
            self.values.remove(id);
            self.computed_exprs.remove(id);
            if let Some(deps) = self.computed_deps.remove(id) {
                for dep in deps {
                    if let Some(rev) = self.reverse_computed_deps.get_mut(&dep) {
                        rev.remove(id);
                    }
                }
            }
            self.reverse_computed_deps.remove(id);
            self.stale_computed.remove(id);
            self.subscribers.remove(id);
            self.dirty_nodes.remove(id);
            if let Some(active) = &mut self.active_computed {
                active.remove(id);
            }
        }

        // Remove any lingering reverse deps pointing to unloaded computed IDs
        for rev in self.reverse_computed_deps.values_mut() {
            rev.retain(|cid| !owned_set.contains(cid));
        }

        self.build_topological_order();
        owned_ids
    }

    /// Purges all currently loaded deferred modules in one atomic operation.
    pub fn unload_all_modules(&mut self) -> Vec<NodeId> {
        let names: Vec<String> = self.loaded_modules.iter().cloned().collect();
        let mut removed = Vec::new();
        for name in names {
            removed.extend(self.unload_module(&name));
        }
        removed
    }

    /// Returns the injected deterministic clock timestamp in unix ms, if set.
    pub fn now_ms(&self) -> Option<f64> {
        self.now_ms
    }

    /// Sets the deterministic clock timestamp in unix ms (used by `NOW()`) and recomputes derived signals.
    pub fn set_now_ms(&mut self, now_ms: Option<f64>) {
        self.now_ms = now_ms;
        let _ = self.recompute_all();
    }

    /// Evaluates an expression against current `#S` and `#C` signal values plus local bindings.
    pub fn eval_expr(
        &self,
        expr: &Expr,
        locals: &BTreeMap<String, SignalValue>,
    ) -> SignalValue {
        eval_signal_expr_with_now(expr, &self.values, locals, self.now_ms)
    }

    /// Updates `signal_id`, recomputes only dependent active `#C` computed signals, and marks
    /// only subscribed `#N` nodes as dirty.
    pub fn set(
        &mut self,
        signal_id: &NodeId,
        value: SignalValue,
    ) -> Result<Vec<NodeId>, UiError> {
        let (dirtied, _) = self.set_with_delta(signal_id, value)?;
        Ok(dirtied)
    }

    /// Updates `signal_id` and returns `(dirtied_ui_nodes, changed_signal_ids)` for delta sync
    /// across the JS↔WASM bridge without serializing untouched signals.
    pub fn set_with_delta(
        &mut self,
        signal_id: &NodeId,
        value: SignalValue,
    ) -> Result<(Vec<NodeId>, Vec<NodeId>), UiError> {
        if self.computed_exprs.contains_key(signal_id) {
            return Err(UiError::Bridge(format!(
                "cannot assign to read-only computed signal `{signal_id}`"
            )));
        }
        let Some(slot) = self.values.get_mut(signal_id) else {
            return Err(UiError::UnknownSignal(signal_id.clone()));
        };
        if *slot == value {
            return Ok((Vec::new(), Vec::new()));
        }
        *slot = value;

        let mut dirtied = Vec::new();
        let mut changed_signals = vec![signal_id.clone()];
        if let Some(subs) = self.subscribers.get(signal_id) {
            for ui_id in subs {
                self.dirty_nodes.insert(ui_id.clone());
                dirtied.push(ui_id.clone());
            }
        }

        let (computed_dirtied, computed_changed) = self.recompute_dependents(signal_id);
        for ui_id in computed_dirtied {
            if !dirtied.contains(&ui_id) {
                dirtied.push(ui_id);
            }
        }
        for cid in computed_changed {
            if !changed_signals.contains(&cid) {
                changed_signals.push(cid);
            }
        }

        Ok((dirtied, changed_signals))
    }

    /// Applies a batch of `#S_*` mutations atomically and recomputes dependent active `#C_*`
    /// signals in a single topological pass, returning `(dirtied_ui_nodes, changed_computed_ids)`.
    /// Unlike `set_with_delta`, `changed_computed_ids` omits source `#S_*` signals so callers
    /// that already hold the source values (e.g. JS↔WASM bridge) avoid re-serializing large lists.
    pub fn set_batch_with_computed_delta(
        &mut self,
        updates: Vec<(NodeId, SignalValue)>,
    ) -> Result<(Vec<NodeId>, Vec<NodeId>), UiError> {
        let mut dirtied_set = BTreeSet::new();
        let mut dirtied = Vec::new();
        let mut changed_roots = BTreeSet::new();

        for (signal_id, value) in updates {
            if self.computed_exprs.contains_key(&signal_id) {
                return Err(UiError::Bridge(format!(
                    "cannot assign to read-only computed signal `{signal_id}`"
                )));
            }
            let Some(slot) = self.values.get_mut(&signal_id) else {
                return Err(UiError::UnknownSignal(signal_id));
            };
            if *slot == value {
                continue;
            }
            *slot = value;
            changed_roots.insert(signal_id.clone());
            if let Some(subs) = self.subscribers.get(&signal_id) {
                for ui_id in subs {
                    self.dirty_nodes.insert(ui_id.clone());
                    if dirtied_set.insert(ui_id.clone()) {
                        dirtied.push(ui_id.clone());
                    }
                }
            }
        }

        if changed_roots.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }

        let (computed_dirtied, computed_changed) =
            self.recompute_dependents_for_roots(&changed_roots);
        for ui_id in computed_dirtied {
            if dirtied_set.insert(ui_id.clone()) {
                dirtied.push(ui_id);
            }
        }

        Ok((dirtied, computed_changed))
    }

    /// Sets the active `#C_*` computed signals for the currently visible screen(s).
    /// Inactive `#C_*` signals are marked stale on source mutations and only evaluated when
    /// they become active again, returning the list of `#C_*` IDs whose values changed.
    pub fn set_active_computed(&mut self, active: Option<BTreeSet<NodeId>>) -> Vec<NodeId> {
        self.active_computed = active.map(|set| self.expand_computed_closure(&set));
        if self.stale_computed.is_empty() {
            return Vec::new();
        }
        let to_eval: BTreeSet<NodeId> = match &self.active_computed {
            Some(act) => self
                .stale_computed
                .iter()
                .filter(|cid| act.contains(*cid))
                .cloned()
                .collect(),
            None => self.stale_computed.clone(),
        };
        if to_eval.is_empty() {
            return Vec::new();
        }
        for cid in &to_eval {
            self.stale_computed.remove(cid);
        }
        let (_, changed) = self.recompute_subset(&to_eval, None);
        changed
    }

    /// Returns the number of currently deferred (stale) computed signals.
    pub fn stale_computed_count(&self) -> usize {
        self.stale_computed.len()
    }

    fn build_topological_order(&mut self) {
        self.computed_topo.clear();
        self.computed_topo_rank.clear();
        self.has_computed_cycle = false;
        if self.computed_exprs.is_empty() {
            return;
        }

        let mut in_degree: BTreeMap<NodeId, usize> = BTreeMap::new();
        for (cid, deps) in &self.computed_deps {
            let deg = deps
                .iter()
                .filter(|d| self.computed_exprs.contains_key(*d))
                .count();
            in_degree.insert(cid.clone(), deg);
        }

        let mut queue: VecDeque<NodeId> = in_degree
            .iter()
            .filter_map(|(cid, &deg)| if deg == 0 { Some(cid.clone()) } else { None })
            .collect();

        while let Some(cur) = queue.pop_front() {
            let rank = self.computed_topo.len();
            self.computed_topo_rank.insert(cur.clone(), rank);
            self.computed_topo.push(cur.clone());

            if let Some(dependents) = self.reverse_computed_deps.get(&cur) {
                for dep in dependents {
                    if let Some(deg) = in_degree.get_mut(dep) {
                        *deg = deg.saturating_sub(1);
                        if *deg == 0 {
                            queue.push_back(dep.clone());
                        }
                    }
                }
            }
        }

        if self.computed_topo.len() < self.computed_exprs.len() {
            self.has_computed_cycle = true;
            for cid in self.computed_exprs.keys() {
                if !self.computed_topo_rank.contains_key(cid) {
                    let rank = self.computed_topo.len();
                    self.computed_topo_rank.insert(cid.clone(), rank);
                    self.computed_topo.push(cid.clone());
                }
            }
        }
    }

    fn expand_computed_closure(&self, roots: &BTreeSet<NodeId>) -> BTreeSet<NodeId> {
        let mut closure = BTreeSet::new();
        let mut stack: Vec<NodeId> = roots.iter().cloned().collect();
        while let Some(id) = stack.pop() {
            if !closure.insert(id.clone()) {
                continue;
            }
            if let Some(deps) = self.computed_deps.get(&id) {
                for dep in deps {
                    if self.computed_exprs.contains_key(dep) && !closure.contains(dep) {
                        stack.push(dep.clone());
                    }
                }
            }
        }
        closure
    }

    fn collect_transitive_dependents_from_roots(&self, roots: &BTreeSet<NodeId>) -> BTreeSet<NodeId> {
        let mut out = BTreeSet::new();
        let mut stack: Vec<NodeId> = roots.iter().cloned().collect();
        while let Some(cur) = stack.pop() {
            if let Some(nexts) = self.reverse_computed_deps.get(&cur) {
                for nxt in nexts {
                    if out.insert(nxt.clone()) {
                        stack.push(nxt.clone());
                    }
                }
            }
        }
        out
    }

    fn recompute_dependents(&mut self, changed_root: &NodeId) -> (Vec<NodeId>, Vec<NodeId>) {
        let mut roots = BTreeSet::new();
        roots.insert(changed_root.clone());
        self.recompute_dependents_for_roots(&roots)
    }

    fn recompute_dependents_for_roots(
        &mut self,
        changed_roots: &BTreeSet<NodeId>,
    ) -> (Vec<NodeId>, Vec<NodeId>) {
        if self.computed_exprs.is_empty() || changed_roots.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let dependents = self.collect_transitive_dependents_from_roots(changed_roots);
        if dependents.is_empty() {
            return (Vec::new(), Vec::new());
        }
        if let Some(active) = &self.active_computed {
            let mut to_eval = BTreeSet::new();
            for cid in dependents {
                if active.contains(&cid) {
                    to_eval.insert(cid);
                } else {
                    self.stale_computed.insert(cid);
                }
            }
            self.recompute_subset(&to_eval, Some(changed_roots))
        } else {
            self.recompute_subset(&dependents, Some(changed_roots))
        }
    }

    fn recompute_all(&mut self) -> Vec<NodeId> {
        let all: BTreeSet<NodeId> = self.computed_exprs.keys().cloned().collect();
        self.stale_computed.clear();
        let (dirtied, _) = self.recompute_subset(&all, None);
        dirtied
    }

    fn recompute_subset(
        &mut self,
        subset: &BTreeSet<NodeId>,
        changed_roots: Option<&BTreeSet<NodeId>>,
    ) -> (Vec<NodeId>, Vec<NodeId>) {
        if subset.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let mut dirtied_set = BTreeSet::new();
        let mut dirtied = Vec::new();
        let mut changed_set = BTreeSet::new();
        let mut changed_signals = Vec::new();
        let empty = BTreeMap::new();

        let mut ordered_keys: Vec<NodeId> = subset.iter().cloned().collect();
        ordered_keys.sort_by_key(|id| {
            self.computed_topo_rank
                .get(id)
                .copied()
                .unwrap_or(usize::MAX)
        });

        // Fast single-pass topological evaluation with dynamic unchanged-branch pruning
        // whenever the `#C` graph is a DAG (guaranteed for all valid `aion_check` programs).
        if !self.has_computed_cycle {
            let mut actually_changed: Option<BTreeSet<NodeId>> = changed_roots.cloned();
            for cid in &ordered_keys {
                if let Some(ref changed_upstream) = actually_changed {
                    let should_run = self
                        .computed_deps
                        .get(cid)
                        .map(|deps| deps.iter().any(|d| changed_upstream.contains(d)))
                        .unwrap_or(true);
                    if !should_run {
                        continue;
                    }
                }
                let Some(expr) = self.computed_exprs.get(cid) else {
                    continue;
                };
                let next_val =
                    eval_signal_expr_cow_with_now(expr, &self.values, &empty, self.now_ms)
                        .into_owned();
                let is_diff = self.values.get(cid) != Some(&next_val);
                if is_diff {
                    self.values.insert(cid.clone(), next_val);
                    if let Some(ref mut changed_upstream) = actually_changed {
                        changed_upstream.insert(cid.clone());
                    }
                    if changed_set.insert(cid.clone()) {
                        changed_signals.push(cid.clone());
                    }
                    if let Some(subs) = self.subscribers.get(cid) {
                        for ui_id in subs {
                            self.dirty_nodes.insert(ui_id.clone());
                            if dirtied_set.insert(ui_id.clone()) {
                                dirtied.push(ui_id.clone());
                            }
                        }
                    }
                }
            }
            return (dirtied, changed_signals);
        }

        let max_passes = ordered_keys.len() + 1;
        for _ in 0..max_passes {
            let mut changed_any = false;
            for cid in &ordered_keys {
                let Some(expr) = self.computed_exprs.get(cid) else {
                    continue;
                };
                let next_val =
                    eval_signal_expr_cow_with_now(expr, &self.values, &empty, self.now_ms)
                        .into_owned();
                let prev = self.values.get(cid);
                if prev != Some(&next_val) {
                    self.values.insert(cid.clone(), next_val);
                    changed_any = true;
                    if changed_set.insert(cid.clone()) {
                        changed_signals.push(cid.clone());
                    }
                    if let Some(subs) = self.subscribers.get(cid) {
                        for ui_id in subs {
                            self.dirty_nodes.insert(ui_id.clone());
                            if dirtied_set.insert(ui_id.clone()) {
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
        (dirtied, changed_signals)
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
                let raw_expr = &after[..close];
                if let Some(resolved) = self.eval_template_interpolation(raw_expr.trim(), locals) {
                    out.push_str(&resolved);
                } else {
                    out.push('{');
                    out.push_str(raw_expr);
                    out.push('}');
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

    fn eval_template_interpolation(
        &self,
        expr: &str,
        locals: &BTreeMap<String, SignalValue>,
    ) -> Option<String> {
        // Pure function call in template, e.g. `FMT_MONEY(item.total ?? 0.0, "$")` or `ROUND(item.pct ?? 0.0, 1)`.
        if let Some(lp) = expr.find('(') {
            if expr.ends_with(')') {
                let fn_name = expr[..lp].trim();
                let args_str = &expr[lp + 1..expr.len() - 1];
                if !fn_name.is_empty()
                    && fn_name
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c == '_')
                {
                    let args = split_template_args(args_str);
                    let eval_arg = |idx: usize| -> SignalValue {
                        args.get(idx)
                            .and_then(|a| self.eval_template_val(a.trim(), locals))
                            .unwrap_or(SignalValue::Null)
                    };
                    match fn_name {
                        "FMT_MONEY" => {
                            let amt = eval_arg(0).as_f64().unwrap_or(0.0);
                            let sym = match eval_arg(1) {
                                SignalValue::Null => "$".to_string(),
                                v => v.to_string(),
                            };
                            return Some(format_money_us(amt, &sym));
                        }
                        "FMT_TIME" => {
                            let total = eval_arg(0).as_f64().unwrap_or(0.0).max(0.0) as i64;
                            let h = total / 3600;
                            let m = (total % 3600) / 60;
                            let s = total % 60;
                            return Some(if h > 0 {
                                format!("{h:02}:{m:02}:{s:02}")
                            } else {
                                format!("{m:02}:{s:02}")
                            });
                        }
                        "FMT_DATE" => {
                            let raw = match eval_arg(0) {
                                SignalValue::Null => String::new(),
                                v => v.to_string(),
                            };
                            let fmt = match eval_arg(1) {
                                SignalValue::Null => "YYYY-MM-DD HH:mm".to_string(),
                                v => v.to_string(),
                            };
                            return Some(format_iso_date(&raw, &fmt));
                        }
                        "ROUND" => {
                            let n = eval_arg(0).as_f64().unwrap_or(0.0);
                            let dec = eval_arg(1).as_f64().unwrap_or(0.0).max(0.0) as i32;
                            let factor = 10_f64.powi(dec);
                            let rounded = (n * factor).round() / factor;
                            return Some(SignalValue::F64(rounded).to_string());
                        }
                        "ABS" => {
                            let n = eval_arg(0).as_f64().unwrap_or(0.0).abs();
                            return Some(SignalValue::F64(n).to_string());
                        }
                        "FLOOR" => {
                            let n = eval_arg(0).as_f64().unwrap_or(0.0).floor() as i64;
                            return Some(n.to_string());
                        }
                        "CEIL" => {
                            let n = eval_arg(0).as_f64().unwrap_or(0.0).ceil() as i64;
                            return Some(n.to_string());
                        }
                        "UPPER" => return Some(eval_arg(0).to_string().to_uppercase()),
                        "LOWER" => return Some(eval_arg(0).to_string().to_lowercase()),
                        "TRIM" => return Some(eval_arg(0).to_string().trim().to_string()),
                        "TO_STR" => {
                            return Some(match eval_arg(0) {
                                SignalValue::Null => String::new(),
                                v => v.to_string(),
                            });
                        }
                        "JSON_STRINGIFY" => {
                            return Some(signal_to_json_string(&eval_arg(0)));
                        }
                        _ => {}
                    }
                }
            }
        }

        self.eval_template_val(expr, locals).map(|v| match v {
            SignalValue::Null => String::new(),
            other => other.to_string(),
        })
    }

    fn eval_template_val(
        &self,
        expr: &str,
        locals: &BTreeMap<String, SignalValue>,
    ) -> Option<SignalValue> {
        if let Some((lhs, rhs)) = expr.split_once("??") {
            let lhs_val = self.eval_template_val(lhs.trim(), locals);
            match lhs_val {
                Some(SignalValue::Null) | None => {
                    return self.eval_template_val(rhs.trim(), locals);
                }
                Some(v) => return Some(v),
            }
        }

        // Literal string `"..."` or `'...'`
        if (expr.starts_with('"') && expr.ends_with('"') && expr.len() >= 2)
            || (expr.starts_with('\'') && expr.ends_with('\'') && expr.len() >= 2)
        {
            return Some(SignalValue::Str(expr[1..expr.len() - 1].to_string()));
        }
        if expr == "true" {
            return Some(SignalValue::Bool(true));
        }
        if expr == "false" {
            return Some(SignalValue::Bool(false));
        }
        if expr == "null" {
            return Some(SignalValue::Null);
        }
        if let Ok(i) = expr.parse::<i32>() {
            return Some(SignalValue::I32(i));
        }
        if let Ok(f) = expr.parse::<f64>() {
            return Some(SignalValue::F64(f));
        }

        if let Some((sig_str, path)) = expr.split_once('.') {
            let root_val = if sig_str.starts_with('#') {
                self.values.get(&NodeId::new(sig_str))
            } else {
                locals.get(sig_str)
            };
            if let Some(mut cur) = root_val {
                for part in path.split('.') {
                    if let SignalValue::Map(map) = cur {
                        if let Some(next) = map.get(part) {
                            cur = next;
                        } else {
                            // Proto3 omits default/zero fields; resolve missing field on an existing object to Null (-> "").
                            return Some(SignalValue::Null);
                        }
                    } else {
                        return Some(SignalValue::Null);
                    }
                }
                return Some(cur.clone());
            }
            return None;
        }

        if expr.starts_with('#') {
            self.values.get(&NodeId::new(expr)).cloned()
        } else {
            locals.get(expr).cloned()
        }
    }
}

fn split_template_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quote: Option<char> = None;
    let mut depth = 0usize;
    for ch in s.chars() {
        if let Some(q) = in_quote {
            cur.push(ch);
            if ch == q {
                in_quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => {
                in_quote = Some(ch);
                cur.push(ch);
            }
            '(' => {
                depth += 1;
                cur.push(ch);
            }
            ')' => {
                depth = depth.saturating_sub(1);
                cur.push(ch);
            }
            ',' if depth == 0 => {
                out.push(cur.trim().to_string());
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

fn collect_expr_signal_refs(expr: &Expr, out: &mut BTreeSet<NodeId>) {
    match &expr.kind {
        ExprKind::NodeRef(id) => {
            let s = id.as_str();
            if (s.starts_with("#S") || s.starts_with("#C"))
                && !s.starts_with("#CFG")
                && !s.starts_with("#CMP")
            {
                out.insert(id.clone());
            }
        }
        ExprKind::Member { object, .. } | ExprKind::Not(object) => {
            collect_expr_signal_refs(object, out);
        }
        ExprKind::Call { callee, args } => {
            collect_expr_signal_refs(callee, out);
            for a in args {
                collect_expr_signal_refs(a, out);
            }
        }
        ExprKind::Object(pairs) => {
            for (_, v) in pairs {
                collect_expr_signal_refs(v, out);
            }
        }
        ExprKind::List(items) => {
            for it in items {
                collect_expr_signal_refs(it, out);
            }
        }
        ExprKind::Binary { left, right, .. } => {
            collect_expr_signal_refs(left, out);
            collect_expr_signal_refs(right, out);
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            collect_expr_signal_refs(cond, out);
            collect_expr_signal_refs(then_expr, out);
            collect_expr_signal_refs(else_expr, out);
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Bool(_)
        | ExprKind::Null
        | ExprKind::Ident(_) => {}
    }
}

pub fn eval_signal_expr(
    expr: &Expr,
    values: &BTreeMap<NodeId, SignalValue>,
    locals: &BTreeMap<String, SignalValue>,
) -> SignalValue {
    eval_signal_expr_cow_with_now(expr, values, locals, None).into_owned()
}

pub fn eval_signal_expr_with_now(
    expr: &Expr,
    values: &BTreeMap<NodeId, SignalValue>,
    locals: &BTreeMap<String, SignalValue>,
    now_ms: Option<f64>,
) -> SignalValue {
    eval_signal_expr_cow_with_now(expr, values, locals, now_ms).into_owned()
}

struct BorrowedArgs<'b, 'a>(&'b [Cow<'a, SignalValue>]);

impl<'b, 'a> BorrowedArgs<'b, 'a> {
    #[inline]
    fn first(&self) -> Option<&'b SignalValue> {
        self.0.first().map(Cow::as_ref)
    }

    #[inline]
    fn get(&self, idx: usize) -> Option<&'b SignalValue> {
        self.0.get(idx).map(Cow::as_ref)
    }
}

#[inline]
fn contains_case_insensitive_str(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let h = haystack.as_bytes();
        let n = needle_lower.as_bytes();
        if n.len() > h.len() {
            return false;
        }
        return h
            .windows(n.len())
            .any(|w| w.iter().zip(n.iter()).all(|(a, b)| a.to_ascii_lowercase() == *b));
    }
    haystack.to_lowercase().contains(needle_lower)
}

#[inline]
fn signal_value_contains_query(val: &SignalValue, query_lower: &str) -> bool {
    match val {
        SignalValue::Str(s) => contains_case_insensitive_str(s, query_lower),
        SignalValue::Null => false,
        other => contains_case_insensitive_str(&other.to_string(), query_lower),
    }
}

pub fn eval_signal_expr_cow<'a>(
    expr: &Expr,
    values: &'a BTreeMap<NodeId, SignalValue>,
    locals: &'a BTreeMap<String, SignalValue>,
) -> Cow<'a, SignalValue> {
    eval_signal_expr_cow_with_now(expr, values, locals, None)
}

pub fn eval_signal_expr_cow_with_now<'a>(
    expr: &Expr,
    values: &'a BTreeMap<NodeId, SignalValue>,
    locals: &'a BTreeMap<String, SignalValue>,
    now_ms: Option<f64>,
) -> Cow<'a, SignalValue> {
    match &expr.kind {
        ExprKind::Int(n) => {
            if let Ok(i) = i32::try_from(*n) {
                Cow::Owned(SignalValue::I32(i))
            } else {
                Cow::Owned(SignalValue::F64(*n as f64))
            }
        }
        ExprKind::Float(f) => Cow::Owned(SignalValue::F64(*f)),
        ExprKind::Str(s) => Cow::Owned(SignalValue::Str(s.clone())),
        ExprKind::Bool(b) => Cow::Owned(SignalValue::Bool(*b)),
        ExprKind::Null => Cow::Owned(SignalValue::Null),
        ExprKind::NodeRef(id) => values
            .get(id)
            .map(Cow::Borrowed)
            .unwrap_or(Cow::Owned(SignalValue::Null)),
        ExprKind::Ident(name) => locals
            .get(name)
            .map(Cow::Borrowed)
            .unwrap_or(Cow::Owned(SignalValue::Null)),
        ExprKind::List(items) => Cow::Owned(SignalValue::List(
            items
                .iter()
                .map(|i| eval_signal_expr_cow_with_now(i, values, locals, now_ms).into_owned())
                .collect(),
        )),
        ExprKind::Object(entries) => {
            let mut m = BTreeMap::new();
            for (k, v) in entries {
                m.insert(
                    k.clone(),
                    eval_signal_expr_cow_with_now(v, values, locals, now_ms).into_owned(),
                );
            }
            Cow::Owned(SignalValue::Map(m))
        }
        ExprKind::Member { object, field } => {
            if let ExprKind::NodeRef(id) = &object.kind {
                if id.prefix() == Some(aion_ast::NodePrefix::Enum) {
                    return Cow::Owned(SignalValue::Str(field.clone()));
                }
            }
            match eval_signal_expr_cow_with_now(object, values, locals, now_ms) {
                Cow::Borrowed(SignalValue::Map(m)) => m
                    .get(field)
                    .map(Cow::Borrowed)
                    .unwrap_or(Cow::Owned(SignalValue::Null)),
                Cow::Owned(SignalValue::Map(mut m)) => {
                    Cow::Owned(m.remove(field).unwrap_or(SignalValue::Null))
                }
                _ => Cow::Owned(SignalValue::Null),
            }
        }
        ExprKind::Call { callee, args } => {
            if let ExprKind::Ident(fname) = &callee.kind {
                let cow_args: Vec<Cow<'a, SignalValue>> = args
                    .iter()
                    .map(|a| eval_signal_expr_cow_with_now(a, values, locals, now_ms))
                    .collect();
                if fname == "FILTER_CONTAINS" {
                    let query = cow_args
                        .get(2)
                        .map(|v| v.to_string().trim().to_lowercase())
                        .unwrap_or_default();
                    if query.is_empty()
                        && matches!(cow_args.first().map(Cow::as_ref), Some(SignalValue::List(_)))
                    {
                        return cow_args.into_iter().next().unwrap();
                    }
                    let field = cow_args
                        .get(1)
                        .map(|v| match v.as_ref() {
                            SignalValue::Str(s) => s.clone(),
                            other => other.to_string(),
                        })
                        .unwrap_or_default();
                    if let Some(SignalValue::List(items)) = cow_args.first().map(Cow::as_ref) {
                        let out = items
                            .iter()
                            .filter(|item| match item {
                                SignalValue::Map(m) => m
                                    .get(&field)
                                    .map(|v| signal_value_contains_query(v, &query))
                                    .unwrap_or(false),
                                other => signal_value_contains_query(other, &query),
                            })
                            .cloned()
                            .collect();
                        return Cow::Owned(SignalValue::List(out));
                    }
                    return Cow::Owned(SignalValue::List(Vec::new()));
                }
                let eval_args = BorrowedArgs(&cow_args);
                return Cow::Owned(eval_stdlib_call_owned(fname.as_str(), &eval_args, now_ms));
            }
            Cow::Owned(SignalValue::Null)
        }
        ExprKind::Binary { op, left, right } => {
            if matches!(op, BinaryOp::Coalesce) {
                let lv = eval_signal_expr_cow_with_now(left, values, locals, now_ms);
                return if matches!(lv.as_ref(), SignalValue::Null) {
                    eval_signal_expr_cow_with_now(right, values, locals, now_ms)
                } else {
                    lv
                };
            }
            if matches!(op, BinaryOp::And) {
                let lv = eval_signal_expr_cow_with_now(left, values, locals, now_ms);
                if !lv.is_truthy() {
                    return Cow::Owned(SignalValue::Bool(false));
                }
                let rv = eval_signal_expr_cow_with_now(right, values, locals, now_ms);
                return Cow::Owned(SignalValue::Bool(rv.is_truthy()));
            }
            if matches!(op, BinaryOp::Or) {
                let lv = eval_signal_expr_cow_with_now(left, values, locals, now_ms);
                if lv.is_truthy() {
                    return Cow::Owned(SignalValue::Bool(true));
                }
                let rv = eval_signal_expr_cow_with_now(right, values, locals, now_ms);
                return Cow::Owned(SignalValue::Bool(rv.is_truthy()));
            }
            let lv = eval_signal_expr_cow_with_now(left, values, locals, now_ms);
            let rv = eval_signal_expr_cow_with_now(right, values, locals, now_ms);
            let res = match op {
                BinaryOp::Coalesce | BinaryOp::And | BinaryOp::Or => unreachable!(),
                BinaryOp::Add => {
                    if matches!(lv.as_ref(), SignalValue::Str(_))
                        || matches!(rv.as_ref(), SignalValue::Str(_))
                    {
                        SignalValue::Str(format!("{lv}{rv}"))
                    } else if let (SignalValue::I32(a), SignalValue::I32(b)) =
                        (lv.as_ref(), rv.as_ref())
                    {
                        SignalValue::I32(a.saturating_add(*b))
                    } else {
                        SignalValue::F64(lv.as_f64().unwrap_or(0.0) + rv.as_f64().unwrap_or(0.0))
                    }
                }
                BinaryOp::Sub => {
                    if let (SignalValue::I32(a), SignalValue::I32(b)) = (lv.as_ref(), rv.as_ref())
                    {
                        SignalValue::I32(a.saturating_sub(*b))
                    } else {
                        SignalValue::F64(lv.as_f64().unwrap_or(0.0) - rv.as_f64().unwrap_or(0.0))
                    }
                }
                BinaryOp::Mul => {
                    if let (SignalValue::I32(a), SignalValue::I32(b)) = (lv.as_ref(), rv.as_ref())
                    {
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
                BinaryOp::Mod => {
                    if let (SignalValue::I32(a), SignalValue::I32(b)) = (lv.as_ref(), rv.as_ref()) {
                        if *b == 0 {
                            SignalValue::I32(0)
                        } else {
                            SignalValue::I32(a.checked_rem(*b).unwrap_or(0))
                        }
                    } else {
                        let denom = rv.as_f64().unwrap_or(0.0);
                        if denom == 0.0 || !denom.is_finite() {
                            SignalValue::F64(0.0)
                        } else {
                            let rem = lv.as_f64().unwrap_or(0.0) % denom;
                            SignalValue::F64(if rem.is_finite() { rem } else { 0.0 })
                        }
                    }
                }
                BinaryOp::Eq => SignalValue::Bool(signal_eq(lv.as_ref(), rv.as_ref())),
                BinaryOp::Ne => SignalValue::Bool(!signal_eq(lv.as_ref(), rv.as_ref())),
                BinaryOp::Lt => SignalValue::Bool(match (lv.as_ref(), rv.as_ref()) {
                    (SignalValue::Str(a), SignalValue::Str(b)) => a < b,
                    _ => lv.as_f64().unwrap_or(0.0) < rv.as_f64().unwrap_or(0.0),
                }),
                BinaryOp::Le => SignalValue::Bool(match (lv.as_ref(), rv.as_ref()) {
                    (SignalValue::Str(a), SignalValue::Str(b)) => a <= b,
                    _ => lv.as_f64().unwrap_or(0.0) <= rv.as_f64().unwrap_or(0.0),
                }),
                BinaryOp::Gt => SignalValue::Bool(match (lv.as_ref(), rv.as_ref()) {
                    (SignalValue::Str(a), SignalValue::Str(b)) => a > b,
                    _ => lv.as_f64().unwrap_or(0.0) > rv.as_f64().unwrap_or(0.0),
                }),
                BinaryOp::Ge => SignalValue::Bool(match (lv.as_ref(), rv.as_ref()) {
                    (SignalValue::Str(a), SignalValue::Str(b)) => a >= b,
                    _ => lv.as_f64().unwrap_or(0.0) >= rv.as_f64().unwrap_or(0.0),
                }),
            };
            Cow::Owned(res)
        }
        ExprKind::Not(inner) => {
            Cow::Owned(SignalValue::Bool(!eval_signal_expr_cow_with_now(inner, values, locals, now_ms).is_truthy()))
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            if eval_signal_expr_cow_with_now(cond, values, locals, now_ms).is_truthy() {
                eval_signal_expr_cow_with_now(then_expr, values, locals, now_ms)
            } else {
                eval_signal_expr_cow_with_now(else_expr, values, locals, now_ms)
            }
        }
    }
}

fn eval_stdlib_call_owned(
    fname: &str,
    eval_args: &BorrowedArgs<'_, '_>,
    now_ms: Option<f64>,
) -> SignalValue {
    match fname {
                    "UID" => {
                        let id = UID_COUNTER.fetch_add(1, Ordering::Relaxed);
                        return SignalValue::Str(format!("id_{id}"));
                    }
                    "NOW" => return SignalValue::F64(now_ms.unwrap_or(0.0)),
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
                    "PARSE_DATE" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        let fmt = eval_args.get(1).map(|v| v.to_string());
                        return SignalValue::F64(
                            aion_ast::stdlib_helpers::parse_date_ms(&s, fmt.as_deref()) as f64,
                        );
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
                    "LIST_PUSH" => {
                        let mut list = match eval_args.first() {
                            Some(SignalValue::List(items)) => items.clone(),
                            _ => Vec::new(),
                        };
                        if let Some(item) = eval_args.get(1) {
                            list.push(item.clone());
                        }
                        return SignalValue::List(list);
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
                    "REPLACE" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        let from = eval_args.get(1).map(|v| v.to_string()).unwrap_or_default();
                        let to = eval_args.get(2).map(|v| v.to_string()).unwrap_or_default();
                        return SignalValue::Str(s.replace(&from, &to));
                    }
                    "SPLIT" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        let sep = eval_args.get(1).map(|v| v.to_string()).unwrap_or_default();
                        let parts = s
                            .split(&sep)
                            .map(|p| SignalValue::Str(p.to_string()))
                            .collect();
                        return SignalValue::List(parts);
                    }
                    "JOIN" => {
                        let sep = eval_args
                            .get(1)
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| ",".to_string());
                        if let Some(SignalValue::List(items)) = eval_args.first() {
                            let joined = items
                                .iter()
                                .map(|v| v.to_string())
                                .collect::<Vec<_>>()
                                .join(&sep);
                            return SignalValue::Str(joined);
                        }
                        return SignalValue::Str(String::new());
                    }
                    "REGEX_MATCH" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        let pat = eval_args.get(1).map(|v| v.to_string()).unwrap_or_default();
                        let matched = regex::Regex::new(&pat)
                            .map(|re| re.is_match(&s))
                            .unwrap_or(false);
                        return SignalValue::Bool(matched);
                    }
                    "REGEX_REPLACE" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        let pat = eval_args.get(1).map(|v| v.to_string()).unwrap_or_default();
                        let repl = eval_args.get(2).map(|v| v.to_string()).unwrap_or_default();
                        let out = regex::Regex::new(&pat)
                            .map(|re| re.replace_all(&s, repl.as_str()).into_owned())
                            .unwrap_or(s);
                        return SignalValue::Str(out);
                    }
                    "REGEX_FIND" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        let pat = eval_args.get(1).map(|v| v.to_string()).unwrap_or_default();
                        let found = regex::Regex::new(&pat)
                            .map(|re| {
                                re.find_iter(&s)
                                    .map(|m| SignalValue::Str(m.as_str().to_string()))
                                    .collect()
                            })
                            .unwrap_or_default();
                        return SignalValue::List(found);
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
                        let bytes = eval_args
                            .first()
                            .map(signal_value_to_bytes)
                            .unwrap_or_default();
                        return SignalValue::Str(aion_ast::stdlib_helpers::base64_encode_bytes(&bytes));
                    }
                    "BASE64_DECODE" => {
                        let s = eval_args.first().map(|v| v.to_string()).unwrap_or_default();
                        let bytes = aion_ast::stdlib_helpers::base64_decode_bytes(&s);
                        return SignalValue::List(
                            bytes.into_iter().map(|b| SignalValue::I32(b as i32)).collect(),
                        );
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
                    "JSON_PARSE" => {
                        let raw = match eval_args.first() {
                            Some(SignalValue::Str(s)) => s.trim().to_string(),
                            Some(SignalValue::Null) | None => String::new(),
                            Some(other) => other.to_string(),
                        };
                        if raw.is_empty() {
                            return SignalValue::Map(BTreeMap::new());
                        }
                        match serde_json::from_str::<serde_json::Value>(&raw) {
                            Ok(val) => {
                                if eval_args.0.len() >= 2 && !val.is_object() {
                                    return SignalValue::Map(BTreeMap::new());
                                }
                                return json_value_to_signal(val);
                            }
                            Err(_) => return SignalValue::Map(BTreeMap::new()),
                        }
                    }
                    "JSON_STRINGIFY" => {
                        let v = eval_args.first().unwrap_or(&SignalValue::Null);
                        return SignalValue::Str(signal_to_json_string(v));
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
    SignalValue::Null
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

/// Parses a unix millisecond timestamp (e.g. `"1798466979000"`) or UTC ISO-8601 date/datetime
/// (e.g. `"2026-12-28"` or `"2026-12-28T14:30:00Z"`) into unix milliseconds.
pub fn parse_now_ms_str(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(ms) = trimmed.parse::<f64>() {
        if ms.is_finite() {
            return Some(ms);
        }
    }
    let (date_part, time_part) = trimmed
        .split_once('T')
        .or_else(|| trimmed.split_once(' '))
        .unwrap_or((trimmed, ""));
    let mut d = date_part.split('-');
    let y: i64 = d.next()?.parse().ok()?;
    let m: i64 = d.next()?.parse().ok()?;
    let day_str = d.next()?;
    let day: i64 = day_str.get(..2).unwrap_or(day_str).parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    let clean_time = time_part
        .trim_end_matches('Z')
        .split('.')
        .next()
        .unwrap_or("");
    let mut t = clean_time.split(':');
    let hh: i64 = t.next().and_then(|s| if s.is_empty() { None } else { s.parse().ok() }).unwrap_or(0);
    let mm: i64 = t.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let ss: i64 = t.next().and_then(|s| s.get(..2).unwrap_or(s).parse().ok()).unwrap_or(0);
    // Howard Hinnant days-from-civil algorithm (UTC)
    let y_adj = y - if m <= 2 { 1 } else { 0 };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = (y_adj - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + (day as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    let secs = days * 86_400 + hh * 3600 + mm * 60 + ss;
    Some((secs as f64) * 1000.0)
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

fn signal_value_to_bytes(v: &SignalValue) -> Vec<u8> {
    match v {
        SignalValue::Str(s) => s.as_bytes().to_vec(),
        SignalValue::List(items) => items
            .iter()
            .filter_map(|it| match it {
                SignalValue::I32(n) => Some((*n & 0xFF) as u8),
                SignalValue::F64(f) => Some((*f as i64 & 0xFF) as u8),
                _ => None,
            })
            .collect(),
        SignalValue::Map(m) => m
            .get("bytes")
            .map(signal_value_to_bytes)
            .unwrap_or_default(),
        SignalValue::Null => Vec::new(),
        other => other.to_string().into_bytes(),
    }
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

fn json_value_to_signal(v: serde_json::Value) -> SignalValue {
    match v {
        serde_json::Value::Null => SignalValue::Null,
        serde_json::Value::Bool(b) => SignalValue::Bool(b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if let Ok(i32_val) = i32::try_from(i) {
                    return SignalValue::I32(i32_val);
                }
            }
            SignalValue::F64(n.as_f64().unwrap_or(0.0))
        }
        serde_json::Value::String(s) => SignalValue::Str(s),
        serde_json::Value::Array(arr) => {
            SignalValue::List(arr.into_iter().map(json_value_to_signal).collect())
        }
        serde_json::Value::Object(obj) => {
            let mut map = BTreeMap::new();
            for (k, val) in obj {
                map.insert(k, json_value_to_signal(val));
            }
            SignalValue::Map(map)
        }
    }
}

fn signal_to_json_string(v: &SignalValue) -> String {
    match v {
        SignalValue::Null => "null".to_string(),
        SignalValue::F64(f) if !f.is_finite() => "null".to_string(),
        other => serde_json::to_string(other).unwrap_or_else(|_| "null".to_string()),
    }
}

#[cfg(test)]
mod bi_perf_tests {
    use super::*;
    use aion_ast::{AionType, ComputedNode, FlatNode, SignalNode, Span};

    fn make_sig(id: &str, ty: AionType, init: ExprKind) -> FlatNode {
        FlatNode {
            id: NodeId::new(id),
            span: Span::default(),
            source_file: None,
            module_id: None,
            kind: NodeKind::Signal(SignalNode {
                ty,
                init: Expr {
                    kind: init,
                    span: Span::default(),
                },
                persist: false,
                sensitive: false,
            }),
        }
    }

    fn make_comp(id: &str, ty: AionType, expr: ExprKind) -> FlatNode {
        FlatNode {
            id: NodeId::new(id),
            span: Span::default(),
            source_file: None,
            module_id: None,
            kind: NodeKind::Computed(ComputedNode {
                ty,
                expr: Expr {
                    kind: expr,
                    span: Span::default(),
                },
            }),
        }
    }

    #[test]
    fn resolve_text_handles_proto3_missing_fields_coalesce_and_formatters() {
        let store = SignalStore::default();
        let mut item = BTreeMap::new();
        item.insert("name".to_string(), SignalValue::Str("Acme".to_string()));
        item.insert("total".to_string(), SignalValue::F64(1234.5));
        item.insert("pct".to_string(), SignalValue::F64(12.345));
        // Note: `invoices_paid` and `missing_total` omitted as in Proto3 default zero values.
        let mut locals = BTreeMap::new();
        locals.insert("item".to_string(), SignalValue::Map(item));

        assert_eq!(
            store.resolve_text_with_locals("{item.name}: {item.invoices_paid}", &locals),
            "Acme: "
        );
        assert_eq!(
            store.resolve_text_with_locals("{item.invoices_paid ?? 0}", &locals),
            "0"
        );
        assert_eq!(
            store.resolve_text_with_locals("{FMT_MONEY(item.total ?? 0.0, \"$\")}", &locals),
            "$1,234.50"
        );
        assert_eq!(
            store.resolve_text_with_locals("{FMT_MONEY(item.missing_total ?? 0.0, \"$\")}", &locals),
            "$0.00"
        );
        assert_eq!(
            store.resolve_text_with_locals("{ROUND(item.pct ?? 0.0, 1)}%", &locals),
            "12.3%"
        );
    }

    #[test]
    fn set_with_delta_and_active_computed_skips_inactive_and_unrelated() {
        let prog = Program::new(vec![
            make_sig("#S_a", AionType::I32, ExprKind::Int(1)),
            make_sig("#S_b", AionType::I32, ExprKind::Int(10)),
            make_comp(
                "#C_a2",
                AionType::I32,
                ExprKind::Binary {
                    op: BinaryOp::Mul,
                    left: Box::new(Expr {
                        kind: ExprKind::NodeRef(NodeId::new("#S_a")),
                        span: Span::default(),
                    }),
                    right: Box::new(Expr {
                        kind: ExprKind::Int(2),
                        span: Span::default(),
                    }),
                },
            ),
            make_comp(
                "#C_b2",
                AionType::I32,
                ExprKind::Binary {
                    op: BinaryOp::Mul,
                    left: Box::new(Expr {
                        kind: ExprKind::NodeRef(NodeId::new("#S_b")),
                        span: Span::default(),
                    }),
                    right: Box::new(Expr {
                        kind: ExprKind::Int(2),
                        span: Span::default(),
                    }),
                },
            ),
        ]);

        let mut store = SignalStore::from_program(&prog);
        // Only #C_a2 is active on the current screen.
        let active: BTreeSet<NodeId> = [NodeId::new("#C_a2")].into_iter().collect();
        store.set_active_computed(Some(active));

        // Mutating #S_b should NOT eagerly recompute inactive #C_b2.
        let (_, delta_b) = store.set_with_delta(&NodeId::new("#S_b"), SignalValue::I32(50)).unwrap();
        assert_eq!(delta_b, vec![NodeId::new("#S_b")]);
        assert_eq!(store.stale_computed_count(), 1);
        assert_eq!(store.get(&NodeId::new("#C_b2")), Some(&SignalValue::I32(20)));

        // Switching active screen to #C_b2 flushes it on demand.
        let flushed = store.set_active_computed(Some([NodeId::new("#C_b2")].into_iter().collect()));
        assert_eq!(flushed, vec![NodeId::new("#C_b2")]);
        assert_eq!(store.get(&NodeId::new("#C_b2")), Some(&SignalValue::I32(100)));
        assert_eq!(store.stale_computed_count(), 0);
    }

    #[test]
    fn relational_ops_compare_strings_lexicographically() {
        let values = BTreeMap::new();
        let locals = BTreeMap::new();
        let eval = |op: BinaryOp, a: &str, b: &str| {
            let expr = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(Expr {
                        kind: ExprKind::Str(a.to_string()),
                        span: Span::default(),
                    }),
                    right: Box::new(Expr {
                        kind: ExprKind::Str(b.to_string()),
                        span: Span::default(),
                    }),
                },
                span: Span::default(),
            };
            eval_signal_expr(&expr, &values, &locals)
        };
        assert_eq!(eval(BinaryOp::Lt, "2026-12-22", "2026-12-28"), SignalValue::Bool(true));
        assert_eq!(eval(BinaryOp::Ge, "2026-12-22", "2026-12-28"), SignalValue::Bool(false));
        assert_eq!(eval(BinaryOp::Le, "2027-01-04", "2027-01-04"), SignalValue::Bool(true));
        assert_eq!(eval(BinaryOp::Gt, "2027-01-05", "2027-01-04"), SignalValue::Bool(true));
    }

    #[test]
    fn signal_store_merges_and_unloads_deferred_modules_cleanly() {
        let core_prog = Program::new(vec![make_sig(
            "#S_tax_rate",
            AionType::F64,
            ExprKind::Float(0.16),
        )]);
        let mut store = SignalStore::from_program(&core_prog);
        assert_eq!(store.get(&NodeId::new("#S_tax_rate")), Some(&SignalValue::F64(0.16)));
        assert!(!store.is_module_loaded("sales"));

        // Merge deferred `sales` module with `#S_sal_sub` and `#C_sal_tax` depending on core `#S_tax_rate`
        let mut sal_sub = make_sig("#S_sal_sub", AionType::F64, ExprKind::Float(100.0));
        sal_sub.module_id = Some("sales".to_string());
        let mut sal_tax = make_comp(
            "#C_sal_tax",
            AionType::F64,
            ExprKind::Binary {
                op: BinaryOp::Mul,
                left: Box::new(Expr {
                    kind: ExprKind::NodeRef(NodeId::new("#S_sal_sub")),
                    span: Span::default(),
                }),
                right: Box::new(Expr {
                    kind: ExprKind::NodeRef(NodeId::new("#S_tax_rate")),
                    span: Span::default(),
                }),
            },
        );
        sal_tax.module_id = Some("sales".to_string());

        let added = store.merge_module_nodes("sales", &[sal_sub, sal_tax]);
        assert_eq!(added.len(), 2);
        assert!(store.is_module_loaded("sales"));
        assert_eq!(store.get(&NodeId::new("#C_sal_tax")), Some(&SignalValue::F64(16.0)));

        // Mutating core `#S_tax_rate` reactively recomputes deferred `#C_sal_tax`
        let _ = store.set(&NodeId::new("#S_tax_rate"), SignalValue::F64(0.20)).unwrap();
        assert_eq!(store.get(&NodeId::new("#C_sal_tax")), Some(&SignalValue::F64(20.0)));

        // Unloading `sales` purges `#S_sal_sub` and `#C_sal_tax` while preserving core `#S_tax_rate`
        let removed = store.unload_module("sales");
        assert_eq!(removed.len(), 2);
        assert!(!store.is_module_loaded("sales"));
        assert!(store.get(&NodeId::new("#S_sal_sub")).is_none());
        assert!(store.get(&NodeId::new("#C_sal_tax")).is_none());
        assert_eq!(store.get(&NodeId::new("#S_tax_rate")), Some(&SignalValue::F64(0.20)));
    }
}
