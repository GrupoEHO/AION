use std::collections::BTreeMap;

use aion_ast::{AionType, EventAction, Expr, ExprKind, NodeId, NodeKind, Program, UiArg};
use aion_ext::{ExtPlugin, ExtValue};
use aion_ext_sqlite::SqlitePlugin;
use aion_runtime_ui::{SignalStore, SignalValue};
use serde_json::{json, Value};

/// Deterministic headless simulator for AION UI state, computed `#C` signals, `#ACT` actions,
/// guard blocks, `@init`, `@tap`, `@change`, `@tick`, and assertions.
pub fn run_sim(program: &Program, args: &Value) -> Result<(Value, bool), String> {
    let expanded = aion_ast::expand_components(program).map_err(|diags| {
        diags
            .first()
            .map(|d| d.message.clone())
            .unwrap_or_else(|| "component expansion failed".to_string())
    })?;

    let mut signals = SignalStore::from_program(&expanded);
    let mut signal_types: BTreeMap<NodeId, AionType> = BTreeMap::new();
    let mut active_route: Option<NodeId> = None;
    let mut sqlite_dbs: BTreeMap<String, SqlitePlugin> = BTreeMap::new();

    let mut persisted_signals: Vec<String> = Vec::new();
    let mut sensitive_signals: Vec<String> = Vec::new();

    for node in &expanded.nodes {
        match &node.kind {
            NodeKind::Ext(ext) if ext.module_id == "aion/sqlite" => {
                sqlite_dbs.insert(ext.alias.clone(), SqlitePlugin::new());
            }
            NodeKind::Signal(s) => {
                signal_types.insert(node.id.clone(), s.ty.clone());
                if s.sensitive {
                    sensitive_signals.push(node.id.as_str().to_string());
                } else if s.persist {
                    persisted_signals.push(node.id.as_str().to_string());
                }
            }
            NodeKind::Ui(u) if u.widget == "ROUTER" && active_route.is_none() => {
                if let Some(UiArg::NodeRef(init_screen)) = u.get_arg("initial", 0) {
                    active_route = Some(init_screen.clone());
                } else if let aion_ast::UiBody::Children(ch) = &u.body {
                    active_route = ch.first().cloned();
                }
            }
            _ => {}
        }
    }

    let mut ctx = SimContext {
        program: &expanded,
        signals: &mut signals,
        signal_types: &signal_types,
        sqlite_dbs,
        active_route,
        toasts: Vec::new(),
        beeps: 0,
        notifications: Vec::new(),
        trace: Vec::new(),
    };

    if let Some(steps) = args.get("steps").and_then(Value::as_array) {
        for (idx, step) in steps.iter().enumerate() {
            ctx.exec_step(idx, step)?;
        }
    }

    let mut passed_assertions = Vec::new();
    let mut failed_assertions = Vec::new();

    if let Some(assert_obj) = args.get("assert").and_then(Value::as_object) {
        for (key, expected_val) in assert_obj {
            let actual_val = match key.as_str() {
                "active_route" => ctx
                    .active_route
                    .as_ref()
                    .map(|r| Value::String(r.as_str().to_string()))
                    .unwrap_or(Value::Null),
                "beeps" => json!(ctx.beeps),
                "toasts_count" => json!(ctx.toasts.len()),
                "notifications_count" => json!(ctx.notifications.len()),
                "toasts" => json!(ctx.toasts),
                sig_name => ctx
                    .signals
                    .get(&NodeId::new(sig_name))
                    .map(|v| serde_json::to_value(v).unwrap_or(Value::Null))
                    .unwrap_or(Value::Null),
            };
            if json_values_match(&actual_val, expected_val) {
                passed_assertions.push(json!({
                    "key": key,
                    "expected": expected_val,
                    "actual": actual_val
                }));
            } else {
                failed_assertions.push(json!({
                    "key": key,
                    "expected": expected_val,
                    "actual": actual_val
                }));
            }
        }
    }

    let all_signals: serde_json::Map<String, Value> = ctx
        .signals
        .all_values()
        .iter()
        .map(|(k, v)| (k.as_str().to_string(), serde_json::to_value(v).unwrap_or(Value::Null)))
        .collect();

    let ok = failed_assertions.is_empty();
    let payload = json!({
        "ok": ok,
        "signals": all_signals,
        "persisted_signals": persisted_signals,
        "sensitive_signals": sensitive_signals,
        "active_route": ctx.active_route.as_ref().map(|r| r.as_str()),
        "toasts": ctx.toasts,
        "beeps": ctx.beeps,
        "notifications": ctx.notifications,
        "passed_assertions": passed_assertions,
        "failed_assertions": failed_assertions,
        "trace": ctx.trace
    });
    Ok((payload, !ok))
}

