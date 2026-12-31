# AION UI, Reactive State, Components & Standard UI Kit (`references/ui_and_state.md`)

Read this reference when building or modifying UI screens, layouts, `#S`/`#C`/`#ACT`/`#CMP`/`#THEME`, `#USE "aion/ui"`, `CANVAS`, `LIST`, `ROUTER`, client media/files, or `#TEST:UI`.

## 1. Reactive State (`#S`), Computed Signals (`#C`), and Actions (`#ACT`)
```aion
#S_total:i32 = 10
#S_left:i32 = 10
#S_running:bool = false
#S_token:str = "" @sensitive
#S_items:list<#M_Item> = [] @persist
#C_pct:f64 = #S_left * 100 / #S_total
#C_name:str = #S_nick ?? "Anon"

#ACT_reset {
  #S_running = false;
  #S_left = #S_total
}

#ACT_select(id:str, tab:#E_Tab) {
  #S_sel = id;
  #S_tab = tab
}
```
- **`#C_*` computed signals:** read-only, auto-recomputed on dependency changes; assigning emits `E_READONLY_SIGNAL`.
- **`#ACT_*` actions:** support optional typed parameters invoked via `RUN(#ACT_reset)` or `RUN(#ACT_select, item.id, #E_Tab.Detail)`, local `let` / `let mut`, reassignment, `if`/`else`, and `for item [, idx] in <list_expr> { ... }` loops without intermediate re-renders or JS↔WASM crossings. Writing `"{#S_var}"` inside non-template action strings emits `W_UNINTERPOLATED_STRING` (use `TO_STR(...)` + `+`).
- **Null-coalescing:** `opt<T>` cannot be assigned directly to `T`; unwrap with `??`.
- **Persistence (`@persist`):** strictly opt-in across Web (`localStorage`, >256 KB spilled to `IndexedDB`), Android (`SharedPreferences`), and iOS (`UserDefaults`). Unmarked `#S_*` stay in memory.
- **Sensitive signals (`@sensitive`):** credentials/tokens/passwords/PINs. Combining `@sensitive` + `@persist` emits `E_SENSITIVE_PERSIST`; unmarked sensitive names emit `W_UNMARKED_SENSITIVE_SIGNAL`; interpolating in `TOAST`/`NOTIFY` emits `W_SENSITIVE_EXPOSURE`. Live debug views mask `@sensitive` values (`••••••••`).

## 2. Design Tokens (`#THEME`), Flat Components (`#CMP`), and Scoped Modules (`#USE`)
- **Theme tokens:** `#THEME[mode:#S_dark]{primary:#2563EB | #60A5FA, surface:#FFFFFF | #1E293B, text:#0F172A | #F8FAFC}`. Reference as `theme.primary`, `theme.surface`, `theme.text` (checked via `E_UNKNOWN_THEME_TOKEN`).
- **Flat components (`#CMP`):**
  ```aion
  #CMP_StatBadge(label:str, value:str, accent:str = #2563EB) {
    #N_box:FLEX[dir:col, justify:center, align:center, gap:4, pad:10, bg:#FFFFFF, r:10, w:150, h:64]{#N_lbl, #N_val}
    #N_lbl:TXT[size:12, weight:600, color:#64748B]{"{label}"}
    #N_val:TXT[size:18, weight:700, color:accent]{"{value}"}
  }
  ```
  - Supports default parameter values, `#SLOT` (forwards instance children or `SEL` options), optional named `#SLOT_<param>` slots bound via `NodeRef` props (e.g. `footer:#N_footer`, omitted when defaulted to `""`), and automatic `@change` forwarding to single inner `INP`/`SEL`/`SW`.
  - Instantiate flat: `#N_b1:CMP_StatBadge[label:"Left", value:"{#S_left}s", accent:#22C55E]`.
  - Parameter interpolation inside text templates (`"{param}"`, `UiBody::Options`, and `UiArg::Str` props such as `tooltip`) expands literals, `#S_*`/`#C_*` refs (`{#S_x}`), member paths (`item.field`, `item.profile.avatar_url`, `#S_user.name`), and simple std calls (`{FN(...)}`). Unsupported complex expressions (e.g. binary/ternary) emit `E_UNSUPPORTED_CMP_TEMPLATE_EXPR`.
