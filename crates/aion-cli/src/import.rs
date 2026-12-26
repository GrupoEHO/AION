use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Serialize)]
pub struct ImportSummary {
    pub ok: bool,
    pub format: String,
    pub output_path: Option<String>,
    pub enums: Vec<String>,
    pub models: Vec<String>,
    pub endpoints: Vec<String>,
    pub source: String,
}

/// Imports an OpenAPI 3.x JSON specification into canonical, flat-graph AION source
/// (`#SRV_api:REMOTE`, `#E_*` enums, `#M_*` models with constraints, and `#API_*` endpoints).
pub fn import_openapi_json(
    json_str: &str,
    base_url_override: Option<&str>,
) -> Result<ImportSummary, String> {
    let root: Value = serde_json::from_str(json_str)
        .map_err(|e| format!("invalid OpenAPI JSON: {e}"))?;

    let base_url = base_url_override
        .map(str::to_string)
        .or_else(|| {
            root.get("servers")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|s| s.get("url"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| "https://api.example.com".to_string());

    let has_bearer_auth = root
        .pointer("/components/securitySchemes")
        .and_then(Value::as_object)
        .map(|schemes| {
            schemes.values().any(|s| {
                s.get("type").and_then(Value::as_str) == Some("http")
                    || s.get("scheme")
                        .and_then(Value::as_str)
                        .is_some_and(|sc| sc.eq_ignore_ascii_case("bearer"))
            })
        })
        .unwrap_or(false);

    let mut out = String::new();
    out.push_str("// Generated deterministically by `aion import openapi`\n");
    if has_bearer_auth {
        out.push_str("#S_token:str = \"\" @sensitive\n");
        out.push_str(&format!(
            "#SRV_api:REMOTE[url:{}, auth:#S_token]\n\n",
            escape_aion_str(&base_url)
        ));
    } else {
        out.push_str(&format!(
            "#SRV_api:REMOTE[url:{}]\n\n",
            escape_aion_str(&base_url)
        ));
    }

    let schemas_obj = root
        .pointer("/components/schemas")
        .and_then(Value::as_object);

    let mut enum_names: BTreeSet<String> = BTreeSet::new();
    let mut model_names: BTreeSet<String> = BTreeSet::new();
    let mut emitted_enums = Vec::new();
    let mut emitted_models = Vec::new();

    // First pass: classify schemas as `#E_*` enums vs `#M_*` models.
    if let Some(schemas) = schemas_obj {
        for (raw_name, schema) in schemas {
            let clean = to_pascal_ident(raw_name);
            if schema
                .get("enum")
                .and_then(Value::as_array)
                .is_some_and(|arr| !arr.is_empty())
            {
                enum_names.insert(clean);
            } else if schema.get("properties").and_then(Value::as_object).is_some()
                || schema.get("type").and_then(Value::as_str) == Some("object")
            {
                model_names.insert(clean);
            }
        }
    }

    // Emit enums.
    if let Some(schemas) = schemas_obj {
        for (raw_name, schema) in schemas {
            let clean = to_pascal_ident(raw_name);
            if !enum_names.contains(&clean) {
                continue;
            }
            let variants: Vec<String> = schema
                .get("enum")
                .and_then(Value::as_array)
                .map(|arr| {
                    let mut seen = BTreeSet::new();
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(to_pascal_ident)
                        .filter(|v| !v.is_empty() && seen.insert(v.clone()))
                        .collect()
                })
                .unwrap_or_default();
            if !variants.is_empty() {
                let id = format!("#E_{clean}");
                out.push_str(&format!("{id}:ENUM{{{}}}\n", variants.join(", ")));
                emitted_enums.push(id);
            }
        }
        if !emitted_enums.is_empty() {
            out.push('\n');
        }

        // Emit models.
        for (raw_name, schema) in schemas {
            let clean = to_pascal_ident(raw_name);
            if !model_names.contains(&clean) {
                continue;
            }
            let required: BTreeSet<&str> = schema
                .get("required")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();

            let mut fields = Vec::new();
            if let Some(props) = schema.get("properties").and_then(Value::as_object) {
                for (fname, fschema) in props {
                    let aion_fname = to_snake_ident(fname);
                    let is_req = required.contains(fname.as_str());
                    let is_nullable = fschema
                        .get("nullable")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let base_ty = openapi_schema_to_aion_type(
                        fschema,
                        &enum_names,
                        &model_names,
                    );
                    let ty = if (!is_req || is_nullable) && !base_ty.starts_with("opt<") {
                        format!("opt<{base_ty}>")
                    } else {
                        base_ty
                    };
                    let constraints = openapi_field_constraints(fschema, &ty);
                    if constraints.is_empty() {
                        fields.push(format!("{aion_fname}:{ty}"));
                    } else {
                        fields.push(format!("{aion_fname}:{ty}[{}]", constraints.join(", ")));
                    }
                }
            }
            let id = format!("#M_{clean}");
            out.push_str(&format!("{id}:{clean}{{{}}}\n", fields.join(", ")));
            emitted_models.push(id);
        }
        if !emitted_models.is_empty() {
            out.push('\n');
        }
    }

    // Emit `#API_*` remote endpoints.
    let mut emitted_endpoints = Vec::new();
    let mut used_api_ids: BTreeSet<String> = BTreeSet::new();
    if let Some(paths) = root.get("paths").and_then(Value::as_object) {
        for (path_str, path_item) in paths {
            let Some(methods_obj) = path_item.as_object() else {
                continue;
            };
            for (http_method, op) in methods_obj {
                let method_upper = http_method.to_ascii_uppercase();
                if !matches!(
                    method_upper.as_str(),
                    "GET" | "POST" | "PUT" | "PATCH" | "DELETE"
                ) {
                    continue;
                }
                let raw_op_id = op
                    .get("operationId")
                    .and_then(Value::as_str)
                    .map(to_snake_ident)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| {
                        let slug = path_str
                            .trim_matches('/')
                            .replace('/', "_")
                            .replace(['{', '}', '-', '.'], "_");
                        format!(
                            "{}_{}",
                            http_method.to_ascii_lowercase(),
                            to_snake_ident(&slug)
                        )
                    });
                let mut api_id = format!("#API_{raw_op_id}");
                let mut suffix = 2usize;
                while !used_api_ids.insert(api_id.clone()) {
                    api_id = format!("#API_{raw_op_id}_{suffix}");
                    suffix += 1;
                }

                // Extract `IN{...}` from JSON requestBody if present.
                let mut in_fields = Vec::new();
                if let Some(req_schema) = op
                    .pointer("/requestBody/content/application~1json/schema")
                    .and_then(|s| resolve_ref_schema(s, schemas_obj))
                {
                    let req_required: BTreeSet<&str> = req_schema
                        .get("required")
                        .and_then(Value::as_array)
                        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                        .unwrap_or_default();
                    if let Some(props) = req_schema.get("properties").and_then(Value::as_object) {
                        for (fname, fschema) in props {
                            let aion_fname = to_snake_ident(fname);
                            let base_ty = openapi_schema_to_aion_type(
                                fschema,
                                &enum_names,
                                &model_names,
                            );
                            let ty = if !req_required.contains(fname.as_str())
                                && !base_ty.starts_with("opt<")
                            {
                                format!("opt<{base_ty}>")
                            } else {
                                base_ty
                            };
                            in_fields.push(format!("{aion_fname}:{ty}"));
                        }
                    }
                }

                // Extract `OUT{...}` from 200 or 201 JSON response if present.
                let out_ty = ["200", "201", "202"]
                    .iter()
                    .find_map(|code| {
                        op.pointer(&format!("/responses/{code}/content/application~1json/schema"))
                    })
                    .map(|s| openapi_schema_to_aion_type(s, &enum_names, &model_names));

                let mut line = format!(
                    "{api_id}:#SRV_api.{method_upper}[{}]",
                    escape_aion_str(path_str)
                );
                if !in_fields.is_empty() {
                    line.push_str(&format!(" IN{{{}}}", in_fields.join(", ")));
                }
                if let Some(ot) = out_ty {
                    line.push_str(&format!(" OUT{{{ot}}}"));
                }
                out.push_str(&line);
                out.push('\n');
                emitted_endpoints.push(api_id);
            }
        }
    }

    Ok(ImportSummary {
        ok: true,
        format: "openapi".to_string(),
        output_path: None,
        enums: emitted_enums,
        models: emitted_models,
        endpoints: emitted_endpoints,
        source: out,
    })
}

/// Imports SQL DDL (`CREATE TABLE ...`) into canonical flat-graph AION `#M_*` models.
pub fn import_sql_ddl(sql_str: &str) -> Result<ImportSummary, String> {
    // Strip `--` line comments and `/* ... */` block comments.
    let cleaned = strip_sql_comments(sql_str);
    let mut out = String::new();
    out.push_str("// Generated deterministically by `aion import sql`\n");

    let mut emitted_models = Vec::new();
    let mut tables: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for stmt in cleaned.split(';') {
        let trimmed = stmt.trim();
        let upper = trimmed.to_ascii_uppercase();
        if !upper.starts_with("CREATE TABLE") && !upper.starts_with("CREATE TEMP TABLE") {
            continue;
        }
        let Some(open_paren) = trimmed.find('(') else {
            continue;
        };
        let Some(close_paren) = trimmed.rfind(')') else {
            continue;
        };
        if close_paren <= open_paren {
            continue;
        }

        let header = trimmed[..open_paren].trim();
        let raw_table = header
            .split_whitespace()
            .last()
            .unwrap_or("")
            .rsplit('.')
            .next()
            .unwrap_or("")
            .trim_matches(|c| c == '"' || c == '`' || c == '[' || c == ']');
        if raw_table.is_empty() {
            continue;
        }
        let model_name = to_pascal_ident(singularize_table_name(raw_table));
        let body = &trimmed[open_paren + 1..close_paren];
        let mut fields = Vec::new();

        for col_def in split_top_level_commas(body) {
            let def = col_def.trim();
            if def.is_empty() {
                continue;
            }
            let def_upper = def.to_ascii_uppercase();
            if def_upper.starts_with("PRIMARY KEY")
                || def_upper.starts_with("FOREIGN KEY")
                || def_upper.starts_with("UNIQUE")
                || def_upper.starts_with("CONSTRAINT")
                || def_upper.starts_with("CHECK")
            {
                continue;
            }
            let mut parts = def.split_whitespace();
            let Some(raw_col) = parts.next() else {
                continue;
            };
            let col_name = to_snake_ident(
                raw_col.trim_matches(|c| c == '"' || c == '`' || c == '[' || c == ']'),
            );
            if col_name.is_empty() {
                continue;
            }
            let sql_ty = parts.next().unwrap_or("TEXT");
            let base_ty = sql_type_to_aion_type(sql_ty);
            let is_not_null = def_upper.contains("NOT NULL") || def_upper.contains("PRIMARY KEY");
            let ty = if is_not_null {
                base_ty.to_string()
            } else {
                format!("opt<{base_ty}>")
            };
            fields.push(format!("{col_name}:{ty}"));
        }

        if !fields.is_empty() {
            tables.insert(model_name, fields);
        }
    }

    if tables.is_empty() {
        return Err("no valid `CREATE TABLE` definitions found in SQL input".to_string());
    }

    for (model_name, fields) in tables {
        let id = format!("#M_{model_name}");
        out.push_str(&format!("{id}:{model_name}{{{}}}\n", fields.join(", ")));
        emitted_models.push(id);
    }

    Ok(ImportSummary {
        ok: true,
        format: "sql".to_string(),
        output_path: None,
        enums: Vec::new(),
        models: emitted_models,
        endpoints: Vec::new(),
        source: out,
    })
}

fn resolve_ref_schema<'a>(
    schema: &'a Value,
    schemas: Option<&'a serde_json::Map<String, Value>>,
) -> Option<&'a Value> {
    if let Some(ref_str) = schema.get("$ref").and_then(Value::as_str) {
        let name = ref_str.rsplit('/').next()?;
        return schemas?.get(name);
    }
    Some(schema)
}

