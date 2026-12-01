use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use aion_ext::{ExtManifest, ExtPlugin, ExtRuntimeError, ExtValue};

const MANIFEST_JSON: &str = include_str!("../../../manifests/aion-dotenv-1.0.0.json");
const DEFAULT_ENV_PATH: &str = ".env";

static ENV_WRITE_LOCK: Mutex<()> = Mutex::new(());

/// `ExtPlugin` implementation for `aion/dotenv@1.0.0` (`godotenv`-style `.env` loading and parsing).
pub struct DotenvPlugin {
    manifest: ExtManifest,
}

impl DotenvPlugin {
    pub fn new() -> Self {
        let manifest =
            ExtManifest::from_json_str(MANIFEST_JSON).expect("embedded dotenv manifest is valid");
        Self { manifest }
    }

    fn sanitize_path(raw: &str) -> Result<PathBuf, String> {
        let p = Path::new(raw);
        for comp in p.components() {
            if matches!(comp, Component::ParentDir) {
                return Err("path_traversal".to_string());
            }
        }
        Ok(p.to_path_buf())
    }

    fn read_and_parse(raw_path: &str, allow_missing: bool) -> Result<BTreeMap<String, String>, String> {
        let path = Self::sanitize_path(raw_path)?;
        if !path.exists() {
            if allow_missing {
                return Ok(BTreeMap::new());
            }
            return Err(format!("not_found: {}", path.display()));
        }
        let content = fs::read_to_string(&path).map_err(|e| format!("io_error: {e}"))?;
        parse_dotenv(&content)
    }

    fn apply_to_process_env(vars: &BTreeMap<String, String>, overwrite: bool) {
        let _guard = ENV_WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (k, v) in vars {
            if overwrite || env::var_os(k).is_none() {
                env::set_var(k, v);
            }
        }
    }
}

impl Default for DotenvPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl ExtPlugin for DotenvPlugin {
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
            "load" => {
                let raw_path = opt_arg_str(&args, 0).map_err(err)?.unwrap_or_else(|| DEFAULT_ENV_PATH.to_string());
                let vars = Self::read_and_parse(&raw_path, false).map_err(err)?;
                Self::apply_to_process_env(&vars, false);
                Ok(to_ext_map(vars))
            }
            "load_optional" => {
                let raw_path = opt_arg_str(&args, 0).map_err(err)?.unwrap_or_else(|| DEFAULT_ENV_PATH.to_string());
                let vars = Self::read_and_parse(&raw_path, true).map_err(err)?;
                Self::apply_to_process_env(&vars, false);
                Ok(to_ext_map(vars))
            }
            "overload" => {
                let raw_path = opt_arg_str(&args, 0).map_err(err)?.unwrap_or_else(|| DEFAULT_ENV_PATH.to_string());
                let vars = Self::read_and_parse(&raw_path, false).map_err(err)?;
                Self::apply_to_process_env(&vars, true);
                Ok(to_ext_map(vars))
            }
            "read" => {
                let raw_path = opt_arg_str(&args, 0).map_err(err)?.unwrap_or_else(|| DEFAULT_ENV_PATH.to_string());
                let vars = Self::read_and_parse(&raw_path, false).map_err(err)?;
                Ok(to_ext_map(vars))
            }
            "parse" => {
                let content = req_arg_str(&args, 0).map_err(err)?;
                let vars = parse_dotenv(&content).map_err(err)?;
                Ok(to_ext_map(vars))
            }
            "get" => {
                let key = req_arg_str(&args, 0).map_err(err)?;
                let default_val = opt_arg_str(&args, 1).map_err(err)?;
                match env::var(&key) {
                    Ok(v) => Ok(ExtValue::Str(v)),
                    Err(_) => match default_val {
                        Some(d) => Ok(ExtValue::Str(d)),
                        None => Err(err(format!("missing_var: {key}"))),
                    },
                }
            }
            other => Err(err(format!("unknown function `{other}`"))),
        }
    }
}

