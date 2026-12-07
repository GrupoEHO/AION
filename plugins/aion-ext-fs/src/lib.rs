use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use aion_ext::{ExtManifest, ExtPlugin, ExtRuntimeError, ExtValue};

const MANIFEST_JSON: &str = include_str!("../../../manifests/aion-fs-1.0.0.json");

/// `ExtPlugin` implementation for `aion/fs@1.0.0` (text files, log append, RFC 4180 CSV).
pub struct FsPlugin {
    manifest: ExtManifest,
}

impl FsPlugin {
    pub fn new() -> Self {
        let manifest =
            ExtManifest::from_json_str(MANIFEST_JSON).expect("embedded fs manifest is valid");
        Self { manifest }
    }

    fn sanitize_path(raw: &str) -> Result<PathBuf, String> {
        if raw.is_empty() || raw.contains('\0') {
            return Err("path_traversal".to_string());
        }
        let p = Path::new(raw);
        for comp in p.components() {
            if matches!(comp, Component::ParentDir) {
                return Err("path_traversal".to_string());
            }
        }
        if let Ok(root_str) = std::env::var("AION_FS_ROOT") {
            let root_trim = root_str.trim();
            if !root_trim.is_empty() {
                if p.is_absolute() {
                    return Err("path_traversal".to_string());
                }
                let root = PathBuf::from(root_trim);
                let canon_root = fs::canonicalize(&root).unwrap_or(root.clone());
                let joined = root.join(p);
                let check_target = if joined.exists() {
                    fs::canonicalize(&joined).map_err(|_| "path_traversal".to_string())?
                } else if let Some(parent) = joined.parent() {
                    let canon_parent = if parent.exists() {
                        fs::canonicalize(parent).map_err(|_| "path_traversal".to_string())?
                    } else {
                        canon_root.clone()
                    };
                    canon_parent.join(joined.file_name().unwrap_or_default())
                } else {
                    joined.clone()
                };
                if !check_target.starts_with(&canon_root) {
                    return Err("path_traversal".to_string());
                }
                return Ok(joined);
            }
        }
        // Even without AION_FS_ROOT, ensure relative paths cannot escape cwd via symlinks.
        if !p.is_absolute() {
            if let Ok(cwd) = std::env::current_dir() {
                if let Ok(canon_cwd) = fs::canonicalize(&cwd) {
                    let joined = cwd.join(p);
                    if joined.exists() {
                        if let Ok(canon_target) = fs::canonicalize(&joined) {
                            if !canon_target.starts_with(&canon_cwd) {
                                return Err("path_traversal".to_string());
                            }
                        }
                    }
                }
            }
        }
        Ok(p.to_path_buf())
    }
}

impl Default for FsPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl ExtPlugin for FsPlugin {
    fn manifest(&self) -> &ExtManifest {
        &self.manifest
    }

    fn invoke(&self, fn_name: &str, args: Vec<ExtValue>) -> Result<ExtValue, ExtRuntimeError> {
        let err = |msg: String| ExtRuntimeError::InvocationFailed {
            module_id: self.manifest.id.clone(),
            fn_name: fn_name.to_string(),
            message: msg,
        };

        match fn_name {
            "read_text" => {
                let raw = arg_str(&args, 0).map_err(err)?;
                let path = Self::sanitize_path(&raw).map_err(err)?;
                if !path.exists() {
                    return Err(err("not_found".to_string()));
                }
                let text = fs::read_to_string(&path).map_err(|e| err(format!("io_error: {e}")))?;
                Ok(ExtValue::Str(text))
            }
            "write_text" => {
                let raw = arg_str(&args, 0).map_err(err)?;
                let content = arg_str(&args, 1).map_err(err)?;
                let path = Self::sanitize_path(&raw).map_err(err)?;
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent).map_err(|e| err(format!("io_error: {e}")))?;
                    }
                }
                fs::write(&path, content).map_err(|e| err(format!("io_error: {e}")))?;
                Ok(ExtValue::Void)
            }
            "append_line" => {
                let raw = arg_str(&args, 0).map_err(err)?;
                let line = arg_str(&args, 1).map_err(err)?;
                let path = Self::sanitize_path(&raw).map_err(err)?;
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent).map_err(|e| err(format!("io_error: {e}")))?;
                    }
                }
                let mut file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .map_err(|e| err(format!("io_error: {e}")))?;
                writeln!(file, "{line}").map_err(|e| err(format!("io_error: {e}")))?;
                Ok(ExtValue::Void)
            }
            "read_csv" => {
                let raw = arg_str(&args, 0).map_err(err)?;
                let path = Self::sanitize_path(&raw).map_err(err)?;
                if !path.exists() {
                    return Err(err("not_found".to_string()));
                }
                let text = fs::read_to_string(&path).map_err(|e| err(format!("io_error: {e}")))?;
                let rows = parse_csv(&text);
                if rows.is_empty() {
                    return Ok(ExtValue::List(vec![]));
                }
                let headers = &rows[0];
                let mut out = Vec::with_capacity(rows.len().saturating_sub(1));
                for row in rows.iter().skip(1) {
                    if row.len() == 1 && row[0].is_empty() {
                        continue;
                    }
                    let mut map = BTreeMap::new();
                    for (idx, h) in headers.iter().enumerate() {
                        let val = row.get(idx).cloned().unwrap_or_default();
                        map.insert(h.clone(), ExtValue::Str(val));
                    }
                    out.push(ExtValue::Map(map));
                }
                Ok(ExtValue::List(out))
            }
            "write_csv" => {
                let raw = arg_str(&args, 0).map_err(err)?;
                let path = Self::sanitize_path(&raw).map_err(err)?;
                let headers: Vec<String> = match args.get(1) {
                    Some(ExtValue::List(items)) => items.iter().map(ext_to_string).collect(),
                    _ => return Err(err("invalid_csv: headers must be list<str>".to_string())),
                };
                let rows: Vec<ExtValue> = match args.get(2) {
                    Some(ExtValue::List(items)) => items.clone(),
                    _ => return Err(err("invalid_csv: rows must be list<any>".to_string())),
                };
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent).map_err(|e| err(format!("io_error: {e}")))?;
                    }
                }
                let mut buf = String::new();
                buf.push_str(&format_csv_row(&headers));
                buf.push('\n');
                let mut written = 0i32;
                for row in &rows {
                    let ExtValue::Map(map) = row else {
                        return Err(err("invalid_csv: each row must be a map".to_string()));
                    };
                    let cells: Vec<String> = headers
                        .iter()
                        .map(|h| map.get(h).map(ext_to_string).unwrap_or_default())
                        .collect();
                    buf.push_str(&format_csv_row(&cells));
                    buf.push('\n');
                    written += 1;
                }
                fs::write(&path, buf).map_err(|e| err(format!("io_error: {e}")))?;
                Ok(ExtValue::I32(written))
            }
            "exists" => {
                let raw = arg_str(&args, 0).map_err(err)?;
                let path = Self::sanitize_path(&raw).map_err(err)?;
                Ok(ExtValue::Bool(path.exists()))
            }
            other => Err(err(format!("unknown function `{other}`"))),
        }
    }
}

