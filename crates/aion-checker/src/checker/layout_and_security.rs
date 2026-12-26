#![allow(unused_imports)]
use std::collections::{BTreeMap, HashMap, HashSet};

use aion_ast::{
    AionType, Diagnostic, EventAction, Expr, ExprKind, NodeId, NodeKind, Phase, Program, Span,
    Stmt, UiArg,
};

use super::Checker;

impl<'a> Checker<'a> {
    pub(super) fn check_ui_layout(&mut self) {
        if self.uis.is_empty() {
            return;
        }
        // Skip layout calculation if a UI cycle was already reported.
        if self
            .diagnostics
            .iter()
            .any(|d| d.code == "E_CIRCULAR_REF")
        {
            return;
        }

        let signals = aion_runtime_ui::SignalStore::from_program(self.program);
        for viewport in [
            aion_runtime_ui::Viewport::MOBILE,
            aion_runtime_ui::Viewport::DESKTOP,
        ] {
            if let Ok(layout_tree) =
                aion_runtime_ui::compute_layout(self.program, viewport, Some(&signals))
            {
                for issue in layout_tree.detect_overflows() {
                    let span = self
                        .uis
                        .get(&issue.child_id)
                        .map(|(_, s)| *s)
                        .unwrap_or_default();
                    let parent_desc = issue
                        .parent_id
                        .as_ref()
                        .map(|p| format!("container `{p}`"))
                        .unwrap_or_else(|| format!("viewport `{}`", issue.viewport_name));
                    let fix_hint = match &issue.parent_id {
                        Some(pid) => format!(
                            "Reduce `{}` size (currently {:.0}x{:.0}px) to fit within {:.0}x{:.0}px on {} viewport, use percentage width, or add `scroll` to `{pid}`.",
                            issue.child_id,
                            issue.child_width,
                            issue.child_height,
                            issue.container_width,
                            issue.container_height,
                            issue.viewport_name
                        ),
                        None => format!(
                            "Reduce `{}` size (currently {:.0}x{:.0}px) to fit within {:.0}x{:.0}px on {} viewport.",
                            issue.child_id,
                            issue.child_width,
                            issue.child_height,
                            issue.container_width,
                            issue.container_height,
                            issue.viewport_name
                        ),
                    };

                    let suggested_patch = if issue.axis == "vertical" {
                        issue.parent_id.as_ref().map(|pid| {
                            serde_json::json!({
                                "op": "SET_PROP",
                                "id": pid.as_str(),
                                "prop": "scroll",
                                "value": true
                            })
                        })
                    } else {
                        let is_txt = self
                            .program
                            .nodes
                            .iter()
                            .find(|n| n.id == issue.child_id)
                            .map(|n| matches!(&n.kind, NodeKind::Ui(u) if u.widget == "TXT"))
                            .unwrap_or(false);
                        if is_txt && issue.axis == "horizontal" {
                            Some(serde_json::json!({
                                "op": "SET_PROP",
                                "id": issue.child_id.as_str(),
                                "prop": "w",
                                "value": "100%"
                            }))
                        } else {
                            Some(serde_json::json!({
                                "op": "SET_PROP",
                                "id": issue.child_id.as_str(),
                                "prop": "w",
                                "value": (issue.container_width.floor() as i64).max(1)
                            }))
                        }
                    };

                    let mut diag = Diagnostic::error(
                        "E_UI_OVERFLOW",
                        Phase::Checker,
                        format!(
                            "UI node `{}` overflows {} ({}) on {} viewport ({:.0}x{:.0}px > {:.0}x{:.0}px)",
                            issue.child_id,
                            parent_desc,
                            issue.axis,
                            issue.viewport_name,
                            issue.child_width,
                            issue.child_height,
                            issue.container_width,
                            issue.container_height,
                        ),
                        span,
                    )
                    .with_node_id(issue.child_id.as_str())
                    .with_expected(format!(
                        "<= {:.0}x{:.0}px",
                        issue.container_width, issue.container_height
                    ))
                    .with_found(format!("{:.0}x{:.0}px", issue.child_width, issue.child_height))
                    .with_fix_hint(fix_hint);
                    if let Some(patch) = suggested_patch {
                        diag = diag.with_suggested_patch(patch);
                    }
                    self.diagnostics.push(diag);
                }
            }
        }
    }

