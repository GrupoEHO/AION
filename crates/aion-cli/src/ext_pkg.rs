use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use aion_ext::{ExtManifest, ExtRegistry, WasmExtPlugin};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const EMBEDDED_EXT_REGISTRY_JSON: &str = include_str!("../../../ext-registry.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtCatalogEntry {
    pub repo: String,
    pub latest: String,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtCatalog {
    #[serde(default)]
    pub schema: u32,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub modules: BTreeMap<String, ExtCatalogEntry>,
}

/// Loads the embedded `ext-registry.json` catalog and merges an optional project-local
/// `./ext-registry.json` if present.
pub fn load_ext_catalog(project_root: Option<&Path>) -> ExtCatalog {
    let mut catalog: ExtCatalog =
        serde_json::from_str(EMBEDDED_EXT_REGISTRY_JSON).unwrap_or(ExtCatalog {
            schema: 1,
            description: String::new(),
            modules: BTreeMap::new(),
        });
    if let Some(root) = project_root {
        let local_path = root.join("ext-registry.json");
        if local_path.is_file() {
            if let Ok(raw) = fs::read_to_string(&local_path) {
                if let Ok(local_cat) = serde_json::from_str::<ExtCatalog>(&raw) {
                    for (k, v) in local_cat.modules {
                        catalog.modules.insert(k, v);
                    }
                }
            }
        }
    }
    catalog
}

/// Resolves a short catalog ID such as `aion/sat` or `aion/sat@1.0.0` into
/// `(module_id, github_spec_with_tag, catalog_entry)`.
pub fn resolve_catalog_spec(
    raw: &str,
    project_root: Option<&Path>,
) -> Option<(String, String, ExtCatalogEntry)> {
    let trimmed = raw.trim();
    if trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("github.com/")
        || trimmed.starts_with("github:")
    {
        return None;
    }
    let (id_part, ver_opt) = match trimmed.split_once('@') {
        Some((id, ver)) => (id.trim(), Some(ver.trim()).filter(|v| !v.is_empty())),
        None => (trimmed, None),
    };
    let catalog = load_ext_catalog(project_root);
    let entry = catalog.modules.get(id_part)?.clone();
    let tag = match ver_opt {
        Some(v) if v.starts_with('v') => v.to_string(),
        Some(v) => format!("v{v}"),
        None => format!("v{}", entry.latest),
    };
    let spec = format!("{}@{tag}", entry.repo);
    Some((id_part.to_string(), spec, entry))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtOverrideEntry {
    pub source_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
}

/// Path to the project-local editable override file (`.aion/ext-overrides.json`, `go.work`-style).
pub fn overrides_file_path(project_root: &Path) -> PathBuf {
    project_root.join(".aion").join("ext-overrides.json")
}

/// Reads active editable `#EXT` overrides from `<project_root>/.aion/ext-overrides.json`.
pub fn read_ext_overrides(project_root: &Path) -> BTreeMap<String, ExtOverrideEntry> {
    let path = overrides_file_path(project_root);
    if !path.is_file() {
        return BTreeMap::new();
    }
    fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// Writes editable `#EXT` overrides to `<project_root>/.aion/ext-overrides.json`.
pub fn write_ext_overrides(
    project_root: &Path,
    overrides: &BTreeMap<String, ExtOverrideEntry>,
) -> Result<(), String> {
    let path = overrides_file_path(project_root);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let json_str = serde_json::to_string_pretty(overrides)
        .map_err(|e| format!("failed to serialize ext-overrides.json: {e}"))?;
    fs::write(&path, format!("{json_str}\n"))
        .map_err(|e| format!("failed to write {}: {e}", path.display()))
}

/// Default global source checkout root (`~/.aion/src`).
pub fn default_ext_src_root() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|h| PathBuf::from(h).join(".aion").join("src"))
}

/// Parsed Go-style GitHub plugin reference:
/// - `github.com/<owner>/<repo>[@<ref>]`
/// - `https://github.com/<owner>/<repo>[@<ref>]`
/// - `github:<owner>/<repo>[@<ref>]`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubSpec {
    pub owner: String,
    pub repo: String,
    pub git_ref: Option<String>,
}

impl GitHubSpec {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let rest = if let Some(r) = trimmed.strip_prefix("https://github.com/") {
            r
        } else if let Some(r) = trimmed.strip_prefix("http://github.com/") {
            r
        } else if let Some(r) = trimmed.strip_prefix("github.com/") {
            r
        } else if let Some(r) = trimmed.strip_prefix("github:") {
            r
        } else {
            return None;
        };

        let (path_part, ref_part) = match rest.split_once('@') {
            Some((p, r)) => (p, Some(r.trim().to_string()).filter(|s| !s.is_empty())),
            None => (rest, None),
        };

        let parts: Vec<&str> = path_part
            .trim_end_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();
        if parts.len() < 2 {
            return None;
        }
        let owner = parts[0].to_string();
        let repo = parts[1].trim_end_matches(".git").to_string();
        if !is_safe_segment(&owner) || !is_safe_segment(&repo) {
            return None;
        }
        if let Some(ref r) = ref_part {
            if r.contains("..") || r.contains('\\') || r.contains(' ') {
                return None;
            }
        }
        Some(Self {
            owner,
            repo,
            git_ref: ref_part,
        })
    }

    pub fn canonical_spec(&self) -> String {
        match &self.git_ref {
            Some(r) => format!("github.com/{}/{}@{r}", self.owner, self.repo),
            None => format!("github.com/{}/{}", self.owner, self.repo),
        }
    }

    /// Candidate download base URLs (GitHub Releases first, then raw repo files).
    pub fn candidate_base_urls(&self) -> Vec<String> {
        match &self.git_ref {
            Some(tag) => vec![
                format!(
                    "https://github.com/{}/{}/releases/download/{tag}",
                    self.owner, self.repo
                ),
                format!(
                    "https://raw.githubusercontent.com/{}/{}/{tag}",
                    self.owner, self.repo
                ),
            ],
            None => vec![
                format!(
                    "https://github.com/{}/{}/releases/latest/download",
                    self.owner, self.repo
                ),
                format!(
                    "https://raw.githubusercontent.com/{}/{}/main",
                    self.owner, self.repo
                ),
                format!(
                    "https://raw.githubusercontent.com/{}/{}/master",
                    self.owner, self.repo
                ),
            ],
        }
    }
}

fn is_safe_segment(s: &str) -> bool {
    !s.is_empty()
        && !s.contains("..")
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

/// Returns `true` if `source` looks like a remote GitHub or direct HTTP(S) plugin URL.
pub fn is_remote_ext_source(source: &str) -> bool {
    let t = source.trim();
    GitHubSpec::parse(t).is_some() || t.starts_with("https://") || t.starts_with("http://")
}

/// Downloads and installs a WASM `#EXT` plugin from a GitHub specifier or direct HTTP(S) base URL.
pub fn install_remote_ext(
    source: &str,
    target_root: &Path,
    project_toml: Option<&Path>,
) -> Result<Value, String> {
    if let Some(gh) = GitHubSpec::parse(source) {
        let bases = gh.candidate_base_urls();
        let canonical = gh.canonical_spec();
        return install_from_candidate_urls(&bases, &canonical, target_root, project_toml);
    }

    let trimmed = source.trim().trim_end_matches('/');
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return install_from_candidate_urls(
            &[trimmed.to_string()],
            trimmed,
            target_root,
            project_toml,
        );
    }

    Err(format!(
        "unsupported remote plugin source `{source}`: expected `github.com/owner/repo[@tag]` or `https://...`"
    ))
}

