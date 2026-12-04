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
pub fn parse_program(source: &str) -> Result<Program, Vec<Diagnostic>> {
    let tokens = lexer()
        .parse(source)
        .map_err(|errs| errs.into_iter().map(|e| lex_err_to_diag(source, e)).collect::<Vec<_>>())?;

    let len = source.len();
    let stream = Stream::from_iter(len..len, tokens.into_iter());
    program_parser(source)
        .parse(stream)
        .map_err(|errs| errs.into_iter().map(|e| parse_err_to_diag(source, e)).collect())
}

/// Parses an inline AION source string and resolves any embedded standard library `#USE`
/// directives (such as `#USE "aion/material"`).
pub fn parse_program_with_stdlib(source: &str) -> Result<Program, Vec<Diagnostic>> {
    let prog = parse_program(source)?;
    resolve_program_includes(&prog, None)
}

/// Resolves `#USE` directives in an already-parsed [`Program`].
/// Embedded standard libraries (e.g. `"aion/material"`) are always resolved; relative file
/// paths are resolved when `base_dir` is `Some(...)`.
pub fn resolve_program_includes(
    program: &Program,
    base_dir: Option<&std::path::Path>,
) -> Result<Program, Vec<Diagnostic>> {
    let mut visited_files = std::collections::HashSet::new();
    let mut stack_files = std::collections::HashSet::new();
    let mut visited_std = std::collections::HashSet::new();
    let mut merged = Vec::new();
    for node in &program.nodes {
        if let aion_ast::NodeKind::Use(u) = &node.kind {
            if let Some(std_src) = resolve_std_lib(&u.path) {
                load_std_recursive(
                    &u.path,
                    std_src,
                    &mut visited_std,
                    &mut merged,
                )?;
            } else if let Some(dir) = base_dir {
                let child_path = dir.join(&u.path);
                load_recursive(
                    &child_path,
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

/// Parses an `.aion` file on disk and recursively resolves `#USE "relative/path.aion"`
/// and embedded standard libraries (`#USE "aion/material"`) into a single flat-graph [`Program`],
/// rejecting missing files and cyclic includes.
pub fn parse_file_with_includes(entry_path: &std::path::Path) -> Result<Program, Vec<Diagnostic>> {
    let mut visited = std::collections::HashSet::new();
    let mut stack = std::collections::HashSet::new();
    let mut visited_std = std::collections::HashSet::new();
    let mut merged = Vec::new();
    load_recursive(entry_path, &mut visited, &mut stack, &mut visited_std, &mut merged)?;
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
    for node in prog.nodes {
        if let aion_ast::NodeKind::Use(u) = &node.kind {
            if let Some(nested_src) = resolve_std_lib(&u.path) {
                load_std_recursive(&u.path, nested_src, visited_std, out)?;
            }
        } else {
            out.push(node);
        }
    }
    Ok(())
}

fn load_recursive(
    path: &std::path::Path,
    visited: &mut std::collections::HashSet<std::path::PathBuf>,
    stack: &mut std::collections::HashSet<std::path::PathBuf>,
    visited_std: &mut std::collections::HashSet<String>,
    out: &mut Vec<aion_ast::FlatNode>,
) -> Result<(), Vec<Diagnostic>> {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !stack.insert(canonical.clone()) {
        return Err(vec![Diagnostic::error(
            "E_CIRCULAR_INCLUDE",
            Phase::Parser,
            format!("circular `#USE` include detected for `{}`", path.display()),
            Span::default(),
        )]);
    }
    if visited.contains(&canonical) {
        stack.remove(&canonical);
        return Ok(());
    }
    let src = std::fs::read_to_string(path).map_err(|e| {
        vec![Diagnostic::error(
            "E_INCLUDE_NOT_FOUND",
            Phase::Parser,
            format!("failed to read included file `{}`: {e}", path.display()),
            Span::default(),
        )]
    })?;
    let prog = parse_program(&src)?;
    let base_dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    for node in prog.nodes {
        if let aion_ast::NodeKind::Use(u) = &node.kind {
            if let Some(std_src) = resolve_std_lib(&u.path) {
                load_std_recursive(&u.path, std_src, visited_std, out)?;
            } else {
                let child_path = base_dir.join(&u.path);
                load_recursive(&child_path, visited, stack, visited_std, out)?;
            }
        } else {
            out.push(node);
        }
    }
    stack.remove(&canonical);
    visited.insert(canonical);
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
    let mut diag = Diagnostic::error("E_LEX", Phase::Lexer, message, span)
        .with_found(found)
        .with_fix_hint("Check token syntax, string quotes, or node prefix (#CFG, #EXT, #SRV, #MW, #M, #API, #S, #N).");
    if let Some(exp) = expected {
        diag = diag.with_expected(exp);
    }
    diag
}

fn parse_err_to_diag(source: &str, err: Simple<Token>) -> Diagnostic {
    let span = Span::from_range(source, err.span().start, err.span().end);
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

    let fix_hint = match &expected {
        Some(exp) => format!("Replace or insert token near line {} col {}: expected {exp}.", span.line, span.col),
        None => format!("Check syntax near line {} col {}.", span.line, span.col),
    };

    let mut diag = Diagnostic::error("E_SYNTAX", Phase::Parser, message, span)
        .with_found(found)
        .with_fix_hint(fix_hint);
    if let Some(exp) = expected {
        diag = diag.with_expected(exp);
    }
    diag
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
    fn resolves_embedded_aion_material_and_matches_spec_parity() {
        let material_prog =
            parse_program(crate::stdlib::MATERIAL_AION).expect("stdlib/material.aion must parse");
        let mut defined_names: Vec<String> = material_prog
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

        let mut spec_names: Vec<String> = aion_ast::spec::STD_MATERIAL_COMPONENTS
            .iter()
            .map(|c| c.name.to_string())
            .collect();
        spec_names.sort();
        assert_eq!(
            defined_names, spec_names,
            "stdlib/material.aion components must match aion_spec STD_MATERIAL_COMPONENTS 1:1"
        );

        // Deduplicated inline resolution via parse_program_with_stdlib
        let app_src = r#"
#USE "aion/material"
#USE "aion/material"
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:MatBtn[label:"Hola"]
"#;
        let resolved = parse_program_with_stdlib(app_src).expect("should resolve aion/material");
        let cmp_count = resolved
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Component(_)))
            .count();
        assert_eq!(cmp_count, defined_names.len());
    }
}
