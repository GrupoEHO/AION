pub(super) fn generate_desktop_ipc_module(
    has_desktop_ext: bool,
    has_fs_ext: bool,
    has_sqlite_ext: bool,
    has_pdf_ext: bool,
    has_offline_ext: bool,
) -> String {
    let mut src = String::with_capacity(12288);
    src.push_str(
        r#"#![allow(warnings)]

use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};
use tao::dpi::LogicalSize;
use tao::event_loop::{ControlFlow, EventLoopProxy};
use tao::window::{Fullscreen, Window};

pub enum DesktopCmd {
    OpenFile { title: String, extensions: String },
    OpenFiles { title: String, extensions: String },
    SaveFile { title: String, default_name: String, extensions: String },
    PickDir { title: String },
    Confirm { title: String, message: String },
    Alert { title: String, message: String },
    SetTitle { title: String },
    SetSize { width: i32, height: i32 },
    Minimize,
    Maximize { enabled: Option<bool> },
    SetFullscreen { enabled: bool },
    SetAlwaysOnTop { enabled: bool },
    WindowInfo,
    Quit,
}

pub struct DesktopUserEvent {
    pub cmd: DesktopCmd,
    pub reply: SyncSender<Result<Value, String>>,
}

#[derive(Deserialize)]
struct IpcInvokeReq {
    module: String,
    alias: String,
    method: String,
    #[serde(default)]
    args: Vec<Value>,
}

fn parse_ext_list(raw: &str) -> Vec<String> {
    raw.split(|c| c == ',' || c == ';' || c == ' ')
        .map(|s| s.trim().trim_start_matches('*').trim_start_matches('.').to_string())
        .filter(|s| !s.is_empty())
        .collect()
}
"#,
    );

    if has_desktop_ext {
        src.push_str(
            r#"
pub fn handle_user_event(
    ev: DesktopUserEvent,
    window: &Window,
    control_flow: &mut ControlFlow,
    granted_paths: &Arc<Mutex<BTreeSet<PathBuf>>>,
) {
    let res: Result<Value, String> = match ev.cmd {
        DesktopCmd::OpenFile { title, extensions } => {
            let mut dlg = rfd::FileDialog::new().set_title(&title);
            let exts = parse_ext_list(&extensions);
            if !exts.is_empty() {
                let refs: Vec<&str> = exts.iter().map(|s| s.as_str()).collect();
                dlg = dlg.add_filter(&title, &refs);
            }
            match dlg.pick_file() {
                Some(p) => {
                    if let Ok(mut g) = granted_paths.lock() {
                        g.insert(p.clone());
                    }
                    Ok(Value::String(p.to_string_lossy().to_string()))
                }
                None => Ok(Value::String(String::new())),
            }
        }
        DesktopCmd::OpenFiles { title, extensions } => {
            let mut dlg = rfd::FileDialog::new().set_title(&title);
            let exts = parse_ext_list(&extensions);
            if !exts.is_empty() {
                let refs: Vec<&str> = exts.iter().map(|s| s.as_str()).collect();
                dlg = dlg.add_filter(&title, &refs);
            }
            match dlg.pick_files() {
                Some(paths) => {
                    let mut out = Vec::with_capacity(paths.len());
                    if let Ok(mut g) = granted_paths.lock() {
                        for p in &paths {
                            g.insert(p.clone());
                        }
                    }
                    for p in paths {
                        out.push(Value::String(p.to_string_lossy().to_string()));
                    }
                    Ok(Value::Array(out))
                }
                None => Ok(Value::Array(Vec::new())),
            }
        }
        DesktopCmd::SaveFile { title, default_name, extensions } => {
            let mut dlg = rfd::FileDialog::new().set_title(&title);
            if !default_name.trim().is_empty() {
                dlg = dlg.set_file_name(default_name.trim());
            }
            let exts = parse_ext_list(&extensions);
            if !exts.is_empty() {
                let refs: Vec<&str> = exts.iter().map(|s| s.as_str()).collect();
                dlg = dlg.add_filter(&title, &refs);
            }
            match dlg.save_file() {
                Some(p) => {
                    if let Ok(mut g) = granted_paths.lock() {
                        g.insert(p.clone());
                    }
                    Ok(Value::String(p.to_string_lossy().to_string()))
                }
                None => Ok(Value::String(String::new())),
            }
        }
        DesktopCmd::PickDir { title } => match rfd::FileDialog::new().set_title(&title).pick_folder() {
            Some(p) => {
                if let Ok(mut g) = granted_paths.lock() {
                    g.insert(p.clone());
                }
                Ok(Value::String(p.to_string_lossy().to_string()))
            }
            None => Ok(Value::String(String::new())),
        },
        DesktopCmd::Confirm { title, message } => {
            let ans = rfd::MessageDialog::new()
                .set_title(&title)
                .set_description(&message)
                .set_buttons(rfd::MessageButtons::YesNo)
                .show();
            Ok(Value::Bool(matches!(
                ans,
                rfd::MessageDialogResult::Yes | rfd::MessageDialogResult::Ok
            )))
        }
        DesktopCmd::Alert { title, message } => {
            let _ = rfd::MessageDialog::new()
                .set_title(&title)
                .set_description(&message)
                .set_buttons(rfd::MessageButtons::Ok)
                .show();
            Ok(Value::Null)
        }
        DesktopCmd::SetTitle { title } => {
            window.set_title(&title);
            Ok(Value::Null)
        }
        DesktopCmd::SetSize { width, height } => {
            window.set_inner_size(LogicalSize::new(
                width.max(200) as f64,
                height.max(200) as f64,
            ));
            Ok(Value::Null)
        }
        DesktopCmd::Minimize => {
            window.set_minimized(true);
            Ok(Value::Null)
        }
        DesktopCmd::Maximize { enabled } => {
            let next = enabled.unwrap_or(!window.is_maximized());
            window.set_maximized(next);
            Ok(Value::Null)
        }
        DesktopCmd::SetFullscreen { enabled } => {
            window.set_fullscreen(if enabled {
                Some(Fullscreen::Borderless(None))
            } else {
                None
            });
            Ok(Value::Null)
        }
        DesktopCmd::SetAlwaysOnTop { enabled } => {
            window.set_always_on_top(enabled);
            Ok(Value::Null)
        }
        DesktopCmd::WindowInfo => {
            let logical = window.inner_size().to_logical::<f64>(window.scale_factor());
            Ok(json!({
                "width": logical.width.round() as i32,
                "height": logical.height.round() as i32,
                "maximized": window.is_maximized(),
                "fullscreen": window.fullscreen().is_some(),
                "platform": std::env::consts::OS,
            }))
        }
        DesktopCmd::Quit => {
            *control_flow = ControlFlow::Exit;
            Ok(Value::Null)
        }
    };
    let _ = ev.reply.send(res);
}
"#,
        );
    } else if has_pdf_ext {
        src.push_str(
            r#"
pub fn handle_user_event(
    ev: DesktopUserEvent,
    _window: &Window,
    _control_flow: &mut ControlFlow,
    granted_paths: &Arc<Mutex<BTreeSet<PathBuf>>>,
) {
    let res: Result<Value, String> = match ev.cmd {
        DesktopCmd::SaveFile { title, default_name, extensions } => {
            let mut dlg = rfd::FileDialog::new().set_title(&title);
            if !default_name.trim().is_empty() {
                dlg = dlg.set_file_name(default_name.trim());
            }
            let exts = parse_ext_list(&extensions);
            if !exts.is_empty() {
                let refs: Vec<&str> = exts.iter().map(|s| s.as_str()).collect();
                dlg = dlg.add_filter(&title, &refs);
            }
            match dlg.save_file() {
                Some(p) => {
                    if let Ok(mut g) = granted_paths.lock() {
                        g.insert(p.clone());
                    }
                    Ok(Value::String(p.to_string_lossy().to_string()))
                }
                None => Ok(Value::String(String::new())),
            }
        }
        _ => Err("aion/desktop is not enabled".to_string()),
    };
    let _ = ev.reply.send(res);
}
"#,
        );
    } else {
        src.push_str(
            r#"
pub fn handle_user_event(
    ev: DesktopUserEvent,
    _window: &Window,
    _control_flow: &mut ControlFlow,
    _granted_paths: &Arc<Mutex<BTreeSet<PathBuf>>>,
) {
    let _ = ev.reply.send(Err("aion/desktop is not enabled".to_string()));
}
"#,
        );
    }

    if has_fs_ext {
        src.push_str(
            r#"
fn validate_desktop_fs_path(
    raw: &str,
    granted: &Arc<Mutex<BTreeSet<PathBuf>>>,
) -> Result<PathBuf, String> {
    if raw.is_empty() || raw.contains('\0') {
        return Err("path_traversal".to_string());
    }
    let p = Path::new(raw);
    for comp in p.components() {
        if matches!(comp, Component::ParentDir) {
            return Err("path_traversal".to_string());
        }
    }
    if p.is_absolute() {
        let allowed = granted
            .lock()
            .ok()
            .map(|set| set.iter().any(|g| p == g || p.starts_with(g)))
            .unwrap_or(false);
        if !allowed {
            return Err("path_traversal: absolute path must be chosen via aion/desktop file dialog".to_string());
        }
    }
    Ok(p.to_path_buf())
}

fn csv_escape_cell(raw: &str) -> String {
    if raw.contains(',') || raw.contains('"') || raw.contains('\n') || raw.contains('\r') {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        raw.to_string()
    }
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    let _ = chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(ch);
            }
        } else if ch == '"' {
            in_quotes = true;
        } else if ch == ',' {
            out.push(cur);
            cur = String::new();
        } else {
            cur.push(ch);
        }
    }
    out.push(cur);
    out
}