struct FetchedPlugin {
    manifest_bytes: Vec<u8>,
    wasm_bytes: Option<Vec<u8>>,
    android_files: Vec<(String, Vec<u8>)>,
    used_base: String,
}

fn install_from_candidate_urls(
    candidate_bases: &[String],
    source_label: &str,
    target_root: &Path,
    project_toml: Option<&Path>,
) -> Result<Value, String> {
    let fetched = fetch_plugin_bundle(candidate_bases)?;

    let manifest_str = String::from_utf8(fetched.manifest_bytes)
        .map_err(|e| format!("manifest.json is not valid UTF-8: {e}"))?;
    let manifest = ExtManifest::from_json_str(&manifest_str)
        .map_err(|e| format!("invalid manifest.json from {}: {e}", fetched.used_base))?;

    if let Some(ref wasm_bytes) = fetched.wasm_bytes {
        // Compile & validate AION WASM ABI v1 exports before writing to disk.
        let _ = WasmExtPlugin::from_bytes(manifest.clone(), wasm_bytes, None)?;
    }

    let (org, pkg) = manifest
        .id
        .split_once('/')
        .ok_or_else(|| format!("invalid module id `{}`", manifest.id))?;

    let mut hasher = Sha256::new();
    hasher.update(manifest_str.as_bytes());
    if let Some(ref wb) = fetched.wasm_bytes {
        hasher.update(wb);
    }
    for (rel, bytes) in &fetched.android_files {
        hasher.update(rel.as_bytes());
        hasher.update(bytes);
    }
    let digest = hasher.finalize();
    let mut sha256_hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut sha256_hex, "{b:02x}");
    }

    let backend = match (fetched.wasm_bytes.is_some(), !fetched.android_files.is_empty()) {
        (true, true) => "wasm+native-platform",
        (true, false) => "wasm",
        (false, true) => "native-platform",
        (false, false) => "manifest-only",
    };
    let computed_sha = format!("sha256:{sha256_hex}");
    if let Some(toml_path) = project_toml {
        if toml_path.is_file() {
            verify_or_record_lockfile(toml_path, &manifest.id, &manifest.ver, source_label, &computed_sha, backend)?;
        }
    }

    let dest_dir = target_root.join(org).join(pkg).join(&manifest.ver);
    fs::create_dir_all(&dest_dir)
        .map_err(|e| format!("failed to create {}: {e}", dest_dir.display()))?;
    fs::write(dest_dir.join("manifest.json"), &manifest_str)
        .map_err(|e| format!("failed to write manifest.json: {e}"))?;

    if let Some(ref wasm_bytes) = fetched.wasm_bytes {
        fs::write(dest_dir.join("plugin.wasm"), wasm_bytes)
            .map_err(|e| format!("failed to write plugin.wasm: {e}"))?;
    }
    for (rel, bytes) in &fetched.android_files {
        let out_path = dest_dir.join(rel);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
        }
        fs::write(&out_path, bytes).map_err(|e| format!("failed to write {rel}: {e}"))?;
    }

    let meta = json!({
        "source": source_label,
        "download_base": fetched.used_base,
        "id": manifest.id,
        "ver": manifest.ver,
        "backend": backend,
        "sha256": computed_sha
    });
    fs::write(
        dest_dir.join("source.json"),
        serde_json::to_string_pretty(&meta).unwrap(),
    )
    .map_err(|e| format!("failed to write source.json: {e}"))?;

    let mut recorded_in_toml = false;
    if let Some(toml_path) = project_toml {
        if toml_path.is_file() {
            let alias = pkg.replace('-', "_");
            upsert_ext_in_aion_toml(toml_path, &alias, source_label)?;
            recorded_in_toml = true;
        }
    }

    Ok(json!({
        "ok": true,
        "id": manifest.id,
        "ver": manifest.ver,
        "backend": backend,
        "source": source_label,
        "download_base": fetched.used_base,
        "sha256": computed_sha,
        "caps": manifest.caps,
        "installed_path": dest_dir.display().to_string(),
        "recorded_in_toml": recorded_in_toml
    }))
}

/// Verifies `computed_sha` against `aion.lock` (if pinned for the same source) or records it.
pub fn verify_or_record_lockfile(
    toml_path: &Path,
    module_id: &str,
    ver: &str,
    source_label: &str,
    computed_sha: &str,
    backend: &str,
) -> Result<(), String> {
    let lock_path = toml_path.with_file_name("aion.lock");
    let mut root_map: serde_json::Map<String, Value> = if lock_path.is_file() {
        let raw = fs::read_to_string(&lock_path)
            .map_err(|e| format!("failed to read {}: {e}", lock_path.display()))?;
        serde_json::from_str(&raw).unwrap_or_default()
    } else {
        serde_json::Map::new()
    };

    let key = format!("{module_id}@{ver}");
    if let Some(existing) = root_map.get(&key) {
        let same_source = existing.get("source").and_then(Value::as_str) == Some(source_label);
        if let Some(pinned_sha) = existing.get("sha256").and_then(Value::as_str) {
            if same_source && pinned_sha != computed_sha {
                return Err(format!(
                    "E_EXT_HASH_MISMATCH: `{key}` from `{source_label}` has sha256 `{computed_sha}`, but aion.lock pins `{pinned_sha}`"
                ));
            }
        }
    }

    root_map.insert(
        key,
        json!({
            "source": source_label,
            "sha256": computed_sha,
            "backend": backend
        }),
    );
    let serialized = serde_json::to_string_pretty(&Value::Object(root_map))
        .map_err(|e| format!("failed to serialize aion.lock: {e}"))?;
    fs::write(&lock_path, serialized)
        .map_err(|e| format!("failed to write {}: {e}", lock_path.display()))?;
    Ok(())
}

