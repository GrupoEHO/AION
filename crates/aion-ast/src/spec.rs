<<<<<<< HEAD
use serde_json::{json, Value};

/// Metadata for one of the 16 frozen base UI primitives in `aion-ui`.
#[derive(Debug, Clone, Copy)]
pub struct BaseWidgetSpec {
    pub name: &'static str,
    pub category: &'static str,
    pub positional_keys: &'static [&'static str],
    pub extra_keys: &'static [&'static str],
    pub canonical_syntax: &'static str,
    pub legacy_syntax: &'static str,
    pub description: &'static str,
}

/// Static schema for one `CANVAS` drawing command (`{op: "..."}`).
#[derive(Debug, Clone, Copy)]
pub struct CanvasOpSpec {
    pub op: &'static str,
    pub required_fields: &'static [&'static str],
    pub optional_fields: &'static [&'static str],
}

/// Metadata for a built-in `aion/std` function.
#[derive(Debug, Clone, Copy)]
pub struct StdFnSpec {
    pub name: &'static str,
    pub min_args: usize,
    pub max_args: usize,
    pub signature: &'static str,
    pub ret: &'static str,
}

/// The exact 16 frozen base UI primitives of `aion-ui` (see `ARCHITECTURE.md` & `DESIGN_GUIDELINES.md`).
pub const BASE_UI_WIDGETS: &[BaseWidgetSpec] = &[
    BaseWidgetSpec {
        name: "ROOT",
        category: "structure",
        positional_keys: &["pad_x", "pad_y", "w", "h", "bg"],
        extra_keys: &["pad"],
        canonical_syntax: "ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_main}",
        legacy_syntax: "ROOT[pad_x, pad_y, 100%, 100%, #BG_HEX]{#N1}",
        description: "Top-level root container (supports @init and @tick lifecycle events).",
    },
    BaseWidgetSpec {
        name: "FLEX",
        category: "structure",
        positional_keys: &["dir", "justify", "align", "gap", "scroll"],
        extra_keys: &[
            "pad",
            "pad_x",
            "pad_y",
            "bg",
            "r",
            "border",
            "shadow",
            "w",
            "h",
            "w_mobile",
            "w_desktop",
            "dir_mobile",
            "dir_desktop",
            "wrap",
            "max_w",
            "grow",
        ],
        canonical_syntax: "FLEX[dir:col, justify:start, align:center, gap:12, pad:16, bg:#FFFFFF, r:12]{#N_a, #N_b}",
        legacy_syntax: "FLEX[v|h, c|s|e|sb|sa, c|s|e|st, gap, scroll?]{#N2,#N3}",
        description: "Flexbox layout container with optional card styling (dir:col|row, justify:start|center|end|space_between|space_around, align:start|center|end|stretch, pad, bg, r, border, shadow, w, h, w_mobile, w_desktop, dir_mobile, dir_desktop, wrap, max_w, grow, scroll).",
    },
    BaseWidgetSpec {
        name: "LIST",
        category: "structure",
        positional_keys: &["dir", "gap", "bind", "noscroll"],
        extra_keys: &["w", "h", "grow", "scroll"],
        canonical_syntax: "LIST[dir:col, gap:8, bind:#S_items]{#N_row}",
        legacy_syntax: "LIST[v|h, gap, #S_list?, noscroll?]{#N_row}",
        description: "Scrollable list container; repeats #N_row per element when bound to list<T> exposing item and index.",
    },
    BaseWidgetSpec {
        name: "ROUTER",
        category: "structure",
        positional_keys: &["initial"],
        extra_keys: &[],
        canonical_syntax: "ROUTER[initial:#N_screen1]{#N_screen1,#N_screen2}",
        legacy_syntax: "ROUTER[#N_initial_screen]{#N_screen1,#N_screen2}",
        description: "Multi-screen router container switched via @tap->NAV(#N_screen).",
    },
    BaseWidgetSpec {
        name: "MODAL",
        category: "structure",
        positional_keys: &["open"],
        extra_keys: &[],
        canonical_syntax: "MODAL[open:#S_open]{#N_dialog}",
        legacy_syntax: "MODAL[#S_open]{#N_dialog}",
        description: "Full-screen modal overlay visible while #S_open (bool) is true.",
    },
    BaseWidgetSpec {
        name: "NAV",
        category: "structure",
        positional_keys: &["w", "h", "bg"],
        extra_keys: &["pad", "pad_x", "pad_y"],
        canonical_syntax: "NAV[w:100%, h:56, bg:#0F172A]{#N_tab1,#N_tab2}",
        legacy_syntax: "NAV[100%, 56, #BG_HEX]{#N_tab1,#N_tab2}",
        description: "Horizontal navigation bar.",
    },
    BaseWidgetSpec {
        name: "BTN",
        category: "input",
        positional_keys: &["w", "h", "r", "bg"],
        extra_keys: &["border", "shadow", "grow", "max_w", "w_mobile", "w_desktop"],
        canonical_syntax: "BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->...",
        legacy_syntax: "BTN[width, height, radius, #BG_HEX]{#N_lbl} @tap->...",
        description: "Interactive button.",
    },
    BaseWidgetSpec {
        name: "INP",
        category: "input",
        positional_keys: &["w", "h", "r", "bg", "bind"],
        extra_keys: &[
            "type",
            "multiline",
            "color",
            "placeholder_color",
            "border",
            "grow",
            "max_w",
            "w_mobile",
            "w_desktop",
        ],
        canonical_syntax: "INP[w:240, h:44, r:8, bg:#FFFFFF, bind:#S_text]{\"Placeholder\"}",
        legacy_syntax: "INP[width, height, radius, #BG_HEX, #S_bound]{\"Placeholder\"}",
        description: "Text/number/password/multiline input bound to a signal.",
    },
    BaseWidgetSpec {
        name: "SEL",
        category: "input",
        positional_keys: &["w", "h", "r", "bg", "bind"],
        extra_keys: &[
            "color",
            "border",
            "grow",
            "max_w",
            "w_mobile",
            "w_desktop",
            "options",
            "value_field",
            "label_field",
            "searchable",
            "placeholder",
        ],
        canonical_syntax: "SEL[w:240, h:44, r:8, bg:#FFFFFF, bind:#S_val, options:#S_items?, value_field:\"id\"?, label_field:\"name\"?, searchable:true?]{\"MXN|Peso\", \"USD|Dolar\"}",
        legacy_syntax: "SEL[width, height, radius, #BG_HEX, #S_bound]{\"val|label\", ...}",
        description: "Native dropdown or searchable combobox (searchable:true) supporting static options or dynamic list<T> signals (options:#S_list, value_field, label_field).",
    },
    BaseWidgetSpec {
        name: "SW",
        category: "input",
        positional_keys: &["w", "h", "off", "on", "bind"],
        extra_keys: &[],
        canonical_syntax: "SW[w:52, h:30, off:#CBD5E1, on:#2563EB, bind:#S_enabled] @change->...",
        legacy_syntax: "SW[width, height, #OFF_HEX, #ON_HEX, #S_bool] @change->...",
        description: "Native boolean toggle switch.",
    },
    BaseWidgetSpec {
        name: "TXT",
        category: "display",
        positional_keys: &["size", "weight", "color"],
        extra_keys: &["wrap", "ellipsis", "w", "max_w", "w_mobile", "w_desktop"],
        canonical_syntax: "TXT[size:18, weight:600, color:#0F172A]{\"Value: {#S_val}\"}",
        legacy_syntax: "TXT[font_size, weight, #COLOR_HEX]{\"Text {#S_val}\"}",
        description: "Reactive text label supporting {#S_id}, {#C_id}, and {item.field} interpolation.",
    },
    BaseWidgetSpec {
        name: "IMG",
        category: "display",
        positional_keys: &["w", "h", "r", "fit"],
        extra_keys: &["grow", "max_w", "w_mobile", "w_desktop"],
        canonical_syntax: "IMG[w:120, h:120, r:12, fit:cover]{\"https://...\"}",
        legacy_syntax: "IMG[width, height, radius, cover|contain]{\"https://...\"}",
        description: "Image widget with rounded corners and fit mode (cover|contain).",
    },
    BaseWidgetSpec {
        name: "ICON",
        category: "display",
        positional_keys: &["size", "color"],
        extra_keys: &[],
        canonical_syntax: "ICON[size:22, color:#38BDF8]{\"home\"}",
        legacy_syntax: "ICON[size, #COLOR_HEX]{\"home\" | \"pack:name\"}",
        description: "Vector icon from aion/std catalog or #EXT icon pack.",
    },
    BaseWidgetSpec {
        name: "PROG",
        category: "display",
        positional_keys: &["w", "h", "r", "track", "fill", "bind"],
        extra_keys: &["grow", "max_w", "w_mobile", "w_desktop"],
        canonical_syntax: "PROG[w:240, h:10, r:5, track:#E2E8F0, fill:#2563EB, bind:#C_pct]",
        legacy_syntax: "PROG[width, height, radius, #TRACK_HEX, #FILL_HEX, #S_pct]",
        description: "Linear progress bar (0..100).",
    },
    BaseWidgetSpec {
        name: "RING",
        category: "display",
        positional_keys: &["size", "thickness", "track", "fill", "bind"],
        extra_keys: &[],
        canonical_syntax: "RING[size:160, thickness:14, track:#E2E8F0, fill:#2563EB, bind:#C_pct]",
        legacy_syntax: "RING[size, thickness, #TRACK_HEX, #FILL_HEX, #S_pct]",
        description: "Circular progress ring (0..100).",
    },
    BaseWidgetSpec {
        name: "CANVAS",
        category: "display",
        positional_keys: &["w", "h", "bg", "bind"],
        extra_keys: &["grow", "max_w", "w_mobile", "w_desktop"],
        canonical_syntax: "CANVAS[w:350, h:360, bg:#0F172A, bind:#S_cmds] @tap->... @drag->...",
        legacy_syntax: "CANVAS[width, height, #BG_HEX, #S_cmds] @tap->... @drag->...",
        description: "Hardware-accelerated vector and pixel canvas with statically checked drawing ops.",
    },
];