struct SimContext<'a> {
    program: &'a Program,
    signals: &'a mut SignalStore,
    signal_types: &'a BTreeMap<NodeId, AionType>,
    sqlite_dbs: BTreeMap<String, SqlitePlugin>,
    active_route: Option<NodeId>,
    toasts: Vec<String>,
    beeps: usize,
    notifications: Vec<Value>,
    trace: Vec<String>,
}

impl<'a> SimContext<'a> {
    fn exec_step(&mut self, step_idx: usize, step: &Value) -> Result<(), String> {
        if let Some(ev_name) = step.get("event").and_then(Value::as_str) {
            if ev_name == "init" {
                self.dispatch_global_event("init")?;
                return Ok(());
            }
            if let Some(node_id) = step.get("node").and_then(Value::as_str) {
                let locals = build_step_locals(step);
                self.dispatch_node_event(&NodeId::new(node_id), ev_name, &locals)?;
                return Ok(());
            }
        }

        if let Some(node_id) = step.get("tap").and_then(Value::as_str) {
            let locals = build_step_locals(step);
            self.dispatch_node_event(&NodeId::new(node_id), "tap", &locals)?;
            return Ok(());
        }

        if let Some(node_id) = step.get("drag").and_then(Value::as_str) {
            let locals = build_step_locals(step);
            self.dispatch_node_event(&NodeId::new(node_id), "drag", &locals)?;
            return Ok(());
        }

        if let Some(node_id) = step.get("change").and_then(Value::as_str) {
            let target = NodeId::new(node_id);
            let raw_val = step.get("value").cloned().unwrap_or(Value::Null);
            self.apply_widget_change(&target, &raw_val)?;
            let locals = build_step_locals(step);
            self.dispatch_node_event(&target, "change", &locals)?;
            return Ok(());
        }

        if let Some(ticks) = step.get("tick").and_then(Value::as_u64) {
            let ev_name = step
                .get("event")
                .and_then(Value::as_str)
                .unwrap_or("tick");
            for _ in 0..ticks {
                self.dispatch_global_event(ev_name)?;
            }
            return Ok(());
        }

        if let Some(act_id) = step.get("run").and_then(Value::as_str) {
            self.run_action_node(&NodeId::new(act_id), &BTreeMap::new(), 0)?;
            return Ok(());
        }

        if let Some(sig_id) = step.get("set").and_then(Value::as_str) {
            let raw_val = step.get("value").cloned().unwrap_or(Value::Null);
            let id = NodeId::new(sig_id);
            let coerced = self.coerce_for_signal(&id, json_to_signal_value(&raw_val));
            self.signals
                .set(&id, coerced)
                .map_err(|e| format!("step #{step_idx} set `{sig_id}` failed: {e}"))?;
            self.trace.push(format!("SET {sig_id}"));
            return Ok(());
        }

        if let Some(screen_id) = step.get("nav").and_then(Value::as_str) {
            let target = NodeId::new(screen_id);
            self.active_route = Some(target.clone());
            self.trace.push(format!("NAV {screen_id}"));
            if self.program.get(&target).is_some() {
                self.dispatch_node_event(&target, "init", &BTreeMap::new())?;
            }
            return Ok(());
        }

        Err(format!(
            "step #{step_idx} has no recognized action (expected tap, change, tick, run, set, nav, or event)"
        ))
    }