- **Includes & Scoped Flat Modules:**
  - `#USE "libs/my_components.aion"` — unscoped flat include.
  - `#USE:<ns> "screens/pos.aion"` — deterministically prefixes internal IDs (`#N_*`, `#S_*`, `#C_*`, `#ACT_*`, `#M_*`, `#E_*`, `#API_*`, `#FN_*`, `#TEST_*`) with `<ns>_` while leaving shared global references untouched.

## 3. Built-in Standard UI Library (`#USE "aion/ui"`)
Opt-in pure-AION `#CMP_*` kit shipped inside the `aion` binary (zero download, omitted in backend/CLI projects):
- **Buttons:** `UiBtn`, `UiBtnTonal`, `UiBtnOutlined`, `UiBtnGhost`, `UiBtnDanger`, `UiBtnGradient`, `UiIconBtn`, `UiFab` (`hover_bg`, `disabled`, `bg`, `color`, `r`, `w`, `h`).
- **Inputs & Selectors:** `UiTextField`, `UiOutlinedField` (floating `label` + `focus_border`), `UiDateField` (`INP[type:date]` with Material calendar/native picker, `format`, `display_format`, `locale`, `first_day`, `min`/`max`, `clearable`, `disabled`, `picker_mode`, `@change`), `UiSliderField` (`INP[type:range, min, max, step]`), `UiDropdown`, `UiSearchSelect` (dynamic `options:#S_list`), `UiSwitchTile`.
- **Chips, Badges & Feedback:** `UiChip`, `UiIconChip`, `UiBadge`, `UiAlert`, `UiAvatar`.
- **Surfaces, Layout & Dialogs:** `UiAppBar`, `UiBottomNav`, `UiPage` (fluid `w:100%, max_w:960, center:true, pad_mobile:16, pad_desktop:24, scroll:true`), `UiCenteredView`, `UiSectionCard` (`actions` slot), `UiFormRow` (2-col desktop / 1-col mobile), `UiModalForm` (scrollable body + `footer` slot), `UiResponsiveRow`, `UiKpiGrid`, `UiCardGrid` (virtualized `LIST`), `UiCard`, `UiStatCard`, `UiListTile`, `UiAccordion`, `UiEmptyState`, `UiDialog`, `UiBottomSheet` (`MODAL[sheet:bottom, anim:fade]`), `UiDrawer` (`MODAL[sheet:right, anim:fade]`), `UiDivider`, `UiSpacer`.
- **Desktop Workspace:** `UiSidebar` (`title`, `logo:#N_logo`, `footer:#N_footer`, `justify:start|space_between`, `w_desktop:240, w_mobile:100%, scroll:true`), `UiToolbar` (`wrap:true`), `UiTabs` (`wrap:true`), `UiDataTable` (elevated scrollable table surface + `scroll_x:true` + `#SLOT`).

