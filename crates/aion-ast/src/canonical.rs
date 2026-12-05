//! Canonical `key:value` form for the 16 frozen base UI primitives (DESIGN_GUIDELINES.md, Rule 1).
//!
//! Legacy positional arguments (`BTN[140,44,8,#2563EB]`) are still accepted by the parser, but the
//! canonical formatter (`aion fmt`, `aion patch --write`, MCP `aion_patch`) rewrites them into the
//! explicit named form (`BTN[w:140, h:44, r:8, bg:#2563EB]`) and `aion check` reports them as
//! deprecated (`W_POSITIONAL_UI_ARGS`).
//!
//! The conversion is semantics-preserving with respect to [`UiNode::get_arg`] and
//! [`UiNode::has_flag`]: the `i`-th positional (non-named) argument maps to
//! `positional_keys[i]`, named arguments win over positional ones, and bare boolean flags
//! (`scroll`, `noscroll`, `wrap`, `ellipsis`, `multiline`) become `flag:true`.

use crate::ast::{ComponentNode, FlatNode, NodeKind, Program, UiArg, UiNode};
use crate::spec::base_widget_spec;

/// Boolean flags that may appear as bare positional identifiers in legacy syntax.
pub const UI_BOOLEAN_FLAGS: &[&str] = &["scroll", "noscroll", "wrap", "ellipsis", "multiline"];

/// Returns `true` if `ui` is a base primitive with at least one legacy positional argument.
pub fn has_positional_ui_args(ui: &UiNode) -> bool {
    base_widget_spec(&ui.widget).is_some()
        && ui.args.iter().any(|a| !matches!(a, UiArg::Named { .. }))
}

/// Returns the canonical named argument list of a base primitive.
///
/// Non-base widgets (`#CMP` instances, `#EXT` widgets) and arguments beyond the widget's
/// `positional_keys` are returned unchanged.
pub fn canonical_ui_args(ui: &UiNode) -> Vec<UiArg> {
    let Some(spec) = base_widget_spec(&ui.widget) else {
        return ui.args.clone();
    };
    let is_widget_key =
        |k: &str| spec.positional_keys.contains(&k) || spec.extra_keys.contains(&k);
    let named_keys: Vec<&str> = ui
        .args
        .iter()
        .filter_map(|a| match a {
            UiArg::Named { key, .. } => Some(key.as_str()),
            _ => None,
        })
        .collect();

    let mut out: Vec<UiArg> = Vec::with_capacity(ui.args.len());
    let mut pos_idx = 0usize;
    for arg in &ui.args {
        if matches!(arg, UiArg::Named { .. }) {
            out.push(arg.clone());
            continue;
        }
        let slot_key = spec.positional_keys.get(pos_idx).copied();
        pos_idx += 1;

        // Bare boolean flag (`FLEX[v,s,s,0,scroll]`, `LIST[v,8,noscroll]`).
        if let UiArg::Ident(flag) = arg {
            if UI_BOOLEAN_FLAGS.contains(&flag.as_str()) && is_widget_key(flag) {
                if !named_keys.contains(&flag.as_str()) {
                    out.push(named(flag, UiArg::Bool(true)));
                }
                continue;
            }
        }

        match slot_key {
            // A named argument with the same key already wins: the positional one is dead.
            Some(key) if named_keys.contains(&key) => {}
            Some(key) => {
                let value = match arg {
                    UiArg::Ident(s) if UI_BOOLEAN_FLAGS.contains(&key) && s == key => {
                        UiArg::Bool(true)
                    }
                    other => other.clone(),
                };
                out.push(named(key, value));
            }
            // Extra positional argument with no canonical key: keep it untouched.
            None => out.push(arg.clone()),
        }
    }
    out
}

/// Returns a copy of `ui` with canonical named arguments.
pub fn canonicalize_ui_node(ui: &UiNode) -> UiNode {
    let mut out = ui.clone();
    out.args = canonical_ui_args(ui);
    out
}

/// Returns a copy of `node` in canonical form (recursing into `#CMP` bodies).
pub fn canonicalize_flat_node(node: &FlatNode) -> FlatNode {
    let mut out = node.clone();
    match &mut out.kind {
        NodeKind::Ui(ui) => ui.args = canonical_ui_args(ui),
        NodeKind::Component(cmp) => canonicalize_component_in_place(cmp),
        _ => {}
    }
    out
}

fn canonicalize_component_in_place(cmp: &mut ComponentNode) {
    for inner in &mut cmp.nodes {
        if let NodeKind::Ui(ui) = &mut inner.kind {
            ui.args = canonical_ui_args(ui);
        }
    }
}

/// Returns a copy of `program` where every base primitive uses canonical `key:value` arguments.
pub fn canonicalize_program(program: &Program) -> Program {
    Program::new(program.nodes.iter().map(canonicalize_flat_node).collect())
}

