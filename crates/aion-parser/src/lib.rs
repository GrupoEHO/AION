pub mod lexer;
pub mod parser;
pub mod stdlib;

pub use stdlib::{resolve_std_lib, std_lib_names};

use aion_ast::{Diagnostic, DiagnosticReport, Phase, Program, Span};
use chumsky::error::{Simple, SimpleReason};
use chumsky::{Parser, Stream};

use crate::lexer::{lexer, Token};
use crate::parser::program_parser;

/// Parses an AION source string into a flat-graph [`Program`], or returns structured [`Diagnostic`]s.
///
/// On syntax failure, recovers across top-level flat-node boundaries (`#PREFIX...` at depth 0 on a
/// new line) so callers and AI agents receive diagnostics for every malformed node in one pass.
pub fn parse_program(source: &str) -> Result<Program, Vec<Diagnostic>> {
    let tokens = lexer()
        .parse(source)
        .map_err(|errs| errs.into_iter().map(|e| lex_err_to_diag(source, e)).collect::<Vec<_>>())?;

    let len = source.len();
    let stream = Stream::from_iter(len..len, tokens.clone().into_iter());
    match program_parser(source).parse(stream) {
        Ok(prog) => Ok(prog),
        Err(first_errs) => {
            let chunks = split_top_level_node_chunks(source, &tokens);
            if chunks.len() <= 1 {
                return Err(first_errs
                    .into_iter()
                    .map(|e| parse_err_to_diag(source, e))
                    .collect());
            }

            let mut all_diags: Vec<Diagnostic> = Vec::new();
            let mut seen: std::collections::HashSet<(usize, usize, String)> =
                std::collections::HashSet::new();

            for chunk in chunks {
                let end_pos = chunk.last().map(|(_, r)| r.end).unwrap_or(len);
                let chunk_stream = Stream::from_iter(end_pos..end_pos, chunk.into_iter());
                if let Err(errs) = program_parser(source).parse(chunk_stream) {
                    for e in errs {
                        let d = parse_err_to_diag(source, e);
                        let key = (d.span.start, d.span.end, d.message.clone());
                        if seen.insert(key) {
                            all_diags.push(d);
                        }
                    }
                }
            }

            if all_diags.is_empty() {
                Err(first_errs
                    .into_iter()
                    .map(|e| parse_err_to_diag(source, e))
                    .collect())
            } else {
                all_diags.sort_by_key(|d| d.span.start);
                Err(all_diags)
            }
        }
    }
}

