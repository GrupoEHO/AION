use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::ast::{
    EventHandler, Expr, FieldDef, FlatNode, NodeId, NodeKind, Program, Stmt, UiArg, UiBody,
};

/// Differential patch operation on AION's flat-graph AST (`ADD`, `UPSERT`, `PATCH`, `DEL`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "UPPERCASE")]
pub enum PatchOp {
    Add {
        node: FlatNode,
        #[serde(default)]
        after: Option<NodeId>,
    },
    Upsert {
        node: FlatNode,
        #[serde(default)]
        after: Option<NodeId>,
    },
    Patch {
        id: NodeId,
        delta: PatchDelta,
    },
    Del {
        id: NodeId,
    },
    RenameId {
        from: NodeId,
        to: NodeId,
    },
}

/// Granular mutation payload for `PATCH` operations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum PatchDelta {
    Replace(FlatNode),
    SetUiArgs { args: Vec<UiArg> },
    SetUiProp { key: String, value: UiArg },
    SetUiBody { body: UiBody },
    UpsertUiEvent {
        handler: EventHandler,
        #[serde(default)]
        index: Option<usize>,
    },
    AppendUiEvent { handler: EventHandler },
    ReplaceUiEvents {
        event: String,
        handlers: Vec<EventHandler>,
    },
    RemoveUiEvent { event: String },
    SetSignalInit { init: Expr },
    UpsertModelField { field: FieldDef },
    RemoveModelField { name: String },
    SetBody { body: Vec<Stmt> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchReport {
    pub applied: usize,
    pub total_nodes: usize,
}

#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PatchError {
    #[error("node `{0}` already exists")]
    DuplicateNode(NodeId),
    #[error("node `{0}` not found")]
    NodeNotFound(NodeId),
    #[error("anchor node `{0}` for ADD not found")]
    AnchorNotFound(NodeId),
    #[error("patch delta `{delta}` is incompatible with node `{id}`")]
    IncompatibleDelta { id: NodeId, delta: String },
    #[error("replacement node id `{found}` does not match target `{expected}`")]
    IdMismatch { expected: NodeId, found: NodeId },
}

impl Program {
    /// Applies a single differential patch (`ADD`, `PATCH`, `DEL`) to the flat graph.
    pub fn apply_patch(&mut self, op: &PatchOp) -> Result<(), PatchError> {
        match op {
            PatchOp::Add { node, after } => {
                if self.get(&node.id).is_some() {
                    return Err(PatchError::DuplicateNode(node.id.clone()));
                }
                match after {
                    Some(anchor) => {
                        let pos = self
                            .nodes
                            .iter()
                            .position(|n| &n.id == anchor)
                            .ok_or_else(|| PatchError::AnchorNotFound(anchor.clone()))?;
                        self.nodes.insert(pos + 1, node.clone());
                    }
                    None => self.nodes.push(node.clone()),
                }
                Ok(())
            }
            PatchOp::Upsert { node, after } => {
                if let Some(existing) = self.get_mut(&node.id) {
                    *existing = node.clone();
                    return Ok(());
                }
                match after {
                    Some(anchor) => {
                        let pos = self
                            .nodes
                            .iter()
                            .position(|n| &n.id == anchor)
                            .ok_or_else(|| PatchError::AnchorNotFound(anchor.clone()))?;
                        self.nodes.insert(pos + 1, node.clone());
                    }
                    None => self.nodes.push(node.clone()),
                }
                Ok(())
            }
            PatchOp::Del { id } => {
                let pos = self
                    .nodes
                    .iter()
                    .position(|n| &n.id == id)
                    .ok_or_else(|| PatchError::NodeNotFound(id.clone()))?;
                self.nodes.remove(pos);
                Ok(())
            }
            PatchOp::Patch { id, delta } => {
                let target = self
                    .get_mut(id)
                    .ok_or_else(|| PatchError::NodeNotFound(id.clone()))?;
                apply_delta(target, delta)
            }
            PatchOp::RenameId { from, to } => {
                if from == to {
                    return Ok(());
                }
                if from.prefix() != to.prefix() {
                    return Err(PatchError::IdMismatch {
                        expected: from.clone(),
                        found: to.clone(),
                    });
                }
                if self.get(to).is_some() {
                    return Err(PatchError::DuplicateNode(to.clone()));
                }
                let mut remap = std::collections::HashMap::new();
                remap.insert(from.clone(), to.clone());
                crate::rename::rename_node_ids_in_program(self, &remap);
                Ok(())
            }
        }
    }