## 4. Detailed Primitive Properties (16 Frozen Base Primitives)
Always use canonical `key:value` syntax (legacy positional tuples emit `W_POSITIONAL_UI_ARGS`):
- **`FLEX`:** `dir`, `dir_mobile`, `dir_tablet`, `dir_desktop`, `cols`, `cols_mobile`, `cols_tablet`, `cols_desktop`, `stack:true`, `top`/`right`/`bottom`/`left`/`z`, `justify`, `align`, `gap`, `pad`, `pad_x`, `pad_y`, `pad_mobile`, `pad_tablet`, `pad_desktop`, `center:true`, `scroll`, `scroll_x:true`, `min_w`, `bg`, `bg_end`, `grad_dir:row|col|diag`, `r`, `border`, `border_w`, `shadow:none|sm|md|lg`, `opacity`, `blur`, `anim:none|fade|slide_up|slide_left|scale`, `anim_ms`, `skeleton:#S_bool`, `w`, `h`, `w_mobile`, `w_tablet`, `w_desktop`, `wrap`, `max_w`, `grow`, `title` (updates `document.title` when used as a `ROUTER` screen). Tablet breakpoint: `600px..1100px`. Web/Desktop render `ROOT`, `FLEX`, `LIST`, `NAV`, `ROUTER`, and `MODAL` with native CSS Flex/Grid (no rigid `sx`/`sy` scaling); explicit insets (`top`/`right`/`bottom`/`left`/`z`) opt into `position: absolute`. **Row vs column container width parity (Web/Desktop, Taffy, Android `WRAP_CONTENT`, iOS `HStack`):** when `w:` and `grow:` are omitted, containers inside `dir:col` default to `100%` width; inside `dir:row` (non-grid), `FLEX` and `NAV` size intrinsically (`width: auto`, `flex-shrink: 0`, or `flex-shrink: 1; min-width: 0` when `wrap`/`scroll`/`scroll_x` is set), while `LIST` and `ROUTER` expand to fill remaining row space (`flex: 1 1 0; min-width: 0`, taking `100%` when sole child and remaining width alongside siblings). Aesthetic lints: `W_UI_FLUSH_TO_EDGE`, `W_UI_UNCENTERED_MAX_W`, `W_UI_ROW_UNALIGNED`, `W_UI_ZERO_GAP_CONTROLS`. Never use `ROOT` as a card/dialog container.
- **`MODAL`:** `open:#S_bool`, `sheet:center|bottom|right`, `anim:none|fade|slide_up|slide_left|scale`, `anim_ms`. Child `FLEX` dialogs without explicit `h:` in `sheet:center` and `sheet:bottom` size automatically to their wrapped content via CSS flow layout (`height: auto`, dynamic reflow, no fixed `h:` or forced internal scroll; falls back to viewport-bounded scroll only if content exceeds viewport height). `sheet:right` drawers fill viewport height by default.
- **`BTN`:** `border`, `border_w`, `focus_border`, `shadow:none|sm|md|lg`, `hover_bg`, `active_bg`, `bg_end`, `grad_dir`, `disabled:#S_bool`, `opacity`, `pad_x`, `pad_y`, reactive colors (`bg:#C_tab_bg`, `bg:theme.primary`). When `w`/`w_mobile`/`w_tablet`/`w_desktop` (and positional `w`) are omitted, `BTN` sizes intrinsically (`width: auto`, `box-sizing: border-box`, `flex-shrink: 0` unless `grow:` is set) in both Taffy (with `pad_x`/`pad_y`) and Web/Desktop (including `LIST` rows), preventing false `E_UI_OVERFLOW` and text/icon clipping.
- **`IMG`:** `w`, `h`, `r`, `fit:cover|contain`, `alt:"..."`, `grow`, `max_w`, `w_mobile`/`w_tablet`/`w_desktop`, `skeleton:#S_bool`, `visible`. Fully supported inside `LIST` row templates (`renderDynamicNode`) with `itemCtx` interpolation for `src`, `alt`, `tooltip`, and `visible:item.*`/`visible:!item.*` (auto-hides on empty `src` or `onerror` for clean initials-avatar fallbacks).
- **Accessibility & Tooltips (optional, validated by `aion-checker`):** `TXT[role:h1|h2|h3|h4|p|label]` (semantic tag; `for:#N_input` on `role:"label"` binds `<label for>`), `IMG[alt:"..."]` (missing `alt` emits non-blocking `W_A11Y_MISSING_ALT`), `aria_label:"..."` on `BTN`/`INP`/`SEL`/`SW`, and universal `tooltip:"..."` (supports `{#S_*}`, `{#C_*}`, `{item.*}`, or `#S_str`; sets `title`, fallback `aria-label`, and renders a theme-aware floating `.aion-tooltip` on `hover`/`focus-visible` auto-placed above or below based on viewport space in both static nodes and `LIST` rows). `aion/ui` `UiTextField`, `UiDateField`, `UiDropdown` link label→control automatically.
- **`TXT`:** `wrap:true`, `ellipsis:true`, `align:left|center|right`, `letter_spacing`, `line_height`, `italic:true`, `underline:true`, `strike:true`, `opacity`, `w`, `max_w`, `w_mobile`, `w_desktop`, dotted interpolations (`{#S_dash.total_active_modules}`), Proto3 missing-field safety (`{item.campo}` / `{item.campo ?? 0}`), inline pure formatters (`{FMT_MONEY(item.total ?? 0.0, "$")}`, `{ROUND(item.pct ?? 0.0, 1)}%`).
- **`INP`:** `type:password|email|number|date|time|datetime|range|color`, `multiline:true`, `disabled:#S_bool`, `color`, `placeholder_color`, `border`, `focus_border`, `label:"..."` (floating label), `debounce_ms:150`, `visible:#S_bool`. For `type:date`: `format:"YYYY-MM-DD"|"d/M/YYYY"|"DD/MM/YYYY"` (stored in `bind`, default `"YYYY-MM-DD"`), `display_format:"..."`, `locale:"es-MX"`, `first_day:0|1`, `min:"..."|#S_str`, `max:"..."|#S_str`, `clearable:true|false`, `picker_mode:"calendar"|"native"` (default `"calendar"` Material popover/modal in Web/Desktop, `DatePickerDialog` on Android, graphical `UIDatePicker` sheet on iOS; empty or `"01/01/1970"` displays placeholder).
  ```aion
  #N_inp_del:INP[
    w:100%, h:42, r:8, type:date,
    format:"d/M/YYYY", display_format:"DD/MM/YYYY",
    locale:"es-MX", first_day:1,
    min:#S_min_date, max:#S_max_date,
    clearable:true, disabled:#C_readonly,
    bg:theme.input_bg, color:theme.text, placeholder_color:theme.text_muted,
    border:theme.border, focus_border:theme.accent,
    bind:#S_delivery_date
  ]{"Seleccionar fecha"} @change->RUN(#ACT_on_delivery_date)
  ```
  - In `aion_sim` and `#TEST:UI`, `change #N_inp_del = "29/12/2026"` validates `format` and `min`/`max`, updates `bind`, and triggers `@change`; `change #N_inp_del = ""` clears the date; changes are ignored while `disabled` is `true`. Use `PARSE_DATE(value, fmt?) -> ts` to parse localized date strings into UTC epoch ms (`0` on empty/invalid input).
