use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aion_ast::{NodeKind, Program};
use aion_runtime_net::{write_bundled_binary, DesktopBundleConfig, ServerBundleInput};
use serde::{Deserialize, Serialize};

use crate::server_build::{
    collect_dir_files_recursive, collect_wasm_exts_for_program, current_host_triple,
    download_named_stub_to_cache, generate_embedded_server_module, has_local_http_backend,
    stubs_cache_dir, target_exe_suffix,
};
use crate::web_build::{build_web_bundle, WebBuildOptions};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DesktopPlatform {
    Auto,
    Windows,
    Macos,
    Linux,
}

impl Default for DesktopPlatform {
    fn default() -> Self {
        Self::Auto
    }
}

impl DesktopPlatform {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" | "" => Ok(Self::Auto),
            "windows" | "win" | "exe" => Ok(Self::Windows),
            "macos" | "mac" | "darwin" | "osx" => Ok(Self::Macos),
            "linux" => Ok(Self::Linux),
            other => Err(format!(
                "unsupported desktop platform `{other}` (expected auto, windows, macos, or linux)"
            )),
        }
    }

    pub fn resolve(self, target_triple: Option<&str>) -> Self {
        if let Some(t) = target_triple {
            let lower = t.to_ascii_lowercase();
            if lower.contains("windows") {
                return Self::Windows;
            }
            if lower.contains("apple-darwin") || lower.contains("macos") {
                return Self::Macos;
            }
            if lower.contains("linux") {
                return Self::Linux;
            }
        }
        match self {
            Self::Auto => {
                if cfg!(target_os = "windows") {
                    Self::Windows
                } else if cfg!(target_os = "macos") {
                    Self::Macos
                } else {
                    Self::Linux
                }
            }
            other => other,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Windows => "windows",
            Self::Macos => "macos",
            Self::Linux => "linux",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopBuildOptions {
    pub app_name: String,
    pub version_name: String,
    pub build_number: u32,
    pub aion_version: String,
    pub api_base_url: Option<String>,
    pub embed_backend: bool,
    pub platform: DesktopPlatform,
    pub target: Option<String>,
    pub width: u32,
    pub height: u32,
    pub min_width: Option<u32>,
    pub min_height: Option<u32>,
    pub resizable: bool,
    pub out_dir: PathBuf,
    pub debug: bool,
    pub generate_only: bool,
    pub offline: bool,
    pub codegen_rust: bool,
    pub stub_path: Option<PathBuf>,
    pub ext_dir: Option<PathBuf>,
    #[serde(default)]
    pub icon: Option<PathBuf>,
    #[serde(default)]
    pub installer: bool,
    #[serde(default)]
    pub sign_identity: Option<String>,
    #[serde(default)]
    pub bundle_id: Option<String>,
}

impl Default for DesktopBuildOptions {
    fn default() -> Self {
        Self {
            app_name: "AION App".to_string(),
            version_name: "0.1.0".to_string(),
            build_number: 1,
            aion_version: env!("CARGO_PKG_VERSION").to_string(),
            api_base_url: None,
            embed_backend: true,
            platform: DesktopPlatform::Auto,
            target: None,
            width: 1280,
            height: 820,
            min_width: Some(420),
            min_height: Some(520),
            resizable: true,
            out_dir: PathBuf::from("build/desktop"),
            debug: false,
            generate_only: false,
            offline: false,
            codegen_rust: false,
            stub_path: None,
            ext_dir: None,
            icon: None,
            installer: false,
            sign_identity: None,
            bundle_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DesktopBuildResult {
    pub ok: bool,
    pub platform: String,
    pub app_name: String,
    pub version: String,
    pub build_number: u32,
    pub mode: String,
    pub embedded_backend: bool,
    pub embedded_routes: usize,
    pub desktop_ipc: bool,
    pub project_dir: String,
    pub generate_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bundle_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installer_path: Option<String>,
    #[serde(default)]
    pub signed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binary_size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cargo_log: Option<String>,
}

pub(crate) fn sanitize_crate_name(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if (ch == '-' || ch == '_' || ch == ' ') && !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() || trimmed.chars().next().unwrap().is_ascii_digit() {
        format!("aion_app_{trimmed}")
    } else {
        trimmed
    }
}

pub(crate) fn sanitize_exe_stem(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if cleaned.is_empty() {
        "AionApp".to_string()
    } else {
        cleaned
    }
}

pub(crate) fn normalize_semver(ver: &str) -> String {
    let parts: Vec<&str> = ver.trim().split('.').collect();
    match parts.as_slice() {
        [maj] if maj.parse::<u32>().is_ok() => format!("{maj}.0.0"),
        [maj, min] if maj.parse::<u32>().is_ok() && min.parse::<u32>().is_ok() => {
            format!("{maj}.{min}.0")
        }
        [maj, min, pat]
            if maj.parse::<u32>().is_ok()
                && min.parse::<u32>().is_ok()
                && pat.parse::<u32>().is_ok() =>
        {
            format!("{maj}.{min}.{pat}")
        }
        _ => "0.1.0".to_string(),
    }
}

fn xml_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn merge_cargo_dependencies(base: &[(&str, &str)], extra_toml: &str) -> String {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in base {
        map.insert((*k).to_string(), (*v).to_string());
    }
    for line in extra_toml.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            map.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    let mut out = String::new();
    for (k, v) in map {
        out.push_str(&format!("{k} = {v}\n"));
    }
    out
}

fn program_uses_ext(program: &Program, module_id: &str) -> bool {
    program.nodes.iter().any(|n| match &n.kind {
        NodeKind::Ext(ext) => ext.module_id == module_id,
        _ => false,
    })
}

fn generate_desktop_ipc_module(
    has_desktop_ext: bool,
    has_fs_ext: bool,
    has_sqlite_ext: bool,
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
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let stack_addr = (&port as *const u16) as usize;
    let token = format!(
        "{:016x}{:08x}{:016x}",
        nanos as u64,
        std::process::id(),
        stack_addr as u64 ^ (nanos >> 32) as u64
    );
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

/// Generates a self-contained native desktop application project (Windows, macOS, or Linux)
/// using Rust + `tao` + `wry` (system WebView) and optionally embeds the compiled AION `#SRV`/`#API`
/// backend (`axum` + `tokio` + `aion/sqlite` + `aion/fs` + native `#EXT` plugins) in-process for
/// 100% local-first desktop execution.
fn resolve_desktop_target_triple(platform: DesktopPlatform, target: Option<&str>) -> String {
    if let Some(t) = target {
        return t.to_string();
    }
    match platform {
        DesktopPlatform::Windows => "x86_64-pc-windows-msvc".to_string(),
        DesktopPlatform::Macos => "aarch64-apple-darwin".to_string(),
        DesktopPlatform::Linux => "x86_64-unknown-linux-gnu".to_string(),
        DesktopPlatform::Auto => current_host_triple().to_string(),
    }
}

fn resolve_desktop_stub(
    opts: &DesktopBuildOptions,
    resolved_platform: DesktopPlatform,
) -> Result<PathBuf, String> {
    if let Some(ref p) = opts.stub_path {
        if p.is_file() {
            return Ok(p.clone());
        }
        return Err(format!("specified --stub `{}` does not exist", p.display()));
    }
    if let Ok(env_stub) = std::env::var("AION_DESKTOP_STUB") {
        let p = PathBuf::from(env_stub.trim());
        if p.is_file() {
            return Ok(p);
        }
    }

    let target_name = resolve_desktop_target_triple(resolved_platform, opts.target.as_deref());
    let suffix = target_exe_suffix(Some(&target_name));

    let cached_candidate = stubs_cache_dir()
        .map(|cache| cache.join(format!("aion-desktop-stub-{target_name}{suffix}")));
    if let Some(ref candidate) = cached_candidate {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }

    if target_name.eq_ignore_ascii_case(current_host_triple()) {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let sibling = dir.join(format!("aion-desktop-stub{suffix}"));
                if sibling.is_file() {
                    return Ok(sibling);
                }
            }
        }
    }

    if !opts.offline {
        if let Some(ref dest) = cached_candidate {
            if let Ok(downloaded) =
                download_named_stub_to_cache("aion-desktop-stub", &target_name, suffix, dest)
            {
                return Ok(downloaded);
            }
        }
    }

    let expected = cached_candidate
        .map(|c| c.display().to_string())
        .unwrap_or_else(|| format!("~/.aion/stubs/aion-desktop-stub-{target_name}{suffix}"));
    Err(format!(
        "no prebuilt desktop stub found for target `{target_name}`. Place `aion-desktop-stub-{target_name}{suffix}` at `{expected}`, pass `--stub <path>`, or use `--codegen-rust`."
    ))
}

/// Packages a cross-platform AION desktop app directly into a standalone executable via `AIONBIN1`
/// using a prebuilt `aion-desktop-stub`, requiring zero `rustc` or `cargo` on the build machine.
pub fn build_desktop_standalone(
    program: &Program,
    opts: &DesktopBuildOptions,
) -> Result<DesktopBuildResult, String> {
    let resolved_platform = opts.platform.resolve(opts.target.as_deref());
    let stub = resolve_desktop_stub(opts, resolved_platform)?;
    let target_name = resolve_desktop_target_triple(resolved_platform, opts.target.as_deref());
    let suffix = target_exe_suffix(Some(&target_name));
    let exe_stem = sanitize_exe_stem(&opts.app_name);
    let bin_path = opts.out_dir.join(format!("{exe_stem}{suffix}"));

    let uniq = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_web_dir = std::env::temp_dir().join(format!("aion_desktop_web_{uniq}"));
    let use_wasm = should_use_wasm_for_desktop(false);
    let web_opts = WebBuildOptions {
        app_name: opts.app_name.clone(),
        version_name: opts.version_name.clone(),
        build_number: opts.build_number,
        aion_version: opts.aion_version.clone(),
        api_base_url: opts.api_base_url.clone(),
        out_dir: tmp_web_dir.clone(),
        release: !opts.debug,
        wasm: use_wasm,
        ..Default::default()
    };
    build_web_bundle(program, &web_opts)?;
    let mut web_assets = Vec::new();
    collect_dir_files_recursive(&tmp_web_dir, &tmp_web_dir, &mut web_assets)?;
    let _ = fs::remove_dir_all(&tmp_web_dir);

    let wasm_exts = collect_wasm_exts_for_program(program, opts.ext_dir.as_deref())?;
    let should_embed =
        opts.embed_backend && opts.api_base_url.is_none() && has_local_http_backend(program);
    let embedded_routes = if should_embed {
        program
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Api(_)))
            .count()
    } else {
        0
    };

    let bundle_input = ServerBundleInput {
        app_name: opts.app_name.clone(),
        version: format!("{}+{}", opts.version_name, opts.build_number),
        default_mode: Some(if opts.debug { "debug" } else { "prod" }.to_string()),
        desktop: Some(DesktopBundleConfig {
            title: opts.app_name.clone(),
            width: opts.width,
            height: opts.height,
            min_width: opts.min_width,
            min_height: opts.min_height,
            resizable: opts.resizable,
            embed_backend: should_embed,
            api_base_url: opts.api_base_url.clone(),
        }),
        program: program.clone(),
        wasm_exts,
        web_assets,
    };

    let info = write_bundled_binary(&stub, &bin_path, &bundle_input)?;

    let (bundle_path, installer_path, signed) = package_desktop_artifacts(
        resolved_platform,
        &opts.out_dir,
        &bin_path,
        opts,
    )?;

    Ok(DesktopBuildResult {
        ok: true,
        platform: resolved_platform.as_str().to_string(),
        app_name: opts.app_name.clone(),
        version: opts.version_name.clone(),
        build_number: opts.build_number,
        mode: if opts.debug { "debug" } else { "release" }.to_string(),
        embedded_backend: should_embed,
        embedded_routes,
        desktop_ipc: program_uses_ext(program, "aion/desktop"),
        project_dir: opts.out_dir.display().to_string(),
        generate_only: false,
        binary_path: Some(bin_path.display().to_string()),
        bundle_path,
        installer_path,
        signed,
        binary_size_bytes: Some(info.total_size),
        cargo_log: None,
    })
}

fn generate_linux_desktop_entry(app_name: &str, exe_stem: &str, version: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName={app_name}\nVersion={version}\nExec={exe_stem}\nTerminal=false\nCategories=Utility;\n"
    )
}

fn generate_windows_inno_script(
    app_name: &str,
    exe_name: &str,
    version: &str,
    bundle_id: &str,
    out_dir: &Path,
) -> String {
    let out_str = out_dir.display();
    format!(
        "; Generated by AION desktop packager (Inno Setup)\n[Setup]\nAppId={{{{{bundle_id}}}}}\nAppName={app_name}\nAppVersion={version}\nDefaultDirName={{autopf}}\\{app_name}\nDefaultGroupName={app_name}\nOutputDir={out_str}\nOutputBaseFilename={exe_name}-{version}-setup\nCompression=lzma\nSolidCompression=yes\nArchitecturesInstallIn64BitMode=x64compatible\n\n[Files]\nSource: \"{out_str}\\{exe_name}.exe\"; DestDir: \"{{app}}\"; Flags: ignoreversion\n\n[Icons]\nName: \"{{autoprograms}}\\{app_name}\"; Filename: \"{{app}}\\{exe_name}.exe\"\n"
    )
}

fn generate_linux_deb_control(pkg_name: &str, app_name: &str, version: &str) -> String {
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "amd64" };
    format!(
        "Package: {pkg_name}\nVersion: {version}\nSection: utils\nPriority: optional\nArchitecture: {arch}\nMaintainer: {app_name} <noreply@example.com>\nDescription: {app_name} packaged by AION\n"
    )
}