/// Splits a flat token stream into independent top-level node chunks for multi-error recovery.
/// A new chunk begins whenever a `Token::NodeTag` appears at nesting depth 0 on a new line
/// (and not immediately following a binary/assignment continuation token).
fn split_top_level_node_chunks(
    source: &str,
    tokens: &[(Token, std::ops::Range<usize>)],
) -> Vec<Vec<(Token, std::ops::Range<usize>)>> {
    let mut chunks: Vec<Vec<(Token, std::ops::Range<usize>)>> = Vec::new();
    let mut current: Vec<(Token, std::ops::Range<usize>)> = Vec::new();
    let mut brace_depth: usize = 0;
    let mut bracket_depth: usize = 0;
    let mut paren_depth: usize = 0;

    for (tok, range) in tokens {
        let is_new_top_node = if !current.is_empty()
            && brace_depth == 0
            && bracket_depth == 0
            && paren_depth == 0
            && matches!(tok, Token::NodeTag(_))
        {
            let (prev_tok, prev_range) = current.last().unwrap();
            let on_new_line = source
                .get(prev_range.end..range.start)
                .map(|gap| gap.contains('\n'))
                .unwrap_or(false);
            let after_continuation = matches!(
                prev_tok,
                Token::Eq
                    | Token::Colon
                    | Token::Comma
                    | Token::Arrow
                    | Token::FatArrow
                    | Token::Plus
                    | Token::Minus
                    | Token::Star
                    | Token::Slash
                    | Token::Percent
                    | Token::AndAnd
                    | Token::OrOr
                    | Token::EqEq
                    | Token::NotEq
                    | Token::Lt
                    | Token::Le
                    | Token::Gt
                    | Token::Ge
                    | Token::Question
                    | Token::Bang
                    | Token::Dot
                    | Token::AtIdent(_)
            );
            on_new_line && !after_continuation
        } else {
            false
        };

        if is_new_top_node {
            chunks.push(std::mem::take(&mut current));
        }

        match tok {
            Token::LBrace => brace_depth += 1,
            Token::RBrace => brace_depth = brace_depth.saturating_sub(1),
            Token::LBracket => bracket_depth += 1,
            Token::RBracket => bracket_depth = bracket_depth.saturating_sub(1),
            Token::LParen => paren_depth += 1,
            Token::RParen => paren_depth = paren_depth.saturating_sub(1),
            _ => {}
        }
        current.push((tok.clone(), range.clone()));
    }

    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// Parses an inline AION source string and resolves any embedded standard library `#USE`
/// directives (such as `#USE "aion/ui"`).
pub fn parse_program_with_stdlib(source: &str) -> Result<Program, Vec<Diagnostic>> {
    let prog = parse_program(source)?;
    resolve_program_includes(&prog, None)
}

/// Resolves `#USE` directives in an already-parsed [`Program`].
/// Embedded standard libraries (e.g. `"aion/ui"`) are always resolved; relative file
/// paths are resolved when `base_dir` is `Some(...)`.
pub fn resolve_program_includes(
    program: &Program,
    base_dir: Option<&std::path::Path>,
) -> Result<Program, Vec<Diagnostic>> {
    let mut visited_files: std::collections::HashSet<(std::path::PathBuf, Option<String>)> =
        std::collections::HashSet::new();
    let mut stack_files: std::collections::HashSet<(std::path::PathBuf, Option<String>)> =
        std::collections::HashSet::new();
    let mut visited_std = std::collections::HashSet::new();
    let mut merged = Vec::new();
    for node in &program.nodes {
        if let aion_ast::NodeKind::Use(u) = &node.kind {
            if u.deferred {
                merged.push(node.clone());
                if let Some(dir) = base_dir {
                    let child_path = dir.join(&u.path);
                    let mod_name = u.namespace.as_deref();
                    load_recursive_with_overlay(
                        &child_path,
                        None,
                        mod_name,
                        &std::collections::HashMap::new(),
                        &mut visited_files,
                        &mut stack_files,
                        &mut visited_std,
                        &mut merged,
                    )?;
                }
            } else if let Some(std_src) = resolve_std_lib(&u.path) {
                load_std_recursive(
                    &u.path,
                    std_src,
                    &mut visited_std,
                    &mut merged,
                )?;
            } else if let Some(dir) = base_dir {
                let child_path = dir.join(&u.path);
                load_recursive_with_overlay(
                    &child_path,
                    u.namespace.as_deref(),
                    None,
                    &std::collections::HashMap::new(),
                    &mut visited_files,
                    &mut stack_files,
                    &mut visited_std,
                    &mut merged,
                )?;
            } else {
                merged.push(node.clone());
            }
        } else {
            merged.push(node.clone());
        }
    }
    Ok(Program::new(merged))
}

/// Parses an `.aion` file on disk and recursively resolves `#USE "relative/path.aion"`,
/// `#USE_DEFERRED:<alias> "relative/path.aion" ...`, and embedded standard libraries
/// (`#USE "aion/ui"`) into a single flat-graph [`Program`], tagging deferred module nodes
/// with `FlatNode.module_id = Some(alias)` and rejecting missing files and cyclic includes.
pub fn parse_file_with_includes(entry_path: &std::path::Path) -> Result<Program, Vec<Diagnostic>> {
    parse_file_with_includes_overlay(entry_path, &std::collections::HashMap::new())
}

/// Same as [`parse_file_with_includes`], but substitutes in-memory source strings from `overlays`
/// (keyed by canonicalized file path) before falling back to disk reads.
/// Used for transactional multi-file `aion_patch` validation prior to writing to disk.
pub fn parse_file_with_includes_overlay(
    entry_path: &std::path::Path,
    overlays: &std::collections::HashMap<std::path::PathBuf, String>,
) -> Result<Program, Vec<Diagnostic>> {
    let mut visited: std::collections::HashSet<(std::path::PathBuf, Option<String>)> =
        std::collections::HashSet::new();
    let mut stack: std::collections::HashSet<(std::path::PathBuf, Option<String>)> =
        std::collections::HashSet::new();
    let mut visited_std = std::collections::HashSet::new();
    let mut merged = Vec::new();
    load_recursive_with_overlay(
        entry_path,
        None,
        None,
        overlays,
        &mut visited,
        &mut stack,
        &mut visited_std,
        &mut merged,
    )?;
    Ok(Program::new(merged))
}

fn load_std_recursive(
    lib_name: &str,
    src: &str,
    visited_std: &mut std::collections::HashSet<String>,
    out: &mut Vec<aion_ast::FlatNode>,
) -> Result<(), Vec<Diagnostic>> {
    if !visited_std.insert(lib_name.to_string()) {
        return Ok(());
    }
    let prog = parse_program(src)?;
    for mut node in prog.nodes {
        if let aion_ast::NodeKind::Use(u) = &node.kind {
            if let Some(nested_src) = resolve_std_lib(&u.path) {
                load_std_recursive(&u.path, nested_src, visited_std, out)?;
            }
        } else {
            node.source_file = Some(lib_name.to_string());
            out.push(node);
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn load_recursive_with_overlay(
    path: &std::path::Path,
    namespace: Option<&str>,
    module_id: Option<&str>,
    overlays: &std::collections::HashMap<std::path::PathBuf, String>,
    visited: &mut std::collections::HashSet<(std::path::PathBuf, Option<String>)>,
    stack: &mut std::collections::HashSet<(std::path::PathBuf, Option<String>)>,
    visited_std: &mut std::collections::HashSet<String>,
    out: &mut Vec<aion_ast::FlatNode>,
) -> Result<(), Vec<Diagnostic>> {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let key = (canonical.clone(), namespace.map(|s| s.to_string()));
    if !stack.insert(key.clone()) {
        return Err(vec![Diagnostic::error(
            "E_CIRCULAR_INCLUDE",
            Phase::Parser,
            format!("circular `#USE` include detected for `{}`", path.display()),
            Span::default(),
        )]);
    }
    if visited.contains(&key) {
        stack.remove(&key);
        return Ok(());
    }
    let src = if let Some(mem) = overlays.get(&canonical).or_else(|| overlays.get(path)) {
        mem.clone()
    } else {
        std::fs::read_to_string(path).map_err(|e| {
            vec![Diagnostic::error(
                "E_INCLUDE_NOT_FOUND",
                Phase::Parser,
                format!("failed to read included file `{}`: {e}", path.display()),
                Span::default(),
            )]
        })?
    };
    let source_label = path.to_string_lossy().replace('\\', "/");
    let prog = parse_program(&src)?;
    let base_dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));

    // Collect local non-#USE nodes separately so scoped `#USE:<ns>` can deterministically prefix
    // all declarations and internal references within this module without touching shared imports.
    let mut local_nodes: Vec<aion_ast::FlatNode> = Vec::new();
    for mut node in prog.nodes {
        if let aion_ast::NodeKind::Use(u) = &node.kind {
            if u.deferred {
                // Keep the `#USE_DEFERRED:<alias>` metadata node in the core program
                let mut decl_node = node.clone();
                decl_node.source_file = Some(source_label.clone());
                decl_node.module_id = module_id.map(|s| s.to_string());
                local_nodes.push(decl_node);

                let child_path = base_dir.join(&u.path);
                let deferred_mod = u.namespace.as_deref();
                load_recursive_with_overlay(
                    &child_path,
                    None,
                    deferred_mod,
                    overlays,
                    visited,
                    stack,
                    visited_std,
                    out,
                )?;
            } else if let Some(std_src) = resolve_std_lib(&u.path) {
                load_std_recursive(&u.path, std_src, visited_std, out)?;
            } else {
                let child_path = base_dir.join(&u.path);
                let child_ns: Option<String> = match (namespace, u.namespace.as_deref()) {
                    (Some(parent_ns), Some(sub_ns)) => Some(format!("{parent_ns}_{sub_ns}")),
                    (None, Some(sub_ns)) => Some(sub_ns.to_string()),
                    _ => None,
                };
                load_recursive_with_overlay(
                    &child_path,
                    child_ns.as_deref(),
                    module_id,
                    overlays,
                    visited,
                    stack,
                    visited_std,
                    out,
                )?;
            }
        } else {
            node.source_file = Some(source_label.clone());
            node.module_id = module_id.map(|s| s.to_string());
            local_nodes.push(node);
        }
    }

    if let Some(ns) = namespace {
        let mut local_prog = Program::new(local_nodes);
        let mut remap: std::collections::HashMap<aion_ast::NodeId, aion_ast::NodeId> =
            std::collections::HashMap::new();
        for n in &local_prog.nodes {
            if let Some(scoped) = aion_ast::scope_node_id(&n.id, ns) {
                remap.insert(n.id.clone(), scoped);
            }
        }
        aion_ast::rename_node_ids_in_program(&mut local_prog, &remap);
        out.extend(local_prog.nodes);
    } else {
        out.extend(local_nodes);
    }

    stack.remove(&key);
    visited.insert(key);
    Ok(())
}

/// Parses an AION source string and formats any syntax/lexical errors as a JSON [`DiagnosticReport`].
pub fn parse_to_json_report(source: &str) -> Result<Program, String> {
    parse_program(source).map_err(|diags| {
        let report = DiagnosticReport::from_diagnostics(diags);
        report
            .to_json_pretty()
            .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"{e}\"}}"))
    })
}

