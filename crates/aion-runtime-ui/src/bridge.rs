use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use aion_ast::{
    ApiNode, EventAction, Expr, ExprKind, HttpMethod, NodeId, NodeKind, Program, PropValue,
};
use aion_ext::ExtValue;
use aion_runtime_net::{json_to_ext_value, ProtoSchema, JSON_MIME, PROTOBUF_MIME};
use async_trait::async_trait;

use crate::signals::{SignalStore, SignalValue};
use crate::UiError;

/// Outgoing HTTP/Protobuf request built by the UI bridge for `CALL(#API..., payload)`.
#[derive(Debug, Clone)]
pub struct UiHttpRequest {
    pub method: HttpMethod,
    pub base_url: String,
    pub path: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

/// Incoming HTTP/Protobuf response delivered to the UI bridge.
#[derive(Debug, Clone)]
pub struct UiHttpResponse {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

/// Pluggable async transport used by [`UiRuntime`] (real `reqwest` or in-memory `axum::Router`).
#[async_trait]
pub trait UiHttpTransport: Send + Sync {
    async fn send(&self, req: UiHttpRequest) -> Result<UiHttpResponse, String>;
}

/// Production HTTP/Protobuf transport backed by `reqwest`.
pub struct ReqwestTransport {
    client: reqwest::Client,
}

impl ReqwestTransport {
    pub fn new() -> Self {
        Self {
            client: reqwest::Client::new(),
        }
    }
}

impl Default for ReqwestTransport {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl UiHttpTransport for ReqwestTransport {
    async fn send(&self, req: UiHttpRequest) -> Result<UiHttpResponse, String> {
        let url = format!("{}{}", req.base_url.trim_end_matches('/'), req.path);
        let method = match req.method {
            HttpMethod::Get => reqwest::Method::GET,
            HttpMethod::Post => reqwest::Method::POST,
            HttpMethod::Put => reqwest::Method::PUT,
            HttpMethod::Patch => reqwest::Method::PATCH,
            HttpMethod::Delete => reqwest::Method::DELETE,
        };

        let mut builder = self.client.request(method, &url).body(req.body);
        for (k, v) in &req.headers {
            builder = builder.header(k.as_str(), v.as_str());
        }

        let resp = builder.send().await.map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or(JSON_MIME)
            .to_string();
        let body = resp.bytes().await.map_err(|e| e.to_string())?.to_vec();

        Ok(UiHttpResponse {
            status,
            content_type,
            body,
        })
    }
}

/// Observable lifecycle events emitted during UI event execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiLifecycleEvent {
    LoadingStarted(NodeId),
    LoadingFinished(NodeId),
    Toast(String),
    SignalUpdated { signal: NodeId, dirtied: Vec<NodeId> },
    Navigated(NodeId),
}

/// Result of dispatching a UI event (`@tap`, etc.).
#[derive(Debug, Clone, PartialEq)]
pub enum DispatchOutcome {
    Ok {
        response: ExtValue,
        dirtied_nodes: Vec<NodeId>,
    },
    ErrorHandled {
        status: Option<u16>,
        message: String,
    },
    NoOp,
}

/// Interactive UI runtime connecting `#S` signals, `#N` events, `@loading`/`@err` callbacks,
/// and typed Protobuf `CALL(#API...)` execution.
pub struct UiRuntime {
    pub program: Program,
    pub signals: SignalStore,
    pub schema: ProtoSchema,
    pub transport: Arc<dyn UiHttpTransport>,
    pub default_headers: HashMap<String, String>,
    pub toasts: Vec<String>,
    pub loading_nodes: BTreeSet<NodeId>,
    pub active_route: Option<NodeId>,
    pub events_log: Vec<UiLifecycleEvent>,
}

impl UiRuntime {
    pub fn new(
        program: Program,
        transport: Arc<dyn UiHttpTransport>,
    ) -> Result<Self, UiError> {
        let signals = SignalStore::from_program(&program);
        let schema = ProtoSchema::from_program(&program)
            .map_err(|e| UiError::Bridge(format!("failed to build proto schema: {e}")))?;
        Ok(Self {
            program,
            signals,
            schema,
            transport,
            default_headers: HashMap::new(),
            toasts: Vec::new(),
            loading_nodes: BTreeSet::new(),
            active_route: None,
            events_log: Vec::new(),
        })
    }

