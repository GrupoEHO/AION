use std::collections::{BTreeMap, BTreeSet, VecDeque};

use aion_ast::{
    AionType, BinaryOp, EventAction, Expr, ExprKind, FlowControl, NodeId, NodeKind, Program,
    PropValue, Stmt, UiArg,
};
use aion_ext::{ExtPlugin, ExtValue};
use aion_ext_sqlite::SqlitePlugin;
use aion_runtime_ui::{SignalStore, SignalValue};
use serde_json::{json, Value};

mod view;

/// Resolves an optional deterministic `now` override (unix ms number or UTC ISO-8601 string).
/// Falls back to current UTC system time in milliseconds when omitted.
pub(crate) fn resolve_sim_now_ms(val: Option<&Value>) -> Result<f64, String> {
    match val {
        None | Some(Value::Null) => {
            let ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as f64)
                .unwrap_or(0.0);
            Ok(ms)
        }
        Some(Value::Number(n)) => n
            .as_f64()
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("invalid `now` numeric timestamp `{n}`")),
        Some(Value::String(s)) => aion_runtime_ui::parse_now_ms_str(s)
            .ok_or_else(|| format!("invalid `now` timestamp `{s}`: expected unix ms or ISO-8601 date")),
        Some(other) => Err(format!(
            "invalid `now` value `{other}`: expected unix ms number or ISO-8601 string"
        )),
    }
}

