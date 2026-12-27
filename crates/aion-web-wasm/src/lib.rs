mod proto;

use aion_ast::{NodeId, NodeKind, Program};
use aion_runtime_ui::{compute_layout, SignalStore, SignalValue, Viewport};
use serde_json::json;
use wasm_bindgen::prelude::*;

pub use proto::{decode_api_output, decode_model, encode_api_input, encode_model};

/// WebAssembly runtime executing AION's Rust `taffy` Flexbox layout engine and `Signals`
/// reactive state graph directly inside the browser.
#[wasm_bindgen]
pub struct AionWasmApp {
    program: Program,
    signals: SignalStore,
}

#[wasm_bindgen]
impl AionWasmApp {
    /// Initializes the WASM engine from a compiled `Program` JSON string (or `{ program: ... }` bundle).
    #[wasm_bindgen(constructor)]
    pub fn new(bundle_or_program_json: &str) -> Result<AionWasmApp, JsValue> {
        let val: serde_json::Value = serde_json::from_str(bundle_or_program_json)
            .map_err(|e| JsValue::from_str(&format!("invalid AION bundle JSON: {e}")))?;

        let prog_val = val.get("program").cloned().unwrap_or(val);
        let program: Program = serde_json::from_value(prog_val)
            .map_err(|e| JsValue::from_str(&format!("invalid AION Program AST: {e}")))?;
        let signals = SignalStore::from_program(&program);

        Ok(Self { program, signals })
    }

    /// Computes live Flexbox layout boxes `(x, y, width, height)` for any browser viewport size
    /// using Rust's `taffy` engine inside WebAssembly.
    pub fn compute_layout_json(&self, width: f32, height: f32) -> Result<String, JsValue> {
        let viewport = Viewport::custom("wasm", width.max(320.0), height.max(320.0));
        let layout = compute_layout(&self.program, viewport, Some(&self.signals))
            .map_err(|e| JsValue::from_str(&format!("taffy layout error: {e}")))?;
        serde_json::to_string(&layout)
            .map_err(|e| JsValue::from_str(&format!("serialize layout error: {e}")))
    }

    /// Mutates a `#S` signal inside WASM memory and returns JSON `{ dirtied: [...], signals: {...} }`.
    pub fn set_signal(&mut self, signal_id: &str, value_json: &str) -> Result<String, JsValue> {
        let jv: serde_json::Value = serde_json::from_str(value_json)
            .map_err(|e| JsValue::from_str(&format!("invalid signal value JSON: {e}")))?;
        let sig_val = json_to_signal_value(&jv);
        let dirtied = self
            .signals
            .set(&NodeId::new(signal_id), sig_val)
            .map_err(|e| JsValue::from_str(&e.to_string()))?;

        let dirtied_strs: Vec<&str> = dirtied.iter().map(|id| id.as_str()).collect();
        let out = json!({
            "dirtied": dirtied_strs,
            "signals": self.signals_map(),
        });
        Ok(out.to_string())
    }

    /// Mutates a `#S` signal inside WASM memory and returns ONLY the changed signals delta:
    /// `{ dirtied: [...], delta: { "#S_x": ..., "#C_dep": ... } }`.
    /// Avoids serializing untouched large list signals across JS↔WASM on every interaction.
    pub fn set_signal_delta(
        &mut self,
        signal_id: &str,
        value_json: &str,
    ) -> Result<String, JsValue> {
        let jv: serde_json::Value = serde_json::from_str(value_json)
            .map_err(|e| JsValue::from_str(&format!("invalid signal value JSON: {e}")))?;
        let sig_val = json_to_signal_value(&jv);
        let (dirtied, changed_ids) = self
            .signals
            .set_with_delta(&NodeId::new(signal_id), sig_val)
            .map_err(|e| JsValue::from_str(&e.to_string()))?;

        let dirtied_strs: Vec<&str> = dirtied.iter().map(|id| id.as_str()).collect();
        let delta = self.signals_subset_map(&changed_ids);
        let out = json!({
            "dirtied": dirtied_strs,
            "delta": delta,
        });
        Ok(out.to_string())
    }