fn openapi_schema_to_aion_type(
    schema: &Value,
    enums: &BTreeSet<String>,
    models: &BTreeSet<String>,
) -> String {
    if let Some(ref_str) = schema.get("$ref").and_then(Value::as_str) {
        if let Some(raw_name) = ref_str.rsplit('/').next() {
            let clean = to_pascal_ident(raw_name);
            if enums.contains(&clean) {
                return format!("#E_{clean}");
            }
            if models.contains(&clean) {
                return format!("#M_{clean}");
            }
        }
        return "map<str,any>".to_string();
    }
    match schema.get("type").and_then(Value::as_str) {
        Some("integer") => "i32".to_string(),
        Some("number") => "f64".to_string(),
        Some("boolean") => "bool".to_string(),
        Some("string") => match schema.get("format").and_then(Value::as_str) {
            Some("date-time") => "ts".to_string(),
            Some("byte" | "binary") => "bytes".to_string(),
            _ => "str".to_string(),
        },
        Some("array") => {
            let elem = schema
                .get("items")
                .map(|it| openapi_schema_to_aion_type(it, enums, models))
                .unwrap_or_else(|| "any".to_string());
            format!("list<{elem}>")
        }
        Some("object") => "map<str,any>".to_string(),
        _ => "any".to_string(),
    }
}

