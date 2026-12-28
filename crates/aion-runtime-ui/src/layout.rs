use std::collections::{BTreeMap, HashMap, HashSet};

use aion_ast::{BinaryOp, Expr, ExprKind, NodeId, NodeKind, Program, UiArg, UiBody, UiNode};
use serde::{Deserialize, Serialize};
use taffy::prelude::*;
use taffy::{Overflow, Point};

use crate::signals::{SignalStore, SignalValue};
use crate::UiError;

/// Standard target viewport dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Viewport {
    pub name: &'static str,
    pub width: f32,
    pub height: f32,
}

impl Viewport {
    pub const MOBILE: Self = Self {
        name: "mobile",
        width: 390.0,
        height: 844.0,
    };

    pub const TABLET: Self = Self {
        name: "tablet",
        width: 834.0,
        height: 1194.0,
    };

    pub const DESKTOP: Self = Self {
        name: "desktop",
        width: 1440.0,
        height: 900.0,
    };

    pub const fn custom(name: &'static str, width: f32, height: f32) -> Self {
        Self {
            name,
            width,
            height,
        }
    }
}

/// Computed absolute layout rectangle for a `#N` node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutBox {
    pub node_id: NodeId,
    pub widget: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub parent: Option<NodeId>,
    pub scrollable: bool,
    pub scroll_x: bool,
}

/// Overflow violation detected when a child exceeds its non-scrollable container or viewport.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverflowIssue {
    pub child_id: NodeId,
    pub parent_id: Option<NodeId>,
    pub viewport_name: String,
    pub container_width: f32,
    pub container_height: f32,
    pub child_width: f32,
    pub child_height: f32,
    pub axis: String,
}

/// Computed layout tree for an AION program at a given [`Viewport`].
#[derive(Debug, Clone, Serialize)]
pub struct LayoutTree {
    pub viewport: Viewport,
    pub roots: Vec<NodeId>,
    pub boxes: BTreeMap<NodeId, LayoutBox>,
    pub paint_order: Vec<NodeId>,
}

impl LayoutTree {
    pub fn get(&self, id: &NodeId) -> Option<&LayoutBox> {
        self.boxes.get(id)
    }

    /// Detects horizontal or vertical overflows of children exceeding non-scrollable parents
    /// or exceeding the viewport bounds.
    pub fn detect_overflows(&self) -> Vec<OverflowIssue> {
        const EPS: f32 = 0.5;
        let mut issues = Vec::new();

        let has_scrollable_ancestor = |node_id: &NodeId| -> bool {
            let mut cur = self.boxes.get(node_id).and_then(|bx| bx.parent.as_ref());
            while let Some(pid) = cur {
                if let Some(pbox) = self.boxes.get(pid) {
                    if pbox.scrollable {
                        return true;
                    }
                    cur = pbox.parent.as_ref();
                } else {
                    break;
                }
            }
            false
        };

        let has_scroll_x_ancestor = |node_id: &NodeId| -> bool {
            let mut cur = self.boxes.get(node_id).and_then(|bx| bx.parent.as_ref());
            while let Some(pid) = cur {
                if let Some(pbox) = self.boxes.get(pid) {
                    if pbox.scroll_x {
                        return true;
                    }
                    cur = pbox.parent.as_ref();
                } else {
                    break;
                }
            }
            false
        };

        for b in self.boxes.values() {
            let in_scrollable_subtree = has_scrollable_ancestor(&b.node_id);
            let in_scroll_x_subtree = has_scroll_x_ancestor(&b.node_id);

            if let Some(parent_id) = &b.parent {
                if let Some(parent) = self.boxes.get(parent_id) {
                    if parent.scrollable {
                        continue;
                    }
                    let horiz_overflow = !parent.scroll_x
                        && (b.width > parent.width + EPS
                            || b.x < parent.x - EPS
                            || (b.x + b.width) > (parent.x + parent.width + EPS));
                    let vert_overflow = b.height > parent.height + EPS
                        || b.y < parent.y - EPS
                        || (b.y + b.height) > (parent.y + parent.height + EPS);

                    if horiz_overflow || vert_overflow {
                        let axis = match (horiz_overflow, vert_overflow) {
                            (true, true) => "both",
                            (true, false) => "horizontal",
                            (false, true) => "vertical",
                            (false, false) => unreachable!(),
                        };
                        issues.push(OverflowIssue {
                            child_id: b.node_id.clone(),
                            parent_id: Some(parent_id.clone()),
                            viewport_name: self.viewport.name.to_string(),
                            container_width: parent.width,
                            container_height: parent.height,
                            child_width: b.width,
                            child_height: b.height,
                            axis: axis.to_string(),
                        });
                        continue;
                    }
                }
            }

            // Root-level / viewport bounds check.
            // Scrollable containers (`FLEX[scroll:true]` or `LIST`) and their descendants are
            // allowed to extend beyond the viewport height (vertical scrolling) without false E_UI_OVERFLOW.
            // Horizontally scrollable containers (`FLEX[scroll_x:true]`) allow horizontal overflow.
            let horiz_vp = !in_scroll_x_subtree
                && !b.scroll_x
                && (b.width > self.viewport.width + EPS
                    || (b.x + b.width) > self.viewport.width + EPS);
            let vert_vp = !in_scrollable_subtree
                && !b.scrollable
                && (b.height > self.viewport.height + EPS
                    || (b.y + b.height) > self.viewport.height + EPS);
            if horiz_vp || vert_vp {
                let axis = match (horiz_vp, vert_vp) {
                    (true, true) => "both",
                    (true, false) => "horizontal",
                    (false, true) => "vertical",
                    (false, false) => unreachable!(),
                };
                issues.push(OverflowIssue {
                    child_id: b.node_id.clone(),
                    parent_id: None,
                    viewport_name: self.viewport.name.to_string(),
                    container_width: self.viewport.width,
                    container_height: self.viewport.height,
                    child_width: b.width,
                    child_height: b.height,
                    axis: axis.to_string(),
                });
            }
        }

        issues
    }
}