    /// Updates the `#S` signal bound to an `INP[..., #S_target]` widget.
    pub fn input_change(&mut self, inp_node_id: &NodeId, text: impl Into<String>) -> Result<Vec<NodeId>, UiError> {
        let bound_sig = match self.program.get(inp_node_id) {
            Some(node) => match &node.kind {
                NodeKind::Ui(ui) => ui.get_arg("bind", 4).and_then(|a| match a {
                    aion_ast::UiArg::NodeRef(id) => Some(id.clone()),
                    _ => None,
                }),
                _ => None,
            },
            None => return Err(UiError::Bridge(format!("unknown UI node `{inp_node_id}`"))),
        };
        let Some(sig_id) = bound_sig else {
            return Ok(Vec::new());
        };
        let dirtied = self.signals.set(&sig_id, SignalValue::Str(text.into()))?;
        self.events_log.push(UiLifecycleEvent::SignalUpdated {
            signal: sig_id,
            dirtied: dirtied.clone(),
        });
        Ok(dirtied)
    }

    pub fn set_header(&mut self, name: impl Into<String>, value: impl Into<String>) {
        self.default_headers.insert(name.into(), value.into());
    }

    /// Dispatches a synthetic or interactive UI event (e.g. `"tap"`) on `node_id`.
    pub async fn dispatch_event(
        &mut self,
        node_id: &NodeId,
        event_name: &str,
    ) -> Result<DispatchOutcome, UiError> {
        let ui = match self.program.get(node_id) {
            Some(node) => match &node.kind {
                NodeKind::Ui(ui) => ui.clone(),
                _ => return Err(UiError::Bridge(format!("`{node_id}` is not a UI node"))),
            },
            None => return Err(UiError::Bridge(format!("unknown UI node `{node_id}`"))),
        };

        let matching_handlers: Vec<_> = ui
            .events
            .iter()
            .filter(|h| h.event == event_name)
            .cloned()
            .collect();
        if matching_handlers.is_empty() {
            return Ok(DispatchOutcome::NoOp);
        }

        let mut last_response = ExtValue::Void;
        let mut all_dirtied: Vec<NodeId> = Vec::new();

        for handler in &matching_handlers {
            if let Some(guard) = &handler.guard {
                let gval = self.signals.eval_expr(guard, &BTreeMap::new());
                if !gval.is_truthy() {
                    continue;
                }
            }
            match &handler.action {
                EventAction::Call { api, payload, bind } => {
                    // 1. Enter @loading state.
                    self.loading_nodes.insert(node_id.clone());
                    self.events_log
                        .push(UiLifecycleEvent::LoadingStarted(node_id.clone()));
                    if let Some(loading_handler) = ui.events.iter().find(|h| h.event == "loading") {
                        self.run_local_action(&loading_handler.action, None)?;
                    }

                    // 2. Locate target `#API` and `#SRV`.
                    let api_node = self.find_api(api)?.clone();
                    let base_url = self.resolve_server_url(&api_node.srv_ref);

                    // 3. Serialize `IN` payload into binary Protobuf.
                    let payload_val = eval_ui_expr(payload, &self.signals, None);
                    let body = self
                        .schema
                        .encode_input(api, &payload_val)
                        .map_err(|e| UiError::Bridge(format!("protobuf encode error: {e}")))?;

                    let mut headers = self.default_headers.clone();
                    headers.insert("content-type".to_string(), PROTOBUF_MIME.to_string());
                    headers.insert("accept".to_string(), PROTOBUF_MIME.to_string());

                    let req = UiHttpRequest {
                        method: api_node.method,
                        base_url,
                        path: api_node.path.clone(),
                        headers,
                        body,
                    };

                    // 4. Execute request over transport.
                    let transport_res = self.transport.send(req).await;

                    // 5. Exit @loading state.
                    self.loading_nodes.remove(node_id);
                    self.events_log
                        .push(UiLifecycleEvent::LoadingFinished(node_id.clone()));

                    let resp = match transport_res {
                        Ok(r) if (200..300).contains(&r.status) => r,
                        Ok(r) => {
                            let err_msg = format!("HTTP {}", r.status);
                            if let Some(err_handler) = ui.events.iter().find(|h| h.event == "err") {
                                self.run_local_action(&err_handler.action, None)?;
                            }
                            return Ok(DispatchOutcome::ErrorHandled {
                                status: Some(r.status),
                                message: err_msg,
                            });
                        }
                        Err(net_err) => {
                            if let Some(err_handler) = ui.events.iter().find(|h| h.event == "err") {
                                self.run_local_action(&err_handler.action, None)?;
                            }
                            return Ok(DispatchOutcome::ErrorHandled {
                                status: None,
                                message: net_err,
                            });
                        }
                    };

                    // 6. Decode `OUT` payload (Protobuf or JSON fallback).
                    let decoded = if resp.content_type.contains("protobuf") {
                        self.schema
                            .decode_output(api, &resp.body)
                            .map_err(|e| UiError::Bridge(format!("protobuf decode error: {e}")))?
                    } else if resp.body.is_empty() {
                        ExtValue::Void
                    } else {
                        let jv: serde_json::Value = serde_json::from_slice(&resp.body)
                            .map_err(|e| UiError::Bridge(format!("json decode error: {e}")))?;
                        json_to_ext_value(&jv)
                    };

                    // 7. Apply signal binding `=> #S0 = res.pts`.
                    if let Some(assign) = bind {
                        let bound_ext = eval_ui_expr(&assign.value, &self.signals, Some(&decoded));
                        let sig_val = ext_to_signal_value(&bound_ext);
                        let dirtied = self.signals.set(&assign.signal, sig_val)?;
                        self.events_log.push(UiLifecycleEvent::SignalUpdated {
                            signal: assign.signal.clone(),
                            dirtied: dirtied.clone(),
                        });
                        all_dirtied.extend(dirtied);
                    }
                    last_response = decoded;
                }
                other => {
                    self.run_local_action(other, None)?;
                    for d in self.signals.dirty_nodes() {
                        if !all_dirtied.contains(d) {
                            all_dirtied.push(d.clone());
                        }
                    }
                }
            }
        }

        Ok(DispatchOutcome::Ok {
            response: last_response,
            dirtied_nodes: all_dirtied,
        })
    }