fn openapi_field_constraints(schema: &Value, aion_ty: &str) -> Vec<String> {
    let mut out = Vec::new();
    let inner = aion_ty
        .strip_prefix("opt<")
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or(aion_ty);
    if matches!(inner, "i32" | "f64") {
        if let Some(min) = schema.get("minimum").and_then(Value::as_f64) {
            out.push(if inner == "i32" {
                format!("min:{}", min as i64)
            } else {
                format!("min:{min}")
            });
        }
        if let Some(max) = schema.get("maximum").and_then(Value::as_f64) {
            out.push(if inner == "i32" {
                format!("max:{}", max as i64)
            } else {
                format!("max:{max}")
            });
        }
    } else if inner == "str" {
        if let Some(min_l) = schema.get("minLength").and_then(Value::as_u64) {
            out.push(format!("min_len:{min_l}"));
        }
        if let Some(max_l) = schema.get("maxLength").and_then(Value::as_u64) {
            out.push(format!("max_len:{max_l}"));
        }
        if let Some(pat) = schema.get("pattern").and_then(Value::as_str) {
            out.push(format!("pattern:{}", escape_aion_str(pat)));
        }
    }
    if let Some(def) = schema.get("default") {
        match (inner, def) {
            ("i32", Value::Number(n)) => {
                if let Some(i) = n.as_i64() {
                    out.push(format!("default:{i}"));
                }
            }
            ("f64", Value::Number(n)) => {
                if let Some(f) = n.as_f64() {
                    out.push(format!("default:{f}"));
                }
            }
            ("bool", Value::Bool(b)) => out.push(format!("default:{b}")),
            ("str", Value::String(s)) => out.push(format!("default:{}", escape_aion_str(s))),
            _ => {}
        }
    }
    out
}

