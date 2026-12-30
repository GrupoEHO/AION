use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use thiserror::Error;

use crate::manifest::{parse_semver, version_matches, ExtCapability, ExtManifest, ManifestError};
use crate::wasm::WasmExtPlugin;

/// Runtime value passed across the AION `#EXT` ABI boundary.
#[derive(Debug, Clone, PartialEq)]
pub enum ExtValue {
    I32(i32),
    F64(f64),
    Str(String),
    Bool(bool),
    Bytes(Vec<u8>),
    Ts(i64),
    List(Vec<ExtValue>),
    Map(BTreeMap<String, ExtValue>),
    Void,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ExtRuntimeError {
    #[error("external module `{module_id}@{version}` is not registered")]
    ModuleNotFound { module_id: String, version: String },
    #[error("external module `{module_id}` is manifest-only and has no runtime backend loaded")]
    NoRuntimeBackend { module_id: String },
    #[error("function `{fn_name}` failed in `{module_id}`: {message}")]
    InvocationFailed {
        module_id: String,
        fn_name: String,
        message: String,
    },
}

/// Rust-native plugin trait for `#EXT` modules (FFI/trait bridge).
pub trait ExtPlugin: Send + Sync {
    fn manifest(&self) -> &ExtManifest;
    fn invoke(&self, fn_name: &str, args: Vec<ExtValue>) -> Result<ExtValue, ExtRuntimeError>;
}

/// Prepared descriptor for C-ABI shared-library plugins (`.dylib` / `.so` / `.dll`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfiPluginDescriptor {
    pub symbol_prefix: String,
    pub library_path: String,
}

/// Prepared descriptor for WebAssembly Component Model / WIT plugins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmComponentDescriptor {
    pub wit_package: String,
    pub component_path: Option<String>,
}

/// Execution backend attached to an `#EXT` manifest.
#[derive(Clone)]
pub enum ExtBackend {
    /// Compile-time contract verification only (JSON manifest loaded).
    ManifestOnly,
    /// In-process Rust crate plugin via `ExtPlugin` trait.
    NativeRust(Arc<dyn ExtPlugin>),
    /// C ABI FFI dynamic plugin descriptor (ready for `libloading` integration).
    FfiCAbi(FfiPluginDescriptor),
    /// WebAssembly Component / WIT descriptor (manifest-only placeholder).
    WasmComponent(WasmComponentDescriptor),
    /// Dynamically loaded external WebAssembly plugin (`.wasm` + ABI v1 manifest).
    WasmRuntime(Arc<WasmExtPlugin>),
    /// External native platform plugin (e.g. Android CameraX/ML Kit Java/Kotlin sources + ABI v1 manifest).
    NativePlatform { root_dir: PathBuf },
}