    pub(super) fn warn_if_sensitive_exposure(&mut self, node_id: &str, sink: &str, expr: &Expr) {
        let mut exposed: Vec<String> = Vec::new();
        self.collect_sensitive_refs_in_expr(expr, &mut exposed);
        for sig_id in exposed {
            self.diagnostics.push(
                Diagnostic::warning(
                    "W_SENSITIVE_EXPOSURE",
                    Phase::Checker,
                    format!(
                        "sensitive signal `{sig_id}` is exposed in `{sink}` on node `{node_id}`"
                    ),
                    expr.span,
                )
                .with_node_id(node_id)
                .with_expected("non-sensitive display message")
                .with_found(sig_id)
                .with_fix_hint(format!(
                    "Avoid interpolating or passing `@sensitive` signals into `{sink}` messages."
                )),
            );
        }
    }

    pub(super) fn warn_cfg_secret_exposure(&mut self, node_id: &str, expr: &Expr, sink: &str) {
        let mut exposed = Vec::new();
        Self::collect_secret_cfg_refs(expr, &mut exposed);
        for var in exposed {
            self.diagnostics.push(
                Diagnostic::warning(
                    "W_CFG_EXPOSURE",
                    Phase::Checker,
                    format!(
                        "secret-like config `CFG.{var}` is exposed in {sink} on node `{node_id}`"
                    ),
                    expr.span,
                )
                .with_node_id(node_id)
                .with_expected("non-secret response/log value")
                .with_found(format!("CFG.{var}"))
                .with_fix_hint(format!(
                    "Do not return or log `CFG.{var}` directly; keep credentials server-side."
                )),
            );
        }
    }

    pub(super) fn collect_secret_cfg_refs(expr: &Expr, out: &mut Vec<String>) {
        match &expr.kind {
            ExprKind::Member { object, field } => {
                if let ExprKind::Ident(ns) = &object.kind {
                    if ns == "CFG" {
                        let up = field.to_ascii_uppercase();
                        let looks_secret = ["SECRET", "KEY", "TOKEN", "PASS", "PWD", "CRED", "PRIVATE", "URI"]
                            .iter()
                            .any(|kw| up.contains(kw));
                        if looks_secret && !out.contains(field) {
                            out.push(field.clone());
                        }
                        return;
                    }
                }
                Self::collect_secret_cfg_refs(object, out);
            }
            ExprKind::Binary { left, right, .. } => {
                Self::collect_secret_cfg_refs(left, out);
                Self::collect_secret_cfg_refs(right, out);
            }
            ExprKind::Not(inner) => Self::collect_secret_cfg_refs(inner, out),
            ExprKind::Ternary { cond, then_expr, else_expr } => {
                Self::collect_secret_cfg_refs(cond, out);
                Self::collect_secret_cfg_refs(then_expr, out);
                Self::collect_secret_cfg_refs(else_expr, out);
            }
            ExprKind::List(items) => {
                for it in items {
                    Self::collect_secret_cfg_refs(it, out);
                }
            }
            ExprKind::Object(entries) => {
                for (_, v) in entries {
                    Self::collect_secret_cfg_refs(v, out);
                }
            }
            ExprKind::Call { callee, args } => {
                Self::collect_secret_cfg_refs(callee, out);
                for a in args {
                    Self::collect_secret_cfg_refs(a, out);
                }
            }
            _ => {}
        }
    }