/// Valid `CANVAS` drawing operations and their statically verified fields.
pub const CANVAS_OPS: &[CanvasOpSpec] = &[
    CanvasOpSpec {
        op: "rect",
        required_fields: &["op", "x", "y", "w", "h"],
        optional_fields: &["r", "fill", "stroke", "sw"],
    },
    CanvasOpSpec {
        op: "circle",
        required_fields: &["op", "cx", "cy", "r"],
        optional_fields: &["fill", "stroke", "sw"],
    },
    CanvasOpSpec {
        op: "arc",
        required_fields: &["op", "cx", "cy", "r", "start", "sweep"],
        optional_fields: &["fill", "stroke", "sw"],
    },
    CanvasOpSpec {
        op: "line",
        required_fields: &["op", "x1", "y1", "x2", "y2"],
        optional_fields: &["stroke", "sw"],
    },
    CanvasOpSpec {
        op: "path",
        required_fields: &["op", "pts"],
        optional_fields: &["closed", "fill", "stroke", "sw"],
    },
    CanvasOpSpec {
        op: "text",
        required_fields: &["op", "x", "y", "text"],
        optional_fields: &["size", "color", "weight"],
    },
    CanvasOpSpec {
        op: "pixel",
        required_fields: &["op", "x", "y", "color"],
        optional_fields: &["size"],
    },
    CanvasOpSpec {
        op: "pixels",
        required_fields: &["op", "pts"],
        optional_fields: &["size", "color"],
    },
];

/// Built-in `aion/std` functions verified by `aion-checker`.
pub const STD_FUNCTIONS: &[StdFnSpec] = &[
    StdFnSpec {
        name: "UID",
        min_args: 0,
        max_args: 0,
        signature: "UID() -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "NOW",
        min_args: 0,
        max_args: 0,
        signature: "NOW() -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "FMT_TIME",
        min_args: 1,
        max_args: 1,
        signature: "FMT_TIME(secs: i32|f64) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "FMT_MONEY",
        min_args: 1,
        max_args: 2,
        signature: "FMT_MONEY(amount: f64, sym?: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "FMT_DATE",
        min_args: 1,
        max_args: 2,
        signature: "FMT_DATE(iso_or_ts: str|f64|i32|ts, fmt?: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "CLIPBOARD",
        min_args: 1,
        max_args: 1,
        signature: "CLIPBOARD(text: str) -> void",
        ret: "void",
    },
    StdFnSpec {
        name: "SUM",
        min_args: 1,
        max_args: 2,
        signature: "SUM(#S_list, field?: str) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "SUM_WHERE",
        min_args: 4,
        max_args: 4,
        signature: "SUM_WHERE(#S_list, sum_field: str, where_field: str, match_val: any) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "COUNT",
        min_args: 1,
        max_args: 1,
        signature: "COUNT(#S_list) -> i32",
        ret: "i32",
    },
    StdFnSpec {
        name: "COUNT_WHERE",
        min_args: 3,
        max_args: 3,
        signature: "COUNT_WHERE(#S_list, where_field: str, match_val: any) -> i32",
        ret: "i32",
    },
    StdFnSpec {
        name: "ROUND",
        min_args: 1,
        max_args: 2,
        signature: "ROUND(num: f64, decimals?: i32) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "MIN",
        min_args: 2,
        max_args: 2,
        signature: "MIN(a: i32|f64, b: i32|f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "MAX",
        min_args: 2,
        max_args: 2,
        signature: "MAX(a: i32|f64, b: i32|f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "CLAMP",
        min_args: 3,
        max_args: 3,
        signature: "CLAMP(val: i32|f64, min: i32|f64, max: i32|f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "MAP_GET",
        min_args: 2,
        max_args: 3,
        signature: "MAP_GET(map: map<str,any>, key: str, default?: any) -> any",
        ret: "any",
    },
    StdFnSpec {
        name: "FILTER",
        min_args: 3,
        max_args: 3,
        signature: "FILTER(#S_list, where_field: str, match_val: any) -> list<T>",
        ret: "list<T>",
    },
    StdFnSpec {
        name: "FILTER_CONTAINS",
        min_args: 3,
        max_args: 3,
        signature: "FILTER_CONTAINS(#S_list, field: str, query: str) -> list<T>",
        ret: "list<T>",
    },
    StdFnSpec {
        name: "SORT_BY",
        min_args: 2,
        max_args: 3,
        signature: "SORT_BY(#S_list, field: str, dir?: str) -> list<T>",
        ret: "list<T>",
    },
    StdFnSpec {
        name: "ABS",
        min_args: 1,
        max_args: 1,
        signature: "ABS(n: i32|f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "FLOOR",
        min_args: 1,
        max_args: 1,
        signature: "FLOOR(n: i32|f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "CEIL",
        min_args: 1,
        max_args: 1,
        signature: "CEIL(n: i32|f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "TO_INT",
        min_args: 1,
        max_args: 1,
        signature: "TO_INT(val: any) -> i32",
        ret: "i32",
    },
    StdFnSpec {
        name: "TO_FLOAT",
        min_args: 1,
        max_args: 1,
        signature: "TO_FLOAT(val: any) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "TO_STR",
        min_args: 1,
        max_args: 1,
        signature: "TO_STR(val: any) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "TRIM",
        min_args: 1,
        max_args: 1,
        signature: "TRIM(s: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "LOWER",
        min_args: 1,
        max_args: 1,
        signature: "LOWER(s: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "UPPER",
        min_args: 1,
        max_args: 1,
        signature: "UPPER(s: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "REPLACE",
        min_args: 3,
        max_args: 3,
        signature: "REPLACE(s: str, from: str, to: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "SPLIT",
        min_args: 2,
        max_args: 2,
        signature: "SPLIT(s: str, sep: str) -> list<str>",
        ret: "list<str>",
    },
    StdFnSpec {
        name: "JOIN",
        min_args: 2,
        max_args: 2,
        signature: "JOIN(items: list<any>, sep: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "CONTAINS",
        min_args: 2,
        max_args: 2,
        signature: "CONTAINS(haystack: str|list<T>|map<K,V>, needle: any) -> bool",
        ret: "bool",
    },
    StdFnSpec {
        name: "LEN",
        min_args: 1,
        max_args: 1,
        signature: "LEN(val: str|list<T>|map<K,V>|bytes) -> i32",
        ret: "i32",
    },
    StdFnSpec {
        name: "LIST_PUSH",
        min_args: 2,
        max_args: 2,
        signature: "LIST_PUSH(list: list<T>, item: T) -> list<T>",
        ret: "list<T>",
    },
    StdFnSpec {
        name: "JSON_PARSE",
        min_args: 1,
        max_args: 1,
        signature: "JSON_PARSE(raw: str) -> any",
        ret: "any",
    },
    StdFnSpec {
        name: "JSON_STRINGIFY",
        min_args: 1,
        max_args: 1,
        signature: "JSON_STRINGIFY(val: any) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "REGEX_MATCH",
        min_args: 2,
        max_args: 2,
        signature: "REGEX_MATCH(text: str, pattern: str) -> bool",
        ret: "bool",
    },
    StdFnSpec {
        name: "REGEX_REPLACE",
        min_args: 3,
        max_args: 3,
        signature: "REGEX_REPLACE(text: str, pattern: str, replacement: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "REGEX_FIND",
        min_args: 2,
        max_args: 2,
        signature: "REGEX_FIND(text: str, pattern: str) -> list<str>",
        ret: "list<str>",
    },
    StdFnSpec {
        name: "SLEEP",
        min_args: 1,
        max_args: 1,
        signature: "SLEEP(ms: i32) -> void",
        ret: "void",
    },
    StdFnSpec {
        name: "LOG",
        min_args: 1,
        max_args: 2,
        signature: "LOG(msg: any, level?: str) -> void",
        ret: "void",
    },
];

