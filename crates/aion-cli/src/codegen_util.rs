//! Shared code-generation utilities used across Web, Android, iOS, Server, RT, and ESP32 backends.

use std::fs;
use std::path::Path;

use aion_ast::{NodeKind, Program, PropValue};

/// Extracts the configured `#SRV` port from an AION program, if any.
pub fn extract_srv_port(program: &Program) -> Option<u16> {
    for node in &program.nodes {
        if let NodeKind::Srv(srv) = &node.kind {
            for prop in &srv.props {
                if prop.key == "port" {
                    if let PropValue::Int(p) = prop.value {
                        return u16::try_from(p).ok();
                    }
                }
            }
        }
    }
    None
}

/// Sanitizes an arbitrary AION identifier into a valid C99 identifier.
pub fn sanitize_c_ident(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || out.chars().next().unwrap().is_ascii_digit() {
        format!("aion_{out}")
    } else {
        out
    }
}

/// Escapes special XML characters for Android manifests, Info.plist, and Xcode schemes.
pub fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Recursively copies a directory tree from `src` to `dst`.
pub fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("failed to create {}: {e}", dst.display()))?;
    let entries = fs::read_dir(src).map_err(|e| format!("failed to read {}: {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("dir entry error: {e}"))?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else {
            fs::copy(&path, &target).map_err(|e| {
                format!(
                    "failed to copy {} -> {}: {e}",
                    path.display(),
                    target.display()
                )
            })?;
        }
    }
    Ok(())
}