    pub(super) fn collect_sensitive_refs_in_expr(&self, expr: &Expr, out: &mut Vec<String>) {
        match &expr.kind {
            ExprKind::NodeRef(id) => {
                if let Some((sig, _)) = self.signals.get(id) {
                    if sig.sensitive && !out.contains(&id.as_str().to_string()) {
                        out.push(id.as_str().to_string());
                    }
                }
            }
            ExprKind::Str(s) => {
                let mut rest = s.as_str();
                while let Some(open) = rest.find('{') {
                    let after = &rest[open + 1..];
                    if let Some(close) = after.find('}') {
                        let inner = &after[..close];
                        let sig_name = inner.split('.').next().unwrap_or(inner);
                        if sig_name.starts_with("#S") {
                            let nid = NodeId::new(sig_name);
                            if let Some((sig, _)) = self.signals.get(&nid) {
                                if sig.sensitive && !out.contains(&sig_name.to_string()) {
                                    out.push(sig_name.to_string());
                                }
                            }
                        }
                        rest = &after[close + 1..];
                    } else {
                        break;
                    }
                }
            }
            ExprKind::Binary { left, right, .. } => {
                self.collect_sensitive_refs_in_expr(left, out);
                self.collect_sensitive_refs_in_expr(right, out);
            }
            ExprKind::Not(inner) => self.collect_sensitive_refs_in_expr(inner, out),
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                self.collect_sensitive_refs_in_expr(cond, out);
                self.collect_sensitive_refs_in_expr(then_expr, out);
                self.collect_sensitive_refs_in_expr(else_expr, out);
            }
            ExprKind::Call { args, .. } => {
                for a in args {
                    self.collect_sensitive_refs_in_expr(a, out);
                }
            }
            ExprKind::Member { object, .. } => self.collect_sensitive_refs_in_expr(object, out),
            ExprKind::List(items) => {
                for it in items {
                    self.collect_sensitive_refs_in_expr(it, out);
                }
            }
            ExprKind::Object(entries) => {
                for (_, v) in entries {
                    self.collect_sensitive_refs_in_expr(v, out);
                }
            }
            _ => {}
        }
    }
}

pub(super) fn is_sensitive_signal_name(sig_id: &str) -> bool {
    let raw = sig_id
        .strip_prefix("#S_")
        .or_else(|| sig_id.strip_prefix("#S"))
        .unwrap_or(sig_id)
        .to_ascii_lowercase();
    if raw.is_empty() {
        return false;
    }
    const SENSITIVE_TOKENS: &[&str] = &[
        "password",
        "passwd",
        "pwd",
        "passphrase",
        "secret",
        "token",
        "jwt",
        "apikey",
        "pin",
        "cvv",
        "ssn",
        "privatekey",
    ];
    if matches!(
        raw.as_str(),
        "api_key" | "private_key" | "auth_token" | "access_token" | "refresh_token"
    ) {
        return true;
    }
    raw.split('_').any(|tok| SENSITIVE_TOKENS.contains(&tok))
}

pub(super) fn attach_ext_alias(ty: &mut AionType, alias: &str) {
    match ty {
        AionType::ExtType { ext_alias, .. } => {
            *ext_alias = Some(alias.to_string());
        }
        AionType::List(inner) => attach_ext_alias(inner, alias),
        AionType::Map(k, v) => {
            attach_ext_alias(k, alias);
            attach_ext_alias(v, alias);
        }
        _ => {}
    }
}

pub(super) fn is_valid_duration_str(s: &str) -> bool {
    let trimmed = s.trim();
    for suffix in ["ms", "s", "m", "h", "d"] {
        if let Some(num) = trimmed.strip_suffix(suffix) {
            return num.parse::<u64>().map(|v| v > 0).unwrap_or(false);
        }
    }
    false
}

pub(super) fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, &ac) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1)
                .min(curr[j] + 1)
                .min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

pub(super) fn closest_match<'a>(needle: &str, candidates: &[&'a str], max_dist: usize) -> Option<&'a str> {
    let needle_lc = needle.to_ascii_lowercase();
    let mut best: Option<(&'a str, usize)> = None;
    let mut tied = false;
    for &cand in candidates {
        let d = levenshtein(&needle_lc, &cand.to_ascii_lowercase());
        if d > max_dist {
            continue;
        }
        match best {
            None => {
                best = Some((cand, d));
                tied = false;
            }
            Some((_, best_d)) if d < best_d => {
                best = Some((cand, d));
                tied = false;
            }
            Some((_, best_d)) if d == best_d => {
                tied = true;
            }
            _ => {}
        }
    }
    if tied {
        None
    } else {
        best.map(|(c, _)| c)
    }
}

