use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use aion_ast::{
    format_node, DiagnosticReport, FlatNode, HttpMethod, NodeKind, Program, TestStmt,
};
use aion_checker::check_program;
use aion_ext::ExtRegistry;
use aion_runtime_net::RuntimeConfig;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const MAX_CACHE_ENTRIES: usize = 256;

/// Metadata returned by [`check_program_cached`] describing incremental cache status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckCacheMeta {
    pub hit: bool,
    pub program_hash: String,
    pub changed_nodes: usize,
    pub total_nodes: usize,
}

#[derive(Debug)]
struct BoundedCache<V> {
    map: HashMap<String, V>,
    order: VecDeque<String>,
    max_entries: usize,
}

impl<V> BoundedCache<V> {
    fn new(max_entries: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            max_entries: max_entries.max(1),
        }
    }

    fn get(&self, key: &str) -> Option<&V> {
        self.map.get(key)
    }

    fn insert(&mut self, key: String, val: V) {
        if self.map.contains_key(&key) {
            self.map.insert(key, val);
            return;
        }
        while self.map.len() >= self.max_entries {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(key.clone());
        self.map.insert(key, val);
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

struct AionCacheState {
    check_cache: BoundedCache<DiagnosticReport>,
    sim_cache: BoundedCache<(Value, bool)>,
    test_cache: BoundedCache<(Value, bool)>,
    last_node_hashes: BTreeMap<String, String>,
}

impl AionCacheState {
    fn new() -> Self {
        Self {
            check_cache: BoundedCache::new(MAX_CACHE_ENTRIES),
            sim_cache: BoundedCache::new(MAX_CACHE_ENTRIES),
            test_cache: BoundedCache::new(MAX_CACHE_ENTRIES),
            last_node_hashes: BTreeMap::new(),
        }
    }
}

static GLOBAL_CACHE: OnceLock<Mutex<AionCacheState>> = OnceLock::new();

fn cache_state() -> &'static Mutex<AionCacheState> {
    GLOBAL_CACHE.get_or_init(|| Mutex::new(AionCacheState::new()))
}

/// Clears all in-process incremental caches (`aion_check`, `aion_sim`, `aion_test`).
pub fn clear_all_caches() {
    let mut state = cache_state().lock().unwrap_or_else(|e| e.into_inner());
    state.check_cache.clear();
    state.sim_cache.clear();
    state.test_cache.clear();
    state.last_node_hashes.clear();
}

/// Content-addressed per-node hash and `#ID` dependency graph of a parsed AION [`Program`].
#[derive(Debug, Clone)]
pub struct ProgramGraphIndex {
    /// Whole-program content hash (ordered nodes, formatting, `module_id`, `source_file`).
    pub program_hash: String,
    /// Per-node canonical content hash keyed by `#ID`.
    pub node_hashes: BTreeMap<String, String>,
    /// Canonical formatted source per `#ID`.
    formatted_nodes: HashMap<String, String>,
    /// Direct `#ID` -> referenced `#ID`s adjacency list.
    deps: HashMap<String, BTreeSet<String>>,
    /// Global ambient nodes (`#CFG`, `#EXT`, `#THEME`) that affect validation and execution.
    ambient_nodes: BTreeSet<String>,
    /// Mapping of `#CMP_*` component short name (e.g. `UiBtn`) -> declaring `#CMP_*` node ID.
    cmp_by_name: HashMap<String, String>,
    /// `ROOT` node ID and its `@init` event-only fingerprint + transitive `#ID` deps.
    root_init_hash: Option<String>,
    root_init_deps: BTreeSet<String>,
}

impl ProgramGraphIndex {
    pub fn build(program: &Program) -> Self {
        let mut declared_ids: BTreeSet<String> = BTreeSet::new();
        let mut cmp_by_name: HashMap<String, String> = HashMap::new();
        let mut ambient_nodes: BTreeSet<String> = BTreeSet::new();

        for node in &program.nodes {
            let id = node.id.as_str().to_string();
            declared_ids.insert(id.clone());
            match &node.kind {
                NodeKind::Cfg(_) | NodeKind::Ext(_) | NodeKind::Theme(_) => {
                    ambient_nodes.insert(id);
                }
                NodeKind::Component(c) => {
                    cmp_by_name.insert(c.name.clone(), id);
                }
                _ => {}
            }
        }

        let mut prog_hasher = Sha256::new();
        let mut node_hashes: BTreeMap<String, String> = BTreeMap::new();
        let mut formatted_nodes: HashMap<String, String> = HashMap::new();
        let mut deps: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut root_init_hash: Option<String> = None;
        let mut root_init_deps: BTreeSet<String> = BTreeSet::new();

        for node in &program.nodes {
            let id = node.id.as_str().to_string();
            let formatted = format_node(node);
            let mod_tag = node.module_id.as_deref().unwrap_or("");
            let src_tag = node.source_file.as_deref().unwrap_or("");

            // Whole-program hash preserves node ordering, duplicate IDs, module_id, and source_file.
            prog_hasher.update(id.as_bytes());
            prog_hasher.update(b"\x1f");
            prog_hasher.update(mod_tag.as_bytes());
            prog_hasher.update(b"\x1f");
            prog_hasher.update(src_tag.as_bytes());
            prog_hasher.update(b"\x1f");
            prog_hasher.update(formatted.as_bytes());
            prog_hasher.update(b"\x1e");

            let mut nh = Sha256::new();
            nh.update(mod_tag.as_bytes());
            nh.update(b"\x1f");
            nh.update(formatted.as_bytes());
            let hash_hex = hex_encode(&nh.finalize());

            // If duplicate IDs exist, fold them deterministically so changes to either invalidate.
            node_hashes
                .entry(id.clone())
                .and_modify(|prev| {
                    let mut comb = Sha256::new();
                    comb.update(prev.as_bytes());
                    comb.update(b":");
                    comb.update(hash_hex.as_bytes());
                    *prev = hex_encode(&comb.finalize());
                })
                .or_insert(hash_hex);

            let mut node_deps = extract_node_refs(&formatted, &declared_ids);
            node_deps.remove(&id);

            // If this is a UI node instantiating a #CMP_* component by name, link that component.
            if let NodeKind::Ui(ui) = &node.kind {
                if let Some(cmp_id) = cmp_by_name.get(&ui.widget) {
                    node_deps.insert(cmp_id.clone());
                }
                if ui.widget == "ROOT" {
                    let init_events: Vec<&aion_ast::EventHandler> =
                        ui.events.iter().filter(|e| e.event == "init").collect();
                    if !init_events.is_empty() {
                        let init_json =
                            serde_json::to_string(&init_events).unwrap_or_default();
                        root_init_hash = Some(sha256_hex(init_json.as_bytes()));
                        root_init_deps = extract_node_refs(&init_json, &declared_ids);
                    }
                }
            }

            formatted_nodes.insert(id.clone(), formatted);
            deps.entry(id).or_default().extend(node_deps);
        }

        Self {
            program_hash: hex_encode(&prog_hasher.finalize()),
            node_hashes,
            formatted_nodes,
            deps,
            ambient_nodes,
            cmp_by_name,
            root_init_hash,
            root_init_deps,
        }
    }

    /// Computes the transitive closure of `#ID` nodes reachable from `roots`.
    pub fn transitive_closure(&self, roots: &BTreeSet<String>) -> BTreeSet<String> {
        let mut visited: BTreeSet<String> = BTreeSet::new();
        let mut stack: Vec<String> = roots.iter().cloned().collect();
        while let Some(cur) = stack.pop() {
            if !visited.insert(cur.clone()) {
                continue;
            }
            if let Some(children) = self.deps.get(&cur) {
                for ch in children {
                    if !visited.contains(ch) {
                        stack.push(ch.clone());
                    }
                }
            }
        }
        visited
    }

    /// Returns `true` if any node in `closure` calls nondeterministic runtime primitives
    /// (`RAND()`, `RAND_INT()`, `UID()`, or `NOW()` when `clock_provided` is `false`).
    pub fn closure_is_nondeterministic(
        &self,
        closure: &BTreeSet<String>,
        clock_provided: bool,
    ) -> bool {
        for id in closure {
            if let Some(code) = self.formatted_nodes.get(id) {
                if text_is_nondeterministic(code, clock_provided) {
                    return true;
                }
            }
        }
        false
    }

    /// Computes a deterministic content-addressed hash for a single `#TEST_*` node's
    /// transitive dependency subgraph, plus whether the test subgraph is cacheable.
    pub fn test_subgraph_key(
        &self,
        program: &Program,
        test_node: &FlatNode,
        registry_fp: &str,
        config_fp: &str,
    ) -> (String, bool) {
        let mut roots: BTreeSet<String> = BTreeSet::new();
        roots.insert(test_node.id.as_str().to_string());
        roots.extend(self.ambient_nodes.iter().cloned());

        let mut clock_provided = false;
        let mut fallback_all_apis = false;

        if let NodeKind::Test(t) = &test_node.kind {
            clock_provided = t
                .steps
                .iter()
                .any(|s| matches!(s, TestStmt::ProvideClock { .. }));

            match t.kind.as_str() {
                "UI" | "PROP" => {
                    roots.extend(self.root_init_deps.iter().cloned());
                }
                "API" => {
                    for step in &t.steps {
                        if let TestStmt::ApiCall { method, path, .. } = step {
                            let matched = match_api_nodes(program, *method, path);
                            if matched.is_empty() {
                                fallback_all_apis = true;
                            } else {
                                roots.extend(matched);
                            }
                        }
                    }
                    if fallback_all_apis {
                        for n in &program.nodes {
                            if matches!(n.kind, NodeKind::Srv(_) | NodeKind::Api(_) | NodeKind::Mw(_))
                            {
                                roots.insert(n.id.as_str().to_string());
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        let closure = self.transitive_closure(&roots);
        let nondet = self.closure_is_nondeterministic(&closure, clock_provided);

        let mut hasher = Sha256::new();
        hasher.update(b"aion-test-v1:");
        hasher.update(test_node.id.as_str().as_bytes());
        hasher.update(b":");
        hasher.update(registry_fp.as_bytes());
        hasher.update(b":");
        hasher.update(config_fp.as_bytes());
        hasher.update(b":");
        if let Some(ref rh) = self.root_init_hash {
            hasher.update(b"root_init:");
            hasher.update(rh.as_bytes());
            hasher.update(b":");
        }
        // `closure` is a BTreeSet, so iteration order is strictly deterministic.
        for id in &closure {
            hasher.update(id.as_bytes());
            hasher.update(b"=");
            if let Some(h) = self.node_hashes.get(id) {
                hasher.update(h.as_bytes());
            }
            hasher.update(b";");
        }
        // Ensure component lookup table is accounted for when unused components exist.
        let _ = &self.cmp_by_name;

        (hex_encode(&hasher.finalize()), !nondet)
    }
}

/// Content-addressed cached wrapper around `aion_checker::check_program`.
pub fn check_program_cached(
    program: &Program,
    registry: &ExtRegistry,
) -> (DiagnosticReport, CheckCacheMeta) {
    let index = ProgramGraphIndex::build(program);
    let reg_fp = registry_fingerprint(registry);
    let cache_key = sha256_hex(format!("check:{}:{}", index.program_hash, reg_fp).as_bytes());

    let (cached_report, changed_nodes) = {
        let mut state = cache_state().lock().unwrap_or_else(|e| e.into_inner());
        let changed = count_changed_nodes(&state.last_node_hashes, &index.node_hashes);
        state.last_node_hashes = index.node_hashes.clone();
        (state.check_cache.get(&cache_key).cloned(), changed)
    };

    if let Some(report) = cached_report {
        return (
            report,
            CheckCacheMeta {
                hit: true,
                program_hash: index.program_hash,
                changed_nodes,
                total_nodes: program.nodes.len(),
            },
        );
    }

    let report = check_program(program, registry);
    {
        let mut state = cache_state().lock().unwrap_or_else(|e| e.into_inner());
        state.check_cache.insert(cache_key, report.clone());
    }

    (
        report,
        CheckCacheMeta {
            hit: false,
            program_hash: index.program_hash,
            changed_nodes,
            total_nodes: program.nodes.len(),
        },
    )
}

/// Content-addressed cached wrapper around `crate::sim::run_sim`.
/// Automatically bypasses caching when the program invokes nondeterministic primitives
/// (`RAND`, `RAND_INT`, `UID`, or `NOW()` without an explicit `args["now"]`).
pub fn run_sim_cached(program: &Program, args: &Value) -> Result<(Value, bool, bool), String> {
    let index = ProgramGraphIndex::build(program);
    let clock_provided = args.get("now").is_some();
    let all_ids: BTreeSet<String> = index.node_hashes.keys().cloned().collect();
    let cacheable = !index.closure_is_nondeterministic(&all_ids, clock_provided);

    if !cacheable {
        let (mut payload, is_err) = crate::sim::run_sim(program, args)?;
        attach_cache_meta(&mut payload, json!({ "hit": false, "cacheable": false }));
        return Ok((payload, is_err, false));
    }

    let args_fp = canonical_sim_args_fingerprint(args);
    let cache_key = sha256_hex(format!("sim:{}:{}", index.program_hash, args_fp).as_bytes());

    let cached = {
        let state = cache_state().lock().unwrap_or_else(|e| e.into_inner());
        state.sim_cache.get(&cache_key).cloned()
    };

    if let Some((mut payload, is_err)) = cached {
        attach_cache_meta(&mut payload, json!({ "hit": true, "cacheable": true }));
        return Ok((payload, is_err, true));
    }

    let (payload, is_err) = crate::sim::run_sim(program, args)?;
    {
        let mut state = cache_state().lock().unwrap_or_else(|e| e.into_inner());
        state
            .sim_cache
            .insert(cache_key, (payload.clone(), is_err));
    }

    let mut out = payload;
    attach_cache_meta(&mut out, json!({ "hit": false, "cacheable": true }));
    Ok((out, is_err, false))
}

/// Incremental content-addressed `#ID` subgraph test runner.
/// Reuses cached results for every `#TEST_*` block whose transitive dependency subgraph,
/// `#EXT` registry fingerprint, and `RuntimeConfig` are unchanged, and executes only dirty tests.
pub fn run_tests_cached(
    program: &Program,
    registry: Arc<ExtRegistry>,
    config: RuntimeConfig,
) -> (Value, bool) {
    let index = ProgramGraphIndex::build(program);
    let reg_fp = registry_fingerprint(&registry);
    let cfg_fp = runtime_config_fingerprint(&config);

    let mut results: Vec<Value> = Vec::new();
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut cache_hits = 0usize;
    let mut cache_misses = 0usize;
    let mut api_router_cache: Option<Result<axum::Router, String>> = None;

    for node in &program.nodes {
        if !matches!(node.kind, NodeKind::Test(_)) {
            continue;
        }

        let (key, cacheable) = index.test_subgraph_key(program, node, &reg_fp, &cfg_fp);

        if cacheable {
            let cached = {
                let state = cache_state().lock().unwrap_or_else(|e| e.into_inner());
                state.test_cache.get(&key).cloned()
            };
            if let Some((res_json, ok)) = cached {
                cache_hits += 1;
                if ok {
                    passed += 1;
                } else {
                    failed += 1;
                }
                results.push(res_json);
                continue;
            }
        }

        if let Some((res_json, ok)) = crate::test_runner::run_single_test_node(
            program,
            node,
            &registry,
            &config,
            &mut api_router_cache,
        ) {
            cache_misses += 1;
            if ok {
                passed += 1;
            } else {
                failed += 1;
            }
            if cacheable {
                let mut state = cache_state().lock().unwrap_or_else(|e| e.into_inner());
                state.test_cache.insert(key, (res_json.clone(), ok));
            }
            results.push(res_json);
        }
    }

    let ok = failed == 0;
    let report = json!({
        "ok": ok,
        "total": passed + failed,
        "passed": passed,
        "failed": failed,
        "results": results,
        "cache": {
            "hits": cache_hits,
            "misses": cache_misses,
            "total": cache_hits + cache_misses
        }
    });
    (report, ok)
}

/// Deterministic SHA-256 fingerprint of all registered `#EXT` manifests and backends.
pub fn registry_fingerprint(registry: &ExtRegistry) -> String {
    let mut hasher = Sha256::new();
    for (id, ver, backend, _) in registry.list_modules_detailed() {
        hasher.update(id.as_bytes());
        hasher.update(b"@");
        hasher.update(ver.as_bytes());
        hasher.update(b":");
        hasher.update(backend.as_bytes());
        hasher.update(b":");
        if let Some(entry) = registry.resolve_entry(id, ver) {
            if let Ok(mjson) = serde_json::to_string(&entry.manifest) {
                hasher.update(mjson.as_bytes());
            }
        }
        hasher.update(b"\n");
    }
    hex_encode(&hasher.finalize())
}

fn runtime_config_fingerprint(config: &RuntimeConfig) -> String {
    let mut sorted_env: BTreeMap<&str, &str> = BTreeMap::new();
    for (k, v) in &config.env {
        sorted_env.insert(k.as_str(), v.as_str());
    }
    let mut hasher = Sha256::new();
    for (k, v) in sorted_env {
        hasher.update(k.as_bytes());
        hasher.update(b"=");
        hasher.update(v.as_bytes());
        hasher.update(b"\n");
    }
    hex_encode(&hasher.finalize())
}

fn canonical_sim_args_fingerprint(args: &Value) -> String {
    let mut normalized = serde_json::Map::new();
    if let Some(obj) = args.as_object() {
        let mut keys: Vec<&String> = obj.keys().collect();
        keys.sort();
        for k in keys {
            if k == "file_path" || k == "path" || k == "source" {
                continue;
            }
            if let Some(v) = obj.get(k) {
                normalized.insert(k.clone(), canonicalize_json(v));
            }
        }
    }
    let raw = serde_json::to_string(&Value::Object(normalized)).unwrap_or_default();
    sha256_hex(raw.as_bytes())
}

fn canonicalize_json(val: &Value) -> Value {
    match val {
        Value::Object(map) => {
            let mut sorted = serde_json::Map::new();
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for k in keys {
                if let Some(v) = map.get(k) {
                    sorted.insert(k.clone(), canonicalize_json(v));
                }
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize_json).collect()),
        other => other.clone(),
    }
}

fn attach_cache_meta(payload: &mut Value, meta: Value) {
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("cache".to_string(), meta);
    }
}

fn count_changed_nodes(
    prev: &BTreeMap<String, String>,
    curr: &BTreeMap<String, String>,
) -> usize {
    if prev.is_empty() {
        return curr.len();
    }
    let mut changed = 0usize;
    for (id, h) in curr {
        if prev.get(id) != Some(h) {
            changed += 1;
        }
    }
    for id in prev.keys() {
        if !curr.contains_key(id) {
            changed += 1;
        }
    }
    changed
}

fn extract_node_refs(text: &str, declared_ids: &BTreeSet<String>) -> BTreeSet<String> {
    let mut refs = BTreeSet::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b':')
            {
                i += 1;
            }
            if i > start + 1 {
                let token = &text[start..i];
                if declared_ids.contains(token) {
                    refs.insert(token.to_string());
                } else if let Some((base, _)) = token.split_once(':') {
                    // Handles `#S_x:i32` or `#API_a:#SRV0` where `:` is a type/kind separator.
                    if declared_ids.contains(base) {
                        refs.insert(base.to_string());
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    refs
}

fn match_api_nodes(program: &Program, method: HttpMethod, req_path: &str) -> Vec<String> {
    let clean_req = req_path.split('?').next().unwrap_or(req_path).trim_end_matches('/');
    let req_segs: Vec<&str> = clean_req.split('/').filter(|s| !s.is_empty()).collect();

    let mut matched = Vec::new();
    for node in &program.nodes {
        if let NodeKind::Api(api) = &node.kind {
            if api.method != method {
                continue;
            }
            let clean_api = api.path.trim_end_matches('/');
            let api_segs: Vec<&str> = clean_api.split('/').filter(|s| !s.is_empty()).collect();
            if api_segs.len() != req_segs.len() {
                continue;
            }
            let segs_match = api_segs
                .iter()
                .zip(req_segs.iter())
                .all(|(a, r)| a.starts_with(':') || a == r);
            if segs_match {
                matched.push(node.id.as_str().to_string());
            }
        }
    }
    matched
}

fn text_is_nondeterministic(code: &str, clock_provided: bool) -> bool {
    if contains_call_ident(code, "RAND")
        || contains_call_ident(code, "RAND_INT")
        || contains_call_ident(code, "UID")
    {
        return true;
    }
    if !clock_provided && contains_call_ident(code, "NOW") {
        return true;
    }
    false
}

fn contains_call_ident(code: &str, fn_name: &str) -> bool {
    let needle = format!("{fn_name}(");
    let mut start = 0usize;
    while let Some(pos) = code[start..].find(&needle) {
        let abs = start + pos;
        let preceded_by_ident = abs > 0
            && code.as_bytes()[abs - 1]
                .is_ascii_alphanumeric()
            || (abs > 0 && code.as_bytes()[abs - 1] == b'_');
        if !preceded_by_ident {
            return true;
        }
        start = abs + needle.len();
    }
    false
}

fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex_encode(&hasher.finalize())
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use aion_parser::parse_program;

    static TEST_SERIAL: Mutex<()> = Mutex::new(());

    #[test]
    fn check_program_cached_hits_and_tracks_changed_nodes() {
        let _guard = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        clear_all_caches();
        let reg = ExtRegistry::new();

        let src_v1 = r##"
#S_a:i32 = 1
#S_b:i32 = 2
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#FFFFFF]{#N_lbl}
#N_lbl:TXT[size:14, weight:600, color:#0F172A]{"{#S_a} {#S_b}"}
"##;
        let prog_v1 = parse_program(src_v1).expect("parse v1");

        let (rep1, meta1) = check_program_cached(&prog_v1, &reg);
        assert!(rep1.ok);
        assert!(!meta1.hit);

        let (rep2, meta2) = check_program_cached(&prog_v1, &reg);
        assert!(rep2.ok);
        assert!(meta2.hit);
        assert_eq!(meta2.changed_nodes, 0);

        // Modify only `#S_b` -> cache miss with exactly 1 changed node.
        let src_v2 = src_v1.replace("#S_b:i32 = 2", "#S_b:i32 = 99");
        let prog_v2 = parse_program(&src_v2).expect("parse v2");
        let (rep3, meta3) = check_program_cached(&prog_v2, &reg);
        assert!(rep3.ok);
        assert!(!meta3.hit);
        assert_eq!(meta3.changed_nodes, 1);

        // Repeating v2 hits cache.
        let (_, meta4) = check_program_cached(&prog_v2, &reg);
        assert!(meta4.hit);
    }

    #[test]
    fn run_tests_cached_only_reruns_dirty_id_subgraphs() {
        let _guard = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        clear_all_caches();
        let reg = Arc::new(ExtRegistry::new());

        let src_v1 = r##"
#S_a:i32 = 10
#S_b:i32 = 20
#SRV_m:HTTP[port:8080]
#API_users:#SRV_m.GET["/v1/users"] OUT{ok:bool} { {ok: true} -> RET }
#API_orders:#SRV_m.GET["/v1/orders"] OUT{count:i32} { {count: 5} -> RET }
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#FFFFFF]{#N_col}
#N_col:FLEX[dir:col, gap:8]{#N_btn_a, #N_btn_b}
#N_btn_a:BTN[w:120, h:40, r:8, bg:#2563EB]{#N_la} @tap->#S_a = #S_a + 1
#N_la:TXT[size:14, weight:600, color:#FFFFFF]{"A"}
#N_btn_b:BTN[w:120, h:40, r:8, bg:#2563EB]{#N_lb} @tap->#S_b = #S_b + 1
#N_lb:TXT[size:14, weight:600, color:#FFFFFF]{"B"}

#TEST_a:UI {
  tap #N_btn_a
  assert #S_a == 11
}

#TEST_b:UI {
  tap #N_btn_b
  assert #S_b == 21
}

#TEST_prop_a:PROP[cases:15, seed:42] {
  forall x:i32[min:0, max:10]
  set #S_a = x
  assert #S_a >= 0
}

#TEST_api_users:API {
  call GET "/v1/users" => status 200
}

#TEST_api_orders:API {
  call GET "/v1/orders" => status 200
}
"##;
        let prog_v1 = parse_program(src_v1).expect("parse v1");

        // Run 1: all 5 tests miss cache.
        let (r1, ok1) = run_tests_cached(&prog_v1, reg.clone(), RuntimeConfig::default());
        assert!(ok1, "v1 failed: {r1}");
        assert_eq!(r1["cache"]["hits"], json!(0));
        assert_eq!(r1["cache"]["misses"], json!(5));

        // Run 2 (unchanged): all 5 tests hit cache.
        let (r2, ok2) = run_tests_cached(&prog_v1, reg.clone(), RuntimeConfig::default());
        assert!(ok2);
        assert_eq!(r2["cache"]["hits"], json!(5));
        assert_eq!(r2["cache"]["misses"], json!(0));

        // Run 3: modify ONLY `#S_b` (and `#TEST_b` expectation) + `#API_orders` body.
        // `#TEST_a`, `#TEST_prop_a`, and `#TEST_api_users` MUST remain cache hits!
        let src_v2 = src_v1
            .replace("#S_b:i32 = 20", "#S_b:i32 = 30")
            .replace("assert #S_b == 21", "assert #S_b == 31")
            .replace("{count: 5}", "{count: 9}");
        let prog_v2 = parse_program(&src_v2).expect("parse v2");

        let (r3, ok3) = run_tests_cached(&prog_v2, reg.clone(), RuntimeConfig::default());
        assert!(ok3, "v2 failed: {r3}");
        assert_eq!(r3["cache"]["hits"], json!(3), "expected 3 unchanged subgraphs to hit: {r3}");
        assert_eq!(r3["cache"]["misses"], json!(2), "expected 2 dirty subgraphs to miss: {r3}");
    }

    #[test]
    fn run_sim_cached_hits_for_deterministic_and_bypasses_for_unseeded_now() {
        let _guard = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        clear_all_caches();
        let det_src = r##"
#S_n:i32 = 0
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#FFFFFF]{#N_btn}
#N_btn:BTN[w:120, h:40, r:8, bg:#2563EB]{#N_l} @tap->#S_n = #S_n + 1
#N_l:TXT[size:14, weight:600, color:#FFFFFF]{"Inc"}
"##;
        let det_prog = parse_program(det_src).expect("parse det");
        let args = json!({
            "steps": [{"tap": "#N_btn"}],
            "assert": {"#S_n": 1}
        });

        let (res1, err1, hit1) = run_sim_cached(&det_prog, &args).expect("sim 1");
        assert!(!err1 && !hit1);
        assert_eq!(res1["cache"]["hit"], json!(false));

        let (res2, err2, hit2) = run_sim_cached(&det_prog, &args).expect("sim 2");
        assert!(!err2 && hit2);
        assert_eq!(res2["cache"]["hit"], json!(true));

        // Nondeterministic NOW() without explicit `now` arg must bypass cache.
        let now_src = r##"
#S_ts:f64 = NOW()
#N_root:ROOT[pad:16, w:100%, h:100%, bg:#FFFFFF]{#N_l}
#N_l:TXT[size:14, weight:600, color:#0F172A]{"{#S_ts}"}
"##;
        let now_prog = parse_program(now_src).expect("parse now");
        let (_, _, hit_nondet1) = run_sim_cached(&now_prog, &json!({})).expect("nondet 1");
        let (_, _, hit_nondet2) = run_sim_cached(&now_prog, &json!({})).expect("nondet 2");
        assert!(!hit_nondet1 && !hit_nondet2);

        // With explicit `now`, it becomes deterministic and cacheable.
        let seeded_args = json!({ "now": "2026-06-15T12:00:00Z" });
        let (_, _, hit_det1) = run_sim_cached(&now_prog, &seeded_args).expect("det now 1");
        let (_, _, hit_det2) = run_sim_cached(&now_prog, &seeded_args).expect("det now 2");
        assert!(!hit_det1 && hit_det2);
    }
}