fn arg_str(args: &[ExtValue], idx: usize) -> Result<String, String> {
    match args.get(idx) {
        Some(ExtValue::Str(s)) => Ok(s.clone()),
        _ => Err(format!("missing string argument at index {idx}")),
    }
}

fn ext_to_string(v: &ExtValue) -> String {
    match v {
        ExtValue::Str(s) => s.clone(),
        ExtValue::I32(n) => n.to_string(),
        ExtValue::F64(f) => f.to_string(),
        ExtValue::Bool(b) => b.to_string(),
        ExtValue::Ts(t) => t.to_string(),
        ExtValue::Void => String::new(),
        other => format!("{other:?}"),
    }
}

fn format_csv_row(cells: &[String]) -> String {
    cells
        .iter()
        .map(|cell| {
            if cell.contains(',') || cell.contains('"') || cell.contains('\n') || cell.contains('\r')
            {
                format!("\"{}\"", cell.replace('"', "\"\""))
            } else {
                cell.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn parse_csv(input: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut current_row = Vec::new();
    let mut current_cell = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    current_cell.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                current_cell.push(c);
            }
        } else {
            match c {
                '"' => in_quotes = true,
                ',' => {
                    current_row.push(std::mem::take(&mut current_cell));
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    current_row.push(std::mem::take(&mut current_cell));
                    rows.push(std::mem::take(&mut current_row));
                }
                '\n' => {
                    current_row.push(std::mem::take(&mut current_cell));
                    rows.push(std::mem::take(&mut current_row));
                }
                other => current_cell.push(other),
            }
        }
    }

    if !current_cell.is_empty() || !current_row.is_empty() {
        current_row.push(current_cell);
        rows.push(current_row);
    }

    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fs_text_append_csv_and_traversal_block() {
        let plugin = FsPlugin::new();
        let dir = std::env::temp_dir().join(format!("aion_fs_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let log_path = dir.join("cron_last_run.log").to_string_lossy().to_string();
        plugin
            .invoke(
                "append_line",
                vec![
                    ExtValue::Str(log_path.clone()),
                    ExtValue::Str("2026-11-30 OK".into()),
                ],
            )
            .unwrap();
        plugin
            .invoke(
                "append_line",
                vec![
                    ExtValue::Str(log_path.clone()),
                    ExtValue::Str("2026-12-01 OK".into()),
                ],
            )
            .unwrap();
        let txt = plugin
            .invoke("read_text", vec![ExtValue::Str(log_path)])
            .unwrap();
        let ExtValue::Str(content) = txt else {
            panic!("expected str");
        };
        assert!(content.contains("2026-11-30 OK"));
        assert!(content.contains("2026-12-01 OK"));

        let csv_path = dir.join("products.csv").to_string_lossy().to_string();
        let mut r1 = BTreeMap::new();
        r1.insert("sku".to_string(), ExtValue::Str("A-1".into()));
        r1.insert("name".to_string(), ExtValue::Str("Camara, HD".into()));
        let written = plugin
            .invoke(
                "write_csv",
                vec![
                    ExtValue::Str(csv_path.clone()),
                    ExtValue::List(vec![
                        ExtValue::Str("sku".into()),
                        ExtValue::Str("name".into()),
                    ]),
                    ExtValue::List(vec![ExtValue::Map(r1)]),
                ],
            )
            .unwrap();
        assert_eq!(written, ExtValue::I32(1));

        let read_back = plugin
            .invoke("read_csv", vec![ExtValue::Str(csv_path)])
            .unwrap();
        let ExtValue::List(rows) = read_back else {
            panic!("expected list");
        };
        assert_eq!(rows.len(), 1);
        let ExtValue::Map(first) = &rows[0] else {
            panic!("expected map");
        };
        assert_eq!(first.get("name"), Some(&ExtValue::Str("Camara, HD".into())));

        // Path traversal and null bytes must be rejected
        let bad = plugin.invoke("read_text", vec![ExtValue::Str("../secret.txt".into())]);
        assert!(bad.is_err());
        let bad_nul = plugin.invoke("read_text", vec![ExtValue::Str("foo\0bar.txt".into())]);
        assert!(bad_nul.is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