fn fetch_plugin_bundle(candidate_bases: &[String]) -> Result<FetchedPlugin, String> {
    let bases = candidate_bases.to_vec();
    let run = move || -> Result<FetchedPlugin, String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("tokio runtime error: {e}"))?;
        rt.block_on(async move {
            let is_loopback = bases.iter().all(|b| {
                b.starts_with("http://127.0.0.1") || b.starts_with("http://localhost")
            });
            let mut builder = Client::builder()
                .timeout(Duration::from_secs(30))
                .user_agent(concat!("aion-cli/", env!("CARGO_PKG_VERSION")));
            if is_loopback {
                builder = builder.no_proxy();
            }
            let client = builder
                .build()
                .map_err(|e| format!("http client error: {e}"))?;

            let mut attempts = Vec::new();
            for base in bases {
                let manifest_url = format!("{base}/manifest.json");
                let m_resp = match client.get(&manifest_url).send().await {
                    Ok(r) if r.status().is_success() => r,
                    Ok(r) => {
                        attempts.push(format!("{manifest_url} -> HTTP {}", r.status().as_u16()));
                        continue;
                    }
                    Err(e) => {
                        attempts.push(format!("{manifest_url} -> {e}"));
                        continue;
                    }
                };
                let manifest_bytes = m_resp
                    .bytes()
                    .await
                    .map_err(|e| format!("read {manifest_url}: {e}"))?
                    .to_vec();

                let manifest_str = match String::from_utf8(manifest_bytes.clone()) {
                    Ok(s) => s,
                    Err(e) => {
                        attempts.push(format!("{manifest_url} -> invalid UTF-8: {e}"));
                        continue;
                    }
                };
                let parsed_manifest = match ExtManifest::from_json_str(&manifest_str) {
                    Ok(m) => m,
                    Err(e) => {
                        attempts.push(format!("{manifest_url} -> invalid manifest: {e}"));
                        continue;
                    }
                };

                // Try fetching plugin.wasm (optional if manifest declares native android sources).
                let wasm_url = format!("{base}/plugin.wasm");
                let wasm_bytes = match client.get(&wasm_url).send().await {
                    Ok(r) if r.status().is_success() => Some(
                        r.bytes()
                            .await
                            .map_err(|e| format!("read {wasm_url}: {e}"))?
                            .to_vec(),
                    ),
                    _ => None,
                };

                // Fetch any declared native Web, Android, iOS, Rust, and C source files.
                let mut android_files = Vec::new();
                let mut native_ok = true;
                let mut native_rels: Vec<String> = Vec::new();
                let mut optional_rels: Vec<String> = Vec::new();
                if let Some(ref web) = parsed_manifest.web {
                    native_rels.extend(web.sources.iter().cloned());
                    if let Some(ref entry) = web.entry {
                        if !native_rels.contains(entry) {
                            native_rels.push(entry.clone());
                        }
                    }
                }
                if let Some(ref android) = parsed_manifest.android {
                    native_rels.extend(android.sources.iter().cloned());
                    optional_rels.extend(android.config_files.iter().cloned());
                }
                if let Some(ref ios) = parsed_manifest.ios {
                    native_rels.extend(ios.sources.iter().cloned());
                    optional_rels.extend(ios.resources.iter().cloned());
                }
                if let Some(ref rust) = parsed_manifest.rust {
                    native_rels.extend(rust.sources.iter().cloned());
                }
                if let Some(ref c) = parsed_manifest.c {
                    native_rels.extend(c.sources.iter().cloned());
                    native_rels.extend(c.headers.iter().cloned());
                }
                for rel in &native_rels {
                    let src_url = format!("{base}/{rel}");
                    match client.get(&src_url).send().await {
                        Ok(r) if r.status().is_success() => {
                            let bytes = r
                                .bytes()
                                .await
                                .map_err(|e| format!("read {src_url}: {e}"))?
                                .to_vec();
                            android_files.push((rel.clone(), bytes));
                        }
                        Ok(r) => {
                            attempts.push(format!("{src_url} -> HTTP {}", r.status().as_u16()));
                            native_ok = false;
                            break;
                        }
                        Err(e) => {
                            attempts.push(format!("{src_url} -> {e}"));
                            native_ok = false;
                            break;
                        }
                    }
                }
                if native_ok {
                    for rel in &optional_rels {
                        let src_url = format!("{base}/{rel}");
                        if let Ok(r) = client.get(&src_url).send().await {
                            if r.status().is_success() {
                                if let Ok(bytes) = r.bytes().await {
                                    android_files.push((rel.clone(), bytes.to_vec()));
                                }
                            }
                        }
                    }
                }

                if !native_ok {
                    continue;
                }
                let is_manifest_only_ui =
                    !parsed_manifest.widgets.is_empty() || !parsed_manifest.icons.is_empty();
                if wasm_bytes.is_none() && android_files.is_empty() && !is_manifest_only_ui {
                    attempts.push(format!(
                        "{base} -> neither plugin.wasm nor platform sources/widgets found"
                    ));
                    continue;
                }

                return Ok(FetchedPlugin {
                    manifest_bytes,
                    wasm_bytes,
                    android_files,
                    used_base: base,
                });
            }

            Err(format!(
                "could not download plugin from any candidate URL ({})",
                attempts.join("; ")
            ))
        })
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::spawn(run)
            .join()
            .map_err(|_| "http download worker panicked".to_string())?
    } else {
        run()
    }
}

/// Inserts or updates `<alias> = "<source>"` inside the `[ext]` table of `aion.toml`.
pub fn upsert_ext_in_aion_toml(toml_path: &Path, alias: &str, source: &str) -> Result<(), String> {
    let raw = fs::read_to_string(toml_path)
        .map_err(|e| format!("read {}: {e}", toml_path.display()))?;
    let new_line = format!("{alias} = \"{source}\"");

    let mut lines: Vec<String> = raw.lines().map(ToString::to_string).collect();
    let mut in_ext = false;
    let mut ext_section_idx: Option<usize> = None;
    let mut last_ext_line: Option<usize> = None;
    let mut replaced = false;

    for (idx, line) in lines.iter_mut().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_ext = trimmed == "[ext]";
            if in_ext {
                ext_section_idx = Some(idx);
                last_ext_line = Some(idx);
            }
            continue;
        }
        if in_ext {
            last_ext_line = Some(idx);
            if !trimmed.starts_with('#') {
                if let Some((k, _)) = trimmed.split_once('=') {
                    if k.trim() == alias {
                        *line = new_line.clone();
                        replaced = true;
                        break;
                    }
                }
            }
        }
    }

    if !replaced {
        if let Some(insert_after) = last_ext_line.or(ext_section_idx) {
            lines.insert(insert_after + 1, new_line);
        } else {
            if !lines.is_empty() && !lines.last().unwrap().is_empty() {
                lines.push(String::new());
            }
            lines.push("[ext]".to_string());
            lines.push(new_line);
        }
    }

    let mut out = lines.join("\n");
    out.push('\n');
    fs::write(toml_path, out).map_err(|e| format!("write {}: {e}", toml_path.display()))
}

/// Parses `[ext]` entries from `aion.toml` returning `(alias, value)` pairs.
pub fn read_ext_entries_from_toml(toml_path: &Path) -> Result<Vec<(String, String)>, String> {
    let raw = fs::read_to_string(toml_path)
        .map_err(|e| format!("read {}: {e}", toml_path.display()))?;
    let mut in_ext = false;
    let mut entries = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_ext = trimmed == "[ext]";
            continue;
        }
        if in_ext {
            if let Some((k, v)) = trimmed.split_once('=') {
                let key = k.trim().to_string();
                let val = v.trim().trim_matches('"').trim_matches('\'').to_string();
                if !key.is_empty() && !val.is_empty() {
                    entries.push((key, val));
                }
            }
        }
    }
    Ok(entries)
}

/// Syncs all remote (`github.com/...` or `http(s)://...`) `[ext]` dependencies listed in `aion.toml`
/// into `target_root` (like `go mod download`).
pub fn sync_ext_from_toml(toml_path: &Path, target_root: &Path) -> Result<Value, String> {
    if !toml_path.is_file() {
        return Err(format!("aion.toml not found at {}", toml_path.display()));
    }
    let entries = read_ext_entries_from_toml(toml_path)?;
    let mut synced = Vec::new();
    let mut skipped = Vec::new();

    let project_root = toml_path.parent().unwrap_or_else(|| Path::new("."));
    let overrides = read_ext_overrides(project_root);

    for (alias, spec) in entries {
        if let Some((mod_id, gh_spec, _entry)) = resolve_catalog_spec(&spec, Some(project_root)) {
            if let Some(ov) = overrides.get(&mod_id) {
                skipped.push(json!({
                    "alias": alias,
                    "spec": spec,
                    "reason": "editable override active",
                    "source_dir": ov.source_dir
                }));
                continue;
            }
            let res = install_remote_ext(&gh_spec, target_root, Some(toml_path))?;
            synced.push(json!({
                "alias": alias,
                "source": gh_spec,
                "id": res["id"],
                "ver": res["ver"],
                "sha256": res["sha256"],
                "installed_path": res["installed_path"]
            }));
        } else if is_remote_ext_source(&spec) {
            let res = install_remote_ext(&spec, target_root, Some(toml_path))?;
            synced.push(json!({
                "alias": alias,
                "source": spec,
                "id": res["id"],
                "ver": res["ver"],
                "sha256": res["sha256"],
                "installed_path": res["installed_path"]
            }));
        } else {
            skipped.push(json!({
                "alias": alias,
                "spec": spec,
                "reason": "non-remote (builtin or local)"
            }));
        }
    }

    Ok(json!({
        "ok": true,
        "toml": toml_path.display().to_string(),
        "synced_count": synced.len(),
        "synced": synced,
        "skipped": skipped
    }))
}

