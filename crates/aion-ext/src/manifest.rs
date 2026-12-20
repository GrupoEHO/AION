use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use aion_ast::AionType;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Runtime capabilities declared by an external `#EXT` module (per `ext-abi-v1.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtCapability {
    Net,
    Env,
    FsRead,
    FsWrite,
    Crypto,
    Clock,
    Ui,
    Camera,
    Biometrics,
    Hw,
}

/// Positional function argument descriptor in an ABI manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtArg {
    /// Argument name (`n`).
    pub n: String,
    /// Argument type (`t`).
    pub t: String,
    /// Whether this trailing argument is optional (`opt`).
    #[serde(default)]
    pub opt: bool,
}

/// Execution target scope declared per function in an `#EXT` ABI manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtFnScope {
    Client,
    Server,
    Web,
    Android,
    Ios,
    Desktop,
}

/// Function signature declared in an `#EXT` ABI manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtFnSig {
    pub args: Vec<ExtArg>,
    pub ret: String,
    #[serde(rename = "async")]
    pub is_async: bool,
    #[serde(default)]
    pub errs: Vec<String>,
    /// Optional execution scope (`client`, `server`, `web`, `android`, `ios`, `desktop`).
    /// When omitted, the function is treated as permissive for backward compatibility.
    #[serde(default)]
    pub scope: Vec<ExtFnScope>,
    /// Whether this function is safe to invoke inside a `#JOB:RT` hard real-time loop
    /// (zero dynamic heap allocations, non-blocking, bounded execution time).
    #[serde(default)]
    pub rt_safe: bool,
}

impl ExtFnSig {
    /// Returns `true` when this function is safe to call from a `#JOB:RT` hard real-time loop.
    pub fn is_rt_safe(&self) -> bool {
        self.rt_safe && !self.is_async
    }

    /// Returns `true` when this function is allowed inside client UI nodes/actions.
    pub fn allows_client(&self) -> bool {
        self.scope.is_empty()
            || self.scope.iter().any(|s| {
                matches!(
                    s,
                    ExtFnScope::Client
                        | ExtFnScope::Web
                        | ExtFnScope::Android
                        | ExtFnScope::Ios
                        | ExtFnScope::Desktop
                )
            })
    }

    /// Returns `true` when this function is allowed inside server nodes (`#API`/`#MW`/`#FN`/`#JOB`/`#TASK`).
    pub fn allows_server(&self) -> bool {
        self.scope.is_empty() || self.scope.contains(&ExtFnScope::Server)
    }

    pub fn format_signature(&self, fn_name: &str) -> String {
        let params: Vec<String> = self
            .args
            .iter()
            .map(|a| {
                if a.opt {
                    format!("{}?: {}", a.n, a.t)
                } else {
                    format!("{}: {}", a.n, a.t)
                }
            })
            .collect();
        let async_prefix = if self.is_async { "async " } else { "" };
        format!("{async_prefix}{fn_name}({}) -> {}", params.join(", "), self.ret)
    }
}

/// External native UI widget descriptor declared in an `#EXT` ABI manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtWidgetSpec {
    pub args: Vec<ExtArg>,
    #[serde(default)]
    pub events: Vec<String>,
    /// Optional static payload type per event (e.g. `"scan": "@BarcodeResult"`), exposed as `item` in `@event->...`.
    #[serde(default)]
    pub event_payloads: BTreeMap<String, String>,
    #[serde(default)]
    pub desc: Option<String>,
}

/// Optional `<uses-feature>` declaration for native Android `#EXT` plugins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AndroidFeatureSpec {
    pub name: String,
    #[serde(default)]
    pub required: bool,
}

/// Native Android platform integration metadata for `#EXT` plugins (CameraX, ML Kit, Firebase, etc.).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AndroidExtSpec {
    #[serde(default)]
    pub min_sdk: Option<u32>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub features: Vec<AndroidFeatureSpec>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    /// Optional Gradle plugins to apply in the app module (e.g. `com.google.gms.google-services`).
    #[serde(default)]
    pub gradle_plugins: Vec<String>,
    /// Optional app-level config files required in the Android project (e.g. `google-services.json`).
    #[serde(default)]
    pub config_files: Vec<String>,
    /// Relative paths inside the plugin directory (e.g. `android/AionCameraView.java`).
    #[serde(default)]
    pub sources: Vec<String>,
    /// Maps widget name (declared in `widgets`) to fully-qualified Java/Kotlin class name.
    #[serde(default)]
    pub widget_classes: BTreeMap<String, String>,
    /// Maps service group/entry (e.g. `"default"` or function name) to Java/Kotlin service class.
    #[serde(default)]
    pub service_classes: BTreeMap<String, String>,
    /// Optional fully-qualified Android BroadcastReceiver classes to register in AndroidManifest.xml.
    #[serde(default)]
    pub receivers: Vec<String>,
}