fn lex_err_to_diag(source: &str, err: Simple<char>) -> Diagnostic {
    let span = Span::from_range(source, err.span().start, err.span().end);
    let expected = format_expected(err.expected().map(|c| match c {
        Some(ch) => format!("'{ch}'"),
        None => "EOF".to_string(),
    }));
    let found = err
        .found()
        .map(|c| format!("'{c}'"))
        .unwrap_or_else(|| "EOF".to_string());
    let message = match err.reason() {
        SimpleReason::Custom(msg) => msg.clone(),
        _ => format!("unexpected character {found} during lexical analysis"),
    };
    let line_text = source.lines().nth(span.line.saturating_sub(1)).unwrap_or("");
    let unclosed_quote = count_unescaped_quotes(line_text) % 2 == 1;
    let fix_hint = if unclosed_quote {
        format!(
            "Unterminated string literal on line {}; close the opening `\"` quote.",
            span.line
        )
    } else {
        "Check token syntax, string quotes, or node prefix (#CFG, #EXT, #USE, #SRV, #MW, #M, #API, #FN, #JOB, #TASK, #S, #C, #ACT, #CMP, #N).".to_string()
    };
    let mut diag = Diagnostic::error("E_LEX", Phase::Lexer, message, span)
        .with_found(found)
        .with_fix_hint(fix_hint);
    if let Some(nid) = find_enclosing_node_id(source, err.span().start) {
        diag = diag.with_node_id(nid);
    }
    if let Some(exp) = expected {
        diag = diag.with_expected(exp);
    }
    diag
}