/// Translates `#N` nodes (`ROOT`, `FLEX`, `TXT`, `BTN`) into a `taffy` layout tree
/// and computes absolute `(x, y, width, height)` boxes for `viewport`.
pub fn compute_layout(
    program: &Program,
    viewport: Viewport,
    signals: Option<&SignalStore>,
) -> Result<LayoutTree, UiError> {
    let mut ui_nodes: HashMap<NodeId, &UiNode> = HashMap::new();
    let mut ui_order: Vec<NodeId> = Vec::new();
    let mut referenced_children: HashSet<NodeId> = HashSet::new();

    for node in &program.nodes {
        if let NodeKind::Ui(ui) = &node.kind {
            ui_nodes.insert(node.id.clone(), ui);
            ui_order.push(node.id.clone());
            if let UiBody::Children(children) = &ui.body {
                for ch in children {
                    referenced_children.insert(ch.clone());
                }
            }
            // Swipe action panels are rendered per row by each runtime, not laid out as roots.
            if ui.widget == "LIST" {
                referenced_children.extend(ui.swipe_start().cloned());
                referenced_children.extend(ui.swipe_end().cloned());
            }
        }
    }

    let roots: Vec<NodeId> = ui_order
        .iter()
        .filter(|id| !referenced_children.contains(*id))
        .cloned()
        .collect();

    let mut taffy: TaffyTree<()> = TaffyTree::new();
    let mut id_to_taffy: HashMap<NodeId, taffy::NodeId> = HashMap::new();
    let mut parent_map: HashMap<NodeId, NodeId> = HashMap::new();
    let mut scrollable_map: HashMap<NodeId, bool> = HashMap::new();
    let mut scroll_x_map: HashMap<NodeId, bool> = HashMap::new();
    let mut visiting: HashSet<NodeId> = HashSet::new();

    #[allow(clippy::too_many_arguments)]
    fn build_node(
        node_id: &NodeId,
        ui_nodes: &HashMap<NodeId, &UiNode>,
        signals: Option<&SignalStore>,
        viewport: Viewport,
        taffy: &mut TaffyTree<()>,
        id_to_taffy: &mut HashMap<NodeId, taffy::NodeId>,
        parent_map: &mut HashMap<NodeId, NodeId>,
        scrollable_map: &mut HashMap<NodeId, bool>,
        scroll_x_map: &mut HashMap<NodeId, bool>,
        visiting: &mut HashSet<NodeId>,
    ) -> Result<Option<taffy::NodeId>, UiError> {
        if let Some(&existing) = id_to_taffy.get(node_id) {
            return Ok(Some(existing));
        }
        if !visiting.insert(node_id.clone()) {
            return Err(UiError::CircularLayout(node_id.clone()));
        }

        let Some(ui) = ui_nodes.get(node_id) else {
            visiting.remove(node_id);
            return Ok(None);
        };

        let mut child_taffy_ids = Vec::new();
        let mut child_pairs: Vec<(NodeId, taffy::NodeId)> = Vec::new();
        if let UiBody::Children(children) = &ui.body {
            for ch in children {
                parent_map.insert(ch.clone(), node_id.clone());
                if let Some(ch_tid) = build_node(
                    ch,
                    ui_nodes,
                    signals,
                    viewport,
                    taffy,
                    id_to_taffy,
                    parent_map,
                    scrollable_map,
                    scroll_x_map,
                    visiting,
                )? {
                    child_taffy_ids.push(ch_tid);
                    child_pairs.push((ch.clone(), ch_tid));
                }
            }
        }

        let (mut style, scrollable) = ui_node_to_style(ui, signals, viewport);
        if child_pairs.len() >= 2 && matches!(ui.widget.as_str(), "ROOT" | "FLEX" | "LIST") {
            let is_row = matches!(style.flex_direction, FlexDirection::Row | FlexDirection::RowReverse);
            collapse_exclusive_visible_siblings(&child_pairs, ui_nodes, taffy, is_row);
        }
        let is_scroll_x = ui.widget == "FLEX" && ui.has_flag("scroll_x");
        let parent_ui = parent_map
            .get(node_id)
            .and_then(|pid| ui_nodes.get(pid))
            .copied();
        let parent_widget = parent_ui.map(|p| p.widget.as_str());
        // Direct children of a ROUTER are overlaid full-size screens so all screens
        // are statically checked for overflow without stacking vertically.
        if parent_widget == Some("ROUTER") {
            style.position = Position::Absolute;
            style.inset = Rect {
                left: length(0.0_f32),
                right: length(0.0_f32),
                top: length(0.0_f32),
                bottom: length(0.0_f32),
            };
        }
        // ROUTER nested inside a FLEX (e.g. persistent sidebar + ROUTER in FLEX[dir:row]
        // or top NAV + ROUTER in FLEX[dir:col]) must size along its parent's main axis
        // using available remaining space instead of forcing width/height 100% of the viewport.
        if ui.widget == "ROUTER" {
            let explicit_w = responsive_width(ui, None, viewport);
            let explicit_h = arg_as_dim(ui.get_named("h"));
            let explicit_grow = arg_as_f32(ui.get_named("grow"));
            let parent_is_row = parent_ui.map_or(false, |p| {
                if p.widget == "NAV" {
                    return true;
                }
                if p.widget != "FLEX" {
                    return false;
                }
                let dir_arg = responsive_named(p, "dir_mobile", "dir_tablet", "dir_desktop", viewport)
                    .or_else(|| p.get_arg("dir", 0));
                matches!(arg_as_ident(dir_arg), Some("h") | Some("row"))
            });
            let parent_is_col = matches!(parent_widget, Some("ROOT"))
                || (parent_widget == Some("FLEX") && !parent_is_row);

            if parent_is_row {
                let grow = explicit_grow.unwrap_or(if explicit_w.is_some() { 0.0 } else { 1.0 });
                style.flex_grow = grow;
                style.flex_shrink = if explicit_w.is_some() { 0.0 } else { 1.0 };
                style.size.width = explicit_w.unwrap_or_else(auto);
                if explicit_w.is_none() && grow > 0.0 {
                    style.flex_basis = length(0.0_f32);
                }
                style.size.height = explicit_h.unwrap_or_else(|| percent(1.0_f32));
            } else if parent_is_col {
                let grow = explicit_grow.unwrap_or(if explicit_h.is_some() { 0.0 } else { 1.0 });
                style.flex_grow = grow;
                style.flex_shrink = if explicit_h.is_some() { 0.0 } else { 1.0 };
                style.size.width = explicit_w.unwrap_or_else(|| percent(1.0_f32));
                style.size.height = explicit_h.unwrap_or_else(auto);
                if explicit_h.is_none() && grow > 0.0 {
                    style.flex_basis = length(0.0_f32);
                }
            }
        }
        // Nested FLEX nodes without an explicit `h:` should size to content (`auto`)
        // instead of forcing `height: 100%`, which previously stretched every sibling
        // card/header/list-row to equal fractions or full list height.
        // Inside MODAL, only `sheet:right` (full-height drawer) fills parent height;
        // `sheet:center` and `sheet:bottom` size to content (`auto`).
        if ui.widget == "FLEX" && ui.get_named("h").is_none() {
            let parent_is_right_modal = parent_widget == Some("MODAL")
                && matches!(
                    parent_ui.and_then(|p| p.get_arg("sheet", usize::MAX)),
                    Some(UiArg::Ident(s)) | Some(UiArg::Str(s)) if s == "right"
                );
            let fills_parent = matches!(parent_widget, None | Some("ROOT") | Some("ROUTER"))
                || parent_is_right_modal;
            if !fills_parent {
                style.size.height = auto();
                if scrollable && style.flex_grow == 0.0 && parent_widget != Some("MODAL") {
                    style.flex_grow = 1.0;
                }
            }
        }
        // Collapse height/width dynamically in Taffy when `visible` evaluates to `false`
        // (enables real accordions and conditional sections without empty gaps).
        if !is_ui_visible(ui, signals, viewport) {
            style.display = Display::None;
        }
        scrollable_map.insert(node_id.clone(), scrollable);
        scroll_x_map.insert(node_id.clone(), is_scroll_x);

        let tid = taffy
            .new_with_children(style, &child_taffy_ids)
            .map_err(|e| UiError::Layout(format!("taffy build failed for `{node_id}`: {e}")))?;
        id_to_taffy.insert(node_id.clone(), tid);
        visiting.remove(node_id);
        Ok(Some(tid))
    }

    let mut root_taffy_ids = Vec::new();
    for root in &roots {
        if let Some(tid) = build_node(
            root,
            &ui_nodes,
            signals,
            viewport,
            &mut taffy,
            &mut id_to_taffy,
            &mut parent_map,
            &mut scrollable_map,
            &mut scroll_x_map,
            &mut visiting,
        )? {
            root_taffy_ids.push((root.clone(), tid));
        }
    }

    let available = Size {
        width: AvailableSpace::Definite(viewport.width),
        height: AvailableSpace::Definite(viewport.height),
    };

    let mut boxes = BTreeMap::new();
    let mut paint_order = Vec::new();

    #[allow(clippy::too_many_arguments)]
    fn collect_boxes(
        node_id: &NodeId,
        offset_x: f32,
        offset_y: f32,
        ui_nodes: &HashMap<NodeId, &UiNode>,
        taffy: &TaffyTree<()>,
        id_to_taffy: &HashMap<NodeId, taffy::NodeId>,
        parent_map: &HashMap<NodeId, NodeId>,
        scrollable_map: &HashMap<NodeId, bool>,
        scroll_x_map: &HashMap<NodeId, bool>,
        boxes: &mut BTreeMap<NodeId, LayoutBox>,
        paint_order: &mut Vec<NodeId>,
    ) -> Result<(), UiError> {
        let Some(&tid) = id_to_taffy.get(node_id) else {
            return Ok(());
        };
        let layout = taffy
            .layout(tid)
            .map_err(|e| UiError::Layout(format!("taffy layout read failed: {e}")))?;
        let abs_x = offset_x + layout.location.x;
        let abs_y = offset_y + layout.location.y;
        let widget = ui_nodes
            .get(node_id)
            .map(|u| u.widget.clone())
            .unwrap_or_default();

        paint_order.push(node_id.clone());
        boxes.insert(
            node_id.clone(),
            LayoutBox {
                node_id: node_id.clone(),
                widget,
                x: abs_x,
                y: abs_y,
                width: layout.size.width,
                height: layout.size.height,
                parent: parent_map.get(node_id).cloned(),
                scrollable: scrollable_map.get(node_id).copied().unwrap_or(false),
                scroll_x: scroll_x_map.get(node_id).copied().unwrap_or(false),
            },
        );

        if let Some(ui) = ui_nodes.get(node_id) {
            if let UiBody::Children(children) = &ui.body {
                for ch in children {
                    collect_boxes(
                        ch,
                        abs_x,
                        abs_y,
                        ui_nodes,
                        taffy,
                        id_to_taffy,
                        parent_map,
                        scrollable_map,
                        scroll_x_map,
                        boxes,
                        paint_order,
                    )?;
                }
            }
        }
        Ok(())
    }

    for (root_id, tid) in root_taffy_ids {
        taffy
            .compute_layout(tid, available)
            .map_err(|e| UiError::Layout(format!("taffy compute_layout failed: {e}")))?;
        collect_boxes(
            &root_id,
            0.0,
            0.0,
            &ui_nodes,
            &taffy,
            &id_to_taffy,
            &parent_map,
            &scrollable_map,
            &scroll_x_map,
            &mut boxes,
            &mut paint_order,
        )?;
    }

    Ok(LayoutTree {
        viewport,
        roots,
        boxes,
        paint_order,
    })
}