    fn apply_widget_change(&mut self, node_id: &NodeId, raw_val: &Value) -> Result<(), String> {
        let Some(node) = self.program.get(node_id) else {
            return Err(format!("unknown UI node `{node_id}` in change step"));
        };
        if let NodeKind::Ui(ui) = &node.kind {
            let bound = match ui.widget.as_str() {
                "INP" | "SEL" | "SELECT" | "SW" | "SWITCH" => ui.get_arg("bind", 4),
                _ => ui.get_named("bind"),
            };
            if let Some(UiArg::NodeRef(sig_id)) = bound {
                let sig_val = self.coerce_for_signal(sig_id, json_to_signal_value(raw_val));
                self.signals
                    .set(sig_id, sig_val)
                    .map_err(|e| format!("change on `{node_id}` failed: {e}"))?;
                self.trace.push(format!("CHANGE {node_id} -> {sig_id}"));
            }
        }
        Ok(())
    }

    fn coerce_for_signal(&self, sig_id: &NodeId, val: SignalValue) -> SignalValue {
        match self.signal_types.get(sig_id) {
            Some(AionType::I32) => match val {
                SignalValue::I32(n) => SignalValue::I32(n),
                SignalValue::F64(f) => SignalValue::I32(f.round() as i32),
                SignalValue::Str(s) => SignalValue::I32(s.trim().parse::<i32>().unwrap_or(0)),
                other => other,
            },
            Some(AionType::F64) => match val {
                SignalValue::F64(f) => SignalValue::F64(f),
                SignalValue::I32(n) => SignalValue::F64(n as f64),
                SignalValue::Str(s) => SignalValue::F64(s.trim().parse::<f64>().unwrap_or(0.0)),
                other => other,
            },
            Some(AionType::Bool) => SignalValue::Bool(val.is_truthy()),
            Some(AionType::Str) => SignalValue::Str(val.to_string()),
            _ => val,
        }
    }