/// Web client platform integration metadata for `#EXT` plugins (Firebase JS SDK, Web Worker WASM, etc.).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebExtSpec {
    /// Optional npm/ESM package dependencies (`pkg_name -> version_or_url`).
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
    /// Relative JS/ESM source paths inside the plugin directory (e.g. `web/firebase_auth.js`).
    #[serde(default)]
    pub sources: Vec<String>,
    /// Relative entrypoint module or global bridge name implementing `fns` in browser.
    #[serde(default)]
    pub entry: Option<String>,
    /// When `true`, `plugin.wasm` can also be executed client-side inside a Web Worker.
    #[serde(default)]
    pub client_wasm: bool,
}

/// Swift Package Manager dependency declaration for native iOS `#EXT` plugins.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IosPackageSpec {
    pub url: String,
    pub version: String,
    #[serde(default)]
    pub products: Vec<String>,
}

/// Native iOS platform integration metadata for `#EXT` plugins (Firebase iOS SDK, StoreKit, etc.).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IosExtSpec {
    #[serde(default)]
    pub min_ios: Option<String>,
    #[serde(default)]
    pub spm_packages: Vec<IosPackageSpec>,
    #[serde(default)]
    pub frameworks: Vec<String>,
    /// Relative `.swift` source paths inside the plugin directory (e.g. `ios/AionFirebaseAuth.swift`).
    #[serde(default)]
    pub sources: Vec<String>,
    /// Relative resource/config files (e.g. `GoogleService-Info.plist`).
    #[serde(default)]
    pub resources: Vec<String>,
    /// Optional `Info.plist` string entries (e.g. `NSFaceIDUsageDescription`).
    #[serde(default)]
    pub info_plist: BTreeMap<String, String>,
    /// Maps service group/entry (e.g. `"default"` or function name) to Swift service class.
    #[serde(default)]
    pub service_classes: BTreeMap<String, String>,
}

/// Native Rust server AOT integration metadata for `#EXT` plugins (MongoDB, SAT CFDI, Redis, etc.).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RustExtSpec {
    /// Cargo dependencies (`crate_name -> version or inline TOML table`, e.g. `"mongodb": "3.1"`).
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
    /// Relative `.rs` source paths inside the plugin directory (e.g. `rust/sat_cfdi.rs`).
    #[serde(default)]
    pub sources: Vec<String>,
    /// Optional Rust module name (defaults to sanitized package name).
    #[serde(default)]
    pub module: Option<String>,
}

/// Native C / Hard Real-Time driver metadata for `#EXT` plugins (`aion/can`, `aion/mavlink`, `aion/ros2`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CExtSpec {
    /// Relative `.c` source paths inside the plugin directory (e.g. `c/aion_ext_can.c`).
    #[serde(default)]
    pub sources: Vec<String>,
    /// Relative `.h` header paths inside the plugin directory.
    #[serde(default)]
    pub headers: Vec<String>,
    /// Optional C linker flags / libraries (e.g. `["pthread", "m"]`).
    #[serde(default)]
    pub libs: Vec<String>,
}