fn dispatch_fs(
    method: &str,
    args: &[Value],
    granted: &Arc<Mutex<BTreeSet<PathBuf>>>,
) -> Result<Value, String> {
    let arg_str = |idx: usize| -> Result<String, String> {
        args.get(idx)
            .and_then(Value::as_str)
            .map(|s| s.to_string())
            .ok_or_else(|| format!("missing string arg {idx}"))
    };
    match method {
        "read_text" => {
            let p = validate_desktop_fs_path(&arg_str(0)?, granted)?;
            std::fs::read_to_string(&p)
                .map(Value::String)
                .map_err(|e| format!("io_error: {e}"))
        }
        "write_text" => {
            let p = validate_desktop_fs_path(&arg_str(0)?, granted)?;
            let content = arg_str(1)?;
            if let Some(parent) = p.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
            std::fs::write(&p, content).map_err(|e| format!("io_error: {e}"))?;
            Ok(Value::Null)
        }
        "append_line" => {
            let p = validate_desktop_fs_path(&arg_str(0)?, granted)?;
            let line = arg_str(1)?;
            if let Some(parent) = p.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&p)
                .map_err(|e| format!("io_error: {e}"))?;
            writeln!(f, "{line}").map_err(|e| format!("io_error: {e}"))?;
            Ok(Value::Null)
        }
        "exists" => {
            let p = validate_desktop_fs_path(&arg_str(0)?, granted)?;
            Ok(Value::Bool(p.exists()))
        }
        "read_csv" => {
            let p = validate_desktop_fs_path(&arg_str(0)?, granted)?;
            let raw = std::fs::read_to_string(&p).map_err(|e| format!("io_error: {e}"))?;
            let mut lines = raw.lines().filter(|l| !l.trim().is_empty());
            let Some(hdr_line) = lines.next() else {
                return Ok(Value::Array(Vec::new()));
            };
            let headers = parse_csv_line(hdr_line);
            let mut rows = Vec::new();
            for l in lines {
                let cols = parse_csv_line(l);
                let mut obj = serde_json::Map::new();
                for (i, h) in headers.iter().enumerate() {
                    obj.insert(
                        h.clone(),
                        Value::String(cols.get(i).cloned().unwrap_or_default()),
                    );
                }
                rows.push(Value::Object(obj));
            }
            Ok(Value::Array(rows))
        }
        "write_csv" => {
            let p = validate_desktop_fs_path(&arg_str(0)?, granted)?;
            let headers: Vec<String> = args
                .get(1)
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let rows = args.get(2).and_then(Value::as_array).cloned().unwrap_or_default();
            let mut out = headers
                .iter()
                .map(|h| csv_escape_cell(h))
                .collect::<Vec<_>>()
                .join(",");
            out.push('\n');
            for r in &rows {
                let line = headers
                    .iter()
                    .map(|h| {
                        let cell = r
                            .get(h)
                            .map(|v| match v {
                                Value::String(s) => s.clone(),
                                Value::Null => String::new(),
                                other => other.to_string(),
                            })
                            .unwrap_or_default();
                        csv_escape_cell(&cell)
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                out.push_str(&line);
                out.push('\n');
            }
            if let Some(parent) = p.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
            std::fs::write(&p, out).map_err(|e| format!("io_error: {e}"))?;
            Ok(Value::Number((rows.len() as i64).into()))
        }
        other => Err(format!("unknown aion/fs method `{other}`")),
    }
}
"#,
        );
    } else {
        src.push_str(
            r#"
fn dispatch_fs(
    _method: &str,
    _args: &[Value],
    _granted: &Arc<Mutex<BTreeSet<PathBuf>>>,
) -> Result<Value, String> {
    Err("aion/fs is not declared in this program".to_string())
}
"#,
        );
    }

    if has_sqlite_ext {
        src.push_str(
            r#"
type SqliteMap = Arc<Mutex<HashMap<String, rusqlite::Connection>>>;

fn json_to_sql_param(v: &Value) -> rusqlite::types::Value {
    match v {
        Value::Null => rusqlite::types::Value::Null,
        Value::Bool(b) => rusqlite::types::Value::Integer(if *b { 1 } else { 0 }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                rusqlite::types::Value::Integer(i)
            } else {
                rusqlite::types::Value::Real(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => rusqlite::types::Value::Text(s.clone()),
        other => rusqlite::types::Value::Text(other.to_string()),
    }
}

fn dispatch_sqlite(
    dbs: &SqliteMap,
    alias: &str,
    method: &str,
    args: &[Value],
) -> Result<Value, String> {
    let mut guard = dbs.lock().map_err(|_| "sqlite_lock_poisoned".to_string())?;
    match method {
        "open" => {
            let path = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "missing sqlite path".to_string())?;
            let conn = rusqlite::Connection::open(path).map_err(|e| format!("db_error: {e}"))?;
            let _ = conn.busy_timeout(std::time::Duration::from_secs(5));
            if path != ":memory:" {
                let _ = conn.execute_batch(
                    "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA cache_size = -16000; PRAGMA temp_store = MEMORY;",
                );
            }
            guard.insert(alias.to_string(), conn);
            Ok(Value::Null)
        }
        "tx_begin" | "begin" => {
            let conn = guard.get(alias).ok_or_else(|| "not_connected".to_string())?;
            conn.execute_batch("BEGIN IMMEDIATE").map_err(|e| format!("sql_error: {e}"))?;
            Ok(Value::Null)
        }
        "tx_commit" | "commit" => {
            let conn = guard.get(alias).ok_or_else(|| "not_connected".to_string())?;
            conn.execute_batch("COMMIT").map_err(|e| format!("sql_error: {e}"))?;
            Ok(Value::Null)
        }
        "tx_rollback" | "rollback" => {
            let conn = guard.get(alias).ok_or_else(|| "not_connected".to_string())?;
            conn.execute_batch("ROLLBACK").map_err(|e| format!("sql_error: {e}"))?;
            Ok(Value::Null)
        }
        "exec" => {
            let conn = guard.get(alias).ok_or_else(|| "not_connected".to_string())?;
            let sql = args.first().and_then(Value::as_str).unwrap_or("");
            let params_vec: Vec<rusqlite::types::Value> = args
                .get(1)
                .and_then(Value::as_array)
                .map(|a| a.iter().map(json_to_sql_param).collect())
                .unwrap_or_default();
            let changed = conn
                .execute(sql, rusqlite::params_from_iter(params_vec.iter()))
                .map_err(|e| format!("db_error: {e}"))?;
            Ok(Value::Number((changed as i64).into()))
        }
        "query" | "query_one" => {
            let conn = guard.get(alias).ok_or_else(|| "not_connected".to_string())?;
            let sql = args.first().and_then(Value::as_str).unwrap_or("");
            let params_vec: Vec<rusqlite::types::Value> = args
                .get(1)
                .and_then(Value::as_array)
                .map(|a| a.iter().map(json_to_sql_param).collect())
                .unwrap_or_default();
            let mut stmt = conn.prepare(sql).map_err(|e| format!("sql_error: {e}"))?;
            let col_names: Vec<String> = stmt.column_names().into_iter().map(|s| s.to_string()).collect();
            let mut rows = stmt
                .query(rusqlite::params_from_iter(params_vec.iter()))
                .map_err(|e| format!("sql_error: {e}"))?;
            let mut out = Vec::new();
            while let Some(row) = rows.next().map_err(|e| format!("sql_error: {e}"))? {
                let mut obj = serde_json::Map::new();
                for (i, name) in col_names.iter().enumerate() {
                    let v = match row.get_ref(i) {
                        Ok(rusqlite::types::ValueRef::Null) => Value::Null,
                        Ok(rusqlite::types::ValueRef::Integer(n)) => Value::Number(n.into()),
                        Ok(rusqlite::types::ValueRef::Real(f)) => serde_json::Number::from_f64(f)
                            .map(Value::Number)
                            .unwrap_or(Value::Null),
                        Ok(rusqlite::types::ValueRef::Text(b)) => {
                            Value::String(String::from_utf8_lossy(b).to_string())
                        }
                        Ok(rusqlite::types::ValueRef::Blob(b)) => {
                            Value::String(format!("<{} bytes>", b.len()))
                        }
                        Err(_) => Value::Null,
                    };
                    obj.insert(name.clone(), v);
                }
                out.push(Value::Object(obj));
                if method == "query_one" {
                    break;
                }
            }
            if method == "query_one" {
                out.into_iter().next().ok_or_else(|| "not_found".to_string())
            } else {
                Ok(Value::Array(out))
            }
        }
        "query_page" => {
            let conn = guard.get(alias).ok_or_else(|| "not_connected".to_string())?;
            let sql = args.first().and_then(Value::as_str).unwrap_or("").trim().trim_end_matches(';');
            let params_vec: Vec<rusqlite::types::Value> = args
                .get(1)
                .and_then(Value::as_array)
                .map(|a| a.iter().map(json_to_sql_param).collect())
                .unwrap_or_default();
            let page = args.get(2).and_then(Value::as_i64).unwrap_or(1).max(1) as i32;
            let page_size = args.get(3).and_then(Value::as_i64).unwrap_or(50).clamp(1, 5000) as i32;
            let offset = ((page - 1) as i64) * (page_size as i64);

            let count_sql = format!("SELECT COUNT(*) FROM ({sql}) AS _aion_cnt");
            let total: i64 = conn
                .query_row(&count_sql, rusqlite::params_from_iter(params_vec.iter()), |row| row.get(0))
                .map_err(|e| format!("sql_error: {e}"))?;

            let mut page_params = params_vec;
            page_params.push(rusqlite::types::Value::Integer(page_size as i64));
            page_params.push(rusqlite::types::Value::Integer(offset));
            let page_sql = format!("SELECT * FROM ({sql}) AS _aion_pg LIMIT ? OFFSET ?");
            let mut stmt = conn.prepare(&page_sql).map_err(|e| format!("sql_error: {e}"))?;
            let col_names: Vec<String> = stmt.column_names().into_iter().map(|s| s.to_string()).collect();
            let mut rows_cur = stmt
                .query(rusqlite::params_from_iter(page_params.iter()))
                .map_err(|e| format!("sql_error: {e}"))?;
            let mut rows_out = Vec::new();
            while let Some(row) = rows_cur.next().map_err(|e| format!("sql_error: {e}"))? {
                let mut obj = serde_json::Map::new();
                for (i, name) in col_names.iter().enumerate() {
                    let v = match row.get_ref(i) {
                        Ok(rusqlite::types::ValueRef::Null) => Value::Null,
                        Ok(rusqlite::types::ValueRef::Integer(n)) => Value::Number(n.into()),
                        Ok(rusqlite::types::ValueRef::Real(f)) => serde_json::Number::from_f64(f)
                            .map(Value::Number)
                            .unwrap_or(Value::Null),
                        Ok(rusqlite::types::ValueRef::Text(b)) => {
                            Value::String(String::from_utf8_lossy(b).to_string())
                        }
                        Ok(rusqlite::types::ValueRef::Blob(b)) => {
                            Value::String(format!("<{} bytes>", b.len()))
                        }
                        Err(_) => Value::Null,
                    };
                    obj.insert(name.clone(), v);
                }
                rows_out.push(Value::Object(obj));
            }
            let total_pages = if total <= 0 {
                0
            } else {
                ((total + page_size as i64 - 1) / page_size as i64) as i32
            };
            Ok(json!({
                "rows": rows_out,
                "total": total.min(i32::MAX as i64) as i32,
                "page": page,
                "page_size": page_size,
                "total_pages": total_pages,
                "has_more": page < total_pages,
            }))
        }
        other => Err(format!("unknown aion/sqlite method `{other}`")),
    }
}
"#,
        );
    } else {
        src.push_str(
            r#"
type SqliteMap = Arc<Mutex<HashMap<String, ()>>>;

fn dispatch_sqlite(
    _dbs: &SqliteMap,
    _alias: &str,
    _method: &str,
    _args: &[Value],
) -> Result<Value, String> {
    Err("aion/sqlite is not declared in this program".to_string())
}
"#,
        );
    }

    src.push_str(
        r#"
fn open_external_target(raw: &str) -> Result<bool, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') || trimmed.contains('\r') || trimmed.contains('\n') {
        return Err("open_failed: invalid target".to_string());
    }
    #[cfg(target_os = "windows")]
    let status = std::process::Command::new("cmd")
        .args(["/C", "start", "", trimmed])
        .status();
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("open").arg(trimmed).status();
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    let status = std::process::Command::new("xdg-open").arg(trimmed).status();

    match status {
        Ok(s) => Ok(s.success()),
        Err(e) => Err(format!("open_failed: {e}")),
    }
}