/// Resolves widget aliases (`SELECT` -> `SEL`, `SWITCH` -> `SW`) to the canonical base widget name.
pub fn canonical_widget_name(name: &str) -> Option<&'static str> {
    let normalized = match name {
        "SELECT" => "SEL",
        "SWITCH" => "SW",
        other => other,
    };
    BASE_UI_WIDGETS
        .iter()
        .find(|w| w.name == normalized)
        .map(|w| w.name)
}

/// Returns `true` if `name` is one of the 16 frozen base UI primitives (or an accepted alias).
pub fn is_base_widget(name: &str) -> bool {
    canonical_widget_name(name).is_some()
}

/// Looks up the [`BaseWidgetSpec`] for a widget name (resolving aliases).
pub fn base_widget_spec(name: &str) -> Option<&'static BaseWidgetSpec> {
    let canonical = canonical_widget_name(name)?;
    BASE_UI_WIDGETS.iter().find(|w| w.name == canonical)
}

/// Looks up the [`CanvasOpSpec`] for a `CANVAS` command `op` string.
pub fn canvas_op_spec(op: &str) -> Option<&'static CanvasOpSpec> {
    CANVAS_OPS.iter().find(|c| c.op == op)
}

/// Looks up a [`StdFnSpec`] by function name.
pub fn std_fn_spec(name: &str) -> Option<&'static StdFnSpec> {
    STD_FUNCTIONS.iter().find(|f| f.name == name)
}

/// Metadata for a built-in `aion/ui` standard UI component (`#USE "aion/ui"`).
#[derive(Debug, Clone, Copy)]
pub struct StdUiComponentSpec {
    pub name: &'static str,
    pub category: &'static str,
    pub signature: &'static str,
    pub accepts_slot: bool,
    pub description: &'static str,
}

/// Official v1 catalog of `#USE "aion/ui"` (17 pure-AION `#CMP_*` components).
pub const STD_UI_COMPONENTS: &[StdUiComponentSpec] = &[
    StdUiComponentSpec {
        name: "UiBtn",
        category: "buttons",
        signature: "UiBtn[label:str, bg:#2563EB, color:#FFFFFF, w:180, h:44, r:10]",
        accepts_slot: false,
        description: "Filled primary button.",
    },
    StdUiComponentSpec {
        name: "UiBtnTonal",
        category: "buttons",
        signature: "UiBtnTonal[label:str, bg:#DBEAFE, color:#1D4ED8, w:180, h:44, r:10]",
        accepts_slot: false,
        description: "Tonal secondary button.",
    },
    StdUiComponentSpec {
        name: "UiBtnOutlined",
        category: "buttons",
        signature: "UiBtnOutlined[label:str, bg:#FFFFFF, color:#2563EB, border:#2563EB, w:180, h:44, r:10]",
        accepts_slot: false,
        description: "Outlined button with border.",
    },
    StdUiComponentSpec {
        name: "UiIconBtn",
        category: "buttons",
        signature: "UiIconBtn[icon:str, label:str, bg:#2563EB, color:#FFFFFF, w:180, h:44, r:10]",
        accepts_slot: false,
        description: "Filled button with leading icon and label.",
    },
    StdUiComponentSpec {
        name: "UiFab",
        category: "buttons",
        signature: "UiFab[icon:\"add\", bg:#2563EB, color:#FFFFFF, size:56]",
        accepts_slot: false,
        description: "Circular Floating Action Button with shadow.",
    },
    StdUiComponentSpec {
        name: "UiTextField",
        category: "inputs",
        signature: "UiTextField[label:str, placeholder:\"\", bind:#S_val, w:100%, h:44, bg:#FFFFFF, border:#CBD5E1]",
        accepts_slot: false,
        description: "Labeled text input forwarding @change to inner INP.",
    },
    StdUiComponentSpec {
        name: "UiDropdown",
        category: "inputs",
        signature: "UiDropdown[label:str, bind:#S_val, w:100%, h:44, bg:#FFFFFF, border:#CBD5E1]{\"val|Label\", ...}",
        accepts_slot: true,
        description: "Labeled native dropdown forwarding options via #SLOT and @change to inner SEL.",
    },
    StdUiComponentSpec {
        name: "UiSearchSelect",
        category: "inputs",
        signature: "UiSearchSelect[label:str, bind:#S_val, options:#S_list, value_field:\"id\", label_field:\"name\", placeholder:\"Buscar...\", w:100%, h:44, bg:#FFFFFF, border:#CBD5E1]",
        accepts_slot: false,
        description: "Labeled searchable combobox bound to a dynamic list<T> signal (handles hundreds or thousands of options natively across Web, Android, and iOS).",
    },
    StdUiComponentSpec {
        name: "UiSwitchTile",
        category: "inputs",
        signature: "UiSwitchTile[title:str, subtitle:\"\", bind:#S_bool, off:#CBD5E1, on:#2563EB, bg:#FFFFFF]",
        accepts_slot: false,
        description: "Settings row with title, subtitle, and toggle switch forwarding @change.",
    },
    StdUiComponentSpec {
        name: "UiChip",
        category: "chips",
        signature: "UiChip[label:str, bg:#E2E8F0, color:#0F172A, w:112, h:32, r:16]",
        accepts_slot: false,
        description: "Interactive pill chip supporting @tap.",
    },
    StdUiComponentSpec {
        name: "UiIconChip",
        category: "chips",
        signature: "UiIconChip[icon:str, label:str, bg:#DBEAFE, color:#1D4ED8, w:136, h:32, r:16]",
        accepts_slot: false,
        description: "Interactive pill chip with leading icon.",
    },
    StdUiComponentSpec {
        name: "UiBadge",
        category: "chips",
        signature: "UiBadge[label:str, bg:#DCFCE7, color:#166534, w:84, h:26, r:13]",
        accepts_slot: false,
        description: "Non-interactive status pill badge.",
    },
    StdUiComponentSpec {
        name: "UiAppBar",
        category: "surfaces",
        signature: "UiAppBar[title:str, bg:#0F172A, color:#FFFFFF, h:56]{#N_action?}",
        accepts_slot: true,
        description: "Top navigation bar with title and optional #SLOT action nodes.",
    },
    StdUiComponentSpec {
        name: "UiCard",
        category: "surfaces",
        signature: "UiCard[title:\"\", bg:#FFFFFF, border:#E2E8F0, pad:16, r:12, gap:12, justify:start, align:stretch, h:280]{#N_child1, #N_child2}",
        accepts_slot: true,
        description: "Bordered elevated card container with optional title, padding/alignment props, and #SLOT children.",
    },
    StdUiComponentSpec {
        name: "UiStatCard",
        category: "surfaces",
        signature: "UiStatCard[label:str, value:str, accent:#2563EB, bg:#FFFFFF, border:#E2E8F0, w:160, h:84]",
        accepts_slot: false,
        description: "Compact KPI metric card.",
    },
    StdUiComponentSpec {
        name: "UiListTile",
        category: "surfaces",
        signature: "UiListTile[icon:\"chevron_right\", title:str, subtitle:\"\", bg:#FFFFFF, border:#E2E8F0, icon_color:#2563EB, w:100%, h:64]",
        accepts_slot: false,
        description: "Interactive list row with title, subtitle, and trailing icon.",
    },
    StdUiComponentSpec {
        name: "UiDialog",
        category: "surfaces",
        signature: "UiDialog[open:#S_open, title:str, bg:#FFFFFF, justify:start, align:stretch, w:340, h:220]{#N_body...}",
        accepts_slot: true,
        description: "Modal dialog overlay with elevated card surface, title, alignment props, and #SLOT content.",
    },
    StdUiComponentSpec {
        name: "UiSpacer",
        category: "layout",
        signature: "UiSpacer[w:8, h:8]",
        accepts_slot: false,
        description: "Fixed-size empty spacer block for extra separation between sections.",
    },
    StdUiComponentSpec {
        name: "UiPage",
        category: "layout",
        signature: "UiPage[max_w:960, pad:16, gap:16, bg:#F8FAFC, align:stretch]{#N_content...}",
        accepts_slot: true,
        description: "Fluid responsive page container (w:100%, max_w:960, scroll:true) that adapts cleanly from mobile to wide desktop.",
    },
    StdUiComponentSpec {
        name: "UiResponsiveRow",
        category: "layout",
        signature: "UiResponsiveRow[gap:12, justify:space_between, align:stretch]{#N_a, #N_b}",
        accepts_slot: true,
        description: "Responsive flex container that stacks vertically on mobile (dir_mobile:col) and arranges horizontally on desktop (dir_desktop:row).",
    },
];