fn responsive_named<'a>(ui: &'a UiNode, mobile: &str, tablet: &str, desktop: &str, viewport: Viewport) -> Option<&'a UiArg> {
    if viewport.width > 1100.0 {
        ui.get_named(desktop)
    } else if viewport.width >= 600.0 {
        ui.get_named(tablet).or_else(|| ui.get_named(desktop))
    } else {
        ui.get_named(mobile)
    }
}

fn responsive_width(ui: &UiNode, pos_index: Option<usize>, viewport: Viewport) -> Option<Dimension> {
    if let Some(d) = arg_as_dim(responsive_named(ui, "w_mobile", "w_tablet", "w_desktop", viewport)) {
        return Some(d);
    }
    match pos_index {
        Some(idx) => arg_as_dim(ui.get_arg("w", idx)),
        None => arg_as_dim(ui.get_named("w")),
    }
}

/// Replaces unresolved `{#S_obj.field}` or `{item.field}` placeholders with a realistic short
/// sample (6 chars) so `aion_check` does not overestimate `TXT` width from long template keys.
fn estimate_display_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        if let Some(close) = after.find('}') {
            let inner = &after[..close];
            if inner.starts_with("#S")
                || inner.starts_with("#C")
                || inner == "item"
                || inner.starts_with("item.")
            {
                out.push_str("000000");
            } else {
                out.push('{');
                out.push_str(inner);
                out.push('}');
            }
            rest = &after[close + 1..];
        } else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

