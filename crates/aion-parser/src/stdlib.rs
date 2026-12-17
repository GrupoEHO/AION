//! Embedded standard libraries shipped inside the `aion` binary.
//! Opt-in via `#USE "aion/ui"`, `#USE "aion/math"`, `#USE "aion/validate"`, or `#USE "aion/robotics"` (zero downloads, 100% pure AION).

pub const UI_AION: &str = include_str!("../../../stdlib/ui.aion");
pub const MATH_AION: &str = include_str!("../../../stdlib/math.aion");
pub const VALIDATE_AION: &str = include_str!("../../../stdlib/validate.aion");
pub const ROBOTICS_AION: &str = include_str!("../../../stdlib/robotics.aion");

/// Resolves an embedded standard `#USE` library path to its AION source.
pub fn resolve_std_lib(path: &str) -> Option<&'static str> {
    match path.trim() {
        "aion/ui" => Some(UI_AION),
        "aion/math" => Some(MATH_AION),
        "aion/validate" => Some(VALIDATE_AION),
        "aion/robotics" => Some(ROBOTICS_AION),
        _ => None,
    }
}

/// Lists all built-in embedded `#USE` standard library paths.
pub fn std_lib_names() -> &'static [&'static str] {
    &["aion/ui", "aion/math", "aion/validate", "aion/robotics"]
}