    fn dispatch_global_event(&mut self, event_name: &str) -> Result<(), String> {
        let ui_ids: Vec<NodeId> = self
            .program
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                NodeKind::Ui(u) if u.events.iter().any(|h| h.event == event_name) => {
                    Some(n.id.clone())
                }
                _ => None,
            })
            .collect();
        let empty = BTreeMap::new();
        for id in ui_ids {
            self.dispatch_node_event(&id, event_name, &empty)?;
        }
        Ok(())
    }

    fn dispatch_node_event(
        &mut self,
        node_id: &NodeId,
        event_name: &str,
        locals: &BTreeMap<String, SignalValue>,
    ) -> Result<(), String> {
        let handlers = match self.program.get(node_id) {
            Some(node) => match &node.kind {
                NodeKind::Ui(ui) => ui
                    .events
                    .iter()
                    .filter(|h| h.event == event_name)
                    .cloned()
                    .collect::<Vec<_>>(),
                _ => return Err(format!("`{node_id}` is not a UI node")),
            },
            None => return Err(format!("unknown UI node `{node_id}`")),
        };

        self.trace.push(format!("@{event_name} {node_id}"));
        for h in &handlers {
            if let Some(guard) = &h.guard {
                if !self.signals.eval_expr(guard, locals).is_truthy() {
                    continue;
                }
            }
            self.exec_action(&h.action, locals, 0)?;
        }
        Ok(())
    }

    fn run_action_node(
        &mut self,
        act_id: &NodeId,
        locals: &BTreeMap<String, SignalValue>,
        depth: usize,
    ) -> Result<(), String> {
        if depth > 16 {
            return Err(format!("action recursion limit exceeded at `{act_id}`"));
        }
        let actions = match self.program.get(act_id) {
            Some(n) => match &n.kind {
                NodeKind::Action(a) => a.actions.clone(),
                _ => return Err(format!("`{act_id}` is not an `#ACT` node")),
            },
            None => return Err(format!("unknown action `{act_id}`")),
        };
        self.trace.push(format!("RUN {act_id}"));
        for a in &actions {
            self.exec_action(a, locals, depth + 1)?;
        }
        Ok(())
    }

    fn exec_action(
        &mut self,
        action: &EventAction,
        locals: &BTreeMap<String, SignalValue>,
        depth: usize,
    ) -> Result<(), String> {
        match action {
            EventAction::Block { actions } => {
                for a in actions {
                    self.exec_action(a, locals, depth)?;
                }
                Ok(())
            }
            EventAction::Set { signal, value } => {
                let raw = if let ExprKind::Call { callee, args } = &value.kind {
                    if let ExprKind::Member { object, field } = &callee.kind {
                        if let ExprKind::Ident(alias) = &object.kind {
                            if self.sqlite_dbs.contains_key(alias) {
                                self.invoke_sqlite(alias, field, args, locals)?
                            } else {
                                self.signals.eval_expr(value, locals)
                            }
                        } else {
                            self.signals.eval_expr(value, locals)
                        }
                    } else {
                        self.signals.eval_expr(value, locals)
                    }
                } else {
                    self.signals.eval_expr(value, locals)
                };
                let coerced = self.coerce_for_signal(signal, raw);
                self.signals
                    .set(signal, coerced)
                    .map_err(|e| e.to_string())?;
                Ok(())
            }
            EventAction::Toast { message } => {
                let raw = self.signals.eval_expr(message, locals).to_string();
                let text = self.signals.resolve_text_with_locals(&raw, locals);
                self.toasts.push(text.clone());
                self.trace.push(format!("TOAST \"{text}\""));
                Ok(())
            }
            EventAction::Generic { name, args } => match name.as_str() {
                "NAV" => {
                    if let Some(Expr {
                        kind: ExprKind::NodeRef(target),
                        ..
                    }) = args.first()
                    {
                        self.active_route = Some(target.clone());
                        self.trace.push(format!("NAV {target}"));
                        if self.program.get(target).is_some() {
                            self.dispatch_node_event(target, "init", &BTreeMap::new())?;
                        }
                    }
                    Ok(())
                }
                "RUN" => {
                    if let Some(Expr {
                        kind: ExprKind::NodeRef(act_id),
                        ..
                    }) = args.first()
                    {
                        self.run_action_node(act_id, locals, depth + 1)?;
                    }
                    Ok(())
                }
                "PUSH" => {
                    if let (
                        Some(Expr {
                            kind: ExprKind::NodeRef(sig_id),
                            ..
                        }),
                        Some(val_expr),
                    ) = (args.first(), args.get(1))
                    {
                        let item = self.signals.eval_expr(val_expr, locals);
                        let mut list = match self.signals.get(sig_id) {
                            Some(SignalValue::List(l)) => l.clone(),
                            _ => Vec::new(),
                        };
                        list.push(item);
                        self.signals
                            .set(sig_id, SignalValue::List(list))
                            .map_err(|e| e.to_string())?;
                    }
                    Ok(())
                }
                "SETAT" => {
                    if let (
                        Some(Expr {
                            kind: ExprKind::NodeRef(sig_id),
                            ..
                        }),
                        Some(idx_expr),
                        Some(val_expr),
                    ) = (args.first(), args.get(1), args.get(2))
                    {
                        let idx_f = self
                            .signals
                            .eval_expr(idx_expr, locals)
                            .as_f64()
                            .unwrap_or(-1.0);
                        let item = self.signals.eval_expr(val_expr, locals);
                        if let Some(SignalValue::List(mut list)) = self.signals.get(sig_id).cloned()
                        {
                            if idx_f >= 0.0 && (idx_f as usize) < list.len() {
                                list[idx_f as usize] = item;
                                self.signals
                                    .set(sig_id, SignalValue::List(list))
                                    .map_err(|e| e.to_string())?;
                            }
                        }
                    }
                    Ok(())
                }
                "REMOVE" => {
                    if let (
                        Some(Expr {
                            kind: ExprKind::NodeRef(sig_id),
                            ..
                        }),
                        Some(idx_expr),
                    ) = (args.first(), args.get(1))
                    {
                        let idx_val = self.signals.eval_expr(idx_expr, locals);
                        if let Some(SignalValue::List(mut list)) = self.signals.get(sig_id).cloned()
                        {
                            if let Some(f) = idx_val.as_f64() {
                                let idx = f as usize;
                                if idx < list.len() {
                                    list.remove(idx);
                                }
                            } else {
                                list.retain(|x| x != &idx_val);
                            }
                            self.signals
                                .set(sig_id, SignalValue::List(list))
                                .map_err(|e| e.to_string())?;
                        }
                    }
                    Ok(())
                }
                "UPDATE_WHERE" => {
                    if let (
                        Some(Expr {
                            kind: ExprKind::NodeRef(sig_id),
                            ..
                        }),
                        Some(field_expr),
                        Some(match_expr),
                        Some(patch_expr),
                    ) = (args.first(), args.get(1), args.get(2), args.get(3))
                    {
                        let field_name = self.signals.eval_expr(field_expr, locals).to_string();
                        let match_val = self.signals.eval_expr(match_expr, locals);
                        let patch_val = self.signals.eval_expr(patch_expr, locals);
                        if let (
                            Some(SignalValue::List(mut list)),
                            SignalValue::Map(patch_map),
                        ) = (self.signals.get(sig_id).cloned(), patch_val)
                        {
                            for elem in &mut list {
                                if let SignalValue::Map(obj) = elem {
                                    let is_match = obj
                                        .get(&field_name)
                                        .map(|v| signal_values_equal(v, &match_val))
                                        .unwrap_or(false);
                                    if is_match {
                                        for (k, v) in &patch_map {
                                            obj.insert(k.clone(), v.clone());
                                        }
                                    }
                                }
                            }
                            self.signals
                                .set(sig_id, SignalValue::List(list))
                                .map_err(|e| e.to_string())?;
                        }
                    }
                    Ok(())
                }
                "REMOVE_WHERE" => {
                    if let (
                        Some(Expr {
                            kind: ExprKind::NodeRef(sig_id),
                            ..
                        }),
                        Some(field_expr),
                        Some(match_expr),
                    ) = (args.first(), args.get(1), args.get(2))
                    {
                        let field_name = self.signals.eval_expr(field_expr, locals).to_string();
                        let match_val = self.signals.eval_expr(match_expr, locals);
                        if let Some(SignalValue::List(mut list)) = self.signals.get(sig_id).cloned()
                        {
                            list.retain(|elem| match elem {
                                SignalValue::Map(obj) => !obj
                                    .get(&field_name)
                                    .map(|v| signal_values_equal(v, &match_val))
                                    .unwrap_or(false),
                                _ => true,
                            });
                            self.signals
                                .set(sig_id, SignalValue::List(list))
                                .map_err(|e| e.to_string())?;
                        }
                    }
                    Ok(())
                }
                "BEEP" => {
                    self.beeps += 1;
                    self.trace.push("BEEP".to_string());
                    Ok(())
                }
                "CLIPBOARD" => {
                    let text = args
                        .first()
                        .map(|e| self.signals.eval_expr(e, locals).to_string())
                        .unwrap_or_default();
                    self.trace.push(format!("CLIPBOARD \"{text}\""));
                    Ok(())
                }
                "NOTIFY" => {
                    let raw_title = args
                        .first()
                        .map(|e| self.signals.eval_expr(e, locals).to_string())
                        .unwrap_or_default();
                    let raw_body = args
                        .get(1)
                        .map(|e| self.signals.eval_expr(e, locals).to_string())
                        .unwrap_or_default();
                    let title = self.signals.resolve_text_with_locals(&raw_title, locals);
                    let body = self.signals.resolve_text_with_locals(&raw_body, locals);
                    self.notifications.push(json!({ "title": title, "body": body }));
                    self.trace.push(format!("NOTIFY \"{title}\""));
                    Ok(())
                }
                other => {
                    if let Some((alias, method)) = other.split_once('.') {
                        if self.sqlite_dbs.contains_key(alias) {
                            let _ = self.invoke_sqlite(alias, method, args, locals)?;
                        }
                    }
                    Ok(())
                }
            },
            EventAction::Call { api, .. } => {
                self.trace.push(format!("CALL {api} (skipped in offline sim)"));
                Ok(())
            }
        }
    }

    fn invoke_sqlite(
        &mut self,
        alias: &str,
        method: &str,
        args: &[Expr],
        locals: &BTreeMap<String, SignalValue>,
    ) -> Result<SignalValue, String> {
        let mut ext_args: Vec<ExtValue> = args
            .iter()
            .map(|a| signal_to_ext_value(&self.signals.eval_expr(a, locals)))
            .collect();
        if method == "open" {
            // Keep headless simulations hermetic using an in-memory SQLite database.
            ext_args = vec![ExtValue::Str(":memory:".to_string())];
        }
        let plugin = self
            .sqlite_dbs
            .get(alias)
            .ok_or_else(|| format!("unknown sqlite alias `{alias}`"))?;
        let res = plugin
            .invoke(method, ext_args)
            .map_err(|e| format!("sqlite `{alias}.{method}` failed: {e}"))?;
        self.trace.push(format!("SQLITE {alias}.{method}"));
        Ok(ext_to_signal_value(&res))
    }
}