fn validate_secret_key(raw: &str, label: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err(format!("secret_error: invalid {label}"));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | '@'))
    {
        return Err(format!("secret_error: invalid characters in {label}"));
    }
    Ok(trimmed.to_string())
}

fn os_secret_set(service: &str, account: &str, value: &str) -> Result<bool, String> {
    let svc = validate_secret_key(service, "service")?;
    let acc = validate_secret_key(account, "account")?;
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("security")
            .args(["add-generic-password", "-U", "-s", &svc, "-a", &acc, "-w", value])
            .status()
            .map_err(|e| format!("secret_error: {e}"))?;
        return Ok(status.success());
    }
    #[cfg(target_os = "linux")]
    {
        let mut child = std::process::Command::new("secret-tool")
            .args(["store", "--label", &format!("{svc}:{acc}"), "service", &svc, "account", &acc])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("secret_error: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(value.as_bytes());
        }
        let status = child.wait().map_err(|e| format!("secret_error: {e}"))?;
        return Ok(status.success());
    }
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("AION")
            .join("secrets");
        let _ = std::fs::create_dir_all(&base);
        let safe_name = format!("{}__{}.dpapi", svc.replace(':', "_"), acc.replace(':', "_"));
        let target = base.join(safe_name);
        let script = "param($p) $s = [Console]::In.ReadToEnd(); $sec = ConvertTo-SecureString -String $s -AsPlainText -Force; $sec | ConvertFrom-SecureString | Set-Content -LiteralPath $p -NoNewline";
        let mut child = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script, &target.to_string_lossy()])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("secret_error: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(value.as_bytes());
        }
        let status = child.wait().map_err(|e| format!("secret_error: {e}"))?;
        return Ok(status.success());
    }
}

