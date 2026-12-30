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
        extra_keys: &["pad", "pad_mobile", "pad_tablet", "pad_desktop"],
        canonical_syntax: "ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#F8FAFC]{#N_main}",
        legacy_syntax: "ROOT[pad_x, pad_y, 100%, 100%, #BG_HEX]{#N1}",
        description: "Top-level root container (supports @init, @tick lifecycle events, and pad/pad_mobile/pad_tablet/pad_desktop).",
    },
    BaseWidgetSpec {
        name: "FLEX",
        category: "structure",
        positional_keys: &["dir", "justify", "align", "gap", "scroll"],
        extra_keys: &[
            "pad",
            "pad_x",
            "pad_y",
            "pad_mobile",
            "pad_tablet",
            "pad_desktop",
            "center",
            "scroll_x",
            "min_w",
            "bg",
            "bg_end",
            "grad_dir",
            "r",
            "border",
            "border_w",
            "focus_border",
            "shadow",
            "opacity",
            "blur",
            "anim",
            "anim_ms",
            "cols",
            "cols_mobile",
            "cols_tablet",
            "cols_desktop",
            "stack",
            "top",
            "right",
            "bottom",
            "left",
            "z",
            "skeleton",
            "w",
            "h",
            "w_mobile",
            "w_tablet",
            "w_desktop",
            "dir_mobile",
            "dir_tablet",
            "dir_desktop",
            "wrap",
            "max_w",
            "grow",
            "title",
        ],
        canonical_syntax: "FLEX[dir:col, justify:start, align:center, gap:12, pad:16, bg:#FFFFFF, r:12]{#N_a, #N_b}",
        legacy_syntax: "FLEX[v|h, c|s|e|sb|sa, c|s|e|st, gap, scroll?]{#N2,#N3}",
        description: "Flexbox layout container with optional card styling (dir:col|row, justify:start|center|end|space_between|space_around, align:start|center|end|stretch, pad, pad_mobile, pad_tablet, pad_desktop, center:true, scroll_x:true, min_w, bg, r, border, shadow, w, h, w_mobile, w_tablet, w_desktop, dir_mobile, dir_tablet, dir_desktop, cols_mobile, cols_tablet, cols_desktop, wrap, max_w, grow, scroll). Omitting h: on non-scrollable FLEX containers sizes to content (height: auto) with dynamic CSS flow reflow in web/desktop for wrapped TXT[wrap:true] and FLEX[wrap:true] children.",
    },
    BaseWidgetSpec {
        name: "LIST",
        category: "structure",
        positional_keys: &["dir", "gap", "bind", "noscroll"],
        extra_keys: &["w", "h", "grow", "scroll", "swipe_start", "swipe_end", "reorderable", "drag_handle", "cols", "cols_mobile", "cols_tablet", "cols_desktop", "snap", "wrap"],
        canonical_syntax: "LIST[dir:col, gap:8, bind:#S_items, cols_mobile:1, cols_desktop:3, snap:false, wrap:false, reorderable:false, drag_handle:false, swipe_end:#N_row_actions]{#N_row}",
        legacy_syntax: "LIST[v|h, gap, #S_list?, noscroll?]{#N_row}",
        description: "Virtualized scrollable list/grid container; repeats #N_row per element when bound to list<T> exposing item and index. Supports responsive grids (cols/cols_mobile/cols_desktop), wrap:true (Flutter Wrap flow), snap:true (PageView/carousel scroll-snap), @end_reached (infinite scroll), swipe_start/swipe_end actions, native drag-and-drop reordering (reorderable:true, optional drag_handle:true, @reorder exposing from:i32, to:i32, item, index or auto-updating mutable bind:#S_list), and overscroll-behavior:auto for natural scroll chaining inside scrollable ancestors.",
    },
    BaseWidgetSpec {
        name: "ROUTER",
        category: "structure",
        positional_keys: &["initial"],
        extra_keys: &["anim", "anim_ms", "deferred", "w", "h", "w_mobile", "w_tablet", "w_desktop", "max_w", "grow"],
        canonical_syntax: "ROUTER[initial:#N_screen1, grow:1]{#N_screen1,#N_screen2}",
        legacy_syntax: "ROUTER[#N_initial_screen]{#N_screen1,#N_screen2}",
        description: "Multi-screen router container switched via @tap->NAV(#N_screen) with optional grow/w/h sizing inside FLEX, anim/anim_ms transitions, and deferred:true to dynamically mount screens from #USE_DEFERRED modules.",
    },
    BaseWidgetSpec {
        name: "MODAL",
        category: "structure",
        positional_keys: &["open"],
        extra_keys: &["sheet", "anim", "anim_ms"],
        canonical_syntax: "MODAL[open:#S_open, sheet:center|bottom|right, anim:fade|slide_up|slide_left|scale]{#N_dialog}",
        legacy_syntax: "MODAL[#S_open]{#N_dialog}",
        description: "Full-screen modal, bottom sheet (sheet:bottom), or side drawer (sheet:right) visible while #S_open (bool) is true. Child FLEX dialogs without explicit h: in sheet:center and sheet:bottom size automatically to wrapped content via CSS flow layout (height: auto, dynamic reflow, no forced internal scroll); sheet:right fills viewport height.",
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
        extra_keys: &[
            "border",
            "border_w",
            "focus_border",
            "shadow",
            "hover_bg",
            "active_bg",
            "bg_end",
            "grad_dir",
            "disabled",
            "opacity",
            "pad_x",
            "pad_y",
            "top",
            "right",
            "bottom",
            "left",
            "z",
            "grow",
            "max_w",
            "w_mobile",
            "w_tablet",
            "w_desktop",
            "aria_label",
        ],
        canonical_syntax: "BTN[w:140, h:44, r:10, bg:#2563EB, shadow:sm]{#N_lbl} @tap->...",
        legacy_syntax: "BTN[width, height, radius, #BG_HEX]{#N_lbl} @tap->...",
        description: "Interactive button with optional hover_bg, active_bg, bg_end/grad_dir gradients, border/border_w, shadow, opacity, pad_x/pad_y, and disabled:#S_bool.",
    },
    BaseWidgetSpec {
        name: "INP",
        category: "input",
        positional_keys: &["w", "h", "r", "bg", "bind"],
        extra_keys: &[
            "type",
            "min",
            "max",
            "step",
            "format",
            "display_format",
            "locale",
            "first_day",
            "clearable",
            "disabled",
            "picker_mode",
            "multiline",
            "color",
            "placeholder_color",
            "border",
            "focus_border",
            "label",
            "debounce_ms",
            "grow",
            "max_w",
            "w_mobile",
            "w_tablet",
            "w_desktop",
            "aria_label",
        ],
        canonical_syntax: "INP[w:240, h:44, r:8, bg:#FFFFFF, bind:#S_text]{\"Placeholder\"}",
        legacy_syntax: "INP[width, height, radius, #BG_HEX, #S_bound]{\"Placeholder\"}",
        description: "Text/number/password/date/time/datetime/range/multiline input bound to a signal. Supports `disabled:#S_bool` on all types, and `format`, `display_format`, `locale`, `first_day` (0|1), `min`, `max`, `clearable`, and `picker_mode` (calendar|native) for `type:date`.",
    },
    BaseWidgetSpec {
        name: "SEL",
        category: "input",
        positional_keys: &["w", "h", "r", "bg", "bind"],
        extra_keys: &[
            "color",
            "border",
            "focus_border",
            "pop_bg",
            "pop_border",
            "hover_bg",
            "active_bg",
            "active_color",
            "grow",
            "max_w",
            "w_mobile",
            "w_tablet",
            "w_desktop",
            "options",
            "value_field",
            "label_field",
            "searchable",
            "search_bind",
            "debounce_ms",
            "placeholder",
            "aria_label",
        ],
        canonical_syntax: "SEL[w:240, h:44, r:8, bg:theme.input_bg, bind:#S_val, options:#S_items?, value_field:\"id\"?, label_field:\"name\"?, searchable:true?, search_bind:#S_q?, debounce_ms:250?, pop_bg:theme.surface?, pop_border:theme.border?, hover_bg:theme.pill_bg?, active_bg:theme.pill_bg?, active_color:theme.accent?]{\"MXN|Peso\", \"USD|Dolar\"}",
        legacy_syntax: "SEL[width, height, radius, #BG_HEX, #S_bound]{\"val|label\", ...}",
        description: "Native dropdown or searchable combobox (searchable:true) supporting static options or dynamic list<T> signals (options:#S_list, value_field, label_field).",
    },
    BaseWidgetSpec {
        name: "SW",
        category: "input",
        positional_keys: &["w", "h", "off", "on", "bind"],
        extra_keys: &["aria_label"],
        canonical_syntax: "SW[w:52, h:30, off:#CBD5E1, on:#2563EB, bind:#S_enabled] @change->...",
        legacy_syntax: "SW[width, height, #OFF_HEX, #ON_HEX, #S_bool] @change->...",
        description: "Native boolean toggle switch.",
    },
    BaseWidgetSpec {
        name: "TXT",
        category: "display",
        positional_keys: &["size", "weight", "color"],
        extra_keys: &[
            "wrap",
            "ellipsis",
            "align",
            "letter_spacing",
            "line_height",
            "italic",
            "underline",
            "strike",
            "opacity",
            "anim",
            "anim_ms",
            "skeleton",
            "grow",
            "w",
            "max_w",
            "w_mobile",
            "w_tablet",
            "w_desktop",
            "role",
            "for",
        ],
        canonical_syntax: "TXT[size:18, weight:600, color:#0F172A]{\"Value: {#S_val}\"}",
        legacy_syntax: "TXT[font_size, weight, #COLOR_HEX]{\"Text {#S_val}\"}",
        description: "Reactive text label supporting {#S_id}, {#C_id}, and {item.field} interpolation, plus align, letter_spacing, line_height, italic, underline, strike, and opacity.",
    },
    BaseWidgetSpec {
        name: "IMG",
        category: "display",
        positional_keys: &["w", "h", "r", "fit"],
        extra_keys: &["grow", "max_w", "w_mobile", "w_tablet", "w_desktop", "skeleton", "alt"],
        canonical_syntax: "IMG[w:120, h:120, r:12, fit:cover, alt:\"Avatar\"]{\"https://...\"}",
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
        extra_keys: &["grow", "max_w", "w_mobile", "w_tablet", "w_desktop", "skeleton"],
        canonical_syntax: "PROG[w:240, h:10, r:5, track:#E2E8F0, fill:#2563EB, bind:#C_pct]",
        legacy_syntax: "PROG[width, height, radius, #TRACK_HEX, #FILL_HEX, #S_pct]",
        description: "Linear progress bar (0..100).",
    },
    BaseWidgetSpec {
        name: "RING",
        category: "display",
        positional_keys: &["size", "thickness", "track", "fill", "bind"],
        extra_keys: &["color", "label"],
        canonical_syntax: "RING[size:160, thickness:14, track:#E2E8F0, fill:#2563EB, bind:#C_pct]",
        legacy_syntax: "RING[size, thickness, #TRACK_HEX, #FILL_HEX, #S_pct]",
        description: "Circular progress ring (0..100). Inside LIST supports item.<field> in bind, fill/color, track, and optional centered label.",
    },
    BaseWidgetSpec {
        name: "CANVAS",
        category: "display",
        positional_keys: &["w", "h", "bg", "bind"],
        extra_keys: &["grow", "max_w", "w_mobile", "w_tablet", "w_desktop", "skeleton"],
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
        name: "MODULE_LOADED",
        min_args: 1,
        max_args: 1,
        signature: "MODULE_LOADED(module: str) -> bool",
        ret: "bool",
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
        signature: "FMT_DATE(iso_or_ts: str|f64|i32|i64|ts, fmt?: str) -> str",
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
        name: "DOWNLOAD",
        min_args: 1,
        max_args: 3,
        signature: "DOWNLOAD(data: bytes|map<str,any>|str, filename?: str, mime?: str) -> void",
        ret: "void",
    },
    StdFnSpec {
        name: "PICK_FILE",
        min_args: 0,
        max_args: 1,
        signature: "PICK_FILE(accept?: str) -> map<str,any>",
        ret: "map<str,any>",
    },
    StdFnSpec {
        name: "PICK_FILES",
        min_args: 0,
        max_args: 1,
        signature: "PICK_FILES(accept?: str) -> list<map<str,any>>",
        ret: "list<map<str,any>>",
    },
    StdFnSpec {
        name: "CANVAS_TO_PNG",
        min_args: 1,
        max_args: 1,
        signature: "CANVAS_TO_PNG(#N_canvas) -> bytes",
        ret: "bytes",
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
        name: "FIND",
        min_args: 3,
        max_args: 3,
        signature: "FIND(#S_list, where_field: str, match_val: any) -> T",
        ret: "T",
    },
    StdFnSpec {
        name: "AT",
        min_args: 2,
        max_args: 2,
        signature: "AT(#S_list, index: i32) -> T",
        ret: "T",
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
        name: "SQRT",
        min_args: 1,
        max_args: 1,
        signature: "SQRT(n: i32|f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "POW",
        min_args: 2,
        max_args: 2,
        signature: "POW(base: f64, exp: f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "HYPOT",
        min_args: 2,
        max_args: 2,
        signature: "HYPOT(a: f64, b: f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "SIN",
        min_args: 1,
        max_args: 1,
        signature: "SIN(rad: f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "COS",
        min_args: 1,
        max_args: 1,
        signature: "COS(rad: f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "TAN",
        min_args: 1,
        max_args: 1,
        signature: "TAN(rad: f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "ASIN",
        min_args: 1,
        max_args: 1,
        signature: "ASIN(x: f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "ACOS",
        min_args: 1,
        max_args: 1,
        signature: "ACOS(x: f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "ATAN",
        min_args: 1,
        max_args: 1,
        signature: "ATAN(x: f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "ATAN2",
        min_args: 2,
        max_args: 2,
        signature: "ATAN2(y: f64, x: f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "LN",
        min_args: 1,
        max_args: 1,
        signature: "LN(x: f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "LOG10",
        min_args: 1,
        max_args: 1,
        signature: "LOG10(x: f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "EXP",
        min_args: 1,
        max_args: 1,
        signature: "EXP(x: f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "LERP",
        min_args: 3,
        max_args: 3,
        signature: "LERP(a: f64, b: f64, t: f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "SIGN",
        min_args: 1,
        max_args: 1,
        signature: "SIGN(x: f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "RAD",
        min_args: 1,
        max_args: 1,
        signature: "RAD(deg: f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "DEG",
        min_args: 1,
        max_args: 1,
        signature: "DEG(rad: f64) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "PI",
        min_args: 0,
        max_args: 0,
        signature: "PI() -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "AVG",
        min_args: 1,
        max_args: 2,
        signature: "AVG(list: list<T>, field?: str) -> f64",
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
        max_args: 2,
        signature: "JSON_PARSE(raw: str, #M_Model?) -> any | #M_Model",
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
    StdFnSpec {
        name: "DATE_PARSE",
        min_args: 1,
        max_args: 1,
        signature: "DATE_PARSE(iso: str) -> ts",
        ret: "ts",
    },
    StdFnSpec {
        name: "PARSE_DATE",
        min_args: 1,
        max_args: 2,
        signature: "PARSE_DATE(value: str, fmt?: str) -> ts",
        ret: "ts",
    },
    StdFnSpec {
        name: "DATE_ADD",
        min_args: 3,
        max_args: 3,
        signature: "DATE_ADD(ts_ms: ts, amount: i32, unit: str) -> ts",
        ret: "ts",
    },
    StdFnSpec {
        name: "DATE_DIFF",
        min_args: 3,
        max_args: 3,
        signature: "DATE_DIFF(ts1_ms: ts, ts2_ms: ts, unit: str) -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "DATE_PARTS",
        min_args: 1,
        max_args: 1,
        signature: "DATE_PARTS(ts_ms: ts) -> map<str, i32>",
        ret: "map<str, i32>",
    },
    StdFnSpec {
        name: "SLICE",
        min_args: 2,
        max_args: 3,
        signature: "SLICE(list: list<T>, start: i32, end?: i32) -> list<T>",
        ret: "list<any>",
    },
    StdFnSpec {
        name: "REVERSE",
        min_args: 1,
        max_args: 1,
        signature: "REVERSE(list: list<T>) -> list<T>",
        ret: "list<any>",
    },
    StdFnSpec {
        name: "UNIQUE",
        min_args: 1,
        max_args: 2,
        signature: "UNIQUE(list: list<T>, field?: str) -> list<T>",
        ret: "list<any>",
    },
    StdFnSpec {
        name: "PLUCK",
        min_args: 2,
        max_args: 2,
        signature: "PLUCK(list: list<T>, field: str) -> list<any>",
        ret: "list<any>",
    },
    StdFnSpec {
        name: "GROUP_BY",
        min_args: 2,
        max_args: 2,
        signature: "GROUP_BY(list: list<T>, field: str) -> map<str, list<T>>",
        ret: "map<str, any>",
    },
    StdFnSpec {
        name: "KEYS",
        min_args: 1,
        max_args: 1,
        signature: "KEYS(map: map<str, any>) -> list<str>",
        ret: "list<str>",
    },
    StdFnSpec {
        name: "MERGE",
        min_args: 2,
        max_args: 2,
        signature: "MERGE(a: map<str, any>, b: map<str, any>) -> map<str, any>",
        ret: "map<str, any>",
    },
    StdFnSpec {
        name: "STARTS_WITH",
        min_args: 2,
        max_args: 2,
        signature: "STARTS_WITH(s: str, prefix: str) -> bool",
        ret: "bool",
    },
    StdFnSpec {
        name: "ENDS_WITH",
        min_args: 2,
        max_args: 2,
        signature: "ENDS_WITH(s: str, suffix: str) -> bool",
        ret: "bool",
    },
    StdFnSpec {
        name: "SUBSTR",
        min_args: 2,
        max_args: 3,
        signature: "SUBSTR(s: str, start: i32, len?: i32) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "PAD_LEFT",
        min_args: 2,
        max_args: 3,
        signature: "PAD_LEFT(s: str, width: i32, ch?: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "PAD_RIGHT",
        min_args: 2,
        max_args: 3,
        signature: "PAD_RIGHT(s: str, width: i32, ch?: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "URL_ENCODE",
        min_args: 1,
        max_args: 1,
        signature: "URL_ENCODE(s: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "URL_DECODE",
        min_args: 1,
        max_args: 1,
        signature: "URL_DECODE(s: str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "BASE64_ENCODE",
        min_args: 1,
        max_args: 1,
        signature: "BASE64_ENCODE(data: bytes|str) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "BASE64_DECODE",
        min_args: 1,
        max_args: 1,
        signature: "BASE64_DECODE(b64: str) -> bytes",
        ret: "bytes",
    },
    StdFnSpec {
        name: "CSV_PARSE",
        min_args: 1,
        max_args: 1,
        signature: "CSV_PARSE(text: str) -> list<map<str, str>>",
        ret: "list<any>",
    },
    StdFnSpec {
        name: "CSV_STRINGIFY",
        min_args: 1,
        max_args: 1,
        signature: "CSV_STRINGIFY(rows: list<map<str, any>>) -> str",
        ret: "str",
    },
    StdFnSpec {
        name: "RAND",
        min_args: 0,
        max_args: 0,
        signature: "RAND() -> f64",
        ret: "f64",
    },
    StdFnSpec {
        name: "RAND_INT",
        min_args: 2,
        max_args: 2,
        signature: "RAND_INT(min: i32, max: i32) -> i32",
        ret: "i32",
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

/// Validates and canonicalizes a desktop keyboard shortcut combo for `@key<Combo>`
/// (e.g. `"ctrl+s"` -> `"Ctrl+S"`, `"Cmd+Shift+p"` -> `"Ctrl+Shift+P"`, `"esc"` -> `"Escape"`).
pub fn normalize_key_combo(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty key combo".to_string());
    }
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut meta = false;
    let mut main_key: Option<String> = None;

    for part in trimmed.split('+') {
        let p = part.trim();
        if p.is_empty() {
            return Err(format!("invalid empty key segment in `{trimmed}`"));
        }
        let lower = p.to_ascii_lowercase();
        match lower.as_str() {
            "ctrl" | "control" | "cmd" | "command" | "mod" => ctrl = true,
            "alt" | "option" | "opt" => alt = true,
            "shift" => shift = true,
            "meta" | "super" | "win" => meta = true,
            _ => {
                if main_key.is_some() {
                    return Err(format!(
                        "key combo `{trimmed}` must have exactly one non-modifier key"
                    ));
                }
                let canonical = match lower.as_str() {
                    "esc" | "escape" => "Escape".to_string(),
                    "enter" | "return" => "Enter".to_string(),
                    "tab" => "Tab".to_string(),
                    "space" | "spacebar" => "Space".to_string(),
                    "backspace" => "Backspace".to_string(),
                    "del" | "delete" => "Delete".to_string(),
                    "up" | "arrowup" => "ArrowUp".to_string(),
                    "down" | "arrowdown" => "ArrowDown".to_string(),
                    "left" | "arrowleft" => "ArrowLeft".to_string(),
                    "right" | "arrowright" => "ArrowRight".to_string(),
                    "home" => "Home".to_string(),
                    "end" => "End".to_string(),
                    "pageup" => "PageUp".to_string(),
                    "pagedown" => "PageDown".to_string(),
                    s if s.len() == 1 && s.chars().next().unwrap().is_ascii_alphanumeric() => {
                        s.to_ascii_uppercase()
                    }
                    s if s.starts_with('f')
                        && s[1..].parse::<u8>().map(|n| (1..=12).contains(&n)).unwrap_or(false) =>
                    {
                        s.to_ascii_uppercase()
                    }
                    _ => {
                        return Err(format!(
                            "unknown key `{p}` in `@key<{trimmed}>` (use A-Z, 0-9, F1-F12, Enter, Escape, Tab, Space, Backspace, Delete, ArrowUp/Down/Left/Right, Home, End, PageUp, PageDown)"
                        ));
                    }
                };
                main_key = Some(canonical);
            }
        }
    }

    let key = main_key.ok_or_else(|| {
        format!("key combo `{trimmed}` contains only modifiers without a main key")
    })?;
    let mut parts: Vec<&str> = Vec::with_capacity(5);
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    if meta {
        parts.push("Meta");
    }
    parts.push(&key);
    Ok(parts.join("+"))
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
        signature: "UiBtn[label:str, bg:#2563EB, hover_bg:#1D4ED8, color:#FFFFFF, shadow:sm, disabled:false, font_size:14, weight:600, w:180, h:44, r:10]",
        accepts_slot: false,
        description: "Filled elevated primary button with hover and disabled support.",
    },
    StdUiComponentSpec {
        name: "UiBtnTonal",
        category: "buttons",
        signature: "UiBtnTonal[label:str, bg:#DBEAFE, hover_bg:#BFDBFE, color:#1D4ED8, disabled:false, font_size:14, w:180, h:44, r:10]",
        accepts_slot: false,
        description: "Tonal secondary button with hover and disabled support.",
    },
    StdUiComponentSpec {
        name: "UiBtnOutlined",
        category: "buttons",
        signature: "UiBtnOutlined[label:str, bg:#FFFFFF, hover_bg:#EFF6FF, color:#2563EB, border:#2563EB, border_w:1, disabled:false, font_size:14, w:180, h:44, r:10]",
        accepts_slot: false,
        description: "Outlined button with customizable border width, hover, and disabled support.",
    },
    StdUiComponentSpec {
        name: "UiBtnGhost",
        category: "buttons",
        signature: "UiBtnGhost[label:str, bg:#00000000, hover_bg:#F1F5F9, color:#334155, disabled:false, font_size:14, w:140, h:40, r:8]",
        accepts_slot: false,
        description: "Subtle ghost/text button with soft hover background.",
    },
    StdUiComponentSpec {
        name: "UiBtnDanger",
        category: "buttons",
        signature: "UiBtnDanger[label:str, bg:#DC2626, hover_bg:#B91C1C, color:#FFFFFF, shadow:sm, disabled:false, font_size:14, w:180, h:44, r:10]",
        accepts_slot: false,
        description: "Destructive red action button with shadow, hover, and disabled support.",
    },
    StdUiComponentSpec {
        name: "UiBtnGradient",
        category: "buttons",
        signature: "UiBtnGradient[label:str, bg:#2563EB, bg_end:#7C3AED, grad_dir:row, color:#FFFFFF, shadow:md, disabled:false, font_size:14, w:200, h:46, r:12]",
        accepts_slot: false,
        description: "Elevated linear-gradient CTA button across Web, Android, and iOS.",
    },
    StdUiComponentSpec {
        name: "UiIconBtn",
        category: "buttons",
        signature: "UiIconBtn[icon:str, label:str, bg:#2563EB, hover_bg:#1D4ED8, color:#FFFFFF, shadow:sm, disabled:false, w:180, h:44, r:10]",
        accepts_slot: false,
        description: "Filled elevated button with leading icon and label.",
    },
    StdUiComponentSpec {
        name: "UiFab",
        category: "buttons",
        signature: "UiFab[icon:\"add\", bg:#2563EB, bg_end:#1D4ED8, grad_dir:diag, color:#FFFFFF, disabled:false, size:56]",
        accepts_slot: false,
        description: "Circular gradient Floating Action Button with shadow.",
    },
    StdUiComponentSpec {
        name: "UiTextField",
        category: "inputs",
        signature: "UiTextField[label:str, placeholder:\"\", bind:#S_val, w:100%, h:44, bg:#FFFFFF, border:#CBD5E1]",
        accepts_slot: false,
        description: "Labeled text input forwarding @change to inner INP.",
    },
    StdUiComponentSpec {
        name: "UiOutlinedField",
        category: "inputs",
        signature: "UiOutlinedField[label:str, bind:#S_val, w:100%, h:52, bg:#FFFFFF, border:#CBD5E1, focus_border:#2563EB]",
        accepts_slot: false,
        description: "Material outlined text input with floating label and focus border.",
    },
    StdUiComponentSpec {
        name: "UiDateField",
        category: "inputs",
        signature: "UiDateField[label:str, placeholder:\"Seleccionar fecha\", bind:#S_date, format:\"YYYY-MM-DD\", display_format:\"\", locale:\"es-MX\", first_day:1, min:\"\", max:\"\", clearable:false, disabled:false, picker_mode:\"calendar\", w:100%, h:44, bg:#FFFFFF, border:#CBD5E1, focus_border:#2563EB, label_color:#334155, text_color:#0F172A, placeholder_color:#94A3B8]",
        accepts_slot: false,
        description: "Labeled Material/native date picker input (`INP[type:date]`) with format/display_format, locale, min/max, clearable, disabled, and @change forwarding.",
    },
    StdUiComponentSpec {
        name: "UiSliderField",
        category: "inputs",
        signature: "UiSliderField[label:str, bind:#S_num, min:0, max:100, step:1, accent:#2563EB, label_color:#334155, w:100%]",
        accepts_slot: false,
        description: "Labeled native range slider (`INP[type:range, min, max, step]`).",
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
        name: "UiAlert",
        category: "feedback",
        signature: "UiAlert[title:str, message:\"\", icon:\"info\", bg:#EFF6FF, border:#93C5FD, color:#1E40AF, w:100%, h:64, r:10]",
        accepts_slot: false,
        description: "Status alert banner with icon, title, message, and accent border.",
    },
    StdUiComponentSpec {
        name: "UiAvatar",
        category: "display",
        signature: "UiAvatar[initials:str, bg:#2563EB, bg_end:#7C3AED, color:#FFFFFF, border:#FFFFFF, size:42]",
        accepts_slot: false,
        description: "Circular gradient initials avatar with border and subtle shadow.",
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
        signature: "UiListTile[icon:\"chevron_right\", title:str, subtitle:\"\", bg:#FFFFFF, hover_bg:#F8FAFC, border:#E2E8F0, title_color:#0F172A, sub_color:#64748B, icon_color:#2563EB, w:100%, h:64]",
        accepts_slot: false,
        description: "Interactive list row with title, subtitle, hover state, and trailing icon.",
    },
    StdUiComponentSpec {
        name: "UiEmptyState",
        category: "surfaces",
        signature: "UiEmptyState[icon:\"star\", title:str, subtitle:\"\", bg:#FFFFFF, border:#E2E8F0, title_color:#0F172A, sub_color:#64748B, icon_color:#94A3B8, h:220]{#N_cta?}",
        accepts_slot: true,
        description: "Centered empty state surface with icon, title, subtitle, and optional #SLOT CTA.",
    },
    StdUiComponentSpec {
        name: "UiDialog",
        category: "surfaces",
        signature: "UiDialog[open:#S_open, title:str, bg:#FFFFFF, border:#E2E8F0, title_color:#0F172A, justify:start, align:stretch, w:340, h:220]{#N_body...}",
        accepts_slot: true,
        description: "Modal dialog overlay with elevated card surface, title, alignment props, and #SLOT content.",
    },
    StdUiComponentSpec {
        name: "UiBottomSheet",
        category: "surfaces",
        signature: "UiBottomSheet[open:#S_open, title:str, bg:#FFFFFF, border:#E2E8F0, title_color:#0F172A, h:320]{#N_body...}",
        accepts_slot: true,
        description: "Slide-up mobile/desktop bottom sheet overlay with handle bar, title, and #SLOT content.",
    },
    StdUiComponentSpec {
        name: "UiDrawer",
        category: "surfaces",
        signature: "UiDrawer[open:#S_open, title:str, bg:#FFFFFF, border:#E2E8F0, title_color:#0F172A, w:320]{#N_body...}",
        accepts_slot: true,
        description: "Slide-in right side drawer panel with title and scrollable #SLOT content.",
    },
    StdUiComponentSpec {
        name: "UiDivider",
        category: "layout",
        signature: "UiDivider[color:#E2E8F0, h:1]",
        accepts_slot: false,
        description: "Full-width horizontal divider line.",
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
    StdUiComponentSpec {
        name: "UiSidebar",
        category: "desktop",
        signature: "UiSidebar[title:\"\", logo:#N_logo?, footer:#N_footer?, bg:#0F172A, color:#F8FAFC, border:#1E293B, w:240, h:520, pad:14, gap:8, justify:start]{#N_nav...}",
        accepts_slot: true,
        description: "Responsive desktop navigation sidebar (w_desktop:w, w_mobile:100%, scroll:true) with header (optional logo slot + title), #SLOT nav items, configurable justify (e.g. space_between), and optional pinned footer/session slot.",
    },
    StdUiComponentSpec {
        name: "UiToolbar",
        category: "desktop",
        signature: "UiToolbar[bg:#FFFFFF, border:#E2E8F0, pad_x:12, pad_y:8, gap:8, r:10, h:52, justify:space_between]{#N_actions...}",
        accepts_slot: true,
        description: "Compact horizontal desktop action toolbar with border and responsive wrap:true.",
    },
    StdUiComponentSpec {
        name: "UiTabs",
        category: "desktop",
        signature: "UiTabs[bg:#F1F5F9, border:#E2E8F0, pad:4, gap:6, r:10, h:44]{#N_tab1, #N_tab2}",
        accepts_slot: true,
        description: "Segmented horizontal tab bar container with responsive wrap:true for #SLOT tab chips/buttons.",
    },
    StdUiComponentSpec {
        name: "UiDataTable",
        category: "desktop",
        signature: "UiDataTable[title:\"\", bg:#FFFFFF, header_bg:#F8FAFC, border:#E2E8F0, h:340, r:12, gap:8]{#N_header_row, #N_list}",
        accepts_slot: true,
        description: "Elevated desktop data table surface with fixed header bar and bounded #SLOT body (h:0, grow:1) so child dynamic LIST nodes virtualize automatically.",
    },
    StdUiComponentSpec {
        name: "UiBottomNav",
        category: "surfaces",
        signature: "UiBottomNav[bg:#FFFFFF, border:#E2E8F0, h:64]{#N_tab1, #N_tab2, ...}",
        accepts_slot: true,
        description: "Mobile-style bottom navigation bar container with subtle top border and elevation.",
    },
    StdUiComponentSpec {
        name: "UiAccordion",
        category: "surfaces",
        signature: "UiAccordion[title:str, open:#S_open, bg:#FFFFFF, border:#E2E8F0, title_color:#0F172A, icon_color:#64748B]{#N_body...}",
        accepts_slot: true,
        description: "Collapsible accordion card showing #SLOT content while open (#S_bool) is true.",
    },
    StdUiComponentSpec {
        name: "UiKpiGrid",
        category: "layout",
        signature: "UiKpiGrid[cols_mobile:2, cols_desktop:4, gap:12]{#N_stat1, #N_stat2, ...}",
        accepts_slot: true,
        description: "Responsive CSS/Taffy grid container for KPI cards, galleries, or product tiles.",
    },
    StdUiComponentSpec {
        name: "UiCardGrid",
        category: "layout",
        signature: "UiCardGrid[bind:#S_items, cols_mobile:2, cols_desktop:4, gap:12, h:420]{#N_card_tpl}",
        accepts_slot: true,
        description: "Virtualized responsive GridView.builder-style container bound to a list<#M_...> signal with automatic windowing.",
    },
    StdUiComponentSpec {
        name: "UiCenteredView",
        category: "layout",
        signature: "UiCenteredView[max_w:440, pad_mobile:16, pad_desktop:24, gap:14, bg:#F8FAFC]{#N_content...}",
        accepts_slot: true,
        description: "Scrollable full-viewport wrapper centering a bounded max_w column (great for auth/onboarding forms).",
    },
    StdUiComponentSpec {
        name: "UiSectionCard",
        category: "surfaces",
        signature: "UiSectionCard[title:\"\", subtitle:\"\", actions:#N_actions?, bg:#FFFFFF, border:#E2E8F0, shadow:sm, pad:20, r:14, gap:14]{#N_body...}",
        accepts_slot: true,
        description: "Elevated section card with responsive title/subtitle header, optional #SLOT_actions, and #SLOT body.",
    },
    StdUiComponentSpec {
        name: "UiFormRow",
        category: "layout",
        signature: "UiFormRow[gap:12, align:center]{#N_field1, #N_field2}",
        accepts_slot: true,
        description: "Responsive form row stacking vertically on mobile (dir_mobile:col) and horizontally on desktop (dir_desktop:row).",
    },
    StdUiComponentSpec {
        name: "UiModalForm",
        category: "surfaces",
        signature: "UiModalForm[open:#S_open, title:str, footer:#N_footer?, w_mobile:92%, w_desktop:480, max_w:480, h:420, pad:24, gap:14]{#N_fields...}",
        accepts_slot: true,
        description: "Centered modal dialog with header title, scrollable #SLOT body, and optional footer slot.",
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
        "types": ["i32", "f64", "str", "bool", "bytes", "ts", "list<T>", "map<K,V>", "opt<T>", "void", "any", "#M<id>", "#E<id>", "@ExtType"],
        "nodes": {
            "#CFG": "#CFG:ENV{VAR1, VAR2}",
            "#EXT": "#EXT:alias = \"org/pkg@ver\"",
            "#USE": "#USE \"aion/ui\" | #USE \"libs/components.aion\"",
            "#SRV": "#SRV_api:REMOTE[url:\"https://api.example.com\", auth:#S_token, headers:{\"X-App\": #S_app}] (direct client REST, zero local backend) | #SRV_main:HTTP[port:8080, proto:on, mode:debug] (only when implementing a custom backend; mode: debug | prod)",
            "#MW": "#MW0:PIPE(ctx) { let tok = ctx.hdr(\"Authorization\") ... -> NEXT }",
            "#E": "#E_Status:ENUM{Idle, Loading, Done, Error} (nominal flat enum; reference variants as #E_Status.Idle)",
            "#M": "#M_Item:Item{id:str, title:str[min_len:1, max_len:120], amount:f64[min:0, default:0.0], status:#E_Status[default:#E_Status.Idle], note:opt<str>[default:null]}",
            "#API": "#API_list:#SRV_api.GET[\"/v1/items\"] OUT{list<#M_Item>} (REMOTE, no body) | #API_list:#SRV_main.GET[\"/v1/items\", #MW_auth] OUT{list<#M_Item>} { ... -> RET } (HTTP backend)",
            "#FN": "#FN_transform(raw:map<str,any>, rate:f64) -> #M_Item { ... -> RET }",
            "#JOB": "#JOB_sync:CRON[schedule:\"30 12 */2 * *\", overlap:skip, cancels:#JOB_inv] { ... } | #JOB_inv:EVERY[interval:\"12h\", overlap:cancel_prev] { ... } | #JOB_ctrl:RT[hz:1000, deadline_us:500, watchdog_ms:5, core:1, priority:20, on_fault:#FN_estop] { ... }",
            "#TASK": "#TASK_manual:CLI[flag:\"--manual-sync\", desc:\"Run sync\"] { ... }",
            "#S": "#S_items:list<#M_Item> = [] @persist | #S_token:str = \"\" @sensitive (persistence is opt-in via @persist; @sensitive blocks @persist and masks values in debug inspectors)",
            "#C": "#C_pct:f64 = #S_left * 100 / #S_total (read-only reactive computed signal)",
            "#ACT": "#ACT_reset { #S_running=false; #S_left=#S_total } | #ACT_select(id:str, tab:#E_Tab) { #S_sel=id; #S_tab=tab } (named reusable action invoked via RUN(#ACT_reset) or RUN(#ACT_select, item.id, #E_Tab.Detail))",
            "#CMP": "#CMP_Card(title:str, bg:str = #FFFFFF, footer:any = \"\") { #N_box:FLEX[dir:col,pad:12,bg:bg,r:8]{#N_t,#SLOT,#SLOT_footer} ... } (parameterized flat component with optional defaults, #SLOT, and optional named #SLOT_<param> node refs, instantiated as #N_c1:Card[title:\"A\", footer:#N_f]{#N_body})",
            "#THEME": "#THEME[mode:#S_dark]{primary:#2563EB | #60A5FA, surface:#FFFFFF | #1E293B, text:#0F172A | #F8FAFC} (declarative light/dark design tokens referenced as theme.primary, theme.surface, etc.)",
            "#TEST": "#TEST_flow:UI { provide clock \"2026-06-15T12:00:00Z\"; provide fs \"a.txt\" => \"hi\"; provide ext_once \"pay.charge\" => {ok:true}; tap #N_btn; assert #S_count == 1 } | #TEST_api:API { provide env \"API_KEY\" => \"k\"; provide ext \"pay.charge\" => {ok:true}; call POST \"/v1/items\" {name:\"A\"} => status 200 } | #TEST_inv:PROP[cases:64, seed:42] { forall x:i32[min:0, max:100]; set #S_x = x; assert #C_ok } (first-class UI, API, and property-based tests with automatic shrinking and algebraic effect handlers runnable with `aion test <file.aion>`)",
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
            "ctx.form_field(name) -> str",
            "ctx.file_bytes(name) -> bytes",
            "ctx.file_name(name) -> str",
            "ctx.file_content_type(name) -> str",
            "ctx.has_file(name) -> bool",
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
            },
            "aion/math": {
                "use": "#USE \"aion/math\"",
                "models": ["#M_Vec2", "#M_Vec3"],
                "functions": [
                    "#FN_remap", "#FN_smoothstep",
                    "#FN_vec2", "#FN_vec2_add", "#FN_vec2_sub", "#FN_vec2_scale", "#FN_vec2_dot", "#FN_vec2_len", "#FN_vec2_dist", "#FN_vec2_norm",
                    "#FN_vec3", "#FN_vec3_add", "#FN_vec3_sub", "#FN_vec3_scale", "#FN_vec3_dot", "#FN_vec3_cross", "#FN_vec3_len", "#FN_vec3_dist", "#FN_vec3_norm"
                ]
            },
            "aion/validate": {
                "use": "#USE \"aion/validate\"",
                "functions": [
                    "#FN_is_email", "#FN_is_url", "#FN_is_uuid", "#FN_is_phone", "#FN_is_not_empty", "#FN_is_positive", "#FN_in_range"
                ]
            },
            "aion/robotics": {
                "use": "#USE \"aion/robotics\"",
                "rt_safe": true,
                "models": ["#M_Pose3D", "#M_Quat", "#M_PidState", "#M_ScaraJoints", "#M_PumaJoints", "#M_QuadMixer"],
                "functions": [
                    "#FN_wrap_angle", "#FN_slew_limit", "#FN_comp_filter", "#FN_pid_step",
                    "#FN_traj_cubic", "#FN_traj_quintic", "#FN_euler_to_quat",
                    "#FN_scara_fk", "#FN_scara_ik", "#FN_puma_fk", "#FN_puma_ik",
                    "#FN_quad_mix_x", "#FN_in_geofence"
                ]
            }
        },
        "canvas_ops": canvas_ops_map,
        "std_fns": std_fns,
        "events": [
            "@tap",
            "@context (right-click / context menu)",
            "@key<Combo> (desktop keyboard shortcut, e.g. @key<Ctrl+S>, @key<Ctrl+Shift+P>, @key<Escape>, @key<Enter>)",
            "@drag",
            "@hover (pointer hover over CANVAS exposing item.x / item.y)",
            "@end_reached (LIST scrolled near end for infinite scroll / pagination)",
            "@reorder (LIST drag-and-drop reorder exposing from:i32, to:i32, item, index; auto-reorders mutable bind:#S_list when omitted)",
            "@change",
            "@init",
            "@tick (1000ms) / @tick<ms> (e.g. @tick500)",
            "@online (network connectivity restored)",
            "@offline (network connectivity lost)",
            "@loading",
            "@err",
            "optional boolean guard: @event if <bool_expr> -> <action>",
            "atomic action block: @event if <bool_expr> -> { action1; action2; ... }"
        ],
        "ui_actions": [
            "CALL(#API_id, { ... })=>#S_out=res.field (requires @err on same node)",
            "#S_id = <expr>",
            "RUN(#ACT_id, arg1?, arg2?, ...)",
            "TOAST(msg)",
            "NAV(#N_screen)",
            "PUSH(#S_list, value) (mutates global #S_* signal only; for local `let mut` variables use `x = LIST_PUSH(x, value)`)",
            "SETAT(#S_list, index, value) (global #S_* only)",
            "REMOVE(#S_list, index) (global #S_* only)",
            "UPDATE_WHERE(#S_list, \"field\", match_val, { field: val_or_cur_expr, ... }) (global #S_* only; exposes `cur` for matched element)",
            "REMOVE_WHERE(#S_list, \"field\", match_val) (global #S_* only)",
            "TOGGLE_ITEM(#S_list, value) (global #S_* only)",
            "MAP_SET(#S_map, key, value) (global #S_* only)",
            "BEEP()",
            "NOTIFY(title, body)"
        ],
        "mcp_tools": [
            "aion_create",
            "aion_check (accepts file_path or source; content-addressed incremental cache with changed_nodes telemetry)",
            "aion_patch (lossless comment-preserving surgical patching + multi-file #USE routing; supports UPSERT/SET_PROP/APPEND_EVENT/REPLACE_EVENTS/RENAME_ID/DEL in AION syntax + AST PatchOp, accepts file_path or source, compact token-saving output with touched_nodes/written_files and opt-in include_source/include_ast)",
            "aion_inspect_ext",
            "aion_ext (catalog, install, sync, checkout, build, new, unlink, export_repo for external #EXT repositories)",
            "aion_layout_tree (accepts file_path or source)",
            "aion_query (summary, refs, subtree, orphans)",
            "aion_sim (headless deterministic state/event simulator with content-addressed caching, seed/screen preload, and assertions on signals, storage_not_contains, or the rendered view: text:#N_id, text_contains:#N_id, value:#N_id, visible:#N_id, enabled:#N_id, count:#N_id with optional [row] suffix for LIST row templates)",
            "aion_preview (preload state/screen, navigate steps, render deterministic SVG or capture live PNG/send commands across web, android, ios)",
            "aion_test (execute native #TEST_*:UI, #TEST_*:API, and #TEST_*:PROP property-based blocks headlessly in milliseconds with incremental content-addressed #ID subgraph caching)",
            "aion_autofix (apply all deterministic suggested_patch fixes in one atomic call)",
            "aion_spec",
            "aion_build_web",
            "aion_build_android",
            "aion_build_ios",
            "aion_build_windows",
            "aion_build_desktop",
            "aion_build_server",
            "aion_build_esp32",
            "aion_build_rt",
            "aion_build_embedded"
        ],
        "diagnostics": {
            "W_POSITIONAL_UI_ARGS": "Deprecated positional UI arguments on base primitives; includes deterministic UPSERT suggested_patch in canonical key:value form.",
            "E_MISSING_ERR_HANDLER": "UI node invokes CALL(#API...) or async #EXT call without @err handler; includes APPEND_EVENT suggested_patch.",
            "E_EXT_SERVER_ONLY": "Client UI/action invokes a server-only #EXT function (scope does not allow client).",
            "E_EXT_CLIENT_ONLY": "Server #API/#MW/#FN/#JOB/#TASK invokes a client-only #EXT function (scope does not allow server).",
            "E_UI_OVERFLOW": "Child exceeds non-scrollable parent in mobile (390x844) or desktop (1440x900) Taffy layout; includes SET_PROP suggested_patch when vertical.",
            "E_READONLY_SIGNAL": "Attempted mutation or mutable widget binding on read-only #C_<id> computed signal.",
            "E_UNKNOWN_UI_PROP": "Unknown named property on a base or #EXT UI widget; includes fuzzy/CSS-alias UPSERT suggested_patch when unambiguous.",
            "E_UNKNOWN_UI_EVENT": "Unknown UI event handler (e.g. @click instead of @tap) on a base UI primitive; includes deterministic UPSERT suggested_patch when unambiguous.",
            "W_A11Y_MISSING_ALT": "Non-blocking accessibility warning emitted when an IMG primitive omits the optional `alt` description.",
            "E_SQL_PARAM_MISMATCH": "SQLite query `?` placeholder count does not match the `params` list literal length.",
            "E_SQL_COLUMN_MISMATCH": "Explicit SQL `SELECT` column does not exist on the target `#M_*` model; includes fuzzy UPSERT suggested_patch.",
            "E_INVALID_ENUM": "Enum declaration is empty or contains duplicate variants.",
            "E_UNKNOWN_ENUM_VARIANT": "Referenced variant does not exist on the target #E enum.",
            "E_UNKNOWN_FIELD_CONSTRAINT": "Unknown field constraint key (allowed: min, max, min_len, max_len, pattern, default).",
            "E_INVALID_THEME": "Theme declaration is empty or contains duplicate tokens.",
            "E_UNKNOWN_THEME_TOKEN": "Referenced theme.<token> does not exist in #THEME.",
            "E_UNSUPPORTED_CMP_TEMPLATE_EXPR": "Component parameter passed an unsupported complex expression (e.g. binary/ternary) into a text template; use a literal, #S/#C ref, member path (e.g. item.field), or simple std call.",
            "E_INVALID_TEST": "Test block must be :UI, :API, or :PROP and contain valid statements (`forall` is only valid in :PROP; `cases` in 1..=10000 and `seed` int are only valid on :PROP).",
            "E_INVALID_EXT_TARGET": "`provide ext` / `provide ext_once` target must be in `alias.fn` form.",
            "E_UNKNOWN_EXT_ALIAS": "`provide ext` references an `#EXT` alias not declared in the program.",
            "E_UNKNOWN_EXT_FN": "`provide ext` references a function not declared in the target `#EXT` manifest (includes closest-match hint).",
            "E_TYPE_MISMATCH": "Static type mismatch (including strict bool enforcement on if, MODAL, SW, visible, strict #E enum types, and opt<T> unwrapping via ??).",
            "E_CIRCULAR_REF": "Cycle detected in UI tree or #C/#ACT graph.",
            "E_RT_INVALID_CONFIG": "Invalid or missing required property on #JOB:RT (hz, deadline_us <= period_us, watchdog_ms, optional core/priority).",
            "E_RT_MISSING_FAULT_HANDLER": "#JOB:RT is missing a valid on_fault:#FN_<id> safety/E-STOP handler.",
            "E_RT_HEAP_ALLOC": "Dynamic heap type or allocating stdlib call used inside a #JOB:RT hard real-time control path.",
            "E_RT_BLOCKING_CALL": "Blocking call (SLEEP, #API network call, or non-rt_safe/async #EXT function) used inside a #JOB:RT path.",
            "E_RT_UNBOUNDED_LOOP": "Unbounded `for` loop used inside a #JOB:RT hard real-time path."
        },
        "rules": [
            "Flat graph only (zero nesting). Always use semantic IDs (#N_home, #S_budget, #C_pct, #ACT_reset, #M_Expense, #API_save) — never opaque indices (#N0, #S0). For multi-screen or parallel-agent projects, use scoped flat modules `#USE:<ns> \"screens/pos.aion\"` to deterministically prefix internal IDs (`#N_pos_*`, `#S_pos_*`, `#ACT_pos_*`) without collisions.",
            "Always use canonical key:value UI props (e.g. FLEX[dir:col, justify:start, align:center, gap:12, pad:16, bg:#FFFFFF, r:12]); legacy positional tuples emit W_POSITIONAL_UI_ARGS.",
            "UI base set is frozen at 16 primitives (ROOT, FLEX, LIST, ROUTER, MODAL, NAV, BTN, INP, SEL, SW, TXT, IMG, ICON, PROG, RING, CANVAS). Compose complex widgets via #CMP/#USE or native #EXT widgets. All base primitives support optional `visible` (strict bool) and `tooltip` (str / #S_str / #C_str with interpolation and `{item.*}` inside LIST).",
            "Use #C_<id> for derived values instead of manually syncing signals across handlers, and #ACT_<id> + RUN(...) for shared mutations.",
            "Strict booleans: MODAL, SW, `visible`, and `if` guards require `bool` expressions (never `0`/`1`).",
            "Frontend/Desktop/Mobile apps consuming external REST APIs MUST use #SRV_api:REMOTE[...] directly — NEVER create a local #SRV:HTTP backend as a proxy/BFF. Local or compute-only desktop apps omit #SRV completely.",
            "Never spin up multiple #SRV servers for multiple screens; use ROUTER + @tap->NAV(#N_screen) (with no #SRV for local apps, #SRV_api:REMOTE for external APIs, or one #SRV_main:HTTP only when building a custom backend).",
            "Every #N node with CALL(#API...) or an async #EXT call MUST declare an @err handler.",
            "UI must fit mobile (390x844) and desktop (1440x900) without E_UI_OVERFLOW.",
            "Call aion_inspect_ext before using any #EXT method."
        ]
    })
}