fn package_desktop_artifacts(
    resolved_platform: DesktopPlatform,
    out_dir: &Path,
    bin_path: &Path,
    opts: &DesktopBuildOptions,
) -> Result<(Option<String>, Option<String>, bool), String> {
    let crate_name = sanitize_crate_name(&opts.app_name);
    let exe_stem = sanitize_crate_name(&opts.app_name);
    let semver = normalize_semver(&opts.version_name);
    let bundle_id = opts
        .bundle_id
        .clone()
        .unwrap_or_else(|| format!("dev.aion.{}", crate_name.replace('_', "-")));
    let mut signed = false;

    match resolved_platform {
        DesktopPlatform::Macos => {
            let app_bundle = out_dir.join(format!("{exe_stem}.app"));
            let macos_dir = app_bundle.join("Contents").join("MacOS");
            fs::create_dir_all(&macos_dir)
                .map_err(|e| format!("failed to create {}: {e}", macos_dir.display()))?;
            let bundled_bin = macos_dir.join(&exe_stem);
            fs::copy(bin_path, &bundled_bin).map_err(|e| {
                format!("failed to copy {} into macOS app bundle: {e}", bin_path.display())
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = fs::metadata(&bundled_bin) {
                    let mut perms = meta.permissions();
                    perms.set_mode(0o755);
                    let _ = fs::set_permissions(&bundled_bin, perms);
                }
            }
            let has_icon = bundle_macos_app_icon(&app_bundle, out_dir, opts.icon.as_deref());
            let plist = format_macos_info_plist(
                &exe_stem,
                &bundle_id,
                &opts.app_name,
                &semver,
                opts.build_number,
                has_icon,
            );
            fs::write(app_bundle.join("Contents").join("Info.plist"), plist)
                .map_err(|e| format!("failed to write Info.plist: {e}"))?;

            if let Some(ref identity) = opts.sign_identity {
                let status = Command::new("codesign")
                    .args([
                        "--force",
                        "--deep",
                        "--options",
                        "runtime",
                        "--sign",
                        identity,
                    ])
                    .arg(&app_bundle)
                    .status()
                    .map_err(|e| format!("codesign failed to execute: {e}"))?;
                if !status.success() {
                    return Err("codesign failed".to_string());
                }
                signed = true;
            }

            let installer_path = if opts.installer {
                let dmg_path = out_dir.join(format!("{exe_stem}-{semver}.dmg"));
                let _ = fs::remove_file(&dmg_path);
                let status = Command::new("hdiutil")
                    .args(["create", "-volname", &opts.app_name, "-srcfolder"])
                    .arg(&app_bundle)
                    .args(["-ov", "-format", "UDZO"])
                    .arg(&dmg_path)
                    .status();
                match status {
                    Ok(s) if s.success() => Some(dmg_path.display().to_string()),
                    _ => None,
                }
            } else {
                None
            };
            Ok((Some(app_bundle.display().to_string()), installer_path, signed))
        }
        DesktopPlatform::Linux => {
            if !opts.installer {
                return Ok((None, None, false));
            }
            let pkg_name = crate_name.replace('_', "-");
            let pkg_dir = out_dir.join(format!("{pkg_name}_{semver}"));
            let bin_dir = pkg_dir.join("usr").join("local").join("bin");
            let app_dir = pkg_dir.join("usr").join("share").join("applications");
            let ctrl_dir = pkg_dir.join("DEBIAN");
            fs::create_dir_all(&bin_dir).map_err(|e| e.to_string())?;
            fs::create_dir_all(&app_dir).map_err(|e| e.to_string())?;
            fs::create_dir_all(&ctrl_dir).map_err(|e| e.to_string())?;
            let dst_bin = bin_dir.join(&exe_stem);
            fs::copy(bin_path, &dst_bin).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = fs::metadata(&dst_bin) {
                    let mut perms = meta.permissions();
                    perms.set_mode(0o755);
                    let _ = fs::set_permissions(&dst_bin, perms);
                }
            }
            fs::write(
                app_dir.join(format!("{pkg_name}.desktop")),
                generate_linux_desktop_entry(&opts.app_name, &exe_stem, &semver),
            )
            .map_err(|e| e.to_string())?;
            fs::write(
                ctrl_dir.join("control"),
                generate_linux_deb_control(&pkg_name, &opts.app_name, &semver),
            )
            .map_err(|e| e.to_string())?;
            let deb_path = out_dir.join(format!("{pkg_name}_{semver}.deb"));
            let status = Command::new("dpkg-deb")
                .arg("--build")
                .arg(&pkg_dir)
                .arg(&deb_path)
                .status();
            let installer_path = match status {
                Ok(s) if s.success() => deb_path.display().to_string(),
                _ => pkg_dir.display().to_string(),
            };
            Ok((Some(pkg_dir.display().to_string()), Some(installer_path), false))
        }
        DesktopPlatform::Windows => {
            if let Some(ref identity) = opts.sign_identity {
                let status = Command::new("signtool")
                    .args(["sign", "/fd", "SHA256", "/n", identity])
                    .arg(bin_path)
                    .status();
                if matches!(status, Ok(s) if s.success()) {
                    signed = true;
                }
            }
            if !opts.installer {
                return Ok((None, None, signed));
            }
            let iss_path = out_dir.join(format!("{exe_stem}-{semver}.iss"));
            fs::write(
                &iss_path,
                generate_windows_inno_script(
                    &opts.app_name,
                    &exe_stem,
                    &semver,
                    &bundle_id,
                    out_dir,
                ),
            )
            .map_err(|e| format!("failed to write Inno Setup script: {e}"))?;
            let status = Command::new("iscc").arg(&iss_path).status();
            let setup_exe = out_dir.join(format!("{exe_stem}-{semver}-setup.exe"));
            let installer_path = match status {
                Ok(s) if s.success() && setup_exe.is_file() => setup_exe.display().to_string(),
                _ => iss_path.display().to_string(),
            };
            Ok((None, Some(installer_path), signed))
        }
        DesktopPlatform::Auto => Ok((None, None, false)),
    }
}