fn count_unescaped_quotes(line: &str) -> usize {
    let mut count = 0usize;
    let mut escaped = false;
    for ch in line.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            count += 1;
        }
    }
    count
}

fn is_valid_node_prefix(tag: &str) -> bool {
    matches!(tag, "#CFG" | "#EXT" | "#USE")
        || tag.starts_with("#SRV")
        || tag.starts_with("#MW")
        || tag.starts_with("#M")
        || tag.starts_with("#API")
        || tag.starts_with("#FN")
        || tag.starts_with("#JOB")
        || tag.starts_with("#TASK")
        || tag.starts_with("#S")
        || tag.starts_with("#C")
        || tag.starts_with("#ACT")
        || tag.starts_with("#CMP")
        || tag.starts_with("#N")
}

fn parse_err_to_diag(source: &str, err: Simple<Token>) -> Diagnostic {
    let span = Span::from_range(source, err.span().start, err.span().end);
    let enclosing = find_enclosing_node_id(source, err.span().start);
    let expected = format_expected(err.expected().map(|t| match t {
        Some(tok) => format!("`{tok}`"),
        None => "EOF".to_string(),
    }));
    let found = err
        .found()
        .map(|t| format!("`{t}`"))
        .unwrap_or_else(|| "EOF".to_string());

    let message = match err.reason() {
        SimpleReason::Custom(msg) => msg.clone(),
        SimpleReason::Unclosed { delimiter, .. } => {
            format!("unclosed delimiter `{delimiter}` before {found}")
        }
        SimpleReason::Unexpected => match &expected {
            Some(exp) => format!("unexpected token {found}, expected {exp}"),
            None => format!("unexpected token {found}"),
        },
    };

    let fix_hint = if let Some(Token::NodeTag(tag)) = err.found() {
        if !is_valid_node_prefix(tag) {
            format!(
                "Unknown node prefix `{tag}` near line {} col {}. Valid top-level prefixes: #CFG, #EXT, #USE, #SRV, #MW, #M, #API, #FN, #JOB, #TASK, #S, #C, #ACT, #CMP, #N.",
                span.line, span.col
            )
        } else {
            match &expected {
                Some(exp) => format!(
                    "Replace or insert token near line {} col {}: expected {exp}.",
                    span.line, span.col
                ),
                None => format!("Check syntax near line {} col {}.", span.line, span.col),
            }
        }
    } else if matches!(err.found(), Some(Token::Colon))
        && enclosing.as_deref().is_some_and(|id| id.starts_with("#N"))
        && source
            .get(..err.span().start.min(source.len()))
            .and_then(|p| p.lines().last())
            .is_some_and(|l| l.contains('{'))
    {
        format!(
            "AION forbids nested widget declarations inside `{{...}}` (line {} col {}). Reference child nodes by ID (`{{#N_child}}`) and declare `#N_child:...` as a separate top-level node.",
            span.line, span.col
        )
    } else if matches!(err.found(), Some(Token::Eq))
        && enclosing
            .as_deref()
            .is_some_and(|id| id.starts_with("#N") || id.starts_with("#SRV"))
    {
        format!(
            "UI and server properties use `key:value` (colon) instead of `key=value` near line {} col {}.",
            span.line, span.col
        )
    } else if let SimpleReason::Unclosed { delimiter, .. } = err.reason() {
        format!(
            "Close the matching `{delimiter}` before line {} col {}.",
            span.line, span.col
        )
    } else {
        match &expected {
            Some(exp) => format!(
                "Replace or insert token near line {} col {}: expected {exp}.",
                span.line, span.col
            ),
            None => format!("Check syntax near line {} col {}.", span.line, span.col),
        }
    };

    let mut diag = Diagnostic::error("E_SYNTAX", Phase::Parser, message, span)
        .with_found(found)
        .with_fix_hint(fix_hint);
    if let Some(nid) = enclosing {
        diag = diag.with_node_id(nid);
    }
    if let Some(exp) = expected {
        diag = diag.with_expected(exp);
    }
    diag
}