    fn run_local_action(
        &mut self,
        action: &EventAction,
        res: Option<&ExtValue>,
    ) -> Result<(), UiError> {
        let empty = BTreeMap::new();
        self.run_local_action_with_locals(action, res, &empty)
    }

    fn run_local_action_list(
        &mut self,
        actions: &[EventAction],
        res: Option<&ExtValue>,
        locals: &mut BTreeMap<String, SignalValue>,
    ) -> Result<(), UiError> {
        for inner in actions {
            match inner {
                EventAction::Let { name, value, .. } | EventAction::AssignLocal { name, value } => {
                    let val = eval_ui_expr_with_locals(value, &self.signals, res, locals);
                    locals.insert(name.clone(), ext_to_signal_value(&val));
                }
                EventAction::For {
                    item,
                    index,
                    iter,
                    actions: body,
                } => {
                    self.run_local_for(item, index.as_deref(), iter, body, res, locals)?;
                }
                EventAction::If {
                    cond,
                    then_actions,
                    else_actions,
                } => {
                    let cond_val = eval_ui_expr_with_locals(cond, &self.signals, res, locals);
                    if ext_to_signal_value(&cond_val).is_truthy() {
                        self.run_local_action_list(then_actions, res, locals)?;
                    } else if let Some(ea) = else_actions {
                        self.run_local_action_list(ea, res, locals)?;
                    }
                }
                _ => {
                    self.run_local_action_with_locals(inner, res, locals)?;
                }
            }
        }
        Ok(())
    }

    fn run_local_for(
        &mut self,
        item: &str,
        index: Option<&str>,
        iter: &Expr,
        body: &[EventAction],
        res: Option<&ExtValue>,
        locals: &mut BTreeMap<String, SignalValue>,
    ) -> Result<(), UiError> {
        let iter_val = ext_to_signal_value(&eval_ui_expr_with_locals(
            iter,
            &self.signals,
            res,
            locals,
        ));
        if let SignalValue::List(items) = iter_val {
            let prev_item = locals.get(item).cloned();
            let prev_idx = index.and_then(|i| locals.get(i).cloned());
            for (idx, elem) in items.into_iter().enumerate() {
                locals.insert(item.to_string(), elem);
                if let Some(idx_name) = index {
                    locals.insert(idx_name.to_string(), SignalValue::I32(idx as i32));
                }
                self.run_local_action_list(body, res, locals)?;
            }
            match prev_item {
                Some(v) => {
                    locals.insert(item.to_string(), v);
                }
                None => {
                    locals.remove(item);
                }
            }
            if let Some(idx_name) = index {
                match prev_idx {
                    Some(v) => {
                        locals.insert(idx_name.to_string(), v);
                    }
                    None => {
                        locals.remove(idx_name);
                    }
                }
            }
        }
        Ok(())
    }

