use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::sync::Arc;

use aion_ast::{Diagnostic, NodeId, NodeKind, Program, Severity};
use aion_checker::check_program;
use aion_ext::ExtRegistry;
use aion_parser::parse_program_with_stdlib;
use serde_json::{json, Value};

/// Runs the lightweight AION Language Server Protocol (LSP) server over stdio.
/// Supports `textDocument/publishDiagnostics`, `textDocument/definition`, and `textDocument/hover`.
pub fn serve_lsp_stdio(registry: Arc<ExtRegistry>) -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();
    serve_lsp(&mut reader, &mut writer, registry)
}

pub fn serve_lsp<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    registry: Arc<ExtRegistry>,
) -> io::Result<()> {
    let mut docs: HashMap<String, String> = HashMap::new();
    let mut shutdown_requested = false;

    while let Some(msg) = read_lsp_message(reader)? {
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or(Value::Null);

        match method {
            "initialize" => {
                if let Some(req_id) = id {
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "capabilities": {
                                "textDocumentSync": 1,
                                "definitionProvider": true,
                                "hoverProvider": true
                            },
                            "serverInfo": {
                                "name": "aion-lsp",
                                "version": env!("CARGO_PKG_VERSION")
                            }
                        }
                    });
                    write_lsp_message(writer, &resp)?;
                }
            }
            "initialized" => {}
            "shutdown" => {
                shutdown_requested = true;
                if let Some(req_id) = id {
                    write_lsp_message(
                        writer,
                        &json!({ "jsonrpc": "2.0", "id": req_id, "result": Value::Null }),
                    )?;
                }
            }
            "exit" => {
                let _ = shutdown_requested;
                break;
            }
            "textDocument/didOpen" => {
                if let (Some(uri), Some(text)) = (
                    params
                        .get("textDocument")
                        .and_then(|d| d.get("uri"))
                        .and_then(Value::as_str),
                    params
                        .get("textDocument")
                        .and_then(|d| d.get("text"))
                        .and_then(Value::as_str),
                ) {
                    docs.insert(uri.to_string(), text.to_string());
                    publish_diagnostics(writer, uri, text, &registry)?;
                }
            }
            "textDocument/didChange" => {
                if let (Some(uri), Some(changes)) = (
                    params
                        .get("textDocument")
                        .and_then(|d| d.get("uri"))
                        .and_then(Value::as_str),
                    params.get("contentChanges").and_then(Value::as_array),
                ) {
                    if let Some(text) = changes
                        .last()
                        .and_then(|c| c.get("text"))
                        .and_then(Value::as_str)
                    {
                        docs.insert(uri.to_string(), text.to_string());
                        publish_diagnostics(writer, uri, text, &registry)?;
                    }
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = params
                    .get("textDocument")
                    .and_then(|d| d.get("uri"))
                    .and_then(Value::as_str)
                {
                    docs.remove(uri);
                }
            }
            "textDocument/definition" => {
                if let Some(req_id) = id {
                    let result = handle_definition(&docs, &params).unwrap_or(Value::Null);
                    write_lsp_message(
                        writer,
                        &json!({ "jsonrpc": "2.0", "id": req_id, "result": result }),
                    )?;
                }
            }
            "textDocument/hover" => {
                if let Some(req_id) = id {
                    let result = handle_hover(&docs, &params).unwrap_or(Value::Null);
                    write_lsp_message(
                        writer,
                        &json!({ "jsonrpc": "2.0", "id": req_id, "result": result }),
                    )?;
                }
            }
            _ => {
                if let Some(req_id) = id {
                    write_lsp_message(
                        writer,
                        &json!({ "jsonrpc": "2.0", "id": req_id, "result": Value::Null }),
                    )?;
                }
            }
        }
    }

    Ok(())
}

fn read_lsp_message<R: BufRead>(reader: &mut R) -> io::Result<Option<Value>> {
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
            if let Ok(len) = rest.trim().parse::<usize>() {
                content_length = Some(len);
            }
        }
    }
    let Some(len) = content_length else {
        return Ok(None);
    };
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    let val: Value = serde_json::from_slice(&buf)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(Some(val))
}