/// AION External Module ABI v1 Manifest (`https://aion.dev/schemas/ext-abi-v1.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtManifest {
    pub abi: u32,
    pub id: String,
    pub ver: String,
    pub caps: Vec<ExtCapability>,
    #[serde(default)]
    pub types: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default)]
    pub errs: Vec<String>,
    #[serde(default)]
    pub fns: BTreeMap<String, ExtFnSig>,
    #[serde(default)]
    pub widgets: BTreeMap<String, ExtWidgetSpec>,
    #[serde(default)]
    pub icons: BTreeMap<String, String>,
    #[serde(default)]
    pub web: Option<WebExtSpec>,
    #[serde(default)]
    pub android: Option<AndroidExtSpec>,
    #[serde(default)]
    pub ios: Option<IosExtSpec>,
    #[serde(default)]
    pub rust: Option<RustExtSpec>,
    #[serde(default)]
    pub c: Option<CExtSpec>,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ManifestError {
    #[error("failed to read manifest file: {0}")]
    Io(String),
    #[error("invalid manifest JSON: {0}")]
    Json(String),
    #[error("unsupported ABI version {0}, expected 1")]
    UnsupportedAbi(u32),
    #[error("invalid module id `{0}`, expected `org/pkg` lowercase alphanumeric with hyphens")]
    InvalidModuleId(String),
    #[error("invalid semver `{0}`, expected `MAJOR.MINOR.PATCH`")]
    InvalidVersion(String),
    #[error("invalid type `{ty}` in `{context}`: {reason}")]
    InvalidType {
        context: String,
        ty: String,
        reason: String,
    },
    #[error("unknown `@Type` reference `{type_name}` in `{context}`")]
    UnknownExtType { context: String, type_name: String },
    #[error("function `{fn_name}` declares undeclared error code `{err_code}`")]
    UndeclaredErrorCode { fn_name: String, err_code: String },
    #[error("function `{fn_name}` has required argument `{arg_name}` after optional argument")]
    RequiredAfterOptional { fn_name: String, arg_name: String },
    #[error("invalid android source path `{0}` (must be relative without `..`)")]
    InvalidAndroidSourcePath(String),
    #[error("invalid web source path `{0}` (must be relative without `..`)")]
    InvalidWebSourcePath(String),
    #[error("invalid ios source path `{0}` (must be relative without `..`)")]
    InvalidIosSourcePath(String),
    #[error("invalid rust source path `{0}` (must be relative without `..`)")]
    InvalidRustSourcePath(String),
    #[error("invalid c source path `{0}` (must be relative without `..`)")]
    InvalidCSourcePath(String),
    #[error("android widget_classes references undeclared widget `{0}`")]
    UnknownAndroidWidgetClass(String),
}