fn sql_type_to_aion_type(raw: &str) -> &'static str {
    let base = raw
        .split('(')
        .next()
        .unwrap_or(raw)
        .trim()
        .to_ascii_uppercase();
    match base.as_str() {
        "INT" | "INTEGER" | "SMALLINT" | "TINYINT" | "MEDIUMINT" | "BIGINT" | "SERIAL"
        | "BIGSERIAL" => "i32",
        "REAL" | "FLOAT" | "DOUBLE" | "NUMERIC" | "DECIMAL" | "MONEY" => "f64",
        "BOOL" | "BOOLEAN" => "bool",
        "BLOB" | "BYTEA" | "BINARY" | "VARBINARY" => "bytes",
        "TIMESTAMP" | "TIMESTAMPTZ" | "DATETIME" => "ts",
        _ => "str",
    }
}

fn strip_sql_comments(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    for line in sql.lines() {
        let code = line.split("--").next().unwrap_or("");
        out.push_str(code);
        out.push('\n');
    }
    out
}

fn split_top_level_commas(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0usize;
    for ch in s.chars() {
        match ch {
            '(' => {
                depth += 1;
                cur.push(ch);
            }
            ')' => {
                depth = depth.saturating_sub(1);
                cur.push(ch);
            }
            ',' if depth == 0 => {
                out.push(std::mem::take(&mut cur));
            }
            _ => cur.push(ch),
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

fn singularize_table_name(raw: &str) -> &str {
    if raw.len() > 3 && raw.ends_with("ies") {
        raw
    } else if raw.len() > 2 && raw.ends_with('s') && !raw.ends_with("ss") {
        &raw[..raw.len() - 1]
    } else {
        raw
    }
}

fn to_pascal_ident(raw: &str) -> String {
    let mut out = String::new();
    for part in raw.split(|c: char| !c.is_ascii_alphanumeric()) {
        if part.is_empty() {
            continue;
        }
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.push(first.to_ascii_uppercase());
            out.extend(chars);
        }
    }
    if out.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        out.insert(0, 'T');
    }
    out
}

fn to_snake_ident(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = true;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            if ch.is_ascii_uppercase() && !prev_sep && !out.ends_with('_') {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !prev_sep && !out.ends_with('_') {
            out.push('_');
            prev_sep = true;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        format!("f_{trimmed}")
    } else {
        trimmed
    }
}

fn escape_aion_str(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
    )
}

/// Imports a `.proto` (proto3) schema file into canonical AION `#E_*` enums and `#M_*` models
/// with exact `@tag(N)` field tags so binary Protobuf wire compatibility is preserved 1:1.
pub fn import_proto_schema(proto_src: &str) -> Result<ImportSummary, String> {
    let mut enums: Vec<(String, Vec<String>)> = Vec::new();
    let mut models: Vec<(String, Vec<(String, String, u32)>)> = Vec::new();
    let mut known_enums: BTreeSet<String> = BTreeSet::new();
    let mut known_models: BTreeSet<String> = BTreeSet::new();

    // First pass: collect top-level enum/message declarations so cross-references resolve properly.
    let cleaned = strip_proto_comments(proto_src);
    let bytes = cleaned.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let rest = &cleaned[i..];
        if let Some(after) = rest
            .strip_prefix("enum ")
            .or_else(|| rest.strip_prefix("enum\t"))
        {
            let name_end = after
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(after.len());
            let raw_name = after[..name_end].trim();
            if !raw_name.is_empty() {
                if let Some(brace_rel) = after[name_end..].find('{') {
                    let body_start = i + 5 + name_end + brace_rel + 1;
                    if let Some(body_end) = find_matching_brace(&cleaned, body_start) {
                        let body = &cleaned[body_start..body_end];
                        let clean_name = to_pascal_ident(raw_name);
                        let mut variants = Vec::new();
                        let mut seen = BTreeSet::new();
                        for stmt in body.split(';') {
                            let s = stmt.trim();
                            if s.is_empty() || s.starts_with("option ") {
                                continue;
                            }
                            if let Some((vname, _)) = s.split_once('=') {
                                let vclean = to_pascal_ident(vname.trim());
                                if !vclean.is_empty() && seen.insert(vclean.clone()) {
                                    variants.push(vclean);
                                }
                            }
                        }
                        if !variants.is_empty() {
                            known_enums.insert(clean_name.clone());
                            enums.push((clean_name, variants));
                        }
                        i = body_end + 1;
                        continue;
                    }
                }
            }
        } else if let Some(after) = rest
            .strip_prefix("message ")
            .or_else(|| rest.strip_prefix("message\t"))
        {
            let name_end = after
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(after.len());
            let raw_name = after[..name_end].trim();
            if !raw_name.is_empty() {
                if let Some(brace_rel) = after[name_end..].find('{') {
                    let body_start = i + 8 + name_end + brace_rel + 1;
                    if let Some(body_end) = find_matching_brace(&cleaned, body_start) {
                        let clean_name = to_pascal_ident(raw_name);
                        known_models.insert(clean_name);
                        i = body_end + 1;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }

    // Second pass: parse message fields with exact `@tag(N)` numbers.
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let rest = &cleaned[i..];
        if let Some(after) = rest
            .strip_prefix("message ")
            .or_else(|| rest.strip_prefix("message\t"))
        {
            let name_end = after
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(after.len());
            let raw_name = after[..name_end].trim();
            if !raw_name.is_empty() {
                if let Some(brace_rel) = after[name_end..].find('{') {
                    let body_start = i + 8 + name_end + brace_rel + 1;
                    if let Some(body_end) = find_matching_brace(&cleaned, body_start) {
                        let body = &cleaned[body_start..body_end];
                        let clean_name = to_pascal_ident(raw_name);
                        let mut fields = Vec::new();
                        let mut seen_tags = BTreeSet::new();
                        let mut seen_names = BTreeSet::new();
                        // Strip nested blocks (oneof, nested message/enum) cleanly when extracting top-level fields.
                        let flat_body = strip_nested_blocks(body);
                        for stmt in flat_body.split(';') {
                            let s = stmt.trim();
                            if s.is_empty()
                                || s.starts_with("option ")
                                || s.starts_with("reserved ")
                                || s.starts_with("extensions ")
                                || s.starts_with("import ")
                            {
                                continue;
                            }
                            let Some((lhs, rhs)) = s.split_once('=') else {
                                continue;
                            };
                            let tag_str = rhs
                                .split('[')
                                .next()
                                .unwrap_or(rhs)
                                .trim();
                            let Ok(tag) = tag_str.parse::<u32>() else {
                                continue;
                            };
                            if tag == 0 || !seen_tags.insert(tag) {
                                continue;
                            }
                            let lhs = lhs.trim();
                            let (repeated, optional, rest_lhs) = if let Some(r) = lhs.strip_prefix("repeated ") {
                                (true, false, r.trim())
                            } else if let Some(r) = lhs.strip_prefix("optional ") {
                                (false, true, r.trim())
                            } else {
                                (false, false, lhs)
                            };

                            let (raw_ty, raw_fname) = if rest_lhs.starts_with("map<") {
                                if let Some(gt) = rest_lhs.find('>') {
                                    (rest_lhs[..=gt].trim(), rest_lhs[gt + 1..].trim())
                                } else {
                                    continue;
                                }
                            } else {
                                let parts: Vec<&str> = rest_lhs.split_whitespace().collect();
                                if parts.len() < 2 {
                                    continue;
                                }
                                (parts[parts.len() - 2], parts[parts.len() - 1])
                            };

                            let fname = raw_fname.trim().to_string();
                            if fname.is_empty() || !seen_names.insert(fname.clone()) {
                                continue;
                            }
                            let mut aion_ty = proto_type_to_aion(raw_ty, &known_enums, &known_models);
                            if repeated {
                                aion_ty = format!("list<{aion_ty}>");
                            } else if optional && !aion_ty.starts_with("opt<") {
                                aion_ty = format!("opt<{aion_ty}>");
                            }
                            fields.push((fname, aion_ty, tag));
                        }
                        models.push((clean_name, fields));
                        i = body_end + 1;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }

    let mut out = String::new();
    out.push_str("// Generated deterministically by `aion import proto`\n\n");
    let mut emitted_enums = Vec::new();
    for (name, variants) in &enums {
        let id = format!("#E_{name}");
        out.push_str(&format!("{id}:ENUM{{{}}}\n", variants.join(", ")));
        emitted_enums.push(id);
    }
    if !emitted_enums.is_empty() {
        out.push('\n');
    }

    let mut emitted_models = Vec::new();
    for (name, fields) in &models {
        let id = format!("#M_{name}");
        if fields.is_empty() {
            out.push_str(&format!("{id}:{name}{{}}\n"));
        } else {
            let rendered: Vec<String> = fields
                .iter()
                .map(|(fname, ty, tag)| format!("  {fname}:{ty} @tag({tag})"))
                .collect();
            out.push_str(&format!("{id}:{name}{{\n{}\n}}\n\n", rendered.join(",\n")));
        }
        emitted_models.push(id);
    }

    Ok(ImportSummary {
        ok: true,
        format: "proto".to_string(),
        output_path: None,
        enums: emitted_enums,
        models: emitted_models,
        endpoints: Vec::new(),
        source: out,
    })
}

fn strip_proto_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if chars[i] == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn find_matching_brace(s: &str, open_end: usize) -> Option<usize> {
    let mut depth = 1usize;
    for (rel, ch) in s[open_end..].char_indices() {
        if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            depth -= 1;
            if depth == 0 {
                return Some(open_end + rel);
            }
        }
    }
    None
}

fn strip_nested_blocks(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut depth = 0usize;
    for ch in body.chars() {
        if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            depth = depth.saturating_sub(1);
        } else if depth == 0 {
            out.push(ch);
        }
    }
    out
}

fn proto_type_to_aion(
    raw: &str,
    known_enums: &BTreeSet<String>,
    known_models: &BTreeSet<String>,
) -> String {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed.strip_prefix("map<").and_then(|s| s.strip_suffix('>')) {
        if let Some((k, v)) = inner.split_once(',') {
            let kt = proto_type_to_aion(k, known_enums, known_models);
            let vt = proto_type_to_aion(v, known_enums, known_models);
            return format!("map<{kt}, {vt}>");
        }
    }
    match trimmed {
        "string" => "str".to_string(),
        "bool" => "bool".to_string(),
        "bytes" => "bytes".to_string(),
        "int32" | "sint32" | "sfixed32" | "uint32" | "fixed32" => "i32".to_string(),
        "int64" | "sint64" | "sfixed64" => "i64".to_string(),
        "uint64" | "fixed64" => "u64".to_string(),
        "double" | "float" => "f64".to_string(),
        other => {
            let short = other.rsplit('.').next().unwrap_or(other);
            let pascal = to_pascal_ident(short);
            if known_enums.contains(&pascal) {
                format!("#E_{pascal}")
            } else if known_models.contains(&pascal) {
                format!("#M_{pascal}")
            } else if other == "google.protobuf.Timestamp" {
                "ts".to_string()
            } else {
                format!("#M_{pascal}")
            }
        }
    }
}