fn os_secret_get(service: &str, account: &str) -> Result<String, String> {
    let svc = validate_secret_key(service, "service")?;
    let acc = validate_secret_key(account, "account")?;
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("security")
            .args(["find-generic-password", "-s", &svc, "-a", &acc, "-w"])
            .output()
            .map_err(|e| format!("secret_error: {e}"))?;
        if !out.status.success() {
            return Ok(String::new());
        }
        return Ok(String::from_utf8_lossy(&out.stdout).trim_end_matches(&['\r', '\n'][..]).to_string());
    }
    #[cfg(target_os = "linux")]
    {
        let out = std::process::Command::new("secret-tool")
            .args(["lookup", "service", &svc, "account", &acc])
            .output()
            .map_err(|e| format!("secret_error: {e}"))?;
        if !out.status.success() {
            return Ok(String::new());
        }
        return Ok(String::from_utf8_lossy(&out.stdout).trim_end_matches(&['\r', '\n'][..]).to_string());
    }
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("AION")
            .join("secrets");
        let safe_name = format!("{}__{}.dpapi", svc.replace(':', "_"), acc.replace(':', "_"));
        let target = base.join(safe_name);
        if !target.is_file() {
            return Ok(String::new());
        }
        let script = "param($p) $raw = Get-Content -LiteralPath $p -Raw; $sec = ConvertTo-SecureString $raw; $b = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($sec); try { [Console]::Write([Runtime.InteropServices.Marshal]::PtrToStringAuto($b)) } finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($b) }";
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script, &target.to_string_lossy()])
            .output()
            .map_err(|e| format!("secret_error: {e}"))?;
        if !out.status.success() {
            return Ok(String::new());
        }
        return Ok(String::from_utf8_lossy(&out.stdout).to_string());
    }
}