impl ExtManifest {
    pub fn from_json_str(raw: &str) -> Result<Self, ManifestError> {
        let manifest: Self =
            serde_json::from_str(raw).map_err(|e| ManifestError::Json(e.to_string()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn from_file(path: &Path) -> Result<Self, ManifestError> {
        let raw = fs::read_to_string(path).map_err(|e| ManifestError::Io(e.to_string()))?;
        Self::from_json_str(&raw)
    }

    /// Validates all structural and semantic constraints from `ext-abi-v1.json`.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.abi != 1 {
            return Err(ManifestError::UnsupportedAbi(self.abi));
        }
        if !is_valid_module_id(&self.id) {
            return Err(ManifestError::InvalidModuleId(self.id.clone()));
        }
        if parse_semver(&self.ver).is_none() {
            return Err(ManifestError::InvalidVersion(self.ver.clone()));
        }

        // Validate custom types fields.
        for (type_name, fields) in &self.types {
            for (field_name, field_ty) in fields {
                self.validate_type_ref(field_ty, &format!("types.{type_name}.{field_name}"))?;
            }
        }

        let allowed_errs: BTreeSet<&str> = self.errs.iter().map(String::as_str).collect();

        for (fn_name, sig) in &self.fns {
            let mut seen_optional = false;
            for arg in &sig.args {
                if arg.opt {
                    seen_optional = true;
                } else if seen_optional {
                    return Err(ManifestError::RequiredAfterOptional {
                        fn_name: fn_name.clone(),
                        arg_name: arg.n.clone(),
                    });
                }
                self.validate_type_ref(&arg.t, &format!("fns.{fn_name}.args.{}", arg.n))?;
            }
            self.validate_type_ref(&sig.ret, &format!("fns.{fn_name}.ret"))?;

            if !allowed_errs.is_empty() {
                for err_code in &sig.errs {
                    if !allowed_errs.contains(err_code.as_str()) {
                        return Err(ManifestError::UndeclaredErrorCode {
                            fn_name: fn_name.clone(),
                            err_code: err_code.clone(),
                        });
                    }
                }
            }
        }

        for (widget_name, wspec) in &self.widgets {
            for arg in &wspec.args {
                self.validate_type_ref(&arg.t, &format!("widgets.{widget_name}.args.{}", arg.n))?;
            }
            for (ev_name, payload_ty) in &wspec.event_payloads {
                self.validate_type_ref(
                    payload_ty,
                    &format!("widgets.{widget_name}.event_payloads.{ev_name}"),
                )?;
            }
        }

        if let Some(web) = &self.web {
            for src in &web.sources {
                if !is_safe_rel_path(src) {
                    return Err(ManifestError::InvalidWebSourcePath(src.clone()));
                }
            }
            if let Some(entry) = &web.entry {
                if !is_safe_rel_path(entry) {
                    return Err(ManifestError::InvalidWebSourcePath(entry.clone()));
                }
            }
        }

        if let Some(android) = &self.android {
            for src in &android.sources {
                if !is_safe_rel_path(src) {
                    return Err(ManifestError::InvalidAndroidSourcePath(src.clone()));
                }
            }
            for cfg in &android.config_files {
                if !is_safe_rel_path(cfg) {
                    return Err(ManifestError::InvalidAndroidSourcePath(cfg.clone()));
                }
            }
            for widget_name in android.widget_classes.keys() {
                if !self.widgets.contains_key(widget_name) {
                    return Err(ManifestError::UnknownAndroidWidgetClass(
                        widget_name.clone(),
                    ));
                }
            }
        }

        if let Some(ios) = &self.ios {
            for src in &ios.sources {
                if !is_safe_rel_path(src) {
                    return Err(ManifestError::InvalidIosSourcePath(src.clone()));
                }
            }
            for res in &ios.resources {
                if !is_safe_rel_path(res) {
                    return Err(ManifestError::InvalidIosSourcePath(res.clone()));
                }
            }
        }

        if let Some(rust) = &self.rust {
            for src in &rust.sources {
                if !is_safe_rel_path(src) {
                    return Err(ManifestError::InvalidRustSourcePath(src.clone()));
                }
            }
        }

        if let Some(c) = &self.c {
            for src in &c.sources {
                if !is_safe_rel_path(src) {
                    return Err(ManifestError::InvalidCSourcePath(src.clone()));
                }
            }
            for hdr in &c.headers {
                if !is_safe_rel_path(hdr) {
                    return Err(ManifestError::InvalidCSourcePath(hdr.clone()));
                }
            }
        }

        Ok(())
    }

    fn validate_type_ref(&self, raw_ty: &str, context: &str) -> Result<(), ManifestError> {
        let parsed = AionType::parse(raw_ty).map_err(|reason| ManifestError::InvalidType {
            context: context.to_string(),
            ty: raw_ty.to_string(),
            reason,
        })?;
        self.check_ext_types_exist(&parsed, context)
    }

    fn check_ext_types_exist(&self, ty: &AionType, context: &str) -> Result<(), ManifestError> {
        match ty {
            AionType::ExtType { name, .. } => {
                if !self.types.contains_key(name) {
                    return Err(ManifestError::UnknownExtType {
                        context: context.to_string(),
                        type_name: name.clone(),
                    });
                }
                Ok(())
            }
            AionType::List(inner) => self.check_ext_types_exist(inner, context),
            AionType::Map(k, v) => {
                self.check_ext_types_exist(k, context)?;
                self.check_ext_types_exist(v, context)
            }
            _ => Ok(()),
        }
    }
}

pub(crate) fn is_safe_rel_path(path: &str) -> bool {
    !path.is_empty() && !path.starts_with('/') && !path.contains("..") && !path.contains('\\')
}

pub(crate) fn is_valid_module_id(id: &str) -> bool {
    let Some((org, pkg)) = id.split_once('/') else {
        return false;
    };
    !org.is_empty()
        && !pkg.is_empty()
        && org
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && pkg
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

pub(crate) fn parse_semver(ver: &str) -> Option<(u64, u64, u64)> {
    let mut parts = ver.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub(crate) fn version_matches(version_req: &str, candidate_ver: &str) -> bool {
    let Some((cmaj, cmin, cpat)) = parse_semver(candidate_ver) else {
        return false;
    };
    let req = version_req.trim().trim_start_matches('^').trim_start_matches('~');
    let parts: Vec<&str> = req.split('.').collect();
    match parts.as_slice() {
        [maj] => maj.parse::<u64>().ok() == Some(cmaj),
        [maj, min] => {
            maj.parse::<u64>().ok() == Some(cmaj) && min.parse::<u64>().ok() == Some(cmin)
        }
        [maj, min, pat] => {
            maj.parse::<u64>().ok() == Some(cmaj)
                && min.parse::<u64>().ok() == Some(cmin)
                && pat.parse::<u64>().ok() == Some(cpat)
        }
        _ => false,
    }
}
