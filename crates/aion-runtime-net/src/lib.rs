pub mod bundle;
pub mod eval;
pub mod jobs;
pub mod proto;
pub mod server;

use std::collections::HashMap;
use std::sync::Arc;
use thiserror::Error;

pub use bundle::{
    read_bundle_from_path, read_self_bundle, register_bundled_wasm_exts, run_bundled_server_cli,
    write_bundled_binary, BundledBinaryInfo, BundledWasmExtInput, BundledWasmExtMeta,
    BundledWebAssetInput, BundledWebAssetMeta, DesktopBundleConfig, LoadedServerBundle,
    ServerBundleInput, ServerBundleManifest, BUNDLE_FORMAT_VERSION, BUNDLE_MAGIC, TRAILER_BYTES,
};

pub use eval::{eval_api, eval_block_entry, eval_middleware, EvalOutcome, RequestContext};
pub use jobs::{
    cron_matches_utc, list_cli_tasks, parse_duration, run_job_once, run_task_by_flag,
    spawn_job_scheduler,
};
pub use proto::{
    dynamic_msg_to_ext_value, ext_value_to_json, generate_proto3, json_to_ext_value, ProtoSchema,
};
pub use server::{
    build_router, format_request_log, resolve_server_mode, resolve_web_dir, serve, ServerMode,
    JSON_MIME, PROTOBUF_MIME,
};

/// Runtime environment/config bindings injected for `#CFG:ENV{...}` lookups.
#[derive(Debug, Clone, Default)]
pub struct RuntimeConfig {
    pub env: HashMap<String, String>,
    /// Optional in-memory static Web UI assets (used by standalone `--embed-web` server binaries).
    pub embedded_web: Option<Arc<HashMap<String, Vec<u8>>>>,
}

impl RuntimeConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_env(mut self, key: impl Into<String>, val: impl Into<String>) -> Self {
        self.env.insert(key.into(), val.into());
        self
    }

    pub fn with_embedded_web(mut self, assets: HashMap<String, Vec<u8>>) -> Self {
        self.embedded_web = Some(Arc::new(assets));
        self
    }

    pub fn get_env(&self, key: &str) -> Option<String> {
        self.env
            .get(key)
            .cloned()
            .or_else(|| std::env::var(key).ok())
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum RuntimeNetError {
    #[error("evaluation error: {0}")]
    Eval(String),
    #[error("external plugin error: {0}")]
    Ext(String),
    #[error("protobuf schema/codec error: {0}")]
    Proto(String),
    #[error("codec error: {0}")]
    Codec(String),
    #[error("I/O error: {0}")]
    Io(String),
}