pub fn build_desktop_app(
    program: &Program,
    opts: &DesktopBuildOptions,
) -> Result<DesktopBuildResult, String> {
    if !opts.generate_only && !opts.codegen_rust {
        return build_desktop_standalone(program, opts);
    }
    let resolved_platform = opts.platform.resolve(opts.target.as_deref());
    let project_dir = &opts.out_dir;
    let assets_dir = project_dir.join("assets");
    let src_dir = project_dir.join("src");
    fs::create_dir_all(&src_dir)
        .map_err(|e| format!("failed to create {}: {e}", src_dir.display()))?;

    // 1. Generate the full AION static web bundle (all 16 primitives + icons + bundle JSON) into assets/.
    let use_wasm = should_use_wasm_for_desktop(opts.generate_only);
    let web_opts = WebBuildOptions {
        app_name: opts.app_name.clone(),
        version_name: opts.version_name.clone(),
        build_number: opts.build_number,
        aion_version: opts.aion_version.clone(),
        api_base_url: opts.api_base_url.clone(),
        out_dir: assets_dir.clone(),
        release: !opts.debug,
        wasm: use_wasm,
        ..Default::default()
    };
    build_web_bundle(program, &web_opts)?;

    // 2. Optionally compile local `#SRV` + `#API` endpoints into an embedded Rust module.
    let should_embed =
        opts.embed_backend && opts.api_base_url.is_none() && has_local_http_backend(program);
    let embedded = if should_embed {
        Some(generate_embedded_server_module(
            program,
            opts.ext_dir.as_ref(),
        )?)
    } else {
        None
    };

    let embedded_backend = embedded.is_some();
    let embedded_routes = embedded.as_ref().map(|e| e.routes).unwrap_or(0);

    if let Some(ref emb) = embedded {
        fs::write(src_dir.join("embedded_server.rs"), &emb.module_rs)
            .map_err(|e| format!("failed to write src/embedded_server.rs: {e}"))?;
        if !emb.extra_files.is_empty() {
            let sub_dir = src_dir.join("embedded_server");
            fs::create_dir_all(&sub_dir)
                .map_err(|e| format!("failed to create {}: {e}", sub_dir.display()))?;
            for (rel, content) in &emb.extra_files {
                let target_path = sub_dir.join(rel);
                if let Some(parent) = target_path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
                }
                fs::write(&target_path, content)
                    .map_err(|e| format!("failed to write {}: {e}", target_path.display()))?;
            }
        }
    }

    let crate_name = sanitize_crate_name(&opts.app_name);
    let exe_stem = sanitize_exe_stem(&opts.app_name);
    let semver = normalize_semver(&opts.version_name);
    let mode = if opts.debug { "debug" } else { "release" };

    let has_desktop_ext = program_uses_ext(program, "aion/desktop");
    let has_fs_ext = program_uses_ext(program, "aion/fs");
    let has_sqlite_ext = program_uses_ext(program, "aion/sqlite");
    let desktop_ipc = has_desktop_ext || has_fs_ext || has_sqlite_ext;

    if desktop_ipc {
        let ipc_rs = generate_desktop_ipc_module(has_desktop_ext, has_fs_ext, has_sqlite_ext);
        fs::write(src_dir.join("desktop_ipc.rs"), ipc_rs)
            .map_err(|e| format!("failed to write src/desktop_ipc.rs: {e}"))?;
    }

    // 3. Write standalone Cargo.toml with `[workspace]` isolation and deduplicated dependencies.
    let mut base_deps: Vec<(&str, &str)> = vec![("tao", "\"0.30\""), ("wry", "\"0.47\"")];
    if desktop_ipc {
        base_deps.push(("serde", "{ version = \"1.0\", features = [\"derive\"] }"));
        base_deps.push(("serde_json", "\"1.0\""));
    }
    if has_desktop_ext {
        base_deps.push(("rfd", "\"0.15\""));
    }
    if has_sqlite_ext && desktop_ipc {
        base_deps.push((
            "rusqlite",
            "{ version = \"0.32\", features = [\"bundled\"] }",
        ));
    }
    let extra_deps = embedded
        .as_ref()
        .map(|e| e.dependencies_toml.as_str())
        .unwrap_or("");
    let merged_deps = merge_cargo_dependencies(&base_deps, extra_deps);
    let mut win_icon_build_deps = String::new();
    if resolved_platform == DesktopPlatform::Windows {
        if let Some(ref icon_path) = opts.icon {
            let resolved_icon = if icon_path.is_file() {
                Some(icon_path.clone())
            } else {
                std::env::current_dir()
                    .ok()
                    .map(|c| c.join(icon_path))
                    .filter(|p| p.is_file())
            };
            if let Some(src_icon) = resolved_icon {
                let is_ico = src_icon
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("ico"));
                if is_ico {
                    let dst_ico = assets_dir.join("AppIcon.ico");
                    let _ = fs::copy(&src_icon, &dst_ico);
                    win_icon_build_deps.push_str(
                        "\n[target.'cfg(windows)'.build-dependencies]\nwinresource = \"0.1\"\n",
                    );
                    let build_rs = r#"fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/AppIcon.ico");
        let _ = res.compile();
    }
}
"#;
                    fs::write(project_dir.join("build.rs"), build_rs)
                        .map_err(|e| format!("failed to write build.rs: {e}"))?;
                }
            }
        }
    }

    let cargo_toml = format!(
        r#"[workspace]

[package]
name = "{crate_name}"
version = "{semver}"
edition = "2021"

[dependencies]
{merged_deps}{win_icon_build_deps}
[profile.release]
opt-level = "s"
lto = true
codegen-units = 1
strip = true
"#
    );
    fs::write(project_dir.join("Cargo.toml"), cargo_toml)
        .map_err(|e| format!("failed to write Cargo.toml: {e}"))?;

    // 4. Write cross-platform src/main.rs (Windows WebView2, macOS WKWebView, Linux WebKitGTK).
    let escaped_title = opts.app_name.replace('\\', "\\\\").replace('"', "\\\"");
    let width = opts.width.max(390) as f64;
    let height = opts.height.max(500) as f64;
    let min_size_chain = match (opts.min_width, opts.min_height) {
        (Some(mw), Some(mh)) => format!(
            "\n        .with_min_inner_size(LogicalSize::new({:.1}, {:.1}))",
            mw.max(320) as f64,
            mh.max(360) as f64
        ),
        _ => String::new(),
    };
    let resizable_lit = if opts.resizable { "true" } else { "false" };

    let mut mod_decls = String::new();
    if embedded_backend {
        mod_decls.push_str("mod embedded_server;\n");
    }
    if desktop_ipc {
        mod_decls.push_str("mod desktop_ipc;\n");
    }
    if !mod_decls.is_empty() {
        mod_decls.push('\n');
    }

    let event_loop_imports = if desktop_ipc {
        "use tao::event_loop::{ControlFlow, EventLoopBuilder};"
    } else {
        "use tao::event_loop::{ControlFlow, EventLoop};"
    };

    let mut startup_lines = String::new();
    if embedded_backend || desktop_ipc {
        startup_lines.push_str("    let mut init_script = String::new();\n");
    }
    if embedded_backend {
        startup_lines.push_str(
            "    let api_port = embedded_server::start_embedded_server();\n    init_script.push_str(&format!(\"window.__AION_API_BASE_URL__ = \\\"http://127.0.0.1:{api_port}\\\";\\n\"));\n",
        );
    }
    if desktop_ipc {
        startup_lines.push_str(
            r#"    let event_loop = EventLoopBuilder::<desktop_ipc::DesktopUserEvent>::with_user_event().build();
    let granted_paths = std::sync::Arc::new(std::sync::Mutex::new(std::collections::BTreeSet::new()));
    let (ipc_port, ipc_token) = desktop_ipc::start_desktop_ipc(event_loop.create_proxy(), granted_paths.clone());
    init_script.push_str(&format!("window.__AION_DESKTOP_IPC__ = {{ url: \"http://127.0.0.1:{ipc_port}/__aion/ext\", token: \"{ipc_token}\" }};\n"));
"#,
        );
    } else {
        startup_lines.push_str("    let event_loop = EventLoop::new();\n");
    }

    let init_script_chain = if embedded_backend || desktop_ipc {
        "\n        .with_initialization_script(&init_script)"
    } else {
        ""
    };

    let event_loop_handler = if desktop_ipc {
        r#"    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent {
                event: WindowEvent::DroppedFile(path),
                ..
            } => {
                if let Ok(mut g) = granted_paths.lock() {
                    g.insert(path.clone());
                }
                let p_json = serde_json::to_string(&path.to_string_lossy().to_string()).unwrap_or_else(|_| "\"\"".to_string());
                let js = format!("window.dispatchEvent(new CustomEvent('aion:file-drop', {{ detail: {{ path: {p_json} }} }}));");
                let _ = webview.evaluate_script(&js);
            }
            Event::UserEvent(user_ev) => {
                desktop_ipc::handle_user_event(user_ev, &window, control_flow, &granted_paths);
            }
            _ => {}
        }
    });"#
    } else {
        r#"    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control_flow = ControlFlow::Exit;
        }
    });"#
    };

    let has_wasm_pkg = assets_dir.join("pkg/aion_web_wasm.js").is_file()
        && assets_dir.join("pkg/aion_web_wasm_bg.wasm").is_file();
    let wasm_consts = if has_wasm_pkg {
        "const WASM_JS: &[u8] = include_bytes!(\"../assets/pkg/aion_web_wasm.js\");\nconst WASM_BG: &[u8] = include_bytes!(\"../assets/pkg/aion_web_wasm_bg.wasm\");\n"
    } else {
        ""
    };
    let wasm_routes = if has_wasm_pkg {
        "                \"/pkg/aion_web_wasm.js\" => (\"application/javascript; charset=utf-8\", WASM_JS),\n                \"/pkg/aion_web_wasm_bg.wasm\" => (\"application/wasm\", WASM_BG),\n"
    } else {
        ""
    };

    let main_rs = format!(
        r#"#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

{mod_decls}use std::borrow::Cow;
use tao::dpi::LogicalSize;
use tao::event::{{Event, WindowEvent}};
{event_loop_imports}
use tao::window::WindowBuilder;
use wry::http::{{header::CONTENT_TYPE, Response}};
use wry::WebViewBuilder;

const INDEX_HTML: &[u8] = include_bytes!("../assets/index.html");
const BUNDLE_JSON: &[u8] = include_bytes!("../assets/aion_bundle.json");
const VERSION_JSON: &[u8] = include_bytes!("../assets/version.json");
const SCHEMA_PROTO: &[u8] = include_bytes!("../assets/schema.proto");
{wasm_consts}
#[cfg(target_os = "windows")]
const APP_URL: &str = "http://aion.localhost/index.html";
#[cfg(not(target_os = "windows"))]
const APP_URL: &str = "aion://localhost/index.html";

fn main() -> wry::Result<()> {{
{startup_lines}    let window = WindowBuilder::new()
        .with_title("{escaped_title}")
        .with_inner_size(LogicalSize::new({width:.1}, {height:.1})){min_size_chain}
        .with_resizable({resizable_lit})
        .build(&event_loop)
        .expect("failed to create native desktop window");

    let builder = WebViewBuilder::new()
        .with_custom_protocol("aion".into(), |_id, request| {{
            let path = request.uri().path();
            let (mime, body): (&str, &'static [u8]) = match path {{
                "/" | "/index.html" => ("text/html; charset=utf-8", INDEX_HTML),
                "/aion_bundle.json" => ("application/json; charset=utf-8", BUNDLE_JSON),
                "/version.json" => ("application/json; charset=utf-8", VERSION_JSON),
                "/schema.proto" => ("text/plain; charset=utf-8", SCHEMA_PROTO),
{wasm_routes}                _ => ("text/html; charset=utf-8", INDEX_HTML),
            }};
            Response::builder()
                .status(200)
                .header(CONTENT_TYPE, mime)
                .body(Cow::Borrowed(body))
                .unwrap()
        }}){init_script_chain}
        .with_url(APP_URL);

    #[cfg(target_os = "linux")]
    let _webview = {{
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window
            .default_vbox()
            .expect("failed to get GTK vbox for Linux WebView");
        builder.build_gtk(vbox)?
    }};
    #[cfg(not(target_os = "linux"))]
    let _webview = builder.build(&window)?;

{event_loop_handler}
}}
"#
    );
    fs::write(src_dir.join("main.rs"), main_rs)
        .map_err(|e| format!("failed to write src/main.rs: {e}"))?;

    if opts.generate_only {
        return Ok(DesktopBuildResult {
            ok: true,
            platform: resolved_platform.as_str().to_string(),
            app_name: opts.app_name.clone(),
            version: format!("{}+{}", opts.version_name, opts.build_number),
            build_number: opts.build_number,
            mode: mode.to_string(),
            embedded_backend,
            embedded_routes,
            desktop_ipc,
            project_dir: project_dir.display().to_string(),
            generate_only: true,
            binary_path: None,
            bundle_path: None,
            installer_path: None,
            signed: false,
            binary_size_bytes: None,
            cargo_log: None,
        });
    }

    // 5. Compile native desktop binary via Cargo.
    let mut cmd = Command::new("cargo");
    cmd.arg("build");
    if !opts.debug {
        cmd.arg("--release");
    }
    if opts.offline {
        cmd.arg("--offline");
    }
    if let Some(ref target) = opts.target {
        cmd.arg("--target").arg(target);
    }
    cmd.current_dir(project_dir);

    let output = cmd
        .output()
        .map_err(|e| format!("failed to invoke cargo for desktop build: {e}"))?;
    let combined_log = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !output.status.success() {
        return Err(format!(
            "Desktop ({}) cargo build failed (exit {:?}):\n{}",
            resolved_platform.as_str(),
            output.status.code(),
            combined_log.trim()
        ));
    }

    let profile_dir = if opts.debug { "debug" } else { "release" };
    let exe_suffix = if resolved_platform == DesktopPlatform::Windows {
        ".exe"
    } else {
        ""
    };
    let built_bin = if let Some(ref target) = opts.target {
        project_dir
            .join("target")
            .join(target)
            .join(profile_dir)
            .join(format!("{crate_name}{exe_suffix}"))
    } else {
        project_dir
            .join("target")
            .join(profile_dir)
            .join(format!("{crate_name}{exe_suffix}"))
    };
    if !built_bin.is_file() {
        return Err(format!(
            "cargo succeeded but expected executable was not found at {}",
            built_bin.display()
        ));
    }

    let final_bin = project_dir.join(format!("{exe_stem}{exe_suffix}"));
    fs::copy(&built_bin, &final_bin).map_err(|e| {
        format!(
            "failed to copy {} to {}: {e}",
            built_bin.display(),
            final_bin.display()
        )
    })?;
    let binary_size_bytes = fs::metadata(&final_bin).map(|m| m.len()).ok();

    // 6. On macOS, Linux, or Windows, assemble native bundles/installers when requested.
    let (bundle_path, installer_path, signed) =
        package_desktop_artifacts(resolved_platform, project_dir, &final_bin, opts)?;

    Ok(DesktopBuildResult {
        ok: true,
        platform: resolved_platform.as_str().to_string(),
        app_name: opts.app_name.clone(),
        version: format!("{}+{}", opts.version_name, opts.build_number),
        build_number: opts.build_number,
        mode: mode.to_string(),
        embedded_backend,
        embedded_routes,
        desktop_ipc,
        project_dir: project_dir.display().to_string(),
        generate_only: false,
        binary_path: Some(final_bin.display().to_string()),
        bundle_path,
        installer_path,
        signed,
        binary_size_bytes,
        cargo_log: None,
    })
}