impl ExtBackend {
    pub fn kind_name(&self) -> &'static str {
        match self {
            ExtBackend::ManifestOnly => "manifest-only",
            ExtBackend::NativeRust(_) => "builtin",
            ExtBackend::FfiCAbi(_) => "ffi-c-abi",
            ExtBackend::WasmComponent(_) => "wasm-descriptor",
            ExtBackend::WasmRuntime(_) => "wasm",
            ExtBackend::NativePlatform { .. } => "native-platform",
        }
    }

    pub fn plugin_root_dir(&self) -> Option<&Path> {
        match self {
            ExtBackend::NativePlatform { root_dir } => Some(root_dir.as_path()),
            ExtBackend::WasmRuntime(plugin) => plugin.source_path().and_then(|p| p.parent()),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub struct RegisteredExt {
    pub manifest: ExtManifest,
    pub backend: ExtBackend,
}

/// Declarative mock reply returned by `provide ext` / `provide ext_once` in `#TEST` blocks.
#[derive(Debug, Clone, PartialEq)]
pub enum MockExtReply {
    Value(ExtValue),
    Err(String),
}

/// Scoped overlay plugin wrapping an optional fallback backend with deterministic test mocks.
pub struct MockOverlayPlugin {
    manifest: ExtManifest,
    fallback: Option<ExtBackend>,
    queues: Mutex<BTreeMap<String, VecDeque<MockExtReply>>>,
    sticky: BTreeMap<String, MockExtReply>,
}

impl MockOverlayPlugin {
    pub fn new(
        manifest: ExtManifest,
        fallback: Option<ExtBackend>,
        queues: BTreeMap<String, VecDeque<MockExtReply>>,
        sticky: BTreeMap<String, MockExtReply>,
    ) -> Self {
        Self {
            manifest,
            fallback,
            queues: Mutex::new(queues),
            sticky,
        }
    }
}

impl ExtPlugin for MockOverlayPlugin {
    fn manifest(&self) -> &ExtManifest {
        &self.manifest
    }

    fn invoke(&self, fn_name: &str, args: Vec<ExtValue>) -> Result<ExtValue, ExtRuntimeError> {
        let queued = {
            let mut guard = self.queues.lock().unwrap_or_else(|e| e.into_inner());
            guard.get_mut(fn_name).and_then(|q| q.pop_front())
        };
        if let Some(reply) = queued {
            return match reply {
                MockExtReply::Value(v) => Ok(v),
                MockExtReply::Err(message) => Err(ExtRuntimeError::InvocationFailed {
                    module_id: self.manifest.id.clone(),
                    fn_name: fn_name.to_string(),
                    message,
                }),
            };
        }
        if let Some(reply) = self.sticky.get(fn_name) {
            return match reply {
                MockExtReply::Value(v) => Ok(v.clone()),
                MockExtReply::Err(message) => Err(ExtRuntimeError::InvocationFailed {
                    module_id: self.manifest.id.clone(),
                    fn_name: fn_name.to_string(),
                    message: message.clone(),
                }),
            };
        }
        match &self.fallback {
            Some(ExtBackend::NativeRust(plugin)) => plugin.invoke(fn_name, args),
            Some(ExtBackend::WasmRuntime(plugin)) => plugin.invoke(fn_name, args),
            _ => Err(ExtRuntimeError::NoRuntimeBackend {
                module_id: self.manifest.id.clone(),
            }),
        }
    }
}

/// Registry of `#EXT` ABI manifests and optional runtime plugin backends.
#[derive(Default, Clone)]
pub struct ExtRegistry {
    /// Keyed by `(module_id, exact_semver)`.
    entries: BTreeMap<(String, String), RegisteredExt>,
}

impl ExtRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_manifest(&mut self, manifest: ExtManifest) -> Result<(), ManifestError> {
        manifest.validate()?;
        let key = (manifest.id.clone(), manifest.ver.clone());
        self.entries.insert(
            key,
            RegisteredExt {
                manifest,
                backend: ExtBackend::ManifestOnly,
            },
        );
        Ok(())
    }

    pub fn register_manifest_json(&mut self, raw_json: &str) -> Result<(), ManifestError> {
        let manifest = ExtManifest::from_json_str(raw_json)?;
        self.register_manifest(manifest)
    }

    pub fn register_manifest_file(&mut self, path: &Path) -> Result<(), ManifestError> {
        let manifest = ExtManifest::from_file(path)?;
        self.register_manifest(manifest)
    }

    pub fn register_plugin(&mut self, plugin: Arc<dyn ExtPlugin>) -> Result<(), ManifestError> {
        let manifest = plugin.manifest().clone();
        manifest.validate()?;
        let key = (manifest.id.clone(), manifest.ver.clone());
        self.entries.insert(
            key,
            RegisteredExt {
                manifest,
                backend: ExtBackend::NativeRust(plugin),
            },
        );
        Ok(())
    }

    pub fn register_wasm_descriptor(
        &mut self,
        manifest: ExtManifest,
        descriptor: WasmComponentDescriptor,
    ) -> Result<(), ManifestError> {
        manifest.validate()?;
        let key = (manifest.id.clone(), manifest.ver.clone());
        self.entries.insert(
            key,
            RegisteredExt {
                manifest,
                backend: ExtBackend::WasmComponent(descriptor),
            },
        );
        Ok(())
    }

    pub fn register_wasm_plugin(&mut self, plugin: Arc<WasmExtPlugin>) -> Result<(), ManifestError> {
        let manifest = plugin.manifest().clone();
        manifest.validate()?;
        let key = (manifest.id.clone(), manifest.ver.clone());
        self.entries.insert(
            key,
            RegisteredExt {
                manifest,
                backend: ExtBackend::WasmRuntime(plugin),
            },
        );
        Ok(())
    }

    pub fn register_native_platform_plugin(
        &mut self,
        manifest: ExtManifest,
        root_dir: PathBuf,
    ) -> Result<(), ManifestError> {
        manifest.validate()?;
        let key = (manifest.id.clone(), manifest.ver.clone());
        self.entries.insert(
            key,
            RegisteredExt {
                manifest,
                backend: ExtBackend::NativePlatform { root_dir },
            },
        );
        Ok(())
    }

    /// Recursively discovers and loads external `#EXT` plugins (WASM `manifest.json` + `plugin.wasm`
    /// OR native platform `manifest.json` with `android` sources) from `dir`.
    /// Returns the number of plugins registered.
    pub fn load_wasm_dir(&mut self, dir: &Path) -> Result<usize, String> {
        if !dir.is_dir() {
            return Ok(0);
        }
        let mut loaded = 0usize;
        let mut stack = vec![dir.to_path_buf()];
        while let Some(cur) = stack.pop() {
            let manifest_path = cur.join("manifest.json");
            let wasm_path = cur.join("plugin.wasm");
            if manifest_path.is_file() && wasm_path.is_file() {
                let plugin = WasmExtPlugin::from_files(&manifest_path, &wasm_path)?;
                self.register_wasm_plugin(Arc::new(plugin))
                    .map_err(|e| format!("register wasm plugin {}: {e}", manifest_path.display()))?;
                loaded += 1;
                continue;
            }
            if manifest_path.is_file() {
                if let Ok(manifest) = ExtManifest::from_file(&manifest_path) {
                    if manifest.android.is_some()
                        || manifest.ios.is_some()
                        || manifest.web.is_some()
                        || manifest.rust.is_some()
                        || manifest.c.is_some()
                        || !manifest.widgets.is_empty()
                        || !manifest.icons.is_empty()
                    {
                        self.register_native_platform_plugin(manifest, cur.clone())
                            .map_err(|e| {
                                format!("register native plugin {}: {e}", manifest_path.display())
                            })?;
                        loaded += 1;
                        continue;
                    }
                }
            }
            if let Ok(entries) = fs::read_dir(&cur) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_dir() {
                        stack.push(p);
                    }
                }
            }
        }
        Ok(loaded)
    }

    /// Resolves the highest compatible manifest matching `module_id` and `version_req` (e.g. `1.2` -> `1.2.0`).
    pub fn resolve(&self, module_id: &str, version_req: &str) -> Option<&ExtManifest> {
        self.resolve_entry(module_id, version_req)
            .map(|e| &e.manifest)
    }

    pub fn resolve_entry(&self, module_id: &str, version_req: &str) -> Option<&RegisteredExt> {
        self.entries
            .iter()
            .filter(|((id, ver), _)| id == module_id && version_matches(version_req, ver))
            .max_by_key(|((_, ver), _)| parse_semver(ver))
            .map(|(_, entry)| entry)
    }

    pub fn invoke(
        &self,
        module_id: &str,
        version_req: &str,
        fn_name: &str,
        args: Vec<ExtValue>,
    ) -> Result<ExtValue, ExtRuntimeError> {
        let entry = self
            .resolve_entry(module_id, version_req)
            .ok_or_else(|| ExtRuntimeError::ModuleNotFound {
                module_id: module_id.to_string(),
                version: version_req.to_string(),
            })?;

        match &entry.backend {
            ExtBackend::NativeRust(plugin) => plugin.invoke(fn_name, args),
            ExtBackend::WasmRuntime(plugin) => plugin.invoke(fn_name, args),
            _ => Err(ExtRuntimeError::NoRuntimeBackend {
                module_id: module_id.to_string(),
            }),
        }
    }

    pub fn list_modules(&self) -> Vec<(&str, &str)> {
        self.entries
            .keys()
            .map(|(id, ver)| (id.as_str(), ver.as_str()))
            .collect()
    }

    /// Installs or overlays deterministic mock replies for `module_id@version_req` in this registry.
    /// Unmocked functions continue delegating to any previously registered backend.
    pub fn apply_mock_overrides(
        &mut self,
        module_id: &str,
        version_req: &str,
        queues: BTreeMap<String, VecDeque<MockExtReply>>,
        sticky: BTreeMap<String, MockExtReply>,
    ) {
        let existing = self.resolve_entry(module_id, version_req).cloned();
        let (manifest, fallback) = match existing {
            Some(entry) => (entry.manifest, Some(entry.backend)),
            None => {
                let req = version_req
                    .trim()
                    .trim_start_matches('^')
                    .trim_start_matches('~');
                let parts: Vec<&str> = req.split('.').collect();
                let ver = match parts.as_slice() {
                    [maj] => format!("{maj}.0.0"),
                    [maj, min] => format!("{maj}.{min}.0"),
                    [maj, min, pat] => format!("{maj}.{min}.{pat}"),
                    _ => "1.0.0".to_string(),
                };
                let manifest = ExtManifest {
                    abi: 1,
                    id: module_id.to_string(),
                    ver,
                    caps: Vec::new(),
                    types: BTreeMap::new(),
                    errs: Vec::new(),
                    fns: BTreeMap::new(),
                    widgets: BTreeMap::new(),
                    icons: BTreeMap::new(),
                    web: None,
                    android: None,
                    ios: None,
                    rust: None,
                    c: None,
                };
                (manifest, None)
            }
        };
        let key = (manifest.id.clone(), manifest.ver.clone());
        let overlay = Arc::new(MockOverlayPlugin::new(
            manifest.clone(),
            fallback,
            queues,
            sticky,
        ));
        self.entries.insert(
            key,
            RegisteredExt {
                manifest,
                backend: ExtBackend::NativeRust(overlay),
            },
        );
    }

    pub fn list_modules_detailed(&self) -> Vec<(&str, &str, &'static str, &[ExtCapability])> {
        self.entries
            .values()
            .map(|entry| {
                (
                    entry.manifest.id.as_str(),
                    entry.manifest.ver.as_str(),
                    entry.backend.kind_name(),
                    entry.manifest.caps.as_slice(),
                )
            })
            .collect()
    }
}