/// Builds the single-source-of-truth specification JSON served by MCP `aion_spec`.
pub fn build_spec_json(version: &str) -> Value {
    let mut widgets_map = serde_json::Map::new();
    for w in BASE_UI_WIDGETS {
        widgets_map.insert(
            w.name.to_string(),
            json!({
                "category": w.category,
                "canonical": w.canonical_syntax,
                "legacy": w.legacy_syntax,
                "props": w.positional_keys,
                "extra_props": w.extra_keys,
                "description": w.description,
            }),
        );
    }

    let mut canvas_ops_map = serde_json::Map::new();
    for c in CANVAS_OPS {
        canvas_ops_map.insert(
            c.op.to_string(),
            json!({
                "required": c.required_fields,
                "optional": c.optional_fields,
            }),
        );
    }

    let std_fns: Vec<&str> = STD_FUNCTIONS.iter().map(|f| f.signature).collect();
    let base_names: Vec<&str> = BASE_UI_WIDGETS.iter().map(|w| w.name).collect();
    let ui_components: Vec<Value> = STD_UI_COMPONENTS
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "category": c.category,
                "signature": c.signature,
                "accepts_slot": c.accepts_slot,
                "description": c.description
            })
        })
        .collect();

    json!({
        "ok": true,
        "language": "AION",
        "version": version,
        "design_guidelines": "DESIGN_GUIDELINES.md",
        "base_widget_count": BASE_UI_WIDGETS.len(),
        "base_widgets": base_names,
        "types": ["i32", "f64", "str", "bool", "bytes", "ts", "list<T>", "map<K,V>", "void", "any", "#M<id>", "@ExtType"],
        "nodes": {
            "#CFG": "#CFG:ENV{VAR1, VAR2}",
            "#EXT": "#EXT:alias = \"org/pkg@ver\"",
            "#USE": "#USE \"aion/ui\" | #USE \"libs/components.aion\"",
            "#SRV": "#SRV0:HTTP[port:8080, proto:on, mode:debug] (mode: debug | prod; overridable via AION_MODE=prod or --prod)",
            "#MW": "#MW0:PIPE(ctx) { let tok = ctx.hdr(\"Authorization\") ... -> NEXT }",
            "#M": "#M_Item:Item{id:str, title:str, amount:f64}",
            "#API": "#API_list:#SRV0.GET[\"/v1/items\", #MW0] OUT{list<#M_Item>} { ... -> RET }",
            "#FN": "#FN_transform(raw:map<str,any>, rate:f64) -> #M_Item { ... -> RET }",
            "#JOB": "#JOB_sync:CRON[schedule:\"30 12 */2 * *\", overlap:skip, cancels:#JOB_inv] { ... } | #JOB_inv:EVERY[interval:\"12h\", overlap:cancel_prev] { ... }",
            "#TASK": "#TASK_manual:CLI[flag:\"--manual-sync\", desc:\"Run sync\"] { ... }",
            "#S": "#S_items:list<#M_Item> = [] @persist | #S_token:str = \"\" @sensitive (persistence is opt-in via @persist; @sensitive blocks @persist and masks values in debug inspectors)",
            "#C": "#C_pct:f64 = #S_left * 100 / #S_total (read-only reactive computed signal)",
            "#ACT": "#ACT_reset { #S_running=false; #S_left=#S_total } (named reusable action invoked via RUN(#ACT_reset))",
            "#CMP": "#CMP_Card(title:str, bg:str = #FFFFFF) { #N_box:FLEX[dir:v,pad:12,bg:bg,r:8]{#N_t,#SLOT} ... } (parameterized flat component with optional defaults & #SLOT, instantiated as #N_c1:Card[title:\"A\"]{#N_body})",
            "#N": "#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_main}"
        },
        "ctx_methods": [
            "ctx.hdr(name) -> str",
            "ctx.get(key) -> any",
            "ctx.set(key, val) -> void",
            "ctx.param(name) -> str",
            "ctx.query(name) -> str",
            "ctx.raw_body() -> bytes",
            "ctx.raw_body_str() -> str",
            "ctx.is_cancelled() -> bool"
        ],
        "backend_control_flow": [
            "let x = expr | let mut x = expr",
            "x = expr (only on `let mut` locals)",
            "if <bool_expr> { ... } else { ... }",
            "for item in <list_expr> { ... } | for item, idx in <list_expr> { ... }",
            "break | continue (inside `for` loops)",
            "!bool_expr (unary boolean negation)"
        ],
        "widgets": widgets_map,
        "std_ui_libs": {
            "aion/ui": {
                "use": "#USE \"aion/ui\"",
                "component_count": STD_UI_COMPONENTS.len(),
                "components": ui_components
            }
        },
        "canvas_ops": canvas_ops_map,
        "std_fns": std_fns,
        "events": [
            "@tap",
            "@drag",
            "@change",
            "@init",
            "@tick (1000ms) / @tick<ms> (e.g. @tick500)",
            "@loading",
            "@err",
            "optional boolean guard: @event if <bool_expr> -> <action>",
            "atomic action block: @event if <bool_expr> -> { action1; action2; ... }"
        ],
        "ui_actions": [
            "CALL(#API_id, { ... })=>#S_out=res.field (requires @err on same node)",
            "#S_id = <expr>",
            "RUN(#ACT_id)",
            "TOAST(msg)",
            "NAV(#N_screen)",
            "PUSH(#S_list, value)",
            "SETAT(#S_list, index, value)",
            "REMOVE(#S_list, index)",
            "UPDATE_WHERE(#S_list, \"field\", match_val, { field: val, ... })",
            "REMOVE_WHERE(#S_list, \"field\", match_val)",
            "BEEP()",
            "NOTIFY(title, body)"
        ],
        "mcp_tools": [
            "aion_create",
            "aion_check (accepts file_path or source)",
            "aion_patch (supports UPSERT/SET_PROP/APPEND_EVENT/DEL in AION syntax + AST PatchOp, accepts file_path or source)",
            "aion_inspect_ext",
            "aion_layout_tree (accepts file_path or source)",
            "aion_query (summary, refs, subtree, orphans)",
            "aion_sim (headless deterministic state/event simulator with assertions)",
            "aion_spec",
            "aion_build_web",
            "aion_build_android",
            "aion_build_ios",
            "aion_build_windows"
        ],
        "diagnostics": {
            "W_POSITIONAL_UI_ARGS": "Deprecated positional UI arguments on base primitives; includes deterministic UPSERT suggested_patch in canonical key:value form.",
            "E_MISSING_ERR_HANDLER": "UI node invokes CALL(#API...) without @err handler; includes APPEND_EVENT suggested_patch.",
            "E_UI_OVERFLOW": "Child exceeds non-scrollable parent in mobile (390x844) or desktop (1440x900) Taffy layout; includes SET_PROP suggested_patch when vertical.",
            "E_READONLY_SIGNAL": "Attempted mutation or mutable widget binding on read-only #C_<id> computed signal.",
            "E_UNKNOWN_UI_PROP": "Unknown named property on a base UI primitive.",
            "E_TYPE_MISMATCH": "Static type mismatch (including strict bool enforcement on if, MODAL, SW, visible).",
            "E_CIRCULAR_REF": "Cycle detected in UI tree or #C/#ACT graph."
        },
        "rules": [
            "Flat graph only (zero nesting). Always use semantic IDs (#N_home, #S_budget, #C_pct, #ACT_reset, #M_Expense, #API_save) — never opaque indices (#N0, #S0).",
            "Always use canonical key:value UI props (e.g. FLEX[dir:col, justify:start, align:center, gap:12, pad:16, bg:#FFFFFF, r:12]); legacy positional tuples emit W_POSITIONAL_UI_ARGS.",
            "UI base set is frozen at 16 primitives (ROOT, FLEX, LIST, ROUTER, MODAL, NAV, BTN, INP, SEL, SW, TXT, IMG, ICON, PROG, RING, CANVAS). Compose complex widgets via #CMP/#USE or native #EXT widgets.",
            "Use #C_<id> for derived values instead of manually syncing signals across handlers, and #ACT_<id> + RUN(...) for shared mutations.",
            "Strict booleans: MODAL, SW, `visible`, and `if` guards require `bool` expressions (never `0`/`1`).",
            "Never spin up multiple #SRV servers for multiple screens; use one #SRV0 + ROUTER + @tap->NAV(#N_screen).",
            "Every #N node with CALL(#API...) MUST declare an @err handler.",
            "UI must fit mobile (390x844) and desktop (1440x900) without E_UI_OVERFLOW.",
            "Call aion_inspect_ext before using any #EXT method."
        ]
    })
}
=======
use serde_json::{json, Value};

