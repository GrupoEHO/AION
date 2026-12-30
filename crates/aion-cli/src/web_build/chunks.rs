use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use aion_ast::{FlatNode, NodeId, NodeKind, Program};
use aion_ext::ExtRegistry;
use aion_runtime_ui::{LayoutBox, LayoutTree, SignalStore};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{collect_web_ext_plugins_inner, ProjectMeta};

pub fn has_deferred_modules(program: &Program) -> bool {
    program.nodes.iter().any(|n| {
        n.module_id.is_some() || matches!(&n.kind, NodeKind::Use(u) if u.deferred)
    })
}

pub fn sha256_prefixed(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

#[derive(Debug, Clone)]
pub struct DeferredModuleDecl {
    pub name: String,
    pub path: String,
    pub entry: Option<NodeId>,
    pub depends: Vec<String>,
}

pub fn collect_deferred_decls(program: &Program) -> BTreeMap<String, DeferredModuleDecl> {
    let mut out = BTreeMap::new();
    for node in &program.nodes {
        if let NodeKind::Use(u) = &node.kind {
            if u.deferred {
                if let Some(alias) = &u.namespace {
                    out.insert(
                        alias.clone(),
                        DeferredModuleDecl {
                            name: alias.clone(),
                            path: u.path.clone(),
                            entry: u.entry.clone(),
                            depends: u.depends.clone(),
                        },
                    );
                }
            }
        }
    }
    out
}

/// Filters a full [`LayoutTree`] to include only boxes & paint_order for `allowed_ids`.
pub fn filter_layout_tree(full: &LayoutTree, allowed_ids: &HashSet<NodeId>) -> LayoutTree {
    let boxes: BTreeMap<NodeId, LayoutBox> = full
        .boxes
        .iter()
        .filter(|(id, _)| allowed_ids.contains(*id))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let roots: Vec<NodeId> = full
        .roots
        .iter()
        .filter(|id| allowed_ids.contains(*id))
        .cloned()
        .collect();
    let paint_order: Vec<NodeId> = full
        .paint_order
        .iter()
        .filter(|id| allowed_ids.contains(*id))
        .cloned()
        .collect();
    LayoutTree {
        viewport: full.viewport,
        roots,
        boxes,
        paint_order,
    }
}

pub struct CompiledChunk {
    pub name: String,
    pub entry: Option<String>,
    pub depends: Vec<String>,
    pub payload_json: String,
    pub sha256: String,
    pub size_bytes: usize,
}

pub struct SplitBundleArtifacts {
    pub core_program: Program,
    pub core_ids: HashSet<NodeId>,
    pub chunks: BTreeMap<String, CompiledChunk>,
    pub build_hash: String,
}

/// Partitions a lowered [`Program`] into `core_program` (only `module_id.is_none()`) and
/// independent per-module [`CompiledChunk`] payloads with SHA-256 digests and a global `build_hash`.
#[allow(clippy::too_many_arguments)]
pub fn split_lowered_program(
    full_program: &Program,
    signal_store: &SignalStore,
    mobile_layout: &LayoutTree,
    desktop_layout: &LayoutTree,
    reg: &ExtRegistry,
    ext_out_dir: Option<&Path>,
    full_version: &str,
    release: bool,
) -> Result<SplitBundleArtifacts, String> {
    let decls = collect_deferred_decls(full_program);
    let mut core_nodes: Vec<FlatNode> = Vec::new();
    let mut core_ids: HashSet<NodeId> = HashSet::new();
    let mut module_nodes: BTreeMap<String, Vec<FlatNode>> = BTreeMap::new();

    for name in decls.keys() {
        module_nodes.entry(name.clone()).or_default();
    }

    for node in &full_program.nodes {
        match &node.module_id {
            None => {
                core_ids.insert(node.id.clone());
                core_nodes.push(node.clone());
            }
            Some(mod_name) => {
                module_nodes
                    .entry(mod_name.clone())
                    .or_default()
                    .push(node.clone());
            }
        }
    }

    let core_program = Program::new(core_nodes);

    // Compute a deterministic build_hash over version + all node JSONs before stamping chunks
    let mut build_hasher = Sha256::new();
    build_hasher.update(full_version.as_bytes());
    let full_nodes_bytes = serde_json::to_vec(&full_program.nodes).unwrap_or_default();
    build_hasher.update(&full_nodes_bytes);
    let build_digest = build_hasher.finalize();
    let build_hex: String = build_digest.iter().map(|b| format!("{b:02x}")).collect();
    let build_hash = format!("sha256:{build_hex}");

    let mut chunks = BTreeMap::new();
    for (mod_name, nodes) in module_nodes {
        let mod_prog = Program::new(nodes.clone());
        let mod_ids: HashSet<NodeId> = nodes.iter().map(|n| n.id.clone()).collect();

        let mut mod_signals = serde_json::Map::new();
        let mut modals: Vec<String> = Vec::new();
        for n in &nodes {
            match &n.kind {
                NodeKind::Signal(_) | NodeKind::Computed(_) => {
                    if let Some(val) = signal_store.get(&n.id) {
                        mod_signals.insert(
                            n.id.as_str().to_string(),
                            serde_json::to_value(val).unwrap_or(Value::Null),
                        );
                    }
                }
                NodeKind::Ui(ui) if ui.widget == "MODAL" => {
                    modals.push(n.id.as_str().to_string());
                }
                _ => {}
            }
        }

        let mod_icons = aion_ext::collect_program_icons(&mod_prog, reg);
        let mod_ext_plugins = collect_web_ext_plugins_inner(&mod_prog, reg, ext_out_dir)?;
        let mod_mobile_layout = filter_layout_tree(mobile_layout, &mod_ids);
        let mod_desktop_layout = filter_layout_tree(desktop_layout, &mod_ids);

        let decl = decls.get(&mod_name);
        let entry = decl
            .and_then(|d| d.entry.as_ref())
            .map(|id| id.as_str().to_string());
        let depends = decl.map(|d| d.depends.clone()).unwrap_or_default();

        let chunk_payload = json!({
            "formatVersion": 1,
            "module": mod_name,
            "buildHash": build_hash,
            "entry": entry,
            "depends": depends,
            "nodes": nodes,
            "signals": mod_signals,
            "modals": modals,
            "icons": mod_icons,
            "extPlugins": mod_ext_plugins,
            "layouts": {
                "mobile": mod_mobile_layout,
                "desktop": mod_desktop_layout,
            }
        });

        let payload_json = if release {
            serde_json::to_string(&chunk_payload).unwrap()
        } else {
            serde_json::to_string_pretty(&chunk_payload).unwrap()
        };
        let sha256 = sha256_prefixed(payload_json.as_bytes());
        let size_bytes = payload_json.len();

        chunks.insert(
            mod_name.clone(),
            CompiledChunk {
                name: mod_name,
                entry,
                depends,
                payload_json,
                sha256,
                size_bytes,
            },
        );
    }

    Ok(SplitBundleArtifacts {
        core_program,
        core_ids,
        chunks,
        build_hash,
    })
}

/// Builds the public `manifest.json` describing the core bundle, loader contract, and deferred chunks.
pub fn build_deferred_manifest(
    app_name: &str,
    full_version: &str,
    build_hash: &str,
    core_file: &str,
    core_sha256: &str,
    meta: &ProjectMeta,
    chunks: &BTreeMap<String, CompiledChunk>,
    dev_override_base_url: Option<&str>,
) -> Value {
    let mut modules_obj = serde_json::Map::new();
    for (name, chunk) in chunks {
        modules_obj.insert(
            name.clone(),
            json!({
                "entry": chunk.entry,
                "depends": chunk.depends,
                "sha256": chunk.sha256,
                "sizeBytes": chunk.size_bytes,
            }),
        );
    }

    let base_url = dev_override_base_url
        .map(str::to_string)
        .unwrap_or_else(|| meta.deferred_modules.effective_base_url());

    json!({
        "formatVersion": 1,
        "appName": app_name,
        "fullVersion": full_version,
        "buildHash": build_hash,
        "core": {
            "file": core_file,
            "sha256": core_sha256,
        },
        "loader": {
            "baseUrl": base_url,
            "headers": meta.deferred_modules.headers,
            "policies": {
                "web": meta.deferred_modules.policy_for("web"),
                "desktop": meta.deferred_modules.policy_for("desktop"),
                "mobile": meta.deferred_modules.policy_for("mobile"),
            }
        },
        "modules": modules_obj,
    })
}