fn signal_to_ext_value(v: &SignalValue) -> ExtValue {
    match v {
        SignalValue::I32(n) => ExtValue::I32(*n),
        SignalValue::F64(f) => ExtValue::F64(*f),
        SignalValue::Str(s) => ExtValue::Str(s.clone()),
        SignalValue::Bool(b) => ExtValue::Bool(*b),
        SignalValue::List(items) => ExtValue::List(items.iter().map(signal_to_ext_value).collect()),
        SignalValue::Map(m) => ExtValue::Map(
            m.iter()
                .map(|(k, v)| (k.clone(), signal_to_ext_value(v)))
                .collect(),
        ),
        SignalValue::Null => ExtValue::Void,
    }
}

fn ext_to_signal_value(v: &ExtValue) -> SignalValue {
    match v {
        ExtValue::I32(n) => SignalValue::I32(*n),
        ExtValue::F64(f) => SignalValue::F64(*f),
        ExtValue::Str(s) => SignalValue::Str(s.clone()),
        ExtValue::Bool(b) => SignalValue::Bool(*b),
        ExtValue::List(items) => SignalValue::List(items.iter().map(ext_to_signal_value).collect()),
        ExtValue::Map(m) => SignalValue::Map(
            m.iter()
                .map(|(k, v)| (k.clone(), ext_to_signal_value(v)))
                .collect(),
        ),
        ExtValue::Ts(t) => SignalValue::I32(*t as i32),
        ExtValue::Void | ExtValue::Bytes(_) => SignalValue::Null,
    }
}