/// Lists curated external `#EXT` modules from `ext-registry.json`, enriched with local
/// installation status and active editable overrides.
pub fn cmd_ext_catalog(
    reg: &ExtRegistry,
    query: Option<&str>,
    project_root: &Path,
) -> Value {
    let catalog = load_ext_catalog(Some(project_root));
    let overrides = read_ext_overrides(project_root);
    let installed_map: BTreeMap<String, (String, String)> = reg
        .list_modules_detailed()
        .into_iter()
        .map(|(id, ver, backend, _caps)| (id.to_string(), (ver.to_string(), backend.to_string())))
        .collect();

    let q_lower = query.map(|q| q.trim().to_ascii_lowercase());
    let mut entries = Vec::new();
    for (id, entry) in &catalog.modules {
        if let Some(ref q) = q_lower {
            if !q.is_empty()
                && !id.to_ascii_lowercase().contains(q)
                && !entry.summary.to_ascii_lowercase().contains(q)
                && !entry.repo.to_ascii_lowercase().contains(q)
                && !entry.targets.iter().any(|t| t.to_ascii_lowercase().contains(q))
            {
                continue;
            }
        }
        let installed = installed_map.get(id);
        let ov = overrides.get(id);
        entries.push(json!({
            "id": id,
            "repo": entry.repo,
            "latest": entry.latest,
            "targets": entry.targets,
            "summary": entry.summary,
            "installed": installed.is_some(),
            "installed_ver": installed.map(|(v, _)| v.as_str()),
            "installed_backend": installed.map(|(_, b)| b.as_str()),
            "editable": ov.is_some(),
            "source_dir": ov.map(|o| o.source_dir.as_str()),
        }));
    }

    json!({
        "ok": true,
        "count": entries.len(),
        "modules": entries,
        "editable_overrides": overrides,
    })
}

/// Smart install: accepts a catalog short ID (`aion/sat`, `aion/sat@1.0.0`), a GitHub specifier
/// (`github.com/owner/repo[@tag]`), an HTTP(S) base URL, or a local plugin directory.
pub fn install_ext_smart(
    source: &str,
    target_root: &Path,
    project_toml: Option<&Path>,
    project_root: &Path,
) -> Result<Value, String> {
    let as_path = Path::new(source);
    if as_path.is_dir() && as_path.join("manifest.json").is_file() {
        return crate::cmd_ext_install(as_path, target_root);
    }
    if let Some((_mod_id, gh_spec, _entry)) = resolve_catalog_spec(source, Some(project_root)) {
        return install_remote_ext(&gh_spec, target_root, project_toml);
    }
    if is_remote_ext_source(source) {
        return install_remote_ext(source, target_root, project_toml);
    }
    crate::cmd_ext_install(as_path, target_root)
}