fn find_enclosing_node_id(source: &str, byte_offset: usize) -> Option<String> {
    let clamped = byte_offset.min(source.len());
    // Include the full current line so errors right at `#PREFIX` resolve to that node's ID.
    let line_end = source[clamped..]
        .find('\n')
        .map(|rel| clamped + rel)
        .unwrap_or(source.len());
    let prefix = &source[..line_end];
    for line in prefix.lines().rev() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') {
            let id: String = trimmed
                .chars()
                .take_while(|c| *c == '#' || c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if id.len() > 1 {
                return Some(id);
            }
        }
    }
    None
}

fn format_expected(iter: impl Iterator<Item = String>) -> Option<String> {
    let mut items: Vec<String> = Vec::new();
    for item in iter {
        if !items.contains(&item) {
            items.push(item);
        }
    }
    if items.is_empty() {
        None
    } else {
        Some(items.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aion_ast::{NodeId, NodeKind, UiBody};

    const EXAMPLE_SRC: &str = r#"
// Configuración y módulos externos (intercambiables sin tocar el lenguaje)
#CFG:ENV{MONGO_URI, FB_PROJ_ID}
#EXT:db = "aion/mongo@1.2"
#EXT:auth = "aion/firebase-auth@2.0"

// Servidor HTTP genérico con soporte nativo Protobuf
#SRV0:HTTP[port:8080, proto:on]

// Middleware genérico (agnóstico al proveedor)
#MW0:PIPE(ctx) {
  let tok = ctx.hdr("Authorization")
  let usr = auth.verify(tok, CFG.FB_PROJ_ID) ? ERR(401, "invalid_token")
  ctx.set("uid", usr.uid) -> NEXT
}

// Modelo de contrato único (Backend + Protobuf + Frontend)
#M0:User{id:str, uid:str, pts:i32}

// Endpoint REST/Protobuf usando el servidor genérico y el driver externo
#API0:#SRV0.POST["/v1/pts", #MW0] IN{delta:i32} OUT{#M0} {
  db.connect(CFG.MONGO_URI)
  db.upd("users", {uid:ctx.get("uid")}, {$inc:{pts:in.delta}}) -> RET
}

// Frontend Multiplataforma (Web/Android/iOS)
#S0:i32=0
#N0:ROOT[0,0,100%,100%,#F8FAFC]{#N1}
#N1:FLEX[v,c,c,16]{#N2,#N3}
#N2:TXT[24,700,#0F172A]{"Puntos: {#S0}"}
#N3:BTN[160,48,8,#2563EB]{#N4} @tap->CALL(#API0,{delta:10})=>#S0=res.pts @err->TOAST("Error")
#N4:TXT[16,600,#FFFFFF]{"Sumar +10"}
"#;

    #[test]
    fn parses_architecture_example() {
        let prog = parse_program(EXAMPLE_SRC).expect("should parse architecture example");
        assert_eq!(prog.nodes.len(), 13);
        assert!(prog.get(&NodeId::new("#CFG")).is_some());
        assert!(prog.get(&NodeId::new("#EXT:db")).is_some());
        assert!(prog.get(&NodeId::new("#EXT:auth")).is_some());
        assert!(prog.get(&NodeId::new("#SRV0")).is_some());
        assert!(prog.get(&NodeId::new("#MW0")).is_some());
        assert!(prog.get(&NodeId::new("#M0")).is_some());
        assert!(prog.get(&NodeId::new("#API0")).is_some());
        assert!(prog.get(&NodeId::new("#S0")).is_some());

        let n2 = prog.get(&NodeId::new("#N2")).unwrap();
        match &n2.kind {
            NodeKind::Ui(ui) => match &ui.body {
                UiBody::Text { interpolations, .. } => {
                    assert_eq!(interpolations, &vec![NodeId::new("#S0")]);
                }
                other => panic!("unexpected body for #N2: {other:?}"),
            },
            other => panic!("unexpected kind for #N2: {other:?}"),
        }
    }

    #[test]
    fn emits_structured_json_errors_on_syntax_failure() {
        let bad = r#"#S0:i32 = "#;
        let json_str = parse_to_json_report(bad).unwrap_err();
        let val: serde_json::Value = serde_json::from_str(&json_str).unwrap();
        assert_eq!(val["ok"], false);
        assert!(val["error_count"].as_u64().unwrap() >= 1);
        assert_eq!(val["diagnostics"][0]["code"], "E_SYNTAX");
        assert_eq!(val["diagnostics"][0]["phase"], "parser");
        assert!(val["diagnostics"][0]["fix_hint"].as_str().is_some());
    }

    #[test]
    fn parses_cmp_default_params_and_roundtrips() {
        let src = r#"
#CMP_CustomBtn(label:str, bg:str = #2563EB, w:i32 = 160) {
  #N_b:BTN[w:w, h:44, r:8, bg:bg]{#N_t}
  #N_t:TXT[size:14, weight:600, color:#FFFFFF]{"{label}"}
}
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_ok}
#N_ok:CustomBtn[label:"Guardar"]
"#;
        let prog = parse_program(src).expect("should parse #CMP with defaults");
        let formatted = aion_ast::format_program(&prog);
        assert!(formatted.contains("bg:str = #2563EB"), "got:\n{formatted}");
        assert!(formatted.contains("w:i32 = 160"), "got:\n{formatted}");
        let reparsed = parse_program(&formatted).expect("formatted output should reparse");
        let expanded = aion_ast::expand_components(&reparsed).expect("should expand with defaults");
        assert!(expanded.get(&NodeId::new("#N_ok")).is_some());
    }

    #[test]
    fn resolves_embedded_aion_ui_and_matches_spec_parity() {
        let ui_prog = parse_program(crate::stdlib::UI_AION).expect("stdlib/ui.aion must parse");
        let mut defined_names: Vec<String> = ui_prog
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                NodeKind::Component(c) => Some(
                    c.name
                        .strip_prefix("CMP_")
                        .unwrap_or(&c.name)
                        .to_string(),
                ),
                _ => None,
            })
            .collect();
        defined_names.sort();

        let mut spec_names: Vec<String> = aion_ast::spec::STD_UI_COMPONENTS
            .iter()
            .map(|c| c.name.to_string())
            .collect();
        spec_names.sort();
        assert_eq!(
            defined_names, spec_names,
            "stdlib/ui.aion components must match aion_spec STD_UI_COMPONENTS 1:1"
        );

        // Deduplicated inline resolution via parse_program_with_stdlib
        let app_src = r#"