/// Metadata for one of the 16 frozen base UI primitives in `aion-ui`.
#[derive(Debug, Clone, Copy)]
pub struct BaseWidgetSpec {
    pub name: &'static str,
    pub category: &'static str,
    pub positional_keys: &'static [&'static str],
    pub extra_keys: &'static [&'static str],
    pub canonical_syntax: &'static str,
    pub legacy_syntax: &'static str,
    pub description: &'static str,
}

/// Static schema for one `CANVAS` drawing command (`{op: "..."}`).
#[derive(Debug, Clone, Copy)]
pub struct CanvasOpSpec {
    pub op: &'static str,
    pub required_fields: &'static [&'static str],
    pub optional_fields: &'static [&'static str],
}

/// Metadata for a built-in `aion/std` function.
#[derive(Debug, Clone, Copy)]
pub struct StdFnSpec {
    pub name: &'static str,
    pub min_args: usize,
    pub max_args: usize,
    pub signature: &'static str,
    pub ret: &'static str,
}

/// The exact 16 frozen base UI primitives of `aion-ui` (see `ARCHITECTURE.md` & `DESIGN_GUIDELINES.md`).
pub const BASE_UI_WIDGETS: &[BaseWidgetSpec] = &[
    BaseWidgetSpec {
        name: "ROOT",
        category: "structure",
        positional_keys: &["pad_x", "pad_y", "w", "h", "bg"],
        extra_keys: &["pad"],
        canonical_syntax: "ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_main}",
        legacy_syntax: "ROOT[pad_x, pad_y, 100%, 100%, #BG_HEX]{#N1}",
        description: "Top-level root container (supports @init and @tick lifecycle events).",
    },
    BaseWidgetSpec {
        name: "FLEX",
        category: "structure",
        positional_keys: &["dir", "justify", "align", "gap", "scroll"],
        extra_keys: &[
            "pad",
            "pad_x",
            "pad_y",
            "bg",
            "r",
            "border",
            "shadow",
            "w",
            "h",
            "w_mobile",
            "w_desktop",
            "dir_mobile",
            "dir_desktop",
            "wrap",
            "max_w",
            "grow",
        ],
        canonical_syntax: "FLEX[dir:col, justify:start, align:center, gap:12, pad:16, bg:#FFFFFF, r:12]{#N_a, #N_b}",
        legacy_syntax: "FLEX[v|h, c|s|e|sb|sa, c|s|e|st, gap, scroll?]{#N2,#N3}",
        description: "Flexbox layout container with optional card styling (dir:col|row, justify:start|center|end|space_between|space_around, align:start|center|end|stretch, pad, bg, r, border, shadow, w, h, w_mobile, w_desktop, dir_mobile, dir_desktop, wrap, max_w, grow, scroll).",
    },
    BaseWidgetSpec {
        name: "LIST",
        category: "structure",
        positional_keys: &["dir", "gap", "bind", "noscroll"],
        extra_keys: &["w", "h", "grow", "scroll"],
        canonical_syntax: "LIST[dir:col, gap:8, bind:#S_items]{#N_row}",
        legacy_syntax: "LIST[v|h, gap, #S_list?, noscroll?]{#N_row}",
        description: "Scrollable list container; repeats #N_row per element when bound to list<T> exposing item and index.",
    },
    BaseWidgetSpec {
        name: "ROUTER",
        category: "structure",
        positional_keys: &["initial"],
        extra_keys: &[],
        canonical_syntax: "ROUTER[initial:#N_screen1]{#N_screen1,#N_screen2}",
        legacy_syntax: "ROUTER[#N_initial_screen]{#N_screen1,#N_screen2}",
        description: "Multi-screen router container switched via @tap->NAV(#N_screen).",
    },
    BaseWidgetSpec {
        name: "MODAL",
        category: "structure",
        positional_keys: &["open"],
        extra_keys: &[],
        canonical_syntax: "MODAL[open:#S_open]{#N_dialog}",
        legacy_syntax: "MODAL[#S_open]{#N_dialog}",
        description: "Full-screen modal overlay visible while #S_open (bool) is true.",
    },
    BaseWidgetSpec {
        name: "NAV",
        category: "structure",
        positional_keys: &["w", "h", "bg"],
        extra_keys: &["pad", "pad_x", "pad_y"],
        canonical_syntax: "NAV[w:100%, h:56, bg:#0F172A]{#N_tab1,#N_tab2}",
        legacy_syntax: "NAV[100%, 56, #BG_HEX]{#N_tab1,#N_tab2}",
        description: "Horizontal navigation bar.",
    },
    BaseWidgetSpec {
        name: "BTN",
        category: "input",
        positional_keys: &["w", "h", "r", "bg"],
        extra_keys: &["border", "shadow", "grow", "max_w", "w_mobile", "w_desktop"],
        canonical_syntax: "BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->...",
        legacy_syntax: "BTN[width, height, radius, #BG_HEX]{#N_lbl} @tap->...",
        description: "Interactive button.",
    },
    BaseWidgetSpec {
        name: "INP",
        category: "input",
        positional_keys: &["w", "h", "r", "bg", "bind"],
        extra_keys: &[
            "type",
            "multiline",
            "color",
            "placeholder_color",
            "border",
            "grow",
            "max_w",
            "w_mobile",
            "w_desktop",
        ],
        canonical_syntax: "INP[w:240, h:44, r:8, bg:#FFFFFF, bind:#S_text]{\"Placeholder\"}",
        legacy_syntax: "INP[width, height, radius, #BG_HEX, #S_bound]{\"Placeholder\"}",
        description: "Text/number/password/multiline input bound to a signal.",
    },
    BaseWidgetSpec {
        name: "SEL",
        category: "input",
        positional_keys: &["w", "h", "r", "bg", "bind"],
        extra_keys: &["color", "border", "grow", "max_w", "w_mobile", "w_desktop"],
        canonical_syntax: "SEL[w:240, h:44, r:8, bg:#FFFFFF, bind:#S_val]{\"MXN|Peso\", \"USD|Dolar\"}",
        legacy_syntax: "SEL[width, height, radius, #BG_HEX, #S_bound]{\"val|label\", ...}",
        description: "Native dropdown selector writing selected value into bound signal.",
    },
    BaseWidgetSpec {
        name: "SW",
        category: "input",
        positional_keys: &["w", "h", "off", "on", "bind"],
        extra_keys: &[],
        canonical_syntax: "SW[w:52, h:30, off:#CBD5E1, on:#2563EB, bind:#S_enabled] @change->...",
        legacy_syntax: "SW[width, height, #OFF_HEX, #ON_HEX, #S_bool] @change->...",
        description: "Native boolean toggle switch.",
    },
    BaseWidgetSpec {
        name: "TXT",
        category: "display",
        positional_keys: &["size", "weight", "color"],
        extra_keys: &["wrap", "ellipsis", "w", "max_w", "w_mobile", "w_desktop"],
        canonical_syntax: "TXT[size:18, weight:600, color:#0F172A]{\"Value: {#S_val}\"}",
        legacy_syntax: "TXT[font_size, weight, #COLOR_HEX]{\"Text {#S_val}\"}",
        description: "Reactive text label supporting {#S_id}, {#C_id}, and {item.field} interpolation.",
    },
    BaseWidgetSpec {
        name: "IMG",
        category: "display",
        positional_keys: &["w", "h", "r", "fit"],
        extra_keys: &["grow", "max_w", "w_mobile", "w_desktop"],
        canonical_syntax: "IMG[w:120, h:120, r:12, fit:cover]{\"https://...\"}",
        legacy_syntax: "IMG[width, height, radius, cover|contain]{\"https://...\"}",
        description: "Image widget with rounded corners and fit mode (cover|contain).",
    },
    BaseWidgetSpec {
        name: "ICON",
        category: "display",
        positional_keys: &["size", "color"],
        extra_keys: &[],
        canonical_syntax: "ICON[size:22, color:#38BDF8]{\"home\"}",
        legacy_syntax: "ICON[size, #COLOR_HEX]{\"home\" | \"pack:name\"}",
        description: "Vector icon from aion/std catalog or #EXT icon pack.",
    },
    BaseWidgetSpec {
        name: "PROG",
        category: "display",
        positional_keys: &["w", "h", "r", "track", "fill", "bind"],
        extra_keys: &["grow", "max_w", "w_mobile", "w_desktop"],
        canonical_syntax: "PROG[w:240, h:10, r:5, track:#E2E8F0, fill:#2563EB, bind:#C_pct]",
        legacy_syntax: "PROG[width, height, radius, #TRACK_HEX, #FILL_HEX, #S_pct]",
        description: "Linear progress bar (0..100).",
    },
    BaseWidgetSpec {
        name: "RING",
        category: "display",
        positional_keys: &["size", "thickness", "track", "fill", "bind"],
        extra_keys: &[],
        canonical_syntax: "RING[size:160, thickness:14, track:#E2E8F0, fill:#2563EB, bind:#C_pct]",
        legacy_syntax: "RING[size, thickness, #TRACK_HEX, #FILL_HEX, #S_pct]",
        description: "Circular progress ring (0..100).",
    },
    BaseWidgetSpec {
        name: "CANVAS",
        category: "display",
        positional_keys: &["w", "h", "bg", "bind"],
        extra_keys: &["grow", "max_w", "w_mobile", "w_desktop"],
        canonical_syntax: "CANVAS[w:350, h:360, bg:#0F172A, bind:#S_cmds] @tap->... @drag->...",
        legacy_syntax: "CANVAS[width, height, #BG_HEX, #S_cmds] @tap->... @drag->...",
        description: "Hardware-accelerated vector and pixel canvas with statically checked drawing ops.",
    },
];