fn req_arg_str(args: &[ExtValue], idx: usize) -> Result<String, String> {
    match args.get(idx) {
        Some(ExtValue::Str(s)) => Ok(s.clone()),
        _ => Err(format!("missing string argument at index {idx}")),
    }
}

fn opt_arg_str(args: &[ExtValue], idx: usize) -> Result<Option<String>, String> {
    match args.get(idx) {
        None | Some(ExtValue::Void) => Ok(None),
        Some(ExtValue::Str(s)) => Ok(Some(s.clone())),
        _ => Err(format!("expected string argument at index {idx}")),
    }
}

fn to_ext_map(vars: BTreeMap<String, String>) -> ExtValue {
    ExtValue::Map(
        vars.into_iter()
            .map(|(k, v)| (k, ExtValue::Str(v)))
            .collect(),
    )
}

/// Parses `.env` content following `godotenv` conventions:
/// - UTF-8 BOM and CRLF normalized
/// - `#` comments and blank lines skipped
/// - Optional `export ` prefix
/// - Single-quoted literal values (supports multiline, no escapes, no expansion)
/// - Double-quoted values (supports multiline, `\n`/`\r`/`\t`/`\"`/`\\`/`\$`, and `$VAR`/`${VAR}` expansion)
/// - Unquoted values (trimmed, inline `# comment` preceded by whitespace stripped, `$VAR`/`${VAR}` expanded)
pub fn parse_dotenv(raw: &str) -> Result<BTreeMap<String, String>, String> {
    let input = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let bytes = normalized.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut out = BTreeMap::new();

    while i < len {
        // Skip horizontal whitespace.
        while i < len && (bytes[i] == b' ' || bytes[i] == b'\t') {
            i += 1;
        }
        if i >= len {
            break;
        }
        // Blank line.
        if bytes[i] == b'\n' {
            i += 1;
            line += 1;
            continue;
        }
        // Full-line comment.
        if bytes[i] == b'#' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // Optional `export ` prefix.
        if normalized[i..].starts_with("export")
            && i + 6 < len
            && (bytes[i + 6] == b' ' || bytes[i + 6] == b'\t')
        {
            i += 6;
            while i < len && (bytes[i] == b' ' || bytes[i] == b'\t') {
                i += 1;
            }
        }

        // Parse key up to `=` or `\n`.
        let key_start = i;
        while i < len && bytes[i] != b'=' && bytes[i] != b'\n' {
            i += 1;
        }
        if i >= len || bytes[i] != b'=' {
            return Err(format!("parse_error: line {line}: missing `=` in assignment"));
        }
        let key = normalized[key_start..i].trim();
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
        {
            return Err(format!(
                "parse_error: line {line}: invalid variable name `{key}`"
            ));
        }

        // Consume `=`.
        i += 1;
        // Skip horizontal whitespace after `=`.
        while i < len && (bytes[i] == b' ' || bytes[i] == b'\t') {
            i += 1;
        }

        let value = if i < len && bytes[i] == b'\'' {
            // Single-quoted literal string (multiline allowed, no escapes/expansion).
            i += 1;
            let start = i;
            let start_line = line;
            let mut closed = false;
            while i < len {
                if bytes[i] == b'\'' {
                    closed = true;
                    break;
                }
                if bytes[i] == b'\n' {
                    line += 1;
                }
                i += 1;
            }
            if !closed {
                return Err(format!(
                    "parse_error: line {start_line}: unterminated single-quoted value for `{key}`"
                ));
            }
            let val = normalized[start..i].to_string();
            i += 1; // closing `'`
            skip_trailing_after_quote(&normalized, &mut i, line)?;
            val
        } else if i < len && bytes[i] == b'"' {
            // Double-quoted string (multiline allowed, escapes + var expansion).
            i += 1;
            let start_line = line;
            let mut buf = String::new();
            let mut closed = false;
            while i < len {
                let ch = normalized[i..].chars().next().unwrap();
                if ch == '"' {
                    closed = true;
                    i += 1;
                    break;
                }
                if ch == '\\' && i + 1 < len {
                    let next = normalized[i + 1..].chars().next().unwrap();
                    match next {
                        'n' => {
                            buf.push('\n');
                            i += 2;
                        }
                        'r' => {
                            buf.push('\r');
                            i += 2;
                        }
                        't' => {
                            buf.push('\t');
                            i += 2;
                        }
                        '"' => {
                            buf.push('"');
                            i += 2;
                        }
                        '\\' => {
                            buf.push('\\');
                            i += 2;
                        }
                        '$' => {
                            // Sentinel to preserve escaped literal `$` during variable expansion.
                            buf.push('\u{0000}');
                            i += 2;
                        }
                        _ => {
                            buf.push('\\');
                            buf.push(next);
                            i += 1 + next.len_utf8();
                        }
                    }
                    continue;
                }
                if ch == '\n' {
                    line += 1;
                }
                buf.push(ch);
                i += ch.len_utf8();
            }
            if !closed {
                return Err(format!(
                    "parse_error: line {start_line}: unterminated double-quoted value for `{key}`"
                ));
            }
            skip_trailing_after_quote(&normalized, &mut i, line)?;
            expand_vars(&buf, &out).replace('\u{0000}', "$")
        } else {
            // Unquoted value until newline; strip inline `# comment` preceded by whitespace.
            let start = i;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            let raw_val = &normalized[start..i];
            let stripped = strip_inline_comment(raw_val).trim();
            expand_vars(stripped, &out)
        };

        out.insert(key.to_string(), value);

        if i < len && bytes[i] == b'\n' {
            i += 1;
            line += 1;
        }
    }

    Ok(out)
}