fn collect_editable_files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let interesting_top = [
        "manifest.json",
        "Cargo.toml",
        "README.md",
        "src/lib.rs",
        ".github/workflows/release.yml",
    ];
    for rel in interesting_top {
        if dir.join(rel).is_file() {
            out.push(rel.to_string());
        }
    }
    for sub in ["web", "android", "ios", "rust", "c", "src"] {
        let sub_dir = dir.join(sub);
        if sub_dir.is_dir() {
            if let Ok(rd) = fs::read_dir(&sub_dir) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if p.is_file() {
                        if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                            let rel = format!("{sub}/{name}");
                            if !out.contains(&rel) {
                                out.push(rel);
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

/// Checks out (or links an existing local clone of) an external `#EXT` repository in editable
/// `go.work`-style mode, recording it in `.aion/ext-overrides.json` so the AI agent can edit
/// its source files and rebuild it in place with `aion ext build`.
pub fn cmd_ext_checkout(
    spec: &str,
    custom_dir: Option<&Path>,
    project_root: &Path,
) -> Result<Value, String> {
    let trimmed = spec.trim();
    let local_candidate = Path::new(trimmed);

    // Case 1: Direct local directory containing manifest.json
    if local_candidate.is_dir() && local_candidate.join("manifest.json").is_file() {
        let abs = fs::canonicalize(local_candidate).unwrap_or_else(|_| local_candidate.to_path_buf());
        let manifest = ExtManifest::from_file(&abs.join("manifest.json"))
            .map_err(|e| format!("invalid manifest.json in {}: {e}", abs.display()))?;
        let mut overrides = read_ext_overrides(project_root);
        overrides.insert(
            manifest.id.clone(),
            ExtOverrideEntry {
                source_dir: abs.display().to_string(),
                repo: None,
            },
        );
        write_ext_overrides(project_root, &overrides)?;
        let files = collect_editable_files(&abs);
        return Ok(json!({
            "ok": true,
            "id": manifest.id,
            "ver": manifest.ver,
            "editable": true,
            "cloned": false,
            "source_dir": abs.display().to_string(),
            "files": files,
            "next_step": format!("Edit files in `{}` and run `aion ext build {}` to compile, validate ABI v1, and hot-sync.", abs.display(), manifest.id)
        }));
    }

    // Case 2: Catalog ID (e.g. `aion/sat`) or GitHub spec (`github.com/owner/repo`)
    let (catalog_id, gh_spec) =
        if let Some((mod_id, gh_str, _entry)) = resolve_catalog_spec(trimmed, Some(project_root)) {
            let parsed = GitHubSpec::parse(&gh_str)
                .ok_or_else(|| format!("invalid catalog repo `{gh_str}`"))?;
            (Some(mod_id), parsed)
        } else if let Some(parsed) = GitHubSpec::parse(trimmed) {
            (None, parsed)
        } else {
            return Err(format!(
                "unknown `#EXT` module or repo `{trimmed}`. Use a catalog ID (run `aion ext catalog`), `github.com/owner/repo`, or a local directory."
            ));
        };

    let overrides_existing = read_ext_overrides(project_root);
    let mut target_dir: Option<PathBuf> = None;
    let mut cloned = false;

    if let Some(dir) = custom_dir {
        target_dir = Some(dir.to_path_buf());
    } else if let Some(ref cid) = catalog_id {
        if let Some(ov) = overrides_existing.get(cid) {
            let p = PathBuf::from(&ov.source_dir);
            if p.is_dir() {
                target_dir = Some(p);
            }
        }
    }

    if target_dir.is_none() {
        // Check sibling folder (e.g. ../aion-ext-sat)
        if let Some(parent) = project_root.canonicalize().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
            let sibling = parent.join(&gh_spec.repo);
            if sibling.is_dir() && sibling.join("manifest.json").is_file() {
                target_dir = Some(sibling);
            }
        }
    }
    if target_dir.is_none() {
        // Check global source cache (~/.aion/src/github.com/<owner>/<repo>)
        if let Some(src_root) = default_ext_src_root() {
            let cached = src_root
                .join("github.com")
                .join(&gh_spec.owner)
                .join(&gh_spec.repo);
            if cached.is_dir() {
                target_dir = Some(cached);
            }
        }
    }

    let dest = target_dir.unwrap_or_else(|| {
        default_ext_src_root()
            .map(|r| r.join("github.com").join(&gh_spec.owner).join(&gh_spec.repo))
            .unwrap_or_else(|| project_root.join(".aion").join("dev").join(&gh_spec.repo))
    });

    if !dest.exists() {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
        }
        let clone_url = format!("https://github.com/{}/{}.git", gh_spec.owner, gh_spec.repo);
        let output = Command::new("git")
            .args(["clone", &clone_url, &dest.display().to_string()])
            .output()
            .map_err(|e| format!("failed to run `git clone`: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "git clone `{clone_url}` failed: {}",
                stderr.trim()
            ));
        }
        cloned = true;
    }

    let abs_dest = fs::canonicalize(&dest).unwrap_or(dest);
    let manifest_path = abs_dest.join("manifest.json");
    let (mod_id, mod_ver) = if manifest_path.is_file() {
        let m = ExtManifest::from_file(&manifest_path)
            .map_err(|e| format!("invalid manifest.json in {}: {e}", abs_dest.display()))?;
        (m.id, Some(m.ver))
    } else {
        (
            catalog_id.unwrap_or_else(|| format!("{}/{}", gh_spec.owner.to_ascii_lowercase(), gh_spec.repo)),
            None,
        )
    };

    let mut overrides = read_ext_overrides(project_root);
    let repo_label = format!("github.com/{}/{}", gh_spec.owner, gh_spec.repo);
    overrides.insert(
        mod_id.clone(),
        ExtOverrideEntry {
            source_dir: abs_dest.display().to_string(),
            repo: Some(repo_label.clone()),
        },
    );
    write_ext_overrides(project_root, &overrides)?;

    let files = collect_editable_files(&abs_dest);
    Ok(json!({
        "ok": true,
        "id": mod_id,
        "ver": mod_ver,
        "repo": repo_label,
        "editable": true,
        "cloned": cloned,
        "source_dir": abs_dest.display().to_string(),
        "files": files,
        "next_step": format!("Edit files in `{}` and run `aion ext build {}` to compile, validate ABI v1, and hot-sync.", abs_dest.display(), mod_id)
    }))
}

/// Builds an editable `#EXT` plugin from its local source directory:
/// 1. Validates `manifest.json` (ABI v1).
/// 2. Compiles `Cargo.toml` for `wasm32-unknown-unknown` if present and writes `plugin.wasm`.
/// 3. Validates WASM ABI v1 exports and declared `web`/`android`/`ios`/`rust`/`c` files.
/// 4. Hot-syncs the built artifact into `target_root` (e.g. `./.aion/ext/`).
pub fn cmd_ext_build(
    module_or_dir: &str,
    project_root: &Path,
    target_root: &Path,
    install: bool,
) -> Result<Value, String> {
    let overrides = read_ext_overrides(project_root);
    let trimmed = module_or_dir.trim();
    let source_dir = if let Some(ov) = overrides.get(trimmed) {
        PathBuf::from(&ov.source_dir)
    } else {
        let direct = PathBuf::from(trimmed);
        if direct.is_dir() {
            direct
        } else {
            let catalog = load_ext_catalog(Some(project_root));
            let repo_dist = catalog
                .modules
                .get(trimmed)
                .and_then(|e| GitHubSpec::parse(&e.repo))
                .map(|gh| project_root.join("dist").join(gh.repo))
                .filter(|p| p.is_dir());
            let pkg_dist = trimmed
                .split_once('/')
                .map(|(_, pkg)| project_root.join("dist").join(format!("aion-ext-{pkg}")))
                .filter(|p| p.is_dir());
            repo_dist.or(pkg_dist).unwrap_or(direct)
        }
    };

    if !source_dir.is_dir() {
        return Err(format!(
            "editable plugin `{module_or_dir}` not found (neither an active override in .aion/ext-overrides.json nor an existing directory)"
        ));
    }

    let manifest_path = source_dir.join("manifest.json");
    if !manifest_path.is_file() {
        return Err(format!(
            "missing manifest.json in {}",
            source_dir.display()
        ));
    }
    let manifest = ExtManifest::from_file(&manifest_path)
        .map_err(|e| format!("invalid manifest.json in {}: {e}", source_dir.display()))?;

    let mut built_wasm = false;
    let cargo_candidates = [
        source_dir.join("Cargo.toml"),
        source_dir.join("wasm").join("Cargo.toml"),
    ];
    if let Some(cargo_toml) = cargo_candidates.into_iter().find(|p| p.is_file()) {
        let cargo_dir = cargo_toml.parent().unwrap_or(&source_dir);
        let output = Command::new("cargo")
            .args([
                "build",
                "--release",
                "--target",
                "wasm32-unknown-unknown",
                "--manifest-path",
                &cargo_toml.display().to_string(),
            ])
            .output()
            .map_err(|e| format!("failed to run cargo build for WASM plugin: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "cargo build --target wasm32-unknown-unknown failed:\n{}",
                stderr.trim()
            ));
        }
        let release_dir = cargo_dir
            .join("target")
            .join("wasm32-unknown-unknown")
            .join("release");
        let wasm_file = fs::read_dir(&release_dir)
            .map_err(|e| format!("read {}: {e}", release_dir.display()))?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().and_then(|e| e.to_str()) == Some("wasm"))
            .ok_or_else(|| {
                format!(
                    "no `.wasm` artifact produced under {}",
                    release_dir.display()
                )
            })?;
        fs::copy(&wasm_file, source_dir.join("plugin.wasm"))
            .map_err(|e| format!("failed to copy built wasm to plugin.wasm: {e}"))?;
        built_wasm = true;
    }

    let install_res = if install {
        Some(crate::cmd_ext_install(&source_dir, target_root)?)
    } else {
        if source_dir.join("plugin.wasm").is_file() {
            let _ = WasmExtPlugin::from_files(&manifest_path, &source_dir.join("plugin.wasm"))?;
        }
        None
    };

    Ok(json!({
        "ok": true,
        "id": manifest.id,
        "ver": manifest.ver,
        "source_dir": source_dir.display().to_string(),
        "built_wasm": built_wasm,
        "installed": install,
        "installed_path": install_res.as_ref().and_then(|v| v.get("installed_path")).and_then(Value::as_str),
        "backend": install_res.as_ref().and_then(|v| v.get("backend")).and_then(Value::as_str),
    }))
}

/// Removes an editable override from `.aion/ext-overrides.json`.
pub fn cmd_ext_unlink(module_id: &str, project_root: &Path) -> Result<Value, String> {
    let mut overrides = read_ext_overrides(project_root);
    let removed = overrides.remove(module_id.trim());
    if removed.is_none() {
        return Err(format!(
            "no active editable override for `{module_id}` in {}",
            overrides_file_path(project_root).display()
        ));
    }
    write_ext_overrides(project_root, &overrides)?;
    Ok(json!({
        "ok": true,
        "unlinked": module_id.trim(),
        "previous_source_dir": removed.map(|r| r.source_dir)
    }))
}