/// Deterministic headless simulator for AION UI state, computed `#C` signals, `#ACT` actions,
/// guard blocks, `@init`, `@tap`, `@change`, `@tick`, and assertions.
pub fn run_sim(program: &Program, args: &Value) -> Result<(Value, bool), String> {
    let lowered = aion_ir::LoweredProgram::for_simulator(program).map_err(|diags| {
        diags
            .first()
            .map(|d| d.message.clone())
            .unwrap_or_else(|| "IR lowering failed".to_string())
    })?;
    let expanded = lowered.into_program();

    let now_ms = resolve_sim_now_ms(args.get("now"))?;
    let mut signals = SignalStore::from_program_with_now(&expanded, Some(now_ms));
    let mut signal_types: BTreeMap<NodeId, AionType> = BTreeMap::new();
    let mut active_route: Option<NodeId> = None;
    let mut sqlite_dbs: BTreeMap<String, SqlitePlugin> = BTreeMap::new();
    let mut desktop_aliases: BTreeSet<String> = BTreeSet::new();
    let mut fs_aliases: BTreeSet<String> = BTreeSet::new();
    let mut offline_aliases: BTreeSet<String> = BTreeSet::new();
    let mut ext_aliases: BTreeMap<String, String> = BTreeMap::new();

    let mut persisted_signals: Vec<String> = Vec::new();
    let mut sensitive_signals: Vec<String> = Vec::new();

    for node in &expanded.nodes {
        match &node.kind {
            NodeKind::Ext(ext) if ext.module_id == "aion/sqlite" => {
                sqlite_dbs.insert(ext.alias.clone(), SqlitePlugin::new());
            }
            NodeKind::Ext(ext) if ext.module_id == "aion/desktop" => {
                desktop_aliases.insert(ext.alias.clone());
            }
            NodeKind::Ext(ext) if ext.module_id == "aion/fs" => {
                fs_aliases.insert(ext.alias.clone());
            }
            NodeKind::Ext(ext) if ext.module_id == "aion/offline" => {
                offline_aliases.insert(ext.alias.clone());
                ext_aliases.insert(ext.alias.clone(), ext.module_id.clone());
            }
            NodeKind::Ext(ext) => {
                ext_aliases.insert(ext.alias.clone(), ext.module_id.clone());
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

    let mut vfs: BTreeMap<String, String> = BTreeMap::new();
    if let Some(fs_mocks) = args.get("fs_mocks").and_then(Value::as_object) {
        for (path, content) in fs_mocks {
            if let Some(s) = content.as_str() {
                vfs.insert(path.clone(), s.to_string());
            }
        }
    }
    let desktop_state = SimDesktopState::from_args(args.get("desktop_mocks"));
    let ext_mocks = SimExtMocks::from_args(args.get("ext_mocks"));

    let mut deferred_entries: BTreeMap<NodeId, String> = BTreeMap::new();
    let mut deferred_depends: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut module_mocks: BTreeMap<String, u16> = BTreeMap::new();
    if let Some(mocks) = args.get("module_mocks").and_then(Value::as_object) {
        for (mod_name, val) in mocks {
            let status = if let Some(n) = val.as_u64() {
                n as u16
            } else if let Some(n) = val.get("status").and_then(Value::as_u64) {
                n as u16
            } else {
                200
            };
            module_mocks.insert(mod_name.clone(), status);
        }
    }

    for node in &expanded.nodes {
        if let NodeKind::Use(u) = &node.kind {
            if u.deferred {
                if let Some(alias) = &u.namespace {
                    deferred_depends.insert(alias.clone(), u.depends.clone());
                    if let Some(entry) = &u.entry {
                        deferred_entries.insert(entry.clone(), alias.clone());
                    }
                }
            }
        }
    }

    let mut ctx = SimContext {
        program: &expanded,
        signals: &mut signals,
        signal_types: &signal_types,
        sqlite_dbs,
        desktop_aliases,
        fs_aliases,
        offline_aliases,
        offline: SimOfflineState::from_args(args.get("online"), now_ms as i64),
        ext_aliases,
        ext_mocks,
        ext_calls: Vec::new(),
        desktop: desktop_state,
        vfs,
        active_route,
        toasts: Vec::new(),
        beeps: 0,
        notifications: Vec::new(),
        rt_ticks: 0,
        rt_faults: 0,
        rt_overruns: 0,
        rt_time_us: 0,
        rt_dt_s: 0.001,
        trace: Vec::new(),
        deferred_entries,
        deferred_depends,
        module_mocks,
    };

    // Optional preload: seed initial `#S_*` values before running steps.
    if let Some(seed_obj) = args.get("seed").and_then(Value::as_object) {
        for (sig_name, raw_val) in seed_obj {
            let sig_id = NodeId::new(sig_name);
            if ctx.signals.is_computed(&sig_id) {
                continue;
            }
            let val = json_to_signal_value(raw_val);
            let _ = ctx.signals.set(&sig_id, val);
        }
    }

    // Optional preload: jump straight to a specific `#N_*` screen inside a `ROUTER`.
    if let Some(screen) = args.get("screen").and_then(Value::as_str) {
        if !screen.is_empty() {
            ctx.active_route = Some(NodeId::new(screen));
        }
    }

    if let Some(steps) = args.get("steps").and_then(Value::as_array) {
        for (idx, step) in steps.iter().enumerate() {
            ctx.exec_step(idx, step)?;
        }
    }

    let mut passed_assertions = Vec::new();
    let mut failed_assertions = Vec::new();

    if let Some(assert_obj) = args.get("assert").and_then(Value::as_object) {
        for (key, expected_val) in assert_obj {
            if key == "storage_not_contains" {
                let needles: Vec<String> = match expected_val {
                    Value::String(s) => vec![s.clone()],
                    Value::Array(arr) => arr
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect(),
                    other => vec![other.to_string()],
                };
                let mut leaked: Vec<String> = Vec::new();
                for sig_name in &persisted_signals {
                    if let Some(val) = ctx.signals.get(&NodeId::new(sig_name.as_str())) {
                        let serialized = serde_json::to_string(val).unwrap_or_default();
                        if needles.iter().any(|n| !n.is_empty() && serialized.contains(n.as_str()))
                        {
                            leaked.push(sig_name.clone());
                        }
                    }
                }
                let ok_storage = leaked.is_empty();
                let entry = json!({
                    "key": key,
                    "expected": expected_val,
                    "actual": leaked
                });
                if ok_storage {
                    passed_assertions.push(entry);
                } else {
                    failed_assertions.push(entry);
                }
                continue;
            }
            let view_key = view::parse_view_key(key);
            let actual_val = match key.as_str() {
                _ if view_key.is_some() => {
                    ctx.eval_view_assertion(view_key.as_ref().expect("checked is_some"))
                }
                "active_route" => ctx
                    .active_route
                    .as_ref()
                    .map(|r| Value::String(r.as_str().to_string()))
                    .unwrap_or(Value::Null),
                "beeps" => json!(ctx.beeps),
                "toasts_count" => json!(ctx.toasts.len()),
                "notifications_count" => json!(ctx.notifications.len()),
                "toasts" => json!(ctx.toasts),
                "desktop_title" => json!(ctx.desktop.title),
                "desktop_width" => json!(ctx.desktop.width),
                "desktop_height" => json!(ctx.desktop.height),
                "desktop_minimized" => json!(ctx.desktop.minimized),
                "desktop_maximized" => json!(ctx.desktop.maximized),
                "desktop_fullscreen" => json!(ctx.desktop.fullscreen),
                "desktop_always_on_top" => json!(ctx.desktop.always_on_top),
                "desktop_quit" => json!(ctx.desktop.quit_requested),
                "desktop_printed_count" => json!(ctx.desktop.printed_jobs.len()),
                "desktop_windows_count" => json!(ctx.desktop.opened_windows.len()),
                "rt_ticks" => json!(ctx.rt_ticks),
                "rt_faults" => json!(ctx.rt_faults),
                "rt_overruns" => json!(ctx.rt_overruns),
                "rt_time_us" => json!(ctx.rt_time_us),
                sig_name => {
                    if let Some(fs_path) = sig_name.strip_prefix("fs:") {
                        ctx.vfs
                            .get(fs_path)
                            .map(|s| Value::String(s.clone()))
                            .unwrap_or(Value::Null)
                    } else if let Some(sec_key) = sig_name.strip_prefix("desktop_secret:") {
                        ctx.desktop
                            .secrets
                            .get(sec_key)
                            .map(|s| Value::String(s.clone()))
                            .unwrap_or(Value::Null)
                    } else {
                        ctx.signals
                            .get(&NodeId::new(sig_name))
                            .map(|v| serde_json::to_value(v).unwrap_or(Value::Null))
                            .unwrap_or(Value::Null)
                    }
                }
            };
            let matched = match (&view_key, &actual_val) {
                (Some(vk), Value::String(actual)) if vk.kind == "text_contains" => {
                    let needle = match expected_val {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    actual.contains(needle.as_str())
                }
                _ => json_values_match(&actual_val, expected_val),
            };
            if matched {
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
        "desktop": ctx.desktop.to_json(),
        "fs_files": ctx.vfs,
        "ext_calls": ctx.ext_calls,
        "rt_ticks": ctx.rt_ticks,
        "rt_faults": ctx.rt_faults,
        "rt_overruns": ctx.rt_overruns,
        "rt_time_us": ctx.rt_time_us,
        "passed_assertions": passed_assertions,
        "failed_assertions": failed_assertions,
        "trace": ctx.trace
    });
    Ok((payload, !ok))
}

struct SimDesktopState {
    title: String,
    width: i32,
    height: i32,
    minimized: bool,
    maximized: bool,
    fullscreen: bool,
    always_on_top: bool,
    quit_requested: bool,
    opened_external: Vec<String>,
    alerts: Vec<Value>,
    open_file_queue: VecDeque<String>,
    open_files_queue: VecDeque<Vec<String>>,
    save_file_queue: VecDeque<String>,
    pick_dir_queue: VecDeque<String>,
    confirm_queue: VecDeque<bool>,
    secrets: BTreeMap<String, String>,
    printers: Vec<String>,
    printed_jobs: Vec<Value>,
    opened_windows: Vec<Value>,
}

impl SimDesktopState {
    fn from_args(mocks: Option<&Value>) -> Self {
        let mut s = Self {
            title: "AION App".to_string(),
            width: 1280,
            height: 820,
            minimized: false,
            maximized: false,
            fullscreen: false,
            always_on_top: false,
            quit_requested: false,
            opened_external: Vec::new(),
            alerts: Vec::new(),
            open_file_queue: VecDeque::new(),
            open_files_queue: VecDeque::new(),
            save_file_queue: VecDeque::new(),
            pick_dir_queue: VecDeque::new(),
            confirm_queue: VecDeque::new(),
            secrets: BTreeMap::new(),
            printers: vec!["DefaultPrinter".to_string()],
            printed_jobs: Vec::new(),
            opened_windows: Vec::new(),
        };
        if let Some(obj) = mocks.and_then(Value::as_object) {
            let load_str_queue = |val: &Value, q: &mut VecDeque<String>| {
                if let Some(st) = val.as_str() {
                    q.push_back(st.to_string());
                } else if let Some(arr) = val.as_array() {
                    for item in arr {
                        if let Some(st) = item.as_str() {
                            q.push_back(st.to_string());
                        }
                    }
                }
            };
            if let Some(v) = obj.get("open_file") {
                load_str_queue(v, &mut s.open_file_queue);
            }
            if let Some(v) = obj.get("save_file") {
                load_str_queue(v, &mut s.save_file_queue);
            }
            if let Some(v) = obj.get("pick_dir") {
                load_str_queue(v, &mut s.pick_dir_queue);
            }
            if let Some(sec_obj) = obj.get("secrets").and_then(Value::as_object) {
                for (k, v) in sec_obj {
                    if let Some(sv) = v.as_str() {
                        s.secrets.insert(k.clone(), sv.to_string());
                    }
                }
            }
            if let Some(pr_arr) = obj.get("printers").and_then(Value::as_array) {
                s.printers = pr_arr
                    .iter()
                    .filter_map(|v| v.as_str().map(|st| st.to_string()))
                    .collect();
            }
            if let Some(v) = obj.get("open_files").and_then(Value::as_array) {
                if v.iter().all(|x| x.is_string()) {
                    s.open_files_queue.push_back(
                        v.iter()
                            .filter_map(|x| x.as_str().map(|st| st.to_string()))
                            .collect(),
                    );
                } else {
                    for batch in v {
                        if let Some(arr) = batch.as_array() {
                            s.open_files_queue.push_back(
                                arr.iter()
                                    .filter_map(|x| x.as_str().map(|st| st.to_string()))
                                    .collect(),
                            );
                        }
                    }
                }
            }
            if let Some(v) = obj.get("confirm") {
                if let Some(b) = v.as_bool() {
                    s.confirm_queue.push_back(b);
                } else if let Some(arr) = v.as_array() {
                    for item in arr {
                        if let Some(b) = item.as_bool() {
                            s.confirm_queue.push_back(b);
                        }
                    }
                }
            }
        }
        s
    }

    fn to_json(&self) -> Value {
        json!({
            "title": self.title,
            "width": self.width,
            "height": self.height,
            "minimized": self.minimized,
            "maximized": self.maximized,
            "fullscreen": self.fullscreen,
            "always_on_top": self.always_on_top,
            "quit_requested": self.quit_requested,
            "opened_external": self.opened_external,
            "alerts": self.alerts,
        })
    }
}

#[derive(Default)]
struct SimExtMocks {
    queues: BTreeMap<String, VecDeque<Value>>,
    sticky: BTreeMap<String, Value>,
}

impl SimExtMocks {
    fn from_args(raw: Option<&Value>) -> Self {
        let mut out = Self::default();
        if let Some(obj) = raw.and_then(Value::as_object) {
            for (key, val) in obj {
                if let Some(arr) = val.as_array() {
                    out.queues.insert(key.clone(), arr.iter().cloned().collect());
                } else {
                    out.sticky.insert(key.clone(), val.clone());
                }
            }
        }
        out
    }

    fn take_reply(&mut self, alias_key: &str, module_key: Option<&str>) -> Option<Value> {
        for key in std::iter::once(alias_key).chain(module_key.into_iter()) {
            if let Some(q) = self.queues.get_mut(key) {
                if let Some(next) = q.pop_front() {
                    return Some(next);
                }
            }
            if let Some(v) = self.sticky.get(key) {
                return Some(v.clone());
            }
        }
        None
    }
}

enum RtSignal {
    Return(Value),
    Fault(i32, String),
}

struct SimOfflineState {
    online: bool,
    now_ms: i64,
    cache: BTreeMap<String, BTreeMap<String, String>>,
    queues: BTreeMap<String, Vec<Value>>,
}

impl SimOfflineState {
    fn from_args(online_arg: Option<&Value>, now_ms: i64) -> Self {
        Self {
            online: online_arg.and_then(Value::as_bool).unwrap_or(true),
            now_ms,
            cache: BTreeMap::new(),
            queues: BTreeMap::new(),
        }
    }
}

struct SimContext<'a> {
    program: &'a Program,
    signals: &'a mut SignalStore,
    signal_types: &'a BTreeMap<NodeId, AionType>,
    sqlite_dbs: BTreeMap<String, SqlitePlugin>,
    desktop_aliases: BTreeSet<String>,
    fs_aliases: BTreeSet<String>,
    offline_aliases: BTreeSet<String>,
    offline: SimOfflineState,
    ext_aliases: BTreeMap<String, String>,
    ext_mocks: SimExtMocks,
    ext_calls: Vec<Value>,
    desktop: SimDesktopState,
    vfs: BTreeMap<String, String>,
    active_route: Option<NodeId>,
    toasts: Vec<String>,
    beeps: usize,
    notifications: Vec<Value>,
    rt_ticks: u64,
    rt_faults: u64,
    rt_overruns: i32,
    rt_time_us: u64,
    rt_dt_s: f64,
    trace: Vec<String>,
    deferred_entries: BTreeMap<NodeId, String>,
    deferred_depends: BTreeMap<String, Vec<String>>,
    module_mocks: BTreeMap<String, u16>,
}

impl<'a> SimContext<'a> {
    fn sim_load_module(&mut self, mod_name: &str) -> Result<(), u16> {
        if self.signals.is_module_loaded(mod_name) {
            return Ok(());
        }
        let deps = self
            .deferred_depends
            .get(mod_name)
            .cloned()
            .unwrap_or_default();
        for dep in deps {
            self.sim_load_module(&dep)?;
        }
        if let Some(&status) = self.module_mocks.get(mod_name) {
            if status != 200 {
                self.trace.push(format!("LOAD_MODULE {mod_name} -> HTTP {status}"));
                return Err(status);
            }
        }
        let mod_nodes: Vec<aion_ast::FlatNode> = self
            .program
            .nodes
            .iter()
            .filter(|n| n.module_id.as_deref() == Some(mod_name))
            .cloned()
            .collect();
        self.signals.merge_module_nodes(mod_name, &mod_nodes);
        self.trace.push(format!("LOAD_MODULE {mod_name} -> OK"));
        Ok(())
    }
    fn exec_step(&mut self, step_idx: usize, step: &Value) -> Result<(), String> {
        if let Some(online_val) = step.get("set_online").and_then(Value::as_bool) {
            self.offline.online = online_val;
            let ev = if online_val { "online" } else { "offline" };
            self.trace.push(format!("SET_ONLINE {online_val} -> @{ev}"));
            self.dispatch_global_event(ev)?;
            return Ok(());
        }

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

        if let Some(node_id) = step.get("context").and_then(Value::as_str) {
            let locals = build_step_locals(step);
            self.dispatch_node_event(&NodeId::new(node_id), "context", &locals)?;
            return Ok(());
        }

        if let Some(raw_combo) = step.get("key").and_then(Value::as_str) {
            let canonical = aion_ast::spec::normalize_key_combo(raw_combo)?;
            let locals = build_step_locals(step);
            if let Some(node_id) = step.get("node").and_then(Value::as_str) {
                self.dispatch_key_event(&NodeId::new(node_id), &canonical, &locals)?;
            } else {
                self.dispatch_global_key_event(&canonical, &locals)?;
            }
            return Ok(());
        }

        if let Some(node_id) = step.get("drag").and_then(Value::as_str) {
            let locals = build_step_locals(step);
            self.dispatch_node_event(&NodeId::new(node_id), "drag", &locals)?;
            return Ok(());
        }

        if let Some(node_id) = step.get("reorder").and_then(Value::as_str) {
            let target = NodeId::new(node_id);
            let from = step
                .get("from")
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("reorder step on `{node_id}` requires integer `from`"))?
                as usize;
            let to = step
                .get("to")
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("reorder step on `{node_id}` requires integer `to`"))?
                as usize;
            let (list_sig, has_reorder_ev, is_reorderable) = match self.program.get(&target) {
                Some(node) => match &node.kind {
                    NodeKind::Ui(ui) if ui.widget == "LIST" => (
                        ui.list_bind_signal().cloned(),
                        ui.events.iter().any(|h| h.event == "reorder"),
                        ui.has_flag("reorderable"),
                    ),
                    _ => return Err(format!("`{node_id}` is not a `LIST` widget")),
                },
                None => return Err(format!("unknown UI node `{node_id}`")),
            };
            if !is_reorderable && !has_reorder_ev {
                return Err(format!(
                    "`LIST` `{node_id}` is neither `reorderable:true` nor has an `@reorder` handler"
                ));
            }
            let moved_item = list_sig
                .as_ref()
                .and_then(|sig| match self.signals.get(sig) {
                    Some(SignalValue::List(items)) => items.get(from).cloned(),
                    _ => None,
                })
                .unwrap_or(SignalValue::Null);
            if has_reorder_ev {
                let mut locals = build_step_locals(step);
                locals.insert("from".to_string(), SignalValue::I32(from as i32));
                locals.insert("to".to_string(), SignalValue::I32(to as i32));
                locals.insert("index".to_string(), SignalValue::I32(from as i32));
                locals.insert("item".to_string(), moved_item);
                self.dispatch_node_event(&target, "reorder", &locals)?;
            } else if let Some(sig_id) = list_sig {
                if let Some(SignalValue::List(mut items)) = self.signals.get(&sig_id).cloned() {
                    if from < items.len() && to < items.len() && from != to {
                        let moved = items.remove(from);
                        items.insert(to, moved);
                        self.signals
                            .set(&sig_id, SignalValue::List(items))
                            .map_err(|e| format!("{e}"))?;
                    }
                    self.trace.push(format!("@reorder {node_id} ({from} -> {to})"));
                }
            }
            return Ok(());
        }

        if let Some(node_id) = step.get("change").and_then(Value::as_str) {
            let target = NodeId::new(node_id);
            let raw_val = step.get("value").cloned().unwrap_or(Value::Null);
            let applied = self.apply_widget_change(&target, &raw_val)?;
            if applied {
                let locals = build_step_locals(step);
                self.dispatch_node_event(&target, "change", &locals)?;
            }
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
            self.run_action_node(&NodeId::new(act_id), &[], &BTreeMap::new(), 0)?;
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

        if let Some(job_id) = step.get("rt_step").and_then(Value::as_str) {
            let ticks = step.get("ticks").and_then(Value::as_u64).unwrap_or(1);
            let inject_elapsed_us: Vec<u64> = step
                .get("inject_elapsed_us")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_u64).collect())
                .unwrap_or_default();
            self.exec_rt_job(job_id, ticks, &inject_elapsed_us)?;
            return Ok(());
        }

        Err(format!(
            "step #{step_idx} has no recognized action (expected tap, change, tick, run, set, nav, rt_step, or event)"
        ))
    }

    fn exec_rt_job(
        &mut self,
        job_id: &str,
        ticks: u64,
        inject_elapsed_us: &[u64],
    ) -> Result<(), String> {
        let target = NodeId::new(job_id);
        let Some(node) = self.program.get(&target) else {
            return Err(format!("unknown `#JOB` `{job_id}` in rt_step"));
        };
        let NodeKind::Job(job) = &node.kind else {
            return Err(format!("node `{job_id}` is not a `#JOB`"));
        };
        if !job.kind.eq_ignore_ascii_case("RT") {
            return Err(format!(
                "job `{job_id}` has kind `{}` (expected `RT` for rt_step)",
                job.kind
            ));
        }

        let mut hz: u64 = 100;
        let mut deadline_us: u64 = 10_000;
        let mut max_misses: u32 = 1;
        let mut on_fault: Option<String> = None;
        for prop in &job.props {
            if prop.key == "hz" {
                if let PropValue::Int(v) = prop.value {
                    if v > 0 {
                        hz = v as u64;
                    }
                }
            } else if prop.key == "deadline_us" {
                if let PropValue::Int(v) = prop.value {
                    if v > 0 {
                        deadline_us = v as u64;
                    }
                }
            } else if prop.key == "max_misses" {
                if let PropValue::Int(v) = prop.value {
                    if v > 0 {
                        max_misses = v.clamp(1, 1000) as u32;
                    }
                }
            } else if prop.key == "on_fault" {
                if let PropValue::Ident(ref s) | PropValue::Str(ref s) = prop.value {
                    on_fault = Some(s.clone());
                }
            }
        }
        let period_us = (1_000_000 / hz).max(1);
        self.rt_dt_s = (period_us as f64) * 1e-6;
        let mut consecutive_misses: u32 = 0;

        for tick_idx in 0..ticks {
            let mut locals: BTreeMap<String, Value> = BTreeMap::new();
            match self.exec_rt_stmts(&job.body, &mut locals, 0) {
                Ok(_) | Err(RtSignal::Return(_)) => {
                    self.rt_ticks += 1;
                    self.rt_time_us += period_us;
                    if let Some(&elapsed_us) = inject_elapsed_us.get(tick_idx as usize) {
                        if elapsed_us > deadline_us {
                            self.rt_overruns += 1;
                            consecutive_misses += 1;
                            self.trace.push(format!(
                                "RT_OVERRUN {job_id} elapsed_us={elapsed_us} deadline_us={deadline_us} consecutive={consecutive_misses}/{max_misses}"
                            ));
                            if consecutive_misses >= max_misses {
                                self.rt_faults += 1;
                                self.trace.push(format!(
                                    "RT_DEADLINE_FAULT {job_id} consecutive={consecutive_misses}"
                                ));
                                if let Some(ref fault_fn) = on_fault {
                                    let _ = self.call_rt_fn(fault_fn, &[json!(1)], 1);
                                }
                                break;
                            }
                        } else {
                            consecutive_misses = 0;
                        }
                    } else {
                        consecutive_misses = 0;
                    }
                }
                Err(RtSignal::Fault(code, msg)) => {
                    self.rt_faults += 1;
                    self.trace
                        .push(format!("RT_FAULT {job_id} code={code} msg={msg}"));
                    if let Some(ref fault_fn) = on_fault {
                        let _ = self.call_rt_fn(fault_fn, &[json!(code)], 1);
                    }
                    break;
                }
            }
        }
        self.trace.push(format!(
            "RT_STEP {job_id} ticks={} total_ticks={} time_us={}",
            ticks, self.rt_ticks, self.rt_time_us
        ));
        Ok(())
    }

    fn call_rt_fn(
        &mut self,
        fn_id: &str,
        args: &[Value],
        depth: usize,
    ) -> Result<Value, RtSignal> {
        if depth > 32 {
            return Err(RtSignal::Fault(500, "rt_recursion_limit".to_string()));
        }
        let target = NodeId::new(fn_id);
        let Some(node) = self.program.get(&target) else {
            return Err(RtSignal::Fault(404, format!("unknown #FN `{fn_id}`")));
        };
        let NodeKind::Fn(fnode) = &node.kind else {
            return Err(RtSignal::Fault(400, format!("`{fn_id}` is not a #FN")));
        };
        let mut locals: BTreeMap<String, Value> = BTreeMap::new();
        for (idx, param) in fnode.params.iter().enumerate() {
            locals.insert(
                param.name.clone(),
                args.get(idx).cloned().unwrap_or(Value::Null),
            );
        }
        match self.exec_rt_stmts(&fnode.body, &mut locals, depth + 1) {
            Ok(v) => Ok(v),
            Err(RtSignal::Return(v)) => Ok(v),
            Err(fault) => Err(fault),
        }
    }

    fn exec_rt_stmts(
        &mut self,
        stmts: &[Stmt],
        locals: &mut BTreeMap<String, Value>,
        depth: usize,
    ) -> Result<Value, RtSignal> {
        let mut last = Value::Null;
        for stmt in stmts {
            match stmt {
                Stmt::Let {
                    name,
                    value,
                    fallback_err,
                    ..
                } => {
                    let val = match self.eval_rt_expr(value, locals, depth) {
                        Ok(v) => v,
                        Err(RtSignal::Fault(code, msg)) => {
                            if let Some(fe) = fallback_err {
                                let m = self
                                    .eval_rt_expr(&fe.message, locals, depth)
                                    .ok()
                                    .and_then(|v| v.as_str().map(|s| s.to_string()))
                                    .unwrap_or(msg);
                                return Err(RtSignal::Fault(fe.status, m));
                            }
                            return Err(RtSignal::Fault(code, msg));
                        }
                        Err(other) => return Err(other),
                    };
                    locals.insert(name.clone(), val);
                }
                Stmt::Assign { name, value, .. } => {
                    let val = self.eval_rt_expr(value, locals, depth)?;
                    if name.starts_with("#S") {
                        let sig_id = NodeId::new(name.clone());
                        if !self.signals.is_computed(&sig_id) {
                            let _ = self.signals.set(&sig_id, json_to_signal_value(&val));
                        }
                    } else {
                        locals.insert(name.clone(), val);
                    }
                }
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                    ..
                } => {
                    let c = self
                        .eval_rt_expr(cond, locals, depth)?
                        .as_bool()
                        .unwrap_or(false);
                    if c {
                        last = self.exec_rt_stmts(then_body, locals, depth)?;
                    } else if let Some(eb) = else_body {
                        last = self.exec_rt_stmts(eb, locals, depth)?;
                    }
                }
                Stmt::Expr {
                    expr,
                    fallback_err,
                    flow,
                    ..
                } => {
                    let val = match self.eval_rt_expr(expr, locals, depth) {
                        Ok(v) => v,
                        Err(RtSignal::Fault(code, msg)) => {
                            if let Some(fe) = fallback_err {
                                let m = self
                                    .eval_rt_expr(&fe.message, locals, depth)
                                    .ok()
                                    .and_then(|v| v.as_str().map(|s| s.to_string()))
                                    .unwrap_or(msg);
                                return Err(RtSignal::Fault(fe.status, m));
                            }
                            return Err(RtSignal::Fault(code, msg));
                        }
                        Err(other) => return Err(other),
                    };
                    match flow {
                        Some(FlowControl::Ret) => return Err(RtSignal::Return(val)),
                        Some(FlowControl::Err(ea)) => {
                            let m = self
                                .eval_rt_expr(&ea.message, locals, depth)
                                .ok()
                                .and_then(|v| v.as_str().map(|s| s.to_string()))
                                .unwrap_or_else(|| "rt_err".to_string());
                            return Err(RtSignal::Fault(ea.status, m));
                        }
                        _ => last = val,
                    }
                }
                Stmt::For { .. } | Stmt::Break { .. } | Stmt::Continue { .. } => {}
            }
        }
        Ok(last)
    }

    fn eval_rt_expr(
        &mut self,
        expr: &Expr,
        locals: &BTreeMap<String, Value>,
        depth: usize,
    ) -> Result<Value, RtSignal> {
        match &expr.kind {
            ExprKind::Int(n) => Ok(json!(n)),
            ExprKind::Float(f) => Ok(json!(f)),
            ExprKind::Bool(b) => Ok(json!(b)),
            ExprKind::Str(s) => Ok(json!(s)),
            ExprKind::Null => Ok(Value::Null),
            ExprKind::Ident(name) => Ok(locals.get(name).cloned().unwrap_or(Value::Null)),
            ExprKind::NodeRef(id) => Ok(self
                .signals
                .get(id)
                .map(|v| serde_json::to_value(v).unwrap_or(Value::Null))
                .unwrap_or(Value::Null)),
            ExprKind::Object(fields) => {
                let mut m = serde_json::Map::new();
                for (k, v) in fields {
                    m.insert(k.clone(), self.eval_rt_expr(v, locals, depth)?);
                }
                Ok(Value::Object(m))
            }
            ExprKind::Member { object, field } => {
                if let ExprKind::NodeRef(id) = &object.kind {
                    if id.as_str().starts_with("#E") {
                        return Ok(json!(field));
                    }
                }
                let obj = self.eval_rt_expr(object, locals, depth)?;
                Ok(obj.get(field).cloned().unwrap_or(Value::Null))
            }
            ExprKind::Not(inner) => {
                let b = self
                    .eval_rt_expr(inner, locals, depth)?
                    .as_bool()
                    .unwrap_or(false);
                Ok(json!(!b))
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let b = self
                    .eval_rt_expr(cond, locals, depth)?
                    .as_bool()
                    .unwrap_or(false);
                if b {
                    self.eval_rt_expr(then_expr, locals, depth)
                } else {
                    self.eval_rt_expr(else_expr, locals, depth)
                }
            }
            ExprKind::Binary { op, left, right } => {
                let l = self.eval_rt_expr(left, locals, depth)?;
                let r = self.eval_rt_expr(right, locals, depth)?;
                let lf = l.as_f64().unwrap_or(0.0);
                let rf = r.as_f64().unwrap_or(0.0);
                Ok(match op {
                    BinaryOp::Add => json!(lf + rf),
                    BinaryOp::Sub => json!(lf - rf),
                    BinaryOp::Mul => json!(lf * rf),
                    BinaryOp::Div => json!(if rf != 0.0 { lf / rf } else { 0.0 }),
                    BinaryOp::Mod => json!(if rf != 0.0 && rf.is_finite() { let rem = lf % rf; if rem.is_finite() { rem } else { 0.0 } } else { 0.0 }),
                    BinaryOp::Eq => json!(l == r || (l.is_number() && r.is_number() && (lf - rf).abs() < 1e-12)),
                    BinaryOp::Ne => json!(l != r && !(l.is_number() && r.is_number() && (lf - rf).abs() < 1e-12)),
                    BinaryOp::Lt => json!(lf < rf),
                    BinaryOp::Le => json!(lf <= rf),
                    BinaryOp::Gt => json!(lf > rf),
                    BinaryOp::Ge => json!(lf >= rf),
                    BinaryOp::And => json!(l.as_bool().unwrap_or(false) && r.as_bool().unwrap_or(false)),
                    BinaryOp::Or => json!(l.as_bool().unwrap_or(false) || r.as_bool().unwrap_or(false)),
                    BinaryOp::Coalesce => if l.is_null() { r } else { l },
                })
            }
            ExprKind::Call { callee, args } => {
                let mut eval_args = Vec::with_capacity(args.len());
                for a in args {
                    eval_args.push(self.eval_rt_expr(a, locals, depth)?);
                }
                match &callee.kind {
                    ExprKind::NodeRef(id) if id.as_str().starts_with("#FN") => {
                        self.call_rt_fn(id.as_str(), &eval_args, depth + 1)
                    }
                    ExprKind::Member { object, field } => {
                        if let ExprKind::Ident(alias) = &object.kind {
                            if alias == "ctx" {
                                return match field.as_str() {
                                    "tick" => Ok(json!(self.rt_ticks)),
                                    "dt_s" => Ok(json!(self.rt_dt_s)),
                                    "overruns" => Ok(json!(self.rt_overruns)),
                                    _ => Ok(Value::Null),
                                };
                            }
                            let mod_id = self
                                .ext_aliases
                                .get(alias)
                                .cloned()
                                .unwrap_or_else(|| alias.clone());
                            self.ext_calls.push(json!({
                                "alias": alias,
                                "module": mod_id,
                                "method": field,
                                "args": eval_args
                            }));
                            let alias_key = format!("{alias}.{field}");
                            let module_key = format!("{mod_id}.{field}");
                            if let Some(mock_val) = self
                                .ext_mocks
                                .take_reply(&alias_key, Some(module_key.as_str()))
                            {
                                if let Some(err_msg) =
                                    mock_val.get("$err").and_then(Value::as_str)
                                {
                                    return Err(RtSignal::Fault(1, err_msg.to_string()));
                                }
                                return Ok(mock_val);
                            }
                            return Ok(Value::Null);
                        }
                        Ok(Value::Null)
                    }
                    ExprKind::Ident(name) => {
                        let f0 = eval_args.first().and_then(Value::as_f64).unwrap_or(0.0);
                        let f1 = eval_args.get(1).and_then(Value::as_f64).unwrap_or(0.0);
                        let f2 = eval_args.get(2).and_then(Value::as_f64).unwrap_or(0.0);
                        Ok(match name.to_ascii_uppercase().as_str() {
                            "ABS" => json!(f0.abs()),
                            "FLOOR" => json!(f0.floor()),
                            "CEIL" => json!(f0.ceil()),
                            "ROUND" => json!(f0.round()),
                            "MIN" => json!(f0.min(f1)),
                            "MAX" => json!(f0.max(f1)),
                            "CLAMP" => json!(f0.clamp(f1, f2)),
                            "SQRT" => json!(f0.sqrt()),
                            "POW" => json!(f0.powf(f1)),
                            "HYPOT" => json!(f0.hypot(f1)),
                            "SIN" => json!(f0.sin()),
                            "COS" => json!(f0.cos()),
                            "TAN" => json!(f0.tan()),
                            "ASIN" => json!(f0.asin()),
                            "ACOS" => json!(f0.acos()),
                            "ATAN" => json!(f0.atan()),
                            "ATAN2" => json!(f0.atan2(f1)),
                            "LN" => json!(f0.ln()),
                            "LOG10" => json!(f0.log10()),
                            "EXP" => json!(f0.exp()),
                            "LERP" => json!(f0 + (f1 - f0) * f2),
                            "SIGN" => json!(if f0 > 0.0 { 1.0 } else if f0 < 0.0 { -1.0 } else { 0.0 }),
                            "RAD" => json!(f0.to_radians()),
                            "DEG" => json!(f0.to_degrees()),
                            "PI" => json!(std::f64::consts::PI),
                            "TO_INT" => json!(f0.trunc() as i64),
                            "TO_FLOAT" => json!(f0),
                            _ => Value::Null,
                        })
                    }
                    _ => Ok(Value::Null),
                }
            }
            ExprKind::List(_) => Ok(Value::Null),
        }
    }

    fn resolve_ui_str_prop(&self, arg: Option<&UiArg>) -> String {
        match arg {
            Some(UiArg::Str(s)) | Some(UiArg::Ident(s)) => s.clone(),
            Some(UiArg::NodeRef(sig)) => self
                .signals
                .get(sig)
                .map(|v| v.to_string())
                .unwrap_or_default(),
            Some(UiArg::Expr(expr)) => self.signals.eval_expr(expr, &BTreeMap::new()).to_string(),
            _ => String::new(),
        }
    }

    fn resolve_ui_bool_prop(&self, arg: Option<&UiArg>) -> bool {
        match arg {
            Some(UiArg::Bool(b)) => *b,
            Some(UiArg::NodeRef(sig)) => self
                .signals
                .get(sig)
                .map(SignalValue::is_truthy)
                .unwrap_or(false),
            Some(UiArg::Expr(expr)) => self.signals.eval_expr(expr, &BTreeMap::new()).is_truthy(),
            _ => false,
        }
    }

    fn apply_widget_change(&mut self, node_id: &NodeId, raw_val: &Value) -> Result<bool, String> {
        let Some(node) = self.program.get(node_id) else {
            return Err(format!("unknown UI node `{node_id}` in change step"));
        };
        if let NodeKind::Ui(ui) = &node.kind {
            if ui.widget == "INP" && self.resolve_ui_bool_prop(ui.get_named("disabled")) {
                self.trace
                    .push(format!("CHANGE {node_id} (ignored: disabled)"));
                return Ok(false);
            }
            if ui.widget == "INP" {
                let inp_type = self.resolve_ui_str_prop(ui.get_named("type")).to_ascii_lowercase();
                if inp_type == "date" {
                    let fmt_raw = self.resolve_ui_str_prop(ui.get_named("format"));
                    let fmt = if fmt_raw.trim().is_empty() {
                        "YYYY-MM-DD".to_string()
                    } else {
                        fmt_raw.trim().to_string()
                    };
                    let val_str = json_to_signal_value(raw_val).to_string();
                    let trimmed = val_str.trim();
                    if !trimmed.is_empty() {
                        let Some(ts) = aion_ast::stdlib_helpers::parse_date_strict_ms(trimmed, &fmt) else {
                            return Err(format!(
                                "invalid date `{trimmed}` for format `{fmt}` on `{node_id}`"
                            ));
                        };
                        let min_s = self.resolve_ui_str_prop(ui.get_named("min"));
                        let min_t = min_s.trim();
                        if !min_t.is_empty() {
                            if let Some(min_ts) = aion_ast::stdlib_helpers::parse_date_strict_ms(min_t, &fmt)
                                .or_else(|| aion_ast::stdlib_helpers::parse_date_strict_ms(min_t, "YYYY-MM-DD"))
                            {
                                if ts < min_ts {
                                    return Err(format!(
                                        "date `{trimmed}` is before min `{min_t}` on `{node_id}`"
                                    ));
                                }
                            }
                        }
                        let max_s = self.resolve_ui_str_prop(ui.get_named("max"));
                        let max_t = max_s.trim();
                        if !max_t.is_empty() {
                            if let Some(max_ts) = aion_ast::stdlib_helpers::parse_date_strict_ms(max_t, &fmt)
                                .or_else(|| aion_ast::stdlib_helpers::parse_date_strict_ms(max_t, "YYYY-MM-DD"))
                            {
                                if ts > max_ts {
                                    return Err(format!(
                                        "date `{trimmed}` is after max `{max_t}` on `{node_id}`"
                                    ));
                                }
                            }
                        }
                    }
                }
            }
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
        Ok(true)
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

    fn dispatch_global_key_event(
        &mut self,
        canonical_combo: &str,
        locals: &BTreeMap<String, SignalValue>,
    ) -> Result<(), String> {
        let inactive_screens: BTreeSet<NodeId> = self
            .program
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                NodeKind::Ui(u) if u.widget == "ROUTER" => match &u.body {
                    aion_ast::UiBody::Children(ch) => Some(
                        ch.iter()
                            .filter(|c| self.active_route.as_ref() != Some(*c))
                            .cloned()
                            .collect::<Vec<_>>(),
                    ),
                    _ => None,
                },
                _ => None,
            })
            .flatten()
            .collect();

        let target_ids: Vec<NodeId> = self
            .program
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                NodeKind::Ui(u)
                    if u.widget != "INP"
                        && !inactive_screens.contains(&n.id)
                        && u.events.iter().any(|h| {
                            h.event
                                .strip_prefix("key:")
                                .and_then(|c| aion_ast::spec::normalize_key_combo(c).ok())
                                .as_deref()
                                == Some(canonical_combo)
                        }) =>
                {
                    Some(n.id.clone())
                }
                _ => None,
            })
            .collect();

        for id in target_ids {
            self.dispatch_key_event(&id, canonical_combo, locals)?;
        }
        Ok(())
    }

    fn dispatch_key_event(
        &mut self,
        node_id: &NodeId,
        canonical_combo: &str,
        locals: &BTreeMap<String, SignalValue>,
    ) -> Result<(), String> {
        let handlers = match self.program.get(node_id) {
            Some(node) => match &node.kind {
                NodeKind::Ui(ui) => ui
                    .events
                    .iter()
                    .filter(|h| {
                        h.event
                            .strip_prefix("key:")
                            .and_then(|c| aion_ast::spec::normalize_key_combo(c).ok())
                            .as_deref()
                            == Some(canonical_combo)
                    })
                    .cloned()
                    .collect::<Vec<_>>(),
                _ => return Err(format!("`{node_id}` is not a UI node")),
            },
            None => return Err(format!("unknown UI node `{node_id}`")),
        };

        self.trace.push(format!("@key<{canonical_combo}> {node_id}"));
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

    fn dispatch_node_event(
        &mut self,
        node_id: &NodeId,
        event_name: &str,
        locals: &BTreeMap<String, SignalValue>,
    ) -> Result<(), String> {
        let (handlers, err_handlers, is_disabled) = match self.program.get(node_id) {
            Some(node) => match &node.kind {
                NodeKind::Ui(ui) => {
                    let disabled = if (event_name == "tap" && ui.widget == "BTN")
                        || (event_name == "change" && ui.widget == "INP")
                    {
                        self.resolve_ui_bool_prop(ui.get_arg("disabled", usize::MAX))
                    } else {
                        false
                    };
                    (
                        ui.events
                            .iter()
                            .filter(|h| h.event == event_name)
                            .cloned()
                            .collect::<Vec<_>>(),
                        ui.events
                            .iter()
                            .filter(|h| h.event == "err")
                            .cloned()
                            .collect::<Vec<_>>(),
                        disabled,
                    )
                }
                _ => return Err(format!("`{node_id}` is not a UI node")),
            },
            None => return Err(format!("unknown UI node `{node_id}`")),
        };

        if is_disabled {
            self.trace.push(format!("@{event_name} {node_id} (ignored: disabled)"));
            return Ok(());
        }

        self.trace.push(format!("@{event_name} {node_id}"));
        for h in &handlers {
            if let Some(guard) = &h.guard {
                if !self.signals.eval_expr(guard, locals).is_truthy() {
                    continue;
                }
            }
            if let Err(err_msg) = self.exec_action(&h.action, locals, 0) {
                if event_name != "err" && !err_handlers.is_empty() {
                    self.trace.push(format!("@err {node_id} ({err_msg})"));
                    for eh in &err_handlers {
                        if let Some(guard) = &eh.guard {
                            if !self.signals.eval_expr(guard, locals).is_truthy() {
                                continue;
                            }
                        }
                        self.exec_action(&eh.action, locals, 0)?;
                    }
                    break;
                }
                return Err(err_msg);
            }
        }
        Ok(())
    }

    fn run_action_node(
        &mut self,
        act_id: &NodeId,
        call_args: &[Expr],
        locals: &BTreeMap<String, SignalValue>,
        depth: usize,
    ) -> Result<(), String> {
        if depth > 16 {
            return Err(format!("action recursion limit exceeded at `{act_id}`"));
        }
        let (params, actions) = match self.program.get(act_id) {
            Some(n) => match &n.kind {
                NodeKind::Action(a) => (a.params.clone(), a.actions.clone()),
                _ => return Err(format!("`{act_id}` is not an `#ACT` node")),
            },
            None => return Err(format!("unknown action `{act_id}`")),
        };
        let mut scoped = locals.clone();
        for (param, arg_expr) in params.iter().zip(call_args.iter()) {
            let val = self.signals.eval_expr(arg_expr, locals);
            scoped.insert(param.name.clone(), val);
        }
        self.trace.push(format!("RUN {act_id}"));
        self.exec_action_list(&actions, &mut scoped, depth + 1)?;
        Ok(())
    }

    fn eval_ext_or_expr(
        &mut self,
        value: &Expr,
        locals: &BTreeMap<String, SignalValue>,
    ) -> Result<SignalValue, String> {
        if let ExprKind::Call { callee, args } = &value.kind {
            if let ExprKind::Member { object, field } = &callee.kind {
                if let ExprKind::Ident(alias) = &object.kind {
                    if self.sqlite_dbs.contains_key(alias) {
                        return self.invoke_sqlite(alias, field, args, locals);
                    } else if self.desktop_aliases.contains(alias) {
                        return self.invoke_desktop(alias, field, args, locals);
                    } else if self.fs_aliases.contains(alias) {
                        return self.invoke_fs(alias, field, args, locals);
                    } else if self.offline_aliases.contains(alias) {
                        return self.invoke_offline(alias, field, args, locals);
                    } else if self.ext_aliases.contains_key(alias) {
                        return self.invoke_mock_ext(alias, field, args, locals);
                    }
                }
            }
        }
        Ok(self.signals.eval_expr(value, locals))
    }

    fn exec_action_list(
        &mut self,
        actions: &[EventAction],
        locals: &mut BTreeMap<String, SignalValue>,
        depth: usize,
    ) -> Result<(), String> {
        for a in actions {
            match a {
                EventAction::Let { name, value, .. } => {
                    let val = self.eval_ext_or_expr(value, locals)?;
                    locals.insert(name.clone(), val);
                }
                EventAction::AssignLocal { name, value } => {
                    let val = self.eval_ext_or_expr(value, locals)?;
                    locals.insert(name.clone(), val);
                }
                EventAction::For {
                    item,
                    index,
                    iter,
                    actions: body,
                } => {
                    let iter_val = self.signals.eval_expr(iter, locals);
                    if let SignalValue::List(items) = iter_val {
                        let prev_item = locals.get(item).cloned();
                        let prev_idx = index.as_ref().and_then(|i| locals.get(i).cloned());
                        for (idx, elem) in items.into_iter().enumerate() {
                            locals.insert(item.clone(), elem);
                            if let Some(idx_name) = index {
                                locals.insert(idx_name.clone(), SignalValue::I32(idx as i32));
                            }
                            self.exec_action_list(body, locals, depth)?;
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
                    }
                }
                EventAction::If {
                    cond,
                    then_actions,
                    else_actions,
                } => {
                    if self.signals.eval_expr(cond, locals).is_truthy() {
                        self.exec_action_list(then_actions, locals, depth)?;
                    } else if let Some(ea) = else_actions {
                        self.exec_action_list(ea, locals, depth)?;
                    }
                }
                _ => {
                    self.exec_action(a, locals, depth)?;
                }
            }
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
                let mut scoped = locals.clone();
                self.exec_action_list(actions, &mut scoped, depth)?;
                Ok(())
            }
            EventAction::For { .. }
            | EventAction::Let { .. }
            | EventAction::AssignLocal { .. }
            | EventAction::If { .. } => {
                let mut scoped = locals.clone();
                self.exec_action_list(std::slice::from_ref(action), &mut scoped, depth)?;
                Ok(())
            }
            EventAction::Set { signal, value } => {
                let raw = self.eval_ext_or_expr(value, locals)?;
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
                "LOAD_MODULE" => {
                    if let Some(first) = args.first() {
                        let mod_name = self.signals.eval_expr(first, locals).to_string();
                        if let Err(status) = self.sim_load_module(&mod_name) {
                            return Err(format!("E_MODULE_LOAD_{status}:{mod_name}"));
                        }
                    }
                    Ok(())
                }
                "UNLOAD_MODULE" => {
                    if let Some(first) = args.first() {
                        let mod_name = self.signals.eval_expr(first, locals).to_string();
                        self.signals.unload_module(&mod_name);
                        self.trace.push(format!("UNLOAD_MODULE {mod_name}"));
                    }
                    Ok(())
                }
                "UNLOAD_MODULES" => {
                    self.signals.unload_all_modules();
                    self.trace.push("UNLOAD_MODULES".to_string());
                    Ok(())
                }
                "NAV" => {
                    if let Some(Expr {
                        kind: ExprKind::NodeRef(target),
                        ..
                    }) = args.first()
                    {
                        if let Some(mod_name) = self.deferred_entries.get(target).cloned() {
                            if !self.signals.is_module_loaded(&mod_name) {
                                if let Err(status) = self.sim_load_module(&mod_name) {
                                    return Err(format!("E_MODULE_LOAD_{status}:{mod_name}"));
                                }
                            }
                        }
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
                        self.run_action_node(act_id, &args[1..], locals, depth + 1)?;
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
                        if let Some(SignalValue::List(mut list)) =
                            self.signals.get(sig_id).cloned()
                        {
                            for elem in &mut list {
                                if let SignalValue::Map(obj) = elem {
                                    let is_match = obj
                                        .get(&field_name)
                                        .map(|v| signal_values_equal(v, &match_val))
                                        .unwrap_or(false);
                                    if is_match {
                                        let mut cur_locals = locals.clone();
                                        cur_locals.insert(
                                            "cur".to_string(),
                                            SignalValue::Map(obj.clone()),
                                        );
                                        if let SignalValue::Map(patch_map) =
                                            self.signals.eval_expr(patch_expr, &cur_locals)
                                        {
                                            for (k, v) in patch_map {
                                                obj.insert(k, v);
                                            }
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
                "TOGGLE_ITEM" => {
                    if let (
                        Some(Expr {
                            kind: ExprKind::NodeRef(sig_id),
                            ..
                        }),
                        Some(val_expr),
                    ) = (args.first(), args.get(1))
                    {
                        let target_val = self.signals.eval_expr(val_expr, locals);
                        let mut list = match self.signals.get(sig_id).cloned() {
                            Some(SignalValue::List(l)) => l,
                            _ => Vec::new(),
                        };
                        if let Some(pos) = list.iter().position(|el| signal_values_equal(el, &target_val)) {
                            list.remove(pos);
                        } else {
                            list.push(target_val);
                        }
                        self.signals
                            .set(sig_id, SignalValue::List(list))
                            .map_err(|e| e.to_string())?;
                    }
                    Ok(())
                }
                "MAP_SET" => {
                    if let (
                        Some(Expr {
                            kind: ExprKind::NodeRef(sig_id),
                            ..
                        }),
                        Some(key_expr),
                        Some(val_expr),
                    ) = (args.first(), args.get(1), args.get(2))
                    {
                        let key = self.signals.eval_expr(key_expr, locals).to_string();
                        let val = self.signals.eval_expr(val_expr, locals);
                        let mut map = match self.signals.get(sig_id).cloned() {
                            Some(SignalValue::Map(m)) => m,
                            _ => BTreeMap::new(),
                        };
                        map.insert(key, val);
                        self.signals
                            .set(sig_id, SignalValue::Map(map))
                            .map_err(|e| e.to_string())?;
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
                "DOWNLOAD" => {
                    let _ = args.first().map(|e| self.signals.eval_expr(e, locals));
                    let fname = args
                        .get(1)
                        .map(|e| self.signals.eval_expr(e, locals).to_string())
                        .unwrap_or_else(|| "download".to_string());
                    self.trace.push(format!("DOWNLOAD \"{fname}\""));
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
                        } else if self.desktop_aliases.contains(alias) {
                            let _ = self.invoke_desktop(alias, method, args, locals)?;
                        } else if self.fs_aliases.contains(alias) {
                            let _ = self.invoke_fs(alias, method, args, locals)?;
                        } else if self.offline_aliases.contains(alias) {
                            let _ = self.invoke_offline(alias, method, args, locals)?;
                        } else if self.ext_aliases.contains_key(alias) {
                            let _ = self.invoke_mock_ext(alias, method, args, locals)?;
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

    fn invoke_mock_ext(
        &mut self,
        alias: &str,
        method: &str,
        args: &[Expr],
        locals: &BTreeMap<String, SignalValue>,
    ) -> Result<SignalValue, String> {
        let ev_args: Vec<Value> = args
            .iter()
            .map(|a| {
                serde_json::to_value(self.signals.eval_expr(a, locals)).unwrap_or(Value::Null)
            })
            .collect();
        let alias_key = format!("{alias}.{method}");
        let module_key = self
            .ext_aliases
            .get(alias)
            .map(|mod_id| format!("{mod_id}.{method}"));
        self.ext_calls.push(json!({
            "call": alias_key,
            "module": self.ext_aliases.get(alias),
            "args": ev_args
        }));
        self.trace.push(format!("EXT {alias_key}"));

        let reply = match self
            .ext_mocks
            .take_reply(&alias_key, module_key.as_deref())
        {
            Some(r) => r,
            None if self.ext_aliases.get(alias).map(String::as_str)
                == Some("aion/firebase-analytics") =>
            {
                return Ok(SignalValue::Bool(true));
            }
            None => {
                return Err(format!("missing `ext_mocks` entry for `{alias_key}`"));
            }
        };
        if let Some(err_msg) = reply.get("$err").and_then(Value::as_str) {
            return Err(err_msg.to_string());
        }
        Ok(json_to_signal_value(&reply))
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

    fn invoke_desktop(
        &mut self,
        alias: &str,
        method: &str,
        args: &[Expr],
        locals: &BTreeMap<String, SignalValue>,
    ) -> Result<SignalValue, String> {
        let ev: Vec<SignalValue> = args
            .iter()
            .map(|a| self.signals.eval_expr(a, locals))
            .collect();
        self.trace.push(format!("DESKTOP {alias}.{method}"));
        match method {
            "open_file" => {
                let picked = self.desktop.open_file_queue.pop_front().unwrap_or_default();
                Ok(SignalValue::Str(picked))
            }
            "open_files" => {
                let picked = self
                    .desktop
                    .open_files_queue
                    .pop_front()
                    .unwrap_or_default()
                    .into_iter()
                    .map(SignalValue::Str)
                    .collect();
                Ok(SignalValue::List(picked))
            }
            "save_file" => {
                let default_name = ev.get(1).map(|v| v.to_string()).unwrap_or_default();
                let picked = self
                    .desktop
                    .save_file_queue
                    .pop_front()
                    .unwrap_or(default_name);
                Ok(SignalValue::Str(picked))
            }
            "pick_dir" => {
                let picked = self.desktop.pick_dir_queue.pop_front().unwrap_or_default();
                Ok(SignalValue::Str(picked))
            }
            "confirm" => {
                let ans = self.desktop.confirm_queue.pop_front().unwrap_or(true);
                Ok(SignalValue::Bool(ans))
            }
            "alert" => {
                let title = ev.first().map(|v| v.to_string()).unwrap_or_default();
                let msg = ev.get(1).map(|v| v.to_string()).unwrap_or_default();
                self.desktop
                    .alerts
                    .push(json!({ "title": title, "message": msg }));
                Ok(SignalValue::Null)
            }
            "set_title" => {
                self.desktop.title = ev.first().map(|v| v.to_string()).unwrap_or_default();
                Ok(SignalValue::Null)
            }
            "set_size" => {
                self.desktop.width = ev
                    .first()
                    .and_then(|v| v.as_f64())
                    .map(|f| f as i32)
                    .unwrap_or(1280);
                self.desktop.height = ev
                    .get(1)
                    .and_then(|v| v.as_f64())
                    .map(|f| f as i32)
                    .unwrap_or(820);
                Ok(SignalValue::Null)
            }
            "minimize" => {
                self.desktop.minimized = true;
                Ok(SignalValue::Null)
            }
            "maximize" => {
                let next = ev
                    .first()
                    .map(|v| v.is_truthy())
                    .unwrap_or(!self.desktop.maximized);
                self.desktop.maximized = next;
                Ok(SignalValue::Null)
            }
            "set_fullscreen" => {
                self.desktop.fullscreen = ev.first().map(|v| v.is_truthy()).unwrap_or(false);
                Ok(SignalValue::Null)
            }
            "set_always_on_top" => {
                self.desktop.always_on_top = ev.first().map(|v| v.is_truthy()).unwrap_or(false);
                Ok(SignalValue::Null)
            }
            "window_info" => {
                let mut m = BTreeMap::new();
                m.insert("width".to_string(), SignalValue::I32(self.desktop.width));
                m.insert("height".to_string(), SignalValue::I32(self.desktop.height));
                m.insert(
                    "maximized".to_string(),
                    SignalValue::Bool(self.desktop.maximized),
                );
                m.insert(
                    "fullscreen".to_string(),
                    SignalValue::Bool(self.desktop.fullscreen),
                );
                m.insert(
                    "platform".to_string(),
                    SignalValue::Str("sim".to_string()),
                );
                Ok(SignalValue::Map(m))
            }
            "open_external" => {
                let target = ev.first().map(|v| v.to_string()).unwrap_or_default();
                if target.trim().is_empty() {
                    Ok(SignalValue::Bool(false))
                } else {
                    self.desktop.opened_external.push(target);
                    Ok(SignalValue::Bool(true))
                }
            }
            "secret_set" => {
                let svc = ev.first().map(|v| v.to_string()).unwrap_or_default();
                let acc = ev.get(1).map(|v| v.to_string()).unwrap_or_default();
                let val = ev.get(2).map(|v| v.to_string()).unwrap_or_default();
                if svc.trim().is_empty() || acc.trim().is_empty() {
                    return Err("secret_error: invalid key".to_string());
                }
                self.desktop.secrets.insert(format!("{svc}:{acc}"), val);
                Ok(SignalValue::Bool(true))
            }
            "secret_get" => {
                let svc = ev.first().map(|v| v.to_string()).unwrap_or_default();
                let acc = ev.get(1).map(|v| v.to_string()).unwrap_or_default();
                let key = format!("{svc}:{acc}");
                Ok(SignalValue::Str(
                    self.desktop.secrets.get(&key).cloned().unwrap_or_default(),
                ))
            }
            "secret_del" => {
                let svc = ev.first().map(|v| v.to_string()).unwrap_or_default();
                let acc = ev.get(1).map(|v| v.to_string()).unwrap_or_default();
                let key = format!("{svc}:{acc}");
                Ok(SignalValue::Bool(self.desktop.secrets.remove(&key).is_some()))
            }
            "list_printers" => Ok(SignalValue::List(
                self.desktop
                    .printers
                    .iter()
                    .map(|p| SignalValue::Str(p.clone()))
                    .collect(),
            )),
            "print_pdf" => {
                let path = ev.first().map(|v| v.to_string()).unwrap_or_default();
                let printer = ev
                    .get(1)
                    .map(|v| v.to_string())
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| self.desktop.printers.first().cloned())
                    .unwrap_or_default();
                if path.trim().is_empty() {
                    return Err("print_failed: invalid path".to_string());
                }
                self.desktop
                    .printed_jobs
                    .push(json!({ "path": path, "printer": printer }));
                Ok(SignalValue::Bool(true))
            }
            "open_window" => {
                let title = ev.first().map(|v| v.to_string()).unwrap_or_default();
                let route = ev.get(1).map(|v| v.to_string()).unwrap_or_default();
                let width = ev.get(2).and_then(|v| v.as_f64()).map(|f| f as i32).unwrap_or(960);
                let height = ev.get(3).and_then(|v| v.as_f64()).map(|f| f as i32).unwrap_or(680);
                self.desktop.opened_windows.push(json!({
                    "title": title,
                    "route": route,
                    "width": width,
                    "height": height
                }));
                Ok(SignalValue::Bool(true))
            }
            "quit" => {
                self.desktop.quit_requested = true;
                Ok(SignalValue::Null)
            }
            other => Err(format!("unknown aion/desktop method `{alias}.{other}`")),
        }
    }

    fn invoke_offline(
        &mut self,
        alias: &str,
        method: &str,
        args: &[Expr],
        locals: &BTreeMap<String, SignalValue>,
    ) -> Result<SignalValue, String> {
        let ev: Vec<SignalValue> = args
            .iter()
            .map(|a| self.signals.eval_expr(a, locals))
            .collect();
        let ev_json: Vec<Value> = ev
            .iter()
            .map(|v| serde_json::to_value(v).unwrap_or(Value::Null))
            .collect();
        let alias_key = format!("{alias}.{method}");
        self.ext_calls.push(json!({
            "call": alias_key,
            "module": "aion/offline",
            "args": ev_json
        }));
        self.trace.push(format!("OFFLINE {alias_key}"));

        // Allow optional ext_mocks override (e.g. simulating 403/409/500 during queue_drain).
        if let Some(reply) = self
            .ext_mocks
            .take_reply(&alias_key, Some("aion/offline.queue_drain").filter(|_| method == "queue_drain"))
        {
            if let Some(err_msg) = reply.get("$err").and_then(Value::as_str) {
                return Err(err_msg.to_string());
            }
            return Ok(json_to_signal_value(&reply));
        }

        let arg_str = |idx: usize| -> String {
            ev.get(idx).map(|v| v.to_string()).unwrap_or_default()
        };
        let cid = {
            let raw = arg_str(0);
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                "default".to_string()
            } else {
                trimmed.to_string()
            }
        };

        match method {
            "is_online" => Ok(SignalValue::Bool(self.offline.online)),
            "cache_set" => {
                let key = arg_str(1);
                let val = arg_str(2);
                if key.is_empty() {
                    return Ok(SignalValue::Bool(false));
                }
                self.offline
                    .cache
                    .entry(cid)
                    .or_default()
                    .insert(key, val);
                Ok(SignalValue::Bool(true))
            }
            "cache_get" => {
                let key = arg_str(1);
                let found = self
                    .offline
                    .cache
                    .get(&cid)
                    .and_then(|b| b.get(&key))
                    .cloned()
                    .unwrap_or_default();
                Ok(SignalValue::Str(found))
            }
            "cache_del" => {
                let key = arg_str(1);
                if let Some(b) = self.offline.cache.get_mut(&cid) {
                    b.remove(&key);
                }
                Ok(SignalValue::Bool(true))
            }
            "cache_clear" => {
                self.offline.cache.remove(&cid);
                Ok(SignalValue::Bool(true))
            }
            "queue_push" => {
                let id_raw = arg_str(1);
                let http_method = {
                    let m = arg_str(2).trim().to_ascii_uppercase();
                    if m.is_empty() { "POST".to_string() } else { m }
                };
                let path = arg_str(3).trim().to_string();
                let payload_b64 = arg_str(4);
                let content_type = {
                    let ct = arg_str(5).trim().to_string();
                    if ct.is_empty() {
                        "application/x-protobuf".to_string()
                    } else {
                        ct
                    }
                };
                if path.is_empty() {
                    return Err("bad_request: queue_push requires path".to_string());
                }
                let next_idx = self.offline.queues.get(&cid).map(|q| q.len()).unwrap_or(0) + 1;
                let id = if id_raw.trim().is_empty() {
                    format!("q_{next_idx}")
                } else {
                    id_raw.trim().to_string()
                };
                let item = json!({
                    "id": id,
                    "cid": cid,
                    "method": http_method,
                    "path": path,
                    "payload_b64": payload_b64,
                    "content_type": content_type,
                    "created_at": format!("{}", self.offline.now_ms),
                    "retries": 0,
                    "last_error": ""
                });
                self.offline
                    .queues
                    .entry(cid)
                    .or_default()
                    .push(item.clone());
                Ok(json_to_signal_value(&item))
            }
            "queue_list" => {
                let list = self.offline.queues.get(&cid).cloned().unwrap_or_default();
                Ok(json_to_signal_value(&Value::Array(list)))
            }
            "queue_count" => {
                let cnt = self.offline.queues.get(&cid).map(|q| q.len()).unwrap_or(0);
                Ok(SignalValue::I32(cnt as i32))
            }
            "queue_remove" => {
                let id = arg_str(1);
                let mut removed = false;
                if let Some(q) = self.offline.queues.get_mut(&cid) {
                    let before = q.len();
                    q.retain(|it| it.get("id").and_then(Value::as_str) != Some(id.as_str()));
                    removed = q.len() != before;
                }
                Ok(SignalValue::Bool(removed))
            }
            "queue_fail" => {
                let id = arg_str(1);
                let err_msg = arg_str(2);
                let mut updated = false;
                if let Some(q) = self.offline.queues.get_mut(&cid) {
                    for it in q.iter_mut() {
                        if it.get("id").and_then(Value::as_str) == Some(id.as_str()) {
                            let cur = it.get("retries").and_then(Value::as_i64).unwrap_or(0);
                            if let Some(obj) = it.as_object_mut() {
                                obj.insert("retries".to_string(), json!(cur + 1));
                                obj.insert("last_error".to_string(), Value::String(err_msg.clone()));
                                updated = true;
                            }
                        }
                    }
                }
                Ok(SignalValue::Bool(updated))
            }
            "queue_clear" => {
                self.offline.queues.remove(&cid);
                Ok(SignalValue::Bool(true))
            }
            "queue_drain" => {
                if !self.offline.online {
                    let mut remaining_items =
                        self.offline.queues.get(&cid).cloned().unwrap_or_default();
                    let failed = if let Some(first) = remaining_items.first_mut() {
                        let cur = first.get("retries").and_then(Value::as_i64).unwrap_or(0);
                        if let Some(obj) = first.as_object_mut() {
                            obj.insert("retries".to_string(), json!(cur + 1));
                            obj.insert("last_error".to_string(), json!("Sin conexión"));
                        }
                        self.offline.queues.insert(cid.clone(), remaining_items.clone());
                        1
                    } else {
                        0
                    };
                    let res = json!({
                        "processed": 0,
                        "succeeded": 0,
                        "failed": failed,
                        "conflicts": 0,
                        "remaining": remaining_items.len(),
                        "items": remaining_items
                    });
                    return Ok(json_to_signal_value(&res));
                }
                let drained = self.offline.queues.remove(&cid).unwrap_or_default();
                let count = drained.len() as i32;
                let res = json!({
                    "processed": count,
                    "succeeded": count,
                    "failed": 0,
                    "conflicts": 0,
                    "remaining": 0,
                    "items": []
                });
                Ok(json_to_signal_value(&res))
            }
            other => Err(format!("unknown aion/offline method `{other}`")),
        }
    }

    fn invoke_fs(
        &mut self,
        alias: &str,
        method: &str,
        args: &[Expr],
        locals: &BTreeMap<String, SignalValue>,
    ) -> Result<SignalValue, String> {
        let ev: Vec<SignalValue> = args
            .iter()
            .map(|a| self.signals.eval_expr(a, locals))
            .collect();
        self.trace.push(format!("FS {alias}.{method}"));
        let check_path = |p: &str| -> Result<(), String> {
            if p.is_empty() || p.contains('\0') || p.split(['/', '\\']).any(|seg| seg == "..") {
                Err("path_traversal".to_string())
            } else {
                Ok(())
            }
        };
        match method {
            "read_text" => {
                let path = ev.first().map(|v| v.to_string()).unwrap_or_default();
                check_path(&path)?;
                let txt = self
                    .vfs
                    .get(&path)
                    .cloned()
                    .ok_or_else(|| format!("fs `{alias}.read_text` not_found: {path}"))?;
                Ok(SignalValue::Str(txt))
            }
            "write_text" => {
                let path = ev.first().map(|v| v.to_string()).unwrap_or_default();
                let content = ev.get(1).map(|v| v.to_string()).unwrap_or_default();
                check_path(&path)?;
                self.vfs.insert(path, content);
                Ok(SignalValue::Null)
            }
            "append_line" => {
                let path = ev.first().map(|v| v.to_string()).unwrap_or_default();
                let line = ev.get(1).map(|v| v.to_string()).unwrap_or_default();
                check_path(&path)?;
                let entry = self.vfs.entry(path).or_default();
                entry.push_str(&line);
                entry.push('\n');
                Ok(SignalValue::Null)
            }
            "exists" => {
                let path = ev.first().map(|v| v.to_string()).unwrap_or_default();
                check_path(&path)?;
                Ok(SignalValue::Bool(self.vfs.contains_key(&path)))
            }
            "read_csv" => {
                let path = ev.first().map(|v| v.to_string()).unwrap_or_default();
                check_path(&path)?;
                let raw = self
                    .vfs
                    .get(&path)
                    .cloned()
                    .ok_or_else(|| format!("fs `{alias}.read_csv` not_found: {path}"))?;
                let mut lines = raw.lines().filter(|l| !l.trim().is_empty());
                let Some(hdr_line) = lines.next() else {
                    return Ok(SignalValue::List(Vec::new()));
                };
                let headers: Vec<String> = hdr_line.split(',').map(|s| s.trim().to_string()).collect();
                let mut rows = Vec::new();
                for l in lines {
                    let cols: Vec<&str> = l.split(',').collect();
                    let mut m = BTreeMap::new();
                    for (i, h) in headers.iter().enumerate() {
                        m.insert(
                            h.clone(),
                            SignalValue::Str(cols.get(i).copied().unwrap_or("").to_string()),
                        );
                    }
                    rows.push(SignalValue::Map(m));
                }
                Ok(SignalValue::List(rows))
            }
            "write_csv" => {
                let path = ev.first().map(|v| v.to_string()).unwrap_or_default();
                check_path(&path)?;
                let headers: Vec<String> = match ev.get(1) {
                    Some(SignalValue::List(l)) => l.iter().map(|v| v.to_string()).collect(),
                    _ => Vec::new(),
                };
                let rows: Vec<SignalValue> = match ev.get(2) {
                    Some(SignalValue::List(l)) => l.clone(),
                    _ => Vec::new(),
                };
                let mut out = headers.join(",");
                out.push('\n');
                for r in &rows {
                    if let SignalValue::Map(m) = r {
                        let line = headers
                            .iter()
                            .map(|h| m.get(h).map(|v| v.to_string()).unwrap_or_default())
                            .collect::<Vec<_>>()
                            .join(",");
                        out.push_str(&line);
                        out.push('\n');
                    }
                }
                self.vfs.insert(path, out);
                Ok(SignalValue::I32(rows.len() as i32))
            }
            other => Err(format!("unknown aion/fs method `{alias}.{other}`")),
        }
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
        ExtValue::Bytes(b) => SignalValue::List(b.iter().map(|x| SignalValue::I32(*x as i32)).collect()),
        ExtValue::Void => SignalValue::Null,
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

/// Executes a declarative `#TEST_<name>:UI` block directly against a fresh deterministic
/// `SimContext`, supporting `provide ext`, `provide ext_once`, `provide clock`, `provide fs`,
/// `provide env`, `tap`, `change`, `tick`, `nav`, `run`, `set`, `mock ext`, and `assert` steps.
pub fn run_ui_test_steps(
    program: &Program,
    steps: &[aion_ast::TestStmt],
) -> Result<(), String> {
    let lowered = aion_ir::LoweredProgram::for_simulator(program).map_err(|diags| {
        diags
            .first()
            .map(|d| d.message.clone())
            .unwrap_or_else(|| "IR lowering failed".to_string())
    })?;
    let expanded = lowered.into_program();
    run_ui_test_steps_expanded(&expanded, steps, &BTreeMap::new())
}

fn run_ui_test_steps_expanded(
    expanded: &Program,
    steps: &[aion_ast::TestStmt],
    initial_locals: &BTreeMap<String, SignalValue>,
) -> Result<(), String> {
    // Pre-apply leading declarative `provide` statements before initializing signals and `@init`
    // so `NOW()`, initial `fs` reads, and `@init` `#EXT` calls see deterministic handlers.
    let mut initial_now_val: Option<Value> = None;
    let mut initial_ext_mocks = SimExtMocks::default();
    let mut initial_vfs: BTreeMap<String, String> = BTreeMap::new();
    let mut pre_applied_count = 0usize;
    for step in steps {
        match step {
            aion_ast::TestStmt::Forall { .. } => {
                pre_applied_count += 1;
            }
            aion_ast::TestStmt::ProvideClock { value, .. } => {
                initial_now_val = Some(crate::test_runner::eval_const_expr_to_json(value));
                pre_applied_count += 1;
            }
            aion_ast::TestStmt::MockExt { target, value, once, .. } => {
                let val = crate::test_runner::eval_const_expr_to_json(value);
                if *once {
                    initial_ext_mocks
                        .queues
                        .entry(target.clone())
                        .or_default()
                        .push_back(val);
                } else {
                    initial_ext_mocks.sticky.insert(target.clone(), val);
                }
                pre_applied_count += 1;
            }
            aion_ast::TestStmt::ProvideFs { path, content, .. } => {
                let val = crate::test_runner::eval_const_expr_to_json(content);
                let text = match val {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                initial_vfs.insert(path.clone(), text);
                pre_applied_count += 1;
            }
            aion_ast::TestStmt::ProvideEnv { .. } => {
                pre_applied_count += 1;
            }
            _ => break,
        }
    }

    let now_ms = resolve_sim_now_ms(initial_now_val.as_ref())?;
    let mut signals = SignalStore::from_program_with_now(expanded, Some(now_ms));
    let mut signal_types: BTreeMap<NodeId, AionType> = BTreeMap::new();
    let mut active_route: Option<NodeId> = None;
    let mut sqlite_dbs: BTreeMap<String, SqlitePlugin> = BTreeMap::new();
    let mut desktop_aliases: BTreeSet<String> = BTreeSet::new();
    let mut fs_aliases: BTreeSet<String> = BTreeSet::new();
    let mut offline_aliases: BTreeSet<String> = BTreeSet::new();
    let mut ext_aliases: BTreeMap<String, String> = BTreeMap::new();

    for node in &expanded.nodes {
        match &node.kind {
            NodeKind::Signal(s) => {
                signal_types.insert(node.id.clone(), s.ty.clone());
            }
            NodeKind::Ext(e) => {
                if e.module_id == "aion/sqlite" {
                    sqlite_dbs.insert(e.alias.clone(), SqlitePlugin::new());
                } else if e.module_id == "aion/desktop" {
                    desktop_aliases.insert(e.alias.clone());
                } else if e.module_id == "aion/fs" {
                    fs_aliases.insert(e.alias.clone());
                } else if e.module_id == "aion/offline" {
                    offline_aliases.insert(e.alias.clone());
                    ext_aliases.insert(e.alias.clone(), e.module_id.clone());
                } else {
                    ext_aliases.insert(e.alias.clone(), e.module_id.clone());
                }
            }
            NodeKind::Ui(ui) if ui.widget == "ROUTER" && active_route.is_none() => {
                if let Some(UiArg::NodeRef(init)) = ui.get_arg("initial", 0) {
                    active_route = Some(init.clone());
                }
            }
            _ => {}
        }
    }

    let mut ctx = SimContext {
        program: expanded,
        signals: &mut signals,
        signal_types: &signal_types,
        sqlite_dbs,
        desktop_aliases,
        fs_aliases,
        offline_aliases,
        offline: SimOfflineState::from_args(None, now_ms as i64),
        ext_aliases,
        ext_mocks: initial_ext_mocks,
        ext_calls: Vec::new(),
        desktop: SimDesktopState::from_args(None),
        vfs: initial_vfs,
        active_route,
        toasts: Vec::new(),
        beeps: 0,
        notifications: Vec::new(),
        rt_ticks: 0,
        rt_faults: 0,
        rt_overruns: 0,
        rt_time_us: 0,
        rt_dt_s: 0.001,
        trace: Vec::new(),
        deferred_entries: BTreeMap::new(),
        deferred_depends: BTreeMap::new(),
        module_mocks: BTreeMap::new(),
    };

    ctx.dispatch_global_event("init")?;

    for (idx, step) in steps.iter().enumerate() {
        if idx < pre_applied_count {
            continue;
        }
        match step {
            aion_ast::TestStmt::Forall { .. } => {}
            aion_ast::TestStmt::Tap { node, index, .. } => {
                let step_json = match index {
                    Some(i) => json!({ "tap": node.as_str(), "index": i }),
                    None => json!({ "tap": node.as_str() }),
                };
                ctx.exec_step(idx, &step_json)?;
            }
            aion_ast::TestStmt::Change { node, value, .. } => {
                let val = ctx.signals.eval_expr(value, initial_locals);
                let step_json = json!({ "change": node.as_str(), "value": serde_json::to_value(&val).unwrap_or(Value::Null) });
                ctx.exec_step(idx, &step_json)?;
            }
            aion_ast::TestStmt::Tick { count, .. } => {
                let step_json = json!({ "tick": count });
                ctx.exec_step(idx, &step_json)?;
            }
            aion_ast::TestStmt::Nav { target, .. } => {
                let step_json = json!({ "nav": target.as_str() });
                ctx.exec_step(idx, &step_json)?;
            }
            aion_ast::TestStmt::Run { action, args, .. } => {
                ctx.run_action_node(action, args, initial_locals, 0)?;
            }
            aion_ast::TestStmt::Set { signal, value, .. } => {
                let val = ctx.signals.eval_expr(value, initial_locals);
                let coerced = ctx.coerce_for_signal(signal, val);
                ctx.signals
                    .set(signal, coerced)
                    .map_err(|e| format!("step #{idx}: {e}"))?;
            }
            aion_ast::TestStmt::MockExt { target, value, once, .. } => {
                let val = crate::test_runner::eval_const_expr_to_json(value);
                if *once {
                    ctx.ext_mocks.queues.entry(target.clone()).or_default().push_back(val);
                } else {
                    ctx.ext_mocks.sticky.insert(target.clone(), val);
                }
            }
            aion_ast::TestStmt::ProvideClock { value, .. } => {
                let val = crate::test_runner::eval_const_expr_to_json(value);
                let ms = resolve_sim_now_ms(Some(&val))
                    .map_err(|e| format!("step #{idx}: {e}"))?;
                ctx.signals.set_now_ms(Some(ms));
                ctx.offline.now_ms = ms as i64;
            }
            aion_ast::TestStmt::ProvideFs { path, content, .. } => {
                let val = ctx.signals.eval_expr(content, initial_locals);
                ctx.vfs.insert(path.clone(), val.to_string());
            }
            aion_ast::TestStmt::ProvideEnv { .. } => {}
            aion_ast::TestStmt::Assert { expr, .. } => {
                let res = ctx.signals.eval_expr(expr, initial_locals);
                if !res.is_truthy() {
                    return Err(format!(
                        "step #{idx} (line {}): assertion failed (evaluated to `{res}`)",
                        expr.span.line
                    ));
                }
            }
            aion_ast::TestStmt::ApiCall { .. } => {
                return Err(format!(
                    "step #{idx}: `call` is only valid inside `#TEST_*:API` blocks"
                ));
            }
        }
    }

    Ok(())
}

/// Result of executing a deterministic `#TEST_<name>:PROP[cases:N, seed:S]` block.
#[derive(Debug, Clone)]
pub struct PropTestReport {
    pub cases_run: usize,
    pub seed: u64,
    pub passed: bool,
    pub error: Option<String>,
    pub counterexample: Option<BTreeMap<String, Value>>,
    pub shrink_steps: usize,
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn gen_range_i64(&mut self, lo: i64, hi: i64) -> i64 {
        if lo >= hi {
            return lo;
        }
        let span = (hi as i128 - lo as i128) as u128 + 1;
        let r = (self.next_u64() as u128) % span;
        (lo as i128 + r as i128) as i64
    }

    fn gen_f64_unit(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }
}

fn eval_constraint_num(expr: &Expr) -> Option<f64> {
    match &expr.kind {
        ExprKind::Int(n) => Some(*n as f64),
        ExprKind::Float(f) => Some(*f),
        ExprKind::Binary {
            op: BinaryOp::Sub,
            left,
            right,
        } => Some(eval_constraint_num(left)? - eval_constraint_num(right)?),
        _ => None,
    }
}

fn prop_int_bounds(field: &aion_ast::FieldDef, unsigned: bool) -> (i64, i64) {
    let mut min_v: Option<i64> = None;
    let mut max_v: Option<i64> = None;
    for c in &field.constraints {
        if c.key == "min" {
            min_v = eval_constraint_num(&c.value).map(|v| v.ceil() as i64);
        } else if c.key == "max" {
            max_v = eval_constraint_num(&c.value).map(|v| v.floor() as i64);
        }
    }
    let (mut lo, mut hi) = match (min_v, max_v) {
        (Some(a), Some(b)) => (a, b),
        (Some(a), None) => (a, a.saturating_add(200)),
        (None, Some(b)) => (if unsigned { 0 } else { b.saturating_sub(200) }, b),
        (None, None) => {
            if unsigned {
                (0, 200)
            } else {
                (-100, 100)
            }
        }
    };
    if unsigned && lo < 0 {
        lo = 0;
    }
    if hi < lo {
        hi = lo;
    }
    (lo, hi)
}

fn prop_float_bounds(field: &aion_ast::FieldDef) -> (f64, f64) {
    let mut min_v: Option<f64> = None;
    let mut max_v: Option<f64> = None;
    for c in &field.constraints {
        if c.key == "min" {
            min_v = eval_constraint_num(&c.value);
        } else if c.key == "max" {
            max_v = eval_constraint_num(&c.value);
        }
    }
    let (lo, mut hi) = match (min_v, max_v) {
        (Some(a), Some(b)) => (a, b),
        (Some(a), None) => (a, a + 200.0),
        (None, Some(b)) => (b - 200.0, b),
        (None, None) => (-100.0, 100.0),
    };
    if hi < lo {
        hi = lo;
    }
    (lo, hi)
}

fn prop_str_bounds(field: &aion_ast::FieldDef) -> (usize, usize) {
    let mut min_len: usize = 0;
    let mut max_len: Option<usize> = None;
    for c in &field.constraints {
        if c.key == "min_len" {
            if let Some(v) = eval_constraint_num(&c.value) {
                min_len = v.max(0.0) as usize;
            }
        } else if c.key == "max_len" {
            if let Some(v) = eval_constraint_num(&c.value) {
                max_len = Some(v.max(0.0) as usize);
            }
        }
    }
    let hi = max_len.unwrap_or_else(|| min_len.max(16)).max(min_len);
    (min_len, hi.min(64))
}

fn gen_prop_value(
    field: &aion_ast::FieldDef,
    expanded: &Program,
    case_idx: usize,
    rng: &mut SplitMix64,
) -> Result<SignalValue, String> {
    match &field.ty {
        AionType::I32 | AionType::I64 => {
            let (lo, hi) = prop_int_bounds(field, false);
            let v = match case_idx {
                0 => lo,
                1 => hi,
                2 => 0i64.clamp(lo, hi),
                3 => 1i64.clamp(lo, hi),
                4 => (-1i64).clamp(lo, hi),
                _ => rng.gen_range_i64(lo, hi),
            };
            Ok(SignalValue::I32(v.clamp(i32::MIN as i64, i32::MAX as i64) as i32))
        }
        AionType::U32 | AionType::U64 => {
            let (lo, hi) = prop_int_bounds(field, true);
            let v = match case_idx {
                0 => lo,
                1 => hi,
                2 => 0i64.clamp(lo, hi),
                3 => 1i64.clamp(lo, hi),
                _ => rng.gen_range_i64(lo, hi),
            };
            Ok(SignalValue::I32(v.clamp(0, i32::MAX as i64) as i32))
        }
        AionType::F64 => {
            let (lo, hi) = prop_float_bounds(field);
            let v = match case_idx {
                0 => lo,
                1 => hi,
                2 => 0.0f64.clamp(lo, hi),
                3 => 1.0f64.clamp(lo, hi),
                _ => {
                    let raw = lo + rng.gen_f64_unit() * (hi - lo);
                    ((raw * 1000.0).round() / 1000.0).clamp(lo, hi)
                }
            };
            Ok(SignalValue::F64(v))
        }
        AionType::Bool => {
            let b = match case_idx {
                0 => false,
                1 => true,
                _ => (rng.next_u64() & 1) == 1,
            };
            Ok(SignalValue::Bool(b))
        }
        AionType::Str => {
            let (lo, hi) = prop_str_bounds(field);
            let s = match case_idx {
                0 => "a".repeat(lo),
                1 => "z".repeat(hi.min(32)),
                _ => {
                    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_-";
                    let len = rng.gen_range_i64(lo as i64, hi as i64) as usize;
                    let mut out = String::with_capacity(len);
                    for _ in 0..len {
                        let ch = ALPHABET[(rng.next_u64() as usize) % ALPHABET.len()] as char;
                        out.push(ch);
                    }
                    out
                }
            };
            Ok(SignalValue::Str(s))
        }
        AionType::EnumRef(enum_id) => {
            let Some(node) = expanded.get(enum_id) else {
                return Err(format!("unknown enum `{enum_id}` in `forall`"));
            };
            let NodeKind::Enum(en) = &node.kind else {
                return Err(format!("`{enum_id}` is not an `#E` enum"));
            };
            if en.variants.is_empty() {
                return Err(format!("enum `{enum_id}` has no variants"));
            }
            let idx = if case_idx < en.variants.len() {
                case_idx
            } else {
                (rng.next_u64() as usize) % en.variants.len()
            };
            Ok(SignalValue::Str(en.variants[idx].clone()))
        }
        other => Err(format!(
            "unsupported `forall` generator type `{other}` for `{}`",
            field.name
        )),
    }
}

fn shrink_prop_candidates(
    field: &aion_ast::FieldDef,
    current: &SignalValue,
    expanded: &Program,
) -> Vec<SignalValue> {
    let mut out: Vec<SignalValue> = Vec::new();
    match (&field.ty, current) {
        (AionType::I32 | AionType::I64 | AionType::U32 | AionType::U64, SignalValue::I32(cur)) => {
            let unsigned = matches!(field.ty, AionType::U32 | AionType::U64);
            let (lo, hi) = prop_int_bounds(field, unsigned);
            let cur_i = *cur as i64;
            let origin = 0i64.clamp(lo, hi);
            if cur_i == origin {
                return out;
            }
            let diff = cur_i - origin;
            let mut raw = vec![
                origin,
                lo,
                origin + diff / 2,
                origin + (diff * 3) / 4,
                cur_i - diff.signum(),
            ];
            raw.sort_by_key(|v| (v - origin).abs());
            raw.dedup();
            for cand in raw {
                let c = cand.clamp(lo, hi);
                if c != cur_i && (c - origin).abs() < (cur_i - origin).abs() {
                    out.push(SignalValue::I32(c.clamp(i32::MIN as i64, i32::MAX as i64) as i32));
                }
            }
        }
        (AionType::F64, SignalValue::F64(cur)) => {
            let (lo, hi) = prop_float_bounds(field);
            let origin = 0.0f64.clamp(lo, hi);
            if (*cur - origin).abs() < 1e-6 {
                return out;
            }
            let diff = *cur - origin;
            let cands = [
                origin,
                cur.trunc().clamp(lo, hi),
                (origin + diff * 0.5).clamp(lo, hi),
                (*cur - diff.signum()).clamp(lo, hi),
            ];
            for c in cands {
                if (c - *cur).abs() > 1e-6 && (c - origin).abs() < (*cur - origin).abs() {
                    out.push(SignalValue::F64(c));
                }
            }
        }
        (AionType::Bool, SignalValue::Bool(true)) => {
            out.push(SignalValue::Bool(false));
        }
        (AionType::Str, SignalValue::Str(s)) => {
            let (lo, _) = prop_str_bounds(field);
            if s.len() > lo {
                if lo == 0 {
                    out.push(SignalValue::Str(String::new()));
                }
                let mid = (s.len() / 2).max(lo);
                if mid < s.len() {
                    out.push(SignalValue::Str(s.chars().take(mid).collect()));
                }
                out.push(SignalValue::Str(s.chars().take(s.len() - 1).collect()));
                if s.len() > 1 {
                    out.push(SignalValue::Str(s.chars().skip(1).collect()));
                }
            }
            if let Some(pos) = s.chars().position(|c| c != 'a') {
                let mut chars: Vec<char> = s.chars().collect();
                chars[pos] = 'a';
                let simplified: String = chars.into_iter().collect();
                if simplified != *s {
                    out.push(SignalValue::Str(simplified));
                }
            }
        }
        (AionType::EnumRef(enum_id), SignalValue::Str(cur)) => {
            if let Some(NodeKind::Enum(en)) = expanded.get(enum_id).map(|n| &n.kind) {
                if let Some(pos) = en.variants.iter().position(|v| v == cur) {
                    for earlier in &en.variants[..pos] {
                        out.push(SignalValue::Str(earlier.clone()));
                    }
                }
            }
        }
        _ => {}
    }
    out
}

/// Executes a declarative `#TEST_<name>:PROP[cases:N, seed:S]` property-based test block
/// with deterministic SplitMix64 generation, boundary-first sampling, and automatic greedy
/// shrinking of failing counterexamples.
pub fn run_prop_test_steps(
    program: &Program,
    test_node: &aion_ast::TestNode,
) -> PropTestReport {
    let mut cases: usize = 64;
    let mut seed: u64 = 0xA10A_2026_5EED_0001;
    for p in &test_node.props {
        match (p.key.as_str(), &p.value) {
            ("cases", PropValue::Int(n)) if *n >= 1 => cases = (*n as usize).min(10_000),
            ("seed", PropValue::Int(n)) => seed = *n as u64,
            _ => {}
        }
    }

    let lowered = match aion_ir::LoweredProgram::for_simulator(program) {
        Ok(l) => l,
        Err(diags) => {
            let msg = diags
                .first()
                .map(|d| d.message.clone())
                .unwrap_or_else(|| "IR lowering failed".to_string());
            return PropTestReport {
                cases_run: 0,
                seed,
                passed: false,
                error: Some(msg),
                counterexample: None,
                shrink_steps: 0,
            };
        }
    };
    let expanded = lowered.into_program();

    let mut forall_vars: Vec<aion_ast::FieldDef> = Vec::new();
    for step in &test_node.steps {
        if let aion_ast::TestStmt::Forall { vars, .. } = step {
            forall_vars.extend(vars.iter().cloned());
        }
    }

    let mut rng = SplitMix64::new(seed);
    for case_idx in 0..cases {
        let mut assignment: BTreeMap<String, SignalValue> = BTreeMap::new();
        for var in &forall_vars {
            match gen_prop_value(var, &expanded, case_idx, &mut rng) {
                Ok(val) => {
                    assignment.insert(var.name.clone(), val);
                }
                Err(e) => {
                    return PropTestReport {
                        cases_run: case_idx + 1,
                        seed,
                        passed: false,
                        error: Some(e),
                        counterexample: None,
                        shrink_steps: 0,
                    };
                }
            }
        }

        if let Err(mut fail_err) =
            run_ui_test_steps_expanded(&expanded, &test_node.steps, &assignment)
        {
            // Greedy deterministic shrinking toward the minimal failing counterexample.
            let mut shrink_steps = 0usize;
            let mut eval_budget = 256usize;
            loop {
                let mut improved = false;
                for var in &forall_vars {
                    if eval_budget == 0 {
                        break;
                    }
                    let Some(cur_val) = assignment.get(&var.name).cloned() else {
                        continue;
                    };
                    let candidates = shrink_prop_candidates(var, &cur_val, &expanded);
                    for cand in candidates {
                        if eval_budget == 0 {
                            break;
                        }
                        eval_budget -= 1;
                        let mut trial = assignment.clone();
                        trial.insert(var.name.clone(), cand.clone());
                        if let Err(new_err) =
                            run_ui_test_steps_expanded(&expanded, &test_node.steps, &trial)
                        {
                            assignment = trial;
                            fail_err = new_err;
                            shrink_steps += 1;
                            improved = true;
                            break;
                        }
                    }
                }
                if !improved || eval_budget == 0 {
                    break;
                }
            }

            let ce_json: BTreeMap<String, Value> = assignment
                .into_iter()
                .map(|(k, v)| (k, serde_json::to_value(v).unwrap_or(Value::Null)))
                .collect();
            return PropTestReport {
                cases_run: case_idx + 1,
                seed,
                passed: false,
                error: Some(fail_err),
                counterexample: Some(ce_json),
                shrink_steps,
            };
        }
    }

    PropTestReport {
        cases_run: cases,
        seed,
        passed: true,
        error: None,
        counterexample: None,
        shrink_steps: 0,
    }
}

#[cfg(test)]
mod hito_9_1_sim_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sim_executes_enums_coalesce_and_parameterized_actions() {
        let src = r#"
#E_Status:ENUM{Idle, Done}
#S_status:#E_Status = #E_Status.Idle
#S_nick:opt<str> = null
#S_selected:str = ""
#C_display:str = #S_nick ?? "Anon"
#C_is_done:bool = #S_status == #E_Status.Done
#ACT_select(id:str, st:#E_Status, nick:str) {
  #S_selected = id;
  #S_status = st;
  #S_nick = nick
}
#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->RUN(#ACT_select, "item_7", #E_Status.Done, "Ana")
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Go"}
"#;
        let prog = aion_parser::parse_program(src).expect("parse");
        // Verify initial state before tap (`#S_nick ?? "Anon"` -> `"Anon"`).
        let (init_res, init_err) = run_sim(
            &prog,
            &json!({
                "steps": [],
                "assert": {
                    "#S_status": "Idle",
                    "#C_display": "Anon",
                    "#C_is_done": false
                }
            }),
        )
        .expect("initial sim should succeed");
        assert!(!init_err, "initial sim returned error: {init_res}");
        assert_eq!(init_res["ok"], json!(true), "init sim result: {init_res}");

        // Tap button invoking parameterized RUN(#ACT_select, "item_7", #E_Status.Done, "Ana").
        let (res, is_err) = run_sim(
            &prog,
            &json!({
                "steps": [{ "tap": "#N_btn" }],
                "assert": {
                    "#S_selected": "item_7",
                    "#S_status": "Done",
                    "#C_display": "Ana",
                    "#C_is_done": true
                }
            }),
        )
        .expect("sim should succeed");
        assert!(!is_err, "sim returned error: {res}");
    assert_eq!(res["ok"], json!(true), "sim result: {res}");
    }

    #[test]
    fn simulates_rt_job_ticks_and_on_fault_estop() {
        let src = r#"
#EXT:imu = "aion/imu@1.0"
#FN_pid_step(err:f64, kp:f64) -> f64 {
  let u = CLAMP(err * kp, -1.0, 1.0)
  u -> RET
}
#FN_estop(code:i32) -> void {
  imu.write_pwm(0, 0.0)
}
#JOB_ctrl:RT[hz:500, deadline_us:800, watchdog_ms:5, core:1, priority:20, on_fault:#FN_estop] {
  let gyro = imu.read_gyro() ? ERR(1, "imu_timeout")
  let cmd = #FN_pid_step(0.0 - gyro, 0.5)
  imu.write_pwm(0, cmd)
}
"#;
        let prog = aion_parser::parse_program(src).expect("parse rt sim");
        let (res, is_err) = run_sim(
            &prog,
            &json!({
                "ext_mocks": {
                    "imu.read_gyro": [0.4, 0.2, { "$err": "sensor_disconnect" }]
                },
                "steps": [
                    { "rt_step": "#JOB_ctrl", "ticks": 3 }
                ],
                "assert": {
                    "rt_ticks": 2,
                    "rt_faults": 1,
                    "rt_time_us": 4000
                }
            }),
        )
        .expect("rt sim should succeed");
        assert!(!is_err, "rt sim failed assertions: {res}");
        assert_eq!(res["ok"], json!(true));
        // 2 normal ticks wrote -0.2 and -0.1, then tick 3 faulted and on_fault:#FN_estop wrote 0.0
        let pwm_calls: Vec<&Value> = res["ext_calls"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["method"] == "write_pwm")
            .collect();
        assert_eq!(pwm_calls.len(), 3, "expected 2 control + 1 estop pwm writes: {pwm_calls:?}");
        assert_eq!(pwm_calls[2]["args"], json!([0, 0.0]));
    }

    #[test]
    fn sim_executes_for_in_loops_locals_and_parameterized_run_by_reference() {
        let src = r##"
#M_Sale:Sale{customer:str, total:f64, paid:bool}
#S_sales:list<#M_Sale> = []
#S_rows:list<map<str, any>> = []
#S_paid_total:f64 = 0.0
#S_bonus:f64 = 0.0

#ACT_add_bonus(mult:f64) {
  #S_bonus = #S_paid_total * mult
}

#ACT_rebuild {
  let mut rows = []
  let mut acc = 0.0
  for sale, idx in #S_sales {
    if sale.paid {
      acc = acc + sale.total
      rows = LIST_PUSH(rows, { idx: idx, name: sale.customer, total: sale.total })
    }
  }
  #S_rows = rows
  #S_paid_total = acc
  RUN(#ACT_add_bonus, 0.1)
}

#N_root:ROOT[w:100%, h:100%]{#N_btn}
#N_btn:BTN[w:120, h:40, r:8, bg:#2563EB]{#N_lbl} @tap->RUN(#ACT_rebuild)
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Calc"}
"##;
        let prog = aion_parser::parse_program(src).expect("parse program");
        let (res, is_err) = run_sim(
            &prog,
            &json!({
                "seed": {
                    "#S_sales": [
                        { "customer": "Ana", "total": 100.0, "paid": true },
                        { "customer": "Bob", "total": 250.0, "paid": false },
                        { "customer": "Cid", "total": 50.0, "paid": true }
                    ]
                },
                "steps": [
                    { "tap": "#N_btn" }
                ],
                "assert": {
                    "#S_paid_total": 150.0,
                    "#S_bonus": 15.0
                }
            }),
        )
        .expect("sim should succeed");
        assert!(!is_err, "sim failed: {res}");
        assert_eq!(res["signals"]["#S_rows"].as_array().unwrap().len(), 2);
        assert_eq!(res["signals"]["#S_rows"][0]["name"], json!("Ana"));
        assert_eq!(res["signals"]["#S_rows"][1]["idx"], json!(2));
    }

    #[test]
    fn offline_ext_cache_cid_isolation_and_fifo_queue_drain() {
        let src = r#"
#EXT:off = "aion/offline@1.0"

#S_online:bool = true
#S_cache_a:str = ""
#S_cache_b:str = ""
#S_q_a:i32 = 0
#S_q_b:i32 = 0
#S_sync_res:@OfflineSyncResult = {processed:0, succeeded:0, failed:0, conflicts:0, remaining:0, items:[]}

#ACT_save_cache {
  off.cache_set("cid_a", "tasks", "{\"tasks\":[{\"id\":\"t1\"}]}");
  off.cache_set("cid_b", "tasks", "{\"tasks\":[{\"id\":\"t2\"}]}");
  #S_cache_a = off.cache_get("cid_a", "tasks");
  #S_cache_b = off.cache_get("cid_b", "tasks")
}

#ACT_enqueue {
  off.queue_push("cid_a", "m1", "POST", "/projects/tasks/newtask", BASE64_ENCODE("{\"name\":\"A\"}"), "application/json");
  off.queue_push("cid_a", "m2", "PUT", "/projects/tasks/updatetask/1", BASE64_ENCODE("{\"name\":\"B\"}"), "application/json");
  off.queue_push("cid_b", "m3", "POST", "/projects/tasks/newtask", BASE64_ENCODE("{\"name\":\"C\"}"), "application/json");
  #S_q_a = off.queue_count("cid_a");
  #S_q_b = off.queue_count("cid_b")
}

#ACT_drain_a {
  #S_sync_res = off.queue_drain("cid_a", "https://api.example.com/v1", "tok", "0");
  #S_q_a = off.queue_count("cid_a");
  #S_q_b = off.queue_count("cid_b")
}

#ACT_clear_a {
  off.cache_clear("cid_a");
  off.queue_clear("cid_a");
  #S_cache_a = off.cache_get("cid_a", "tasks");
  #S_cache_b = off.cache_get("cid_b", "tasks");
  #S_q_a = off.queue_count("cid_a");
  #S_q_b = off.queue_count("cid_b")
}

#N_root:ROOT[w:100%, h:100%, bg:#FFFFFF]{#N_col} @offline->#S_online=off.is_online() @online->{#S_online=off.is_online(); RUN(#ACT_drain_a)} @err->TOAST("err")
#N_col:FLEX[dir:col, gap:8, pad:16]{#N_b1, #N_b2, #N_b3}
#N_b1:BTN[w:140, h:40, r:8, bg:#2563EB]{#N_l1} @tap->RUN(#ACT_save_cache)
#N_l1:TXT[size:14, weight:600, color:#FFFFFF]{"Cache"}
#N_b2:BTN[w:140, h:40, r:8, bg:#2563EB]{#N_l2} @tap->RUN(#ACT_enqueue)
#N_l2:TXT[size:14, weight:600, color:#FFFFFF]{"Queue"}
#N_b3:BTN[w:140, h:40, r:8, bg:#2563EB]{#N_l3} @tap->RUN(#ACT_clear_a)
#N_l3:TXT[size:14, weight:600, color:#FFFFFF]{"Clear"}
"#;
        let prog = aion_parser::parse_program(src).expect("parse offline test");
        let reg = crate::build_registry(None).expect("registry");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "expected 0 errors, got: {:?}", rep.diagnostics);

        let args = json!({
            "online": false,
            "steps": [
                { "tap": "#N_b1" },
                { "tap": "#N_b2" },
                { "set_online": false },
                { "set_online": true }
            ],
            "assert": {
                "#S_online": true,
                "#S_cache_a": "{\"tasks\":[{\"id\":\"t1\"}]}",
                "#S_cache_b": "{\"tasks\":[{\"id\":\"t2\"}]}",
                "#S_sync_res": {
                    "processed": 2,
                    "succeeded": 2,
                    "failed": 0,
                    "conflicts": 0,
                    "remaining": 0,
                    "items": []
                },
                "#S_q_a": 0,
                "#S_q_b": 1
            }
        });
        let (res, is_err) = run_sim(&prog, &args).expect("sim ok");
        assert!(!is_err, "offline sim failed: {res}");

        let args_clear = json!({
            "online": false,
            "steps": [
                { "tap": "#N_b1" },
                { "tap": "#N_b2" },
                { "tap": "#N_b3" }
            ],
            "assert": {
                "#S_cache_a": "",
                "#S_cache_b": "{\"tasks\":[{\"id\":\"t2\"}]}",
                "#S_q_a": 0,
                "#S_q_b": 1
            }
        });
        let (res2, is_err2) = run_sim(&prog, &args_clear).expect("sim clear ok");
        assert!(!is_err2, "offline clear sim failed: {res2}");
    }

    #[test]
    fn sim_base64_large_binary_utf8_invalid_download_and_json_api() {
        let src = r##"
#SRV_api:REMOTE[url:"https://api.example.com", auth:#S_token]
#API_send_email:#SRV_api.POST["/v1/email/send"] IN{to:str, filename:str, content_b64:str} OUT{ok:bool}

#S_token:str = "tok"
#S_large_bin:bytes = []
#S_large_b64:str = ""
#S_large_rt:bytes = []
#S_utf8_b64:str = ""
#S_utf8_rt_b64:str = ""
#S_unpadded_len:i32 = 0
#S_invalid_len:i32 = -1
#S_cer:map<str, any> = {}
#S_email_payload:str = ""
#S_email_ok:bool = false
#S_xml_b64:str = "PD94bWwgdmVyc2lvbj0iMS4wIj8+PGZhY3R1cmEvPg=="

#ACT_roundtrip {
  #S_large_b64 = BASE64_ENCODE(#S_large_bin)
  #S_large_rt = BASE64_DECODE(#S_large_b64)
  #S_utf8_b64 = BASE64_ENCODE("Facturación MX — Año 2026 ¡Éxito! ñÑáéíóú")
  #S_utf8_rt_b64 = BASE64_ENCODE(BASE64_DECODE(#S_utf8_b64))
  #S_unpadded_len = LEN(BASE64_DECODE("  SG9sYQ \n "))
  #S_invalid_len = LEN(BASE64_DECODE("!!!not-valid-base64!!!"))
  #S_email_payload = JSON_STRINGIFY({ to: "sat@erp.mx", filename: "csd.cer", content_b64: BASE64_ENCODE(#S_cer.bytes) })
  DOWNLOAD(BASE64_DECODE(#S_xml_b64), "factura.xml", "application/xml")
}

#N_root:ROOT[w:100%, h:100%]{#N_col}
#N_col:FLEX[dir:col, gap:8, w:100%]{#N_btn_rt, #N_btn_email}
#N_btn_rt:BTN[w:140, h:40, r:8, bg:#2563EB]{#N_lbl_rt} @tap->RUN(#ACT_roundtrip)
#N_lbl_rt:TXT[size:14, weight:600, color:#FFFFFF]{"Roundtrip"}
#N_btn_email:BTN[w:140, h:40, r:8, bg:#059669]{#N_lbl_email} @tap->CALL(#API_send_email, {to:"sat@erp.mx", filename:"csd.cer", content_b64:BASE64_ENCODE(#S_cer.bytes)})=>#S_email_ok=res.ok @err->TOAST("Error")
#N_lbl_email:TXT[size:14, weight:600, color:#FFFFFF]{"Enviar"}
"##;
        // Synthetic >100 KB binary payload (128 KiB, all byte values 0..=255)
        let payload_len = 131_072usize;
        let large_bytes: Vec<u8> = (0..payload_len).map(|i| (i % 256) as u8).collect();
        let expected_large_b64 = aion_ast::stdlib_helpers::base64_encode_bytes(&large_bytes);
        let expected_utf8_b64 =
            aion_ast::stdlib_helpers::base64_encode("Facturación MX — Año 2026 ¡Éxito! ñÑáéíóú");
        let cer_bytes: Vec<u8> = vec![0x30, 0x82, 0x04, 0xAA, 0x00, 0xFF, 0x7F, 0x10];
        let expected_cer_b64 = aion_ast::stdlib_helpers::base64_encode_bytes(&cer_bytes);

        let prog = aion_parser::parse_program(src).expect("parse program");
        let (res, is_err) = run_sim(
            &prog,
            &json!({
                "seed": {
                    "#S_large_bin": large_bytes.iter().map(|&b| b as i32).collect::<Vec<_>>(),
                    "#S_cer": {
                        "name": "csd.cer",
                        "mime": "application/pkix-cert",
                        "bytes": cer_bytes.iter().map(|&b| b as i32).collect::<Vec<_>>()
                    }
                },
                "steps": [
                    { "tap": "#N_btn_rt" },
                    { "tap": "#N_btn_email" }
                ],
                "assert": {
                    "#S_large_b64": expected_large_b64,
                    "#S_utf8_b64": expected_utf8_b64,
                    "#S_utf8_rt_b64": expected_utf8_b64,
                    "#S_unpadded_len": 4,
                    "#S_invalid_len": 0
                }
            }),
        )
        .expect("sim should succeed");
        assert!(!is_err, "sim failed: {res}");

        // Verify exact >100 KB byte-for-byte round-trip
        let rt_arr = res["signals"]["#S_large_rt"]
            .as_array()
            .expect("#S_large_rt array");
        assert_eq!(rt_arr.len(), payload_len);
        for (i, v) in rt_arr.iter().enumerate() {
            assert_eq!(v.as_i64(), Some((i % 256) as i64), "mismatch at byte {i}");
        }

        // Verify DOWNLOAD trace recorded factura.xml and CALL trace recorded #API_send_email
        let trace = res["trace"].as_array().expect("trace array");
        assert!(
            trace.iter().any(|t| t == "DOWNLOAD \"factura.xml\""),
            "expected DOWNLOAD trace, got: {trace:?}"
        );
        assert!(
            trace
                .iter()
                .any(|t| t.as_str().is_some_and(|s| s.contains("#API_send_email"))),
            "expected #API_send_email CALL trace, got: {trace:?}"
        );

        // Verify JSON attachment payload contains exact Base64 of #S_cer.bytes
        let email_json_str = res["signals"]["#S_email_payload"]
            .as_str()
            .expect("#S_email_payload str");
        let email_json: Value =
            serde_json::from_str(email_json_str).expect("valid JSON email payload");
        assert_eq!(email_json["to"], json!("sat@erp.mx"));
        assert_eq!(email_json["filename"], json!("csd.cer"));
        assert_eq!(email_json["content_b64"], json!(expected_cer_b64));

        // Verify all client templates implement platform-safe Base64
        let web_js = include_str!("templates/web_runtime/core.js");
        assert!(web_js.contains("function aionBase64Encode("));
        assert!(web_js.contains("function aionBase64Decode("));
        assert!(web_js.contains("const chunkSize = 8192;"));
        assert!(!web_js.contains("String.fromCharCode(..."));

        let android_tmpl = include_str!("templates/MainActivity.java.tmpl");
        assert!(android_tmpl.contains("import android.util.Base64;"));
        assert!(android_tmpl.contains("Base64.NO_WRAP"));
        assert!(android_tmpl.contains("Base64.DEFAULT"));

        let ios_tmpl = include_str!("templates/AionApp.swift");
        assert!(ios_tmpl.contains("base64EncodedString()"));
        assert!(ios_tmpl.contains(".ignoreUnknownCharacters"));
    }
}