fn ui_node_to_style(
    ui: &UiNode,
    signals: Option<&SignalStore>,
    viewport: Viewport,
) -> (Style, bool) {
    let mut scrollable = false;
    let opt_grow = arg_as_f32(ui.get_named("grow")).unwrap_or(0.0);
    let opt_max_w = arg_as_dim(ui.get_named("max_w")).unwrap_or_else(auto);
    match ui.widget.as_str() {
        "ROOT" => {
            // ROOT[pad_x, pad_y, w, h, bg] (positional or named; also supports `pad`, `pad_mobile`, `pad_tablet`, `pad_desktop`)
            let pad_all = arg_as_f32(responsive_named(
                ui,
                "pad_mobile",
                "pad_tablet",
                "pad_desktop",
                viewport,
            ))
            .or_else(|| arg_as_f32(ui.get_named("pad")));
            let pad_x = arg_as_f32(ui.get_arg("pad_x", 0)).or(pad_all).unwrap_or(0.0);
            let pad_y = arg_as_f32(ui.get_arg("pad_y", 1)).or(pad_all).unwrap_or(0.0);
            let width = arg_as_dim(ui.get_arg("w", 2)).unwrap_or_else(|| percent(1.0_f32));
            let height = arg_as_dim(ui.get_arg("h", 3)).unwrap_or_else(|| percent(1.0_f32));
            let style = Style {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                size: Size { width, height },
                padding: Rect {
                    left: length(pad_x),
                    right: length(pad_x),
                    top: length(pad_y),
                    bottom: length(pad_y),
                },
                ..Default::default()
            };
            (style, false)
        }
        "FLEX" => {
            // FLEX[dir(v|h|col|row), justify(c|s|e|sb|sa), align(c|s|e|st), gap, scroll?, scroll_x?, center?, min_w?, pad?, pad_x?, pad_y?, pad_mobile?, pad_tablet?, pad_desktop?, bg?, r?, border?, w?, h?, w_mobile?, w_desktop?, dir_mobile?, dir_desktop?, wrap?, max_w?, grow?]
            let dir_arg = responsive_named(ui, "dir_mobile", "dir_tablet", "dir_desktop", viewport)
                .or_else(|| ui.get_arg("dir", 0));
            let flex_direction = match arg_as_ident(dir_arg) {
                Some("h") | Some("row") => FlexDirection::Row,
                _ => FlexDirection::Column,
            };
            let flex_wrap = if ui.has_flag("wrap") {
                FlexWrap::Wrap
            } else {
                FlexWrap::NoWrap
            };
            let justify_content = Some(match arg_as_ident(ui.get_arg("justify", 1)) {
                Some("c") | Some("center") => JustifyContent::Center,
                Some("e") | Some("end") => JustifyContent::FlexEnd,
                Some("sb") | Some("space_between") => JustifyContent::SpaceBetween,
                Some("sa") | Some("space_around") => JustifyContent::SpaceAround,
                _ => JustifyContent::FlexStart,
            });
            let align_items = Some(match arg_as_ident(ui.get_arg("align", 2)) {
                Some("c") | Some("center") => AlignItems::Center,
                Some("e") | Some("end") => AlignItems::FlexEnd,
                Some("st") | Some("stretch") => AlignItems::Stretch,
                _ => AlignItems::FlexStart,
            });
            let gap_px = arg_as_f32(ui.get_arg("gap", 3)).unwrap_or(0.0);
            if ui.has_flag("scroll") {
                scrollable = true;
            }
            let scroll_x = ui.has_flag("scroll_x");
            let is_centered = ui.has_flag("center");
            let pad_all = arg_as_f32(responsive_named(
                ui,
                "pad_mobile",
                "pad_tablet",
                "pad_desktop",
                viewport,
            ))
            .or_else(|| arg_as_f32(ui.get_named("pad")))
            .unwrap_or(0.0);
            let pad_x = arg_as_f32(ui.get_named("pad_x")).unwrap_or(pad_all);
            let pad_y = arg_as_f32(ui.get_named("pad_y")).unwrap_or(pad_all);
            let explicit_w = responsive_width(ui, None, viewport);
            let width = explicit_w.unwrap_or_else(|| percent(1.0_f32));
            let height = arg_as_dim(ui.get_named("h")).unwrap_or_else(|| percent(1.0_f32));
            let overflow = Point {
                x: if scroll_x || (scrollable && matches!(flex_direction, FlexDirection::Row)) {
                    Overflow::Scroll
                } else {
                    Overflow::Visible
                },
                y: if scrollable && !matches!(flex_direction, FlexDirection::Row) {
                    Overflow::Scroll
                } else {
                    Overflow::Visible
                },
            };
            let has_fixed_size = ui.get_named("h").is_some() || explicit_w.is_some();
            let opt_min_w = arg_as_dim(ui.get_named("min_w"));
            let min_size = Size {
                width: opt_min_w.unwrap_or_else(|| {
                    if scrollable || scroll_x {
                        length(0.0_f32)
                    } else {
                        auto()
                    }
                }),
                height: if scrollable {
                    length(0.0_f32)
                } else {
                    auto()
                },
            };
            let margin = if is_centered {
                Rect {
                    left: auto(),
                    right: auto(),
                    top: length(0.0_f32),
                    bottom: length(0.0_f32),
                }
            } else {
                Rect::zero()
            };
            let cols_arg = responsive_named(ui, "cols_mobile", "cols_tablet", "cols_desktop", viewport)
                .or_else(|| ui.get_named("cols"));
            let grid_cols = arg_as_f32(cols_arg)
                .map(|n| n.round() as u16)
                .filter(|&n| n > 0);
            let has_inset = ui.get_named("top").is_some()
                || ui.get_named("right").is_some()
                || ui.get_named("bottom").is_some()
                || ui.get_named("left").is_some();
            let style = Style {
                display: if grid_cols.is_some() {
                    Display::Grid
                } else {
                    Display::Flex
                },
                grid_template_columns: match grid_cols {
                    Some(c) => vec![taffy::prelude::repeat(
                        taffy::GridTrackRepetition::Count(c),
                        vec![taffy::prelude::fr(1.0_f32)],
                    )],
                    None => Vec::new(),
                },
                position: if has_inset {
                    Position::Absolute
                } else {
                    Position::Relative
                },
                inset: if has_inset {
                    Rect {
                        left: arg_as_f32(ui.get_named("left"))
                            .map(length)
                            .unwrap_or_else(auto),
                        right: arg_as_f32(ui.get_named("right"))
                            .map(length)
                            .unwrap_or_else(auto),
                        top: arg_as_f32(ui.get_named("top"))
                            .map(length)
                            .unwrap_or_else(auto),
                        bottom: arg_as_f32(ui.get_named("bottom"))
                            .map(length)
                            .unwrap_or_else(auto),
                    }
                } else {
                    Rect::auto()
                },
                flex_direction,
                flex_wrap,
                justify_content,
                align_items,
                flex_shrink: if has_fixed_size { 0.0 } else { 1.0 },
                flex_grow: opt_grow,
                overflow,
                min_size,
                gap: Size {
                    width: length(gap_px),
                    height: length(gap_px),
                },
                margin,
                padding: Rect {
                    left: length(pad_x),
                    right: length(pad_x),
                    top: length(pad_y),
                    bottom: length(pad_y),
                },
                size: Size { width, height },
                max_size: Size {
                    width: opt_max_w,
                    height: auto(),
                },
                ..Default::default()
            };
            (style, scrollable)
        }
        "BTN" => {
            // BTN[w, h, r, bg]
            let width =
                responsive_width(ui, Some(0), viewport).unwrap_or_else(|| length(120.0_f32));
            let height = arg_as_dim(ui.get_arg("h", 1)).unwrap_or_else(|| length(44.0_f32));
            let style = Style {
                display: Display::Flex,
                flex_direction: FlexDirection::Row,
                justify_content: Some(JustifyContent::Center),
                align_items: Some(AlignItems::Center),
                flex_shrink: 0.0,
                flex_grow: opt_grow,
                size: Size { width, height },
                max_size: Size {
                    width: opt_max_w,
                    height: auto(),
                },
                ..Default::default()
            };
            (style, false)
        }
        "TXT" => {
            // TXT[size, weight, color, wrap?, ellipsis?, w?, max_w?, w_mobile?, w_desktop?]
            let font_size = arg_as_f32(ui.get_arg("size", 0)).unwrap_or(16.0);
            let is_wrap = ui.has_flag("wrap");
            let is_ellipsis = ui.has_flag("ellipsis");
            let text = match &ui.body {
                UiBody::Text { template, .. } => {
                    let resolved = match signals {
                        Some(store) => store.resolve_text(template),
                        None => template.clone(),
                    };
                    estimate_display_text(&resolved)
                }
                _ => String::new(),
            };
            let char_count = text.chars().count().max(1) as f32;
            let raw_width = char_count * font_size * 0.55;
            let line_height = font_size * 1.25;
            let explicit_w = responsive_width(ui, None, viewport);
            let max_w_px = arg_as_f32(ui.get_named("max_w"));
            let explicit_w_px = arg_as_f32(responsive_named(ui, "w_mobile", "w_tablet", "w_desktop", viewport))
                .or_else(|| arg_as_f32(ui.get_named("w")));

            let (width, est_height, mut shrink) = if is_wrap {
                let bound_px = explicit_w_px
                    .or(max_w_px)
                    .unwrap_or_else(|| (viewport.width - 32.0).max(120.0));
                let lines = (raw_width / bound_px).ceil().max(1.0);
                let w_dim = explicit_w.unwrap_or_else(|| percent(1.0_f32));
                (w_dim, lines * line_height, 1.0)
            } else if is_ellipsis {
                let w_dim = explicit_w.unwrap_or_else(|| {
                    if let Some(mw) = max_w_px {
                        length(raw_width.min(mw))
                    } else {
                        percent(1.0_f32)
                    }
                });
                (w_dim, line_height, 1.0)
            } else {
                let w_dim = explicit_w.unwrap_or_else(|| {
                    if opt_grow > 0.0 {
                        auto()
                    } else {
                        let capped = match max_w_px {
                            Some(mw) => raw_width.min(mw),
                            None => raw_width,
                        };
                        length(capped)
                    }
                });
                (w_dim, line_height, 0.0)
            };
            let min_w = if opt_grow > 0.0 {
                shrink = 1.0;
                length(0.0_f32)
            } else {
                auto()
            };
            let style = Style {
                flex_grow: opt_grow,
                flex_shrink: shrink,
                min_size: Size {
                    width: min_w,
                    height: auto(),
                },
                size: Size {
                    width,
                    height: length(est_height),
                },
                max_size: Size {
                    width: opt_max_w,
                    height: auto(),
                },
                ..Default::default()
            };
            (style, false)
        }
        "INP" | "SEL" | "SELECT" => {
            // INP/SEL[w, h, r, bg, bind?]{"placeholder" | "opt1","opt2"}
            let width =
                responsive_width(ui, Some(0), viewport).unwrap_or_else(|| length(240.0_f32));
            let height = arg_as_dim(ui.get_arg("h", 1)).unwrap_or_else(|| length(44.0_f32));
            let style = Style {
                display: Display::Flex,
                flex_direction: FlexDirection::Row,
                align_items: Some(AlignItems::Center),
                flex_shrink: 0.0,
                flex_grow: opt_grow,
                size: Size { width, height },
                max_size: Size {
                    width: opt_max_w,
                    height: auto(),
                },
                ..Default::default()
            };
            (style, false)
        }
        "LIST" => {
            // LIST[dir(v|h), gap, bind?, noscroll?]{#N_items...}
            let flex_direction = match arg_as_ident(ui.get_arg("dir", 0)) {
                Some("h") | Some("row") => FlexDirection::Row,
                _ => FlexDirection::Column,
            };
            let gap_px = arg_as_f32(ui.get_arg("gap", 1)).unwrap_or(8.0);
            let is_scrollable = !ui.has_flag("noscroll");
            let width = arg_as_dim(ui.get_named("w")).unwrap_or_else(|| percent(1.0_f32));
            let height = arg_as_dim(ui.get_named("h")).unwrap_or_else(auto);
            let cols_arg = responsive_named(ui, "cols_mobile", "cols_tablet", "cols_desktop", viewport)
                .or_else(|| ui.get_named("cols"));
            let grid_cols = arg_as_f32(cols_arg)
                .map(|n| n.round() as u16)
                .filter(|&n| n > 0);
            let has_inset = ui.get_named("top").is_some()
                || ui.get_named("right").is_some()
                || ui.get_named("bottom").is_some()
                || ui.get_named("left").is_some();
            let style = Style {
                display: if grid_cols.is_some() {
                    Display::Grid
                } else {
                    Display::Flex
                },
                grid_template_columns: match grid_cols {
                    Some(c) => vec![taffy::prelude::repeat(
                        taffy::GridTrackRepetition::Count(c),
                        vec![taffy::prelude::fr(1.0_f32)],
                    )],
                    None => Vec::new(),
                },
                position: if has_inset {
                    Position::Absolute
                } else {
                    Position::Relative
                },
                inset: if has_inset {
                    Rect {
                        left: arg_as_f32(ui.get_named("left"))
                            .map(length)
                            .unwrap_or_else(auto),
                        right: arg_as_f32(ui.get_named("right"))
                            .map(length)
                            .unwrap_or_else(auto),
                        top: arg_as_f32(ui.get_named("top"))
                            .map(length)
                            .unwrap_or_else(auto),
                        bottom: arg_as_f32(ui.get_named("bottom"))
                            .map(length)
                            .unwrap_or_else(auto),
                    }
                } else {
                    Rect::auto()
                },
                flex_direction,
                gap: Size {
                    width: length(gap_px),
                    height: length(gap_px),
                },
                flex_grow: if opt_grow > 0.0 { opt_grow } else { 1.0 },
                size: Size { width, height },
                ..Default::default()
            };
            (style, is_scrollable)
        }
        "NAV" => {
            // NAV[w, h, bg]{#N_tabs...}
            let width = arg_as_dim(ui.get_arg("w", 0)).unwrap_or_else(|| percent(1.0_f32));
            let height = arg_as_dim(ui.get_arg("h", 1)).unwrap_or_else(|| length(56.0_f32));
            let style = Style {
                display: Display::Flex,
                flex_direction: FlexDirection::Row,
                justify_content: Some(JustifyContent::SpaceAround),
                align_items: Some(AlignItems::Center),
                flex_shrink: 0.0,
                size: Size { width, height },
                ..Default::default()
            };
            (style, false)
        }
        "ROUTER" => {
            // ROUTER[initial:#N_initial_screen?, grow?, w?, h?]{#N_screen1, #N_screen2, ...}
            let width = responsive_width(ui, None, viewport).unwrap_or_else(|| percent(1.0_f32));
            let height = arg_as_dim(ui.get_named("h")).unwrap_or_else(|| percent(1.0_f32));
            let grow = arg_as_f32(ui.get_named("grow")).unwrap_or(1.0);
            let style = Style {
                display: Display::Flex,
                flex_grow: grow,
                flex_shrink: 1.0,
                min_size: Size {
                    width: length(0.0_f32),
                    height: length(0.0_f32),
                },
                size: Size { width, height },
                max_size: Size {
                    width: opt_max_w,
                    height: auto(),
                },
                ..Default::default()
            };
            (style, false)
        }
        "SW" | "SWITCH" => {
            // SW[w, h, off, on, bind]
            let width = arg_as_dim(ui.get_arg("w", 0)).unwrap_or_else(|| length(52.0_f32));
            let height = arg_as_dim(ui.get_arg("h", 1)).unwrap_or_else(|| length(30.0_f32));
            let style = Style {
                flex_shrink: 0.0,
                size: Size { width, height },
                ..Default::default()
            };
            (style, false)
        }
        "IMG" => {
            // IMG[w, h, r, fit?]{"url"}
            let width =
                responsive_width(ui, Some(0), viewport).unwrap_or_else(|| length(120.0_f32));
            let height = arg_as_dim(ui.get_arg("h", 1)).unwrap_or_else(|| length(120.0_f32));
            let style = Style {
                flex_shrink: 0.0,
                flex_grow: opt_grow,
                size: Size { width, height },
                max_size: Size {
                    width: opt_max_w,
                    height: auto(),
                },
                ..Default::default()
            };
            (style, false)
        }
        "ICON" => {
            // ICON[size, color]{"name" | "pack:name" | "{#S_icon}"}
            let size = arg_as_f32(ui.get_arg("size", 0)).unwrap_or(24.0);
            let style = Style {
                flex_shrink: 0.0,
                size: Size {
                    width: length(size),
                    height: length(size),
                },
                ..Default::default()
            };
            (style, false)
        }
        "CANVAS" => {
            // CANVAS[w, h, bg, bind]
            let width =
                responsive_width(ui, Some(0), viewport).unwrap_or_else(|| length(300.0_f32));
            let height = arg_as_dim(ui.get_arg("h", 1)).unwrap_or_else(|| length(200.0_f32));
            let style = Style {
                flex_shrink: 0.0,
                flex_grow: opt_grow,
                size: Size { width, height },
                max_size: Size {
                    width: opt_max_w,
                    height: auto(),
                },
                ..Default::default()
            };
            (style, false)
        }
        "PROG" => {
            // PROG[w, h, r, track, fill, bind]  (pct 0..100)
            let width =
                responsive_width(ui, Some(0), viewport).unwrap_or_else(|| length(200.0_f32));
            let height = arg_as_dim(ui.get_arg("h", 1)).unwrap_or_else(|| length(10.0_f32));
            let style = Style {
                flex_shrink: 0.0,
                flex_grow: opt_grow,
                size: Size { width, height },
                max_size: Size {
                    width: opt_max_w,
                    height: auto(),
                },
                ..Default::default()
            };
            (style, false)
        }
        "RING" => {
            // RING[size, thickness, track, fill, bind]  (pct 0..100)
            let size = arg_as_f32(ui.get_arg("size", 0)).unwrap_or(120.0);
            let style = Style {
                flex_shrink: 0.0,
                size: Size {
                    width: length(size),
                    height: length(size),
                },
                ..Default::default()
            };
            (style, false)
        }
        "MODAL" => {
            // MODAL[open:#S_open, sheet:center|bottom|right]{#N_content...}: full-screen overlay.
            let sheet = match ui.get_arg("sheet", usize::MAX) {
                Some(UiArg::Ident(s)) | Some(UiArg::Str(s)) => s.as_str(),
                _ => "center",
            };
            let (flex_dir, justify, align) = match sheet {
                "bottom" => (
                    FlexDirection::Column,
                    JustifyContent::FlexEnd,
                    AlignItems::Center,
                ),
                "right" => (
                    FlexDirection::Row,
                    JustifyContent::FlexEnd,
                    AlignItems::Stretch,
                ),
                _ => (
                    FlexDirection::Column,
                    JustifyContent::Center,
                    AlignItems::Center,
                ),
            };
            let style = Style {
                display: Display::Flex,
                flex_direction: flex_dir,
                justify_content: Some(justify),
                align_items: Some(align),
                position: Position::Absolute,
                inset: Rect {
                    left: length(0.0_f32),
                    right: length(0.0_f32),
                    top: length(0.0_f32),
                    bottom: length(0.0_f32),
                },
                size: Size {
                    width: percent(1.0_f32),
                    height: percent(1.0_f32),
                },
                ..Default::default()
            };
            (style, false)
        }
        _ => {
            let width = arg_as_dim(ui.get_arg("w", 0)).unwrap_or_else(auto);
            let height = arg_as_dim(ui.get_arg("h", 1)).unwrap_or_else(auto);
            let style = Style {
                display: Display::Flex,
                flex_shrink: 0.0,
                size: Size { width, height },
                ..Default::default()
            };
            (style, false)
        }
    }
}