/// Valid `CANVAS` drawing operations and their statically verified fields.
pub const CANVAS_OPS: &[CanvasOpSpec] = &[
    CanvasOpSpec {
        op: "rect",
        required_fields: &["op", "x", "y", "w", "h"],
        optional_fields: &["r", "fill", "stroke", "sw"],
    },
    CanvasOpSpec {
        op: "circle",
        required_fields: &["op", "cx", "cy", "r"],
        optional_fields: &["fill", "stroke", "sw"],
    },
    CanvasOpSpec {
        op: "arc",
        required_fields: &["op", "cx", "cy", "r", "start", "sweep"],
        optional_fields: &["fill", "stroke", "sw"],
    },
    CanvasOpSpec {
        op: "line",
        required_fields: &["op", "x1", "y1", "x2", "y2"],
        optional_fields: &["stroke", "sw"],
    },
    CanvasOpSpec {
        op: "path",
        required_fields: &["op", "pts"],
        optional_fields: &["closed", "fill", "stroke", "sw"],
    },
    CanvasOpSpec {
        op: "text",
        required_fields: &["op", "x", "y", "text"],
        optional_fields: &["size", "color", "weight"],
    },
    CanvasOpSpec {
        op: "pixel",
        required_fields: &["op", "x", "y", "color"],
        optional_fields: &["size"],
    },
    CanvasOpSpec {
        op: "pixels",
        required_fields: &["op", "pts"],
        optional_fields: &["size", "color"],
    },
];

/// Built-in `aion/std` functions verified by `aion-checker`.
pub const STD_FUNCTIONS: &[StdFnSpec] = &[
    StdFnSpec {
        name: "UID",
        min_args: 0,
        max_args: 0,
        signature: "UID() -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "NOW",
        min_args: 0,
        max_args: 0,
        signature: "NOW() -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "FMT_TIME",
        min_args: 1,
        max_args: 1,
        signature: "FMT_TIME(secs: i32|f64) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "FMT_MONEY",
        min_args: 1,
        max_args: 2,
        signature: "FMT_MONEY(amount: f64, sym?: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "FMT_DATE",
        min_args: 1,
        max_args: 2,
        signature: "FMT_DATE(iso_or_ts: str|f64|i32|ts, fmt?: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "CLIPBOARD",
        min_args: 1,
        max_args: 1,
        signature: "CLIPBOARD(text: str) -> void",
        ret: "void",
    },
    StdFnSpec {
        name: "SUM",
        min_args: 1,
        max_args: 2,
        signature: "SUM(#S_list, field?: str) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "SUM_WHERE",
        min_args: 4,
        max_args: 4,
        signature: "SUM_WHERE(#S_list, sum_field: str, where_field: str, match_val: any) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "COUNT",
        min_args: 1,
        max_args: 1,
        signature: "COUNT(#S_list) -> i32",
        ret: "i32",
    },
    StdFnSpec {
        name: "COUNT_WHERE",
        min_args: 3,
        max_args: 3,
        signature: "COUNT_WHERE(#S_list, where_field: str, match_val: any) -> i32",
        ret: "i32",
    },
    StdFnSpec {
        name: "ROUND",
        min_args: 1,
        max_args: 2,
        signature: "ROUND(num: f64, decimals?: i32) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "MIN",
        min_args: 2,
        max_args: 2,
        signature: "MIN(a: i32|f64, b: i32|f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "MAX",
        min_args: 2,
        max_args: 2,
        signature: "MAX(a: i32|f64, b: i32|f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "CLAMP",
        min_args: 3,
        max_args: 3,
        signature: "CLAMP(val: i32|f64, min: i32|f64, max: i32|f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "MAP_GET",
        min_args: 2,
        max_args: 3,
        signature: "MAP_GET(map: map<str,any>, key: str, default?: any) -> any",
        ret: "any",
    },
    StdFnSpec {
        name: "FILTER",
        min_args: 3,
        max_args: 3,
        signature: "FILTER(#S_list, where_field: str, match_val: any) -> list<T>",
        ret: "list<T>",
    },
    StdFnSpec {
        name: "FILTER_CONTAINS",
        min_args: 3,
        max_args: 3,
        signature: "FILTER_CONTAINS(#S_list, field: str, query: str) -> list<T>",
        ret: "list<T>",
    },
    StdFnSpec {
        name: "SORT_BY",
        min_args: 2,
        max_args: 3,
        signature: "SORT_BY(#S_list, field: str, dir?: str) -> list<T>",
        ret: "list<T>",
    },
    StdFnSpec {
        name: "ABS",
        min_args: 1,
        max_args: 1,
        signature: "ABS(n: i32|f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "FLOOR",
        min_args: 1,
        max_args: 1,
        signature: "FLOOR(n: i32|f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "CEIL",
        min_args: 1,
        max_args: 1,
        signature: "CEIL(n: i32|f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "TO_INT",
        min_args: 1,
        max_args: 1,
        signature: "TO_INT(val: any) -> i32",
        ret: "i32",
    },
    StdFnSpec {
        name: "TO_FLOAT",
        min_args: 1,
        max_args: 1,
        signature: "TO_FLOAT(val: any) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "TO_STR",
        min_args: 1,
        max_args: 1,
        signature: "TO_STR(val: any) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "TRIM",
        min_args: 1,
        max_args: 1,
        signature: "TRIM(s: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "LOWER",
        min_args: 1,
        max_args: 1,
        signature: "LOWER(s: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "UPPER",
        min_args: 1,
        max_args: 1,
        signature: "UPPER(s: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "REPLACE",
        min_args: 3,
        max_args: 3,
        signature: "REPLACE(s: str, from: str, to: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "SPLIT",
        min_args: 2,
        max_args: 2,
        signature: "SPLIT(s: str, sep: str) -> list<str>",
        ret: "list<str>",
    },
    StdFnSpec {
        name: "JOIN",
        min_args: 2,
        max_args: 2,
        signature: "JOIN(items: list<any>, sep: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "CONTAINS",
        min_args: 2,
        max_args: 2,
        signature: "CONTAINS(haystack: str|list<T>|map<K,V>, needle: any) -> bool",
        ret: "bool",
    },
    StdFnSpec {
        name: "LEN",
        min_args: 1,
        max_args: 1,
        signature: "LEN(val: str|list<T>|map<K,V>|bytes) -> i32",
        ret: "i32",
    },
    StdFnSpec {
        name: "LIST_PUSH",
        min_args: 2,
        max_args: 2,
        signature: "LIST_PUSH(list: list<T>, item: T) -> list<T>",
        ret: "list<T>",
    },
    StdFnSpec {
        name: "JSON_PARSE",
        min_args: 1,
        max_args: 1,
        signature: "JSON_PARSE(raw: str) -> any",
        ret: "any",
    },
    StdFnSpec {
        name: "JSON_STRINGIFY",
        min_args: 1,
        max_args: 1,
        signature: "JSON_STRINGIFY(val: any) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "REGEX_MATCH",
        min_args: 2,
        max_args: 2,
        signature: "REGEX_MATCH(text: str, pattern: str) -> bool",
        ret: "bool",
    },
    StdFnSpec {
        name: "REGEX_REPLACE",
        min_args: 3,
        max_args: 3,
        signature: "REGEX_REPLACE(text: str, pattern: str, replacement: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "REGEX_FIND",
        min_args: 2,
        max_args: 2,
        signature: "REGEX_FIND(text: str, pattern: str) -> list<str>",
        ret: "list<str>",
    },
    StdFnSpec {
        name: "SLEEP",
        min_args: 1,
        max_args: 1,
        signature: "SLEEP(ms: i32) -> void",
        ret: "void",
    },
    StdFnSpec {
        name: "LOG",
        min_args: 1,
        max_args: 2,
        signature: "LOG(msg: any, level?: str) -> void",
        ret: "void",
    },
];