fn github_release_workflow_yaml(has_wasm: bool) -> String {
    if has_wasm {
        r#"name: Release AION #EXT Plugin

on:
  push:
    tags:
      - 'v*'

permissions:
  contents: write

jobs:
  release:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with:
          targets: wasm32-unknown-unknown
      - name: Build plugin.wasm
        run: |
          cargo build --release --target wasm32-unknown-unknown
          cp target/wasm32-unknown-unknown/release/*.wasm plugin.wasm
      - name: Publish GitHub Release
        uses: softprops/action-gh-release@v2
        with:
          files: |
            manifest.json
            plugin.wasm
"#
        .to_string()
    } else {
        r#"name: Release AION #EXT Plugin

on:
  push:
    tags:
      - 'v*'

permissions:
  contents: write

jobs:
  release:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - name: Publish GitHub Release
        uses: softprops/action-gh-release@v2
        with:
          files: |
            manifest.json
            c/*
            web/*
            android/*
            ios/*
"#
        .to_string()
    }
}

/// Scaffolds a standalone GitHub-ready `#EXT` plugin repository (`wasm`, `hybrid`, or `c-rt`)
/// complete with ABI v1 `manifest.json`, source template, and `.github/workflows/release.yml`.
pub fn cmd_ext_new(
    module_id: &str,
    template: &str,
    out_dir: &Path,
    project_root: Option<&Path>,
) -> Result<Value, String> {
    let trimmed_id = module_id.trim();
    let Some((org, pkg)) = trimmed_id.split_once('/') else {
        return Err(format!(
            "invalid module id `{trimmed_id}`: expected `org/pkg` (e.g. `acme/payments`)"
        ));
    };
    if !is_safe_segment(org) || !is_safe_segment(pkg) {
        return Err(format!("invalid module id `{trimmed_id}`"));
    }

    if out_dir.exists() {
        return Err(format!(
            "target directory `{}` already exists",
            out_dir.display()
        ));
    }
    fs::create_dir_all(out_dir)
        .map_err(|e| format!("failed to create {}: {e}", out_dir.display()))?;

    let crate_name = format!("aion-ext-{pkg}");
    let c_stem = pkg.replace('-', "_");
    let tpl = template.trim().to_ascii_lowercase();
    let mut created_files = Vec::new();
    let has_wasm = matches!(tpl.as_str(), "" | "wasm" | "hybrid");

    match tpl.as_str() {
        "" | "wasm" => {
            let manifest = json!({
                "abi": 1,
                "id": trimmed_id,
                "ver": "0.1.0",
                "caps": [],
                "types": {},
                "errs": ["invalid_input"],
                "fns": {
                    "ping": {
                        "args": [{ "n": "name", "t": "str" }],
                        "ret": "str",
                        "async": false,
                        "errs": ["invalid_input"]
                    }
                }
            });
            fs::write(
                out_dir.join("manifest.json"),
                serde_json::to_string_pretty(&manifest).unwrap() + "\n",
            )
            .map_err(|e| format!("write manifest.json: {e}"))?;
            created_files.push("manifest.json".to_string());

            let cargo_toml = format!(
                r#"[package]
name = "{crate_name}"
version = "0.1.0"
edition = "2021"

[lib]
crate-type = ["cdylib"]

[dependencies]
serde = {{ version = "1.0", features = ["derive"] }}
serde_json = "1.0"

[profile.release]
opt-level = "z"
lto = true
strip = true
"#
            );
            fs::write(out_dir.join("Cargo.toml"), cargo_toml)
                .map_err(|e| format!("write Cargo.toml: {e}"))?;
            created_files.push("Cargo.toml".to_string());

            fs::create_dir_all(out_dir.join("src"))
                .map_err(|e| format!("create src/: {e}"))?;
            let lib_rs = r#"use serde_json::{json, Value};
use std::alloc::{alloc, Layout};

#[no_mangle]
pub extern "C" fn aion_abi_version() -> i32 {
    1
}

#[no_mangle]
pub extern "C" fn aion_alloc(len: i32) -> i32 {
    let layout = Layout::from_size_align(len.max(1) as usize, 1).unwrap();
    unsafe { alloc(layout) as i32 }
}

fn pack_response(val: Value) -> i64 {
    let bytes = serde_json::to_vec(&val).unwrap_or_else(|_| b"{}".to_vec());
    let ptr = aion_alloc(bytes.len() as i32);
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
    }
    ((ptr as u64) << 32 | (bytes.len() as u64)) as i64
}

#[no_mangle]
pub extern "C" fn aion_invoke(ptr: i32, len: i32) -> i64 {
    let slice = unsafe { std::slice::from_raw_parts(ptr as *const u8, len.max(0) as usize) };
    let req: Value = serde_json::from_slice(slice).unwrap_or_default();
    let fn_name = req.get("fn").and_then(Value::as_str).unwrap_or("");
    let args = req.get("args").and_then(Value::as_array).cloned().unwrap_or_default();

    let resp = match fn_name {
        "ping" => {
            let name = args.first().and_then(Value::as_str).unwrap_or("world");
            json!({ "ok": true, "value": format!("pong:{name}") })
        }
        other => json!({ "ok": false, "code": "invalid_input", "message": format!("unknown fn `{other}`") }),
    };
    pack_response(resp)
}
"#;
            fs::write(out_dir.join("src/lib.rs"), lib_rs)
                .map_err(|e| format!("write src/lib.rs: {e}"))?;
            created_files.push("src/lib.rs".to_string());
        }
        "c-rt" => {
            let c_rel = format!("c/aion_ext_{c_stem}.c");
            let manifest = json!({
                "abi": 1,
                "id": trimmed_id,
                "ver": "0.1.0",
                "caps": ["hw"],
                "types": {},
                "errs": ["hw_fault"],
                "fns": {
                    "read_value": {
                        "args": [{ "n": "channel", "t": "i32" }],
                        "ret": "f64",
                        "async": false,
                        "rt_safe": true,
                        "errs": ["hw_fault"],
                        "scope": ["server"]
                    },
                    "estop": {
                        "args": [],
                        "ret": "void",
                        "async": false,
                        "rt_safe": true,
                        "errs": [],
                        "scope": ["server"]
                    }
                },
                "c": {
                    "sources": [c_rel]
                }
            });
            fs::write(
                out_dir.join("manifest.json"),
                serde_json::to_string_pretty(&manifest).unwrap() + "\n",
            )
            .map_err(|e| format!("write manifest.json: {e}"))?;
            created_files.push("manifest.json".to_string());

            fs::create_dir_all(out_dir.join("c")).map_err(|e| format!("create c/: {e}"))?;
            let c_code = format!(
                r#"/* AION Hard Real-Time C99 Driver: {trimmed_id} (zero-heap, rt_safe) */
#include <stdint.h>

double aion_ext_{c_stem}_read_value(int32_t channel) {{
    (void)channel;
    return 0.0;
}}

void aion_ext_{c_stem}_estop(void) {{
    /* Safe hardware E-STOP hook */
}}
"#
            );
            fs::write(out_dir.join(&c_rel), c_code).map_err(|e| format!("write {c_rel}: {e}"))?;
            created_files.push(c_rel);
        }
        "hybrid" => {
            let web_rel = format!("web/{c_stem}.js");
            let android_rel = format!("android/Aion{}Service.java", to_pascal_case(pkg));
            let ios_rel = format!("ios/Aion{}Service.swift", to_pascal_case(pkg));
            let svc_name = format!("Aion{}Service", to_pascal_case(pkg));
            let manifest = json!({
                "abi": 1,
                "id": trimmed_id,
                "ver": "0.1.0",
                "caps": [],
                "types": {},
                "errs": ["unavailable"],
                "fns": {
                    "status": {
                        "args": [],
                        "ret": "str",
                        "async": false,
                        "errs": ["unavailable"],
                        "scope": ["client", "web", "android", "ios"]
                    }
                },
                "web": {
                    "entry": web_rel,
                    "sources": [web_rel]
                },
                "android": {
                    "sources": [android_rel],
                    "service_classes": { "default": format!("dev.aion.ext.{svc_name}") }
                },
                "ios": {
                    "sources": [ios_rel],
                    "service_classes": { "default": svc_name }
                }
            });
            fs::write(
                out_dir.join("manifest.json"),
                serde_json::to_string_pretty(&manifest).unwrap() + "\n",
            )
            .map_err(|e| format!("write manifest.json: {e}"))?;
            created_files.push("manifest.json".to_string());

            fs::create_dir_all(out_dir.join("web")).map_err(|e| format!("create web/: {e}"))?;
            fs::create_dir_all(out_dir.join("android"))
                .map_err(|e| format!("create android/: {e}"))?;
            fs::create_dir_all(out_dir.join("ios")).map_err(|e| format!("create ios/: {e}"))?;

            fs::write(
                out_dir.join(&web_rel),
                format!("export function status() {{ return \"ok:{trimmed_id}\"; }}\n"),
            )
            .map_err(|e| format!("write {web_rel}: {e}"))?;
            fs::write(
                out_dir.join(&android_rel),
                format!(
                    "package dev.aion.ext;\npublic class {svc_name} {{\n  public static String status() {{ return \"ok:{trimmed_id}\"; }}\n}}\n"
                ),
            )
            .map_err(|e| format!("write {android_rel}: {e}"))?;
            fs::write(
                out_dir.join(&ios_rel),
                format!(
                    "import Foundation\npublic final class {svc_name} {{\n  public static func status() -> String {{ return \"ok:{trimmed_id}\" }}\n}}\n"
                ),
            )
            .map_err(|e| format!("write {ios_rel}: {e}"))?;
            created_files.push(web_rel);
            created_files.push(android_rel);
            created_files.push(ios_rel);
        }
        other => {
            return Err(format!(
                "unsupported template `{other}`: expected `wasm`, `hybrid`, or `c-rt`"
            ));
        }
    }

    // Write .github/workflows/release.yml, .gitignore, and README.md
    let wf_dir = out_dir.join(".github").join("workflows");
    fs::create_dir_all(&wf_dir).map_err(|e| format!("create workflows dir: {e}"))?;
    fs::write(wf_dir.join("release.yml"), github_release_workflow_yaml(has_wasm))
        .map_err(|e| format!("write release.yml: {e}"))?;
    created_files.push(".github/workflows/release.yml".to_string());

    fs::write(out_dir.join(".gitignore"), "/target/\nplugin.wasm\n.DS_Store\n")
        .map_err(|e| format!("write .gitignore: {e}"))?;
    created_files.push(".gitignore".to_string());

    fs::write(
        out_dir.join("README.md"),
        format!(
            "# {crate_name}\n\nExternal AION `#EXT` module `{trimmed_id}` (ABI v1).\n\n## Install\n```bash\naion ext install github.com/<owner>/{crate_name}@v0.1.0\n```\n\n## Local Editable Dev\n```bash\naion ext checkout ./{crate_name}\naion ext build {trimmed_id}\n```\n"
        ),
    )
    .map_err(|e| format!("write README.md: {e}"))?;
    created_files.push("README.md".to_string());

    // Validate generated manifest immediately
    let _ = ExtManifest::from_file(&out_dir.join("manifest.json"))
        .map_err(|e| format!("internal error validating generated manifest: {e}"))?;

    let abs_out = fs::canonicalize(out_dir).unwrap_or_else(|_| out_dir.to_path_buf());
    let mut linked = false;
    if let Some(proj) = project_root {
        if proj.join("aion.toml").is_file() || proj.join(".aion").is_dir() {
            let mut overrides = read_ext_overrides(proj);
            overrides.insert(
                trimmed_id.to_string(),
                ExtOverrideEntry {
                    source_dir: abs_out.display().to_string(),
                    repo: None,
                },
            );
            write_ext_overrides(proj, &overrides)?;
            linked = true;
        }
    }

    Ok(json!({
        "ok": true,
        "id": trimmed_id,
        "template": if tpl.is_empty() { "wasm" } else { tpl.as_str() },
        "source_dir": abs_out.display().to_string(),
        "linked_as_editable": linked,
        "files": created_files,
    }))
}