- **`SEL`:** `bind:#S_bound`, `options:#S_list?`, `value_field:"id"?`, `label_field:"name"?`, `searchable:true?`, `placeholder`, `color`, `border`, `visible:#S_bool`. Use `SEL` instead of faking dropdowns with `BTN` + `ROUTER`.
- **`LIST`:** `dir:col|row`, `gap`, `bind:#S_list?`, `noscroll:true?`, `snap`, `wrap`, `swipe_start:#N_actions`, `swipe_end:#N_actions`, `reorderable:true?`, `drag_handle:true?`, `@reorder->...` (exposes `from:i32`, `to:i32`, `item`, `index`; auto-updates mutable `bind:#S_list` when omitted), `@end_reached->...`. Exposes `{item.field}` and `index`. When `reorderable:true`, renders a visible `=` drag handle (with `touch-action: none` for mouse/pointer/touch drag), floating insertion indicator, edge auto-scroll, and `Alt+Arrow` keyboard reorder; `drag_handle:true` restricts drag initiation to the handle so row body scrolls/taps normally. Simulates headlessly in `aion_sim` with `{ "reorder": "#N_list", "from": 0, "to": 2 }`. Uses virtualized windowing with `overscroll-behavior: auto` so scroll chains naturally to parent scrollable containers.
  ```aion
  #N_tasks:LIST[dir:col, gap:8, bind:#S_tasks, reorderable:true, drag_handle:true, h:400]{#N_task_row} @reorder->RUN(#ACT_move_task, from, to)
  ```