#USE "aion/ui"
#USE "aion/ui"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:UiBtn[label:"Hola"]
"#;
        let resolved = parse_program_with_stdlib(app_src).expect("should resolve aion/ui");
        let cmp_count = resolved
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Component(_)))
            .count();
        assert_eq!(cmp_count, defined_names.len());
    }

    #[test]
    fn syntax_errors_include_enclosing_node_id_and_colon_hint() {
        let src = r#"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_card}
#N_card:FLEX[dir=col, gap:12]{}
"#;
        let diags = parse_program(src).expect_err("dir=col should fail syntax");
        assert!(!diags.is_empty());
        assert_eq!(diags[0].code, "E_SYNTAX");
        assert_eq!(diags[0].node_id.as_deref(), Some("#N_card"));
        assert!(
            diags[0]
                .fix_hint
                .as_deref()
                .unwrap_or("")
                .contains("key:value"),
            "expected key:value hint, got: {:?}",
            diags[0].fix_hint
        );
    }

    #[test]
    fn recovers_across_multiple_malformed_top_level_nodes_with_targeted_hints() {
        let src = r#"
#N_ok:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_card}
#N_card:FLEX[dir=col, gap:12]{}
#BTN_bad:BTN[w:100, h:40]{}
#N_nested:FLEX[dir:col]{#N_child:TXT[size:14]{"Hi"}}
"#;
        let diags = parse_program(src).expect_err("expected 3 syntax errors");
        assert!(
            diags.len() >= 3,
            "expected multi-node recovery to report all 3 broken nodes, got: {diags:#?}"
        );
        let ids: Vec<Option<&str>> = diags.iter().map(|d| d.node_id.as_deref()).collect();
        assert!(ids.contains(&Some("#N_card")), "missing #N_card in {ids:?}");
        assert!(ids.contains(&Some("#BTN_bad")), "missing #BTN_bad in {ids:?}");
        assert!(ids.contains(&Some("#N_nested")), "missing #N_nested in {ids:?}");

        let bad_prefix = diags
            .iter()
            .find(|d| d.node_id.as_deref() == Some("#BTN_bad"))
            .unwrap();
        assert!(
            bad_prefix
                .fix_hint
                .as_deref()
                .unwrap_or("")
                .contains("Unknown node prefix"),
            "got: {:?}",
            bad_prefix.fix_hint
        );

        let nested = diags
            .iter()
            .find(|d| d.node_id.as_deref() == Some("#N_nested"))
            .unwrap();
        assert!(
            nested
                .fix_hint
                .as_deref()
                .unwrap_or("")
                .contains("forbids nested widget"),
            "got: {:?}",
            nested.fix_hint
        );

        // Unterminated string literal gives a clear lexer hint
        let unclosed_str = "#N_txt:TXT[size:14]{\"hello";
        let lex_diags = parse_program(unclosed_str).expect_err("unclosed string must fail");
        assert_eq!(lex_diags[0].code, "E_LEX");
        assert_eq!(lex_diags[0].node_id.as_deref(), Some("#N_txt"));
        assert!(
            lex_diags[0]
                .fix_hint
                .as_deref()
                .unwrap_or("")
                .contains("Unterminated string literal"),
            "got: {:?}",
            lex_diags[0].fix_hint
        );
    }

    #[test]
    fn resolves_scoped_deferred_and_overlay_includes_and_rejects_missing_or_cycles() {
        let base = std::env::temp_dir().join(format!(
            "aion_parser_inc_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&base).unwrap();

        let child_path = base.join("child.aion");
        let lazy_path = base.join("lazy.aion");
        let main_path = base.join("main.aion");

        std::fs::write(
            &child_path,
            "#S_val:i32=1\n#N_box:TXT[size:14, weight:400, color:#0F172A]{\"{#S_val}\"}\n",
        )
        .unwrap();
        std::fs::write(
            &lazy_path,
            "#S_lazy:str=\"ok\"\n#N_lazy:TXT[size:14, weight:400, color:#0F172A]{\"{#S_lazy}\"}\n",
        )
        .unwrap();
        std::fs::write(
            &main_path,
            "#USE:sub \"child.aion\"\n#USE_DEFERRED:sales \"lazy.aion\" entry:#N_lazy\n#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_sub_box}\n",
        )
        .unwrap();

        // 1. Scoped #USE:sub prefixes IDs & internal interpolations; #USE_DEFERRED tags module_id.
        let prog = parse_file_with_includes(&main_path).expect("should resolve multi-file includes");
        assert!(prog.get(&NodeId::new("#S_sub_val")).is_some());
        let sub_box = prog.get(&NodeId::new("#N_sub_box")).expect("scoped #N_sub_box");
        match &sub_box.kind {
            NodeKind::Ui(ui) => match &ui.body {
                UiBody::Text { interpolations, .. } => {
                    assert_eq!(interpolations, &vec![NodeId::new("#S_sub_val")]);
                }
                other => panic!("unexpected body for #N_sub_box: {other:?}"),
            },
            other => panic!("unexpected kind for #N_sub_box: {other:?}"),
        }
        let lazy_sig = prog.get(&NodeId::new("#S_lazy")).expect("deferred #S_lazy");
        assert_eq!(lazy_sig.module_id.as_deref(), Some("sales"));
        let lazy_ui = prog.get(&NodeId::new("#N_lazy")).expect("deferred #N_lazy");
        assert_eq!(lazy_ui.module_id.as_deref(), Some("sales"));

        // 2. In-memory overlay supersedes disk content without writing to disk.
        let canonical_child = std::fs::canonicalize(&child_path).unwrap();
        let mut overlays = std::collections::HashMap::new();
        overlays.insert(
            canonical_child,
            "#S_val:i32=99\n#N_box:TXT[size:14, weight:400, color:#0F172A]{\"{#S_val}\"}\n"
                .to_string(),
        );
        let overlaid =
            parse_file_with_includes_overlay(&main_path, &overlays).expect("overlay parse");
        match &overlaid.get(&NodeId::new("#S_sub_val")).unwrap().kind {
            NodeKind::Signal(sig) => assert_eq!(sig.init.kind, aion_ast::ExprKind::Int(99)),
            other => panic!("unexpected kind: {other:?}"),
        }

        // 3. Missing include emits E_INCLUDE_NOT_FOUND.
        let missing_path = base.join("missing_entry.aion");
        std::fs::write(&missing_path, "#USE \"does_not_exist.aion\"\n").unwrap();
        let missing_errs = parse_file_with_includes(&missing_path).expect_err("must fail missing");
        assert_eq!(missing_errs[0].code, "E_INCLUDE_NOT_FOUND");

        // 4. Cyclic include emits E_CIRCULAR_INCLUDE.
        let cyc_a = base.join("cyc_a.aion");
        let cyc_b = base.join("cyc_b.aion");
        std::fs::write(&cyc_a, "#USE \"cyc_b.aion\"\n").unwrap();
        std::fs::write(&cyc_b, "#USE \"cyc_a.aion\"\n").unwrap();
        let cyc_errs = parse_file_with_includes(&cyc_a).expect_err("must fail cycle");
        assert_eq!(cyc_errs[0].code, "E_CIRCULAR_INCLUDE");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parses_modern_test_prop_provide_jobs_tasks_opt_and_all_stdlibs() {
        let src = r#"
#S_opt:opt<str>=null
#S_secret:str="" @persist @sensitive
#C_safe:str = #S_opt ?? "fallback"

#JOB_sync:CRON[schedule:"0 * * * *", overlap:skip] {
  let x = 1
}
#JOB_tick:EVERY[interval:"5m"] {
  let y = 2
}
#JOB_ctrl:RT[hz:100, deadline_us:5000] {
  let z = 3
}
#TASK_run:CLI[flag:"--sync", desc:"Manual sync"] {
  let ok = true
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#FFFFFF]{#N_btn}
#N_btn:BTN[w:120, h:40, r:8, bg:#2563EB]{} @key<Ctrl+S>->TOAST("Saved")

#TEST_prop:PROP[cases:16, seed:7] {
  forall x:i32[min:0, max:10]
  provide clock "2026-01-01T00:00:00Z"
  provide env "MODE" => "test"
  provide fs "/tmp/a.txt" => "hi"
  provide ext_once "db.get" => {ok:true}
  assert x >= 0
}
"#;
        let prog = parse_program(src).expect("should parse modern AION constructs");

        match &prog.get(&NodeId::new("#S_opt")).unwrap().kind {
            NodeKind::Signal(s) => {
                assert_eq!(s.ty, aion_ast::AionType::Opt(Box::new(aion_ast::AionType::Str)));
            }
            other => panic!("unexpected #S_opt: {other:?}"),
        }
        match &prog.get(&NodeId::new("#S_secret")).unwrap().kind {
            NodeKind::Signal(s) => {
                assert!(s.persist && s.sensitive);
            }
            other => panic!("unexpected #S_secret: {other:?}"),
        }
        match &prog.get(&NodeId::new("#C_safe")).unwrap().kind {
            NodeKind::Computed(c) => {
                assert!(matches!(
                    c.expr.kind,
                    aion_ast::ExprKind::Binary {
                        op: aion_ast::BinaryOp::Coalesce,
                        ..
                    }
                ));
            }
            other => panic!("unexpected #C_safe: {other:?}"),
        }
        assert!(matches!(
            prog.get(&NodeId::new("#JOB_ctrl")).unwrap().kind,
            NodeKind::Job(ref j) if j.kind == "RT"
        ));
        assert!(matches!(
            prog.get(&NodeId::new("#TASK_run")).unwrap().kind,
            NodeKind::Task(ref t) if t.kind == "CLI"
        ));
        match &prog.get(&NodeId::new("#N_btn")).unwrap().kind {
            NodeKind::Ui(u) => {
                assert_eq!(u.events.len(), 1);
                assert_eq!(u.events[0].event, "key:Ctrl+S");
            }
            other => panic!("unexpected #N_btn: {other:?}"),
        }
        match &prog.get(&NodeId::new("#TEST_prop")).unwrap().kind {
            NodeKind::Test(t) => {
                assert_eq!(t.kind, "PROP");
                assert_eq!(t.props.len(), 2);
                assert_eq!(t.steps.len(), 6);
                assert!(matches!(t.steps[0], aion_ast::TestStmt::Forall { .. }));
                assert!(matches!(t.steps[1], aion_ast::TestStmt::ProvideClock { .. }));
                assert!(matches!(t.steps[2], aion_ast::TestStmt::ProvideEnv { .. }));
                assert!(matches!(t.steps[3], aion_ast::TestStmt::ProvideFs { .. }));
                assert!(matches!(
                    t.steps[4],
                    aion_ast::TestStmt::MockExt { once: true, .. }
                ));
                assert!(matches!(t.steps[5], aion_ast::TestStmt::Assert { .. }));
            }
            other => panic!("unexpected #TEST_prop: {other:?}"),
        }

        // Every embedded standard library must resolve and parse cleanly.
        for name in std_lib_names() {
            let std_src = resolve_std_lib(name).expect("embedded stdlib must exist");
            let std_prog = parse_program(std_src)
                .unwrap_or_else(|e| panic!("embedded stdlib `{name}` failed to parse: {e:#?}"));
            assert!(
                !std_prog.nodes.is_empty(),
                "embedded stdlib `{name}` should declare nodes"
            );
        }
    }
}
