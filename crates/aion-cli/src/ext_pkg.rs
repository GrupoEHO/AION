use std::fs;
use std::path::Path;
use std::time::Duration;

use aion_ext::{ExtManifest, WasmExtPlugin};
use reqwest::Client;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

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

                // Fetch any declared native Android and Rust source files.
                let mut android_files = Vec::new();
                let mut native_ok = true;
                let mut native_rels: Vec<String> = Vec::new();
                if let Some(ref android) = parsed_manifest.android {
                    native_rels.extend(android.sources.iter().cloned());
                }
                if let Some(ref rust) = parsed_manifest.rust {
                    native_rels.extend(rust.sources.iter().cloned());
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

                if !native_ok {
                    continue;
                }
                if wasm_bytes.is_none() && android_files.is_empty() {
                    attempts.push(format!(
                        "{base} -> neither plugin.wasm nor android.sources/rust.sources found"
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

    for (alias, spec) in entries {
        if is_remote_ext_source(&spec) {
            let res = install_remote_ext(&spec, target_root, None)?;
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
}