    fn run_local_action_with_locals(
        &mut self,
        action: &EventAction,
        res: Option<&ExtValue>,
        extra_locals: &BTreeMap<String, SignalValue>,
    ) -> Result<(), UiError> {
        match action {
            EventAction::Toast { message } => {
                let val = eval_ui_expr_with_locals(message, &self.signals, res, extra_locals);
                let text = match val {
                    ExtValue::Str(s) => s,
                    other => format!("{other:?}"),
                };
                self.toasts.push(text.clone());
                self.events_log.push(UiLifecycleEvent::Toast(text));
                Ok(())
            }
            EventAction::Set { signal, value } => {
                let val = eval_ui_expr_with_locals(value, &self.signals, res, extra_locals);
                let dirtied = self.signals.set(signal, ext_to_signal_value(&val))?;
                self.events_log.push(UiLifecycleEvent::SignalUpdated {
                    signal: signal.clone(),
                    dirtied,
                });
                Ok(())
            }
            EventAction::Block { actions } => {
                let mut scoped = extra_locals.clone();
                self.run_local_action_list(actions, res, &mut scoped)?;
                Ok(())
            }
            EventAction::For {
                item,
                index,
                iter,
                actions,
            } => {
                let mut scoped = extra_locals.clone();
                self.run_local_for(item, index.as_deref(), iter, actions, res, &mut scoped)
            }
            EventAction::Let { .. } | EventAction::AssignLocal { .. } => Ok(()),
            EventAction::If {
                cond,
                then_actions,
                else_actions,
            } => {
                let mut scoped = extra_locals.clone();
                let cond_val = eval_ui_expr_with_locals(cond, &self.signals, res, &scoped);
                if ext_to_signal_value(&cond_val).is_truthy() {
                    self.run_local_action_list(then_actions, res, &mut scoped)?;
                } else if let Some(ea) = else_actions {
                    self.run_local_action_list(ea, res, &mut scoped)?;
                }
                Ok(())
            }
            EventAction::Generic { name, args } if name == "NAV" => {
                if let Some(Expr {
                    kind: ExprKind::NodeRef(target),
                    ..
                }) = args.first()
                {
                    self.active_route = Some(target.clone());
                    self.events_log
                        .push(UiLifecycleEvent::Navigated(target.clone()));
                }
                Ok(())
            }
            EventAction::Generic { name, args } if name == "RUN" => {
                if let Some(Expr {
                    kind: ExprKind::NodeRef(act_id),
                    ..
                }) = args.first()
                {
                    let act_def = self.program.get(act_id).and_then(|n| match &n.kind {
                        NodeKind::Action(a) => Some((a.params.clone(), a.actions.clone())),
                        _ => None,
                    });
                    if let Some((params, actions)) = act_def {
                        let mut scoped = extra_locals.clone();
                        for (param, arg_expr) in params.iter().zip(args.iter().skip(1)) {
                            let val = eval_ui_expr_with_locals(
                                arg_expr,
                                &self.signals,
                                res,
                                extra_locals,
                            );
                            scoped.insert(param.name.clone(), ext_to_signal_value(&val));
                        }
                        self.run_local_action_list(&actions, res, &mut scoped)?;
                    }
                }
                Ok(())
            }
            EventAction::Generic { name, args } if name == "PUSH" => {
                if let (
                    Some(Expr {
                        kind: ExprKind::NodeRef(sig_id),
                        ..
                    }),
                    Some(item_expr),
                ) = (args.first(), args.get(1))
                {
                    let val = self.signals.eval_expr(item_expr, extra_locals);
                    let mut list = match self.signals.get(sig_id) {
                        Some(SignalValue::List(l)) => l.clone(),
                        _ => Vec::new(),
                    };
                    list.push(val);
                    let dirtied = self.signals.set(sig_id, SignalValue::List(list))?;
                    self.events_log.push(UiLifecycleEvent::SignalUpdated {
                        signal: sig_id.clone(),
                        dirtied,
                    });
                }
                Ok(())
            }
            EventAction::Generic { name, args } if name == "REMOVE" => {
                if let (
                    Some(Expr {
                        kind: ExprKind::NodeRef(sig_id),
                        ..
                    }),
                    Some(idx_expr),
                ) = (args.first(), args.get(1))
                {
                    let idx_val = self.signals.eval_expr(idx_expr, &BTreeMap::new());
                    if let Some(SignalValue::List(mut list)) = self.signals.get(sig_id).cloned() {
                        if let Some(idx_f) = idx_val.as_f64() {
                            let idx = idx_f as usize;
                            if idx < list.len() {
                                list.remove(idx);
                            }
                        } else {
                            list.retain(|x| x != &idx_val);
                        }
                        let dirtied = self.signals.set(sig_id, SignalValue::List(list))?;
                        self.events_log.push(UiLifecycleEvent::SignalUpdated {
                            signal: sig_id.clone(),
                            dirtied,
                        });
                    }
                }
                Ok(())
            }
            EventAction::Generic { name, args } if name == "SETAT" => {
                if let (
                    Some(Expr {
                        kind: ExprKind::NodeRef(sig_id),
                        ..
                    }),
                    Some(idx_expr),
                    Some(val_expr),
                ) = (args.first(), args.get(1), args.get(2))
                {
                    let idx_val = self.signals.eval_expr(idx_expr, &BTreeMap::new());
                    let next_item = self.signals.eval_expr(val_expr, &BTreeMap::new());
                    if let Some(SignalValue::List(mut list)) = self.signals.get(sig_id).cloned() {
                        if let Some(idx_f) = idx_val.as_f64() {
                            let idx = idx_f as usize;
                            if idx < list.len() {
                                list[idx] = next_item;
                            }
                        }
                        let dirtied = self.signals.set(sig_id, SignalValue::List(list))?;
                        self.events_log.push(UiLifecycleEvent::SignalUpdated {
                            signal: sig_id.clone(),
                            dirtied,
                        });
                    }
                }
                Ok(())
            }
            EventAction::Generic { name, args } if name == "UPDATE_WHERE" => {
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
                    let empty = BTreeMap::new();
                    let field_name = self.signals.eval_expr(field_expr, &empty).to_string();
                    let match_val = self.signals.eval_expr(match_expr, &empty);
                    if let Some(SignalValue::List(mut list)) = self.signals.get(sig_id).cloned() {
                        for elem in &mut list {
                            if let SignalValue::Map(obj) = elem {
                                let is_match = obj
                                    .get(&field_name)
                                    .map(|v| match (v, &match_val) {
                                        (SignalValue::I32(x), SignalValue::F64(y)) => {
                                            (*x as f64 - *y).abs() < 1e-9
                                        }
                                        (SignalValue::F64(x), SignalValue::I32(y)) => {
                                            (*x - *y as f64).abs() < 1e-9
                                        }
                                        (SignalValue::F64(x), SignalValue::F64(y)) => {
                                            (*x - *y).abs() < 1e-9
                                        }
                                        _ => v == &match_val,
                                    })
                                    .unwrap_or(false);
                                if is_match {
                                    let mut cur_locals = BTreeMap::new();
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
                        let dirtied = self.signals.set(sig_id, SignalValue::List(list))?;
                        self.events_log.push(UiLifecycleEvent::SignalUpdated {
                            signal: sig_id.clone(),
                            dirtied,
                        });
                    }
                }
                Ok(())
            }
            EventAction::Generic { name, args } if name == "REMOVE_WHERE" => {
                if let (
                    Some(Expr {
                        kind: ExprKind::NodeRef(sig_id),
                        ..
                    }),
                    Some(field_expr),
                    Some(match_expr),
                ) = (args.first(), args.get(1), args.get(2))
                {
                    let empty = BTreeMap::new();
                    let field_name = self.signals.eval_expr(field_expr, &empty).to_string();
                    let match_val = self.signals.eval_expr(match_expr, &empty);
                    if let Some(SignalValue::List(mut list)) = self.signals.get(sig_id).cloned() {
                        list.retain(|elem| match elem {
                            SignalValue::Map(obj) => !obj
                                .get(&field_name)
                                .map(|v| match (v, &match_val) {
                                    (SignalValue::I32(x), SignalValue::F64(y)) => {
                                        (*x as f64 - *y).abs() < 1e-9
                                    }
                                    (SignalValue::F64(x), SignalValue::I32(y)) => {
                                        (*x - *y as f64).abs() < 1e-9
                                    }
                                    (SignalValue::F64(x), SignalValue::F64(y)) => {
                                        (*x - *y).abs() < 1e-9
                                    }
                                    _ => v == &match_val,
                                })
                                .unwrap_or(false),
                            _ => true,
                        });
                        let dirtied = self.signals.set(sig_id, SignalValue::List(list))?;
                        self.events_log.push(UiLifecycleEvent::SignalUpdated {
                            signal: sig_id.clone(),
                            dirtied,
                        });
                    }
                }
                Ok(())
            }
            EventAction::Generic { .. } | EventAction::Call { .. } => Ok(()),
        }
    }

    fn find_api(&self, api_id: &NodeId) -> Result<&ApiNode, UiError> {
        match self.program.get(api_id) {
            Some(node) => match &node.kind {
                NodeKind::Api(api) => Ok(api),
                _ => Err(UiError::Bridge(format!("`{api_id}` is not an `#API` node"))),
            },
            None => Err(UiError::Bridge(format!("unknown `#API` node `{api_id}`"))),
        }
    }

    fn resolve_server_url(&self, srv_id: &NodeId) -> String {
        let mut port = 8080i64;
        if let Some(node) = self.program.get(srv_id) {
            if let NodeKind::Srv(srv) = &node.kind {
                for prop in &srv.props {
                    if prop.key == "port" {
                        if let PropValue::Int(p) = prop.value {
                            port = p;
                        }
                    }
                }
            }
        }
        format!("http://127.0.0.1:{port}")
    }
}

fn eval_ui_expr(expr: &Expr, signals: &SignalStore, res: Option<&ExtValue>) -> ExtValue {
    eval_ui_expr_with_locals(expr, signals, res, &BTreeMap::new())
}

fn eval_ui_expr_with_locals(
    expr: &Expr,
    signals: &SignalStore,
    res: Option<&ExtValue>,
    extra_locals: &BTreeMap<String, SignalValue>,
) -> ExtValue {
    let mut locals = extra_locals.clone();
    if let Some(r) = res {
        locals.insert("res".to_string(), ext_to_signal_value(r));
    }
    match &expr.kind {
        ExprKind::Str(s) => ExtValue::Str(signals.resolve_text(s)),
        _ => signal_to_ext_value(&signals.eval_expr(expr, &locals)),
    }
}

fn signal_to_ext_value(val: &SignalValue) -> ExtValue {
    match val {
        SignalValue::I32(n) => ExtValue::I32(*n),
        SignalValue::F64(f) => ExtValue::F64(*f),
        SignalValue::Str(s) => ExtValue::Str(s.clone()),
        SignalValue::Bool(b) => ExtValue::Bool(*b),
        SignalValue::List(items) => ExtValue::List(items.iter().map(signal_to_ext_value).collect()),
        SignalValue::Map(map) => ExtValue::Map(
            map.iter()
                .map(|(k, v)| (k.clone(), signal_to_ext_value(v)))
                .collect(),
        ),
        SignalValue::Null => ExtValue::Void,
    }
}

fn ext_to_signal_value(val: &ExtValue) -> SignalValue {
    match val {
        ExtValue::I32(n) => SignalValue::I32(*n),
        ExtValue::F64(f) => SignalValue::F64(*f),
        ExtValue::Str(s) => SignalValue::Str(s.clone()),
        ExtValue::Bool(b) => SignalValue::Bool(*b),
        ExtValue::Ts(t) => SignalValue::I32(*t as i32),
        ExtValue::List(items) => SignalValue::List(items.iter().map(ext_to_signal_value).collect()),
        ExtValue::Map(map) => SignalValue::Map(
            map.iter()
                .map(|(k, v)| (k.clone(), ext_to_signal_value(v)))
                .collect(),
        ),
        _ => SignalValue::Null,
    }
}