/// Resolves widget aliases (`SELECT` -> `SEL`, `SWITCH` -> `SW`) to the canonical base widget name.
pub fn canonical_widget_name(name: &str) -> Option<&'static str> {
    let normalized = match name {
        "SELECT" => "SEL",
        "SWITCH" => "SW",
        other => other,
    };
    BASE_UI_WIDGETS
        .iter()
        .find(|w| w.name == normalized)
        .map(|w| w.name)
}

/// Returns `true` if `name` is one of the 16 frozen base UI primitives (or an accepted alias).
pub fn is_base_widget(name: &str) -> bool {
    canonical_widget_name(name).is_some()
}

/// Looks up the [`BaseWidgetSpec`] for a widget name (resolving aliases).
pub fn base_widget_spec(name: &str) -> Option<&'static BaseWidgetSpec> {
    let canonical = canonical_widget_name(name)?;
    BASE_UI_WIDGETS.iter().find(|w| w.name == canonical)
}

/// Looks up the [`CanvasOpSpec`] for a `CANVAS` command `op` string.
pub fn canvas_op_spec(op: &str) -> Option<&'static CanvasOpSpec> {
    CANVAS_OPS.iter().find(|c| c.op == op)
}

/// Looks up a [`StdFnSpec`] by function name.
pub fn std_fn_spec(name: &str) -> Option<&'static StdFnSpec> {
    STD_FUNCTIONS.iter().find(|f| f.name == name)
}

/// Metadata for a built-in `aion/ui` standard UI component (`#USE "aion/ui"`).
#[derive(Debug, Clone, Copy)]
pub struct StdUiComponentSpec {
    pub name: &'static str,
    pub category: &'static str,
    pub signature: &'static str,
    pub accepts_slot: bool,
    pub description: &'static str,
}

/// Official v1 catalog of `#USE "aion/ui"` (17 pure-AION `#CMP_*` components).
pub const STD_UI_COMPONENTS: &[StdUiComponentSpec] = &[
    StdUiComponentSpec {
        name: "UiBtn",
        category: "buttons",
        signature: "UiBtn[label:str, bg:#2563EB, color:#FFFFFF, w:180, h:44, r:10]",
        accepts_slot: false,
        description: "Filled primary button.",
    },
    StdUiComponentSpec {
        name: "UiBtnTonal",
        category: "buttons",
        signature: "UiBtnTonal[label:str, bg:#DBEAFE, color:#1D4ED8, w:180, h:44, r:10]",
        accepts_slot: false,
        description: "Tonal secondary button.",
    },
    StdUiComponentSpec {
        name: "UiBtnOutlined",
        category: "buttons",
        signature: "UiBtnOutlined[label:str, bg:#FFFFFF, color:#2563EB, border:#2563EB, w:180, h:44, r:10]",
        accepts_slot: false,
        description: "Outlined button with border.",
    },
    StdUiComponentSpec {
        name: "UiIconBtn",
        category: "buttons",
        signature: "UiIconBtn[icon:str, label:str, bg:#2563EB, color:#FFFFFF, w:180, h:44, r:10]",
        accepts_slot: false,
        description: "Filled button with leading icon and label.",
    },
    StdUiComponentSpec {
        name: "UiFab",
        category: "buttons",
        signature: "UiFab[icon:\"add\", bg:#2563EB, color:#FFFFFF, size:56]",
        accepts_slot: false,
        description: "Circular Floating Action Button with shadow.",
    },
    StdUiComponentSpec {
        name: "UiTextField",
        category: "inputs",
        signature: "UiTextField[label:str, placeholder:\"\", bind:#S_val, w:100%, h:44, bg:#FFFFFF, border:#CBD5E1]",
        accepts_slot: false,
        description: "Labeled text input forwarding @change to inner INP.",
    },
    StdUiComponentSpec {
        name: "UiDropdown",
        category: "inputs",
        signature: "UiDropdown[label:str, bind:#S_val, w:100%, h:44, bg:#FFFFFF, border:#CBD5E1]{\"val|Label\", ...}",
        accepts_slot: true,
        description: "Labeled native dropdown forwarding options via #SLOT and @change to inner SEL.",
    },
    StdUiComponentSpec {
        name: "UiSwitchTile",
        category: "inputs",
        signature: "UiSwitchTile[title:str, subtitle:\"\", bind:#S_bool, off:#CBD5E1, on:#2563EB, bg:#FFFFFF]",
        accepts_slot: false,
        description: "Settings row with title, subtitle, and toggle switch forwarding @change.",
    },
    StdUiComponentSpec {
        name: "UiChip",
        category: "chips",
        signature: "UiChip[label:str, bg:#E2E8F0, color:#0F172A, w:112, h:32, r:16]",
        accepts_slot: false,
        description: "Interactive pill chip supporting @tap.",
    },
    StdUiComponentSpec {
        name: "UiIconChip",
        category: "chips",
        signature: "UiIconChip[icon:str, label:str, bg:#DBEAFE, color:#1D4ED8, w:136, h:32, r:16]",
        accepts_slot: false,
        description: "Interactive pill chip with leading icon.",
    },
    StdUiComponentSpec {
        name: "UiBadge",
        category: "chips",
        signature: "UiBadge[label:str, bg:#DCFCE7, color:#166534, w:84, h:26, r:13]",
        accepts_slot: false,
        description: "Non-interactive status pill badge.",
    },
    StdUiComponentSpec {
        name: "UiAppBar",
        category: "surfaces",
        signature: "UiAppBar[title:str, bg:#0F172A, color:#FFFFFF, h:56]{#N_action?}",
        accepts_slot: true,
        description: "Top navigation bar with title and optional #SLOT action nodes.",
    },
    StdUiComponentSpec {
        name: "UiCard",
        category: "surfaces",
        signature: "UiCard[title:\"\", bg:#FFFFFF, border:#E2E8F0, pad:16, r:12, gap:12, justify:start, align:stretch, h:280]{#N_child1, #N_child2}",
        accepts_slot: true,
        description: "Bordered elevated card container with optional title, padding/alignment props, and #SLOT children.",
    },
    StdUiComponentSpec {
        name: "UiStatCard",
        category: "surfaces",
        signature: "UiStatCard[label:str, value:str, accent:#2563EB, bg:#FFFFFF, border:#E2E8F0, w:160, h:84]",
        accepts_slot: false,
        description: "Compact KPI metric card.",
    },
    StdUiComponentSpec {
        name: "UiListTile",
        category: "surfaces",
        signature: "UiListTile[icon:\"chevron_right\", title:str, subtitle:\"\", bg:#FFFFFF, border:#E2E8F0, icon_color:#2563EB, w:100%, h:64]",
        accepts_slot: false,
        description: "Interactive list row with title, subtitle, and trailing icon.",
    },
    StdUiComponentSpec {
        name: "UiDialog",
        category: "surfaces",
        signature: "UiDialog[open:#S_open, title:str, bg:#FFFFFF, justify:start, align:stretch, w:340, h:220]{#N_body...}",
        accepts_slot: true,
        description: "Modal dialog overlay with elevated card surface, title, alignment props, and #SLOT content.",
    },
    StdUiComponentSpec {
        name: "UiSpacer",
        category: "layout",
        signature: "UiSpacer[w:8, h:8]",
        accepts_slot: false,
        description: "Fixed-size empty spacer block for extra separation between sections.",
    },
    StdUiComponentSpec {
        name: "UiPage",
        category: "layout",
        signature: "UiPage[max_w:960, pad:16, gap:16, bg:#F8FAFC, align:stretch]{#N_content...}",
        accepts_slot: true,
        description: "Fluid responsive page container (w:100%, max_w:960, scroll:true) that adapts cleanly from mobile to wide desktop.",
    },
    StdUiComponentSpec {
        name: "UiResponsiveRow",
        category: "layout",
        signature: "UiResponsiveRow[gap:12, justify:space_between, align:stretch]{#N_a, #N_b}",
        accepts_slot: true,
        description: "Responsive flex container that stacks vertically on mobile (dir_mobile:col) and arranges horizontally on desktop (dir_desktop:row).",
    },
];