fn write_lsp_message<W: Write>(writer: &mut W, msg: &Value) -> io::Result<()> {
    let body = serde_json::to_string(msg)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    writer.flush()
}

fn publish_diagnostics<W: Write>(
    writer: &mut W,
    uri: &str,
    source: &str,
    registry: &ExtRegistry,
) -> io::Result<()> {
    let diags: Vec<Diagnostic> = match parse_program_with_stdlib(source) {
        Ok(prog) => check_program(&prog, registry).diagnostics,
        Err(parse_diags) => parse_diags,
    };

    let lsp_diags: Vec<Value> = diags
        .iter()
        .map(|d| {
            let line = d.span.line.saturating_sub(1);
            let col = d.span.col.saturating_sub(1);
            let severity = match d.severity {
                Severity::Error => 1,
                Severity::Warning => 2,
            };
            let msg = match &d.fix_hint {
                Some(hint) => format!("{}\nHint: {hint}", d.message),
                None => d.message.clone(),
            };
            json!({
                "range": {
                    "start": { "line": line, "character": col },
                    "end": { "line": line, "character": col + 1 }
                },
                "severity": severity,
                "code": d.code,
                "source": "aion",
                "message": msg
            })
        })
        .collect();

    let notif = json!({
        "jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": {
            "uri": uri,
            "diagnostics": lsp_diags
        }
    });
    write_lsp_message(writer, &notif)
}

fn handle_definition(docs: &HashMap<String, String>, params: &Value) -> Option<Value> {
    let uri = params.get("textDocument")?.get("uri")?.as_str()?;
    let line = params.get("position")?.get("line")?.as_u64()? as usize;
    let ch = params.get("position")?.get("character")?.as_u64()? as usize;
    let text = docs.get(uri)?;
    let tag = extract_node_tag_at(text, line, ch)?;
    let prog = parse_program_with_stdlib(text).ok()?;
    let target = prog.get(&NodeId::new(&tag))?;
    let def_line = target.span.line.saturating_sub(1);
    let def_col = target.span.col.saturating_sub(1);
    Some(json!({
        "uri": uri,
        "range": {
            "start": { "line": def_line, "character": def_col },
            "end": { "line": def_line, "character": def_col + tag.len() }
        }
    }))
}

fn handle_hover(docs: &HashMap<String, String>, params: &Value) -> Option<Value> {
    let uri = params.get("textDocument")?.get("uri")?.as_str()?;
    let line = params.get("position")?.get("line")?.as_u64()? as usize;
    let ch = params.get("position")?.get("character")?.as_u64()? as usize;
    let text = docs.get(uri)?;
    let tag = extract_node_tag_at(text, line, ch)?;
    let prog = parse_program_with_stdlib(text).ok()?;
    let md = describe_node_for_hover(&prog, &NodeId::new(&tag))?;
    Some(json!({
        "contents": {
            "kind": "markdown",
            "value": md
        }
    }))
}

fn extract_node_tag_at(source: &str, line_idx: usize, char_idx: usize) -> Option<String> {
    let line = source.lines().nth(line_idx)?;
    let bytes = line.as_bytes();
    if char_idx >= bytes.len() {
        return None;
    }
    let mut start = char_idx;
    while start > 0 {
        let c = bytes[start - 1] as char;
        if c.is_ascii_alphanumeric() || c == '_' || c == '#' {
            start -= 1;
            if c == '#' {
                break;
            }
        } else {
            break;
        }
    }
    if bytes.get(start).copied() != Some(b'#') {
        return None;
    }
    let mut end = char_idx;
    while end < bytes.len() {
        let c = bytes[end] as char;
        if c.is_ascii_alphanumeric() || c == '_' || (end == start && c == '#') {
            end += 1;
        } else {
            break;
        }
    }
    if end > start + 1 {
        Some(line[start..end].to_string())
    } else {
        None
    }
}

