//! Bundle adapter for native runtimes (Android / iOS) that read UI arguments by index.
//!
//! The canonical source form uses named `key:value` arguments, but the generated Kotlin and
//! SwiftUI runtimes access `args[i]` positionally. This adapter rewrites every base primitive's
//! `args` into the legacy slot order defined by `positional_keys` (see
//! [`aion_ast::native_positional_ui_args`]) so both forms render identically on every platform.
//! Unset slots become `{"arg_kind":"default"}`, which carries no `value` and therefore makes the
//! native `getFloatArg` / `argFloat` helpers fall back to their defaults.

use aion_ast::{native_positional_ui_args, NodeKind, Program};
use serde_json::{json, Value};

/// Serializes `program` for a native bundle, normalizing base-widget arguments to slot order.
pub fn native_program_json(program: &Program) -> Value {
    let mut value = serde_json::to_value(program).unwrap_or(Value::Null);
    let Some(nodes_json) = value.get_mut("nodes").and_then(Value::as_array_mut) else {
        return value;
    };
    for (node, node_json) in program.nodes.iter().zip(nodes_json.iter_mut()) {
        let NodeKind::Ui(ui) = &node.kind else { continue };
        let Some(slots) = native_positional_ui_args(ui) else { continue };
        let args: Vec<Value> = slots
            .into_iter()
            .map(|slot| match slot {
                Some(arg) => serde_json::to_value(arg).unwrap_or(Value::Null),
                None => json!({ "arg_kind": "default" }),
            })
            .collect();
        if let Some(kind) = node_json.get_mut("kind") {
            kind["args"] = Value::Array(args);
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_and_positional_forms_produce_identical_native_args() {
        let positional = aion_parser::parse_program(
            "#S_q:str = \"\"\n#N_in:INP[240,44,8,#FFFFFF,#S_q]{\"Buscar\"}\n#N_t:TXT[14,600,#0F172A]{\"Hola\"}\n",
        )
        .unwrap();
        let named = aion_parser::parse_program(
            "#S_q:str = \"\"\n#N_in:INP[bind:#S_q, w:240, h:44, r:8, bg:#FFFFFF]{\"Buscar\"}\n#N_t:TXT[color:#0F172A, size:14, weight:600]{\"Hola\"}\n",
        )
        .unwrap();
        let a = native_program_json(&positional);
        let b = native_program_json(&named);
        assert_eq!(a["nodes"][1]["kind"]["args"], b["nodes"][1]["kind"]["args"]);
        assert_eq!(a["nodes"][2]["kind"]["args"], b["nodes"][2]["kind"]["args"]);
        assert_eq!(b["nodes"][1]["kind"]["args"][4]["arg_kind"], "node_ref");
        assert_eq!(b["nodes"][1]["kind"]["args"][4]["value"], "#S_q");
    }

    #[test]
    fn unset_slots_fall_back_to_runtime_defaults() {
        let prog = aion_parser::parse_program("#N_b:BTN[w:120, bg:#2563EB]{}\n").unwrap();
        let v = native_program_json(&prog);
        let args = v["nodes"][0]["kind"]["args"].as_array().unwrap();
        assert_eq!(args[0]["value"], 120);
        assert_eq!(args[1], json!({ "arg_kind": "default" }));
        assert_eq!(args[2], json!({ "arg_kind": "default" }));
        assert_eq!(args[3]["value"], "#2563EB");
    }
}