pub(super) fn canonical_ui_prop_alias(key: &str) -> Option<&'static str> {
    match key.to_ascii_lowercase().as_str() {
        "width" => Some("w"),
        "height" => Some("h"),
        "background" | "background_color" | "bgcolor" => Some("bg"),
        "radius" | "border_radius" | "corner_radius" | "rounded" => Some("r"),
        "padding" => Some("pad"),
        "padding_x" | "px" | "horizontal_padding" | "padding_horizontal" => Some("pad_x"),
        "padding_y" | "py" | "vertical_padding" | "padding_vertical" => Some("pad_y"),
        "direction" | "flex_direction" => Some("dir"),
        "justify_content" | "main_axis" => Some("justify"),
        "align_items" | "cross_axis" | "text_align" => Some("align"),
        "spacing" | "item_spacing" => Some("gap"),
        "font_size" => Some("size"),
        "font_weight" => Some("weight"),
        "text_color" | "fg" | "foreground" => Some("color"),
        "border_width" => Some("border_w"),
        "border_color" => Some("border"),
        "flex_grow" | "flex" => Some("grow"),
        "scrollable" => Some("scroll"),
        "max_width" => Some("max_w"),
        "value" | "model" => Some("bind"),
        _ => None,
    }
}

pub(super) const BUILTIN_UI_EVENTS: &[&str] = &[
    "tap",
    "change",
    "err",
    "loading",
    "init",
    "drag",
    "hover",
    "context",
    "online",
    "offline",
    "end_reached",
    "tick",
];

pub(super) fn is_valid_builtin_ui_event(event: &str) -> bool {
    BUILTIN_UI_EVENTS.contains(&event)
        || event.starts_with("key:")
        || event
            .strip_prefix("tick")
            .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()))
}

pub(super) fn canonical_ui_event_alias(event: &str) -> Option<&'static str> {
    match event.to_ascii_lowercase().as_str() {
        "click" | "onclick" | "on_click" | "press" | "onpress" | "on_press" | "ontap"
        | "on_tap" | "touch" => Some("tap"),
        "onchange" | "on_change" | "input" | "oninput" | "on_input" | "update" => Some("change"),
        "onerror" | "on_error" | "error" | "fail" | "catch" => Some("err"),
        "onload" | "on_load" | "load" | "mount" | "onmount" | "on_mount" | "ready" | "start" => {
            Some("init")
        }
        "contextmenu" | "context_menu" | "right_click" | "rightclick" | "long_press" => {
            Some("context")
        }
        "mouseenter" | "mouseover" | "onhover" | "on_hover" => Some("hover"),
        "ondrag" | "on_drag" | "move" | "pan" => Some("drag"),
        "scroll_end" | "load_more" | "bottom_reached" => Some("end_reached"),
        "onloading" | "on_loading" | "busy" => Some("loading"),
        _ => None,
    }
}