- **`ICON`:** ~65 built-in 24×24 stroke SVGs (`home`, `menu`, `back`, `add`, `edit`, `trash`, `search`, `settings`, `play`, `pause`, `stop`, `clock`, `timer`, `user`, `bell`, `star`, `heart`, `wallet`, `chart`, etc.) or external `#EXT` packs (`"pack:name"`).
- **`CANVAS`:** `bind:#S_cmds:list<map<str,any>>`, `@tap`/`@drag`/`@hover` expose `item.x`, `item.y`. Valid `op:` schemas: `rect`, `circle`, `arc`, `line`, `path`, `text`, `pixel`, `pixels` (`E_CANVAS_*` on mismatch). Resizes reactively in HiDPI via `ResizeObserver` on Web/Desktop.
- **Web runtime, reconciler, accessibility & PWA:** single shared JS/CSS core (`templates/web_runtime/`), externalized in `build web` as `aion_runtime.js` + `aion_runtime.css` (`?v={cache_tag}`, precached in `sw.js`). Incremental DOM reconciler (`mountedNodes`) patches nodes in place (supporting `#S*`/`#C*` incl. `#S0`/`#C0` and surgical `visible:`/`MODAL` mount/unmount without `stage.innerHTML = ''`), preserving input focus and sibling identity. Dynamic `LIST` row rendering (`renderDynamicNode`) shares `applyResponsiveFlexLayout` with top-level containers so nested `FLEX` supports `cols_*` (CSS Grid), `dir_*`, `wrap`, and `pad_*`, renders `IMG` with `itemCtx` + empty/`onerror` hiding, and sizes `BTN` without explicit `w:` as `width: auto`. `MODAL` always mounts directly on `#stage` as a `position: fixed; inset: 0` overlay (never nested inside a `flowParent`). `SEL` popover options keep `flex-shrink: 0` for smooth vertical scrolling. `#THEME` token `accent` automatically syncs `:root` `--aion-focus-ring` (for focus rings and `LIST` reorder `.aion-drop-indicator`) on init and mode changes. Auto-emits `manifest.webmanifest`, offline `sw.js`, ARIA (`role="dialog"` + focus trap on `MODAL`, `role="navigation"` on `NAV`, `role="switch"` on `SW`, `role="listbox"` on `LIST`), and optional `sourceMap` + `aionReportError` hook. `ROUTER` syncs URL hash or History API path (`routing = "hash" | "history"` in `aion.toml`) + query params and updates `document.title` from `FLEX[title:"..."]` (falling back to `appName`, never to internal screen IDs).
- **Mobile runtime parity (Android & iOS):** diffed/recycled `LIST` with stable keys (`rowViewCache` / `aionItemStableKey` on Android, `itemStableKey` in `LazyVStack`/`LazyHStack` on iOS), topological `#C_*` dependency graph (`buildComputedGraph`), granular Combine subscriptions on iOS (`PassthroughSubject` per signal), debounced dirty-tracked `@persist` (250 ms, `SharedPreferences` / `UserDefaults`), fluid native containers (`LinearLayout` on Android; `AionFluidNodeView` with `VStack`/`HStack`/`ScrollView` on iOS, `ZStack` only for `MODAL`/overlays), native a11y (`setContentDescription`/`setAccessibilityHeading`/`setLabelFor` and `.accessibilityLabel`/`.accessibilityAddTraits(.isHeader)`), `aionT` i18n dictionary, `IMG` `LruCache` + disk + `inSampleSize` (Android), `OnBackInvokedDispatcher` (API 33+), async `on_401` retry (iOS), and Share Sheet export (`MediaStore.Downloads` + `ACTION_SEND` / `UIActivityViewController`).