fn os_secret_del(service: &str, account: &str) -> Result<bool, String> {
    let svc = validate_secret_key(service, "service")?;
    let acc = validate_secret_key(account, "account")?;
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("security")
            .args(["delete-generic-password", "-s", &svc, "-a", &acc])
            .status()
            .map_err(|e| format!("secret_error: {e}"))?;
        return Ok(status.success());
    }
    #[cfg(target_os = "linux")]
    {
        let status = std::process::Command::new("secret-tool")
            .args(["clear", "service", &svc, "account", &acc])
            .status()
            .map_err(|e| format!("secret_error: {e}"))?;
        return Ok(status.success());
    }
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("AION")
            .join("secrets");
        let safe_name = format!("{}__{}.dpapi", svc.replace(':', "_"), acc.replace(':', "_"));
        let target = base.join(safe_name);
        if !target.exists() {
            return Ok(false);
        }
        std::fs::remove_file(&target).map_err(|e| format!("secret_error: {e}"))?;
        return Ok(true);
    }
}

fn os_list_printers() -> Result<Vec<String>, String> {
    #[cfg(target_os = "windows")]
    {
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", "Get-Printer | ForEach-Object { $_.Name }"])
            .output()
            .map_err(|e| format!("print_failed: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout);
        return Ok(text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect());
    }
    #[cfg(not(target_os = "windows"))]
    {
        let out = std::process::Command::new("lpstat")
            .arg("-a")
            .output()
            .map_err(|e| format!("print_failed: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout);
        let printers = text
            .lines()
            .filter_map(|l| l.split_whitespace().next())
            .map(|s| s.to_string())
            .collect();
        Ok(printers)
    }
}

fn os_print_pdf(
    path: &str,
    printer: Option<&str>,
    granted: &Arc<Mutex<BTreeSet<PathBuf>>>,
) -> Result<bool, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err("print_failed: invalid path".to_string());
    }
    let resolved = PathBuf::from(trimmed);
    let canon = resolved
        .canonicalize()
        .map_err(|e| format!("print_failed: {e}"))?;
    let allowed = granted
        .lock()
        .map(|g| g.iter().any(|gp| canon.starts_with(gp)))
        .unwrap_or(false);
    if !allowed {
        return Err("print_failed: file path not granted via dialog".to_string());
    }
    #[cfg(target_os = "windows")]
    {
        let status = if let Some(p) = printer.filter(|s| !s.trim().is_empty()) {
            std::process::Command::new("powershell")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "param($f,$p) Start-Process -FilePath $f -Verb PrintTo -ArgumentList $p",
                    &canon.to_string_lossy(),
                    p.trim(),
                ])
                .status()
        } else {
            std::process::Command::new("powershell")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "param($f) Start-Process -FilePath $f -Verb Print",
                    &canon.to_string_lossy(),
                ])
                .status()
        };
        return status.map(|s| s.success()).map_err(|e| format!("print_failed: {e}"));
    }
    #[cfg(not(target_os = "windows"))]
    {
        let mut cmd = std::process::Command::new("lp");
        if let Some(p) = printer.filter(|s| !s.trim().is_empty()) {
            cmd.arg("-d").arg(p.trim());
        }
        cmd.arg(&canon);
        let status = cmd.status().map_err(|e| format!("print_failed: {e}"))?;
        Ok(status.success())
    }
}