/// Builds the single-source-of-truth specification JSON served by MCP `aion_spec`.
pub fn build_spec_json(version: &str) -> Value {
    let mut widgets_map = serde_json::Map::new();
    for w in BASE_UI_WIDGETS {
        widgets_map.insert(
            w.name.to_string(),
            json!({
                "category": w.category,
                "canonical": w.canonical_syntax,
                "legacy": w.legacy_syntax,
                "props": w.positional_keys,
                "extra_props": w.extra_keys,
                "description": w.description,
            }),
        );
    }

    let mut canvas_ops_map = serde_json::Map::new();
    for c in CANVAS_OPS {
        canvas_ops_map.insert(
            c.op.to_string(),
            json!({
                "required": c.required_fields,
                "optional": c.optional_fields,
            }),
        );
    }

    let std_fns: Vec<&str> = STD_FUNCTIONS.iter().map(|f| f.signature).collect();
    let base_names: Vec<&str> = BASE_UI_WIDGETS.iter().map(|w| w.name).collect();
    let ui_components: Vec<Value> = STD_UI_COMPONENTS
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "category": c.category,
                "signature": c.signature,
                "accepts_slot": c.accepts_slot,
                "description": c.description
            })
        })
        .collect();

    json!({
        "ok": true,
        "language": "AION",
        "version": version,
        "design_guidelines": "DESIGN_GUIDELINES.md",
        "base_widget_count": BASE_UI_WIDGETS.len(),
        "base_widgets": base_names,
        "types": ["i32", "f64", "str", "bool", "bytes", "ts", "list<T>", "map<K,V>", "void", "any", "#M<id>", "@ExtType"],
        "nodes": {
            "#CFG": "#CFG:ENV{VAR1, VAR2}",
            "#EXT": "#EXT:alias = \"org/pkg@ver\"",
            "#USE": "#USE \"aion/ui\" | #USE \"libs/components.aion\"",
            "#SRV": "#SRV0:HTTP[port:8080, proto:on, mode:debug] (mode: debug | prod; overridable via AION_MODE=prod or --prod)",
            "#MW": "#MW0:PIPE(ctx) { let tok = ctx.hdr(\"Authorization\") ... -> NEXT }",
            "#M": "#M_Item:Item{id:str, title:str, amount:f64}",
            "#API": "#API_list:#SRV0.GET[\"/v1/items\", #MW0] OUT{list<#M_Item>} { ... -> RET }",
            "#FN": "#FN_transform(raw:map<str,any>, rate:f64) -> #M_Item { ... -> RET }",
            "#JOB": "#JOB_sync:CRON[schedule:\"30 12 */2 * *\", overlap:skip, cancels:#JOB_inv] { ... } | #JOB_inv:EVERY[interval:\"12h\", overlap:cancel_prev] { ... }",
            "#TASK": "#TASK_manual:CLI[flag:\"--manual-sync\", desc:\"Run sync\"] { ... }",
            "#S": "#S_items:list<#M_Item> = [] @persist | #S_token:str = \"\" @sensitive (persistence is opt-in via @persist; @sensitive blocks @persist and masks values in debug inspectors)",
            "#C": "#C_pct:f64 = #S_left * 100 / #S_total (read-only reactive computed signal)",
            "#ACT": "#ACT_reset { #S_running=false; #S_left=#S_total } (named reusable action invoked via RUN(#ACT_reset))",
            "#CMP": "#CMP_Card(title:str, bg:str = #FFFFFF) { #N_box:FLEX[dir:v,pad:12,bg:bg,r:8]{#N_t,#SLOT} ... } (parameterized flat component with optional defaults & #SLOT, instantiated as #N_c1:Card[title:\"A\"]{#N_body})",
            "#N": "#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_main}"
        },
        "ctx_methods": [
            "ctx.hdr(name) -> str",
            "ctx.get(key) -> any",
            "ctx.set(key, val) -> void",
            "ctx.param(name) -> str",
            "ctx.query(name) -> str",
            "ctx.raw_body() -> bytes",
            "ctx.raw_body_str() -> str",
            "ctx.is_cancelled() -> bool"
        ],
        "backend_control_flow": [
            "let x = expr | let mut x = expr",
            "x = expr (only on `let mut` locals)",
            "if <bool_expr> { ... } else { ... }",
            "for item in <list_expr> { ... } | for item, idx in <list_expr> { ... }",
            "break | continue (inside `for` loops)",
            "!bool_expr (unary boolean negation)"
        ],
        "widgets": widgets_map,
        "std_ui_libs": {
            "aion/ui": {
                "use": "#USE \"aion/ui\"",
                "component_count": STD_UI_COMPONENTS.len(),
                "components": ui_components
            }
        },
        "canvas_ops": canvas_ops_map,
        "std_fns": std_fns,
        "events": [
            "@tap",
            "@drag",
            "@change",
            "@init",
            "@tick (1000ms) / @tick<ms> (e.g. @tick500)",
            "@loading",
            "@err",
            "optional boolean guard: @event if <bool_expr> -> <action>",
            "atomic action block: @event if <bool_expr> -> { action1; action2; ... }"
        ],
        "ui_actions": [
            "CALL(#API_id, { ... })=>#S_out=res.field (requires @err on same node)",
            "#S_id = <expr>",
            "RUN(#ACT_id)",
            "TOAST(msg)",
            "NAV(#N_screen)",
            "PUSH(#S_list, value)",
            "SETAT(#S_list, index, value)",
            "REMOVE(#S_list, index)",
            "UPDATE_WHERE(#S_list, \"field\", match_val, { field: val, ... })",
            "REMOVE_WHERE(#S_list, \"field\", match_val)",
            "BEEP()",
            "NOTIFY(title, body)"
        ],
        "mcp_tools": [
            "aion_create",
            "aion_check (accepts file_path or source)",
            "aion_patch (supports UPSERT/SET_PROP/APPEND_EVENT/DEL in AION syntax + AST PatchOp, accepts file_path or source)",
            "aion_inspect_ext",
            "aion_layout_tree (accepts file_path or source)",
            "aion_query (summary, refs, subtree, orphans)",
            "aion_sim (headless deterministic state/event simulator with assertions)",
            "aion_spec",
            "aion_build_web",
            "aion_build_android",
            "aion_build_ios",
            "aion_build_windows"
        ],
        "diagnostics": {
            "W_POSITIONAL_UI_ARGS": "Deprecated positional UI arguments on base primitives; includes deterministic UPSERT suggested_patch in canonical key:value form.",
            "E_MISSING_ERR_HANDLER": "UI node invokes CALL(#API...) without @err handler; includes APPEND_EVENT suggested_patch.",
            "E_UI_OVERFLOW": "Child exceeds non-scrollable parent in mobile (390x844) or desktop (1440x900) Taffy layout; includes SET_PROP suggested_patch when vertical.",
            "E_READONLY_SIGNAL": "Attempted mutation or mutable widget binding on read-only #C_<id> computed signal.",
            "E_UNKNOWN_UI_PROP": "Unknown named property on a base UI primitive.",
            "E_TYPE_MISMATCH": "Static type mismatch (including strict bool enforcement on if, MODAL, SW, visible).",
            "E_CIRCULAR_REF": "Cycle detected in UI tree or #C/#ACT graph."
        },
        "rules": [
            "Flat graph only (zero nesting). Always use semantic IDs (#N_home, #S_budget, #C_pct, #ACT_reset, #M_Expense, #API_save) — never opaque indices (#N0, #S0).",
            "Always use canonical key:value UI props (e.g. FLEX[dir:col, justify:start, align:center, gap:12, pad:16, bg:#FFFFFF, r:12]); legacy positional tuples emit W_POSITIONAL_UI_ARGS.",
            "UI base set is frozen at 16 primitives (ROOT, FLEX, LIST, ROUTER, MODAL, NAV, BTN, INP, SEL, SW, TXT, IMG, ICON, PROG, RING, CANVAS). Compose complex widgets via #CMP/#USE or native #EXT widgets.",
            "Use #C_<id> for derived values instead of manually syncing signals across handlers, and #ACT_<id> + RUN(...) for shared mutations.",
            "Strict booleans: MODAL, SW, `visible`, and `if` guards require `bool` expressions (never `0`/`1`).",
            "Never spin up multiple #SRV servers for multiple screens; use one #SRV0 + ROUTER + @tap->NAV(#N_screen).",
            "Every #N node with CALL(#API...) MUST declare an @err handler.",
            "UI must fit mobile (390x844) and desktop (1440x900) without E_UI_OVERFLOW.",
            "Call aion_inspect_ext before using any #EXT method."
        ]
    })
}
>>>>>>> 5f1bc0f21ce799cb0f8afc52593a55ca128324b2