/// Returns the legacy positional layout of a base primitive's arguments, used by native
/// runtimes (Android / iOS) that read arguments by index.
///
/// Slot `i` holds the value of `positional_keys[i]` (`None` when unset, so the runtime falls
/// back to its default). Remaining named arguments (extra keys such as `pad`, `border`,
/// `visible`) are appended afterwards. Returns `None` for non-base widgets.
pub fn native_positional_ui_args(ui: &UiNode) -> Option<Vec<Option<UiArg>>> {
    let spec = base_widget_spec(&ui.widget)?;
    let mut slots: Vec<Option<UiArg>> = spec
        .positional_keys
        .iter()
        .enumerate()
        .map(|(i, key)| {
            if UI_BOOLEAN_FLAGS.contains(key) {
                return ui.has_flag(key).then(|| UiArg::Ident((*key).to_string()));
            }
            ui.get_arg(key, i).cloned()
        })
        .collect();
    while matches!(slots.last(), Some(None)) {
        slots.pop();
    }
    let canonical = canonical_ui_args(ui);
    for arg in canonical {
        match &arg {
            UiArg::Named { key, .. } if spec.positional_keys.contains(&key.as_str()) => {}
            UiArg::Named { .. } => slots.push(Some(arg)),
            // Extra positional values beyond the spec are preserved in order.
            _ => slots.push(Some(arg)),
        }
    }
    Some(slots)
}

fn named(key: &str, value: UiArg) -> UiArg {
    UiArg::Named {
        key: key.to_string(),
        value: Box::new(value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::UiBody;

    fn ui(widget: &str, args: Vec<UiArg>) -> UiNode {
        UiNode {
            widget: widget.to_string(),
            args,
            body: UiBody::Empty,
            events: vec![],
        }
    }

    #[test]
    fn converts_positional_args_to_named_keys() {
        let btn = ui(
            "BTN",
            vec![
                UiArg::Int(140),
                UiArg::Int(44),
                UiArg::Int(8),
                UiArg::HexColor("#2563EB".into()),
            ],
        );
        assert!(has_positional_ui_args(&btn));
        let canon = canonicalize_ui_node(&btn);
        assert!(!has_positional_ui_args(&canon));
        for (key, idx) in [("w", 0), ("h", 1), ("r", 2), ("bg", 3)] {
            assert_eq!(btn.get_arg(key, idx), canon.get_arg(key, idx), "key {key}");
        }
    }

    #[test]
    fn bare_flags_become_true_and_named_wins_over_positional() {
        let flex = ui(
            "FLEX",
            vec![
                UiArg::Ident("v".into()),
                UiArg::Ident("s".into()),
                UiArg::Ident("c".into()),
                UiArg::Int(8),
                UiArg::Ident("scroll".into()),
                named("gap", UiArg::Int(16)),
            ],
        );
        let canon = canonicalize_ui_node(&flex);
        assert!(canon.has_flag("scroll"));
        assert_eq!(canon.get_arg("gap", 3), Some(&UiArg::Int(16)));
        assert_eq!(
            canon.args.iter().filter(|a| matches!(a, UiArg::Named { key, .. } if key == "gap")).count(),
            1
        );

        let list = ui(
            "LIST",
            vec![UiArg::Ident("v".into()), UiArg::Int(8), UiArg::Ident("noscroll".into())],
        );
        let canon = canonicalize_ui_node(&list);
        assert!(canon.has_flag("noscroll"));
        assert_eq!(canon.get_arg("bind", 2), None);
    }

    #[test]
    fn cmp_param_identifiers_are_not_mistaken_for_flags() {
        let btn = ui("BTN", vec![UiArg::Ident("w".into()), UiArg::Int(44)]);
        let canon = canonicalize_ui_node(&btn);
        assert_eq!(canon.get_arg("w", 0), Some(&UiArg::Ident("w".into())));
    }

    #[test]
    fn non_base_widgets_are_untouched() {
        let ext = ui("maps.MapView", vec![UiArg::Int(320), UiArg::Int(240)]);
        assert!(!has_positional_ui_args(&ext));
        assert_eq!(canonical_ui_args(&ext), ext.args);
        assert!(native_positional_ui_args(&ext).is_none());
    }

    #[test]
    fn native_positional_layout_restores_slots_with_holes() {
        let inp = ui(
            "INP",
            vec![
                named("w", UiArg::Int(240)),
                named("bind", UiArg::NodeRef(crate::ast::NodeId::new("#S_q"))),
                named("border", UiArg::HexColor("#CBD5E1".into())),
            ],
        );
        let slots = native_positional_ui_args(&inp).unwrap();
        assert_eq!(slots[0], Some(UiArg::Int(240)));
        assert_eq!(slots[1], None);
        assert_eq!(slots[2], None);
        assert_eq!(slots[3], None);
        assert_eq!(slots[4], Some(UiArg::NodeRef(crate::ast::NodeId::new("#S_q"))));
        assert!(matches!(&slots[5], Some(UiArg::Named { key, .. }) if key == "border"));
    }
}
