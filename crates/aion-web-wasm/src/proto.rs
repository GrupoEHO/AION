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

/// Resolves the `OUT` schema of an `#API` node into a field list matching `ProtoSchema`.
fn resolve_api_output_fields<'a>(
    output: Option<&'a ApiOutput>,
    models: &HashMap<&str, &'a [FieldDef]>,
) -> Vec<(&'a str, &'a AionType)> {
    match output {
        Some(ApiOutput::ModelRef(id)) | Some(ApiOutput::Type(AionType::ModelRef(id))) => models
            .get(id.as_str())
            .map(|flds| flds.iter().map(|f| (f.name.as_str(), &f.ty)).collect())
            .unwrap_or_default(),
        Some(ApiOutput::Fields(flds)) => flds.iter().map(|f| (f.name.as_str(), &f.ty)).collect(),
        Some(ApiOutput::Type(ty)) if *ty != AionType::Void => vec![("value", ty)],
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
    let fields: Vec<(&str, &AionType)> = api_node
        .input_fields
        .iter()
        .map(|f| (f.name.as_str(), &f.ty))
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
    let fields: Vec<(&str, &AionType)> = flds.iter().map(|f| (f.name.as_str(), &f.ty)).collect();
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
    let fields: Vec<(&str, &AionType)> = flds.iter().map(|f| (f.name.as_str(), &f.ty)).collect();
    Ok(decode_message(&fields, bytes, &models))
}

fn encode_message(
    fields: &[(&str, &AionType)],
    value: &Value,
    models: &HashMap<&str, &[FieldDef]>,
    out: &mut Vec<u8>,
) {
    let Some(obj) = value.as_object() else {
        return;
    };
    for (idx, (name, ty)) in fields.iter().enumerate() {
        let tag = (idx + 1) as u64;
        let Some(val) = obj.get(*name) else {
            continue;
        };
        if val.is_null() {
            continue;
        }
        encode_field(tag, ty, val, models, out);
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
        AionType::I32 => {
            let n = val
                .as_i64()
                .or_else(|| val.as_f64().map(|f| f as i64))
                .or_else(|| val.as_str().and_then(|s| s.parse::<i64>().ok()))
                .unwrap_or(0);
            write_varint(out, (tag << 3) | 0);
            write_varint(out, n as u64);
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
                let pairs: Vec<(&str, &AionType)> =
                    sub_flds.iter().map(|f| (f.name.as_str(), &f.ty)).collect();
                let mut sub = Vec::new();
                encode_message(&pairs, val, models, &mut sub);
                write_varint(out, (tag << 3) | 2);
                write_varint(out, sub.len() as u64);
                out.extend_from_slice(&sub);
            }
        }
        AionType::Map(_, _) | AionType::Void | AionType::Any | AionType::ExtType { .. } | AionType::Named(_) | AionType::Unknown => {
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
    fields: &[(&str, &AionType)],
    bytes: &[u8],
    models: &HashMap<&str, &[FieldDef]>,
) -> Value {
    let mut res = Map::new();
    for (name, ty) in fields {
        if matches!(unwrap_opt(ty), AionType::List(_)) {
            res.insert((*name).to_string(), Value::Array(Vec::new()));
        }
    }

    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some((key, next_pos)) = read_varint(bytes, pos) else {
            break;
        };
        pos = next_pos;
        let field_num = (key >> 3) as usize;
        let wire_type = key & 7;
        let field = field_num
            .checked_sub(1)
            .and_then(|idx| fields.get(idx).copied());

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

fn decode_varint_value(ty: &AionType, v: u64) -> Value {
    match ty {
        AionType::Bool => Value::Bool(v != 0),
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
                let pairs: Vec<(&str, &AionType)> =
                    sub_flds.iter().map(|f| (f.name.as_str(), &f.ty)).collect();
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
                kind: NodeKind::Model(ModelNode {
                    name: "Summary".to_string(),
                    fields: vec![fld("total", AionType::I32), fld("label", AionType::Str)],
                }),
            },
            FlatNode {
                id: NodeId::new("#M_Dashboard"),
                span: Span::default(),
                source_file: None,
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
}