fn dispatch_desktop(
    proxy: &EventLoopProxy<DesktopUserEvent>,
    method: &str,
    args: &[Value],
    granted: &Arc<Mutex<BTreeSet<PathBuf>>>,
) -> Result<Value, String> {
    if method == "open_external" {
        let target = args.first().and_then(Value::as_str).unwrap_or("");
        return open_external_target(target).map(Value::Bool);
    }
    if method == "secret_set" {
        let svc = args.first().and_then(Value::as_str).unwrap_or("");
        let acc = args.get(1).and_then(Value::as_str).unwrap_or("");
        let val = args.get(2).and_then(Value::as_str).unwrap_or("");
        return os_secret_set(svc, acc, val).map(Value::Bool);
    }
    if method == "secret_get" {
        let svc = args.first().and_then(Value::as_str).unwrap_or("");
        let acc = args.get(1).and_then(Value::as_str).unwrap_or("");
        return os_secret_get(svc, acc).map(Value::String);
    }
    if method == "secret_del" {
        let svc = args.first().and_then(Value::as_str).unwrap_or("");
        let acc = args.get(1).and_then(Value::as_str).unwrap_or("");
        return os_secret_del(svc, acc).map(Value::Bool);
    }
    if method == "list_printers" {
        let list = os_list_printers()?;
        return Ok(Value::Array(list.into_iter().map(Value::String).collect()));
    }
    if method == "print_pdf" {
        let path = args.first().and_then(Value::as_str).unwrap_or("");
        let printer = args.get(1).and_then(Value::as_str);
        return os_print_pdf(path, printer, granted).map(Value::Bool);
    }
    if method == "open_window" {
        let title = args.first().and_then(Value::as_str).unwrap_or("AION Window");
        let route = args.get(1).and_then(Value::as_str).unwrap_or("");
        let width = args.get(2).and_then(Value::as_i64).unwrap_or(960).max(200);
        let height = args.get(3).and_then(Value::as_i64).unwrap_or(680).max(200);
        let exe = std::env::current_exe().map_err(|e| format!("window_error: {e}"))?;
        std::process::Command::new(exe)
            .args([
                "--window-title",
                title,
                "--window-route",
                route,
                "--window-width",
                &width.to_string(),
                "--window-height",
                &height.to_string(),
            ])
            .spawn()
            .map_err(|e| format!("window_error: {e}"))?;
        return Ok(Value::Bool(true));
    }
    let str_arg = |i: usize| args.get(i).and_then(Value::as_str).unwrap_or("").to_string();
    let cmd = match method {
        "open_file" => DesktopCmd::OpenFile {
            title: str_arg(0),
            extensions: str_arg(1),
        },
        "open_files" => DesktopCmd::OpenFiles {
            title: str_arg(0),
            extensions: str_arg(1),
        },
        "save_file" => DesktopCmd::SaveFile {
            title: str_arg(0),
            default_name: str_arg(1),
            extensions: str_arg(2),
        },
        "pick_dir" => DesktopCmd::PickDir { title: str_arg(0) },
        "confirm" => DesktopCmd::Confirm {
            title: str_arg(0),
            message: str_arg(1),
        },
        "alert" => DesktopCmd::Alert {
            title: str_arg(0),
            message: str_arg(1),
        },
        "set_title" => DesktopCmd::SetTitle { title: str_arg(0) },
        "set_size" => DesktopCmd::SetSize {
            width: args.first().and_then(Value::as_i64).unwrap_or(1280) as i32,
            height: args.get(1).and_then(Value::as_i64).unwrap_or(820) as i32,
        },
        "minimize" => DesktopCmd::Minimize,
        "maximize" => DesktopCmd::Maximize {
            enabled: args.first().and_then(Value::as_bool),
        },
        "set_fullscreen" => DesktopCmd::SetFullscreen {
            enabled: args.first().and_then(Value::as_bool).unwrap_or(false),
        },
        "set_always_on_top" => DesktopCmd::SetAlwaysOnTop {
            enabled: args.first().and_then(Value::as_bool).unwrap_or(false),
        },
        "window_info" => DesktopCmd::WindowInfo,
        "quit" => DesktopCmd::Quit,
        other => return Err(format!("unknown aion/desktop method `{other}`")),
    };
    let (tx, rx) = sync_channel(1);
    proxy
        .send_event(DesktopUserEvent { cmd, reply: tx })
        .map_err(|_| "window_error: event loop closed".to_string())?;
    rx.recv()
        .map_err(|_| "window_error: no response from UI thread".to_string())?
}

fn write_http_json(mut stream: TcpStream, status: u16, origin: Option<&str>, body: &str) {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        403 => "Forbidden",
        404 => "Not Found",
        _ => "Bad Request",
    };
    let cors = match origin {
        Some(o @ ("http://aion.localhost" | "https://aion.localhost" | "aion://localhost")) => format!(
            "Access-Control-Allow-Origin: {o}\r\nAccess-Control-Allow-Methods: POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, X-Aion-Desktop-Token\r\n"
        ),
        _ => String::new(),
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n{cors}\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

"#,
    );
    if has_pdf_ext {
        src.push_str(
            r#"
fn sanitize_pdf_filename(raw: &str) -> String {
    let base = Path::new(raw.trim())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("documento.pdf")
        .trim();
    let cleaned: String = base
        .chars()
        .filter(|c| !matches!(c, '/' | '\\' | '\0' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect();
    let name = if cleaned.is_empty() { "documento.pdf".to_string() } else { cleaned };
    if name.to_ascii_lowercase().ends_with(".pdf") {
        name
    } else {
        format!("{name}.pdf")
    }
}

fn parse_pdf_bytes_arg(val: Option<&Value>) -> Result<Vec<u8>, String> {
    let arr = val
        .and_then(Value::as_array)
        .ok_or_else(|| "bad_request: missing PDF bytes".to_string())?;
    if arr.is_empty() {
        return Err("bad_request: empty PDF bytes".to_string());
    }
    let mut out = Vec::with_capacity(arr.len());
    for v in arr {
        let b = v
            .as_u64()
            .and_then(|u| u8::try_from(u).ok())
            .ok_or_else(|| "bad_request: invalid byte in PDF payload".to_string())?;
        out.push(b);
    }
    Ok(out)
}

fn open_pdf_in_os_viewer(path: &Path) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("open")
            .arg(path)
            .status()
            .map_err(|e| format!("print_failed: {e}"))?;
        return Ok(status.success());
    }
    #[cfg(target_os = "windows")]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "start", "", &path.to_string_lossy()])
            .status()
            .map_err(|e| format!("print_failed: {e}"))?;
        return Ok(status.success());
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let status = std::process::Command::new("xdg-open")
            .arg(path)
            .status()
            .map_err(|e| format!("print_failed: {e}"))?;
        return Ok(status.success());
    }
}

fn dispatch_pdf(
    proxy: &EventLoopProxy<DesktopUserEvent>,
    method: &str,
    args: &[Value],
) -> Result<Value, String> {
    let bytes = parse_pdf_bytes_arg(args.first())?;
    let filename = sanitize_pdf_filename(
        args.get(1).and_then(Value::as_str).unwrap_or("documento.pdf"),
    );
    match method {
        "save_or_download" => {
            let (tx, rx) = sync_channel(1);
            proxy
                .send_event(DesktopUserEvent {
                    cmd: DesktopCmd::SaveFile {
                        title: "Guardar PDF".to_string(),
                        default_name: filename,
                        extensions: "pdf".to_string(),
                    },
                    reply: tx,
                })
                .map_err(|_| "window_error: event loop closed".to_string())?;
            let path_val = rx
                .recv()
                .map_err(|_| "window_error: no response from UI thread".to_string())??;
            let path_str = path_val.as_str().unwrap_or("");
            if path_str.is_empty() {
                return Ok(Value::Bool(false));
            }
            std::fs::write(path_str, &bytes).map_err(|e| format!("save_failed: {e}"))?;
            Ok(Value::Bool(true))
        }
        "print_or_preview" => {
            let tmp_path = std::env::temp_dir().join(&filename);
            std::fs::write(&tmp_path, &bytes).map_err(|e| format!("print_failed: {e}"))?;
            let ok = open_pdf_in_os_viewer(&tmp_path)?;
            Ok(Value::Bool(ok))
        }
        other => Err(format!("unknown aion/pdf client method `{other}`")),
    }
}
"#,
        );
    } else {
        src.push_str(
            r#"
fn dispatch_pdf(
    _proxy: &EventLoopProxy<DesktopUserEvent>,
    _method: &str,
    _args: &[Value],
) -> Result<Value, String> {
    Err("aion/pdf is not enabled".to_string())
}
"#,
        );
    }
    if has_offline_ext {
        src.push_str(
            r#"
fn offline_store_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_DATA_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")))
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("aion-offline");
    let _ = std::fs::create_dir_all(&dir);
    let exe_key = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_string()))
        .unwrap_or_else(|| "default".to_string())
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect::<String>();
    dir.join(format!("{exe_key}.json"))
}