fn arg_as_f32(arg: Option<&UiArg>) -> Option<f32> {
    match arg {
        Some(UiArg::Int(n)) => Some(*n as f32),
        Some(UiArg::Float(f)) => Some(*f as f32),
        _ => None,
    }
}

fn arg_as_dim(arg: Option<&UiArg>) -> Option<Dimension> {
    match arg {
        Some(UiArg::Int(n)) => Some(length(*n as f32)),
        Some(UiArg::Float(f)) => Some(length(*f as f32)),
        Some(UiArg::Percent(p)) => Some(percent((*p as f32) / 100.0)),
        _ => None,
    }
}

fn arg_as_ident(arg: Option<&UiArg>) -> Option<&str> {
    match arg {
        Some(UiArg::Ident(s)) => Some(s.as_str()),
        _ => None,
    }
}

fn signal_is_truthy(val: &SignalValue) -> bool {
    match val {
        SignalValue::Bool(b) => *b,
        SignalValue::I32(n) => *n != 0,
        SignalValue::F64(f) => *f != 0.0,
        SignalValue::Str(s) => !s.is_empty() && s != "false" && s != "0",
        SignalValue::List(l) => !l.is_empty(),
        SignalValue::Map(m) => !m.is_empty(),
        SignalValue::Null => false,
    }
}