    /// Transactionally applies a sequence of differential patches.
    /// If any patch fails, the program remains unchanged.
    pub fn apply_patches(&mut self, ops: &[PatchOp]) -> Result<PatchReport, PatchError> {
        let mut staged = self.clone();
        for op in ops {
            staged.apply_patch(op)?;
        }
        *self = staged;
        Ok(PatchReport {
            applied: ops.len(),
            total_nodes: self.nodes.len(),
        })
    }
}

/// Applies `ops` transactionally to `source` using the byte spans recorded in `orig_prog`.
///
/// Untouched nodes, `//` comments, and blank-line grouping are preserved verbatim.
/// Returns `(patched_source, patched_program, patch_report, touched_node_ids)`.
pub fn apply_patches_to_source(
    source: &str,
    orig_prog: &Program,
    ops: &[PatchOp],
) -> Result<(String, Program, PatchReport, Vec<NodeId>), PatchError> {
    let mut staged = orig_prog.clone();
    let report = staged.apply_patches(ops)?;

    let mut touched_order: Vec<NodeId> = Vec::new();
    let mut touched_set: std::collections::HashSet<NodeId> = std::collections::HashSet::new();
    let mut rename_steps: Vec<(NodeId, NodeId)> = Vec::new();
    for op in ops {
        match op {
            PatchOp::Add { node, .. } | PatchOp::Upsert { node, .. } => {
                if touched_set.insert(node.id.clone()) {
                    touched_order.push(node.id.clone());
                }
            }
            PatchOp::Patch { id, .. } | PatchOp::Del { id } => {
                if touched_set.insert(id.clone()) {
                    touched_order.push(id.clone());
                }
            }
            PatchOp::RenameId { from, to } => {
                rename_steps.push((from.clone(), to.clone()));
            }
        }
    }

    let resolve_renamed_id = |orig_id: &NodeId| -> NodeId {
        let mut cur = orig_id.clone();
        for (from, to) in &rename_steps {
            if &cur == from {
                cur = to.clone();
            }
        }
        cur
    };

    // When `RenameId` is present, detect every node whose ID or references changed.
    let orig_final_id_map: std::collections::HashMap<&NodeId, NodeId> = orig_prog
        .nodes
        .iter()
        .map(|n| (&n.id, resolve_renamed_id(&n.id)))
        .collect();

    if !rename_steps.is_empty() {
        let final_lookup: std::collections::HashMap<&NodeId, &FlatNode> =
            staged.nodes.iter().map(|n| (&n.id, n)).collect();
        for orig_node in &orig_prog.nodes {
            let eff_id = &orig_final_id_map[&orig_node.id];
            if let Some(final_node) = final_lookup.get(eff_id) {
                if eff_id != &orig_node.id
                    || crate::unparse::format_node(orig_node)
                        != crate::unparse::format_node(final_node)
                {
                    if touched_set.insert(eff_id.clone()) {
                        touched_order.push(eff_id.clone());
                    }
                }
            }
        }
    }

    // Verify all original spans are valid byte ranges in `source` and non-overlapping.
    // If not (e.g., synthetic AST without spans), fall back to canonical full formatting.
    let mut prev_end = 0usize;
    let spans_valid = orig_prog.nodes.iter().all(|n| {
        let s = n.span.start;
        let e = n.span.end;
        let ok = s < e
            && e <= source.len()
            && s >= prev_end
            && source.is_char_boundary(s)
            && source.is_char_boundary(e);
        prev_end = e;
        ok
    });

    if !spans_valid {
        let formatted = crate::unparse::format_program(&staged);
        return Ok((formatted, staged, report, touched_order));
    }

    let orig_by_final_id: std::collections::HashMap<NodeId, &FlatNode> = orig_prog
        .nodes
        .iter()
        .map(|n| (orig_final_id_map[&n.id].clone(), n))
        .collect();
    let final_by_id: std::collections::HashMap<&NodeId, &FlatNode> = staged
        .nodes
        .iter()
        .map(|n| (&n.id, n))
        .collect();

    // Byte-range replacements: `(start, end, replacement)`.
    let mut edits: Vec<(usize, usize, String)> = Vec::new();

    // 1. Deleted or modified original nodes.
    for orig_node in &orig_prog.nodes {
        let eff_id = &orig_final_id_map[&orig_node.id];
        match final_by_id.get(eff_id) {
            None => {
                // Node deleted: expand deletion to consume a single trailing line break when the
                // node occupies its own line(s), avoiding stray blank lines.
                let mut del_start = orig_node.span.start;
                let mut del_end = orig_node.span.end;
                let bytes = source.as_bytes();
                let line_start = source[..del_start]
                    .rfind('\n')
                    .map(|p| p + 1)
                    .unwrap_or(0);
                let leading_only_ws = source[line_start..del_start]
                    .chars()
                    .all(|c| c == ' ' || c == '\t');
                if leading_only_ws {
                    del_start = line_start;
                }
                if bytes.get(del_end) == Some(&b'\r') && bytes.get(del_end + 1) == Some(&b'\n') {
                    del_end += 2;
                } else if bytes.get(del_end) == Some(&b'\n') {
                    del_end += 1;
                } else if del_start > 0 && bytes.get(del_start - 1) == Some(&b'\n') {
                    del_start -= 1;
                    if del_start > 0 && bytes.get(del_start - 1) == Some(&b'\r') {
                        del_start -= 1;
                    }
                }
                edits.push((del_start, del_end, String::new()));
            }
            Some(final_node) => {
                if touched_set.contains(&orig_node.id) || touched_set.contains(eff_id) {
                    edits.push((
                        orig_node.span.start,
                        orig_node.span.end,
                        crate::unparse::format_node(final_node),
                    ));
                }
            }
        }
    }

    // 2. Newly added nodes grouped by insertion point (nearest preceding original node's `span.end`,
    //    or byte `0` when inserted before all original nodes).
    let mut insertions: std::collections::BTreeMap<usize, Vec<String>> =
        std::collections::BTreeMap::new();
    let mut last_orig_end: Option<usize> = None;
    for node in &staged.nodes {
        if let Some(orig) = orig_by_final_id.get(&node.id) {
            last_orig_end = Some(orig.span.end);
        } else {
            let pos = last_orig_end.unwrap_or(0);
            insertions
                .entry(pos)
                .or_default()
                .push(crate::unparse::format_node(node));
        }
    }

    for (pos, snippets) in insertions {
        let joined = snippets.join("\n");
        let text = if pos == 0 {
            if source.is_empty() {
                format!("{joined}\n")
            } else {
                format!("{joined}\n")
            }
        } else {
            format!("\n{joined}")
        };
        edits.push((pos, pos, text));
    }

    // Apply edits from right to left so earlier byte offsets stay valid.
    // For identical `start`, apply insertions (`start == end`) after? Wait: if `orig` is at
    // `10..20`, replacement is `(10, 20)` and insertion after `orig` is `(20, 20)`.
    // Since `20 > 10`, `(20, 20)` runs first, then `(10, 20)` runs safely!
    edits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    let mut out = source.to_string();
    for (start, end, repl) in edits {
        out.replace_range(start..end, &repl);
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }

    Ok((out, staged, report, touched_order))
}

