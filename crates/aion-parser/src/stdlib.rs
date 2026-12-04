//! Embedded standard UI component libraries shipped inside the `aion` binary.
//! Opt-in via `#USE "aion/material"` (zero downloads, 100% pure AION `#CMP_*` over the 16 base primitives).

pub const MATERIAL_AION: &str = include_str!("../../../stdlib/material.aion");

/// Resolves an embedded standard `#USE` library path to its AION source.
pub fn resolve_std_lib(path: &str) -> Option<&'static str> {
    match path.trim() {
        "aion/material" => Some(MATERIAL_AION),
        _ => None,
    }
}

/// Lists all built-in embedded `#USE` standard library paths.
pub fn std_lib_names() -> &'static [&'static str] {
    &["aion/material"]
}