pub(super) fn canonical_flex_prop_value_alias(key: &str, raw: &str) -> Option<&'static str> {
    let lc = raw.to_ascii_lowercase();
    match key {
        "dir" | "dir_mobile" | "dir_tablet" | "dir_desktop" => match lc.as_str() {
            "column" | "vertical" | "vert" => Some("col"),
            "horizontal" | "horiz" => Some("row"),
            _ => None,
        },
        "justify" => match lc.as_str() {
            "flex_start" | "flex-start" | "left" | "top" => Some("start"),
            "flex_end" | "flex-end" | "right" | "bottom" => Some("end"),
            "between" | "space-between" | "spacebetween" => Some("space_between"),
            "around" | "space-around" | "spacearound" => Some("space_around"),
            _ => None,
        },
        "align" => match lc.as_str() {
            "flex_start" | "flex-start" | "left" | "top" => Some("start"),
            "flex_end" | "flex-end" | "right" | "bottom" => Some("end"),
            "full" | "fill" => Some("stretch"),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn std_icon_alias(icon: &str) -> Option<&'static str> {
    match icon.to_ascii_lowercase().as_str() {
        "delete" | "remove" | "bin" => Some("trash"),
        "plus" => Some("add"),
        "gear" | "cog" => Some("settings"),
        "cancel" | "x" => Some("close"),
        "pencil" => Some("edit"),
        _ => None,
    }
}

pub(super) fn mark_let_mutable_in_stmts(stmts: &mut [Stmt], target: &str) -> bool {
    for stmt in stmts.iter_mut() {
        match stmt {
            Stmt::Let { name, mutable, .. } if name == target => {
                *mutable = true;
                return true;
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                if mark_let_mutable_in_stmts(then_body, target) {
                    return true;
                }
                if let Some(eb) = else_body {
                    if mark_let_mutable_in_stmts(eb, target) {
                        return true;
                    }
                }
            }
            Stmt::For { body, .. } => {
                if mark_let_mutable_in_stmts(body, target) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

pub(super) fn normalize_canvas_cmd_expr(expr: &mut Expr) -> bool {
    let mut changed = false;
    match &mut expr.kind {
        ExprKind::Object(entries) => {
            let has_op = entries.iter().any(|(k, _)| k == "op");
            if !has_op {
                let mut detected_op: Option<String> = None;
                for (k, v) in entries.iter_mut() {
                    if k == "type" || k == "kind" {
                        if let ExprKind::Str(s) = &v.kind {
                            if aion_ast::canvas_op_spec(s).is_some() {
                                *k = "op".to_string();
                                detected_op = Some(s.clone());
                                changed = true;
                                break;
                            }
                        }
                    }
                }
                if let Some(op_val) = detected_op {
                    if op_val == "circle" || op_val == "arc" {
                        let has_cx = entries.iter().any(|(k, _)| k == "cx");
                        let has_cy = entries.iter().any(|(k, _)| k == "cy");
                        let has_r = entries.iter().any(|(k, _)| k == "r");
                        for (k, _) in entries.iter_mut() {
                            if k == "x" && !has_cx {
                                *k = "cx".to_string();
                                changed = true;
                            } else if k == "y" && !has_cy {
                                *k = "cy".to_string();
                                changed = true;
                            } else if k == "radius" && !has_r {
                                *k = "r".to_string();
                                changed = true;
                            }
                        }
                    }
                }
            }
        }
        ExprKind::List(items) => {
            for it in items {
                if normalize_canvas_cmd_expr(it) {
                    changed = true;
                }
            }
        }
        _ => {}
    }
    changed
}

pub(super) fn normalize_canvas_cmds_in_action(action: &mut EventAction) -> bool {
    let mut changed = false;
    match action {
        EventAction::Set { value, .. } => {
            changed |= normalize_canvas_cmd_expr(value);
        }
        EventAction::Generic { name, args } if name == "PUSH" || name == "SETAT" => {
            for a in args.iter_mut().skip(1) {
                changed |= normalize_canvas_cmd_expr(a);
            }
        }
        EventAction::Block { actions } => {
            for a in actions {
                changed |= normalize_canvas_cmds_in_action(a);
            }
        }
        EventAction::For { actions, .. } => {
            for a in actions {
                changed |= normalize_canvas_cmds_in_action(a);
            }
        }
        EventAction::If {
            then_actions,
            else_actions,
            ..
        } => {
            for a in then_actions {
                changed |= normalize_canvas_cmds_in_action(a);
            }
            if let Some(ea) = else_actions {
                for a in ea {
                    changed |= normalize_canvas_cmds_in_action(a);
                }
            }
        }
        _ => {}
    }
    changed
}

pub(super) fn suggest_prefixed_node_id(node_id: &str, module_stem: &str) -> String {
    let clean_stem: String = module_stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    let stem = if clean_stem.is_empty() {
        "mod".to_string()
    } else {
        clean_stem.to_ascii_lowercase()
    };
    if let Some((prefix, rest)) = node_id.split_once('_') {
        format!("{prefix}_{stem}_{rest}")
    } else {
        format!("{node_id}_{stem}")
    }
}

pub(super) fn normalize_canvas_cmds_in_node(node: &mut aion_ast::FlatNode) -> bool {
    let mut changed = false;
    match &mut node.kind {
        NodeKind::Signal(sig) => {
            changed |= normalize_canvas_cmd_expr(&mut sig.init);
        }
        NodeKind::Ui(ui) => {
            for ev in &mut ui.events {
                changed |= normalize_canvas_cmds_in_action(&mut ev.action);
            }
        }
        NodeKind::Action(act) => {
            for a in &mut act.actions {
                changed |= normalize_canvas_cmds_in_action(a);
            }
        }
        _ => {}
    }
    changed
}