fn skip_trailing_after_quote(src: &str, i: &mut usize, line: usize) -> Result<(), String> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    while *i < len && (bytes[*i] == b' ' || bytes[*i] == b'\t') {
        *i += 1;
    }
    if *i < len && bytes[*i] == b'#' {
        while *i < len && bytes[*i] != b'\n' {
            *i += 1;
        }
    }
    if *i < len && bytes[*i] != b'\n' {
        return Err(format!(
            "parse_error: line {line}: unexpected trailing characters after closing quote"
        ));
    }
    Ok(())
}

fn strip_inline_comment(val: &str) -> &str {
    let mut prev_ws = false;
    for (idx, ch) in val.char_indices() {
        if ch == '#' && prev_ws {
            return &val[..idx];
        }
        prev_ws = ch == ' ' || ch == '\t';
    }
    val
}

fn expand_vars(input: &str, parsed: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '$' {
            if i + 1 < chars.len() && chars[i + 1] == '{' {
                if let Some(rel_end) = chars[i + 2..].iter().position(|&c| c == '}') {
                    let var_name: String = chars[i + 2..i + 2 + rel_end].iter().collect();
                    if !var_name.is_empty()
                        && var_name
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '_')
                    {
                        let resolved = parsed
                            .get(&var_name)
                            .cloned()
                            .or_else(|| env::var(&var_name).ok())
                            .unwrap_or_default();
                        out.push_str(&resolved);
                        i = i + 2 + rel_end + 1;
                        continue;
                    }
                }
            } else if i + 1 < chars.len()
                && (chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_')
            {
                let start = i + 1;
                let mut end = start;
                while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_')
                {
                    end += 1;
                }
                let var_name: String = chars[start..end].iter().collect();
                let resolved = parsed
                    .get(&var_name)
                    .cloned()
                    .or_else(|| env::var(&var_name).ok())
                    .unwrap_or_default();
                out.push_str(&resolved);
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_godotenv_syntax_features() {
        let sample = "\u{FEFF}# Database config\r\n\
            export DB_HOST=localhost\r\n\
            DB_PORT = 5432 # inline comment\r\n\
            DB_URL=postgres://${DB_HOST}:$DB_PORT/app#frag\r\n\
            QUOTED=\"line1\\nline2\\t\\$100\"\r\n\
            SINGLE='literal $DB_HOST \\n'\r\n\
            EMPTY=\r\n\
            MULTILINE=\"first\r\n\
            second\"\r\n";

        let parsed = parse_dotenv(sample).unwrap();
        assert_eq!(parsed.get("DB_HOST").map(String::as_str), Some("localhost"));
        assert_eq!(parsed.get("DB_PORT").map(String::as_str), Some("5432"));
        assert_eq!(
            parsed.get("DB_URL").map(String::as_str),
            Some("postgres://localhost:5432/app#frag")
        );
        assert_eq!(
            parsed.get("QUOTED").map(String::as_str),
            Some("line1\nline2\t$100")
        );
        assert_eq!(
            parsed.get("SINGLE").map(String::as_str),
            Some("literal $DB_HOST \\n")
        );
        assert_eq!(parsed.get("EMPTY").map(String::as_str), Some(""));
        assert_eq!(
            parsed.get("MULTILINE").map(String::as_str),
            Some("first\nsecond")
        );
    }

    #[test]
    fn load_overload_read_optional_get_and_errors() {
        let plugin = DotenvPlugin::new();
        let pid = std::process::id();
        let dir = env::temp_dir().join(format!("aion_dotenv_test_{pid}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let key_keep = format!("AION_DOTENV_KEEP_{pid}");
        let key_new = format!("AION_DOTENV_NEW_{pid}");
        let key_missing = format!("AION_DOTENV_MISSING_{pid}");
        env::set_var(&key_keep, "os_value");
        env::remove_var(&key_new);
        env::remove_var(&key_missing);

        let env_path = dir.join(".env");
        fs::write(
            &env_path,
            format!("{key_keep}=file_value\n{key_new}=from_dotenv\n"),
        )
        .unwrap();
        let path_str = env_path.to_string_lossy().to_string();

        // read() does not mutate OS env
        let read_res = plugin
            .invoke("read", vec![ExtValue::Str(path_str.clone())])
            .unwrap();
        let ExtValue::Map(m) = read_res else {
            panic!("expected map");
        };
        assert_eq!(m.get(&key_new), Some(&ExtValue::Str("from_dotenv".into())));
        assert!(env::var(&key_new).is_err());

        // load() sets unset vars, preserves existing OS vars
        plugin
            .invoke("load", vec![ExtValue::Str(path_str.clone())])
            .unwrap();
        assert_eq!(env::var(&key_keep).unwrap(), "os_value");
        assert_eq!(env::var(&key_new).unwrap(), "from_dotenv");

        // get() reads env or falls back to default
        assert_eq!(
            plugin
                .invoke("get", vec![ExtValue::Str(key_new.clone())])
                .unwrap(),
            ExtValue::Str("from_dotenv".into())
        );
        assert_eq!(
            plugin
                .invoke(
                    "get",
                    vec![
                        ExtValue::Str(key_missing.clone()),
                        ExtValue::Str("fallback".into())
                    ]
                )
                .unwrap(),
            ExtValue::Str("fallback".into())
        );
        assert!(plugin
            .invoke("get", vec![ExtValue::Str(key_missing.clone())])
            .is_err());

        // overload() overwrites existing OS vars
        plugin
            .invoke("overload", vec![ExtValue::Str(path_str)])
            .unwrap();
        assert_eq!(env::var(&key_keep).unwrap(), "file_value");

        // load_optional() returns empty map on missing file
        let missing_path = dir.join("nope.env").to_string_lossy().to_string();
        let opt_res = plugin
            .invoke("load_optional", vec![ExtValue::Str(missing_path)])
            .unwrap();
        assert_eq!(opt_res, ExtValue::Map(BTreeMap::new()));

        // path traversal rejected
        assert!(plugin
            .invoke("load", vec![ExtValue::Str("../.env".into())])
            .is_err());

        // parse error on malformed line
        assert!(plugin
            .invoke("parse", vec![ExtValue::Str("NOT_AN_ASSIGNMENT".into())])
            .is_err());

        env::remove_var(&key_keep);
        env::remove_var(&key_new);
        let _ = fs::remove_dir_all(&dir);
    }
}