fn to_pascal_case(s: &str) -> String {
    s.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<Vec<String>, String> {
    let mut copied = Vec::new();
    fs::create_dir_all(dst).map_err(|e| format!("create {}: {e}", dst.display()))?;
    for entry in fs::read_dir(src).map_err(|e| format!("read {}: {e}", src.display()))? {
        let entry = entry.map_err(|e| format!("read entry: {e}"))?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if matches!(name_str.as_ref(), "target" | ".git" | ".DS_Store") {
            continue;
        }
        let src_p = entry.path();
        let dst_p = dst.join(&name);
        if src_p.is_dir() {
            for sub in copy_dir_recursive(&src_p, &dst_p)? {
                copied.push(format!("{name_str}/{sub}"));
            }
        } else if src_p.is_file() {
            fs::copy(&src_p, &dst_p)
                .map_err(|e| format!("copy {} -> {}: {e}", src_p.display(), dst_p.display()))?;
            copied.push(name_str.to_string());
        }
    }
    Ok(copied)
}

/// Exports an existing in-repo `#EXT` plugin (`dist/<repo>` + optional `plugins/<repo>-wasm`)
/// into a standalone GitHub repository directory ready to `git init && git push`.
pub fn cmd_ext_export_repo(
    module_id: &str,
    repo_root: &Path,
    out_dir: &Path,
) -> Result<Value, String> {
    let catalog = load_ext_catalog(Some(repo_root));
    let entry = catalog
        .modules
        .get(module_id.trim())
        .ok_or_else(|| format!("module `{module_id}` not found in ext-registry.json"))?;
    let gh = GitHubSpec::parse(&entry.repo)
        .ok_or_else(|| format!("invalid repo `{}` in ext-registry.json", entry.repo))?;

    let dist_dir = repo_root.join("dist").join(&gh.repo);
    let wasm_src_dir = repo_root.join("plugins").join(format!("{}-wasm", gh.repo));
    if !dist_dir.is_dir() && !wasm_src_dir.is_dir() {
        return Err(format!(
            "no in-repo sources found for `{module_id}` (checked {} and {})",
            dist_dir.display(),
            wasm_src_dir.display()
        ));
    }

    fs::create_dir_all(out_dir)
        .map_err(|e| format!("create {}: {e}", out_dir.display()))?;

    let mut files = Vec::new();
    if dist_dir.is_dir() {
        files.extend(copy_dir_recursive(&dist_dir, out_dir)?);
    }
    let has_wasm_src = wasm_src_dir.is_dir();
    if has_wasm_src {
        for rel in copy_dir_recursive(&wasm_src_dir, out_dir)? {
            if !files.contains(&rel) {
                files.push(rel);
            }
        }
    }

    let wf_dir = out_dir.join(".github").join("workflows");
    fs::create_dir_all(&wf_dir).map_err(|e| format!("create workflows dir: {e}"))?;
    fs::write(wf_dir.join("release.yml"), github_release_workflow_yaml(has_wasm_src))
        .map_err(|e| format!("write release.yml: {e}"))?;
    if !files.contains(&".github/workflows/release.yml".to_string()) {
        files.push(".github/workflows/release.yml".to_string());
    }
    if !out_dir.join(".gitignore").is_file() {
        fs::write(out_dir.join(".gitignore"), "/target/\n.DS_Store\n")
            .map_err(|e| format!("write .gitignore: {e}"))?;
        files.push(".gitignore".to_string());
    }

    Ok(json!({
        "ok": true,
        "id": module_id.trim(),
        "repo": entry.repo,
        "out_dir": out_dir.display().to_string(),
        "has_wasm_source": has_wasm_src,
        "files_count": files.len(),
        "next_steps": [
            format!("cd {}", out_dir.display()),
            "git init && git add . && git commit -m \"feat: initial release\"",
            format!("git remote add origin https://{}.git && git push -u origin main", entry.repo),
            format!("git tag v{} && git push --tags", entry.latest)
        ]
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_spec_variants() {
        let a = GitHubSpec::parse("github.com/GrupoEHO/aion-ext-dotenv@v1.0.0").unwrap();
        assert_eq!(a.owner, "GrupoEHO");
        assert_eq!(a.repo, "aion-ext-dotenv");
        assert_eq!(a.git_ref.as_deref(), Some("v1.0.0"));
        assert_eq!(a.canonical_spec(), "github.com/GrupoEHO/aion-ext-dotenv@v1.0.0");
        assert_eq!(
            a.candidate_base_urls()[0],
            "https://github.com/GrupoEHO/aion-ext-dotenv/releases/download/v1.0.0"
        );

        let b = GitHubSpec::parse("https://github.com/GrupoEHO/aion-ext-dotenv.git").unwrap();
        assert_eq!(b.repo, "aion-ext-dotenv");
        assert_eq!(b.git_ref, None);
        assert_eq!(
            b.candidate_base_urls()[0],
            "https://github.com/GrupoEHO/aion-ext-dotenv/releases/latest/download"
        );

        let c = GitHubSpec::parse("github:acme/tax@main").unwrap();
        assert_eq!(c.canonical_spec(), "github.com/acme/tax@main");

        assert!(GitHubSpec::parse("./local/plugin").is_none());
        assert!(GitHubSpec::parse("github.com/../evil").is_none());
    }

    #[test]
    fn lockfile_records_and_rejects_tampered_sha256() {
        let tmp = std::env::temp_dir().join(format!("aion_lock_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let toml_path = tmp.join("aion.toml");
        fs::write(&toml_path, "[project]\nname = \"demo\"\n").unwrap();

        verify_or_record_lockfile(
            &toml_path,
            "mi-org/sat-cfdi",
            "1.0.0",
            "github.com/mi-org/sat-cfdi@v1.0.0",
            "sha256:aaaa1111",
            "native-platform",
        )
        .expect("initial pin");

        // Same hash succeeds
        verify_or_record_lockfile(
            &toml_path,
            "mi-org/sat-cfdi",
            "1.0.0",
            "github.com/mi-org/sat-cfdi@v1.0.0",
            "sha256:aaaa1111",
            "native-platform",
        )
        .expect("matching pin");

        // Tampered hash fails with E_EXT_HASH_MISMATCH
        let err = verify_or_record_lockfile(
            &toml_path,
            "mi-org/sat-cfdi",
            "1.0.0",
            "github.com/mi-org/sat-cfdi@v1.0.0",
            "sha256:evil9999",
            "native-platform",
        )
        .unwrap_err();
        assert!(err.contains("E_EXT_HASH_MISMATCH"), "got: {err}");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn catalog_resolves_short_ids_and_editable_lifecycle_works_end_to_end() {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp = std::env::temp_dir().join(format!("aion_ext_dev_flow_{uniq}"));
        let project_dir = tmp.join("my_app");
        let plugin_dir = tmp.join("aion-ext-servo");
        let ext_root = project_dir.join(".aion").join("ext");
        fs::create_dir_all(&project_dir).unwrap();
        fs::write(project_dir.join("aion.toml"), "[project]\nname = \"my_app\"\n").unwrap();

        // 1. Catalog resolves official short IDs
        let (mod_id, gh_spec, entry) =
            resolve_catalog_spec("aion/sat", Some(&project_dir)).expect("catalog hit");
        assert_eq!(mod_id, "aion/sat");
        assert_eq!(gh_spec, "github.com/GrupoEHO/aion-ext-sat@v1.0.0");
        assert!(entry.targets.contains(&"wasm".to_string()));

        // 2. Scaffold a new standalone c-rt plugin repo & auto-link as editable
        let new_res =
            cmd_ext_new("acme/servo", "c-rt", &plugin_dir, Some(&project_dir)).expect("ext new");
        assert_eq!(new_res["ok"], true);
        assert_eq!(new_res["linked_as_editable"], true);
        assert!(plugin_dir.join("manifest.json").is_file());
        assert!(plugin_dir.join("c/aion_ext_servo.c").is_file());
        assert!(plugin_dir.join(".github/workflows/release.yml").is_file());

        // 3. Build & hot-sync the editable plugin into ./.aion/ext
        let build_res =
            cmd_ext_build("acme/servo", &project_dir, &ext_root, true).expect("ext build");
        assert_eq!(build_res["ok"], true);
        assert_eq!(build_res["installed"], true);
        assert!(ext_root.join("acme/servo/0.1.0/manifest.json").is_file());
        assert!(ext_root.join("acme/servo/0.1.0/c/aion_ext_servo.c").is_file());

        // 4. Checkout an existing local hybrid plugin and verify overrides
        let hybrid_dir = tmp.join("aion-ext-pay");
        cmd_ext_new("acme/pay", "hybrid", &hybrid_dir, None).expect("new hybrid");
        let co_res = cmd_ext_checkout(
            &hybrid_dir.display().to_string(),
            None,
            &project_dir,
        )
        .expect("checkout local");
        assert_eq!(co_res["id"], "acme/pay");
        assert_eq!(co_res["editable"], true);
        assert_eq!(read_ext_overrides(&project_dir).len(), 2);

        // 5. Unlink removes editable override
        let unlink_res = cmd_ext_unlink("acme/servo", &project_dir).expect("unlink");
        assert_eq!(unlink_res["unlinked"], "acme/servo");
        assert!(!read_ext_overrides(&project_dir).contains_key("acme/servo"));

        // 6. Export an existing in-repo plugin (aion/can) into a standalone GitHub repo
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let export_dir = tmp.join("export_can");
        let exp_res =
            cmd_ext_export_repo("aion/can", &repo_root, &export_dir).expect("export-repo");
        assert_eq!(exp_res["ok"], true);
        assert!(export_dir.join("manifest.json").is_file());
        assert!(export_dir.join("c/aion_ext_can.c").is_file());
        assert!(export_dir.join(".github/workflows/release.yml").is_file());

        let _ = fs::remove_dir_all(&tmp);
    }
}