fn expr_uses_item_or_index(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Ident(s) => s == "item" || s == "index",
        ExprKind::Member { object, .. } => expr_uses_item_or_index(object),
        ExprKind::Call { callee, args } => {
            expr_uses_item_or_index(callee) || args.iter().any(expr_uses_item_or_index)
        }
        ExprKind::Object(pairs) => pairs.iter().any(|(_, v)| expr_uses_item_or_index(v)),
        ExprKind::List(items) => items.iter().any(expr_uses_item_or_index),
        ExprKind::Binary { left, right, .. } => {
            expr_uses_item_or_index(left) || expr_uses_item_or_index(right)
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            expr_uses_item_or_index(cond)
                || expr_uses_item_or_index(then_expr)
                || expr_uses_item_or_index(else_expr)
        }
        ExprKind::Not(inner) => expr_uses_item_or_index(inner),
        _ => false,
    }
}

fn expr_eq_ignore_span(a: &Expr, b: &Expr) -> bool {
    match (&a.kind, &b.kind) {
        (ExprKind::Int(x), ExprKind::Int(y)) => x == y,
        (ExprKind::Float(x), ExprKind::Float(y)) => (x - y).abs() < f64::EPSILON,
        (ExprKind::Str(x), ExprKind::Str(y)) => x == y,
        (ExprKind::Bool(x), ExprKind::Bool(y)) => x == y,
        (ExprKind::Null, ExprKind::Null) => true,
        (ExprKind::Ident(x), ExprKind::Ident(y)) => x == y,
        (ExprKind::NodeRef(x), ExprKind::NodeRef(y)) => x == y,
        (
            ExprKind::Member {
                object: o1,
                field: f1,
            },
            ExprKind::Member {
                object: o2,
                field: f2,
            },
        ) => f1 == f2 && expr_eq_ignore_span(o1, o2),
        (ExprKind::Not(x), ExprKind::Not(y)) => expr_eq_ignore_span(x, y),
        (
            ExprKind::Binary {
                op: op1,
                left: l1,
                right: r1,
            },
            ExprKind::Binary {
                op: op2,
                left: l2,
                right: r2,
            },
        ) => op1 == op2 && expr_eq_ignore_span(l1, l2) && expr_eq_ignore_span(r1, r2),
        _ => false,
    }
}