## 5. Multi-Screen Navigation Pattern (`ROUTER`)
Never create multiple `#SRV` servers or `.aion` apps for separate screens:
```aion
#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:#F8FAFC]{#N_shell}
#N_shell:FLEX[dir:col, justify:start, align:stretch, gap:0]{#N_nav, #N_router}
#N_nav:NAV[w:100%, h:56, bg:#0F172A]{#N_tab_budget, #N_tab_cards}
#N_router:ROUTER[initial:#N_scr_budget]{#N_scr_budget, #N_scr_cards}
#N_tab_budget:BTN[w:120, h:36, r:6, bg:#2563EB]{#N_lbl_budget} @tap->NAV(#N_scr_budget)
#N_tab_cards:BTN[w:120, h:36, r:6, bg:#334155]{#N_lbl_cards} @tap->NAV(#N_scr_cards)
#N_lbl_budget:TXT[size:14, weight:600, color:#FFFFFF]{"Presupuesto"}
#N_lbl_cards:TXT[size:14, weight:600, color:#FFFFFF]{"Tarjetas"}
#N_scr_budget:FLEX[dir:col, justify:start, align:center, gap:16, pad:16]{#N_title_budget}
#N_title_budget:TXT[size:20, weight:700, color:#0F172A]{"Pantalla Presupuesto"}
#N_scr_cards:FLEX[dir:col, justify:start, align:center, gap:16, pad:16]{#N_title_cards}
#N_title_cards:TXT[size:20, weight:700, color:#0F172A]{"Pantalla Tarjetas"}
```

## 6. Event Handlers, UI `aion/std` Helpers & Client Media
- Multiple handlers per event execute in order: `@tap->#S_a=1 @tap->#S_b=2 @tap->TOAST("OK")`.
- Sequential `CALL(...)`: on failure, `@err` runs (exposing `err.status`, `err.body`, `err.message`) and remaining chained actions abort.
- Lifecycle & timers: `@init`, `@loading`, `@err`, `@tap`, `@change`, `@drag`, `@hover`, `@end_reached`, `@reorder`, `@online`, `@offline`, `@tick` (1000ms), `@tick500` (500ms).
- Strict `bool` guards & atomic blocks: `@tick if #S_running && #S_left == 0 -> { BEEP(); NOTIFY("Done", "0s"); #S_running=false }`.
- Conditional visibility: `visible:#S_bool`, `visible:#C_bool`, or per-row expression (`visible:item.uid != #S_uid`).
- **List mutations & lookups:** `PUSH(#S_list, obj)`, `SETAT(#S_list, idx, obj)`, `REMOVE(#S_list, idx)`, `UPDATE_WHERE(#S_list, "id", item.id, {done:true, qty:cur.qty + 1})` (exposes `cur`), `REMOVE_WHERE(#S_list, "done", true)`, `TOGGLE_ITEM(#S_list, val)`, `MAP_SET(#S_map, key, val)` **only mutate global `#S_*` signals** — never local `let mut` variables (passing a local variable emits `E_MUTATION_TARGET_NOT_SIGNAL`; for local `let mut` lists use `x = LIST_PUSH(x, item)` or push directly into `#S_*`). Lookups: `FIND(#S_list, "field", val)`, `AT(#S_list, idx)`.
- **Pure UI/Computed helpers:** `cond ? a : b`, arithmetic (`+`, `-`, `*`, `/`, `%` with safe `% 0 -> 0`), `SUM`, `SUM_WHERE`, `COUNT`, `COUNT_WHERE`, `FILTER`, `FILTER_CONTAINS`, `SORT_BY`, `MIN`, `MAX`, `CLAMP`, `ABS`, `FLOOR`, `CEIL`, `ROUND`, `TO_INT`, `TO_FLOAT`, `TO_STR`, `TRIM`, `LOWER`, `UPPER`, `LEN`, `CONTAINS`, `MAP_GET`, `JSON_PARSE(raw: str, #M_Model?) -> any` (safe: returns `{}` on empty/invalid JSON), `JSON_STRINGIFY(val: any) -> str` (UTF-8, returns `"null"` on `null`/undefined), `FMT_TIME(secs)`, `FMT_MONEY(amt, sym?)`, `FMT_DATE(iso_or_ts, fmt?)`, `PARSE_DATE(value, fmt?) -> ts` (returns `0` on empty/invalid input), `CLIPBOARD(text)`, `UID()`, `NOW()`, `MODULE_LOADED(name: str) -> bool`. `TXT` supports `grow` (with `flex_grow` + `min_width: 0`). `RING` supports `color` (alias of `fill`), `label`, and `item.<field>` inside `LIST`. `aion_sim` / `aion preview` accept `now` / `--now` (ms or ISO-8601) for deterministic `NOW()`.
- **Deferred modules & lazy routing:** Declare `#USE_DEFERRED:<alias> "libs/<mod>.aion" entry:#N_scr_<mod> [depends:[...]]` with `ROUTER[initial:#N_home, deferred:true]`. Load via `LOAD_MODULE("alias")` or auto-load on `NAV(#N_scr_<mod>)` (both require `@err`). Top-level `MODAL` nodes inside deferred modules register automatically when the chunk mounts. Purge all loaded chunks in memory on logout/tenant switch via `UNLOAD_MODULES()` or `UNLOAD_MODULE("alias")`.
- **Client media & files:** `PICK_FILE(accept?) -> map<str,any>`, `PICK_FILES(accept?) -> list<map<str,any>>` (`{ name, mime, bytes }`), `CANVAS_TO_PNG(#N_canvas) -> bytes`, `DOWNLOAD(data, filename?, mime?)`, `BASE64_ENCODE(data: bytes|str) -> str` (RFC 4648 with `=` padding), `BASE64_DECODE(b64: str) -> bytes` (tolerates whitespace/missing padding, returns empty `bytes` on invalid input).