fn should_use_wasm_for_desktop(generate_only: bool) -> bool {
    if let Ok(val) = std::env::var("AION_DESKTOP_WASM") {
        let lower = val.trim().to_ascii_lowercase();
        if matches!(lower.as_str(), "1" | "true" | "yes" | "on") {
            return true;
        }
        if matches!(lower.as_str(), "0" | "false" | "no" | "off") {
            return false;
        }
    }
    if generate_only {
        return false;
    }
    let has_target = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .is_ok_and(|o| {
            o.status.success()
                && String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|l| l.trim() == "wasm32-unknown-unknown")
        });
    if !has_target {
        return false;
    }
    Command::new("wasm-bindgen")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn format_macos_info_plist(
    exe_stem: &str,
    bundle_id: &str,
    app_name: &str,
    semver: &str,
    build_number: u32,
    has_icon: bool,
) -> String {
    let icon_entry = if has_icon {
        "    <key>CFBundleIconFile</key>\n    <string>AppIcon</string>\n"
    } else {
        ""
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleExecutable</key>
    <string>{exec_xml}</string>
{icon_entry}    <key>CFBundleIdentifier</key>
    <string>{bundle_id_xml}</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>{name_xml}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>{ver_xml}</string>
    <key>CFBundleVersion</key>
    <string>{build_num}</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
"#,
        exec_xml = xml_escape(exe_stem),
        icon_entry = icon_entry,
        bundle_id_xml = xml_escape(bundle_id),
        name_xml = xml_escape(app_name),
        ver_xml = xml_escape(semver),
        build_num = build_number,
    )
}