fn offline_lock() -> &'static Mutex<()> {
    static LOCK: std::sync::OnceLock<Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn offline_read_store() -> Value {
    let p = offline_store_path();
    let Ok(raw) = std::fs::read_to_string(&p) else {
        return json!({ "cache": {}, "queues": {} });
    };
    serde_json::from_str::<Value>(&raw).unwrap_or_else(|_| json!({ "cache": {}, "queues": {} }))
}

fn offline_write_store(store: &Value) -> Result<(), String> {
    let p = offline_store_path();
    let tmp = p.with_extension("json.tmp");
    let body = serde_json::to_string(store).map_err(|e| format!("storage_error: {e}"))?;
    std::fs::write(&tmp, body).map_err(|e| format!("storage_error: {e}"))?;
    std::fs::rename(&tmp, &p).map_err(|e| format!("storage_error: {e}"))?;
    Ok(())
}

fn offline_now_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}

fn dispatch_offline(method: &str, args: &[Value]) -> Result<Value, String> {
    let _guard = offline_lock().lock().map_err(|_| "storage_error: lock poisoned".to_string())?;
    let cid = args
        .first()
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("default")
        .to_string();
    let mut store = offline_read_store();
    if !store.is_object() {
        store = json!({ "cache": {}, "queues": {} });
    }
    match method {
        "cache_set" => {
            let key = args.get(1).and_then(Value::as_str).unwrap_or("").to_string();
            let val = args.get(2).and_then(Value::as_str).unwrap_or("").to_string();
            if key.is_empty() { return Ok(Value::Bool(false)); }
            let Some(root_obj) = store.as_object_mut() else {
                return Err("storage_error: offline store is not a JSON object".to_string());
            };
            let cache = root_obj.entry("cache").or_insert_with(|| json!({}));
            if !cache.is_object() { *cache = json!({}); }
            let Some(cache_obj) = cache.as_object_mut() else {
                return Err("storage_error: offline cache is not a JSON object".to_string());
            };
            let bucket = cache_obj.entry(cid).or_insert_with(|| json!({}));
            if !bucket.is_object() { *bucket = json!({}); }
            if let Some(bucket_obj) = bucket.as_object_mut() {
                bucket_obj.insert(key, Value::String(val));
            }
            offline_write_store(&store)?;
            Ok(Value::Bool(true))
        }
        "cache_get" => {
            let key = args.get(1).and_then(Value::as_str).unwrap_or("");
            let res = store
                .get("cache")
                .and_then(|c| c.get(&cid))
                .and_then(|b| b.get(key))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Ok(Value::String(res))
        }
        "cache_del" => {
            let key = args.get(1).and_then(Value::as_str).unwrap_or("");
            if let Some(b) = store.get_mut("cache").and_then(|c| c.get_mut(&cid)).and_then(Value::as_object_mut) {
                b.remove(key);
                offline_write_store(&store)?;
            }
            Ok(Value::Bool(true))
        }
        "cache_clear" => {
            if let Some(c) = store.get_mut("cache").and_then(Value::as_object_mut) {
                c.remove(&cid);
                offline_write_store(&store)?;
            }
            Ok(Value::Bool(true))
        }
        "queue_push" => {
            let id = args.get(1).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("q_{}", offline_now_iso()));
            let http_method = args.get(2).and_then(Value::as_str).unwrap_or("POST").trim().to_uppercase();
            let path = args.get(3).and_then(Value::as_str).unwrap_or("").trim().to_string();
            let payload_b64 = args.get(4).and_then(Value::as_str).unwrap_or("").to_string();
            let content_type = args.get(5).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
                .unwrap_or("application/x-protobuf").to_string();
            if path.is_empty() {
                return Err("bad_request: queue_push requires path".to_string());
            }
            let item = json!({
                "id": id,
                "cid": cid,
                "method": http_method,
                "path": path,
                "payload_b64": payload_b64,
                "content_type": content_type,
                "created_at": offline_now_iso(),
                "retries": 0,
                "last_error": ""
            });
            let Some(root_obj) = store.as_object_mut() else {
                return Err("storage_error: offline store is not a JSON object".to_string());
            };
            let queues = root_obj.entry("queues").or_insert_with(|| json!({}));
            if !queues.is_object() { *queues = json!({}); }
            let Some(queues_obj) = queues.as_object_mut() else {
                return Err("storage_error: offline queues is not a JSON object".to_string());
            };
            let q = queues_obj.entry(cid).or_insert_with(|| json!([]));
            if !q.is_array() { *q = json!([]); }
            if let Some(q_arr) = q.as_array_mut() {
                q_arr.push(item.clone());
            }
            offline_write_store(&store)?;
            Ok(item)
        }
        "queue_list" => {
            let list = store
                .get("queues")
                .and_then(|qs| qs.get(&cid))
                .cloned()
                .unwrap_or_else(|| json!([]));
            Ok(list)
        }
        "queue_count" => {
            let cnt = store
                .get("queues")
                .and_then(|qs| qs.get(&cid))
                .and_then(Value::as_array)
                .map(|a| a.len())
                .unwrap_or(0);
            Ok(json!(cnt as i64))
        }
        "queue_remove" => {
            let id = args.get(1).and_then(Value::as_str).unwrap_or("");
            let mut removed = false;
            if let Some(arr) = store.get_mut("queues").and_then(|qs| qs.get_mut(&cid)).and_then(Value::as_array_mut) {
                let before = arr.len();
                arr.retain(|it| it.get("id").and_then(Value::as_str) != Some(id));
                removed = arr.len() != before;
                if removed {
                    offline_write_store(&store)?;
                }
            }
            Ok(Value::Bool(removed))
        }
        "queue_fail" => {
            let id = args.get(1).and_then(Value::as_str).unwrap_or("");
            let err_msg = args.get(2).and_then(Value::as_str).unwrap_or("");
            let mut updated = false;
            if let Some(arr) = store.get_mut("queues").and_then(|qs| qs.get_mut(&cid)).and_then(Value::as_array_mut) {
                for it in arr.iter_mut() {
                    if it.get("id").and_then(Value::as_str) == Some(id) {
                        let cur = it.get("retries").and_then(Value::as_i64).unwrap_or(0);
                        if let Some(obj) = it.as_object_mut() {
                            obj.insert("retries".to_string(), json!(cur + 1));
                            obj.insert("last_error".to_string(), Value::String(err_msg.to_string()));
                            updated = true;
                        }
                    }
                }
                if updated {
                    offline_write_store(&store)?;
                }
            }
            Ok(Value::Bool(updated))
        }
        "queue_clear" => {
            if let Some(qs) = store.get_mut("queues").and_then(Value::as_object_mut) {
                qs.remove(&cid);
                offline_write_store(&store)?;
            }
            Ok(Value::Bool(true))
        }
        other => Err(format!("unknown aion/offline method `{other}`")),
    }
}
"#,
        );
    } else {
        src.push_str(
            r#"
fn dispatch_offline(_method: &str, _args: &[Value]) -> Result<Value, String> {
    Err("aion/offline is not enabled".to_string())
}
"#,
        );
    }
    src.push_str(
        r#"
fn handle_ipc_conn(
    stream: TcpStream,
    expected_token: &str,
    proxy: &EventLoopProxy<DesktopUserEvent>,
    granted: &Arc<Mutex<BTreeSet<PathBuf>>>,
    dbs: &SqliteMap,
) {
    let Ok(cloned) = stream.try_clone() else { return };
    let mut reader = BufReader::new(cloned);
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).is_err() || req_line.is_empty() {
        return;
    }
    let parts: Vec<&str> = req_line.split_whitespace().collect();
    if parts.len() < 2 {
        return;
    }
    let method = parts[0];
    let path = parts[1];

    let mut content_len: usize = 0;
    let mut origin: Option<String> = None;
    let mut token: Option<String> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() {
            return;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let vv = v.trim().to_string();
            if kl == "content-length" {
                content_len = vv.parse::<usize>().unwrap_or(0);
            } else if kl == "origin" {
                origin = Some(vv);
            } else if kl == "x-aion-desktop-token" {
                token = Some(vv);
            }
        }
    }

    if method == "OPTIONS" {
        write_http_json(stream, 204, origin.as_deref(), "");
        return;
    }
    if method != "POST" || path != "/__aion/ext" {
        write_http_json(
            stream,
            404,
            origin.as_deref(),
            "{\"ok\":false,\"error\":\"not_found\"}",
        );
        return;
    }
    if token.as_deref() != Some(expected_token) {
        write_http_json(
            stream,
            403,
            origin.as_deref(),
            "{\"ok\":false,\"error\":\"invalid_desktop_token\"}",
        );
        return;
    }
    if content_len > 16 * 1024 * 1024 {
        write_http_json(
            stream,
            400,
            origin.as_deref(),
            "{\"ok\":false,\"error\":\"payload_too_large\"}",
        );
        return;
    }
    let mut body_bytes = vec![0u8; content_len];
    if reader.read_exact(&mut body_bytes).is_err() {
        return;
    }
    let parsed: Result<IpcInvokeReq, _> = serde_json::from_slice(&body_bytes);
    let Ok(req) = parsed else {
        write_http_json(
            stream,
            400,
            origin.as_deref(),
            "{\"ok\":false,\"error\":\"invalid_json\"}",
        );
        return;
    };

    let outcome = match req.module.as_str() {
        "aion/desktop" => dispatch_desktop(proxy, &req.method, &req.args, granted),
        "aion/fs" => dispatch_fs(&req.method, &req.args, granted),
        "aion/sqlite" => dispatch_sqlite(dbs, &req.alias, &req.method, &req.args),
        "aion/pdf" => dispatch_pdf(proxy, &req.method, &req.args),
        "aion/offline" => dispatch_offline(&req.method, &req.args),
        other => Err(format!("unsupported desktop client `#EXT` module `{other}`")),
    };

    match outcome {
        Ok(val) => {
            let payload = json!({ "ok": true, "result": val }).to_string();
            write_http_json(stream, 200, origin.as_deref(), &payload);
        }
        Err(err) => {
            let payload = json!({ "ok": false, "error": err }).to_string();
            write_http_json(stream, 400, origin.as_deref(), &payload);
        }
    }
}

pub fn start_desktop_ipc(
    proxy: EventLoopProxy<DesktopUserEvent>,
    granted_paths: Arc<Mutex<BTreeSet<PathBuf>>>,
) -> (u16, String) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("failed to bind desktop IPC socket");
    let port = listener.local_addr().expect("ipc local_addr").port();
    let mut rand_bytes = [0u8; 32];
    getrandom::getrandom(&mut rand_bytes).expect("OS CSPRNG unavailable for desktop IPC token");
    let mut token = String::with_capacity(64);
    for b in rand_bytes {
        use std::fmt::Write;
        let _ = write!(&mut token, "{b:02x}");
    }
    let token_clone = token.clone();
    let dbs: SqliteMap = Arc::new(Mutex::new(HashMap::new()));

    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            let tok = token_clone.clone();
            let prx = proxy.clone();
            let gr = granted_paths.clone();
            let db_map = dbs.clone();
            std::thread::spawn(move || {
                handle_ipc_conn(incoming, &tok, &prx, &gr, &db_map);
            });
        }
    });

    (port, token)
}
"#,
    );
    src
}