## 7. Native UI Tests (`#TEST:UI`) & Declarative Effect Handlers (`provide`)
```aion
#TEST_flow:UI {
  provide clock "2026-06-15T12:00:00Z"
  provide fs "notes/demo.txt" => "hola"
  provide ext_once "pay.charge" => { ok: true, id: "tx_1" }
  provide ext "pay.charge" => { ok: true, id: "tx_default" }
  tap #N_btn
  change #N_inp = "Ana"
  assert #S_ok
}
```
- Leading `provide clock` (ISO-8601 or Unix ms), `provide fs "path" => "content"`, `provide ext "alias.fn" => <expr>` (sticky), and `provide ext_once "alias.fn" => <expr>` (FIFO queue, supports `{ "$err": "msg" }`) are pre-applied before initial `#S`/`#C` evaluation and `@init`.
- All `provide` targets and types are statically checked by `aion-checker` (`E_INVALID_EXT_TARGET`, `E_UNKNOWN_EXT_ALIAS`, `E_UNKNOWN_EXT_FN`, `E_INVALID_PROP`).
- **Property-based tests (`#TEST_*:PROP`) with automatic shrinking:**
  ```aion
  #TEST_clamp_invariant:PROP[cases:64, seed:42] {
    forall delta:i32[min:-100, max:100], mode:#E_Mode, flag:bool
    run #ACT_apply(delta, mode, flag)
    assert #S_val >= 0 && #S_val <= 100
  }
  ```
  - Generates deterministic inputs (SplitMix64 PRNG, boundary values first) for `i32`, `u32`, `i64`, `u64`, `f64`, `bool`, `str` (`min_len`/`max_len`), and `#E_*` enums; respects `[min:..., max:...]` constraints.
  - On failure, automatically shrinks the failing assignment to the minimal counterexample and reports `counterexample`, `shrink_steps`, `cases`, and `seed`.
- Run with `aion test <file.aion>` (or MCP `aion_test`).