fn apply_delta(target: &mut FlatNode, delta: &PatchDelta) -> Result<(), PatchError> {
    match delta {
        PatchDelta::Replace(new_node) => {
            if new_node.id != target.id {
                return Err(PatchError::IdMismatch {
                    expected: target.id.clone(),
                    found: new_node.id.clone(),
                });
            }
            *target = new_node.clone();
            Ok(())
        }
        PatchDelta::SetUiArgs { args } => match &mut target.kind {
            NodeKind::Ui(ui) => {
                ui.args = args.clone();
                Ok(())
            }
            _ => Err(PatchError::IncompatibleDelta {
                id: target.id.clone(),
                delta: "set_ui_args".to_string(),
            }),
        },
        PatchDelta::SetUiProp { key, value } => match &mut target.kind {
            NodeKind::Ui(ui) => {
                ui.set_prop(key, value.clone());
                Ok(())
            }
            _ => Err(PatchError::IncompatibleDelta {
                id: target.id.clone(),
                delta: "set_ui_prop".to_string(),
            }),
        },
        PatchDelta::SetUiBody { body } => match &mut target.kind {
            NodeKind::Ui(ui) => {
                ui.body = body.clone();
                Ok(())
            }
            _ => Err(PatchError::IncompatibleDelta {
                id: target.id.clone(),
                delta: "set_ui_body".to_string(),
            }),
        },
        PatchDelta::UpsertUiEvent { handler, index } => match &mut target.kind {
            NodeKind::Ui(ui) => {
                let matching_positions: Vec<usize> = ui
                    .events
                    .iter()
                    .enumerate()
                    .filter(|(_, h)| h.event == handler.event)
                    .map(|(i, _)| i)
                    .collect();
                match index {
                    Some(idx) => {
                        if let Some(&pos) = matching_positions.get(*idx) {
                            ui.events[pos] = handler.clone();
                        } else {
                            ui.events.push(handler.clone());
                        }
                    }
                    None => {
                        if matching_positions.len() == 1 {
                            ui.events[matching_positions[0]] = handler.clone();
                        } else {
                            ui.events.push(handler.clone());
                        }
                    }
                }
                Ok(())
            }
            _ => Err(PatchError::IncompatibleDelta {
                id: target.id.clone(),
                delta: "upsert_ui_event".to_string(),
            }),
        },
        PatchDelta::AppendUiEvent { handler } => match &mut target.kind {
            NodeKind::Ui(ui) => {
                ui.events.push(handler.clone());
                Ok(())
            }
            _ => Err(PatchError::IncompatibleDelta {
                id: target.id.clone(),
                delta: "append_ui_event".to_string(),
            }),
        },
        PatchDelta::ReplaceUiEvents { event, handlers } => match &mut target.kind {
            NodeKind::Ui(ui) => {
                ui.events.retain(|h| &h.event != event);
                ui.events.extend(handlers.iter().cloned());
                Ok(())
            }
            _ => Err(PatchError::IncompatibleDelta {
                id: target.id.clone(),
                delta: "replace_ui_events".to_string(),
            }),
        },
        PatchDelta::RemoveUiEvent { event } => match &mut target.kind {
            NodeKind::Ui(ui) => {
                ui.events.retain(|h| &h.event != event);
                Ok(())
            }
            _ => Err(PatchError::IncompatibleDelta {
                id: target.id.clone(),
                delta: "remove_ui_event".to_string(),
            }),
        },
        PatchDelta::SetSignalInit { init } => match &mut target.kind {
            NodeKind::Signal(sig) => {
                sig.init = init.clone();
                Ok(())
            }
            _ => Err(PatchError::IncompatibleDelta {
                id: target.id.clone(),
                delta: "set_signal_init".to_string(),
            }),
        },
        PatchDelta::UpsertModelField { field } => match &mut target.kind {
            NodeKind::Model(m) => {
                if let Some(existing) = m.fields.iter_mut().find(|f| f.name == field.name) {
                    *existing = field.clone();
                } else {
                    m.fields.push(field.clone());
                }
                Ok(())
            }
            _ => Err(PatchError::IncompatibleDelta {
                id: target.id.clone(),
                delta: "upsert_model_field".to_string(),
            }),
        },
        PatchDelta::RemoveModelField { name } => match &mut target.kind {
            NodeKind::Model(m) => {
                m.fields.retain(|f| &f.name != name);
                Ok(())
            }
            _ => Err(PatchError::IncompatibleDelta {
                id: target.id.clone(),
                delta: "remove_model_field".to_string(),
            }),
        },
        PatchDelta::SetBody { body } => match &mut target.kind {
            NodeKind::Mw(mw) => {
                mw.body = body.clone();
                Ok(())
            }
            NodeKind::Api(api) => {
                api.body = body.clone();
                Ok(())
            }
            _ => Err(PatchError::IncompatibleDelta {
                id: target.id.clone(),
                delta: "set_body".to_string(),
            }),
        },
    }
}
