use std::collections::HashMap;

use aion_ast::{AionType, ApiOutput, FieldDef, NodeKind, Program};
use serde_json::{Map, Value};

/// Builds a lookup table of `#M` model IDs to their declared field lists.
fn model_fields_map(program: &Program) -> HashMap<&str, &[FieldDef]> {
    let mut map = HashMap::new();
    for node in &program.nodes {
        if let NodeKind::Model(model) = &node.kind {
            map.insert(node.id.as_str(), model.fields.as_slice());
        }
    }
    map
}

/// Resolves the `OUT` schema of an `#API` node into a `(name, ty, tag)` list matching `ProtoSchema`.
fn resolve_api_output_fields<'a>(
    output: Option<&'a ApiOutput>,
    models: &HashMap<&str, &'a [FieldDef]>,
) -> Vec<(&'a str, &'a AionType, u32)> {
    match output {
        Some(ApiOutput::ModelRef(id)) | Some(ApiOutput::Type(AionType::ModelRef(id))) => models
            .get(id.as_str())
            .map(|flds| {
                flds.iter()
                    .enumerate()
                    .map(|(i, f)| (f.name.as_str(), &f.ty, f.effective_proto_tag(i)))
                    .collect()
            })
            .unwrap_or_default(),
        Some(ApiOutput::Fields(flds)) => flds
            .iter()
            .enumerate()
            .map(|(i, f)| (f.name.as_str(), &f.ty, f.effective_proto_tag(i)))
            .collect(),
        Some(ApiOutput::Type(ty)) if *ty != AionType::Void => vec![("value", ty, 1)],
        _ => Vec::new(),
    }
}

/// Encodes an `#API` node's `IN` payload from JSON into Protobuf wire bytes.
pub fn encode_api_input(program: &Program, api_id: &str, input: &Value) -> Result<Vec<u8>, String> {
    let api = program
        .nodes
        .iter()
        .find(|n| n.id.as_str() == api_id)
        .ok_or_else(|| format!("API node not found: {api_id}"))?;
    let NodeKind::Api(api_node) = &api.kind else {
        return Err(format!("node {api_id} is not an #API node"));
    };
    let models = model_fields_map(program);
    let fields: Vec<(&str, &AionType, u32)> = api_node
        .input_fields
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name.as_str(), &f.ty, f.effective_proto_tag(i)))
        .collect();
    let mut out = Vec::new();
    encode_message(&fields, input, &models, &mut out);
    Ok(out)
}

/// Decodes an `#API` node's `OUT` Protobuf wire bytes into a JSON `Value`.
pub fn decode_api_output(program: &Program, api_id: &str, bytes: &[u8]) -> Result<Value, String> {
    let api = program
        .nodes
        .iter()
        .find(|n| n.id.as_str() == api_id)
        .ok_or_else(|| format!("API node not found: {api_id}"))?;
    let NodeKind::Api(api_node) = &api.kind else {
        return Err(format!("node {api_id} is not an #API node"));
    };
    let models = model_fields_map(program);
    let fields = resolve_api_output_fields(api_node.output.as_ref(), &models);
    Ok(decode_message(&fields, bytes, &models))
}

/// Encodes an arbitrary `#M` model message by ID.
pub fn encode_model(program: &Program, model_id: &str, input: &Value) -> Result<Vec<u8>, String> {
    let models = model_fields_map(program);
    let flds = models
        .get(model_id)
        .ok_or_else(|| format!("model node not found: {model_id}"))?;
    let fields: Vec<(&str, &AionType, u32)> = flds
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name.as_str(), &f.ty, f.effective_proto_tag(i)))
        .collect();
    let mut out = Vec::new();
    encode_message(&fields, input, &models, &mut out);
    Ok(out)
}

/// Decodes an arbitrary `#M` model message by ID.
pub fn decode_model(program: &Program, model_id: &str, bytes: &[u8]) -> Result<Value, String> {
    let models = model_fields_map(program);
    let flds = models
        .get(model_id)
        .ok_or_else(|| format!("model node not found: {model_id}"))?;
    let fields: Vec<(&str, &AionType, u32)> = flds
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name.as_str(), &f.ty, f.effective_proto_tag(i)))
        .collect();
    Ok(decode_message(&fields, bytes, &models))
}