fn pack_png_entries_as_icns(entries: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let total_len: u32 = 8 + entries
        .iter()
        .map(|(_, data)| 8u32.saturating_add(data.len() as u32))
        .sum::<u32>();
    let mut out = Vec::with_capacity(total_len as usize);
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&total_len.to_be_bytes());
    for (ostype, data) in entries {
        let chunk_len = 8u32.saturating_add(data.len() as u32);
        out.extend_from_slice(ostype);
        out.extend_from_slice(&chunk_len.to_be_bytes());
        out.extend_from_slice(data);
    }
    out
}

/// Populates `Contents/Resources/AppIcon.icns` inside a macOS `.app` bundle.
///
/// Prefers a pre-built `AppIcon.icns` from the app's assets directory; otherwise
/// packs a custom PNG icon (or the embedded AION default icon) into a standard
/// PNG-backed `.icns` container (using `sips` on macOS for multi-resolution
/// representations when available).
fn bundle_macos_app_icon(
    app_bundle: &Path,
    project_dir: &Path,
    explicit_icon: Option<&Path>,
) -> bool {
    let resources_dir = app_bundle.join("Contents").join("Resources");
    if fs::create_dir_all(&resources_dir).is_err() {
        return false;
    }
    let icns_dst = resources_dir.join("AppIcon.icns");

    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(app_root) = project_dir.parent().and_then(Path::parent) {
        roots.push(app_root.to_path_buf());
    }
    if let Some(parent) = project_dir.parent() {
        roots.push(parent.to_path_buf());
    }
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }

    let mut explicit_png: Option<PathBuf> = None;
    if let Some(icon_path) = explicit_icon {
        let resolved = if icon_path.is_file() {
            Some(icon_path.to_path_buf())
        } else {
            roots
                .iter()
                .map(|r| r.join(icon_path))
                .find(|p| p.is_file())
        };
        if let Some(found) = resolved {
            let ext = found
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if ext == "icns" {
                if fs::copy(&found, &icns_dst).is_ok() {
                    return true;
                }
            } else if ext == "png" {
                explicit_png = Some(found);
            }
        }
    }

    if explicit_png.is_none() {
        let icns_candidates = [
            "assets/AppIcon.icns",
            "assets/icons/macos/AppIcon.icns",
            "assets/icons/AppIcon.icns",
            "AppIcon.icns",
        ];
        for root in &roots {
            for rel in &icns_candidates {
                let cand = root.join(rel);
                if cand.is_file() && fs::copy(&cand, &icns_dst).is_ok() {
                    return true;
                }
            }
        }
    }

    let png_candidates = [
        "assets/AppIcon.png",
        "assets/icons/macos/AppIcon-1024.png",
        "assets/icons/AppIcon-1024.png",
        "assets/icons/icon-1024.png",
        "assets/icons/ios/AppIcon-1024.png",
        "assets/icons/icon-512.png",
        "assets/aion-icon.png",
    ];
    let mut custom_png: Option<PathBuf> = explicit_png;
    if custom_png.is_none() {
        'search: for root in &roots {
            for rel in &png_candidates {
                let cand = root.join(rel);
                if cand.is_file() {
                    custom_png = Some(cand);
                    break 'search;
                }
            }
        }
    }

    let tmp_root = std::env::temp_dir().join(format!("aion_macos_icon_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_root);
    let mut entries: Vec<([u8; 4], Vec<u8>)> = Vec::new();

    let src_png_bytes = custom_png
        .as_ref()
        .and_then(|p| fs::read(p).ok())
        .unwrap_or_else(|| include_bytes!("../../../assets/icons/ios/AppIcon-1024.png").to_vec());

    if cfg!(target_os = "macos") && fs::create_dir_all(&tmp_root).is_ok() {
        let src_png_path = match custom_png {
            Some(p) => p,
            None => {
                let fallback = tmp_root.join("src.png");
                if fs::write(&fallback, &src_png_bytes).is_ok() {
                    fallback
                } else {
                    let _ = fs::remove_dir_all(&tmp_root);
                    let icns = pack_png_entries_as_icns(&[(*b"ic10", src_png_bytes)]);
                    return fs::write(&icns_dst, icns).is_ok();
                }
            }
        };

        let specs: &[(u32, [u8; 4])] = &[
            (32, *b"ic11"),   // 16x16@2x
            (64, *b"ic12"),   // 32x32@2x
            (128, *b"ic07"),  // 128x128
            (256, *b"ic08"),  // 256x256
            (256, *b"ic13"),  // 128x128@2x
            (512, *b"ic09"),  // 512x512
            (512, *b"ic14"),  // 256x256@2x
            (1024, *b"ic10"), // 512x512@2x
        ];
        for (px, ostype) in specs {
            let out_file = tmp_root.join(format!("{px}_{}.png", std::str::from_utf8(ostype).unwrap_or("ic")));
            let status = Command::new("sips")
                .args([
                    "-s",
                    "format",
                    "png",
                    "-z",
                    &px.to_string(),
                    &px.to_string(),
                    &src_png_path.to_string_lossy(),
                    "--out",
                    &out_file.to_string_lossy(),
                ])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            if matches!(status, Ok(s) if s.success()) {
                if let Ok(bytes) = fs::read(&out_file) {
                    entries.push((*ostype, bytes));
                }
            }
        }
        let _ = fs::remove_dir_all(&tmp_root);
    }

    if entries.is_empty() {
        entries.push((*b"ic10", src_png_bytes));
    }
    let icns = pack_png_entries_as_icns(&entries);
    fs::write(&icns_dst, icns).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use aion_parser::parse_program;

    #[test]
    fn macos_info_plist_includes_cf_bundle_icon_file_when_present() {
        let with_icon =
            format_macos_info_plist("MyApp", "dev.aion.myapp", "My App", "1.0.0", 1, true);
        assert!(with_icon.contains("<key>CFBundleIconFile</key>"));
        assert!(with_icon.contains("<string>AppIcon</string>"));

        let without_icon =
            format_macos_info_plist("MyApp", "dev.aion.myapp", "My App", "1.0.0", 1, false);
        assert!(!without_icon.contains("CFBundleIconFile"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_bundle_app_icon_generates_icns_file() {
        let tmp = std::env::temp_dir().join(format!(
            "aion_macos_bundle_icon_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let app_bundle = tmp.join("build/desktop/TestApp.app");
        let project_dir = tmp.join("build/desktop");
        fs::create_dir_all(&project_dir).unwrap();

        let ok = bundle_macos_app_icon(&app_bundle, &project_dir, None);
        assert!(ok, "expected AppIcon.icns generation to succeed on macOS");
        let icns = app_bundle.join("Contents/Resources/AppIcon.icns");
        assert!(icns.is_file());
        let bytes = fs::read(&icns).unwrap();
        assert!(bytes.len() > 16);
        assert_eq!(&bytes[0..4], b"icns");
        let declared_len = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
        assert_eq!(declared_len, bytes.len());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn desktop_icon_from_toml_copies_custom_icns() {
        let meta = crate::web_build::ProjectMeta::parse_toml_str(
            "[project]\nname = \"PROMG\"\nicon = \"assets/AppIcon.icns\"\n",
        );
        assert_eq!(meta.icon.as_deref(), Some("assets/AppIcon.icns"));

        let tmp = std::env::temp_dir().join(format!(
            "aion_custom_icns_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let assets_dir = tmp.join("assets");
        fs::create_dir_all(&assets_dir).unwrap();
        let fake_icns = b"icns\x00\x00\x00\x10FAKEICON";
        fs::write(assets_dir.join("AppIcon.icns"), fake_icns).unwrap();

        let project_dir = tmp.join("build/desktop");
        let app_bundle = project_dir.join("PROMG.app");
        fs::create_dir_all(&project_dir).unwrap();

        let ok = bundle_macos_app_icon(
            &app_bundle,
            &project_dir,
            Some(Path::new("assets/AppIcon.icns")),
        );
        assert!(ok);
        let copied = fs::read(app_bundle.join("Contents/Resources/AppIcon.icns")).unwrap();
        assert_eq!(copied, fake_icns);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn desktop_main_rs_embeds_and_serves_wasm_assets_when_present() {
        let src = r#"
#N_root:ROOT[w:100%, h:100%, bg:#FFFFFF]{#N_txt}
#N_txt:TXT[size:18, weight:600, color:#0F172A]{"Hola Desktop"}
"#;
        let prog = parse_program(src).unwrap();
        let tmp = std::env::temp_dir().join(format!(
            "aion_desktop_wasm_assets_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let pkg_dir = tmp.join("assets/pkg");
        fs::create_dir_all(&pkg_dir).unwrap();
        fs::write(pkg_dir.join("aion_web_wasm.js"), "export default function() {}").unwrap();
        fs::write(pkg_dir.join("aion_web_wasm_bg.wasm"), b"\0asm\x01\0\0\0").unwrap();

        let opts = DesktopBuildOptions {
            app_name: "WasmDesk".to_string(),
            out_dir: tmp.clone(),
            codegen_rust: true,
            generate_only: true,
            ..Default::default()
        };
        let res = build_desktop_app(&prog, &opts).unwrap();
        assert!(res.ok);
        let main_rs = fs::read_to_string(tmp.join("src/main.rs")).unwrap();
        assert!(main_rs.contains("include_bytes!(\"../assets/pkg/aion_web_wasm.js\")"));
        assert!(main_rs.contains("include_bytes!(\"../assets/pkg/aion_web_wasm_bg.wasm\")"));
        assert!(main_rs.contains("\"/pkg/aion_web_wasm.js\" => (\"application/javascript; charset=utf-8\", WASM_JS)"));
        assert!(main_rs.contains("\"/pkg/aion_web_wasm_bg.wasm\" => (\"application/wasm\", WASM_BG)"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn generates_local_first_desktop_project_with_embedded_sqlite_backend() {
        let src = r#"
#EXT:db = "aion/sqlite@1.0"
#SRV_local:HTTP[port:18080, mode:prod]
#M_Note:Note{id:str, title:str}
#API_notes:#SRV_local.GET["/v1/notes"] OUT{list<#M_Note>} {
  db.open("notes.db") ? ERR(500, "db_err")
  [] -> RET
}
#S_notes:list<#M_Note> = []
#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_btn}
#N_btn:BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->CALL(#API_notes, {})=>#S_notes=res @err->TOAST("err")
#N_lbl:TXT[size:14, weight:600, color:#FFFFFF]{"Load Notes"}
"#;
        let prog = parse_program(src).expect("parse");
        let tmp = std::env::temp_dir().join(format!(
            "aion_desktop_local_first_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);

        let opts = DesktopBuildOptions {
            app_name: "Local Notes".to_string(),
            platform: DesktopPlatform::Macos,
            out_dir: tmp.clone(),
            generate_only: true,
            ..Default::default()
        };
        let res = build_desktop_app(&prog, &opts).expect("build_desktop_app");
        assert!(res.ok);
        assert_eq!(res.platform, "macos");
        assert!(res.embedded_backend);
        assert_eq!(res.embedded_routes, 1);

        let cargo = fs::read_to_string(tmp.join("Cargo.toml")).unwrap();
        let main_rs = fs::read_to_string(tmp.join("src/main.rs")).unwrap();
        let embedded_rs = fs::read_to_string(tmp.join("src/embedded_server.rs")).unwrap();
        let html = fs::read_to_string(tmp.join("assets/index.html")).unwrap();

        assert!(cargo.contains("[workspace]"));
        assert!(cargo.contains("tao = \"0.30\""));
        assert!(cargo.contains("wry = \"0.47\""));
        assert!(cargo.contains("axum = \"0.8\""));
        assert!(cargo.contains("rusqlite ="));

        assert!(main_rs.contains("mod embedded_server;"));
        assert!(main_rs.contains("embedded_server::start_embedded_server()"));
        assert!(main_rs.contains("window.__AION_API_BASE_URL__"));
        assert!(main_rs.contains("aion://localhost/index.html"));
        assert!(main_rs.contains("http://aion.localhost/index.html"));

        assert!(embedded_rs.contains("pub fn start_embedded_server() -> u16"));
        assert!(embedded_rs.contains("127.0.0.1:0"));
        assert!(embedded_rs.contains("aion://localhost"));
        assert!(embedded_rs.contains("aion_sqlite_open("));

        assert!(html.contains("window.__AION_API_BASE_URL__"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn skips_embedded_backend_when_disabled_or_remote_api_configured() {
        let src = r#"
#SRV_local:HTTP[port:18080, mode:prod]
#M_Note:Note{id:str}
#API_notes:#SRV_local.GET["/v1/notes"] OUT{list<#M_Note>} {
  [] -> RET
}
#S_notes:list<#M_Note> = []
#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_lbl}
#N_lbl:TXT[size:14, weight:600, color:#0F172A]{"Hello"}
"#;
        let prog = parse_program(src).expect("parse");
        let tmp = std::env::temp_dir().join(format!(
            "aion_desktop_no_embed_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);

        let opts = DesktopBuildOptions {
            app_name: "Remote Client".to_string(),
            platform: DesktopPlatform::Linux,
            embed_backend: false,
            out_dir: tmp.clone(),
            generate_only: true,
            ..Default::default()
        };
        let res = build_desktop_app(&prog, &opts).expect("build_desktop_app");
        assert!(res.ok);
        assert_eq!(res.platform, "linux");
        assert!(!res.embedded_backend);
        assert_eq!(res.embedded_routes, 0);
        assert!(!tmp.join("src/embedded_server.rs").exists());

        let cargo = fs::read_to_string(tmp.join("Cargo.toml")).unwrap();
        assert!(!cargo.contains("axum ="));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn desktop_ext_checks_simulates_and_generates_native_ipc_bridge() {
        let src = r#"
#EXT:desk = "aion/desktop@1.0"
#EXT:fs = "aion/fs@1.0"

#S_path:str = ""
#S_content:str = ""
#S_ok:bool = false

#ACT_open {
  #S_path = desk.open_file("Abrir nota", "md,txt")
}

#ACT_save {
  #S_path = desk.save_file("Guardar nota", "nota.md", "md,txt")
}

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, justify:start, align:stretch, gap:12]{#N_open, #N_inp, #N_save, #N_quit}
#N_open:BTN[w:160, h:44, r:8, bg:#2563EB]{#N_lbl_open}
  @tap->RUN(#ACT_open)
  @tap if LEN(#S_path) > 0 -> { #S_content = fs.read_text(#S_path); desk.set_title("Editor — " + #S_path) }
#N_lbl_open:TXT[size:14, weight:600, color:#FFFFFF]{"Abrir"}
#N_inp:INP[w:320, h:44, r:8, bg:#FFFFFF, bind:#S_content]{"Contenido"}
#N_save:BTN[w:160, h:44, r:8, bg:#16A34A]{#N_lbl_save}
  @tap->RUN(#ACT_save)
  @tap if LEN(#S_path) > 0 -> { fs.write_text(#S_path, #S_content); desk.set_size(1440, 900); desk.set_always_on_top(true) }
#N_lbl_save:TXT[size:14, weight:600, color:#FFFFFF]{"Guardar"}
#N_quit:BTN[w:160, h:44, r:8, bg:#DC2626]{#N_lbl_quit}
  @tap->#S_ok = desk.confirm("Salir", "¿Cerrar editor?")
  @tap if #S_ok -> desk.quit()
#N_lbl_quit:TXT[size:14, weight:600, color:#FFFFFF]{"Salir"}
"#;
        let prog = parse_program(src).expect("parse desktop editor");
        let reg = crate::build_registry(None).expect("registry");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "checker failed: {:?}", rep.diagnostics);

        // Negative static check: wrong argument type to desk.set_size must fail E_EXT_ARG_TYPE / E_TYPE_MISMATCH.
        let bad_prog = parse_program(&src.replace("desk.set_size(1440, 900)", "desk.set_size(\"wide\", 900)")).unwrap();
        assert!(!aion_checker::check_program(&bad_prog, &reg).ok);

        // Headless simulation via aion_sim with fs_mocks + desktop_mocks.
        let sim_args = serde_json::json!({
            "fs_mocks": {
                "notes.md": "Hola AION"
            },
            "desktop_mocks": {
                "open_file": "notes.md",
                "save_file": "saved.md",
                "confirm": true
            },
            "steps": [
                { "tap": "#N_open" },
                { "change": "#N_inp", "value": "Hola AION Desktop v1" },
                { "tap": "#N_save" },
                { "tap": "#N_quit" }
            ],
            "assert": {
                "#S_content": "Hola AION Desktop v1",
                "desktop_title": "Editor — notes.md",
                "desktop_width": 1440,
                "desktop_height": 900,
                "desktop_always_on_top": true,
                "desktop_quit": true,
                "fs:saved.md": "Hola AION Desktop v1"
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim assertions failed: {sim_res}");

        // Generate native desktop project and verify desktop_ipc.rs + rfd + deduplicated Cargo.toml.
        let tmp = std::env::temp_dir().join(format!(
            "aion_desktop_ipc_codegen_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let opts = DesktopBuildOptions {
            app_name: "AION Editor".to_string(),
            platform: DesktopPlatform::Windows,
            out_dir: tmp.clone(),
            generate_only: true,
            ..Default::default()
        };
        let res = build_desktop_app(&prog, &opts).expect("build_desktop_app");
        assert!(res.ok);
        assert!(res.desktop_ipc);
        assert!(!res.embedded_backend);

        let cargo = fs::read_to_string(tmp.join("Cargo.toml")).unwrap();
        let main_rs = fs::read_to_string(tmp.join("src/main.rs")).unwrap();
        let ipc_rs = fs::read_to_string(tmp.join("src/desktop_ipc.rs")).unwrap();
        let html = fs::read_to_string(tmp.join("assets/index.html")).unwrap();

        assert!(cargo.contains("rfd = \"0.15\""));
        assert_eq!(cargo.matches("serde_json =").count(), 1);
        assert!(main_rs.contains("mod desktop_ipc;"));
        assert!(main_rs.contains("EventLoopBuilder::<desktop_ipc::DesktopUserEvent>::with_user_event"));
        assert!(main_rs.contains("window.__AION_DESKTOP_IPC__"));
        assert!(ipc_rs.contains("rfd::FileDialog::new()"));
        assert!(ipc_rs.contains("validate_desktop_fs_path"));
        assert!(html.contains("invokeDesktopExt("));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn desktop_keyboard_shortcuts_and_context_menu_work_end_to_end() {
        let src = r#"
#M_Doc:Doc{id:str, name:str}
#S_docs:list<#M_Doc> = [{id:"d1", name:"Plan.md"}, {id:"d2", name:"Notas.md"}]
#S_query:str = ""
#S_saved_count:i32 = 0
#S_submitted:str = ""
#S_ctx_open:bool = false
#S_ctx_id:str = ""

#ACT_save {
  #S_saved_count = #S_saved_count + 1
  TOAST("Guardado")
}

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
  @key<Ctrl+S>->RUN(#ACT_save)
  @key<Escape> if #S_ctx_open -> #S_ctx_open = false
#N_col:FLEX[dir:col, justify:start, align:stretch, gap:12]{#N_search, #N_list}
#N_search:INP[w:320, h:44, r:8, bg:#FFFFFF, bind:#S_query]{"Buscar..."}
  @key<Enter>->#S_submitted = #S_query
#N_list:LIST[dir:col, gap:8, bind:#S_docs]{#N_row}
#N_row:FLEX[dir:row, justify:space_between, align:center, gap:8, pad:10, bg:#FFFFFF, r:8]{#N_row_lbl}
  @context->{ #S_ctx_id = item.id; #S_ctx_open = true }
#N_row_lbl:TXT[size:14, weight:600, color:#0F172A]{"{item.name}"}
"#;
        let prog = parse_program(src).expect("parse shortcuts & context");
        let reg = crate::build_registry(None).expect("registry");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "checker failed: {:?}", rep.diagnostics);

        // Canonical formatter round-trips @key<...> and @context cleanly.
        let formatted = aion_ast::format_program(&prog);
        assert!(formatted.contains("@key<Ctrl+S>->"));
        assert!(formatted.contains("@key<Escape> if "));
        assert!(formatted.contains("@key<Enter>->"));
        assert!(formatted.contains("@context->"));
        let reparsed = parse_program(&formatted).expect("reparse formatted");
        assert!(aion_checker::check_program(&reparsed, &reg).ok);

        // Invalid key combo must be rejected statically by aion-checker with E_INVALID_KEY_COMBO.
        let bad_key = parse_program(&src.replace("@key<Ctrl+S>", "@key<Ctrl+BadKey>")).unwrap();
        let bad_rep = aion_checker::check_program(&bad_key, &reg);
        assert!(!bad_rep.ok);
        assert!(bad_rep.diagnostics.iter().any(|d| d.code == "E_INVALID_KEY_COMBO"));

        // Headless simulation via aion_sim: global @key<Ctrl+S>, input @key<Enter>, @context on list row, @key<Escape>.
        let sim_args = serde_json::json!({
            "steps": [
                { "key": "cmd+s" },
                { "change": "#N_search", "value": "Plan" },
                { "key": "Enter", "node": "#N_search" },
                { "context": "#N_row", "item": { "id": "d2", "name": "Notas.md" }, "index": 1 },
                { "key": "Escape" }
            ],
            "assert": {
                "#S_saved_count": 1,
                "#S_submitted": "Plan",
                "#S_ctx_id": "d2",
                "#S_ctx_open": false,
                "toasts_count": 1
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim assertions failed: {sim_res}");

        // Generated web/desktop HTML includes startKeyShortcuts() and contextmenu wiring.
        let tmp = std::env::temp_dir().join(format!(
            "aion_desktop_keys_ctx_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let opts = DesktopBuildOptions {
            app_name: "Shortcuts App".to_string(),
            platform: DesktopPlatform::Macos,
            out_dir: tmp.clone(),
            generate_only: true,
            ..Default::default()
        };
        let res = build_desktop_app(&prog, &opts).expect("build_desktop_app");
        assert!(res.ok);
        let html = fs::read_to_string(tmp.join("assets/index.html")).unwrap();
        assert!(html.contains("startKeyShortcuts()"));
        assert!(html.contains("eventToKeyCombo("));
        assert!(html.contains("addEventListener('contextmenu'"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn desktop_ui_stdlib_components_layout_and_sim() {
        let src = r#"
#USE "aion/ui"

#M_Row:Row{id:str, name:str, status:str}
#S_tab:str = "all"
#S_rows:list<#M_Row> = [{id:"1", name:"Factura #101", status:"Pagada"}, {id:"2", name:"Factura #102", status:"Pendiente"}]
#C_count:i32 = COUNT(#S_rows)

#N_root:ROOT[pad_x:12, pad_y:12, w:100%, h:100%, bg:#F8FAFC]{#N_page}
#N_page:UiPage[max_w:1280, pad:12, gap:12]{#N_shell}
#N_shell:UiResponsiveRow[gap:12, align:start]{#N_side, #N_main}

#N_side:UiSidebar[title:"AION Studio", w:220, h:220]{#N_nav_docs, #N_nav_cfg}
#N_nav_docs:UiBtn[label:"Documentos", w:180, h:40] @tap->#S_tab="docs"
#N_nav_cfg:UiBtnTonal[label:"Ajustes", w:180, h:40] @tap->#S_tab="settings"

#N_main:FLEX[dir:col, justify:start, align:stretch, gap:12, w_mobile:100%, w_desktop:0, h:440, grow:1]{#N_tb, #N_tabs, #N_tbl}
#N_tb:UiToolbar[]{#N_tb_title, #N_tb_add}
#N_tb_title:TXT[size:16, weight:700, color:#0F172A]{"Registros ({#C_count})"}
#N_tb_add:UiIconBtn[icon:"add", label:"Nuevo", w:120, h:36] @tap->PUSH(#S_rows, {id:"3", name:"Factura #103", status:"Nueva"})

#N_tabs:UiTabs[]{#N_t_all, #N_t_paid}
#N_t_all:UiChip[label:"Todas", w:96, h:32] @tap->#S_tab="all"
#N_t_paid:UiChip[label:"Pagadas", w:96, h:32] @tap->#S_tab="paid"

#N_tbl:UiDataTable[title:"Facturas recientes", h:300]{#N_cols, #N_list}
#N_cols:FLEX[dir:row, justify:space_between, align:center, gap:8, pad_x:8, w:100%, h:28]{#N_c1, #N_c2}
#N_c1:TXT[size:12, weight:700, color:#64748B]{"Documento"}
#N_c2:TXT[size:12, weight:700, color:#64748B]{"Estado"}
#N_list:LIST[dir:col, gap:6, bind:#S_rows]{#N_row}
#N_row:FLEX[dir:row, justify:space_between, align:center, gap:8, pad:8, bg:#F8FAFC, r:8]{#N_r_name, #N_r_status}
#N_r_name:TXT[size:13, weight:600, color:#0F172A]{"{item.name}"}
#N_r_status:TXT[size:12, weight:600, color:#2563EB]{"{item.status}"}
"#;
        let prog = aion_parser::parse_program_with_stdlib(src).expect("parse desktop stdlib app");
        let reg = crate::build_registry(None).expect("registry");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "expected 0 errors (including mobile+desktop Taffy overflow), got: {:?}", rep.diagnostics);

        let sim_args = serde_json::json!({
            "steps": [
                { "tap": "#N_t_paid" },
                { "tap": "#N_tb_add" },
                { "tap": "#N_nav_cfg" }
            ],
            "assert": {
                "#S_tab": "settings",
                "#C_count": 3
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim failed: {sim_res}");
    }

    #[test]
    fn ui_sidebar_supports_logo_justify_and_pinned_footer() {
        let src = r#"
#USE "aion/ui"

#S_tab:str = "home"
#S_logged_out:bool = false

#N_root:ROOT[pad_x:12, pad_y:12, w:100%, h:100%, bg:#F8FAFC]{#N_page}
#N_page:UiPage[max_w:1280, pad:12, gap:12]{#N_shell}
#N_shell:UiResponsiveRow[gap:12, align:start]{#N_side, #N_main}

#N_logo:ICON[size:24, color:#38BDF8]{"star"}
#N_side:UiSidebar[title:"Monbai", logo:#N_logo, footer:#N_session, justify:space_between, w:240, h:320]{#N_nav_home, #N_nav_orders}
#N_nav_home:UiBtn[label:"Inicio", w:180, h:40] @tap->#S_tab="home"
#N_nav_orders:UiBtnTonal[label:"Pedidos", w:180, h:40] @tap->#S_tab="orders"

#N_session:FLEX[dir:col, justify:start, align:stretch, gap:8, pad:10, bg:#1E293B, r:10, w:100%, h:80]{#N_user_lbl, #N_logout_btn}
#N_user_lbl:TXT[size:12, weight:600, color:#CBD5E1]{"admin@monbai.mx"}
#N_logout_btn:UiBtnGhost[label:"Cerrar sesion", color:#F8FAFC, w:160, h:36] @tap->#S_logged_out=true

#N_main:FLEX[dir:col, justify:start, align:stretch, gap:12, w_mobile:100%, w_desktop:0, h:320, grow:1]{#N_body_lbl}
#N_body_lbl:TXT[size:16, weight:700, color:#0F172A]{"Vista: {#S_tab}"}
"#;
        let prog = aion_parser::parse_program_with_stdlib(src).expect("parse sidebar app");
        let reg = crate::build_registry(None).expect("registry");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(
            rep.ok,
            "expected 0 errors for UiSidebar with logo/justify/footer, got: {:?}",
            rep.diagnostics
        );

        let expanded = aion_ast::expand_components(&prog).expect("expand components");
        let side = expanded
            .nodes
            .iter()
            .find(|n| n.id.as_str() == "#N_side")
            .expect("expanded #N_side");
        match &side.kind {
            aion_ast::NodeKind::Ui(u) => {
                assert!(
                    u.args.iter().any(|a| matches!(
                        a,
                        aion_ast::UiArg::Named { key, value }
                            if key == "justify" && matches!(value.as_ref(), aion_ast::UiArg::Ident(v) if v == "space_between")
                    )),
                    "expected justify:space_between on expanded #N_side, got: {:?}",
                    u.args
                );
                match &u.body {
                    aion_ast::UiBody::Children(ch) => {
                        assert_eq!(ch.len(), 2, "expected [#N_top, #N_session], got: {ch:?}");
                        assert_eq!(ch[1].as_str(), "#N_session");
                    }
                    other => panic!("expected children on #N_side, got: {other:?}"),
                }
            }
            other => panic!("expected UI node for #N_side, got: {other:?}"),
        }

        let sim_args = serde_json::json!({
            "steps": [
                { "tap": "#N_nav_orders" },
                { "tap": "#N_logout_btn" }
            ],
            "assert": {
                "#S_tab": "orders",
                "#S_logged_out": true
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim failed: {sim_res}");
    }

    #[test]
    fn desktop_keychain_printing_and_sqlite_page_check_sim_and_codegen() {
        let src = r#"
#EXT:desk = "aion/desktop@1.0"
#EXT:db = "aion/sqlite@1.0"

#S_tok:str = "" @sensitive
#S_printers:list<str> = []
#S_printed:bool = false
#S_total:i32 = 0

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, justify:start, align:stretch, gap:8]{#N_btn_sec, #N_btn_prt, #N_btn_pg}
#N_btn_sec:BTN[w:180, h:40, r:8, bg:#2563EB]{#N_l1} @tap->{ desk.secret_set("aion.app", "ana", "s3cr3t"); #S_tok = desk.secret_get("aion.app", "ana") }
#N_l1:TXT[size:14, weight:600, color:#FFFFFF]{"Secret"}
#N_btn_prt:BTN[w:180, h:40, r:8, bg:#0D9488]{#N_l2} @tap->{ #S_printers = desk.list_printers(); #S_printed = desk.print_pdf("/tmp/quote.pdf", "Thermal") }
#N_l2:TXT[size:14, weight:600, color:#FFFFFF]{"Print"}
#N_btn_pg:BTN[w:180, h:40, r:8, bg:#334155]{#N_l3} @tap->{ db.open(":memory:"); db.exec("CREATE TABLE q (id INT)", []); db.exec("INSERT INTO q (id) VALUES (1)", []); let pg = db.query_page("SELECT id FROM q", [], 1, 10); #S_total = pg.total }
#N_l3:TXT[size:14, weight:600, color:#FFFFFF]{"Page"}
"#;
        let prog = aion_parser::parse_program(src).expect("parse desktop v1.1 app");
        let reg = crate::build_registry(None).expect("registry");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "expected 0 errors, got: {:?}", rep.diagnostics);

        let ipc_src = generate_desktop_ipc_module(true, true, true);
        assert!(ipc_src.contains("os_secret_set"));
        assert!(ipc_src.contains("os_secret_get"));
        assert!(ipc_src.contains("os_secret_del"));
        assert!(ipc_src.contains("os_list_printers"));
        assert!(ipc_src.contains("os_print_pdf"));
        assert!(ipc_src.contains("query_page"));
        assert!(ipc_src.contains("PRAGMA journal_mode = WAL"));
        assert!(ipc_src.contains("std::thread::spawn(move || {\n                handle_ipc_conn"));

        let sim_args = serde_json::json!({
            "desktop_mocks": {
                "printers": ["Thermal", "Laser"]
            },
            "steps": [
                { "tap": "#N_btn_sec" },
                { "tap": "#N_btn_prt" },
                { "tap": "#N_btn_pg" }
            ],
            "assert": {
                "#S_tok": "s3cr3t",
                "#S_printed": true,
                "#S_total": 1,
                "desktop_printed_count": 1,
                "desktop_secret:aion.app:ana": "s3cr3t"
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim failed: {sim_res}");
    }

    #[test]
    fn desktop_installer_scripts_updater_manifest_and_multiwindow_work() {
        let src = r##"
#EXT:desk = "aion/desktop@1.0"
#EXT:upd = "aion/updater@1.0"

#S_has_upd:bool = false
#S_upd_ver:str = ""
#S_win_ok:bool = false

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_col}
#N_col:FLEX[dir:col, justify:start, align:stretch, gap:8]{#N_btn_upd, #N_btn_win}
#N_btn_upd:BTN[w:180, h:40, r:8, bg:#2563EB]{#N_l1} @tap->{ let info = upd.check("https://updates.example.com/latest.json", "0.2.0"); #S_has_upd = info.available; #S_upd_ver = info.version } @err->TOAST("Update check failed")
#N_l1:TXT[size:14, weight:600, color:#FFFFFF]{"Check Update"}
#N_btn_win:BTN[w:180, h:40, r:8, bg:#0D9488]{#N_l2} @tap->{ #S_win_ok = desk.open_window("Cotizador", "#N_quote", 1024, 720) }
#N_l2:TXT[size:14, weight:600, color:#FFFFFF]{"Open Window"}
"##;
        let prog = aion_parser::parse_program(src).expect("parse updater/multiwindow app");
        let reg = crate::build_registry(None).expect("registry");
        let rep = aion_checker::check_program(&prog, &reg);
        assert!(rep.ok, "expected 0 errors, got: {:?}", rep.diagnostics);

        let sim_args = serde_json::json!({
            "ext_mocks": {
                "upd.check": {
                    "available": true,
                    "version": "0.3.0",
                    "url": "https://updates.example.com/app-0.3.0.dmg",
                    "sha256": "abc123",
                    "notes": "Perf improvements"
                }
            },
            "steps": [
                { "tap": "#N_btn_upd" },
                { "tap": "#N_btn_win" }
            ],
            "assert": {
                "#S_has_upd": true,
                "#S_upd_ver": "0.3.0",
                "#S_win_ok": true,
                "desktop_windows_count": 1
            }
        });
        let (sim_res, is_err) = crate::sim::run_sim(&prog, &sim_args).expect("sim ok");
        assert!(!is_err, "sim failed: {sim_res}");

        let entry = generate_linux_desktop_entry("Mi App", "mi_app", "0.2.0");
        assert!(entry.contains("Exec=mi_app"));
        let ctrl = generate_linux_deb_control("mi-app", "Mi App", "0.2.0");
        assert!(ctrl.contains("Package: mi-app"));
        let iss = generate_windows_inno_script("Mi App", "mi_app", "0.2.0", "dev.aion.mi-app", Path::new("build/win"));
        assert!(iss.contains("OutputBaseFilename=mi_app-0.2.0-setup"));

        let ipc_src = generate_desktop_ipc_module(true, true, true);
        assert!(ipc_src.contains("open_window"));

        let out_dir = std::env::temp_dir().join(format!("aion_desk_dnd_{}", std::process::id()));
        let _ = fs::remove_dir_all(&out_dir);
        let opts = DesktopBuildOptions {
            app_name: "DnDApp".to_string(),
            out_dir: out_dir.clone(),
            generate_only: true,
            ..Default::default()
        };
        let res = build_desktop_app(&prog, &opts).expect("generate desktop project");
        assert!(res.ok);
        let main_rs = fs::read_to_string(out_dir.join("src").join("main.rs")).expect("main.rs");
        assert!(main_rs.contains("WindowEvent::DroppedFile"));
        assert!(main_rs.contains("aion:file-drop"));
        let _ = fs::remove_dir_all(&out_dir);
    }
}