    /// Mutates a `#S` signal inside WASM memory and returns ONLY changed `#C_*` computed signals
    /// (`{ dirtied: [...], delta: { "#C_dep": ... } }`), avoiding re-serializing the source `#S`
    /// signal back across JS↔WASM when JS already holds its updated value.
    pub fn set_signal_computed_delta(
        &mut self,
        signal_id: &str,
        value_json: &str,
    ) -> Result<String, JsValue> {
        let jv: serde_json::Value = serde_json::from_str(value_json)
            .map_err(|e| JsValue::from_str(&format!("invalid signal value JSON: {e}")))?;
        let sig_val = json_to_signal_value(&jv);
        let (dirtied, changed_computed) = self
            .signals
            .set_batch_with_computed_delta(vec![(NodeId::new(signal_id), sig_val)])
            .map_err(|e| JsValue::from_str(&e.to_string()))?;

        let dirtied_strs: Vec<&str> = dirtied.iter().map(|id| id.as_str()).collect();
        let delta = self.signals_subset_map(&changed_computed);
        let out = json!({
            "dirtied": dirtied_strs,
            "delta": delta,
        });
        Ok(out.to_string())
    }

    /// Applies a batch of `#S` signal mutations (`{ "#S_a": ..., "#S_b": ... }`) in a single
    /// JS↔WASM crossing and single topological `#C_*` pass, returning ONLY changed `#C_*` signals.
    pub fn set_signals_batch_computed_delta(
        &mut self,
        batch_json: &str,
    ) -> Result<String, JsValue> {
        let jv: serde_json::Value = serde_json::from_str(batch_json)
            .map_err(|e| JsValue::from_str(&format!("invalid signal batch JSON: {e}")))?;
        let Some(obj) = jv.as_object() else {
            return Err(JsValue::from_str(
                "signal batch JSON must be an object mapping signal IDs to values",
            ));
        };
        let mut updates = Vec::with_capacity(obj.len());
        for (k, v) in obj {
            updates.push((NodeId::new(k.as_str()), json_to_signal_value(v)));
        }
        let (dirtied, changed_computed) = self
            .signals
            .set_batch_with_computed_delta(updates)
            .map_err(|e| JsValue::from_str(&e.to_string()))?;

        let dirtied_strs: Vec<&str> = dirtied.iter().map(|id| id.as_str()).collect();
        let delta = self.signals_subset_map(&changed_computed);
        let out = json!({
            "dirtied": dirtied_strs,
            "delta": delta,
        });
        Ok(out.to_string())
    }
    pub fn get_signal(&self, signal_id: &str) -> String {
        match self.signals.get(&NodeId::new(signal_id)) {
            Some(v) => serde_json::to_string(v).unwrap_or_else(|_| "null".to_string()),
            None => "null".to_string(),
        }
    }

    /// Restricts eager `#C_*` recomputation to the computed signals referenced by active screens.
    /// Pass `"null"` to re-enable eager recomputation of all `#C_*` signals.
    /// Returns JSON `{ delta: { ... } }` for any newly-active stale `#C_*` signals flushed.
    pub fn set_active_computed(&mut self, computed_ids_json: &str) -> Result<String, JsValue> {
        let parsed: Option<Vec<String>> = serde_json::from_str(computed_ids_json)
            .map_err(|e| JsValue::from_str(&format!("invalid active computed JSON: {e}")))?;
        let active = parsed.map(|ids| ids.into_iter().map(NodeId::new).collect());
        let changed = self.signals.set_active_computed(active);
        let delta = self.signals_subset_map(&changed);
        Ok(json!({ "delta": delta }).to_string())
    }

    /// Resolves `{#S0}` template interpolations using current WASM signal values.
    pub fn resolve_text(&self, template: &str) -> String {
        self.signals.resolve_text(template)
    }

    /// Returns all current `#S` and `#C` signal values as a JSON object string.
    pub fn signals_json(&self) -> String {
        serde_json::Value::Object(self.signals_map()).to_string()
    }

    /// Encodes an `#API` node's `IN` payload from JSON into Protobuf wire bytes
    /// using the compiled Rust AST types (eliminating JS case-mismatch and scope bugs).
    pub fn encode_proto_in(&self, api_id: &str, input_json: &str) -> Result<Vec<u8>, JsValue> {
        let jv: serde_json::Value = serde_json::from_str(input_json)
            .map_err(|e| JsValue::from_str(&format!("invalid proto input JSON: {e}")))?;
        proto::encode_api_input(&self.program, api_id, &jv)
            .map_err(|e| JsValue::from_str(&e))
    }