fn build_step_locals(step: &Value) -> BTreeMap<String, SignalValue> {
    let mut locals = BTreeMap::new();
    if let Some(idx) = step.get("index").and_then(Value::as_i64) {
        locals.insert("index".to_string(), SignalValue::I32(idx as i32));
    }
    if let Some(item) = step.get("item") {
        locals.insert("item".to_string(), json_to_signal_value(item));
    } else if step.get("x").is_some() || step.get("y").is_some() {
        let mut pt = BTreeMap::new();
        if let Some(x) = step.get("x").and_then(Value::as_f64) {
            pt.insert("x".to_string(), SignalValue::F64(x));
        }
        if let Some(y) = step.get("y").and_then(Value::as_f64) {
            pt.insert("y".to_string(), SignalValue::F64(y));
        }
        locals.insert("item".to_string(), SignalValue::Map(pt));
    }
    locals
}

fn json_to_signal_value(val: &Value) -> SignalValue {
    match val {
        Value::Null => SignalValue::Null,
        Value::Bool(b) => SignalValue::Bool(*b),
        Value::String(s) => SignalValue::Str(s.clone()),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                SignalValue::I32(i as i32)
            } else if let Some(f) = n.as_f64() {
                SignalValue::F64(f)
            } else {
                SignalValue::Null
            }
        }
        Value::Array(arr) => SignalValue::List(arr.iter().map(json_to_signal_value).collect()),
        Value::Object(obj) => SignalValue::Map(
            obj.iter()
                .map(|(k, v)| (k.clone(), json_to_signal_value(v)))
                .collect(),
        ),
    }
}

fn signal_values_equal(a: &SignalValue, b: &SignalValue) -> bool {
    match (a, b) {
        (SignalValue::I32(x), SignalValue::F64(y)) => (*x as f64 - *y).abs() < 1e-9,
        (SignalValue::F64(x), SignalValue::I32(y)) => (*x - *y as f64).abs() < 1e-9,
        (SignalValue::F64(x), SignalValue::F64(y)) => (*x - *y).abs() < 1e-9,
        _ => a == b,
    }
}

fn json_values_match(actual: &Value, expected: &Value) -> bool {
    if actual == expected {
        return true;
    }
    if let (Some(a), Some(e)) = (actual.as_f64(), expected.as_f64()) {
        return (a - e).abs() < 1e-4;
    }
    false
}