fn encode_message(
    fields: &[(&str, &AionType, u32)],
    value: &Value,
    models: &HashMap<&str, &[FieldDef]>,
    out: &mut Vec<u8>,
) {
    let Some(obj) = value.as_object() else {
        return;
    };
    for (name, ty, tag) in fields {
        let Some(val) = obj.get(*name) else {
            continue;
        };
        if val.is_null() {
            continue;
        }
        encode_field(*tag as u64, ty, val, models, out);
    }
}

fn encode_field(
    tag: u64,
    ty: &AionType,
    val: &Value,
    models: &HashMap<&str, &[FieldDef]>,
    out: &mut Vec<u8>,
) {
    match ty {
        AionType::Opt(inner) => {
            if !val.is_null() {
                encode_field(tag, inner, val, models, out);
            }
        }
        AionType::List(elem) => {
            if let Some(arr) = val.as_array() {
                for item in arr {
                    if !item.is_null() {
                        encode_field(tag, elem, item, models, out);
                    }
                }
            }
        }
        AionType::I32 | AionType::I64 => {
            let n = val
                .as_i64()
                .or_else(|| val.as_u64().map(|u| u as i64))
                .or_else(|| val.as_f64().map(|f| f as i64))
                .or_else(|| val.as_str().and_then(|s| s.parse::<i64>().ok()))
                .unwrap_or(0);
            write_varint(out, (tag << 3) | 0);
            write_varint(out, n as u64);
        }
        AionType::U32 | AionType::U64 => {
            let n = val
                .as_u64()
                .or_else(|| val.as_i64().map(|i| i as u64))
                .or_else(|| val.as_f64().map(|f| f as u64))
                .or_else(|| val.as_str().and_then(|s| s.parse::<u64>().ok()))
                .unwrap_or(0);
            write_varint(out, (tag << 3) | 0);
            write_varint(out, n);
        }
        AionType::Bool => {
            let b = val.as_bool().unwrap_or(false);
            write_varint(out, (tag << 3) | 0);
            write_varint(out, u64::from(b));
        }
        AionType::F64 => {
            let f = val
                .as_f64()
                .or_else(|| val.as_i64().map(|i| i as f64))
                .or_else(|| val.as_str().and_then(|s| s.parse::<f64>().ok()))
                .unwrap_or(0.0);
            write_varint(out, (tag << 3) | 1);
            out.extend_from_slice(&f.to_le_bytes());
        }
        AionType::Str | AionType::Ts | AionType::EnumRef(_) => {
            let s = match val {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let bytes = s.as_bytes();
            write_varint(out, (tag << 3) | 2);
            write_varint(out, bytes.len() as u64);
            out.extend_from_slice(bytes);
        }
        AionType::Bytes => {
            let raw: Vec<u8> = match val {
                Value::Array(arr) => arr
                    .iter()
                    .filter_map(|v| v.as_u64().map(|n| n as u8))
                    .collect(),
                Value::String(s) => s.as_bytes().to_vec(),
                _ => Vec::new(),
            };
            write_varint(out, (tag << 3) | 2);
            write_varint(out, raw.len() as u64);
            out.extend_from_slice(&raw);
        }
        AionType::ModelRef(model_id) => {
            if let Some(sub_flds) = models.get(model_id.as_str()) {
                let pairs: Vec<(&str, &AionType, u32)> = sub_flds
                    .iter()
                    .enumerate()
                    .map(|(i, f)| (f.name.as_str(), &f.ty, f.effective_proto_tag(i)))
                    .collect();
                let mut sub = Vec::new();
                encode_message(&pairs, val, models, &mut sub);
                write_varint(out, (tag << 3) | 2);
                write_varint(out, sub.len() as u64);
                out.extend_from_slice(&sub);
            }
        }
        AionType::Map(k_ty, v_ty) => {
            if let Some(obj) = val.as_object() {
                for (k, v) in obj {
                    let mut entry = Vec::new();
                    let k_val = match unwrap_opt(k_ty) {
                        AionType::I32 | AionType::I64 => k
                            .parse::<i64>()
                            .map(|n| Value::Number(n.into()))
                            .unwrap_or_else(|_| Value::String(k.clone())),
                        AionType::U32 | AionType::U64 => k
                            .parse::<u64>()
                            .map(|n| Value::Number(n.into()))
                            .unwrap_or_else(|_| Value::String(k.clone())),
                        AionType::Bool => Value::Bool(k == "true"),
                        _ => Value::String(k.clone()),
                    };
                    encode_field(1, k_ty, &k_val, models, &mut entry);
                    if !v.is_null() {
                        encode_field(2, v_ty, v, models, &mut entry);
                    }
                    write_varint(out, (tag << 3) | 2);
                    write_varint(out, entry.len() as u64);
                    out.extend_from_slice(&entry);
                }
            }
        }
        AionType::Void | AionType::Any | AionType::ExtType { .. } | AionType::Named(_) | AionType::Unknown => {
            let s = match val {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let bytes = s.as_bytes();
            write_varint(out, (tag << 3) | 2);
            write_varint(out, bytes.len() as u64);
            out.extend_from_slice(bytes);
        }
    }
}

fn unwrap_opt(mut ty: &AionType) -> &AionType {
    while let AionType::Opt(inner) = ty {
        ty = inner;
    }
    ty
}

fn decode_message(
    fields: &[(&str, &AionType, u32)],
    bytes: &[u8],
    models: &HashMap<&str, &[FieldDef]>,
) -> Value {
    let mut res = Map::new();
    let mut by_tag: HashMap<u32, (&str, &AionType)> = HashMap::with_capacity(fields.len());
    for (name, ty, tag) in fields {
        by_tag.insert(*tag, (*name, *ty));
        if matches!(ty, AionType::Opt(_)) {
            continue;
        }
        match ty {
            AionType::List(_) | AionType::Bytes => {
                res.insert((*name).to_string(), Value::Array(Vec::new()));
            }
            AionType::Map(_, _) => {
                res.insert((*name).to_string(), Value::Object(Map::new()));
            }
            AionType::ModelRef(_) => {}
            other => {
                let def = default_proto_value(other);
                if !def.is_null() {
                    res.insert((*name).to_string(), def);
                }
            }
        }
    }

    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some((key, next_pos)) = read_varint(bytes, pos) else {
            break;
        };
        pos = next_pos;
        let field_num = (key >> 3) as u32;
        let wire_type = key & 7;
        let field = by_tag.get(&field_num).copied();

        match wire_type {
            0 => {
                let Some((v, next_pos)) = read_varint(bytes, pos) else {
                    break;
                };
                pos = next_pos;
                if let Some((name, ty)) = field {
                    let inner = unwrap_opt(ty);
                    match inner {
                        AionType::List(elem) => {
                            let val = decode_varint_value(unwrap_opt(elem), v);
                            push_list_value(&mut res, name, val);
                        }
                        _ => {
                            res.insert(name.to_string(), decode_varint_value(inner, v));
                        }
                    }
                }
            }
            1 => {
                if pos + 8 > bytes.len() {
                    break;
                }
                let mut arr = [0u8; 8];
                arr.copy_from_slice(&bytes[pos..pos + 8]);
                pos += 8;
                let f = f64::from_le_bytes(arr);
                if let Some((name, ty)) = field {
                    let val = serde_json::Number::from_f64(f)
                        .map(Value::Number)
                        .unwrap_or(Value::Null);
                    if matches!(unwrap_opt(ty), AionType::List(_)) {
                        push_list_value(&mut res, name, val);
                    } else {
                        res.insert(name.to_string(), val);
                    }
                }
            }
            2 => {
                let Some((len, next_pos)) = read_varint(bytes, pos) else {
                    break;
                };
                let len = len as usize;
                if next_pos.checked_add(len).is_none_or(|end| end > bytes.len()) {
                    break;
                }
                let slice = &bytes[next_pos..next_pos + len];
                pos = next_pos + len;
                if let Some((name, ty)) = field {
                    match unwrap_opt(ty) {
                        AionType::List(elem) => {
                            let elem_val = decode_len_delimited(unwrap_opt(elem), slice, models);
                            push_list_value(&mut res, name, elem_val);
                        }
                        AionType::Map(k_ty, v_ty) => {
                            let entry_fields = [("key", k_ty.as_ref(), 1u32), ("value", v_ty.as_ref(), 2u32)];
                            let entry_val = decode_message(&entry_fields, slice, models);
                            if let Some(entry_obj) = entry_val.as_object() {
                                let k_str = match entry_obj.get("key") {
                                    Some(Value::String(s)) => s.clone(),
                                    Some(other) => other.to_string(),
                                    None => String::new(),
                                };
                                let v_val = entry_obj
                                    .get("value")
                                    .cloned()
                                    .unwrap_or_else(|| default_proto_value(unwrap_opt(v_ty)));
                                if let Some(Value::Object(m)) = res.get_mut(name) {
                                    m.insert(k_str, v_val);
                                } else {
                                    let mut m = Map::new();
                                    m.insert(k_str, v_val);
                                    res.insert(name.to_string(), Value::Object(m));
                                }
                            }
                        }
                        other => {
                            let val = decode_len_delimited(other, slice, models);
                            res.insert(name.to_string(), val);
                        }
                    }
                }
            }
            5 => {
                if pos + 4 > bytes.len() {
                    break;
                }
                let mut arr = [0u8; 4];
                arr.copy_from_slice(&bytes[pos..pos + 4]);
                pos += 4;
                let f = f32::from_le_bytes(arr) as f64;
                if let Some((name, ty)) = field {
                    let val = serde_json::Number::from_f64(f)
                        .map(Value::Number)
                        .unwrap_or(Value::Null);
                    if matches!(unwrap_opt(ty), AionType::List(_)) {
                        push_list_value(&mut res, name, val);
                    } else {
                        res.insert(name.to_string(), val);
                    }
                }
            }
            _ => break,
        }
    }

    Value::Object(res)
}

fn default_proto_value(ty: &AionType) -> Value {
    match ty {
        AionType::I32 | AionType::U32 | AionType::I64 | AionType::U64 => Value::Number(0.into()),
        AionType::F64 => serde_json::Number::from_f64(0.0)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        AionType::Bool => Value::Bool(false),
        AionType::Str | AionType::Ts | AionType::EnumRef(_) => Value::String(String::new()),
        AionType::List(_) | AionType::Bytes => Value::Array(Vec::new()),
        AionType::Map(_, _) | AionType::ModelRef(_) => Value::Object(Map::new()),
        _ => Value::Null,
    }
}

fn decode_varint_value(ty: &AionType, v: u64) -> Value {
    match ty {
        AionType::Bool => Value::Bool(v != 0),
        AionType::I64 | AionType::Ts => Value::Number((v as i64).into()),
        AionType::U32 => Value::Number((v as u32).into()),
        AionType::U64 => Value::Number(v.into()),
        _ => Value::Number((v as i64 as i32).into()),
    }
}

fn decode_len_delimited(
    ty: &AionType,
    slice: &[u8],
    models: &HashMap<&str, &[FieldDef]>,
) -> Value {
    match ty {
        AionType::ModelRef(model_id) => {
            if let Some(sub_flds) = models.get(model_id.as_str()) {
                let pairs: Vec<(&str, &AionType, u32)> = sub_flds
                    .iter()
                    .enumerate()
                    .map(|(i, f)| (f.name.as_str(), &f.ty, f.effective_proto_tag(i)))
                    .collect();
                decode_message(&pairs, slice, models)
            } else {
                Value::Object(Map::new())
            }
        }
        AionType::Bytes => Value::Array(slice.iter().map(|b| Value::from(*b)).collect()),
        _ => Value::String(String::from_utf8_lossy(slice).into_owned()),
    }
}

fn push_list_value(res: &mut Map<String, Value>, name: &str, val: Value) {
    if let Some(Value::Array(arr)) = res.get_mut(name) {
        arr.push(val);
    } else {
        res.insert(name.to_string(), Value::Array(vec![val]));
    }
}

fn write_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(((v & 0x7f) as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn read_varint(buf: &[u8], mut pos: usize) -> Option<(u64, usize)> {
    let mut res = 0u64;
    let mut shift = 0u32;
    while pos < buf.len() {
        let b = buf[pos];
        pos += 1;
        res |= u64::from(b & 0x7f) << shift;
        if (b & 0x80) == 0 {
            return Some((res, pos));
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use aion_ast::{ApiNode, FlatNode, HttpMethod, ModelNode, NodeId, Span};
    use serde_json::json;

    fn fld(name: &str, ty: AionType) -> FieldDef {
        FieldDef {
            name: name.to_string(),
            ty,
            constraints: vec![],
            span: Span::default(),
        }
    }

    #[test]
    fn roundtrips_nested_models_lists_primitives_and_opts() {
        let prog = Program::new(vec![
            FlatNode {
                id: NodeId::new("#M_Company"),
                span: Span::default(),
                source_file: None,
            module_id: None,
                kind: NodeKind::Model(ModelNode {
                    name: "Company".to_string(),
                    fields: vec![
                        fld("id", AionType::Str),
                        fld("active", AionType::Bool),
                        fld("seats", AionType::I32),
                        fld("mrr", AionType::F64),
                    ],
                }),
            },
            FlatNode {
                id: NodeId::new("#M_Summary"),
                span: Span::default(),
                source_file: None,
            module_id: None,
                kind: NodeKind::Model(ModelNode {
                    name: "Summary".to_string(),
                    fields: vec![fld("total", AionType::I32), fld("label", AionType::Str)],
                }),
            },
            FlatNode {
                id: NodeId::new("#M_Dashboard"),
                span: Span::default(),
                source_file: None,
            module_id: None,
                kind: NodeKind::Model(ModelNode {
                    name: "Dashboard".to_string(),
                    fields: vec![
                        fld(
                            "companies",
                            AionType::List(Box::new(AionType::ModelRef(NodeId::new("#M_Company")))),
                        ),
                        fld(
                            "summary",
                            AionType::Opt(Box::new(AionType::ModelRef(NodeId::new("#M_Summary")))),
                        ),
                        fld("tags", AionType::List(Box::new(AionType::Str))),
                    ],
                }),
            },
            FlatNode {
                id: NodeId::new("#API_dash"),
                span: Span::default(),
                source_file: None,
            module_id: None,
                kind: NodeKind::Api(ApiNode {
                    srv_ref: NodeId::new("#SRV_main"),
                    method: HttpMethod::Post,
                    path: "/v1/dash".into(),
                    input_fields: vec![
                        fld("limit", AionType::I32),
                        fld("include_inactive", AionType::Bool),
                    ],
                    output: Some(ApiOutput::ModelRef(NodeId::new("#M_Dashboard"))),
                    middlewares: vec![],
                    props: vec![],
                    body: vec![],
                }),
            },
        ]);

        // Round-trip API input via model/input encoding
        let in_bytes = encode_api_input(
            &prog,
            "#API_dash",
            &json!({ "limit": 25, "include_inactive": true }),
        )
        .unwrap();
        assert!(!in_bytes.is_empty());

        // Round-trip nested Dashboard output
        let payload = json!({
            "companies": [
                { "id": "c1", "active": true, "seats": 12, "mrr": 199.5 },
                { "id": "c2", "active": false, "seats": 3, "mrr": 49.0 }
            ],
            "summary": { "total": 2, "label": "ok" },
            "tags": ["saas", "prod"]
        });
        let encoded = encode_model(&prog, "#M_Dashboard", &payload).unwrap();
        let decoded = decode_api_output(&prog, "#API_dash", &encoded).unwrap();
        assert_eq!(decoded, payload);
    }

    #[test]
    fn roundtrips_explicit_tags_maps_and_64bit_integers() {
        let mut users_count = fld("users_count", AionType::I32);
        users_count.constraints.push(aion_ast::FieldConstraint {
            key: "tag".to_string(),
            value: aion_ast::Expr {
                kind: aion_ast::ExprKind::Int(24),
                span: Span::default(),
            },
            span: Span::default(),
        });
        let mut big_signed = fld("big_signed", AionType::I64);
        big_signed.constraints.push(aion_ast::FieldConstraint {
            key: "tag".to_string(),
            value: aion_ast::Expr {
                kind: aion_ast::ExprKind::Int(30),
                span: Span::default(),
            },
            span: Span::default(),
        });
        let mut big_unsigned = fld("big_unsigned", AionType::U64);
        big_unsigned.constraints.push(aion_ast::FieldConstraint {
            key: "tag".to_string(),
            value: aion_ast::Expr {
                kind: aion_ast::ExprKind::Int(31),
                span: Span::default(),
            },
            span: Span::default(),
        });
        let mut totals = fld(
            "totals",
            AionType::Map(Box::new(AionType::Str), Box::new(AionType::F64)),
        );
        totals.constraints.push(aion_ast::FieldConstraint {
            key: "tag".to_string(),
            value: aion_ast::Expr {
                kind: aion_ast::ExprKind::Int(40),
                span: Span::default(),
            },
            span: Span::default(),
        });
        let labels = fld(
            "labels",
            AionType::Map(Box::new(AionType::Str), Box::new(AionType::Str)),
        );

        let prog = Program::new(vec![FlatNode {
            id: NodeId::new("#M_ErpStats"),
            span: Span::default(),
            source_file: None,
            module_id: None,
            kind: NodeKind::Model(ModelNode {
                name: "ErpStats".to_string(),
                fields: vec![users_count, big_signed, big_unsigned, totals, labels],
            }),
        }]);

        let payload = json!({
            "users_count": 42,
            "big_signed": -9_000_000_000_123_i64,
            "big_unsigned": 12_345_678_901_234_u64,
            "totals": { "MXN": 1250.75, "USD": 89.5 },
            "labels": { "env": "prod", "region": "mx" }
        });

        let encoded = encode_model(&prog, "#M_ErpStats", &payload).unwrap();
        // Verify tag 24 (wire type 0 => (24 << 3) | 0 = 192 = 0xC0, 0x01) is present on the wire!
        assert_eq!(&encoded[0..2], &[0xC0, 0x01]);
        let decoded = decode_model(&prog, "#M_ErpStats", &encoded).unwrap();
        assert_eq!(decoded, payload);
    }

    #[test]
    fn decodes_empty_and_partial_proto3_messages_with_defaults_and_preserves_opts() {
        let prog = Program::new(vec![
            FlatNode {
                id: NodeId::new("#M_Node"),
                span: Span::default(),
                source_file: None,
            module_id: None,
                kind: NodeKind::Model(ModelNode {
                    name: "Node".to_string(),
                    fields: vec![
                        fld("id", AionType::I32),
                        fld("next", AionType::ModelRef(NodeId::new("#M_Node"))),
                    ],
                }),
            },
            FlatNode {
                id: NodeId::new("#M_Order"),
                span: Span::default(),
                source_file: None,
            module_id: None,
                kind: NodeKind::Model(ModelNode {
                    name: "Order".to_string(),
                    fields: vec![
                        fld("status", AionType::I32),
                        fld("folio", AionType::I32),
                        fld("count_u32", AionType::U32),
                        fld("big_i64", AionType::I64),
                        fld("big_u64", AionType::U64),
                        fld("discount", AionType::F64),
                        fld("subtotal", AionType::F64),
                        fld("has_project", AionType::Bool),
                        fld("without_iva", AionType::Bool),
                        fld("title", AionType::Str),
                        fld("po", AionType::Str),
                        fld("created_at", AionType::Ts),
                        fld("raw", AionType::Bytes),
                        fld("state", AionType::EnumRef(NodeId::new("#E_State"))),
                        fld("tags", AionType::List(Box::new(AionType::Str))),
                        fld(
                            "meta",
                            AionType::Map(Box::new(AionType::Str), Box::new(AionType::I32)),
                        ),
                        fld("note", AionType::Opt(Box::new(AionType::Str))),
                        fld("opt_code", AionType::Opt(Box::new(AionType::I32))),
                        fld("opt_flag", AionType::Opt(Box::new(AionType::Bool))),
                        fld(
                            "opt_tags",
                            AionType::Opt(Box::new(AionType::List(Box::new(AionType::Str)))),
                        ),
                        fld("tree", AionType::ModelRef(NodeId::new("#M_Node"))),
                    ],
                }),
            },
        ]);

        // 1. Empty binary: all omitted non-opt scalars/list/map/bytes get Proto3 defaults;
        //    opt<T> and absent ModelRef stay omitted (preserving `??` and avoiding recursion).
        let empty_decoded = decode_model(&prog, "#M_Order", &[]).unwrap();
        let obj = empty_decoded.as_object().unwrap();
        assert_eq!(obj.get("status"), Some(&json!(0)));
        assert_eq!(obj.get("folio"), Some(&json!(0)));
        assert_eq!(obj.get("count_u32"), Some(&json!(0)));
        assert_eq!(obj.get("big_i64"), Some(&json!(0)));
        assert_eq!(obj.get("big_u64"), Some(&json!(0)));
        assert_eq!(obj.get("discount"), Some(&json!(0.0)));
        assert_eq!(obj.get("subtotal"), Some(&json!(0.0)));
        assert_eq!(obj.get("has_project"), Some(&json!(false)));
        assert_eq!(obj.get("without_iva"), Some(&json!(false)));
        assert_eq!(obj.get("title"), Some(&json!("")));
        assert_eq!(obj.get("po"), Some(&json!("")));
        assert_eq!(obj.get("created_at"), Some(&json!("")));
        assert_eq!(obj.get("raw"), Some(&json!([])));
        assert_eq!(obj.get("state"), Some(&json!("")));
        assert_eq!(obj.get("tags"), Some(&json!([])));
        assert_eq!(obj.get("meta"), Some(&json!({})));
        assert!(!obj.contains_key("note"));
        assert!(!obj.contains_key("opt_code"));
        assert!(!obj.contains_key("opt_flag"));
        assert!(!obj.contains_key("opt_tags"));
        assert!(!obj.contains_key("tree"));

        // 2. Self-referential model with empty bytes must not recurse infinitely.
        let empty_node = decode_model(&prog, "#M_Node", &[]).unwrap();
        assert_eq!(empty_node, json!({ "id": 0 }));

        // 3. Partial message: present fields override defaults; omitted fields keep defaults.
        let partial_bytes = encode_model(
            &prog,
            "#M_Order",
            &json!({
                "folio": 1042,
                "subtotal": 250.5,
                "without_iva": true,
                "title": "Quote A",
                "note": "urgent"
            }),
        )
        .unwrap();
        let partial = decode_model(&prog, "#M_Order", &partial_bytes).unwrap();
        let pobj = partial.as_object().unwrap();
        assert_eq!(pobj.get("status"), Some(&json!(0)));
        assert_eq!(pobj.get("folio"), Some(&json!(1042)));
        assert_eq!(pobj.get("discount"), Some(&json!(0.0)));
        assert_eq!(pobj.get("subtotal"), Some(&json!(250.5)));
        assert_eq!(pobj.get("has_project"), Some(&json!(false)));
        assert_eq!(pobj.get("without_iva"), Some(&json!(true)));
        assert_eq!(pobj.get("title"), Some(&json!("Quote A")));
        assert_eq!(pobj.get("po"), Some(&json!("")));
        assert_eq!(pobj.get("note"), Some(&json!("urgent")));
        assert!(!pobj.contains_key("opt_code"));
    }
}