fn is_const_literal_expr(e: &Expr) -> bool {
    matches!(
        e.kind,
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Str(_) | ExprKind::Bool(_) | ExprKind::Null
    )
}

fn are_visible_exprs_exclusive(a: &Expr, b: &Expr) -> bool {
    // 1. Direct negation: `x` vs `!x`
    if let ExprKind::Not(inner) = &a.kind {
        if expr_eq_ignore_span(inner, b) {
            return true;
        }
    }
    if let ExprKind::Not(inner) = &b.kind {
        if expr_eq_ignore_span(inner, a) {
            return true;
        }
    }
    // 2. Opposite comparisons or equality to distinct literals
    if let (
        ExprKind::Binary {
            op: op1,
            left: l1,
            right: r1,
        },
        ExprKind::Binary {
            op: op2,
            left: l2,
            right: r2,
        },
    ) = (&a.kind, &b.kind)
    {
        if expr_eq_ignore_span(l1, l2) && expr_eq_ignore_span(r1, r2) {
            if matches!(
                (op1, op2),
                (BinaryOp::Eq, BinaryOp::Ne)
                    | (BinaryOp::Ne, BinaryOp::Eq)
                    | (BinaryOp::Lt, BinaryOp::Ge)
                    | (BinaryOp::Ge, BinaryOp::Lt)
                    | (BinaryOp::Le, BinaryOp::Gt)
                    | (BinaryOp::Gt, BinaryOp::Le)
            ) {
                return true;
            }
        }
        if *op1 == BinaryOp::Eq
            && *op2 == BinaryOp::Eq
            && expr_eq_ignore_span(l1, l2)
            && is_const_literal_expr(r1)
            && is_const_literal_expr(r2)
            && !expr_eq_ignore_span(r1, r2)
        {
            return true;
        }
    }
    // 3. Conjunctions: `(c && x)` vs `(c && !x)`
    if let ExprKind::Binary {
        op: BinaryOp::And,
        left: l1,
        right: r1,
    } = &a.kind
    {
        if are_visible_exprs_exclusive(l1, b) || are_visible_exprs_exclusive(r1, b) {
            return true;
        }
    }
    if let ExprKind::Binary {
        op: BinaryOp::And,
        left: l2,
        right: r2,
    } = &b.kind
    {
        if are_visible_exprs_exclusive(a, l2) || are_visible_exprs_exclusive(a, r2) {
            return true;
        }
    }
    false
}

fn lp_px(lp: LengthPercentage) -> f32 {
    match lp {
        LengthPercentage::Length(v) => v,
        LengthPercentage::Percent(_) => 0.0,
    }
}

fn estimate_taffy_main_axis(taffy: &TaffyTree<()>, tid: taffy::NodeId, is_row: bool) -> f32 {
    let Ok(style) = taffy.style(tid) else {
        return 0.0;
    };
    if style.display == Display::None {
        return 0.0;
    }
    let dim = if is_row {
        style.size.width
    } else {
        style.size.height
    };
    if let Dimension::Length(len) = dim {
        return len;
    }
    let Ok(children) = taffy.children(tid) else {
        return 0.0;
    };
    let child_is_row = matches!(
        style.flex_direction,
        FlexDirection::Row | FlexDirection::RowReverse
    );
    let pad = if is_row {
        lp_px(style.padding.left) + lp_px(style.padding.right)
    } else {
        lp_px(style.padding.top) + lp_px(style.padding.bottom)
    };
    if child_is_row == is_row {
        let gap = if is_row {
            lp_px(style.gap.width)
        } else {
            lp_px(style.gap.height)
        };
        let mut total = 0.0_f32;
        let mut visible_count = 0_usize;
        for ch in children {
            let sz = estimate_taffy_main_axis(taffy, ch, is_row);
            if sz > 0.0 {
                total += sz;
                visible_count += 1;
            }
        }
        pad + total + gap * visible_count.saturating_sub(1) as f32
    } else {
        let mut max_sz = 0.0_f32;
        for ch in children {
            max_sz = max_sz.max(estimate_taffy_main_axis(taffy, ch, is_row));
        }
        pad + max_sz
    }
}