    /// Decodes an `#API` node's `OUT` Protobuf wire bytes into a JSON string
    /// using the compiled Rust AST types.
    pub fn decode_proto_out(&self, api_id: &str, bytes: &[u8]) -> Result<String, JsValue> {
        let val = proto::decode_api_output(&self.program, api_id, bytes)
            .map_err(|e| JsValue::from_str(&e))?;
        serde_json::to_string(&val)
            .map_err(|e| JsValue::from_str(&format!("serialize proto output JSON error: {e}")))
    }
}

impl AionWasmApp {
    fn signals_map(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut map = serde_json::Map::new();
        for node in &self.program.nodes {
            if matches!(node.kind, NodeKind::Signal(_) | NodeKind::Computed(_)) {
                if let Some(v) = self.signals.get(&node.id) {
                    map.insert(
                        node.id.as_str().to_string(),
                        serde_json::to_value(v).unwrap_or(serde_json::Value::Null),
                    );
                }
            }
        }
        map
    }

    fn signals_subset_map(&self, ids: &[NodeId]) -> serde_json::Map<String, serde_json::Value> {
        let mut map = serde_json::Map::new();
        for id in ids {
            if let Some(v) = self.signals.get(id) {
                map.insert(
                    id.as_str().to_string(),
                    serde_json::to_value(v).unwrap_or(serde_json::Value::Null),
                );
            }
        }
        map
    }
}

