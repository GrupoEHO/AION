#![allow(unused_imports)]
use std::collections::{BTreeMap, HashMap, HashSet};

use aion_ast::{
    ActionNode, AionType, ApiNode, ApiOutput, BinaryOp, CfgVar, ComputedNode, Diagnostic,
    DiagnosticReport, EnumNode, EventAction, Expr, ExprKind, ExtNode, FieldDef, FlowControl,
    FnNode, JobNode, ModelNode, MwNode, NodeId, NodeKind, NodePrefix, Phase, Program, PropValue,
    SignalNode, Span, SrvNode, Stmt, TaskNode, TestNode, TestStmt, ThemeNode, ThemeToken, UiArg,
    UiBody, UiNode,
};
use aion_ext::{ExtManifest, ExtRegistry};

use super::Checker;
use super::layout_and_security::*;

impl<'a> Checker<'a> {
    pub(super) fn collect_list_item_scopes(&mut self) -> HashMap<NodeId, AionType> {
        let mut item_scopes: HashMap<NodeId, AionType> = HashMap::new();

        fn propagate(
            id: &NodeId,
            elem_ty: &AionType,
            uis: &HashMap<NodeId, (&UiNode, Span)>,
            out: &mut HashMap<NodeId, AionType>,
            visited: &mut HashSet<NodeId>,
        ) {
            if !visited.insert(id.clone()) {
                return;
            }
            out.insert(id.clone(), elem_ty.clone());
            if let Some((ui, _)) = uis.get(id) {
                // Stop if nested LIST defines its own data source
                let own_list_sig = ui.widget == "LIST" && ui.list_bind_signal().is_some();
                if !own_list_sig {
                    if let UiBody::Children(children) = &ui.body {
                        for ch in children {
                            propagate(ch, elem_ty, uis, out, visited);
                        }
                    }
                }
            }
        }

        let list_bindings: Vec<(NodeId, Span, NodeId, Vec<NodeId>)> = self
            .program
            .nodes
            .iter()
            .filter_map(|n| {
                let NodeKind::Ui(ui) = &n.kind else {
                    return None;
                };
                if ui.widget != "LIST" {
                    return None;
                }
                let sig_id = ui.list_bind_signal()?.clone();
                let mut children = match &ui.body {
                    UiBody::Children(ch) => ch.clone(),
                    _ => Vec::new(),
                };
                // Swipe action panels render per row, so they share the row's `item`/`index` scope.
                children.extend(ui.swipe_start().cloned());
                children.extend(ui.swipe_end().cloned());
                Some((n.id.clone(), n.span, sig_id, children))
            })
            .collect();

        for (list_id, span, sig_id, children) in list_bindings {
            match self.signal_or_computed_ty(&sig_id) {
                Some(AionType::List(elem_ty)) => {
                    let mut visited = HashSet::new();
                    for ch in &children {
                        propagate(ch, elem_ty, &self.uis, &mut item_scopes, &mut visited);
                    }
                }
                Some(other) => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!(
                                "dynamic `LIST` `{list_id}` requires a `list<T>` signal, but `{sig_id}` has type `{other}`"
                            ),
                            span,
                        )
                        .with_node_id(list_id.as_str())
                        .with_expected("list<T>")
                        .with_found(other.to_string()),
                    );
                }
                None => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_NODE",
                            Phase::Checker,
                            format!(
                                "dynamic `LIST` `{list_id}` references undefined signal `{sig_id}`"
                            ),
                            span,
                        )
                        .with_node_id(list_id.as_str())
                        .with_fix_hint(format!(
                            "Declare `{sig_id}:list<#M0>=[]` before referencing it in `{list_id}`."
                        )),
                    );
                }
            }
        }

        item_scopes
    }

    pub(super) fn check_item_template_interpolations(
        &mut self,
        node_id: &NodeId,
        template: &str,
        item_ty: Option<&AionType>,
        span: Span,
    ) {
        let mut rest = template;
        while let Some(open) = rest.find("{item") {
            let after = &rest[open + 1..];
            let Some(close) = after.find('}') else {
                break;
            };
            let raw_expr = after[..close].trim();
            rest = &after[close + 1..];
            // Support null-coalescing `{item.campo ?? 0}` by validating the LHS item reference.
            let expr_str = raw_expr
                .split_once("??")
                .map(|(lhs, _)| lhs.trim())
                .unwrap_or(raw_expr);

            if expr_str != "item" && !expr_str.starts_with("item.") {
                continue;
            }
            let Some(elem_ty) = item_ty else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_UNKNOWN_IDENT",
                        Phase::Checker,
                        format!(
                            "UI node `{node_id}` uses `{{{expr_str}}}` outside of a dynamic `LIST[dir:col, gap:8, bind:#S_list]`"
                        ),
                        span,
                    )
                    .with_node_id(node_id.as_str())
                    .with_fix_hint(
                        "Place this node inside a `LIST[dir:col, gap:8, bind:#S_items]{...}` bound to a `list<T>` signal.",
                    ),
                );
                continue;
            };

            if let Some(field) = expr_str.strip_prefix("item.") {
                if let AionType::ModelRef(model_id) = elem_ty {
                    if let Some((model, _)) = self.models.get(model_id) {
                        if !model.fields.iter().any(|f| f.name == field) {
                            let known: Vec<&str> =
                                model.fields.iter().map(|f| f.name.as_str()).collect();
                            let suggestion = closest_match(field, &known, 2);
                            let hint = match suggestion {
                                Some(s) => format!(
                                    "Did you mean `{{item.{s}}}`? Available fields on `{}`: {}.",
                                    model.name,
                                    known.join(", ")
                                ),
                                None => format!(
                                    "Available fields on `{}`: {}.",
                                    model.name,
                                    known.join(", ")
                                ),
                            };
                            let mut diag = Diagnostic::error(
                                "E_UNKNOWN_FIELD",
                                Phase::Checker,
                                format!(
                                    "UI template `{{item.{field}}}` in `{node_id}` references unknown field `{field}` on `{}` ({model_id})",
                                    model.name
                                ),
                                span,
                            )
                            .with_node_id(node_id.as_str())
                            .with_expected(known.join(", "))
                            .with_found(field.to_string())
                            .with_fix_hint(hint);
                            if let Some(suggested_field) = suggestion {
                                if let Some(orig_node) = self.program.get(node_id) {
                                    let mut fixed_node = orig_node.clone();
                                    if let NodeKind::Ui(ref mut fixed_ui) = fixed_node.kind {
                                        if let UiBody::Text {
                                            template: ref mut txt,
                                            ..
                                        } = fixed_ui.body
                                        {
                                            *txt = txt.replace(
                                                &format!("{{item.{field}}}"),
                                                &format!("{{item.{suggested_field}}}"),
                                            );
                                        }
                                    }
                                    let mut fixed_code = String::new();
                                    aion_ast::format_flat_node(&fixed_node, &mut fixed_code);
                                    diag = diag.with_suggested_patch(serde_json::json!({
                                        "op": "UPSERT",
                                        "code": fixed_code.trim()
                                    }));
                                }
                            }
                            self.diagnostics.push(diag);
                        }
                    }
                }
            }
        }
    }

    pub(super) fn check_ui_nodes(&mut self) {
        let item_scopes = self.collect_list_item_scopes();

        for node in &self.program.nodes {
            if let NodeKind::Ui(ui) = &node.kind {
                if ui.widget == "IMG"
                    && !ui
                        .args
                        .iter()
                        .any(|a| matches!(a, UiArg::Named { key, .. } if key == "alt"))
                {
                    self.diagnostics.push(
                        Diagnostic::warning(
                            "W_A11Y_MISSING_ALT",
                            Phase::Checker,
                            format!("IMG `{}` has no `alt` description", node.id),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_expected("alt:\"<description>\"")
                        .with_found("missing alt")
                        .with_fix_hint("Add `alt:\"Describe the image\"` (use `alt:\"\"` for decorative images)."),
                    );
                }
                for arg_val in ui.all_arg_values() {
                    if let UiArg::ThemeToken(tok) = arg_val {
                        if !self.theme_tokens.contains_key(tok) {
                            let mut known: Vec<&str> =
                                self.theme_tokens.keys().map(String::as_str).collect();
                            known.sort();
                            let mut diag = Diagnostic::error(
                                "E_UNKNOWN_THEME_TOKEN",
                                Phase::Checker,
                                format!(
                                    "UI node `{}` references unknown theme token `theme.{tok}`",
                                    node.id
                                ),
                                node.span,
                            )
                            .with_node_id(node.id.as_str())
                            .with_expected(known.join(", "))
                            .with_found(tok.clone())
                            .with_fix_hint(if known.is_empty() {
                                format!("Declare `#THEME{{{tok}: #2563EB}}` before using `theme.{tok}`.")
                            } else {
                                format!("Use one of: {} or add `{tok}` to `#THEME`.", known.join(", "))
                            });
                            if let Some(best) = closest_match(tok, &known, 3) {
                                let rendered = aion_ast::format_node(node);
                                let from = format!("theme.{tok}");
                                let to = format!("theme.{best}");
                                if rendered.contains(&from) {
                                    diag = diag.with_suggested_patch(serde_json::json!({
                                        "op": "UPSERT",
                                        "code": rendered.replacen(&from, &to, 1)
                                    }));
                                }
                            }
                            self.diagnostics.push(diag);
                        }
                    }
                }
                let mut ui_locals: HashMap<String, AionType> = HashMap::new();
                if let Some(elem_ty) = item_scopes.get(&node.id) {
                    ui_locals.insert("item".to_string(), elem_ty.clone());
                    ui_locals.insert("index".to_string(), AionType::I32);
                } else if ui.widget == "CANVAS" {
                    ui_locals.insert(
                        "item".to_string(),
                        AionType::Map(Box::new(AionType::Str), Box::new(AionType::F64)),
                    );
                }

                match &ui.body {
                    UiBody::Children(children) => {
                        for child in children {
                            if !self.uis.contains_key(child) {
                                let msg = if self.program.get(child).is_some() {
                                    format!(
                                        "UI node `{}` child `{child}` is not a `#N` UI node",
                                        node.id
                                    )
                                } else {
                                    format!(
                                        "UI node `{}` references undefined child node `{child}`",
                                        node.id
                                    )
                                };
                                self.diagnostics.push(
                                    Diagnostic::error("E_UNKNOWN_NODE", Phase::Checker, msg, node.span)
                                        .with_node_id(node.id.as_str())
                                        .with_fix_hint(format!(
                                            "Declare `{child}` as a `#N` node or remove it from `{}`.",
                                            node.id
                                        )),
                                );
                            }
                        }
                    }
                    UiBody::Text {
                        template,
                        interpolations,
                    } => {
                        for sig_id in interpolations {
                            if self.signal_or_computed_ty(sig_id).is_none() {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNKNOWN_NODE",
                                        Phase::Checker,
                                        format!(
                                            "UI node `{}` text interpolation references undefined signal `{sig_id}`",
                                            node.id
                                        ),
                                        node.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_fix_hint(format!(
                                        "Declare signal `{sig_id}` (e.g. `{sig_id}:str=\"\"`) or computed signal `{sig_id}:str=...`."
                                    )),
                                );
                            }
                        }
                        self.check_item_template_interpolations(
                            &node.id,
                            template,
                            item_scopes.get(&node.id),
                            node.span,
                        );
                    }
                    UiBody::Empty | UiBody::Options(_) => {}
                }

                if ui.widget == "LIST" {
                    if ui.list_bind_signal().is_some()
                        && !ui.has_flag("noscroll")
                        && !ui.has_flag("wrap")
                    {
                        let is_row = matches!(
                            ui.get_arg("dir", 0),
                            Some(UiArg::Ident(d)) if d == "h" || d == "row"
                        );
                        let has_main_size = if is_row {
                            ui.get_named("w").is_some()
                        } else {
                            ui.get_named("h").is_some()
                        };
                        if !has_main_size {
                            let mut parent_of: HashMap<&NodeId, &NodeId> = HashMap::new();
                            for (pid, (pui, _)) in &self.uis {
                                if let UiBody::Children(chs) = &pui.body {
                                    for ch in chs {
                                        parent_of.insert(ch, pid);
                                    }
                                }
                            }
                            let mut cur = parent_of.get(&node.id).copied();
                            let mut visited = HashSet::new();
                            while let Some(pid) = cur {
                                if !visited.insert(pid) {
                                    break;
                                }
                                if let Some((pui, _)) = self.uis.get(pid) {
                                    if pui.widget == "FLEX" && pui.has_flag("scroll") {
                                        let prop = if is_row { "w" } else { "h" };
                                        self.diagnostics.push(
                                            Diagnostic::warning(
                                                "W_UNVIRTUALIZED_DYNAMIC_LIST",
                                                Phase::Checker,
                                                format!(
                                                    "dynamic `LIST` `{}` has no explicit `{prop}` inside scrollable `FLEX` `{pid}`, which can disable virtualization on large datasets",
                                                    node.id
                                                ),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_fix_hint(format!(
                                                "Give `{}` an explicit `{prop}:...` or remove `scroll:true` from `{pid}` and let the `LIST` own scrolling with `grow:1`.",
                                                node.id
                                            )),
                                        );
                                        break;
                                    }
                                    if pui.widget == "ROOT" || pui.widget == "ROUTER" || pui.widget == "MODAL" {
                                        break;
                                    }
                                }
                                cur = parent_of.get(pid).copied();
                            }
                        }
                    }
                    for key in ["swipe_start", "swipe_end"] {
                        let Some(arg) = ui.get_named(key) else { continue };
                        let target = match arg {
                            UiArg::NodeRef(id) => Some(id),
                            _ => None,
                        };
                        match target {
                            Some(id) if self.uis.contains_key(id) => {
                                if ui.list_bind_signal().is_none() {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_PROP",
                                            Phase::Checker,
                                            format!(
                                                "`{key}` on `LIST` `{}` requires a dynamic list (`bind:#S_items`)",
                                                node.id
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_fix_hint(
                                            "Add `bind:#S_items` bound to a `list<T>` signal so each row has an item to act on.",
                                        ),
                                    );
                                }
                            }
                            Some(id) => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNKNOWN_NODE",
                                        Phase::Checker,
                                        format!(
                                            "`{key}` on `LIST` `{}` references `{id}`, which is not a declared `#N` UI node",
                                            node.id
                                        ),
                                        node.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_fix_hint(format!(
                                        "Declare `{id}:FLEX[...]{{ BTN/ICON/TXT actions }}` or fix the reference."
                                    )),
                                );
                            }
                            None => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!("`{key}` on `LIST` `{}` must reference a `#N` UI node", node.id),
                                        node.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("#N_actions")
                                    .with_fix_hint(format!("Use `{key}:#N_row_actions`.")),
                                );
                            }
                        }
                    }

                    let has_reorder_handler = ui.events.iter().any(|h| h.event == "reorder");
                    let is_reorderable = ui.has_flag("reorderable");
                    let has_drag_handle = ui.has_flag("drag_handle");
                    if is_reorderable {
                        match ui.list_bind_signal() {
                            None => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_INVALID_PROP",
                                        Phase::Checker,
                                        format!(
                                            "`reorderable` on `LIST` `{}` requires a dynamic list (`bind:#S_items`)",
                                            node.id
                                        ),
                                        node.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_fix_hint(
                                        "Add `bind:#S_items` bound to a `list<T>` signal so rows can be reordered.",
                                    ),
                                );
                            }
                            Some(sig_id) if !has_reorder_handler && self.computed.contains_key(sig_id) => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_READONLY_SIGNAL",
                                        Phase::Checker,
                                        format!(
                                            "`reorderable` `LIST` `{}` cannot auto-reorder read-only computed signal `{sig_id}`",
                                            node.id
                                        ),
                                        node.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("mutable #S_<id> signal or explicit @reorder handler")
                                    .with_found(sig_id.to_string())
                                    .with_fix_hint(format!(
                                        "Bind `{}` to a mutable `#S_*` list signal, or add `@reorder->...` to handle reordering manually.",
                                        node.id
                                    )),
                                );
                            }
                            Some(_) => {}
                        }
                    }
                    if has_drag_handle && !is_reorderable {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_INVALID_PROP",
                                Phase::Checker,
                                format!(
                                    "`drag_handle` on `LIST` `{}` requires `reorderable:true`",
                                    node.id
                                ),
                                node.span,
                            )
                            .with_node_id(node.id.as_str())
                            .with_fix_hint(format!(
                                "Add `reorderable:true` to `{}` to enable drag-and-drop reordering.",
                                node.id
                            )),
                        );
                    }
                }

                // Validate widget is either one of the 16 frozen base primitives or a declared #EXT widget (`alias.Widget`).
                let mut ext_widget_ctx: Option<(&str, &aion_ext::ExtWidgetSpec)> = None;
                if let Some((alias, widget_name)) = ui.widget.split_once('.') {
                    match self.ext_nodes.get(alias).copied() {
                        Some((_, Some(manifest), _)) => {
                            if let Some(wspec) = manifest.widgets.get(widget_name) {
                                ext_widget_ctx = Some((alias, wspec));
                                let min_args = wspec.args.iter().filter(|a| !a.opt).count();
                                let max_args = wspec.args.len();
                                if ui.args.len() < min_args || ui.args.len() > max_args {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_EXT_ARG_COUNT",
                                            Phase::Ext,
                                            format!(
                                                "external widget `{alias}.{widget_name}` in `{}` expects {min_args}..={max_args} args, found {}",
                                                node.id, ui.args.len()
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str()),
                                    );
                                }
                                let allowed_keys: Vec<&str> =
                                    wspec.args.iter().map(|a| a.n.as_str()).collect();
                                for arg in &ui.args {
                                    match arg {
                                        UiArg::Named { key, value } => {
                                            if !allowed_keys.contains(&key.as_str()) {
                                                let suggestion = closest_match(key, &allowed_keys, 2);
                                                let hint = match suggestion {
                                                    Some(s) => format!(
                                                        "Did you mean `{s}`? Supported properties on `{alias}.{widget_name}`: {}.",
                                                        allowed_keys.join(", ")
                                                    ),
                                                    None => format!(
                                                        "Use a supported property on `{alias}.{widget_name}`: {}.",
                                                        allowed_keys.join(", ")
                                                    ),
                                                };
                                                let mut diag = Diagnostic::error(
                                                    "E_UNKNOWN_UI_PROP",
                                                    Phase::Ext,
                                                    format!(
                                                        "unknown property `{key}` on external widget `{alias}.{widget_name}` in `{}`",
                                                        node.id
                                                    ),
                                                    node.span,
                                                )
                                                .with_node_id(node.id.as_str())
                                                .with_expected(allowed_keys.join(", "))
                                                .with_found(key.clone())
                                                .with_fix_hint(hint);
                                                if let Some(suggested_key) = suggestion {
                                                    let mut fixed_node = node.clone();
                                                    if let NodeKind::Ui(ref mut fixed_ui) = fixed_node.kind {
                                                        for a in &mut fixed_ui.args {
                                                            if let UiArg::Named { key: k, .. } = a {
                                                                if k == key {
                                                                    *k = suggested_key.to_string();
                                                                }
                                                            }
                                                        }
                                                    }
                                                    let mut fixed_code = String::new();
                                                    aion_ast::format_flat_node(&fixed_node, &mut fixed_code);
                                                    diag = diag.with_suggested_patch(serde_json::json!({
                                                        "op": "UPSERT",
                                                        "code": fixed_code.trim()
                                                    }));
                                                }
                                                self.diagnostics.push(diag);
                                            }
                                            if let UiArg::NodeRef(sig_id) = value.as_ref() {
                                                if self.signal_or_computed_ty(sig_id).is_none() {
                                                    self.diagnostics.push(
                                                        Diagnostic::error(
                                                            "E_UNKNOWN_NODE",
                                                            Phase::Checker,
                                                            format!(
                                                                "external widget `{}` ({alias}.{widget_name}) binds property `{key}` to undefined signal `{sig_id}`",
                                                                node.id
                                                            ),
                                                            node.span,
                                                        )
                                                        .with_node_id(node.id.as_str())
                                                        .with_fix_hint(format!(
                                                            "Declare signal `{sig_id}` before binding it to `{}`.",
                                                            node.id
                                                        )),
                                                    );
                                                }
                                            }
                                        }
                                        UiArg::NodeRef(sig_id) => {
                                            if self.signal_or_computed_ty(sig_id).is_none() {
                                                self.diagnostics.push(
                                                    Diagnostic::error(
                                                        "E_UNKNOWN_NODE",
                                                        Phase::Checker,
                                                        format!(
                                                            "external widget `{}` ({alias}.{widget_name}) binds to undefined signal `{sig_id}`",
                                                            node.id
                                                        ),
                                                        node.span,
                                                    )
                                                    .with_node_id(node.id.as_str())
                                                    .with_fix_hint(format!(
                                                        "Declare signal `{sig_id}` before binding it to `{}`.",
                                                        node.id
                                                    )),
                                                );
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            } else {
                                let known: Vec<&str> = manifest.widgets.keys().map(String::as_str).collect();
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_EXT_WIDGET_NOT_FOUND",
                                        Phase::Ext,
                                        format!(
                                            "widget `{widget_name}` does not exist on external module `{}@{}` (alias `{alias}`)",
                                            manifest.id, manifest.ver
                                        ),
                                        node.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected(known.join(", "))
                                    .with_found(ui.widget.clone())
                                    .with_fix_hint(format!(
                                        "Use a widget declared in `{}` manifest ({}) or compose from the 16 base primitives.",
                                        manifest.id, known.join(", ")
                                    )),
                                );
                            }
                        }
                        Some((_, None, _)) => {}
                        None => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_EXT",
                                    Phase::Ext,
                                    format!("UI node `{}` references undeclared `#EXT` alias `{alias}`", node.id),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_fix_hint(format!("Declare `#EXT:{alias} = \"org/pkg@1.0\"` at the top of the file.")),
                            );
                        }
                    }
                } else if !aion_ast::is_base_widget(&ui.widget) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_WIDGET",
                            Phase::Checker,
                            format!(
                                "unknown widget `{}` in `{}` (not one of the 16 base primitives)",
                                ui.widget, node.id
                            ),
                            node.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_expected("ROOT, FLEX, LIST, ROUTER, MODAL, NAV, BTN, INP, SEL, SW, TXT, IMG, ICON, PROG, RING, CANVAS, or alias.ExtWidget")
                        .with_found(ui.widget.clone())
                        .with_fix_hint("Use one of the 16 base primitives, import a pure-AION library with `#USE`, or declare a native `#EXT` widget."),
                    );
                } else if let Some(wspec) = aion_ast::base_widget_spec(&ui.widget) {
                    // Validate named key:value property names against the canonical spec.
                    for arg in &ui.args {
                        if let UiArg::Named { key, value } = arg {
                            if matches!(key.as_str(), "visible" | "visible_mobile" | "visible_tablet" | "visible_desktop") {
                                match value.as_ref() {
                                    UiArg::Bool(_) => {}
                                    UiArg::NodeRef(sig_id) => {
                                        if let Some(ty) = self.signal_or_computed_ty(sig_id) {
                                            if *ty != AionType::Bool
                                                && *ty != AionType::Any
                                                && *ty != AionType::Unknown
                                            {
                                                self.diagnostics.push(
                                                    Diagnostic::error(
                                                        "E_TYPE_MISMATCH",
                                                        Phase::Checker,
                                                        format!(
                                                            "UI node `{}` `visible` requires a `bool` signal, found `{}` (`{ty}`)",
                                                            node.id, sig_id
                                                        ),
                                                        node.span,
                                                    )
                                                    .with_node_id(node.id.as_str())
                                                    .with_expected("bool")
                                                    .with_found(ty.to_string())
                                                    .with_fix_hint(format!(
                                                        "Bind `visible` to a `bool` signal (e.g. `#S_show:bool = true` or `#C_show:bool = ...`)."
                                                    )),
                                                );
                                            }
                                        } else {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_UNKNOWN_NODE",
                                                    Phase::Checker,
                                                    format!(
                                                        "UI node `{}` `visible` references undefined signal `{}`",
                                                        node.id, sig_id
                                                    ),
                                                    node.span,
                                                )
                                                .with_node_id(node.id.as_str())
                                                .with_fix_hint(format!("Declare `{sig_id}:bool = true` before using it in `visible:{sig_id}`.")),
                                            );
                                        }
                                    }
                                    UiArg::Expr(expr) => {
                                        let ty = self.eval_expr(node.id.as_str(), expr, &ui_locals, None);
                                        if ty != AionType::Bool
                                            && ty != AionType::Any
                                            && ty != AionType::Unknown
                                        {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_TYPE_MISMATCH",
                                                    Phase::Checker,
                                                    format!(
                                                        "UI node `{}` `visible` expression must evaluate to `bool`, found `{ty}`",
                                                        node.id
                                                    ),
                                                    node.span,
                                                )
                                                .with_node_id(node.id.as_str())
                                                .with_expected("bool")
                                                .with_found(ty.to_string())
                                                .with_fix_hint(
                                                    "Use a boolean expression in `visible:` (e.g. `visible:item.uid != #S_uid`).",
                                                ),
                                            );
                                        }
                                    }
                                    _ => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "UI node `{}` `visible` must be `bool`, `#S_bool` / `#C_bool`, or a `bool` expression",
                                                    node.id
                                                ),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_expected("bool | #S_<id>:bool | #C_<id>:bool | <bool_expr>"),
                                        );
                                    }
                                }
                                continue;
                            }
                            if key == "tooltip" {
                                match value.as_ref() {
                                    UiArg::Str(tpl) => {
                                        self.check_item_template_interpolations(
                                            &node.id,
                                            tpl,
                                            item_scopes.get(&node.id),
                                            node.span,
                                        );
                                        let mut rest = tpl.as_str();
                                        while let Some(open) = rest.find("{#") {
                                            let after = &rest[open + 1..];
                                            let Some(close) = after.find('}') else {
                                                break;
                                            };
                                            let expr_str = after[..close].trim();
                                            rest = &after[close + 1..];
                                            let sig_part = expr_str
                                                .split('.')
                                                .next()
                                                .unwrap_or(expr_str)
                                                .trim();
                                            if (sig_part.starts_with("#S") || sig_part.starts_with("#C"))
                                                && self.signal_or_computed_ty(&NodeId::new(sig_part)).is_none()
                                            {
                                                self.diagnostics.push(
                                                    Diagnostic::error(
                                                        "E_UNKNOWN_NODE",
                                                        Phase::Checker,
                                                        format!(
                                                            "UI node `{}` `tooltip` references undefined signal `{sig_part}`",
                                                            node.id
                                                        ),
                                                        node.span,
                                                    )
                                                    .with_node_id(node.id.as_str())
                                                    .with_fix_hint(format!(
                                                        "Declare signal `{sig_part}` before interpolating it in `tooltip` on `{}`.",
                                                        node.id
                                                    )),
                                                );
                                            }
                                        }
                                    }
                                    UiArg::NodeRef(sig_id) => {
                                        if self.signal_or_computed_ty(sig_id).is_none() {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_UNKNOWN_NODE",
                                                    Phase::Checker,
                                                    format!(
                                                        "UI node `{}` `tooltip` references undefined signal `{sig_id}`",
                                                        node.id
                                                    ),
                                                    node.span,
                                                )
                                                .with_node_id(node.id.as_str())
                                                .with_fix_hint(format!(
                                                    "Declare `{sig_id}:str = \"...\"` before using it in `tooltip:{sig_id}`."
                                                )),
                                            );
                                        }
                                    }
                                    UiArg::Expr(expr) => {
                                        let _ = self.eval_expr(node.id.as_str(), expr, &ui_locals, None);
                                    }
                                    _ => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "UI node `{}` `tooltip` must be a string, `#S_str` / `#C_str`, or expression",
                                                    node.id
                                                ),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_expected("str | #S_<id>:str | #C_<id>:str")
                                            .with_found(format!("{value:?}"))
                                            .with_fix_hint("Use `tooltip:\"Texto\"` or `tooltip:#S_hint`."),
                                        );
                                    }
                                }
                                continue;
                            }
                            let valid = wspec.positional_keys.contains(&key.as_str())
                                || wspec.extra_keys.contains(&key.as_str());
                            if !valid {
                                let mut allowed: Vec<&str> = wspec.positional_keys.to_vec();
                                allowed.extend_from_slice(wspec.extra_keys);
                                let suggestion = canonical_ui_prop_alias(key)
                                    .filter(|alias| allowed.contains(alias))
                                    .or_else(|| closest_match(key, &allowed, 2));
                                let hint = match suggestion {
                                    Some(s) => format!(
                                        "Did you mean `{s}`? Supported properties on `{}`: {}.",
                                        wspec.name,
                                        allowed.join(", ")
                                    ),
                                    None => format!(
                                        "Use a supported property on `{}`: {}.",
                                        wspec.name,
                                        allowed.join(", ")
                                    ),
                                };
                                let mut diag = Diagnostic::error(
                                    "E_UNKNOWN_UI_PROP",
                                    Phase::Checker,
                                    format!(
                                        "unknown property `{key}` on `{}` widget `{}`",
                                        wspec.name, node.id
                                    ),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected(allowed.join(", "))
                                .with_found(key.clone())
                                .with_fix_hint(hint);
                                if let Some(suggested_key) = suggestion {
                                    let mut fixed_node = node.clone();
                                    if let NodeKind::Ui(ref mut fixed_ui) = fixed_node.kind {
                                        for a in &mut fixed_ui.args {
                                            if let UiArg::Named { key: k, .. } = a {
                                                if k == key {
                                                    *k = suggested_key.to_string();
                                                }
                                            }
                                        }
                                    }
                                    let mut fixed_code = String::new();
                                    aion_ast::format_flat_node(&fixed_node, &mut fixed_code);
                                    diag = diag.with_suggested_patch(serde_json::json!({
                                        "op": "UPSERT",
                                        "code": fixed_code.trim()
                                    }));
                                }
                                self.diagnostics.push(diag);
                            } else if let UiArg::Expr(expr) = value.as_ref() {
                                let _ = self.eval_expr(node.id.as_str(), expr, &ui_locals, None);
                            } else if key == "shadow" {
                                let sval = match value.as_ref() {
                                    UiArg::Ident(s) | UiArg::Str(s) => Some(s.as_str()),
                                    _ => None,
                                };
                                if !matches!(sval, Some("none" | "sm" | "md" | "lg")) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "invalid `shadow` value on `{}`: expected one of none, sm, md, lg",
                                                node.id
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("none | sm | md | lg")
                                        .with_found(format!("{value:?}"))
                                        .with_fix_hint("Use `shadow:none`, `shadow:sm`, `shadow:md`, or `shadow:lg`."),
                                    );
                                }
                            } else if key == "grad_dir" {
                                let gval = match value.as_ref() {
                                    UiArg::Ident(s) | UiArg::Str(s) => Some(s.as_str()),
                                    _ => None,
                                };
                                if !matches!(gval, Some("row" | "col" | "diag")) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "invalid `grad_dir` value on `{}`: expected row, col, or diag",
                                                node.id
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("row | col | diag")
                                        .with_found(format!("{value:?}"))
                                        .with_fix_hint("Use `grad_dir:row`, `grad_dir:col`, or `grad_dir:diag`."),
                                    );
                                }
                            } else if matches!(key.as_str(), "dir" | "dir_mobile" | "dir_tablet" | "dir_desktop")
                                && matches!(ui.widget.as_str(), "FLEX" | "LIST")
                            {
                                if let UiArg::Ident(s) | UiArg::Str(s) = value.as_ref() {
                                    if !matches!(s.as_str(), "col" | "row" | "v" | "h") {
                                        let suggestion = canonical_flex_prop_value_alias(key, s)
                                            .or_else(|| closest_match(s, &["col", "row"], 2));
                                        let mut diag = Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "invalid `{key}` value `{s}` on `{}`: expected `col` or `row`",
                                                node.id
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("col | row")
                                        .with_found(s.clone())
                                        .with_fix_hint(match suggestion {
                                            Some(best) => format!("Did you mean `{key}:{best}`? Use `col` or `row`."),
                                            None => format!("Use `{key}:col` or `{key}:row`."),
                                        });
                                        if let Some(best) = suggestion {
                                            let mut fixed_node = node.clone();
                                            if let NodeKind::Ui(ref mut fixed_ui) = fixed_node.kind {
                                                for a in &mut fixed_ui.args {
                                                    if let UiArg::Named { key: k, value: v } = a {
                                                        if k == key {
                                                            *v = Box::new(UiArg::Ident(best.to_string()));
                                                        }
                                                    }
                                                }
                                            }
                                            diag = diag.with_suggested_patch(serde_json::json!({
                                                "op": "UPSERT",
                                                "code": aion_ast::format_node(&fixed_node)
                                            }));
                                        }
                                        self.diagnostics.push(diag);
                                    }
                                }
                            } else if key == "justify" && ui.widget == "FLEX" {
                                if let UiArg::Ident(s) | UiArg::Str(s) = value.as_ref() {
                                    let valid_vals = [
                                        "start",
                                        "center",
                                        "end",
                                        "space_between",
                                        "space_around",
                                        "s",
                                        "c",
                                        "e",
                                        "sb",
                                        "sa",
                                    ];
                                    if !valid_vals.contains(&s.as_str()) {
                                        let canonical_vals = [
                                            "start",
                                            "center",
                                            "end",
                                            "space_between",
                                            "space_around",
                                        ];
                                        let suggestion = canonical_flex_prop_value_alias(key, s)
                                            .or_else(|| closest_match(s, &canonical_vals, 2));
                                        let mut diag = Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "invalid `justify` value `{s}` on `{}`: expected start, center, end, space_between, or space_around",
                                                node.id
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("start | center | end | space_between | space_around")
                                        .with_found(s.clone())
                                        .with_fix_hint(match suggestion {
                                            Some(best) => format!("Did you mean `justify:{best}`?"),
                                            None => "Use `start`, `center`, `end`, `space_between`, or `space_around`.".to_string(),
                                        });
                                        if let Some(best) = suggestion {
                                            let mut fixed_node = node.clone();
                                            if let NodeKind::Ui(ref mut fixed_ui) = fixed_node.kind {
                                                for a in &mut fixed_ui.args {
                                                    if let UiArg::Named { key: k, value: v } = a {
                                                        if k == key {
                                                            *v = Box::new(UiArg::Ident(best.to_string()));
                                                        }
                                                    }
                                                }
                                            }
                                            diag = diag.with_suggested_patch(serde_json::json!({
                                                "op": "UPSERT",
                                                "code": aion_ast::format_node(&fixed_node)
                                            }));
                                        }
                                        self.diagnostics.push(diag);
                                    }
                                }
                            } else if key == "align" && ui.widget == "FLEX" {
                                if let UiArg::Ident(s) | UiArg::Str(s) = value.as_ref() {
                                    let valid_vals = [
                                        "start", "center", "end", "stretch", "s", "c", "e", "st",
                                    ];
                                    if !valid_vals.contains(&s.as_str()) {
                                        let canonical_vals = ["start", "center", "end", "stretch"];
                                        let suggestion = canonical_flex_prop_value_alias(key, s)
                                            .or_else(|| closest_match(s, &canonical_vals, 2));
                                        let mut diag = Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "invalid `align` value `{s}` on `{}`: expected start, center, end, or stretch",
                                                node.id
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("start | center | end | stretch")
                                        .with_found(s.clone())
                                        .with_fix_hint(match suggestion {
                                            Some(best) => format!("Did you mean `align:{best}`?"),
                                            None => "Use `start`, `center`, `end`, or `stretch`.".to_string(),
                                        });
                                        if let Some(best) = suggestion {
                                            let mut fixed_node = node.clone();
                                            if let NodeKind::Ui(ref mut fixed_ui) = fixed_node.kind {
                                                for a in &mut fixed_ui.args {
                                                    if let UiArg::Named { key: k, value: v } = a {
                                                        if k == key {
                                                            *v = Box::new(UiArg::Ident(best.to_string()));
                                                        }
                                                    }
                                                }
                                            }
                                            diag = diag.with_suggested_patch(serde_json::json!({
                                                "op": "UPSERT",
                                                "code": aion_ast::format_node(&fixed_node)
                                            }));
                                        }
                                        self.diagnostics.push(diag);
                                    }
                                }
                            } else if key == "align" && ui.widget == "TXT" {
                                let aval = match value.as_ref() {
                                    UiArg::Ident(s) | UiArg::Str(s) => Some(s.as_str()),
                                    _ => None,
                                };
                                if !matches!(aval, Some("left" | "center" | "right")) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "invalid TXT `align` value on `{}`: expected left, center, or right",
                                                node.id
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("left | center | right")
                                        .with_found(format!("{value:?}"))
                                        .with_fix_hint("Use `align:left`, `align:center`, or `align:right`."),
                                    );
                                }
                            } else if key == "role" && ui.widget == "TXT" {
                                let rval = match value.as_ref() {
                                    UiArg::Ident(s) | UiArg::Str(s) => Some(s.as_str()),
                                    _ => None,
                                };
                                if !matches!(rval, Some("h1" | "h2" | "h3" | "h4" | "p" | "label")) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "invalid TXT `role` value on `{}`: expected h1, h2, h3, h4, p, or label",
                                                node.id
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("h1 | h2 | h3 | h4 | p | label")
                                        .with_found(format!("{value:?}"))
                                        .with_fix_hint("Use `role:h1`, `role:h2`, `role:h3`, `role:h4`, `role:p`, or `role:label`."),
                                    );
                                }
                            } else if key == "alt" && ui.widget == "IMG" {
                                match value.as_ref() {
                                    UiArg::Str(_) | UiArg::NodeRef(_) | UiArg::Expr(_) | UiArg::Ident(_) => {}
                                    _ => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!("`alt` on IMG `{}` must be a string", node.id),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_expected("str")
                                            .with_found(format!("{value:?}"))
                                            .with_fix_hint("Use `alt:\"Description\"`."),
                                        );
                                    }
                                }
                            } else if key == "aria_label" && matches!(ui.widget.as_str(), "BTN" | "INP" | "SEL" | "SELECT" | "SW" | "SWITCH") {
                                match value.as_ref() {
                                    UiArg::Str(_) | UiArg::NodeRef(_) | UiArg::Expr(_) | UiArg::Ident(_) => {}
                                    _ => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!("`aria_label` on `{}` must be a string", node.id),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_expected("str")
                                            .with_found(format!("{value:?}"))
                                            .with_fix_hint("Use `aria_label:\"Accessible label\"`."),
                                        );
                                    }
                                }
                            } else if key == "disabled" {
                                match value.as_ref() {
                                    UiArg::Bool(_) => {}
                                    UiArg::NodeRef(sig_id) => {
                                        match self.signal_or_computed_ty(sig_id) {
                                            Some(AionType::Bool) | Some(AionType::Any) => {}
                                            Some(other) => {
                                                self.diagnostics.push(
                                                    Diagnostic::error(
                                                        "E_TYPE_MISMATCH",
                                                        Phase::Checker,
                                                        format!(
                                                            "`disabled` on `{}` requires `bool`, found `{sig_id}:{other}`",
                                                            node.id
                                                        ),
                                                        node.span,
                                                    )
                                                    .with_node_id(node.id.as_str())
                                                    .with_expected("bool")
                                                    .with_found(other.to_string()),
                                                );
                                            }
                                            None => {
                                                self.diagnostics.push(
                                                    Diagnostic::error(
                                                        "E_UNKNOWN_NODE",
                                                        Phase::Checker,
                                                        format!(
                                                            "`disabled` on `{}` references undefined signal `{sig_id}`",
                                                            node.id
                                                        ),
                                                        node.span,
                                                    )
                                                    .with_node_id(node.id.as_str()),
                                                );
                                            }
                                        }
                                    }
                                    _ => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "`disabled` on `{}` requires strict `bool` or `#S_bool`/`#C_bool`",
                                                    node.id
                                                ),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_expected("bool | #S_bool | #C_bool"),
                                        );
                                    }
                                }
                            } else if matches!(key.as_str(), "italic" | "underline" | "strike") {
                                if !matches!(value.as_ref(), UiArg::Bool(_)) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!("`{key}` on `{}` requires strict `bool`", node.id),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("bool"),
                                    );
                                }
                            } else if key == "opacity" {
                                let num = match value.as_ref() {
                                    UiArg::Float(f) => Some(*f),
                                    UiArg::Int(n) => Some(*n as f64),
                                    _ => None,
                                };
                                if !matches!(num, Some(v) if (0.0..=1.0).contains(&v)) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_PROP",
                                            Phase::Checker,
                                            format!(
                                                "`opacity` on `{}` must be a number between 0.0 and 1.0",
                                                node.id
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("0.0..=1.0")
                                        .with_found(format!("{value:?}")),
                                    );
                                }
                            } else if key == "sheet" {
                                let sh = match value.as_ref() {
                                    UiArg::Ident(s) | UiArg::Str(s) => Some(s.as_str()),
                                    _ => None,
                                };
                                if !matches!(sh, Some("center" | "bottom" | "right")) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "invalid `sheet` on `{}`: expected center, bottom, or right",
                                                node.id
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("center | bottom | right")
                                        .with_found(format!("{value:?}")),
                                    );
                                }
                            } else if key == "anim" {
                                let an = match value.as_ref() {
                                    UiArg::Ident(s) | UiArg::Str(s) => Some(s.as_str()),
                                    _ => None,
                                };
                                if !matches!(an, Some("none" | "fade" | "slide_up" | "slide_left" | "scale")) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "invalid `anim` on `{}`: expected none, fade, slide_up, slide_left, or scale",
                                                node.id
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("none | fade | slide_up | slide_left | scale")
                                        .with_found(format!("{value:?}")),
                                    );
                                }
                            } else if key == "anim_ms" {
                                if !matches!(value.as_ref(), UiArg::Int(n) if *n > 0) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_PROP",
                                            Phase::Checker,
                                            format!(
                                                "`anim_ms` on `{}` must be a positive integer (milliseconds)",
                                                node.id
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("i32 > 0"),
                                    );
                                }
                            } else if key == "type" && ui.widget == "INP" {
                                let tval = match value.as_ref() {
                                    UiArg::Ident(s) | UiArg::Str(s) => Some(s.as_str()),
                                    _ => None,
                                };
                                if !matches!(
                                    tval,
                                    Some(
                                        "text"
                                            | "password"
                                            | "email"
                                            | "number"
                                            | "date"
                                            | "time"
                                            | "datetime"
                                            | "range"
                                            | "color"
                                    )
                                ) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "invalid INP `type` on `{}`: expected text, password, email, number, date, time, datetime, range, or color",
                                                node.id
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("text | password | email | number | date | time | datetime | range | color")
                                        .with_found(format!("{value:?}")),
                                    );
                                }
                            } else if matches!(key.as_str(), "min" | "max") && ui.widget == "INP" {
                                let inp_type = ui.get_named("type").and_then(|a| match a {
                                    UiArg::Ident(s) | UiArg::Str(s) => Some(s.as_str()),
                                    _ => None,
                                });
                                let is_temporal = matches!(inp_type, Some("date" | "time" | "datetime"));
                                if is_temporal {
                                    match value.as_ref() {
                                        UiArg::Str(_) => {}
                                        UiArg::NodeRef(sig_id) => {
                                            match self.signal_or_computed_ty(sig_id) {
                                                Some(AionType::Str) | Some(AionType::Ts) | Some(AionType::Any) => {}
                                                Some(other) => {
                                                    self.diagnostics.push(
                                                        Diagnostic::error(
                                                            "E_TYPE_MISMATCH",
                                                            Phase::Checker,
                                                            format!(
                                                                "`{key}` on date/time INP `{}` expects `str` or `ts`, found `{sig_id}:{other}`",
                                                                node.id
                                                            ),
                                                            node.span,
                                                        )
                                                        .with_node_id(node.id.as_str())
                                                        .with_expected("str | ts | #S_str | #C_str")
                                                        .with_found(other.to_string()),
                                                    );
                                                }
                                                None => {
                                                    self.diagnostics.push(
                                                        Diagnostic::error(
                                                            "E_UNKNOWN_NODE",
                                                            Phase::Checker,
                                                            format!(
                                                                "`{key}` on `{}` references undefined signal `{sig_id}`",
                                                                node.id
                                                            ),
                                                            node.span,
                                                        )
                                                        .with_node_id(node.id.as_str()),
                                                    );
                                                }
                                            }
                                        }
                                        _ => {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_TYPE_MISMATCH",
                                                    Phase::Checker,
                                                    format!(
                                                        "`{key}` on date/time INP `{}` expects a date string or `#S_str`/`#C_str`",
                                                        node.id
                                                    ),
                                                    node.span,
                                                )
                                                .with_node_id(node.id.as_str())
                                                .with_expected("str | #S_str | #C_str")
                                                .with_found(format!("{value:?}")),
                                            );
                                        }
                                    }
                                } else if !matches!(value.as_ref(), UiArg::Int(_) | UiArg::Float(_)) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!("`{key}` on `{}` expects a number", node.id),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("i32 | f64"),
                                    );
                                }
                            } else if key == "step" && ui.widget == "INP" {
                                if !matches!(value.as_ref(), UiArg::Int(_) | UiArg::Float(_)) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!("`step` on `{}` expects a number", node.id),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("i32 | f64"),
                                    );
                                }
                            } else if matches!(key.as_str(), "format" | "display_format" | "locale")
                                && ui.widget == "INP"
                            {
                                match value.as_ref() {
                                    UiArg::Str(_) => {}
                                    UiArg::NodeRef(sig_id) => {
                                        if !matches!(
                                            self.signal_or_computed_ty(sig_id),
                                            Some(AionType::Str) | Some(AionType::Any)
                                        ) {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_TYPE_MISMATCH",
                                                    Phase::Checker,
                                                    format!("`{key}` on `{}` expects `str`", node.id),
                                                    node.span,
                                                )
                                                .with_node_id(node.id.as_str())
                                                .with_expected("str"),
                                            );
                                        }
                                    }
                                    _ => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!("`{key}` on `{}` expects a string literal or `#S_str`", node.id),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_expected("str")
                                            .with_found(format!("{value:?}")),
                                        );
                                    }
                                }
                            } else if key == "first_day" && ui.widget == "INP" {
                                if !matches!(value.as_ref(), UiArg::Int(0 | 1)) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_PROP",
                                            Phase::Checker,
                                            format!("`first_day` on `{}` must be `0` (Sunday) or `1` (Monday)", node.id),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("0 | 1")
                                        .with_found(format!("{value:?}")),
                                    );
                                }
                            } else if key == "clearable" && ui.widget == "INP" {
                                match value.as_ref() {
                                    UiArg::Bool(_) => {}
                                    UiArg::NodeRef(sig_id) => {
                                        if !matches!(
                                            self.signal_or_computed_ty(sig_id),
                                            Some(AionType::Bool) | Some(AionType::Any)
                                        ) {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_TYPE_MISMATCH",
                                                    Phase::Checker,
                                                    format!("`clearable` on `{}` requires `bool`", node.id),
                                                    node.span,
                                                )
                                                .with_node_id(node.id.as_str())
                                                .with_expected("bool"),
                                            );
                                        }
                                    }
                                    _ => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!("`clearable` on `{}` requires strict `bool` or `#S_bool`", node.id),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_expected("bool | #S_bool | #C_bool")
                                            .with_found(format!("{value:?}")),
                                        );
                                    }
                                }
                            } else if key == "picker_mode" && ui.widget == "INP" {
                                let pm = match value.as_ref() {
                                    UiArg::Ident(s) | UiArg::Str(s) => Some(s.as_str()),
                                    _ => None,
                                };
                                if !matches!(pm, Some("calendar" | "native")) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "invalid `picker_mode` on `{}`: expected `calendar` or `native`",
                                                node.id
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("calendar | native")
                                        .with_found(format!("{value:?}"))
                                        .with_fix_hint("Use `picker_mode:\"calendar\"` or `picker_mode:\"native\"`."),
                                    );
                                }
                            } else if matches!(key.as_str(), "cols" | "cols_mobile" | "cols_tablet" | "cols_desktop") {
                                if !matches!(value.as_ref(), UiArg::Int(n) if *n > 0) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_INVALID_PROP",
                                            Phase::Checker,
                                            format!("`{key}` on `{}` must be an integer >= 1", node.id),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("i32 >= 1"),
                                    );
                                }
                            } else if matches!(key.as_str(), "stack" | "snap" | "wrap" | "reorderable" | "drag_handle") {
                                if !matches!(value.as_ref(), UiArg::Bool(_)) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!("`{key}` on `{}` requires strict `bool`", node.id),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_expected("bool"),
                                    );
                                }
                            } else if key == "skeleton" {
                                match value.as_ref() {
                                    UiArg::Bool(_) => {}
                                    UiArg::NodeRef(sig_id) => {
                                        if !matches!(
                                            self.signal_or_computed_ty(sig_id),
                                            Some(AionType::Bool) | Some(AionType::Any)
                                        ) {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_TYPE_MISMATCH",
                                                    Phase::Checker,
                                                    format!("`skeleton` on `{}` requires `bool` signal", node.id),
                                                    node.span,
                                                )
                                                .with_node_id(node.id.as_str())
                                                .with_expected("bool"),
                                            );
                                        }
                                    }
                                    _ => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!("`skeleton` on `{}` requires `bool` or `#S_bool`", node.id),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_expected("bool | #S_bool"),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }

                if ui.widget == "ICON" {
                    if let UiBody::Text { template, .. } = &ui.body {
                        if !template.contains('{') {
                            let icon_ref = template.trim();
                            if let Some((alias, icon_name)) = icon_ref.split_once(':') {
                                match self.ext_nodes.get(alias) {
                                    Some((_, Some(manifest), _)) => {
                                        if !manifest.icons.contains_key(icon_name) {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_UNKNOWN_ICON",
                                                    Phase::Ext,
                                                    format!(
                                                        "icon `{icon_name}` is not exported by `#EXT:{alias}` ({})",
                                                        manifest.id
                                                    ),
                                                    node.span,
                                                )
                                                .with_node_id(node.id.as_str())
                                                .with_found(icon_ref.to_string())
                                                .with_fix_hint(format!(
                                                    "Add `{icon_name}` to `icons` in `{}` or use an available icon.",
                                                    manifest.id
                                                )),
                                            );
                                        }
                                    }
                                    Some((_, None, _)) => {}
                                    None => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_UNKNOWN_EXT",
                                                Phase::Ext,
                                                format!(
                                                    "ICON `{}` references undeclared `#EXT` icon pack alias `{alias}`",
                                                    node.id
                                                ),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_fix_hint(format!(
                                                "Declare `#EXT:{alias} = \"org/icons@1.0\"` at the top of the file."
                                            )),
                                        );
                                    }
                                }
                            } else if !icon_ref.is_empty() && !aion_ext::is_std_icon(icon_ref) {
                                let std_map = aion_ext::std_icons();
                                let std_names: Vec<&str> = std_map.keys().copied().collect();
                                let suggestion = std_icon_alias(icon_ref)
                                    .filter(|a| aion_ext::is_std_icon(a))
                                    .or_else(|| closest_match(icon_ref, &std_names, 2));
                                let hint = match suggestion {
                                    Some(s) => format!(
                                        "Did you mean `\"{s}\"`? Use a standard icon from `aion/std` or an external pack `\"alias:name\"`."
                                    ),
                                    None => "Use a standard icon from `aion/std` (e.g. `home`, `add`, `edit`, `trash`, `play`, `settings`) or an external pack `\"alias:name\"`.".to_string(),
                                };
                                let mut diag = Diagnostic::error(
                                    "E_UNKNOWN_ICON",
                                    Phase::Checker,
                                    format!(
                                        "unknown built-in icon `{icon_ref}` in `{}`",
                                        node.id
                                    ),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_found(icon_ref.to_string())
                                .with_fix_hint(hint);
                                if let Some(suggested_icon) = suggestion {
                                    let mut fixed_node = node.clone();
                                    if let NodeKind::Ui(ref mut fixed_ui) = fixed_node.kind {
                                        fixed_ui.body = UiBody::Text {
                                            template: suggested_icon.to_string(),
                                            interpolations: Vec::new(),
                                        };
                                    }
                                    let mut fixed_code = String::new();
                                    aion_ast::format_flat_node(&fixed_node, &mut fixed_code);
                                    diag = diag.with_suggested_patch(serde_json::json!({
                                        "op": "UPSERT",
                                        "code": fixed_code.trim()
                                    }));
                                }
                                self.diagnostics.push(diag);
                            }
                        }
                    }
                }

                let bound_spec: Option<(&str, usize, bool)> = match ui.widget.as_str() {
                    "INP" | "SEL" | "SELECT" | "SW" | "SWITCH" => Some(("bind", 4, true)),
                    "RING" => Some(("bind", 4, false)),
                    "PROG" => Some(("bind", 5, false)),
                    "CANVAS" => Some(("bind", 3, false)),
                    "MODAL" => Some(("open", 0, false)),
                    _ => None,
                };
                if let Some((bkey, bi, must_be_mutable)) = bound_spec {
                    if let Some(UiArg::NodeRef(sig_id)) = ui.get_arg(bkey, bi) {
                        if must_be_mutable && self.computed.contains_key(sig_id) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_READONLY_SIGNAL",
                                    Phase::Checker,
                                    format!(
                                        "input widget `{}` ({}) cannot bind to read-only computed signal `{sig_id}`",
                                        node.id, ui.widget
                                    ),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("mutable #S signal")
                                .with_found(sig_id.as_str())
                                .with_fix_hint(format!(
                                    "Bind `{}` to a mutable `#S_*` signal instead of `{sig_id}`.",
                                    node.id
                                )),
                            );
                        } else if let Some(bound_ty) = self.signal_or_computed_ty(sig_id) {
                            // Strict boolean rule for SW / SWITCH and MODAL (DESIGN_GUIDELINES.md Rule 2).
                            if matches!(ui.widget.as_str(), "SW" | "SWITCH" | "MODAL")
                                && *bound_ty != AionType::Bool
                                && *bound_ty != AionType::Any
                                && *bound_ty != AionType::Unknown
                            {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "`{}` widget `{}` requires a `bool` signal, but `{sig_id}` has type `{bound_ty}`",
                                            ui.widget, node.id
                                        ),
                                        node.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("bool")
                                    .with_found(bound_ty.to_string())
                                    .with_fix_hint(format!(
                                        "Change `{sig_id}` to `bool` (e.g. `{sig_id}:bool = false`)."
                                    )),
                                );
                            }
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_NODE",
                                    Phase::Checker,
                                    format!(
                                        "UI widget `{}` ({}) binds to undefined signal `{sig_id}`",
                                        node.id, ui.widget
                                    ),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_fix_hint(format!(
                                    "Declare signal `{sig_id}` before binding it to `{}`.",
                                    node.id
                                )),
                            );
                        }
                    }
                }

                if matches!(ui.widget.as_str(), "SEL" | "SELECT") {
                    if let Some(s_arg) = ui.get_named("searchable") {
                        if !matches!(s_arg, UiArg::Bool(_)) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "`SEL` widget `{}` prop `searchable` requires strict `bool` (`true` or `false`)",
                                        node.id
                                    ),
                                    node.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("bool")
                                .with_found(format!("{s_arg:?}"))
                                .with_fix_hint("Use `searchable:true` or `searchable:false`."),
                            );
                        }
                    }
                    if let Some(sb_arg) = ui.get_named("search_bind") {
                        match sb_arg {
                            UiArg::NodeRef(sig_id) if sig_id.as_str().starts_with("#S_") => {
                                if !self.signals.contains_key(sig_id) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_UNKNOWN_NODE",
                                            Phase::Checker,
                                            format!(
                                                "`SEL` `{}` prop `search_bind` references undefined signal `{sig_id}`",
                                                node.id
                                            ),
                                            node.span,
                                        )
                                        .with_node_id(node.id.as_str())
                                        .with_fix_hint(format!(
                                            "Declare signal `{sig_id}:str = \"\"` before binding it to `{}`.",
                                            node.id
                                        )),
                                    );
                                }
                            }
                            other => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "`SEL` `{}` prop `search_bind` expects a mutable signal reference `#S_*`",
                                            node.id
                                        ),
                                        node.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("#S_query")
                                    .with_found(format!("{other:?}")),
                                );
                            }
                        }
                    }
                    if let Some(opt_arg) = ui.get_named("options") {
                        match opt_arg {
                            UiArg::NodeRef(opt_sig) => {
                                let opt_ty = self
                                    .signals
                                    .get(opt_sig)
                                    .map(|(s, _)| s.ty.clone())
                                    .or_else(|| self.computed.get(opt_sig).map(|(c, _)| c.ty.clone()));
                                match opt_ty {
                                    Some(AionType::List(elem_ty)) => {
                                        if let AionType::ModelRef(mid) = elem_ty.as_ref() {
                                            if let Some((model, _)) = self.models.get(mid).copied() {
                                                let valid_fields: Vec<&str> = model
                                                    .fields
                                                    .iter()
                                                    .map(|f| f.name.as_str())
                                                    .collect();
                                                for prop_key in ["value_field", "label_field"] {
                                                    if let Some(UiArg::Str(fname)) =
                                                        ui.get_named(prop_key)
                                                    {
                                                        if !model
                                                            .fields
                                                            .iter()
                                                            .any(|f| f.name == *fname)
                                                        {
                                                            self.diagnostics.push(
                                                                Diagnostic::error(
                                                                    "E_UNKNOWN_FIELD",
                                                                    Phase::Checker,
                                                                    format!(
                                                                        "`SEL` `{}` prop `{prop_key}` references unknown field `{fname}` on model `{mid}`",
                                                                        node.id
                                                                    ),
                                                                    node.span,
                                                                )
                                                                .with_node_id(node.id.as_str())
                                                                .with_expected(valid_fields.join(", "))
                                                                .with_found(fname.clone()),
                                                            );
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    Some(other) => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "`SEL` `{}` prop `options` expects `list<T>`, found `{other}` on `{opt_sig}`",
                                                    node.id
                                                ),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str())
                                            .with_expected("list<T>")
                                            .with_found(other.to_string()),
                                        );
                                    }
                                    None => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_UNKNOWN_NODE",
                                                Phase::Checker,
                                                format!(
                                                    "`SEL` `{}` prop `options` references undefined signal `{opt_sig}`",
                                                    node.id
                                                ),
                                                node.span,
                                            )
                                            .with_node_id(node.id.as_str()),
                                        );
                                    }
                                }
                            }
                            other => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "`SEL` `{}` prop `options` expects a signal reference `#S_*` or `#C_*` of type `list<T>`",
                                            node.id
                                        ),
                                        node.span,
                                    )
                                    .with_node_id(node.id.as_str())
                                    .with_expected("#S_list | #C_list")
                                    .with_found(format!("{other:?}")),
                                );
                            }
                        }
                    }
                }

                let has_err_handler = ui.events.iter().any(|h| h.event == "err");

                for handler in &ui.events {
                    let mut event_locals = ui_locals.clone();
                    if handler.event == "err" {
                        event_locals.insert(
                            "err".to_string(),
                            AionType::Map(Box::new(AionType::Str), Box::new(AionType::Any)),
                        );
                    }
                    if handler.event == "reorder" {
                        if ui.widget != "LIST" {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_INVALID_PROP",
                                    Phase::Checker,
                                    format!(
                                        "`@reorder` is only supported on `LIST` widgets, found `{}` on `{}`",
                                        ui.widget, node.id
                                    ),
                                    handler.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("LIST")
                                .with_found(ui.widget.clone())
                                .with_fix_hint("Attach `@reorder->...` to a `LIST[reorderable:true, bind:#S_items]` node."),
                            );
                        } else {
                            event_locals.insert("from".to_string(), AionType::I32);
                            event_locals.insert("to".to_string(), AionType::I32);
                            event_locals.insert("index".to_string(), AionType::I32);
                            if let Some(sig_id) = ui.list_bind_signal() {
                                if let Some(AionType::List(elem_ty)) = self.signal_or_computed_ty(sig_id) {
                                    event_locals.insert("item".to_string(), elem_ty.as_ref().clone());
                                }
                            }
                        }
                    }
                    if handler.event == "key" {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_INVALID_KEY_COMBO",
                                Phase::Checker,
                                format!(
                                    "`@key` on `{}` requires a key combo in angle brackets (e.g. `@key<Ctrl+S>`)",
                                    node.id
                                ),
                                handler.span,
                            )
                            .with_node_id(node.id.as_str())
                            .with_expected("@key<Ctrl+S> | @key<Escape> | @key<Enter>")
                            .with_found("@key")
                            .with_fix_hint("Specify a valid shortcut combo such as `@key<Ctrl+S>` or `@key<Escape>`."),
                        );
                    } else if let Some(raw_combo) = handler.event.strip_prefix("key:") {
                        if let Err(err_msg) = aion_ast::spec::normalize_key_combo(raw_combo) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_INVALID_KEY_COMBO",
                                    Phase::Checker,
                                    format!(
                                        "invalid keyboard shortcut `@key<{raw_combo}>` on `{}`: {err_msg}",
                                        node.id
                                    ),
                                    handler.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("@key<Ctrl+S> | @key<Ctrl+Shift+P> | @key<Escape> | @key<Enter>")
                                .with_found(format!("@key<{raw_combo}>"))
                                .with_fix_hint("Use canonical modifiers (`Ctrl`, `Alt`, `Shift`, `Meta`) plus a single key (`A`-`Z`, `0`-`9`, `F1`-`F12`, `Enter`, `Escape`, `Tab`, `Space`, `Backspace`, `Delete`, `ArrowUp`/`Down`/`Left`/`Right`)."),
                            );
                        }
                    }
                    if let Some((alias, wspec)) = ext_widget_ctx {
                        let is_builtin_ev = matches!(
                            handler.event.as_str(),
                            "err" | "loading" | "init" | "tap" | "change" | "search" | "context"
                        ) || handler.event.starts_with("tick")
                            || handler.event.starts_with("key:");
                        if !wspec.events.is_empty()
                            && !is_builtin_ev
                            && !wspec.events.iter().any(|e| e == &handler.event)
                        {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_EXT_EVENT",
                                    Phase::Ext,
                                    format!(
                                        "event `@{}` is not declared on external widget `{}` in `{}`",
                                        handler.event, ui.widget, node.id
                                    ),
                                    handler.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected(wspec.events.join(", "))
                                .with_found(format!("@{}", handler.event))
                                .with_fix_hint(format!(
                                    "Use a declared event on `{}`: {}.",
                                    ui.widget,
                                    wspec.events.join(", ")
                                )),
                            );
                        }
                        if let Some(raw_ty) = wspec.event_payloads.get(&handler.event) {
                            if let Ok(mut parsed) = AionType::parse(raw_ty) {
                                attach_ext_alias(&mut parsed, alias);
                                event_locals.insert("item".to_string(), parsed);
                            }
                        } else if !event_locals.contains_key("item") {
                            event_locals.insert(
                                "item".to_string(),
                                AionType::Map(Box::new(AionType::Str), Box::new(AionType::Any)),
                            );
                        }
                    } else if handler.event != "key" && !is_valid_builtin_ui_event(&handler.event) {
                        let suggestion = canonical_ui_event_alias(&handler.event)
                            .or_else(|| closest_match(&handler.event, BUILTIN_UI_EVENTS, 2));
                        let hint = match suggestion {
                            Some(s) => format!(
                                "Did you mean `@{s}`? Valid UI events: {}.",
                                BUILTIN_UI_EVENTS.join(", ")
                            ),
                            None => format!(
                                "Use a valid UI event ({}, `@tick<ms>`, or `@key<Combo>`).",
                                BUILTIN_UI_EVENTS.join(", ")
                            ),
                        };
                        let mut diag = Diagnostic::error(
                            "E_UNKNOWN_UI_EVENT",
                            Phase::Checker,
                            format!(
                                "unknown UI event `@{}` on `{}` widget `{}`",
                                handler.event, ui.widget, node.id
                            ),
                            handler.span,
                        )
                        .with_node_id(node.id.as_str())
                        .with_expected(BUILTIN_UI_EVENTS.join(", "))
                        .with_found(format!("@{}", handler.event))
                        .with_fix_hint(hint);
                        if let Some(suggested_ev) = suggestion {
                            let mut fixed_node = node.clone();
                            if let NodeKind::Ui(ref mut fixed_ui) = fixed_node.kind {
                                for ev in &mut fixed_ui.events {
                                    if ev.event == handler.event {
                                        ev.event = suggested_ev.to_string();
                                    }
                                }
                            }
                            diag = diag.with_suggested_patch(serde_json::json!({
                                "op": "UPSERT",
                                "code": aion_ast::format_node(&fixed_node)
                            }));
                        }
                        self.diagnostics.push(diag);
                    }

                    if let Some(g) = &handler.guard {
                        let guard_ty = self.eval_expr(node.id.as_str(), g, &event_locals, None);
                        if guard_ty != AionType::Bool
                            && guard_ty != AionType::Any
                            && guard_ty != AionType::Unknown
                        {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "event guard `if ...` on `{}` (`@{}`) must evaluate to `bool`, found `{guard_ty}`",
                                        node.id, handler.event
                                    ),
                                    g.span,
                                )
                                .with_node_id(node.id.as_str())
                                .with_expected("bool")
                                .with_found(guard_ty.to_string())
                                .with_fix_hint("Use a strict boolean expression in `if <bool_expr>` (e.g. `#S_running` or `#S_left > 0`)."),
                            );
                        }
                    }
                    self.check_ui_event_action(
                        node.id.as_str(),
                        &handler.event,
                        &handler.action,
                        handler.span,
                        has_err_handler,
                        &event_locals,
                    );
                }
            }
        }
    }

    pub(super) fn check_ui_event_action_list(
        &mut self,
        node_id: &str,
        event_name: &str,
        actions: &[EventAction],
        span: Span,
        has_err_handler: bool,
        ui_locals: &HashMap<String, AionType>,
    ) {
        let mut scoped = ui_locals.clone();
        for inner in actions {
            match inner {
                EventAction::Let { name, value, .. } => {
                    self.warn_uninterpolated_signal_strings(node_id, value);
                    let ty = self.eval_expr(node_id, value, &scoped, None);
                    scoped.insert(name.clone(), ty);
                }
                _ => {
                    self.check_ui_event_action(
                        node_id,
                        event_name,
                        inner,
                        span,
                        has_err_handler,
                        &scoped,
                    );
                }
            }
        }
    }

    pub(super) fn warn_uninterpolated_signal_strings(&mut self, node_id: &str, expr: &Expr) {
        match &expr.kind {
            ExprKind::Str(s) => {
                if let Some(tag) = find_uninterpolated_signal_tag(s) {
                    self.diagnostics.push(
                        Diagnostic::warning(
                            "W_UNINTERPOLATED_STRING",
                            Phase::Checker,
                            format!(
                                "string literal in `{node_id}` contains `{{{tag}}}`, which is not interpolated in action expressions"
                            ),
                            expr.span,
                        )
                        .with_node_id(node_id)
                        .with_expected(format!("TO_STR({tag}) with `+` concatenation"))
                        .with_found(format!("\"{{{tag}}}\""))
                        .with_fix_hint(format!(
                            "Action strings are literal; replace `\"{{{tag}}}\"` with `TO_STR({tag})` (e.g. `\"prefix\" + TO_STR({tag})`)."
                        )),
                    );
                }
            }
            ExprKind::Member { object, .. } | ExprKind::Not(object) => {
                self.warn_uninterpolated_signal_strings(node_id, object);
            }
            ExprKind::Call { callee, args } => {
                self.warn_uninterpolated_signal_strings(node_id, callee);
                for a in args {
                    self.warn_uninterpolated_signal_strings(node_id, a);
                }
            }
            ExprKind::Object(pairs) => {
                for (_, v) in pairs {
                    self.warn_uninterpolated_signal_strings(node_id, v);
                }
            }
            ExprKind::List(items) => {
                for it in items {
                    self.warn_uninterpolated_signal_strings(node_id, it);
                }
            }
            ExprKind::Binary { left, right, .. } => {
                self.warn_uninterpolated_signal_strings(node_id, left);
                self.warn_uninterpolated_signal_strings(node_id, right);
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                self.warn_uninterpolated_signal_strings(node_id, cond);
                self.warn_uninterpolated_signal_strings(node_id, then_expr);
                self.warn_uninterpolated_signal_strings(node_id, else_expr);
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Null
            | ExprKind::Ident(_)
            | ExprKind::NodeRef(_) => {}
        }
    }

    pub(super) fn check_ui_event_action(
        &mut self,
        node_id: &str,
        event_name: &str,
        action: &EventAction,
        span: Span,
        has_err_handler: bool,
        ui_locals: &HashMap<String, AionType>,
    ) {
        match action {
            EventAction::Block { actions } => {
                self.check_ui_event_action_list(
                    node_id,
                    event_name,
                    actions,
                    span,
                    has_err_handler,
                    ui_locals,
                );
            }
            EventAction::For {
                item,
                index,
                iter,
                actions,
            } => {
                self.warn_uninterpolated_signal_strings(node_id, iter);
                let iter_ty = self.eval_expr(node_id, iter, ui_locals, None);
                let elem_ty = match iter_ty {
                    AionType::List(inner) => *inner,
                    AionType::Any | AionType::Unknown => AionType::Any,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_TYPE_MISMATCH",
                                Phase::Checker,
                                format!(
                                    "`for {item} in ...` in `{node_id}` requires `list<T>`, found `{other}`"
                                ),
                                iter.span,
                            )
                            .with_node_id(node_id)
                            .with_expected("list<T>")
                            .with_found(other.to_string()),
                        );
                        AionType::Unknown
                    }
                };
                let mut loop_locals = ui_locals.clone();
                loop_locals.insert(item.clone(), elem_ty);
                if let Some(idx) = index {
                    loop_locals.insert(idx.clone(), AionType::I32);
                }
                self.check_ui_event_action_list(
                    node_id,
                    event_name,
                    actions,
                    span,
                    has_err_handler,
                    &loop_locals,
                );
            }
            EventAction::Let { value, .. } => {
                self.warn_uninterpolated_signal_strings(node_id, value);
                let _ = self.eval_expr(node_id, value, ui_locals, None);
            }
            EventAction::AssignLocal { name, value } => {
                self.warn_uninterpolated_signal_strings(node_id, value);
                if !ui_locals.contains_key(name) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_IDENT",
                            Phase::Checker,
                            format!(
                                "cannot assign to undefined local variable `{name}` in `{node_id}`"
                            ),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_fix_hint(format!(
                            "Declare `let mut {name} = ...` before assigning, or use `#S_{name}` for a signal."
                        )),
                    );
                }
                let _ = self.eval_expr(node_id, value, ui_locals, None);
            }
            EventAction::If {
                cond,
                then_actions,
                else_actions,
            } => {
                self.warn_uninterpolated_signal_strings(node_id, cond);
                let cond_ty = self.eval_expr(node_id, cond, ui_locals, None);
                if cond_ty != AionType::Unknown
                    && cond_ty != AionType::Any
                    && cond_ty != AionType::Bool
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("`if` condition in `{node_id}` requires `bool`, found `{cond_ty}`"),
                            cond.span,
                        )
                        .with_node_id(node_id)
                        .with_expected("bool")
                        .with_found(cond_ty.to_string()),
                    );
                }
                self.check_ui_event_action_list(
                    node_id,
                    event_name,
                    then_actions,
                    span,
                    has_err_handler,
                    ui_locals,
                );
                if let Some(ea) = else_actions {
                    self.check_ui_event_action_list(
                        node_id,
                        event_name,
                        ea,
                        span,
                        has_err_handler,
                        ui_locals,
                    );
                }
            }
            EventAction::Call { api, payload, bind } => {
                self.warn_uninterpolated_signal_strings(node_id, payload);
                if !has_err_handler {
                    self.emit_missing_err_handler(
                        node_id,
                        event_name,
                        format!(
                            "UI node `{node_id}` invokes API `{api}` in `@{event_name}` without a mandatory `@err` handler"
                        ),
                        format!("@{event_name}->CALL({api}, ...)"),
                        span,
                    );
                }

                if let Some((api_node, _)) = self.apis.get(api).copied() {
                    self.check_api_call_payload(node_id, api, api_node, payload, ui_locals);
                    if let Some(assign) = bind {
                        self.check_api_bind(
                            node_id,
                            api_node,
                            &assign.signal,
                            &assign.value,
                            assign.span,
                            ui_locals,
                        );
                    }
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_NODE",
                            Phase::Checker,
                            format!("UI node `{node_id}` calls undefined API `{api}`"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_fix_hint(format!(
                            "Declare `{api}` as an `#API` node or reference an existing endpoint."
                        )),
                    );
                }
            }
            EventAction::Set { signal, value } => {
                self.warn_uninterpolated_signal_strings(node_id, value);
                if !has_err_handler {
                    if let Some(ext_call) = self.expr_contains_async_ext_call(value) {
                        self.emit_missing_err_handler(
                            node_id,
                            event_name,
                            format!(
                                "UI node `{node_id}` invokes async `#EXT` call `{ext_call}` in `@{event_name}` without a mandatory `@err` handler"
                            ),
                            format!("@{event_name}->{signal}={ext_call}(...)"),
                            span,
                        );
                    }
                }
                if self.computed.contains_key(signal) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_READONLY_SIGNAL",
                            Phase::Checker,
                            format!(
                                "cannot assign to read-only computed signal `{signal}` in `{node_id}`"
                            ),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("mutable #S signal")
                        .with_found(signal.as_str())
                        .with_fix_hint(format!(
                            "`{signal}` is derived automatically; mutate its source `#S_*` signals instead."
                        )),
                    );
                } else if let Some((sig, _)) = self.signals.get(signal).copied() {
                    if self.canvas_signals.contains(signal) {
                        if let ExprKind::List(items) = &value.kind {
                            for item in items {
                                self.validate_canvas_cmd_expr(node_id, item, ui_locals);
                            }
                        }
                    }
                    self.check_sql_query_against_model(node_id, value, &sig.ty);
                    if !self.check_expr_compatible(node_id, value, &sig.ty, ui_locals) {
                        let val_ty = self.eval_expr(node_id, value, ui_locals, None);
                        if val_ty != AionType::Unknown && !val_ty.is_assignable_to(&sig.ty) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "cannot assign `{val_ty}` to signal `{signal}` of type `{}`",
                                        sig.ty
                                    ),
                                    span,
                                )
                                .with_node_id(node_id)
                                .with_expected(sig.ty.to_string())
                                .with_found(val_ty.to_string()),
                            );
                        }
                    }
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_NODE",
                            Phase::Checker,
                            format!("UI node `{node_id}` assigns to undefined signal `{signal}`"),
                            span,
                        )
                        .with_node_id(node_id),
                    );
                }
            }
            EventAction::Toast { message } => {
                let msg_ty = self.eval_expr(node_id, message, ui_locals, None);
                if msg_ty != AionType::Unknown && !msg_ty.is_assignable_to(&AionType::Str) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("TOAST expects `str`, found `{msg_ty}`"),
                            message.span,
                        )
                        .with_node_id(node_id)
                        .with_expected("str")
                        .with_found(msg_ty.to_string()),
                    );
                }
                self.warn_if_sensitive_exposure(node_id, "TOAST", message);
            }
            EventAction::Generic { name, args } => {
                if name == "RUN" && !has_err_handler {
                    let mut visited = HashSet::new();
                    if self.action_contains_api_call(action, &mut visited) {
                        self.emit_missing_err_handler(
                            node_id,
                            event_name,
                            format!(
                                "UI node `{node_id}` runs an `#ACT` containing `CALL` in `@{event_name}` without a mandatory `@err` handler"
                            ),
                            format!("@{event_name}->RUN(...)"),
                            span,
                        );
                    } else {
                        let mut ext_visited = HashSet::new();
                        if let Some(ext_call) = self.action_async_ext_call(action, &mut ext_visited)
                        {
                            self.emit_missing_err_handler(
                                node_id,
                                event_name,
                                format!(
                                    "UI node `{node_id}` runs an `#ACT` containing async `#EXT` call `{ext_call}` in `@{event_name}` without a mandatory `@err` handler"
                                ),
                                format!("@{event_name}->RUN(...)"),
                                span,
                            );
                        }
                    }
                } else if !has_err_handler
                    && (name.contains('.') || name == "LOAD_MODULE" || name == "NAV")
                {
                    let mut ext_visited = HashSet::new();
                    if let Some(ext_call) = self.action_async_ext_call(action, &mut ext_visited) {
                        self.emit_missing_err_handler(
                            node_id,
                            event_name,
                            format!(
                                "UI node `{node_id}` invokes async call `{ext_call}` in `@{event_name}` without a mandatory `@err` handler"
                            ),
                            format!("@{event_name}->{ext_call}"),
                            span,
                        );
                    }
                }
                if name == "NOTIFY" {
                    for arg in args {
                        self.warn_if_sensitive_exposure(node_id, "NOTIFY", arg);
                    }
                } else {
                    for arg in args {
                        self.warn_uninterpolated_signal_strings(node_id, arg);
                    }
                }
                self.check_generic_ui_action(node_id, name, args, span, ui_locals);
            }
        }
    }

    pub(super) fn check_generic_ui_action(
        &mut self,
        node_id: &str,
        name: &str,
        args: &[Expr],
        span: Span,
        ui_locals: &HashMap<String, AionType>,
    ) {
        if let Some((alias, method)) = name.split_once('.') {
            let synthetic_call = Expr {
                kind: ExprKind::Call {
                    callee: Box::new(Expr {
                        kind: ExprKind::Member {
                            object: Box::new(Expr {
                                kind: ExprKind::Ident(alias.to_string()),
                                span,
                            }),
                            field: method.to_string(),
                        },
                        span,
                    }),
                    args: args.to_vec(),
                },
                span,
            };
            let _ = self.eval_expr(node_id, &synthetic_call, ui_locals, None);
            return;
        }
        match name {
            "NAV" => {
                if let Some(first) = args.first() {
                    if let ExprKind::NodeRef(target) = &first.kind {
                        if !self.uis.contains_key(target) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_NODE",
                                    Phase::Checker,
                                    format!("NAV in `{node_id}` targets undefined UI screen `{target}`"),
                                    first.span,
                                )
                                .with_node_id(node_id)
                                .with_fix_hint(format!(
                                    "Declare `{target}` as a `#N` screen inside a `ROUTER`."
                                )),
                            );
                        }
                    }
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`NAV` in `{node_id}` expects 1 screen node argument"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("NAV(#N_screen)"),
                    );
                }
            }
            "RUN" => {
                if args.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`RUN` in `{node_id}` expects at least 1 `#ACT` argument"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("RUN(#ACT_name, arg1?, ...)"),
                    );
                    return;
                }
                if let ExprKind::NodeRef(act_id) = &args[0].kind {
                    if let Some((act, _)) = self.actions.get(act_id).copied() {
                        let passed = args.len() - 1;
                        let expected_n = act.params.len();
                        if passed != expected_n {
                            let sig = if act.params.is_empty() {
                                format!("RUN({act_id})")
                            } else {
                                let ps: Vec<String> = act
                                    .params
                                    .iter()
                                    .map(|p| format!("{}:{}", p.name, p.ty))
                                    .collect();
                                format!("RUN({act_id}, {})", ps.join(", "))
                            };
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_ARG_COUNT",
                                    Phase::Checker,
                                    format!(
                                        "`RUN({act_id}, ...)` in `{node_id}` expects {expected_n} argument(s), found {passed}"
                                    ),
                                    span,
                                )
                                .with_node_id(node_id)
                                .with_expected(sig)
                                .with_found(format!("{passed} arg(s)")),
                            );
                        } else {
                            for (param, arg_expr) in act.params.iter().zip(args.iter().skip(1)) {
                                if !self.check_expr_compatible(node_id, arg_expr, &param.ty, ui_locals)
                                {
                                    let actual = self.eval_expr(node_id, arg_expr, ui_locals, None);
                                    if actual != AionType::Unknown
                                        && !actual.is_assignable_to(&param.ty)
                                    {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "argument `{}` to `RUN({act_id}, ...)` expects `{}`, found `{actual}`",
                                                    param.name, param.ty
                                                ),
                                                arg_expr.span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected(param.ty.to_string())
                                            .with_found(actual.to_string()),
                                        );
                                    }
                                }
                            }
                        }
                    } else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!("`RUN` in `{node_id}` references undefined action `{act_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id)
                            .with_fix_hint(format!(
                                "Declare `{act_id} {{ ... }}` before calling `RUN({act_id})`."
                            )),
                        );
                    }
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("`RUN` in `{node_id}` expects an `#ACT_*` node reference"),
                            args[0].span,
                        )
                        .with_node_id(node_id)
                        .with_expected("#ACT_name"),
                    );
                }
            }
            "PUSH" => {
                if args.len() != 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`PUSH` in `{node_id}` expects 2 arguments `(#S_list, item)`"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("PUSH(#S_list, value)"),
                    );
                    return;
                }
                if let ExprKind::NodeRef(sig_id) = &args[0].kind {
                    if self.computed.contains_key(sig_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_READONLY_SIGNAL",
                                Phase::Checker,
                                format!("cannot `PUSH` into read-only computed signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                        return;
                    }
                    if self.canvas_signals.contains(sig_id) {
                        self.validate_canvas_cmd_expr(node_id, &args[1], ui_locals);
                    }
                    if let Some((sig, _)) = self.signals.get(sig_id).copied() {
                        if let AionType::List(elem_ty) = &sig.ty {
                            if !self.check_expr_compatible(node_id, &args[1], elem_ty, ui_locals) {
                                let actual = self.eval_expr(node_id, &args[1], ui_locals, None);
                                if actual != AionType::Unknown && !actual.is_assignable_to(elem_ty) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "`PUSH({sig_id}, ...)` expects element of type `{elem_ty}`, found `{actual}`"
                                            ),
                                            args[1].span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(elem_ty.to_string())
                                        .with_found(actual.to_string()),
                                    );
                                }
                            }
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "`PUSH` target `{sig_id}` must be `list<T>`, found `{}`",
                                        sig.ty
                                    ),
                                    args[0].span,
                                )
                                .with_node_id(node_id)
                                .with_expected("list<T>")
                                .with_found(sig.ty.to_string()),
                            );
                        }
                    } else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!("`PUSH` in `{node_id}` references undefined signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                    }
                } else {
                    self.emit_mutation_target_not_signal(node_id, "PUSH", &args[0]);
                    let _ = self.eval_expr(node_id, &args[1], ui_locals, None);
                }
            }
            "REMOVE" => {
                if args.len() != 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`REMOVE` in `{node_id}` expects 2 arguments `(#S_list, index_or_item)`"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("REMOVE(#S_list, index)"),
                    );
                    return;
                }
                if let ExprKind::NodeRef(sig_id) = &args[0].kind {
                    if self.computed.contains_key(sig_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_READONLY_SIGNAL",
                                Phase::Checker,
                                format!("cannot `REMOVE` from read-only computed signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                        return;
                    }
                    if let Some((sig, _)) = self.signals.get(sig_id).copied() {
                        if !matches!(sig.ty, AionType::List(_)) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "`REMOVE` target `{sig_id}` must be `list<T>`, found `{}`",
                                        sig.ty
                                    ),
                                    args[0].span,
                                )
                                .with_node_id(node_id),
                            );
                        }
                    } else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!("`REMOVE` in `{node_id}` references undefined signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                    }
                } else {
                    self.emit_mutation_target_not_signal(node_id, "REMOVE", &args[0]);
                }
                let _ = self.eval_expr(node_id, &args[1], ui_locals, None);
            }
            "BEEP" => {}
            "LOAD_MODULE" | "UNLOAD_MODULE" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`{name}` in `{node_id}` expects 1 module name argument, found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected(format!("{name}(\"module_name\")")),
                    );
                } else {
                    let arg_ty = self.eval_expr(node_id, &args[0], ui_locals, None);
                    if !matches!(arg_ty, AionType::Str | AionType::Any) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_TYPE_MISMATCH",
                                Phase::Checker,
                                format!("`{name}` in `{node_id}` expects a `str` module name, found `{arg_ty}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id)
                            .with_expected("str")
                            .with_found(arg_ty.to_string()),
                        );
                    }
                    if let ExprKind::Str(mod_name) = &args[0].kind {
                        if !self.deferred_modules.contains_key(mod_name) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_MODULE",
                                    Phase::Checker,
                                    format!(
                                        "`{name}(\"{mod_name}\")` in `{node_id}` references undeclared deferred module `{mod_name}`"
                                    ),
                                    args[0].span,
                                )
                                .with_node_id(node_id)
                                .with_expected("declared #USE_DEFERRED module alias")
                                .with_found(mod_name.clone())
                                .with_fix_hint(format!(
                                    "Declare `#USE_DEFERRED:{mod_name} \"libs/{mod_name}.aion\" entry:#N_scr_{mod_name}` in your entry `.aion` file."
                                )),
                            );
                        }
                    }
                }
            }
            "UNLOAD_MODULES" => {
                if args.len() > 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`UNLOAD_MODULES` in `{node_id}` expects 0 or 1 argument, found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("UNLOAD_MODULES()"),
                    );
                }
                for a in args {
                    let _ = self.eval_expr(node_id, a, ui_locals, None);
                }
            }
            "CLIPBOARD" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`CLIPBOARD` expects 1 argument (text), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("CLIPBOARD(text: str)"),
                    );
                }
                for a in args {
                    let _ = self.eval_expr(node_id, a, ui_locals, None);
                }
            }
            "DOWNLOAD" => {
                if args.is_empty() || args.len() > 3 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!(
                                "`DOWNLOAD` expects 1 to 3 arguments `(data, filename?, mime?)`, found {}",
                                args.len()
                            ),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("DOWNLOAD(data, filename?, mime?)"),
                    );
                }
                for a in args {
                    let _ = self.eval_expr(node_id, a, ui_locals, None);
                }
            }
            "NOTIFY" => {
                if args.len() != 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`NOTIFY` in `{node_id}` expects 2 arguments `(title, body)`"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("NOTIFY(\"Title\", \"Body\")"),
                    );
                }
                for a in args {
                    let _ = self.eval_expr(node_id, a, ui_locals, None);
                }
            }
            "SETAT" => {
                if args.len() != 3 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`SETAT` in `{node_id}` expects 3 arguments `(#S_list, index, value)`"),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("SETAT(#S_list, index, value)"),
                    );
                    return;
                }
                if let ExprKind::NodeRef(sig_id) = &args[0].kind {
                    if self.computed.contains_key(sig_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_READONLY_SIGNAL",
                                Phase::Checker,
                                format!("cannot `SETAT` on read-only computed signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                        return;
                    }
                    if self.canvas_signals.contains(sig_id) {
                        self.validate_canvas_cmd_expr(node_id, &args[2], ui_locals);
                    }
                    match self.signals.get(sig_id).copied() {
                        Some((sig, _)) => match &sig.ty {
                            AionType::List(elem_ty) => {
                                if !self.check_expr_compatible(node_id, &args[2], elem_ty, ui_locals) {
                                    let actual = self.eval_expr(node_id, &args[2], ui_locals, None);
                                    if actual != AionType::Unknown && !actual.is_assignable_to(elem_ty) {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!("`SETAT({sig_id}, ...)` expects `{elem_ty}`, found `{actual}`"),
                                                args[2].span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected(elem_ty.to_string())
                                            .with_found(actual.to_string()),
                                        );
                                    }
                                }
                            }
                            other => self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!("`SETAT` target `{sig_id}` must be `list<T>`, found `{other}`"),
                                    args[0].span,
                                )
                                .with_node_id(node_id),
                            ),
                        },
                        None => self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!("`SETAT` in `{node_id}` references undefined signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        ),
                    }
                } else {
                    self.emit_mutation_target_not_signal(node_id, "SETAT", &args[0]);
                    let _ = self.eval_expr(node_id, &args[2], ui_locals, None);
                }
                let _ = self.eval_expr(node_id, &args[1], ui_locals, None);
            }
            "UPDATE_WHERE" => {
                if args.len() != 4 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!(
                                "`UPDATE_WHERE` in `{node_id}` expects 4 arguments `(#S_list, \"where_field\", match_val, {{field: val}})`"
                            ),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("UPDATE_WHERE(#S_list, \"field\", match_val, { field: val })"),
                    );
                    return;
                }
                let mut elem_model_id: Option<NodeId> = None;
                if let ExprKind::NodeRef(sig_id) = &args[0].kind {
                    if self.computed.contains_key(sig_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_READONLY_SIGNAL",
                                Phase::Checker,
                                format!("cannot `UPDATE_WHERE` on read-only computed signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                        return;
                    }
                    match self.signals.get(sig_id).copied() {
                        Some((sig, _)) => match &sig.ty {
                            AionType::List(elem_ty) => {
                                if let AionType::ModelRef(mid) = elem_ty.as_ref() {
                                    elem_model_id = Some(mid.clone());
                                }
                            }
                            other => self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "`UPDATE_WHERE` target `{sig_id}` must be `list<T>`, found `{other}`"
                                    ),
                                    args[0].span,
                                )
                                .with_node_id(node_id),
                            ),
                        },
                        None => self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!(
                                    "`UPDATE_WHERE` in `{node_id}` references undefined signal `{sig_id}`"
                                ),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        ),
                    }
                } else {
                    self.emit_mutation_target_not_signal(node_id, "UPDATE_WHERE", &args[0]);
                }
                let field_ty = self.eval_expr(node_id, &args[1], ui_locals, None);
                if field_ty != AionType::Unknown && !field_ty.is_assignable_to(&AionType::Str) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("`UPDATE_WHERE` field name must be `str`, found `{field_ty}`"),
                            args[1].span,
                        )
                        .with_node_id(node_id)
                        .with_expected("str")
                        .with_found(field_ty.to_string()),
                    );
                }
                let match_ty = self.eval_expr(node_id, &args[2], ui_locals, None);
                if let Some(mid) = &elem_model_id {
                    if let Some((model, _)) = self.models.get(mid).copied() {
                        if let ExprKind::Str(where_field) = &args[1].kind {
                            match model.fields.iter().find(|f| f.name == *where_field) {
                                Some(mf) => {
                                    if match_ty != AionType::Unknown
                                        && !match_ty.is_assignable_to(&mf.ty)
                                    {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "`UPDATE_WHERE` match value for `{mid}.{where_field}` expects `{}`, found `{match_ty}`",
                                                    mf.ty
                                                ),
                                                args[2].span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected(mf.ty.to_string())
                                            .with_found(match_ty.to_string()),
                                        );
                                    }
                                }
                                None => {
                                    let valid_fields: Vec<&str> =
                                        model.fields.iter().map(|f| f.name.as_str()).collect();
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_UNKNOWN_FIELD",
                                            Phase::Checker,
                                            format!(
                                                "`UPDATE_WHERE` field `{where_field}` does not exist on model `{mid}`"
                                            ),
                                            args[1].span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(valid_fields.join(", "))
                                        .with_found(where_field.clone()),
                                    );
                                }
                            }
                        }
                        let mut patch_locals = ui_locals.clone();
                        patch_locals.insert("cur".to_string(), AionType::ModelRef(mid.clone()));
                        if let ExprKind::Object(pairs) = &args[3].kind {
                            let valid_fields: Vec<&str> =
                                model.fields.iter().map(|f| f.name.as_str()).collect();
                            for (k, v_expr) in pairs {
                                match model.fields.iter().find(|f| f.name == *k) {
                                    Some(mf) => {
                                        let v_ty = self.eval_expr(node_id, v_expr, &patch_locals, None);
                                        if v_ty != AionType::Unknown
                                            && !v_ty.is_assignable_to(&mf.ty)
                                        {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_TYPE_MISMATCH",
                                                    Phase::Checker,
                                                    format!(
                                                        "`UPDATE_WHERE` patch field `{mid}.{k}` expects `{}`, found `{v_ty}`",
                                                        mf.ty
                                                    ),
                                                    v_expr.span,
                                                )
                                                .with_node_id(node_id)
                                                .with_expected(mf.ty.to_string())
                                                .with_found(v_ty.to_string()),
                                            );
                                        }
                                    }
                                    None => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_UNKNOWN_FIELD",
                                                Phase::Checker,
                                                format!(
                                                    "`UPDATE_WHERE` patch field `{k}` does not exist on model `{mid}`"
                                                ),
                                                v_expr.span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected(valid_fields.join(", "))
                                            .with_found(k.clone()),
                                        );
                                    }
                                }
                            }
                        } else {
                            let _ = self.eval_expr(node_id, &args[3], &patch_locals, None);
                        }
                    } else {
                        let mut patch_locals = ui_locals.clone();
                        patch_locals.insert("cur".to_string(), AionType::Any);
                        let _ = self.eval_expr(node_id, &args[3], &patch_locals, None);
                    }
                } else {
                    let mut patch_locals = ui_locals.clone();
                    patch_locals.insert("cur".to_string(), AionType::Any);
                    let _ = self.eval_expr(node_id, &args[3], &patch_locals, None);
                }
            }
            "REMOVE_WHERE" => {
                if args.len() != 3 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!(
                                "`REMOVE_WHERE` in `{node_id}` expects 3 arguments `(#S_list, \"where_field\", match_val)`"
                            ),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("REMOVE_WHERE(#S_list, \"field\", match_val)"),
                    );
                    return;
                }
                let mut elem_model_id: Option<NodeId> = None;
                if let ExprKind::NodeRef(sig_id) = &args[0].kind {
                    if self.computed.contains_key(sig_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_READONLY_SIGNAL",
                                Phase::Checker,
                                format!("cannot `REMOVE_WHERE` on read-only computed signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                        return;
                    }
                    match self.signals.get(sig_id).copied() {
                        Some((sig, _)) => match &sig.ty {
                            AionType::List(elem_ty) => {
                                if let AionType::ModelRef(mid) = elem_ty.as_ref() {
                                    elem_model_id = Some(mid.clone());
                                }
                            }
                            other => self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "`REMOVE_WHERE` target `{sig_id}` must be `list<T>`, found `{other}`"
                                    ),
                                    args[0].span,
                                )
                                .with_node_id(node_id),
                            ),
                        },
                        None => self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_NODE",
                                Phase::Checker,
                                format!(
                                    "`REMOVE_WHERE` in `{node_id}` references undefined signal `{sig_id}`"
                                ),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        ),
                    }
                } else {
                    self.emit_mutation_target_not_signal(node_id, "REMOVE_WHERE", &args[0]);
                }
                let field_ty = self.eval_expr(node_id, &args[1], ui_locals, None);
                if field_ty != AionType::Unknown && !field_ty.is_assignable_to(&AionType::Str) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("`REMOVE_WHERE` field name must be `str`, found `{field_ty}`"),
                            args[1].span,
                        )
                        .with_node_id(node_id)
                        .with_expected("str")
                        .with_found(field_ty.to_string()),
                    );
                }
                let match_ty = self.eval_expr(node_id, &args[2], ui_locals, None);
                if let Some(mid) = &elem_model_id {
                    if let Some((model, _)) = self.models.get(mid).copied() {
                        if let ExprKind::Str(where_field) = &args[1].kind {
                            match model.fields.iter().find(|f| f.name == *where_field) {
                                Some(mf) => {
                                    if match_ty != AionType::Unknown
                                        && !match_ty.is_assignable_to(&mf.ty)
                                    {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "`REMOVE_WHERE` match value for `{mid}.{where_field}` expects `{}`, found `{match_ty}`",
                                                    mf.ty
                                                ),
                                                args[2].span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected(mf.ty.to_string())
                                            .with_found(match_ty.to_string()),
                                        );
                                    }
                                }
                                None => {
                                    let valid_fields: Vec<&str> =
                                        model.fields.iter().map(|f| f.name.as_str()).collect();
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_UNKNOWN_FIELD",
                                            Phase::Checker,
                                            format!(
                                                "`REMOVE_WHERE` field `{where_field}` does not exist on model `{mid}`"
                                            ),
                                            args[1].span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(valid_fields.join(", "))
                                        .with_found(where_field.clone()),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            "TOGGLE_ITEM" => {
                if args.len() != 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!(
                                "`TOGGLE_ITEM` in `{node_id}` expects 2 arguments `(#S_list, value)`"
                            ),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("TOGGLE_ITEM(#S_list, value)"),
                    );
                    return;
                }
                if let ExprKind::NodeRef(sig_id) = &args[0].kind {
                    if self.computed.contains_key(sig_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_READONLY_SIGNAL",
                                Phase::Checker,
                                format!("cannot `TOGGLE_ITEM` on read-only computed signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                    } else if let Some((sig, _)) = self.signals.get(sig_id) {
                        if let AionType::List(elem_ty) = &sig.ty {
                            let elem_ty = elem_ty.as_ref().clone();
                            let val_ty = self.eval_expr(node_id, &args[1], ui_locals, None);
                            if val_ty != AionType::Unknown && !val_ty.is_assignable_to(&elem_ty) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "`TOGGLE_ITEM` value for `{sig_id}` expects `{elem_ty}`, found `{val_ty}`"
                                        ),
                                        args[1].span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(elem_ty.to_string())
                                    .with_found(val_ty.to_string()),
                                );
                            }
                        } else {
                            let other = sig.ty.clone();
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "`TOGGLE_ITEM` target `{sig_id}` must be `list<T>`, found `{other}`"
                                    ),
                                    args[0].span,
                                )
                                .with_node_id(node_id)
                                .with_expected("list<T>")
                                .with_found(other.to_string()),
                            );
                        }
                    } else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_REF",
                                Phase::Checker,
                                format!(
                                    "`TOGGLE_ITEM` in `{node_id}` references undefined signal `{sig_id}`"
                                ),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                    }
                } else {
                    self.emit_mutation_target_not_signal(node_id, "TOGGLE_ITEM", &args[0]);
                    let _ = self.eval_expr(node_id, &args[1], ui_locals, None);
                }
            }
            "MAP_SET" => {
                if args.len() != 3 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!(
                                "`MAP_SET` in `{node_id}` expects 3 arguments `(#S_map, key, value)`"
                            ),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("MAP_SET(#S_map, key, value)"),
                    );
                    return;
                }
                if let ExprKind::NodeRef(sig_id) = &args[0].kind {
                    if self.computed.contains_key(sig_id) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_READONLY_SIGNAL",
                                Phase::Checker,
                                format!("cannot `MAP_SET` on read-only computed signal `{sig_id}`"),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                    } else if let Some((sig, _)) = self.signals.get(sig_id) {
                        if let AionType::Map(k_ty, v_ty) = &sig.ty {
                            let (k_ty, v_ty) = (k_ty.as_ref().clone(), v_ty.as_ref().clone());
                            let key_ty = self.eval_expr(node_id, &args[1], ui_locals, None);
                            let val_ty = self.eval_expr(node_id, &args[2], ui_locals, None);
                            if key_ty != AionType::Unknown && !key_ty.is_assignable_to(&k_ty) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "`MAP_SET` key for `{sig_id}` expects `{k_ty}`, found `{key_ty}`"
                                        ),
                                        args[1].span,
                                    )
                                    .with_node_id(node_id),
                                );
                            }
                            if val_ty != AionType::Unknown && !val_ty.is_assignable_to(&v_ty) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "`MAP_SET` value for `{sig_id}` expects `{v_ty}`, found `{val_ty}`"
                                        ),
                                        args[2].span,
                                    )
                                    .with_node_id(node_id),
                                );
                            }
                        } else {
                            let other = sig.ty.clone();
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "`MAP_SET` target `{sig_id}` must be `map<K,V>`, found `{other}`"
                                    ),
                                    args[0].span,
                                )
                                .with_node_id(node_id)
                                .with_expected("map<K,V>")
                                .with_found(other.to_string()),
                            );
                        }
                    } else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_REF",
                                Phase::Checker,
                                format!(
                                    "`MAP_SET` in `{node_id}` references undefined signal `{sig_id}`"
                                ),
                                args[0].span,
                            )
                            .with_node_id(node_id),
                        );
                    }
                } else {
                    self.emit_mutation_target_not_signal(node_id, "MAP_SET", &args[0]);
                    let _ = self.eval_expr(node_id, &args[1], ui_locals, None);
                    let _ = self.eval_expr(node_id, &args[2], ui_locals, None);
                }
            }
            _ => {
                for a in args {
                    let _ = self.eval_expr(node_id, a, ui_locals, None);
                }
            }
        }
    }

    fn emit_mutation_target_not_signal(
        &mut self,
        node_id: &str,
        op_name: &str,
        target_arg: &Expr,
    ) {
        let (found_desc, fix_hint) = match &target_arg.kind {
            ExprKind::Ident(local_name) => {
                let hint = if op_name == "PUSH" {
                    format!(
                        "`PUSH` only mutates global `#S_*` signals; for local `let mut {local_name}`, use `{local_name} = LIST_PUSH({local_name}, item)` or `PUSH(#S_list, item)` directly."
                    )
                } else {
                    format!(
                        "`{op_name}` only mutates global `#S_*` signals (cannot mutate local variable `{local_name}`); pass a mutable `#S_*` signal as the first argument."
                    )
                };
                (format!("local variable `{local_name}`"), hint)
            }
            _ => {
                let hint = if op_name == "PUSH" {
                    "`PUSH` only mutates global `#S_*` signals; pass a `#S_*` signal (or use `x = LIST_PUSH(x, item)` for local variables).".to_string()
                } else {
                    format!("`{op_name}` only mutates global `#S_*` signals; pass a mutable `#S_*` signal as the first argument.")
                };
                ("non-signal expression".to_string(), hint)
            }
        };
        self.diagnostics.push(
            Diagnostic::error(
                "E_MUTATION_TARGET_NOT_SIGNAL",
                Phase::Checker,
                format!(
                    "`{op_name}` in `{node_id}` requires a mutable `#S_*` signal as its first argument, found {found_desc}"
                ),
                target_arg.span,
            )
            .with_node_id(node_id)
            .with_expected("mutable #S_* signal")
            .with_found(found_desc)
            .with_fix_hint(fix_hint),
        );
    }

    pub(super) fn check_api_call_payload(
        &mut self,
        node_id: &str,
        api_id: &NodeId,
        api: &ApiNode,
        payload: &Expr,
        ui_locals: &HashMap<String, AionType>,
    ) {
        if let ExprKind::Object(entries) = &payload.kind {
            let provided: HashMap<&str, &Expr> =
                entries.iter().map(|(k, v)| (k.as_str(), v)).collect();

            for field in &api.input_fields {
                let is_optional = matches!(field.ty, AionType::Opt(_))
                    || field.constraints.iter().any(|c| c.key == "default");
                match provided.get(field.name.as_str()) {
                    None if is_optional => {}
                    None => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_API_INPUT_MISSING",
                                Phase::Checker,
                                format!(
                                    "CALL({api_id}, ...) in `{node_id}` is missing required input field `{}`: `{}`",
                                    field.name, field.ty
                                ),
                                payload.span,
                            )
                            .with_node_id(node_id)
                            .with_expected(format!("{}: {}", field.name, field.ty))
                            .with_fix_hint(format!(
                                "Add `{}: <{}>` to the payload passed to `{api_id}`.",
                                field.name, field.ty
                            )),
                        );
                    }
                    Some(val_expr) => {
                        if !self.check_expr_compatible(node_id, val_expr, &field.ty, ui_locals) {
                            let actual_ty =
                                self.eval_expr(node_id, val_expr, ui_locals, None);
                            if actual_ty != AionType::Unknown && !actual_ty.is_assignable_to(&field.ty)
                            {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "CALL({api_id}, ...) field `{}` expects `{}`, found `{actual_ty}`",
                                            field.name, field.ty
                                        ),
                                        val_expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(field.ty.to_string())
                                    .with_found(actual_ty.to_string()),
                                );
                            }
                        }
                    }
                }
            }
            for (k, v) in entries {
                if !api.input_fields.iter().any(|f| &f.name == k) {
                    let _ = self.eval_expr(node_id, v, ui_locals, None);
                    let known: Vec<&str> = api
                        .input_fields
                        .iter()
                        .map(|f| f.name.as_str())
                        .collect();
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_INPUT_FIELD",
                            Phase::Checker,
                            format!(
                                "CALL({api_id}, ...) in `{node_id}` passes unknown input field `{k}`"
                            ),
                            v.span,
                        )
                        .with_node_id(node_id)
                        .with_expected(if known.is_empty() {
                            "<none>".to_string()
                        } else {
                            known.join(", ")
                        })
                        .with_found(k.clone())
                        .with_fix_hint(if known.is_empty() {
                            format!("`{api_id}` declares no `IN{{...}}` fields; pass `{{}}`.")
                        } else {
                            format!(
                                "Allowed `IN{{...}}` fields for `{api_id}`: {}.",
                                known.join(", ")
                            )
                        }),
                    );
                }
            }
        } else {
            let _ = self.eval_expr(node_id, payload, ui_locals, None);
        }
    }

    pub(super) fn check_api_bind(
        &mut self,
        node_id: &str,
        api: &ApiNode,
        signal_id: &NodeId,
        value_expr: &Expr,
        span: Span,
        ui_locals: &HashMap<String, AionType>,
    ) {
        let Some((sig, _)) = self.signals.get(signal_id).copied() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "E_UNKNOWN_NODE",
                    Phase::Checker,
                    format!(
                        "UI node `{node_id}` binds result to undefined signal `{signal_id}`"
                    ),
                    span,
                )
                .with_node_id(node_id)
                .with_fix_hint(format!("Declare signal `{signal_id}` before binding to it.")),
            );
            return;
        };

        let mut scope = ui_locals.clone();
        let res_ty = match &api.output {
            Some(ApiOutput::ModelRef(id)) => AionType::ModelRef(id.clone()),
            Some(ApiOutput::Type(ty)) => ty.clone(),
            Some(ApiOutput::Fields(_)) => AionType::Named("__api_out__".to_string()),
            None => AionType::Void,
        };
        scope.insert("res".to_string(), res_ty);

        let val_ty = self.eval_expr(node_id, value_expr, &scope, Some(api));
        let is_compat = match &val_ty {
            AionType::Named(t) if t == "__api_out__" => {
                matches!(&sig.ty, AionType::Any | AionType::Map(_, _))
            }
            _ => val_ty.is_assignable_to(&sig.ty),
        };
        if val_ty != AionType::Unknown && !is_compat {
            self.diagnostics.push(
                Diagnostic::error(
                    "E_TYPE_MISMATCH",
                    Phase::Checker,
                    format!(
                        "cannot bind `{val_ty}` to signal `{signal_id}` of type `{}`",
                        sig.ty
                    ),
                    span,
                )
                .with_node_id(node_id)
                .with_expected(sig.ty.to_string())
                .with_found(val_ty.to_string()),
            );
        }
    }

}

fn find_uninterpolated_signal_tag(s: &str) -> Option<String> {
    let mut rest = s;
    while let Some(open) = rest.find("{#") {
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            break;
        };
        let tag = &after[..close];
        let is_sig_or_comp = (tag.starts_with("#S") || tag.starts_with("#C"))
            && !tag.starts_with("#CFG")
            && !tag.starts_with("#CMP")
            && tag.len() >= 2
            && tag[1..]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
        if is_sig_or_comp {
            return Some(tag.to_string());
        }
        rest = &after[close + 1..];
    }
    None
}