fn collapse_exclusive_visible_siblings(
    child_pairs: &[(NodeId, taffy::NodeId)],
    ui_nodes: &HashMap<NodeId, &UiNode>,
    taffy: &mut TaffyTree<()>,
    is_row: bool,
) {
    let mut hidden = vec![false; child_pairs.len()];
    let vis_exprs: Vec<Option<&Expr>> = child_pairs
        .iter()
        .map(|(cid, _)| {
            ui_nodes.get(cid).and_then(|u| match u.get_named("visible") {
                Some(UiArg::Expr(e)) if expr_uses_item_or_index(e) => Some(e),
                _ => None,
            })
        })
        .collect();

    for i in 0..child_pairs.len() {
        if hidden[i] {
            continue;
        }
        let Some(ei) = vis_exprs[i] else {
            continue;
        };
        if taffy.style(child_pairs[i].1).map(|s| s.display) == Ok(Display::None) {
            hidden[i] = true;
            continue;
        }
        for j in (i + 1)..child_pairs.len() {
            if hidden[j] {
                continue;
            }
            let Some(ej) = vis_exprs[j] else {
                continue;
            };
            if taffy.style(child_pairs[j].1).map(|s| s.display) == Ok(Display::None) {
                hidden[j] = true;
                continue;
            }
            if are_visible_exprs_exclusive(ei, ej) {
                let si = estimate_taffy_main_axis(taffy, child_pairs[i].1, is_row);
                let sj = estimate_taffy_main_axis(taffy, child_pairs[j].1, is_row);
                let drop_idx = if sj > si { i } else { j };
                if let Ok(mut st) = taffy.style(child_pairs[drop_idx].1).cloned() {
                    st.display = Display::None;
                    let _ = taffy.set_style(child_pairs[drop_idx].1, st);
                }
                hidden[drop_idx] = true;
                if drop_idx == i {
                    break;
                }
            }
        }
    }
}

fn eval_visible_arg(arg: Option<&UiArg>, signals: Option<&SignalStore>) -> bool {
    match arg {
        None => true,
        Some(UiArg::Bool(b)) => *b,
        Some(UiArg::NodeRef(sig_id)) => match signals.and_then(|s| s.get(sig_id)) {
            Some(val) => signal_is_truthy(val),
            None => true,
        },
        Some(UiArg::Expr(expr)) => {
            if expr_uses_item_or_index(expr) {
                return true;
            }
            match signals {
                Some(store) => {
                    let val = store.eval_expr(expr, &BTreeMap::new());
                    signal_is_truthy(&val)
                }
                None => true,
            }
        }
        _ => true,
    }
}

fn is_ui_visible(ui: &UiNode, signals: Option<&SignalStore>, viewport: Viewport) -> bool {
    if !eval_visible_arg(ui.get_named("visible"), signals) {
        return false;
    }
    let resp = if viewport.width > 1100.0 {
        ui.get_named("visible_desktop")
    } else if viewport.width >= 600.0 {
        ui.get_named("visible_tablet")
    } else {
        ui.get_named("visible_mobile")
    };
    eval_visible_arg(resp, signals)
}

#[cfg(test)]
mod modal_flow_tests {
    use super::*;
    use aion_ast::*;

    fn mk_ui(id: &str, widget: &str, args: Vec<UiArg>, body: UiBody) -> FlatNode {
        FlatNode {
            id: NodeId::new(id),
            kind: NodeKind::Ui(UiNode {
                widget: widget.to_string(),
                args,
                body,
                events: vec![],
            }),
            span: Span::default(),
            source_file: None,
        }
    }

    fn named(k: &str, v: UiArg) -> UiArg {
        UiArg::Named {
            key: k.to_string(),
            value: Box::new(v),
        }
    }

    #[test]
    fn modal_center_child_flex_without_h_sizes_to_content_not_full_viewport() {
        let prog = Program {
            nodes: vec![
                mk_ui(
                    "#N_root",
                    "ROOT",
                    vec![named("w", UiArg::Percent(100.0)), named("h", UiArg::Percent(100.0))],
                    UiBody::Children(vec![NodeId::new("#N_modal_c"), NodeId::new("#N_modal_r")]),
                ),
                mk_ui(
                    "#N_modal_c",
                    "MODAL",
                    vec![named("open", UiArg::Bool(true)), named("sheet", UiArg::Ident("center".into()))],
                    UiBody::Children(vec![NodeId::new("#N_dlg")]),
                ),
                mk_ui(
                    "#N_dlg",
                    "FLEX",
                    vec![
                        named("dir", UiArg::Ident("col".into())),
                        named("w", UiArg::Int(420)),
                        named("pad", UiArg::Int(20)),
                        named("gap", UiArg::Int(12)),
                    ],
                    UiBody::Children(vec![NodeId::new("#N_btn")]),
                ),
                mk_ui(
                    "#N_btn",
                    "BTN",
                    vec![named("w", UiArg::Int(120)), named("h", UiArg::Int(40))],
                    UiBody::Empty,
                ),
                mk_ui(
                    "#N_modal_r",
                    "MODAL",
                    vec![named("open", UiArg::Bool(true)), named("sheet", UiArg::Ident("right".into()))],
                    UiBody::Children(vec![NodeId::new("#N_drawer")]),
                ),
                mk_ui(
                    "#N_drawer",
                    "FLEX",
                    vec![named("dir", UiArg::Ident("col".into())), named("w", UiArg::Int(320))],
                    UiBody::Empty,
                ),
            ],
        };
        let vp = Viewport { name: "desktop", width: 1280.0, height: 800.0 };
        let tree = compute_layout(&prog, vp, None).expect("compute layout");
        let dlg = tree.boxes.get(&NodeId::new("#N_dlg")).expect("dlg box");
        let drawer = tree.boxes.get(&NodeId::new("#N_drawer")).expect("drawer box");
        // Dialog height should be pad_y*2 (40) + btn (40) = 80, NOT 800
        assert!(
            dlg.height < 200.0 && dlg.height >= 79.0,
            "center modal child FLEX without h: must size to content, got {}",
            dlg.height
        );
        // Right drawer without h: should fill full viewport height (800)
        assert!(
            (drawer.height - 800.0).abs() < 1.0,
            "right modal drawer without h: should fill viewport height, got {}",
            drawer.height
        );
    }
}