fn describe_node_for_hover(program: &Program, id: &NodeId) -> Option<String> {
    let node = program.get(id)?;
    let sig = match &node.kind {
        NodeKind::Signal(s) => format!(
            "```aion\n{}: {}{}{}\n```",
            node.id,
            s.ty,
            if s.persist { " @persist" } else { "" },
            if s.sensitive { " @sensitive" } else { "" }
        ),
        NodeKind::Computed(c) => format!("```aion\n{}: {} (computed, read-only)\n```", node.id, c.ty),
        NodeKind::Enum(e) => format!("```aion\n{}:ENUM{{{}}}\n```", node.id, e.variants.join(", ")),
        NodeKind::Model(m) => {
            let fs: Vec<String> = m.fields.iter().map(|f| format!("{}:{}", f.name, f.ty)).collect();
            format!("```aion\n{}:{}{{{}}}\n```", node.id, m.name, fs.join(", "))
        }
        NodeKind::Action(a) => {
            let ps: Vec<String> = a.params.iter().map(|p| format!("{}:{}", p.name, p.ty)).collect();
            if ps.is_empty() {
                format!("```aion\n{} ({} step(s))\n```", node.id, a.actions.len())
            } else {
                format!("```aion\n{}({}) ({} step(s))\n```", node.id, ps.join(", "), a.actions.len())
            }
        }
        NodeKind::Api(a) => format!("```aion\n{}: {:?} {}\n```", node.id, a.method, a.path),
        NodeKind::Fn(f) => {
            let ps: Vec<String> = f.params.iter().map(|p| format!("{}:{}", p.name, p.ty)).collect();
            format!("```aion\n{}({}) -> {}\n```", node.id, ps.join(", "), f.ret_ty)
        }
        NodeKind::Ui(u) => format!("```aion\n{}: {}\n```", node.id, u.widget),
        NodeKind::Theme(t) => {
            let toks: Vec<&str> = t.tokens.iter().map(|x| x.name.as_str()).collect();
            format!("```aion\n{} tokens: {}\n```", node.id, toks.join(", "))
        }
        NodeKind::Test(t) => format!("```aion\n{}:{} ({} step(s))\n```", node.id, t.kind, t.steps.len()),
        _ => format!("```aion\n{}\n```", node.id),
    };
    Some(sig)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn frame(msg: &Value) -> Vec<u8> {
        let s = serde_json::to_string(msg).unwrap();
        format!("Content-Length: {}\r\n\r\n{}", s.len(), s).into_bytes()
    }

    #[test]
    fn lsp_handles_initialize_diagnostics_definition_and_hover() {
        let doc = "#E_Status:ENUM{Idle, Done}\n#S_status:#E_Status = #E_Status.Idle\n";
        let mut input = Vec::new();
        input.extend(frame(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })));
        input.extend(frame(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": { "textDocument": { "uri": "file:///app.aion", "text": doc } }
        })));
        input.extend(frame(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/definition",
            "params": {
                "textDocument": { "uri": "file:///app.aion" },
                "position": { "line": 1, "character": 12 }
            }
        })));
        input.extend(frame(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "textDocument/hover",
            "params": {
                "textDocument": { "uri": "file:///app.aion" },
                "position": { "line": 1, "character": 12 }
            }
        })));
        input.extend(frame(&json!({ "jsonrpc": "2.0", "id": 4, "method": "shutdown" })));
        input.extend(frame(&json!({ "jsonrpc": "2.0", "method": "exit" })));

        let mut reader = Cursor::new(input);
        let mut out = Vec::new();
        serve_lsp(&mut reader, &mut out, Arc::new(ExtRegistry::new())).expect("lsp should succeed");

        let mut out_reader = Cursor::new(out);
        let mut responses = Vec::new();
        while let Some(m) = read_lsp_message(&mut out_reader).unwrap() {
            responses.push(m);
        }
        assert!(responses.len() >= 4, "expected >=4 LSP messages, got: {responses:?}");
        // Definition for #E_Status at line 1 col 12 points to line 0
        let def_resp = responses.iter().find(|r| r.get("id") == Some(&json!(2))).unwrap();
        assert_eq!(def_resp["result"]["range"]["start"]["line"], json!(0));
        // Hover shows ENUM{Idle, Done}
        let hover_resp = responses.iter().find(|r| r.get("id") == Some(&json!(3))).unwrap();
        let hover_val = hover_resp["result"]["contents"]["value"].as_str().unwrap();
        assert!(hover_val.contains("ENUM{Idle, Done}"), "got hover: {hover_val}");
    }
}