fn json_to_signal_value(jv: &serde_json::Value) -> SignalValue {
    match jv {
        serde_json::Value::Null => SignalValue::Null,
        serde_json::Value::Bool(b) => SignalValue::Bool(*b),
        serde_json::Value::String(s) => SignalValue::Str(s.clone()),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                SignalValue::I32(i as i32)
            } else if let Some(f) = n.as_f64() {
                SignalValue::F64(f)
            } else {
                SignalValue::Null
            }
        }
        serde_json::Value::Array(arr) => {
            SignalValue::List(arr.iter().map(json_to_signal_value).collect())
        }
        serde_json::Value::Object(obj) => SignalValue::Map(
            obj.iter()
                .map(|(k, v)| (k.clone(), json_to_signal_value(v)))
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasm_app_computes_layout_and_mutates_signals() {
        let prog = Program::new(vec![
            aion_ast::FlatNode {
                id: NodeId::new("#S0"),
                span: aion_ast::Span::default(),
                kind: NodeKind::Signal(aion_ast::SignalNode {
                    ty: aion_ast::AionType::I32,
                    init: aion_ast::Expr {
                        kind: aion_ast::ExprKind::Int(0),
                        span: aion_ast::Span::default(),
                    },
                    persist: false,
                    sensitive: false,
                }),
                source_file: None,
            },
            aion_ast::FlatNode {
                id: NodeId::new("#N0"),
                span: aion_ast::Span::default(),
                kind: NodeKind::Ui(aion_ast::UiNode {
                    widget: "ROOT".to_string(),
                    args: vec![
                        aion_ast::UiArg::Int(0),
                        aion_ast::UiArg::Int(0),
                        aion_ast::UiArg::Percent(100.0),
                        aion_ast::UiArg::Percent(100.0),
                        aion_ast::UiArg::HexColor("#F8FAFC".to_string()),
                    ],
                    body: aion_ast::UiBody::Children(vec![NodeId::new("#N1")]),
                    events: vec![],
                }),
                source_file: None,
            },
            aion_ast::FlatNode {
                id: NodeId::new("#N1"),
                span: aion_ast::Span::default(),
                kind: NodeKind::Ui(aion_ast::UiNode {
                    widget: "TXT".to_string(),
                    args: vec![
                        aion_ast::UiArg::Int(18),
                        aion_ast::UiArg::Int(600),
                        aion_ast::UiArg::HexColor("#0F172A".to_string()),
                    ],
                    body: aion_ast::UiBody::Text {
                        template: "Total: {#S0}".to_string(),
                        interpolations: vec![NodeId::new("#S0")],
                    },
                    events: vec![],
                }),
                source_file: None,
            },
        ]);

        let json = serde_json::to_string(&prog).unwrap();
        let mut app = AionWasmApp::new(&json).unwrap();
        let layout_str = app.compute_layout_json(390.0, 844.0).unwrap();
        assert!(layout_str.contains("\"#N0\""));
        assert_eq!(app.resolve_text("Total: {#S0}"), "Total: 0");

        let update = app.set_signal("#S0", "42").unwrap();
        assert!(update.contains("\"#N1\""));
        assert_eq!(app.resolve_text("Total: {#S0}"), "Total: 42");
    }

    #[test]
    fn wasm_app_exports_and_recomputes_computed_signals() {
        let prog = Program::new(vec![
            aion_ast::FlatNode {
                id: NodeId::new("#S_a"),
                span: aion_ast::Span::default(),
                kind: NodeKind::Signal(aion_ast::SignalNode {
                    ty: aion_ast::AionType::I32,
                    init: aion_ast::Expr {
                        kind: aion_ast::ExprKind::Int(10),
                        span: aion_ast::Span::default(),
                    },
                    persist: false,
                    sensitive: false,
                }),
                source_file: None,
            },
            aion_ast::FlatNode {
                id: NodeId::new("#C_double"),
                span: aion_ast::Span::default(),
                kind: NodeKind::Computed(aion_ast::ComputedNode {
                    ty: aion_ast::AionType::I32,
                    expr: aion_ast::Expr {
                        kind: aion_ast::ExprKind::Binary {
                            op: aion_ast::BinaryOp::Mul,
                            left: Box::new(aion_ast::Expr {
                                kind: aion_ast::ExprKind::NodeRef(NodeId::new("#S_a")),
                                span: aion_ast::Span::default(),
                            }),
                            right: Box::new(aion_ast::Expr {
                                kind: aion_ast::ExprKind::Int(2),
                                span: aion_ast::Span::default(),
                            }),
                        },
                        span: aion_ast::Span::default(),
                    },
                }),
                source_file: None,
            },
        ]);

        let json = serde_json::to_string(&prog).unwrap();
        let mut app = AionWasmApp::new(&json).unwrap();
        let initial: serde_json::Value = serde_json::from_str(&app.signals_json()).unwrap();
        assert_eq!(initial["#S_a"], 10);
        assert_eq!(initial["#C_double"], 20);

        let updated: serde_json::Value =
            serde_json::from_str(&app.set_signal("#S_a", "25").unwrap()).unwrap();
        assert_eq!(updated["signals"]["#S_a"], 25);
        assert_eq!(updated["signals"]["#C_double"], 50);

        // Delta update returns only changed signals, not untouched signals.
        assert_eq!(app.get_signal("#C_double"), "50");
        let delta: serde_json::Value =
            serde_json::from_str(&app.set_signal_delta("#S_a", "30").unwrap()).unwrap();
        assert_eq!(delta["delta"]["#S_a"], 30);
        assert_eq!(delta["delta"]["#C_double"], 60);

        // Inactive computed signal is deferred until activated.
        app.set_active_computed("[]").unwrap();
        let deferred: serde_json::Value =
            serde_json::from_str(&app.set_signal_delta("#S_a", "40").unwrap()).unwrap();
        assert_eq!(deferred["delta"]["#S_a"], 40);
        assert!(deferred["delta"].get("#C_double").is_none());

        let flushed: serde_json::Value =
            serde_json::from_str(&app.set_active_computed("[\"#C_double\"]").unwrap()).unwrap();
        assert_eq!(flushed["delta"]["#C_double"], 80);

        // Computed-only delta omits the source `#S` signal from the returned delta.
        let c_delta: serde_json::Value =
            serde_json::from_str(&app.set_signal_computed_delta("#S_a", "50").unwrap()).unwrap();
        assert!(c_delta["delta"].get("#S_a").is_none());
        assert_eq!(c_delta["delta"]["#C_double"], 100);

        // Batch delta updates multiple signals in a single pass and returns only changed `#C`.
        let b_delta: serde_json::Value = serde_json::from_str(
            &app.set_signals_batch_computed_delta(r##"{"#S_a": 75}"##)
                .unwrap(),
        )
        .unwrap();
        assert!(b_delta["delta"].get("#S_a").is_none());
        assert_eq!(b_delta["delta"]["#C_double"], 150);
    }
}
