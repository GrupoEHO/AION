use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use aion_ast::{NodeId, NodeKind, Program, UiArg, UiBody, UiNode};
use aion_runtime_ui::{compute_layout, LayoutBox, OverflowIssue, SignalStore, SignalValue, Viewport};
use serde_json::{json, Value};

use crate::android_dev::{
    capture_android_screenshot, list_android_devices, send_android_input,
};
use crate::ios::{capture_ios_screenshot, list_ios_simulators};
use crate::sim::run_sim;

/// Target UI platform for preview rendering, device discovery, and live capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewPlatform {
    Web,
    Android,
    Ios,
}

impl PreviewPlatform {
    pub fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.unwrap_or("web").trim().to_ascii_lowercase().as_str() {
            "web" | "browser" | "" => Ok(Self::Web),
            "android" => Ok(Self::Android),
            "ios" | "iphone" | "ipad" => Ok(Self::Ios),
            other => Err(format!(
                "Unknown preview platform '{other}'. Expected 'web', 'android', or 'ios'."
            )),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Android => "android",
            Self::Ios => "ios",
        }
    }
}

/// Resolves a Taffy [`Viewport`] for the given platform and viewport label.
pub fn resolve_viewport(platform: PreviewPlatform, viewport_name: Option<&str>) -> Viewport {
    let vp = viewport_name
        .unwrap_or(match platform {
            PreviewPlatform::Web => "mobile",
            PreviewPlatform::Android => "mobile",
            PreviewPlatform::Ios => "mobile",
        })
        .trim()
        .to_ascii_lowercase();

    match (platform, vp.as_str()) {
        (PreviewPlatform::Web, "desktop") => Viewport::DESKTOP,
        (PreviewPlatform::Web, "tablet") => Viewport::custom("tablet", 768.0, 1024.0),
        (PreviewPlatform::Web, _) => Viewport::MOBILE,
        (PreviewPlatform::Android, "tablet") | (PreviewPlatform::Android, "desktop") => {
            Viewport::custom("tablet", 1280.0, 800.0)
        }
        (PreviewPlatform::Android, _) => Viewport::custom("mobile", 412.0, 915.0),
        (PreviewPlatform::Ios, "ipad")
        | (PreviewPlatform::Ios, "tablet")
        | (PreviewPlatform::Ios, "desktop") => Viewport::custom("ipad", 1024.0, 1366.0),
        (PreviewPlatform::Ios, _) => Viewport::custom("mobile", 393.0, 852.0),
    }
}

/// Top-level entry point for the `aion_preview` MCP tool and `aion preview` CLI command.
pub fn run_preview(
    program: Option<&Program>,
    file_path: Option<&Path>,
    args: &Value,
) -> Result<(Value, bool), String> {
    let platform = PreviewPlatform::parse(args.get("platform").and_then(Value::as_str))?;
    let mode = args
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("render")
        .trim()
        .to_ascii_lowercase();

    match mode.as_str() {
        "devices" => {
            let report = list_preview_devices();
            Ok((report, false))
        }
        "render" => {
            let prog = program.ok_or_else(|| {
                "mode:'render' requires 'file_path' or 'source'.".to_string()
            })?;
            render_preview_result(prog, file_path, platform, args)
        }
        "capture" => capture_preview_result(file_path, platform, args),
        "command" => send_preview_command_result(platform, args),
        other => Err(format!(
            "Unknown preview mode '{other}'. Expected 'render', 'capture', 'devices', or 'command'."
        )),
    }
}

/// Discovers available live preview targets across Web, Android, and iOS.
pub fn list_preview_devices() -> Value {
    let android = list_android_devices();
    let ios = list_ios_simulators();
    let chrome = detect_headless_chrome().map(|p| p.display().to_string());

    json!({
        "ok": true,
        "web": {
            "svg_render_available": true,
            "headless_chrome": chrome,
        },
        "android": android,
        "ios": ios,
    })
}

/// Renders a deterministic SVG visual preview of the AION UI using `aion_sim` + Taffy.
pub fn render_preview_result(
    program: &Program,
    file_path: Option<&Path>,
    platform: PreviewPlatform,
    args: &Value,
) -> Result<(Value, bool), String> {
    let viewport = resolve_viewport(platform, args.get("viewport").and_then(Value::as_str));
    let theme_mode = args
        .get("theme")
        .and_then(Value::as_str)
        .map(|s| s.to_ascii_lowercase());

    // Execute preload (`seed`, `screen`) + optional `steps` via the deterministic simulator.
    let mut sim_args = json!({});
    if let Some(obj) = sim_args.as_object_mut() {
        if let Some(seed) = args.get("seed") {
            obj.insert("seed".to_string(), seed.clone());
        }
        if let Some(screen) = args.get("screen") {
            obj.insert("screen".to_string(), screen.clone());
        }
        if let Some(steps) = args.get("steps") {
            obj.insert("steps".to_string(), steps.clone());
        }
        if let Some(ext_mocks) = args.get("ext_mocks") {
            obj.insert("ext_mocks".to_string(), ext_mocks.clone());
        }
        if let Some(fs_mocks) = args.get("fs_mocks") {
            obj.insert("fs_mocks".to_string(), fs_mocks.clone());
        }
        if let Some(desktop_mocks) = args.get("desktop_mocks") {
            obj.insert("desktop_mocks".to_string(), desktop_mocks.clone());
        }
        if let Some(assert) = args.get("assert") {
            obj.insert("assert".to_string(), assert.clone());
        }
        if let Some(now) = args.get("now") {
            obj.insert("now".to_string(), now.clone());
        }
    }

    // If `theme: "dark" | "light"` was requested, also seed the #THEME mode signal unless explicitly overridden.
    if let Some(ref mode_str) = theme_mode {
        let is_dark = mode_str == "dark";
        if mode_str == "dark" || mode_str == "light" {
            for n in &program.nodes {
                if let NodeKind::Theme(t) = &n.kind {
                    if let Some(ref mode_sig) = t.mode_signal {
                        let seed_map = sim_args
                            .as_object_mut()
                            .unwrap()
                            .entry("seed")
                            .or_insert_with(|| json!({}));
                        if let Some(m) = seed_map.as_object_mut() {
                            m.entry(mode_sig.as_str().to_string())
                                .or_insert(Value::Bool(is_dark));
                        }
                    }
                }
            }
        }
    }

    let (sim_payload, sim_failed) = run_sim(program, &sim_args)?;

    // Lower program identically to simulator so expanded #CMP/#USE nodes are present.
    let lowered = aion_ir::LoweredProgram::for_simulator(program).map_err(|diags| {
        diags
            .first()
            .map(|d| d.message.clone())
            .unwrap_or_else(|| "IR lowering failed".to_string())
    })?;
    let expanded = lowered.into_program();

    let now_ms = crate::sim::resolve_sim_now_ms(args.get("now")).ok();
    // Hydrate a SignalStore from the simulated signal snapshot so `#C_*` and interpolations match.
    let mut signals = SignalStore::from_program_with_now(&expanded, now_ms);
    if let Some(sig_map) = sim_payload.get("signals").and_then(Value::as_object) {
        for (name, val) in sig_map {
            let id = NodeId::new(name);
            if !signals.is_computed(&id) {
                let _ = signals.set(&id, json_to_signal_value(val));
            }
        }
    }

    let active_route = sim_payload
        .get("active_route")
        .and_then(Value::as_str)
        .map(NodeId::new);

    let layout = compute_layout(&expanded, viewport, Some(&signals)).map_err(|e| e.to_string())?;
    let overflows = layout.detect_overflows();

    // Collect #THEME tokens from original program (since IR lowering may resolve/consume them).
    let mut theme_override_tokens: HashMap<String, String> = HashMap::new();
    for n in &program.nodes {
        if let NodeKind::Theme(t) = &n.kind {
            let is_dark = match theme_mode.as_deref() {
                Some("dark") => true,
                Some("light") => false,
                _ => t
                    .mode_signal
                    .as_ref()
                    .and_then(|s| signals.get(s))
                    .map(|v| matches!(v, SignalValue::Bool(true)))
                    .unwrap_or(false),
            };
            for tok in &t.tokens {
                let chosen = if is_dark {
                    tok.dark.as_deref().unwrap_or(&tok.light)
                } else {
                    &tok.light
                };
                theme_override_tokens.insert(tok.name.clone(), chosen.to_string());
            }
        }
    }

    let (svg, nodes_rendered) = render_preview_svg(
        &expanded,
        &signals,
        &layout.boxes,
        &layout.roots,
        &overflows,
        viewport,
        platform,
        active_route.as_ref(),
        theme_mode.as_deref(),
        &theme_override_tokens,
    );

    let output_path = resolve_output_path(
        file_path,
        args.get("output_path").and_then(Value::as_str),
        platform,
        viewport.name,
        "svg",
    );
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create preview dir {}: {e}", parent.display()))?;
    }
    fs::write(&output_path, &svg)
        .map_err(|e| format!("Failed to write preview SVG {}: {e}", output_path.display()))?;

    let payload = json!({
        "ok": !sim_failed,
        "mode": "render",
        "platform": platform.as_str(),
        "viewport": viewport.name,
        "width": viewport.width,
        "height": viewport.height,
        "theme": theme_mode.unwrap_or_else(|| "auto".to_string()),
        "active_route": active_route.as_ref().map(|r| r.as_str()),
        "output_path": output_path.display().to_string(),
        "svg_bytes": svg.len(),
        "nodes_rendered": nodes_rendered,
        "overflows_count": overflows.len(),
        "overflows": overflows,
        "signals": sim_payload.get("signals").cloned().unwrap_or(json!({})),
        "toasts": sim_payload.get("toasts").cloned().unwrap_or(json!([])),
        "failed_assertions": sim_payload.get("failed_assertions").cloned().unwrap_or(json!([])),
        "trace": sim_payload.get("trace").cloned().unwrap_or(json!([])),
    });

    Ok((payload, sim_failed))
}

fn capture_preview_result(
    file_path: Option<&Path>,
    platform: PreviewPlatform,
    args: &Value,
) -> Result<(Value, bool), String> {
    let viewport = resolve_viewport(platform, args.get("viewport").and_then(Value::as_str));
    let output_path = resolve_output_path(
        file_path,
        args.get("output_path").and_then(Value::as_str),
        platform,
        viewport.name,
        "png",
    );
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create screenshot dir {}: {e}", parent.display()))?;
    }
    let device = args.get("device").and_then(Value::as_str);

    let capture_res = match platform {
        PreviewPlatform::Android => capture_android_screenshot(device, &output_path),
        PreviewPlatform::Ios => capture_ios_screenshot(device, &output_path),
        PreviewPlatform::Web => {
            let target_url = args
                .get("target_url")
                .and_then(Value::as_str)
                .unwrap_or("http://127.0.0.1:8080");
            capture_web_screenshot(target_url, viewport, &output_path)
        }
    };

    match capture_res {
        Ok(bytes) => Ok((
            json!({
                "ok": true,
                "mode": "capture",
                "platform": platform.as_str(),
                "viewport": viewport.name,
                "output_path": output_path.display().to_string(),
                "png_bytes": bytes,
            }),
            false,
        )),
        Err(reason) => Ok((
            json!({
                "ok": false,
                "mode": "capture",
                "platform": platform.as_str(),
                "viewport": viewport.name,
                "reason": reason,
                "fallback": "Use mode:'render' for zero-dependency deterministic SVG preview.",
            }),
            true,
        )),
    }
}

fn send_preview_command_result(
    platform: PreviewPlatform,
    args: &Value,
) -> Result<(Value, bool), String> {
    let action = args
        .get("command")
        .or_else(|| args.get("action"))
        .ok_or_else(|| "mode:'command' requires a 'command' JSON object (e.g. {type:'nav', screen:'#N_home'}).".to_string())?;

    if platform == PreviewPlatform::Android
        && action.get("type").and_then(Value::as_str).is_some_and(|t| {
            matches!(t, "input_tap" | "input_text" | "input_key" | "input_swipe" | "back")
        })
    {
        let device = args.get("device").and_then(Value::as_str);
        let msg = send_android_input(device, action)?;
        return Ok((
            json!({
                "ok": true,
                "mode": "command",
                "platform": "android",
                "result": msg,
            }),
            false,
        ));
    }

    let target_url = args
        .get("target_url")
        .and_then(Value::as_str)
        .unwrap_or("http://127.0.0.1:8080")
        .trim_end_matches('/');

    let endpoint = match platform {
        PreviewPlatform::Web => format!("{target_url}/__aion/agent/command"),
        PreviewPlatform::Android | PreviewPlatform::Ios => {
            format!("{target_url}/__aion/dev/command")
        }
    };

    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    let resp = client
        .post(&endpoint)
        .json(action)
        .send()
        .map_err(|e| format!("Failed to send preview command to {endpoint}: {e}"))?;

    let status = resp.status();
    let body: Value = resp
        .json()
        .unwrap_or_else(|_| json!({ "status": status.as_u16() }));
    let ok = status.is_success();
    Ok((
        json!({
            "ok": ok,
            "mode": "command",
            "platform": platform.as_str(),
            "endpoint": endpoint,
            "status": status.as_u16(),
            "response": body,
        }),
        !ok,
    ))
}

fn resolve_output_path(
    file_path: Option<&Path>,
    explicit: Option<&str>,
    platform: PreviewPlatform,
    viewport_name: &str,
    ext: &str,
) -> PathBuf {
    if let Some(p) = explicit.filter(|s| !s.trim().is_empty()) {
        return PathBuf::from(p);
    }
    let stem = file_path
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .unwrap_or("app");
    let base_dir = file_path
        .and_then(|p| p.parent())
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    base_dir
        .join(".aion")
        .join("preview")
        .join(format!("{stem}_{}_{}.{ext}", platform.as_str(), viewport_name))
}

/// Detects a local Chrome/Chromium/Edge binary for optional headless Web PNG capture.
pub fn detect_headless_chrome() -> Option<PathBuf> {
    let candidates = [
        "google-chrome",
        "chromium",
        "chromium-browser",
        "microsoft-edge",
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    ];
    for c in candidates {
        let path = PathBuf::from(c);
        if path.is_absolute() {
            if path.is_file() {
                return Some(path);
            }
        } else if Command::new(c)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            return Some(path);
        }
    }
    None
}

fn capture_web_screenshot(
    target_url: &str,
    viewport: Viewport,
    output_path: &Path,
) -> Result<u64, String> {
    let chrome = detect_headless_chrome().ok_or_else(|| {
        "Headless Chrome/Chromium not found on PATH or /Applications.".to_string()
    })?;
    let w = viewport.width.round() as u32;
    let h = viewport.height.round() as u32;
    let out_arg = format!("--screenshot={}", output_path.display());
    let size_arg = format!("--window-size={w},{h}");
    let status = Command::new(&chrome)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--hide-scrollbars",
            &size_arg,
            &out_arg,
            target_url,
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status()
        .map_err(|e| format!("Failed to invoke headless browser {}: {e}", chrome.display()))?;
    if !status.success() {
        return Err(format!("Headless browser exited with {status} for {target_url}"));
    }
    let meta = fs::metadata(output_path)
        .map_err(|e| format!("Screenshot file missing at {}: {e}", output_path.display()))?;
    Ok(meta.len())
}

// ---------------------------------------------------------------------------
// Deterministic SVG Renderer (all 16 frozen AION UI primitives)
// ---------------------------------------------------------------------------

struct SvgCtx<'a> {
    nodes: HashMap<NodeId, &'a UiNode>,
    signals: &'a SignalStore,
    boxes: &'a BTreeMap<NodeId, LayoutBox>,
    active_route: Option<&'a NodeId>,
    theme_tokens: HashMap<String, String>,
    overflow_ids: HashSet<NodeId>,
    defs: Vec<String>,
    out: Vec<String>,
    grad_counter: usize,
    nodes_rendered: usize,
}

#[allow(clippy::too_many_arguments)]
fn render_preview_svg(
    program: &Program,
    signals: &SignalStore,
    boxes: &BTreeMap<NodeId, LayoutBox>,
    roots: &[NodeId],
    overflows: &[OverflowIssue],
    viewport: Viewport,
    platform: PreviewPlatform,
    active_route: Option<&NodeId>,
    theme_override: Option<&str>,
    precollected_theme: &HashMap<String, String>,
) -> (String, usize) {
    let mut nodes: HashMap<NodeId, &UiNode> = HashMap::new();
    let mut theme_tokens: HashMap<String, String> = precollected_theme.clone();

    for n in &program.nodes {
        match &n.kind {
            NodeKind::Ui(u) => {
                nodes.insert(n.id.clone(), u);
            }
            NodeKind::Theme(t) => {
                let is_dark = match theme_override {
                    Some("dark") => true,
                    Some("light") => false,
                    _ => t
                        .mode_signal
                        .as_ref()
                        .and_then(|s| signals.get(s))
                        .map(|v| matches!(v, SignalValue::Bool(true)))
                        .unwrap_or(false),
                };
                for tok in &t.tokens {
                    let chosen = if is_dark {
                        tok.dark.as_deref().unwrap_or(&tok.light)
                    } else {
                        &tok.light
                    };
                    theme_tokens.insert(tok.name.clone(), chosen.to_string());
                }
            }
            _ => {}
        }
    }

    let overflow_ids: HashSet<NodeId> = overflows.iter().map(|o| o.child_id.clone()).collect();

    let chrome_top = match platform {
        PreviewPlatform::Web => 34.0_f32,
        PreviewPlatform::Android => 28.0_f32,
        PreviewPlatform::Ios => 42.0_f32,
    };
    let chrome_bottom = match platform {
        PreviewPlatform::Web => 0.0_f32,
        PreviewPlatform::Android => 18.0_f32,
        PreviewPlatform::Ios => 22.0_f32,
    };
    let total_w = viewport.width;
    let total_h = viewport.height + chrome_top + chrome_bottom;

    let mut ctx = SvgCtx {
        nodes,
        signals,
        boxes,
        active_route,
        theme_tokens,
        overflow_ids,
        defs: Vec::new(),
        out: Vec::new(),
        grad_counter: 0,
        nodes_rendered: 0,
    };

    let empty_locals: BTreeMap<String, SignalValue> = BTreeMap::new();
    for root_id in roots {
        ctx.render_node(root_id, 0.0, 0.0, &empty_locals, 0);
    }

    // Highlight any Taffy overflow boxes with a dashed red outline.
    for ov in overflows {
        if let Some(bx) = boxes.get(&ov.child_id) {
            ctx.out.push(format!(
                "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"rgba(239,68,68,0.10)\" stroke=\"#EF4444\" stroke-width=\"1.5\" stroke-dasharray=\"5 3\" />",
                bx.x, bx.y, bx.width.max(1.0), bx.height.max(1.0)
            ));
        }
    }

    let mut svg = String::with_capacity(4096 + ctx.out.len() * 120);
    svg.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{total_w:.0}\" height=\"{total_h:.0}\" viewBox=\"0 0 {total_w:.0} {total_h:.0}\">\n"
    ));
    svg.push_str("<defs>\n");
    svg.push_str(&format!(
        "<clipPath id=\"aion-viewport\"><rect x=\"0\" y=\"0\" width=\"{:.0}\" height=\"{:.0}\" /></clipPath>\n",
        viewport.width, viewport.height
    ));
    for d in &ctx.defs {
        svg.push_str(d);
        svg.push('\n');
    }
    svg.push_str("</defs>\n");

    // Outer frame background
    svg.push_str(&format!(
        "<rect x=\"0\" y=\"0\" width=\"{total_w:.0}\" height=\"{total_h:.0}\" fill=\"#0F172A\" />\n"
    ));

    // Platform chrome header
    match platform {
        PreviewPlatform::Web => {
            svg.push_str(&format!(
                "<rect x=\"0\" y=\"0\" width=\"{total_w:.0}\" height=\"{chrome_top:.0}\" fill=\"#1E293B\" />\n"
            ));
            svg.push_str("<circle cx=\"16\" cy=\"17\" r=\"5\" fill=\"#EF4444\" /><circle cx=\"32\" cy=\"17\" r=\"5\" fill=\"#F59E0B\" /><circle cx=\"48\" cy=\"17\" r=\"5\" fill=\"#22C55E\" />\n");
            let label = format!(
                "AION Web Preview · {} ({:.0}×{:.0})",
                viewport.name, viewport.width, viewport.height
            );
            svg.push_str(&format!(
                "<text x=\"{:.1}\" y=\"21\" text-anchor=\"middle\" font-family=\"-apple-system,Segoe UI,Roboto,sans-serif\" font-size=\"11\" fill=\"#94A3B8\">{}</text>\n",
                total_w / 2.0,
                xml_escape(&label)
            ));
        }
        PreviewPlatform::Android => {
            svg.push_str(&format!(
                "<rect x=\"0\" y=\"0\" width=\"{total_w:.0}\" height=\"{chrome_top:.0}\" fill=\"#111827\" />\n"
            ));
            svg.push_str("<text x=\"16\" y=\"18\" font-family=\"Roboto,sans-serif\" font-size=\"11\" font-weight=\"600\" fill=\"#E2E8F0\">12:00</text>\n");
            svg.push_str(&format!(
                "<text x=\"{:.1}\" y=\"18\" text-anchor=\"end\" font-family=\"Roboto,sans-serif\" font-size=\"10\" fill=\"#94A3B8\">Android · {:.0}×{:.0}</text>\n",
                total_w - 14.0,
                viewport.width,
                viewport.height
            ));
        }
        PreviewPlatform::Ios => {
            svg.push_str(&format!(
                "<rect x=\"0\" y=\"0\" width=\"{total_w:.0}\" height=\"{chrome_top:.0}\" fill=\"#000000\" />\n"
            ));
            svg.push_str(&format!(
                "<rect x=\"{:.1}\" y=\"10\" width=\"110\" height=\"24\" rx=\"12\" fill=\"#111827\" />\n",
                (total_w - 110.0) / 2.0
            ));
            svg.push_str("<text x=\"22\" y=\"26\" font-family=\"-apple-system,SF Pro Text,sans-serif\" font-size=\"12\" font-weight=\"600\" fill=\"#F8FAFC\">9:41</text>\n");
            svg.push_str(&format!(
                "<text x=\"{:.1}\" y=\"25\" text-anchor=\"end\" font-family=\"-apple-system,SF Pro Text,sans-serif\" font-size=\"10\" fill=\"#94A3B8\">iOS</text>\n",
                total_w - 18.0
            ));
        }
    }

    // Viewport content
    svg.push_str(&format!(
        "<g clip-path=\"url(#aion-viewport)\" transform=\"translate(0,{chrome_top:.1})\">\n"
    ));
    svg.push_str(&format!(
        "<rect x=\"0\" y=\"0\" width=\"{:.0}\" height=\"{:.0}\" fill=\"#FFFFFF\" />\n",
        viewport.width, viewport.height
    ));
    for line in &ctx.out {
        svg.push_str(line);
        svg.push('\n');
    }
    svg.push_str("</g>\n");

    // Platform bottom indicator
    if platform == PreviewPlatform::Ios {
        svg.push_str(&format!(
            "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"134\" height=\"5\" rx=\"2.5\" fill=\"#94A3B8\" />\n",
            (total_w - 134.0) / 2.0,
            total_h - 13.0
        ));
    } else if platform == PreviewPlatform::Android {
        svg.push_str(&format!(
            "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"108\" height=\"4\" rx=\"2\" fill=\"#64748B\" />\n",
            (total_w - 108.0) / 2.0,
            total_h - 11.0
        ));
    }

    svg.push_str("</svg>\n");
    (svg, ctx.nodes_rendered)
}

impl<'a> SvgCtx<'a> {
    fn resolve_color(&self, raw: &str) -> String {
        let trimmed = raw.trim().trim_matches('"');
        if let Some(tok) = trimmed.strip_prefix("theme.") {
            if let Some(val) = self.theme_tokens.get(tok) {
                return val.clone();
            }
        }
        if trimmed.starts_with('#') && (trimmed.len() == 4 || trimmed.len() == 7 || trimmed.len() == 9) {
            if trimmed[1..].chars().all(|c| c.is_ascii_hexdigit()) {
                return trimmed.to_string();
            }
        }
        if trimmed.starts_with("#S_") || trimmed.starts_with("#C_") {
            if let Some(val) = self.signals.get(&NodeId::new(trimmed)) {
                return signal_to_text(val);
            }
        }
        if trimmed.eq_ignore_ascii_case("transparent") {
            return "none".to_string();
        }
        trimmed.to_string()
    }

    fn prop_str(&self, node: &UiNode, name: &str, pos: Option<usize>) -> Option<String> {
        let arg = node
            .args
            .iter()
            .find_map(|a| match a {
                UiArg::Named { key, value } if key == name => Some(value.as_ref()),
                _ => None,
            })
            .or_else(|| pos.and_then(|i| node.args.get(i)))?;
        match arg {
            UiArg::Str(s) | UiArg::HexColor(s) | UiArg::Ident(s) => Some(s.clone()),
            UiArg::ThemeToken(tok) => Some(format!("theme.{tok}")),
            UiArg::NodeRef(id) => Some(id.as_str().to_string()),
            UiArg::Int(n) => Some(format!("{n}")),
            UiArg::Float(n) => Some(format!("{n}")),
            UiArg::Bool(b) => Some(format!("{b}")),
            UiArg::Percent(p) => Some(format!("{p}%")),
            UiArg::Expr(_) | UiArg::Named { .. } => None,
        }
    }

    fn prop_f32(&self, node: &UiNode, name: &str, pos: Option<usize>, default: f32) -> f32 {
        let Some(arg) = node
            .args
            .iter()
            .find_map(|a| match a {
                UiArg::Named { key, value } if key == name => Some(value.as_ref()),
                _ => None,
            })
            .or_else(|| pos.and_then(|i| node.args.get(i)))
        else {
            return default;
        };
        match arg {
            UiArg::Int(n) => *n as f32,
            UiArg::Float(n) => *n as f32,
            UiArg::Str(s) => s.parse::<f32>().unwrap_or(default),
            _ => default,
        }
    }

    fn prop_bool(&self, node: &UiNode, name: &str, default: bool) -> bool {
        let Some(arg) = node.args.iter().find_map(|a| match a {
            UiArg::Named { key, value } if key == name => Some(value.as_ref()),
            _ => None,
        }) else {
            return default;
        };
        match arg {
            UiArg::Bool(b) => *b,
            UiArg::NodeRef(id) => matches!(self.signals.get(id), Some(SignalValue::Bool(true))),
            _ => default,
        }
    }

    fn body_strings(&self, node: &UiNode) -> Vec<String> {
        match &node.body {
            UiBody::Text { template, .. } => vec![template.clone()],
            UiBody::Options(v) => v.clone(),
            _ => Vec::new(),
        }
    }

    fn resolve_text(&self, template: &str, locals: &BTreeMap<String, SignalValue>) -> String {
        if locals.is_empty() {
            self.signals.resolve_text(template)
        } else {
            self.signals.resolve_text_with_locals(template, locals)
        }
    }

    fn push_box_rect(
        &mut self,
        node: &UiNode,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        default_bg: &str,
        default_r: f32,
    ) {
        let r = self.prop_f32(node, "r", None, default_r);
        let bg_raw = self.prop_str(node, "bg", None);
        let bg_end_raw = self.prop_str(node, "bg_end", None);
        let opacity = self.prop_f32(node, "opacity", None, 1.0);
        let border = self.prop_str(node, "border", None).map(|c| self.resolve_color(&c));
        let border_w = self.prop_f32(node, "border_w", None, if border.is_some() { 1.0 } else { 0.0 });

        let fill = if let (Some(start), Some(end)) = (bg_raw.as_deref(), bg_end_raw.as_deref()) {
            let gid = format!("aion-g{}", self.grad_counter);
            self.grad_counter += 1;
            let c1 = self.resolve_color(start);
            let c2 = self.resolve_color(end);
            self.defs.push(format!(
                "<linearGradient id=\"{gid}\" x1=\"0%\" y1=\"0%\" x2=\"100%\" y2=\"100%\"><stop offset=\"0%\" stop-color=\"{c1}\" /><stop offset=\"100%\" stop-color=\"{c2}\" /></linearGradient>"
            ));
            format!("url(#{gid})")
        } else if let Some(b) = bg_raw.as_deref() {
            self.resolve_color(b)
        } else {
            default_bg.to_string()
        };

        if fill == "none" && border.is_none() {
            return;
        }
        let stroke_attr = match border {
            Some(ref sc) if border_w > 0.0 => format!(" stroke=\"{sc}\" stroke-width=\"{border_w:.1}\""),
            _ => String::new(),
        };
        let op_attr = if (opacity - 1.0).abs() > 0.01 {
            format!(" opacity=\"{opacity:.2}\"")
        } else {
            String::new()
        };
        self.out.push(format!(
            "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"{r:.1}\" fill=\"{fill}\"{stroke_attr}{op_attr} />",
            w.max(0.0),
            h.max(0.0)
        ));
    }

    fn render_node(
        &mut self,
        id: &NodeId,
        dx: f32,
        dy: f32,
        locals: &BTreeMap<String, SignalValue>,
        depth: usize,
    ) {
        if depth > 48 {
            return;
        }
        let Some(node) = self.nodes.get(id).copied() else {
            return;
        };
        let Some(bx) = self.boxes.get(id) else {
            return;
        };

        // Respect `visible:#S_bool`
        if node.args.iter().any(|a| matches!(a, UiArg::Named { key, .. } if key == "visible"))
            && !self.prop_bool(node, "visible", true)
        {
            return;
        }

        let x = bx.x + dx;
        let y = bx.y + dy;
        let w = bx.width.max(0.0);
        let h = bx.height.max(0.0);
        self.nodes_rendered += 1;

        match node.widget.as_str() {
            "ROOT" => {
                self.push_box_rect(node, x, y, w, h, "#F8FAFC", 0.0);
                self.render_children(node, dx, dy, locals, depth + 1);
            }
            "FLEX" | "NAV" => {
                let default_bg = if node.widget == "NAV" { "#0F172A" } else { "none" };
                self.push_box_rect(node, x, y, w, h, default_bg, 0.0);
                self.render_children(node, dx, dy, locals, depth + 1);
            }
            "ROUTER" => {
                if let UiBody::Children(children) = &node.body {
                    let chosen = self
                        .active_route
                        .filter(|r| children.contains(r))
                        .cloned()
                        .or_else(|| {
                            node.args.iter().find_map(|a| match a {
                                UiArg::Named { key, value } if key == "initial" => {
                                    match value.as_ref() {
                                        UiArg::NodeRef(id) => Some(id.clone()),
                                        _ => None,
                                    }
                                }
                                UiArg::NodeRef(id) => Some(id.clone()),
                                _ => None,
                            })
                        })
                        .or_else(|| children.first().cloned());
                    if let Some(screen_id) = chosen {
                        self.render_node(&screen_id, dx, dy, locals, depth + 1);
                    }
                }
            }
            "MODAL" => {
                let is_open = self.prop_bool(node, "open", false);
                if !is_open {
                    return;
                }
                self.out.push(format!(
                    "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" fill=\"rgba(15,23,42,0.45)\" />"
                ));
                self.render_children(node, dx, dy, locals, depth + 1);
            }
            "LIST" => {
                self.push_box_rect(node, x, y, w, h, "none", 0.0);
                let bind_sig = node.args.iter().find_map(|a| match a {
                    UiArg::Named { key, value } if key == "bind" => match value.as_ref() {
                        UiArg::NodeRef(id) => Some(id.clone()),
                        _ => None,
                    },
                    _ => None,
                });
                let dir = self
                    .prop_str(node, "dir", None)
                    .unwrap_or_else(|| "col".to_string());
                let gap = self.prop_f32(node, "gap", None, 8.0);
                if let (Some(sig_id), UiBody::Children(children)) = (bind_sig, &node.body) {
                    if let (Some(SignalValue::List(items)), Some(tpl_id)) =
                        (self.signals.get(&sig_id), children.first())
                    {
                        let tpl_h = self.boxes.get(tpl_id).map(|b| b.height).unwrap_or(40.0);
                        let tpl_w = self.boxes.get(tpl_id).map(|b| b.width).unwrap_or(w);
                        let mut off = 0.0_f32;
                        for (idx, item) in items.iter().enumerate() {
                            if idx >= 12 || off > h + 40.0 {
                                break;
                            }
                            let mut row_locals = locals.clone();
                            row_locals.insert("item".to_string(), item.clone());
                            row_locals.insert("index".to_string(), SignalValue::I32(idx as i32));
                            if dir == "row" {
                                self.render_node(tpl_id, dx + off, dy, &row_locals, depth + 1);
                                off += tpl_w + gap;
                            } else {
                                self.render_node(tpl_id, dx, dy + off, &row_locals, depth + 1);
                                off += tpl_h + gap;
                            }
                        }
                        return;
                    }
                }
                self.render_children(node, dx, dy, locals, depth + 1);
            }
            "BTN" => {
                self.push_box_rect(node, x, y, w, h, "#2563EB", 8.0);
                if let UiBody::Children(children) = &node.body {
                    if children.len() == 1 {
                        if let Some(child) = self.nodes.get(&children[0]).copied() {
                            if child.widget == "TXT"
                                && self.prop_str(child, "align", None).is_none()
                            {
                                let size = self.prop_f32(child, "size", None, 14.0);
                                let weight = self
                                    .prop_str(child, "weight", None)
                                    .unwrap_or_else(|| "600".to_string());
                                let color = self
                                    .prop_str(child, "color", None)
                                    .map(|c| self.resolve_color(&c))
                                    .unwrap_or_else(|| "#FFFFFF".to_string());
                                let raw = self
                                    .body_strings(child)
                                    .first()
                                    .cloned()
                                    .unwrap_or_default();
                                let txt = self.resolve_text(&raw, locals);
                                let tx = x + w / 2.0;
                                let ty = y + (h + size * 0.72) / 2.0;
                                self.nodes_rendered += 1;
                                self.out.push(format!(
                                    "<text x=\"{tx:.1}\" y=\"{ty:.1}\" text-anchor=\"middle\" font-family=\"-apple-system,Segoe UI,Roboto,sans-serif\" font-size=\"{size:.1}\" font-weight=\"{weight}\" fill=\"{color}\">{}</text>",
                                    xml_escape(&txt)
                                ));
                                return;
                            }
                        }
                    }
                }
                self.render_children(node, dx, dy, locals, depth + 1);
            }
            "TXT" => {
                let size = self.prop_f32(node, "size", None, 14.0);
                let weight = self.prop_str(node, "weight", None).unwrap_or_else(|| "400".to_string());
                let color = self
                    .prop_str(node, "color", None)
                    .map(|c| self.resolve_color(&c))
                    .unwrap_or_else(|| "#0F172A".to_string());
                let align = self.prop_str(node, "align", None).unwrap_or_else(|| "left".to_string());
                let raw = self.body_strings(node).first().cloned().unwrap_or_default();
                let txt = self.resolve_text(&raw, locals);
                let (anchor, tx) = match align.as_str() {
                    "center" => ("middle", x + w / 2.0),
                    "right" | "end" => ("end", x + w),
                    _ => ("start", x),
                };
                // Simple word-wrap in SVG preview when text exceeds its measured box width
                let avg_char_w = size * 0.56;
                let max_chars = if w > 24.0 && (txt.chars().count() as f32 * avg_char_w) > w * 1.05 {
                    ((w / avg_char_w).floor() as usize).max(8)
                } else {
                    usize::MAX
                };
                let mut lines: Vec<String> = Vec::new();
                if max_chars < usize::MAX {
                    let mut cur = String::new();
                    for word in txt.split_whitespace() {
                        if cur.is_empty() {
                            cur.push_str(word);
                        } else if cur.chars().count() + 1 + word.chars().count() <= max_chars {
                            cur.push(' ');
                            cur.push_str(word);
                        } else {
                            lines.push(std::mem::take(&mut cur));
                            cur.push_str(word);
                        }
                    }
                    if !cur.is_empty() {
                        lines.push(cur);
                    }
                }
                if lines.len() <= 1 {
                    let ty = y + (h + size * 0.72) / 2.0;
                    self.out.push(format!(
                        "<text x=\"{tx:.1}\" y=\"{ty:.1}\" text-anchor=\"{anchor}\" font-family=\"-apple-system,Segoe UI,Roboto,sans-serif\" font-size=\"{size:.1}\" font-weight=\"{weight}\" fill=\"{color}\">{}</text>",
                        xml_escape(&txt)
                    ));
                } else {
                    let line_h = size * 1.25;
                    let total_h = line_h * lines.len() as f32;
                    let start_y = y + ((h - total_h).max(0.0)) / 2.0 + size * 0.88;
                    self.out.push(format!(
                        "<text x=\"{tx:.1}\" y=\"{start_y:.1}\" text-anchor=\"{anchor}\" font-family=\"-apple-system,Segoe UI,Roboto,sans-serif\" font-size=\"{size:.1}\" font-weight=\"{weight}\" fill=\"{color}\">"
                    ));
                    for (i, line) in lines.iter().enumerate() {
                        if i == 0 {
                            self.out.push(format!("<tspan x=\"{tx:.1}\">{}</tspan>", xml_escape(line)));
                        } else {
                            self.out.push(format!(
                                "<tspan x=\"{tx:.1}\" dy=\"{line_h:.1}\">{}</tspan>",
                                xml_escape(line)
                            ));
                        }
                    }
                    self.out.push("</text>".to_string());
                }
            }
            "INP" => {
                self.push_box_rect(node, x, y, w, h, "#FFFFFF", 8.0);
                if self.prop_str(node, "border", None).is_none() {
                    let r = self.prop_f32(node, "r", None, 8.0);
                    self.out.push(format!(
                        "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" rx=\"{r:.1}\" fill=\"none\" stroke=\"#CBD5E1\" stroke-width=\"1\" />"
                    ));
                }
                let bound_val = self.bound_signal_text(node);
                let placeholder = self.body_strings(node).first().cloned().unwrap_or_default();
                let inp_type = self.prop_str(node, "type", None).unwrap_or_default();
                let raw_val = bound_val.as_deref().unwrap_or("").trim();
                let is_empty = raw_val.is_empty()
                    || (inp_type.eq_ignore_ascii_case("date")
                        && (raw_val == "01/01/1970" || raw_val == "1/1/1970"));
                let display = if !is_empty {
                    if inp_type.eq_ignore_ascii_case("date") {
                        let fmt = self.prop_str(node, "format", None).unwrap_or_else(|| "YYYY-MM-DD".to_string());
                        let disp_fmt = self.prop_str(node, "display_format", None).unwrap_or_default();
                        let target_fmt = if disp_fmt.trim().is_empty() { fmt.as_str() } else { disp_fmt.as_str() };
                        if let Some(ts) = aion_ast::stdlib_helpers::parse_date_strict_ms(raw_val, &fmt)
                            .or_else(|| aion_ast::stdlib_helpers::parse_date_strict_ms(raw_val, "YYYY-MM-DD"))
                        {
                            let (y, m, d, _, _, _, _) = aion_ast::stdlib_helpers::date_parts_utc(ts);
                            aion_ast::stdlib_helpers::format_date_ymd(y, m, d, target_fmt)
                        } else {
                            raw_val.to_string()
                        }
                    } else {
                        bound_val.unwrap_or_default()
                    }
                } else {
                    self.resolve_text(&placeholder, locals)
                };
                let color = if !is_empty { "#0F172A" } else { "#94A3B8" };
                self.out.push(format!(
                    "<text x=\"{:.1}\" y=\"{:.1}\" font-family=\"-apple-system,Segoe UI,Roboto,sans-serif\" font-size=\"13\" fill=\"{color}\">{}</text>",
                    x + 12.0,
                    y + h / 2.0 + 4.5,
                    xml_escape(&display)
                ));
            }
            "SEL" => {
                self.push_box_rect(node, x, y, w, h, "#FFFFFF", 8.0);
                let r = self.prop_f32(node, "r", None, 8.0);
                self.out.push(format!(
                    "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" rx=\"{r:.1}\" fill=\"none\" stroke=\"#CBD5E1\" stroke-width=\"1\" />"
                ));
                let bound = self.bound_signal_text(node).unwrap_or_default();
                let opts = self.body_strings(node);
                let label = opts
                    .iter()
                    .find_map(|o| {
                        let (val, lbl) = o.split_once('|').unwrap_or((o, o));
                        if val == bound {
                            Some(lbl.to_string())
                        } else {
                            None
                        }
                    })
                    .unwrap_or_else(|| {
                        if !bound.is_empty() {
                            bound
                        } else {
                            opts.first()
                                .map(|o| o.split_once('|').map(|(_, l)| l).unwrap_or(o).to_string())
                                .unwrap_or_else(|| "Select...".to_string())
                        }
                    });
                self.out.push(format!(
                    "<text x=\"{:.1}\" y=\"{:.1}\" font-family=\"-apple-system,Segoe UI,Roboto,sans-serif\" font-size=\"13\" fill=\"#0F172A\">{}</text>",
                    x + 12.0,
                    y + h / 2.0 + 4.5,
                    xml_escape(&label)
                ));
                let cx = x + w - 16.0;
                let cy = y + h / 2.0;
                self.out.push(format!(
                    "<polyline points=\"{:.1},{:.1} {:.1},{:.1} {:.1},{:.1}\" fill=\"none\" stroke=\"#64748B\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\" />",
                    cx - 4.0, cy - 2.0, cx, cy + 2.5, cx + 4.0, cy - 2.0
                ));
            }
            "SW" => {
                let on = self.bound_signal_bool(node);
                let off_col = self
                    .prop_str(node, "off", None)
                    .map(|c| self.resolve_color(&c))
                    .unwrap_or_else(|| "#CBD5E1".to_string());
                let on_col = self
                    .prop_str(node, "on", None)
                    .map(|c| self.resolve_color(&c))
                    .unwrap_or_else(|| "#2563EB".to_string());
                let track = if on { on_col } else { off_col };
                let rx = h / 2.0;
                let thumb_r = (h / 2.0 - 3.0).max(4.0);
                let thumb_x = if on { x + w - rx } else { x + rx };
                self.out.push(format!(
                    "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" rx=\"{rx:.1}\" fill=\"{track}\" />"
                ));
                self.out.push(format!(
                    "<circle cx=\"{thumb_x:.1}\" cy=\"{:.1}\" r=\"{thumb_r:.1}\" fill=\"#FFFFFF\" />",
                    y + h / 2.0
                ));
            }
            "IMG" => {
                let r = self.prop_f32(node, "r", None, 8.0);
                let src = self.body_strings(node).first().cloned().unwrap_or_default();
                let resolved = self.resolve_text(&src, locals);
                self.out.push(format!(
                    "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" rx=\"{r:.1}\" fill=\"#E2E8F0\" stroke=\"#CBD5E1\" />"
                ));
                self.out.push(format!(
                    "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-family=\"-apple-system,Segoe UI,Roboto,sans-serif\" font-size=\"10\" fill=\"#64748B\">IMG {}</text>",
                    x + w / 2.0,
                    y + h / 2.0 + 3.5,
                    xml_escape(truncate_str(&resolved, 18))
                ));
            }
            "ICON" => {
                let size = self.prop_f32(node, "size", None, w.min(h).max(16.0));
                let color = self
                    .prop_str(node, "color", None)
                    .map(|c| self.resolve_color(&c))
                    .unwrap_or_else(|| "#0F172A".to_string());
                let name = self.body_strings(node).first().cloned().unwrap_or_default();
                let resolved = self.resolve_text(&name, locals);
                let cx = x + w / 2.0;
                let cy = y + h / 2.0;
                let std_map = aion_ext::icons::std_icons();
                if let Some(path_d) = std_map.get(resolved.trim()) {
                    let scale = size / 24.0;
                    let tx = cx - size / 2.0;
                    let ty = cy - size / 2.0;
                    self.out.push(format!(
                        "<g transform=\"translate({tx:.2},{ty:.2}) scale({scale:.4})\"><path d=\"{path_d}\" fill=\"none\" stroke=\"{color}\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\" /></g>"
                    ));
                } else {
                    let r = (size * 0.42).max(5.0);
                    self.out.push(format!(
                        "<circle cx=\"{cx:.1}\" cy=\"{cy:.1}\" r=\"{r:.1}\" fill=\"none\" stroke=\"{color}\" stroke-width=\"1.8\" />"
                    ));
                    let glyph = resolved.chars().next().unwrap_or('•').to_ascii_uppercase();
                    self.out.push(format!(
                        "<text x=\"{cx:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-family=\"ui-monospace,monospace\" font-size=\"{:.1}\" font-weight=\"700\" fill=\"{color}\">{glyph}</text>",
                        cy + size * 0.14,
                        (size * 0.42).max(7.0)
                    ));
                }
            }
            "PROG" => {
                let pct = self.bound_signal_f64(node).clamp(0.0, 100.0) as f32;
                let r = self.prop_f32(node, "r", None, h / 2.0);
                let track = self
                    .prop_str(node, "track", None)
                    .map(|c| self.resolve_color(&c))
                    .unwrap_or_else(|| "#E2E8F0".to_string());
                let fill = self
                    .prop_str(node, "fill", None)
                    .map(|c| self.resolve_color(&c))
                    .unwrap_or_else(|| "#2563EB".to_string());
                self.out.push(format!(
                    "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" rx=\"{r:.1}\" fill=\"{track}\" />"
                ));
                let fw = w * (pct / 100.0);
                if fw > 0.5 {
                    self.out.push(format!(
                        "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{fw:.1}\" height=\"{h:.1}\" rx=\"{r:.1}\" fill=\"{fill}\" />"
                    ));
                }
            }
            "RING" => {
                let pct = self.bound_signal_f64(node).clamp(0.0, 100.0);
                let thickness = self.prop_f32(node, "thickness", None, 10.0);
                let track = self
                    .prop_str(node, "track", None)
                    .map(|c| self.resolve_color(&c))
                    .unwrap_or_else(|| "#E2E8F0".to_string());
                let fill = self
                    .prop_str(node, "fill", None)
                    .or_else(|| self.prop_str(node, "color", None))
                    .map(|c| self.resolve_color(&c))
                    .unwrap_or_else(|| "#2563EB".to_string());
                let cx = x + w / 2.0;
                let cy = y + h / 2.0;
                let r = ((w.min(h) - thickness) / 2.0).max(4.0);
                let circ = 2.0 * std::f32::consts::PI * r;
                let dash = circ * (pct as f32 / 100.0);
                self.out.push(format!(
                    "<circle cx=\"{cx:.1}\" cy=\"{cy:.1}\" r=\"{r:.1}\" fill=\"none\" stroke=\"{track}\" stroke-width=\"{thickness:.1}\" />"
                ));
                self.out.push(format!(
                    "<circle cx=\"{cx:.1}\" cy=\"{cy:.1}\" r=\"{r:.1}\" fill=\"none\" stroke=\"{fill}\" stroke-width=\"{thickness:.1}\" stroke-dasharray=\"{dash:.1} {circ:.1}\" stroke-linecap=\"round\" transform=\"rotate(-90 {cx:.1} {cy:.1})\" />"
                ));
                if let Some(lbl) = self.prop_str(node, "label", None) {
                    if !lbl.is_empty() {
                        let fs = (w.min(h) * 0.24).max(10.0);
                        let safe_lbl = xml_escape(&lbl);
                        self.out.push(format!(
                            "<text x=\"{cx:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-family=\"system-ui, sans-serif\" font-size=\"{fs:.1}\" font-weight=\"600\" fill=\"#0F172A\">{safe_lbl}</text>",
                            cy + fs * 0.35
                        ));
                    }
                }
            }
            "CANVAS" => {
                self.push_box_rect(node, x, y, w, h, "#0F172A", 0.0);
                let bind_sig = node.args.iter().find_map(|a| match a {
                    UiArg::Named { key, value } if key == "bind" => match value.as_ref() {
                        UiArg::NodeRef(id) => Some(id.clone()),
                        _ => None,
                    },
                    _ => None,
                });
                if let Some(sig_id) = bind_sig {
                    if let Some(SignalValue::List(cmds)) = self.signals.get(&sig_id) {
                        for cmd in cmds {
                            if let SignalValue::Map(map) = cmd {
                                self.render_canvas_cmd(map, x, y);
                            }
                        }
                    }
                }
            }
            _ => {
                // External `#EXT` widget placeholder
                self.push_box_rect(node, x, y, w, h, "#F1F5F9", 8.0);
                self.out.push(format!(
                    "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" rx=\"8\" fill=\"none\" stroke=\"#94A3B8\" stroke-dasharray=\"4 2\" />"
                ));
                self.out.push(format!(
                    "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-family=\"ui-monospace,monospace\" font-size=\"10\" fill=\"#475569\">{}</text>",
                    x + w / 2.0,
                    y + h / 2.0 + 3.5,
                    xml_escape(&node.widget)
                ));
            }
        }
        let _ = &self.overflow_ids;
    }

    fn render_children(
        &mut self,
        node: &UiNode,
        dx: f32,
        dy: f32,
        locals: &BTreeMap<String, SignalValue>,
        depth: usize,
    ) {
        if let UiBody::Children(children) = &node.body {
            for child_id in children {
                self.render_node(child_id, dx, dy, locals, depth);
            }
        }
    }

    fn render_canvas_cmd(&mut self, map: &BTreeMap<String, SignalValue>, ox: f32, oy: f32) {
        let op = map
            .get("op")
            .map(signal_to_text)
            .unwrap_or_default();
        let num = |k: &str, d: f64| -> f64 {
            map.get(k).and_then(|v| v.as_f64()).unwrap_or(d)
        };
        let col = |k: &str| -> Option<String> {
            map.get(k)
                .map(signal_to_text)
                .filter(|s| !s.is_empty())
                .map(|s| self.resolve_color(&s))
        };
        let fill = col("fill").unwrap_or_else(|| "none".to_string());
        let stroke = col("stroke");
        let sw = num("sw", 1.0);
        let stroke_attr = match stroke {
            Some(ref s) => format!(" stroke=\"{s}\" stroke-width=\"{sw:.1}\""),
            None => String::new(),
        };

        match op.as_str() {
            "rect" => {
                let x = ox + num("x", 0.0) as f32;
                let y = oy + num("y", 0.0) as f32;
                let w = num("w", 0.0) as f32;
                let h = num("h", 0.0) as f32;
                let r = num("r", 0.0) as f32;
                self.out.push(format!(
                    "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" rx=\"{r:.1}\" fill=\"{fill}\"{stroke_attr} />"
                ));
            }
            "circle" => {
                let cx = ox + num("cx", 0.0) as f32;
                let cy = oy + num("cy", 0.0) as f32;
                let r = num("r", 0.0) as f32;
                self.out.push(format!(
                    "<circle cx=\"{cx:.1}\" cy=\"{cy:.1}\" r=\"{r:.1}\" fill=\"{fill}\"{stroke_attr} />"
                ));
            }
            "arc" => {
                let cx = ox + num("cx", 0.0) as f32;
                let cy = oy + num("cy", 0.0) as f32;
                let r = num("r", 0.0) as f32;
                let start_deg = num("start", 0.0);
                let sweep_deg = num("sweep", 90.0).clamp(-359.9, 359.9);
                let a1 = start_deg.to_radians();
                let a2 = (start_deg + sweep_deg).to_radians();
                let x1 = cx + r * a1.cos() as f32;
                let y1 = cy + r * a1.sin() as f32;
                let x2 = cx + r * a2.cos() as f32;
                let y2 = cy + r * a2.sin() as f32;
                let large_arc = if sweep_deg.abs() > 180.0 { 1 } else { 0 };
                let sweep_flag = if sweep_deg >= 0.0 { 1 } else { 0 };
                self.out.push(format!(
                    "<path d=\"M {x1:.1} {y1:.1} A {r:.1} {r:.1} 0 {large_arc} {sweep_flag} {x2:.1} {y2:.1}\" fill=\"{fill}\"{stroke_attr} stroke-linecap=\"round\" />"
                ));
            }
            "path" => {
                if let Some(SignalValue::List(pts)) = map.get("pts") {
                    let closed = matches!(map.get("closed"), Some(SignalValue::Bool(true)));
                    let mut d = String::new();
                    for (i, pt) in pts.iter().enumerate() {
                        if let SignalValue::List(coords) = pt {
                            let px = ox + coords.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                            let py = oy + coords.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                            if i == 0 {
                                d.push_str(&format!("M {px:.1} {py:.1}"));
                            } else {
                                d.push_str(&format!(" L {px:.1} {py:.1}"));
                            }
                        }
                    }
                    if closed && !d.is_empty() {
                        d.push_str(" Z");
                    }
                    if !d.is_empty() {
                        self.out.push(format!(
                            "<path d=\"{d}\" fill=\"{fill}\"{stroke_attr} stroke-linecap=\"round\" stroke-linejoin=\"round\" />"
                        ));
                    }
                }
            }
            "line" => {
                let x1 = ox + num("x1", 0.0) as f32;
                let y1 = oy + num("y1", 0.0) as f32;
                let x2 = ox + num("x2", 0.0) as f32;
                let y2 = oy + num("y2", 0.0) as f32;
                let sc = col("stroke").unwrap_or_else(|| "#FFFFFF".to_string());
                self.out.push(format!(
                    "<line x1=\"{x1:.1}\" y1=\"{y1:.1}\" x2=\"{x2:.1}\" y2=\"{y2:.1}\" stroke=\"{sc}\" stroke-width=\"{sw:.1}\" />"
                ));
            }
            "text" => {
                let tx = ox + num("x", 0.0) as f32;
                let ty = oy + num("y", 0.0) as f32;
                let sz = num("size", 12.0) as f32;
                let txt = map.get("text").map(signal_to_text).unwrap_or_default();
                let tc = col("color").unwrap_or_else(|| "#FFFFFF".to_string());
                self.out.push(format!(
                    "<text x=\"{tx:.1}\" y=\"{ty:.1}\" font-family=\"-apple-system,Segoe UI,Roboto,sans-serif\" font-size=\"{sz:.1}\" fill=\"{tc}\">{}</text>",
                    xml_escape(&txt)
                ));
            }
            "pixel" => {
                let px = ox + num("x", 0.0) as f32;
                let py = oy + num("y", 0.0) as f32;
                let sz = num("size", 1.0) as f32;
                let pc = col("color").unwrap_or_else(|| "#FFFFFF".to_string());
                self.out.push(format!(
                    "<rect x=\"{px:.1}\" y=\"{py:.1}\" width=\"{sz:.1}\" height=\"{sz:.1}\" fill=\"{pc}\" />"
                ));
            }
            "pixels" => {
                let sz = num("size", 1.0) as f32;
                let pc = col("color").unwrap_or_else(|| "#FFFFFF".to_string());
                if let Some(SignalValue::List(pts)) = map.get("pts") {
                    for pt in pts {
                        if let SignalValue::List(coords) = pt {
                            if coords.len() >= 2 {
                                let px = ox + coords[0].as_f64().unwrap_or(0.0) as f32;
                                let py = oy + coords[1].as_f64().unwrap_or(0.0) as f32;
                                self.out.push(format!(
                                    "<rect x=\"{px:.1}\" y=\"{py:.1}\" width=\"{sz:.1}\" height=\"{sz:.1}\" fill=\"{pc}\" />"
                                ));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn bound_signal_value(&self, node: &UiNode) -> Option<&SignalValue> {
        let sig_id = node.args.iter().find_map(|a| match a {
            UiArg::Named { key, value } if key == "bind" => match value.as_ref() {
                UiArg::NodeRef(id) => Some(id),
                _ => None,
            },
            _ => None,
        })?;
        self.signals.get(sig_id)
    }

    fn bound_signal_text(&self, node: &UiNode) -> Option<String> {
        self.bound_signal_value(node).map(signal_to_text)
    }

    fn bound_signal_bool(&self, node: &UiNode) -> bool {
        matches!(self.bound_signal_value(node), Some(SignalValue::Bool(true)))
    }

    fn bound_signal_f64(&self, node: &UiNode) -> f64 {
        self.bound_signal_value(node)
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
    }
}

fn json_to_signal_value(val: &Value) -> SignalValue {
    match val {
        Value::Null => SignalValue::Null,
        Value::Bool(b) => SignalValue::Bool(*b),
        Value::String(s) => SignalValue::Str(s.clone()),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                SignalValue::I32(i as i32)
            } else if let Some(f) = n.as_f64() {
                SignalValue::F64(f)
            } else {
                SignalValue::Null
            }
        }
        Value::Array(arr) => SignalValue::List(arr.iter().map(json_to_signal_value).collect()),
        Value::Object(obj) => SignalValue::Map(
            obj.iter()
                .map(|(k, v)| (k.clone(), json_to_signal_value(v)))
                .collect(),
        ),
    }
}

fn signal_to_text(v: &SignalValue) -> String {
    match v {
        SignalValue::Null => String::new(),
        SignalValue::Bool(b) => b.to_string(),
        SignalValue::I32(n) => n.to_string(),
        SignalValue::F64(n) => {
            if n.fract().abs() < 1e-9 {
                format!("{:.0}", n)
            } else {
                format!("{:.2}", n)
            }
        }
        SignalValue::Str(s) => s.clone(),
        SignalValue::List(items) => format!("[{} items]", items.len()),
        SignalValue::Map(map) => format!("{{{} keys}}", map.len()),
    }
}

fn truncate_str(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use aion_parser::parse_program;

    const SAMPLE_APP: &str = r##"
#THEME[mode:#S_dark]{primary:#2563EB | #60A5FA, surface:#FFFFFF | #1E293B, text:#0F172A | #F8FAFC}
#S_dark:bool = false
#S_count:i32 = 1
#S_name:str = ""
#S_modal:bool = false
#C_pct:f64 = #S_count * 25
#S_items:list<map<str,any>> = [{title:"Alpha"}, {title:"Beta"}]

#N_root:ROOT[pad_x:0, pad_y:0, w:100%, h:100%, bg:theme.surface]{#N_shell, #N_dlg}
#N_shell:FLEX[dir:col, gap:8, pad:12]{#N_nav, #N_router}
#N_nav:NAV[w:100%, h:48, bg:#0F172A]{#N_tab_home, #N_tab_cards}
#N_tab_home:BTN[w:100, h:34, r:6, bg:theme.primary]{#N_lbl_home} @tap->NAV(#N_scr_home)
#N_tab_cards:BTN[w:100, h:34, r:6, bg:#334155]{#N_lbl_cards} @tap->NAV(#N_scr_cards)
#N_lbl_home:TXT[size:13, weight:600, color:#FFFFFF]{"Inicio"}
#N_lbl_cards:TXT[size:13, weight:600, color:#FFFFFF]{"Tarjetas"}

#N_router:ROUTER[initial:#N_scr_home]{#N_scr_home, #N_scr_cards}
#N_scr_home:FLEX[dir:col, gap:10]{#N_title, #N_inp, #N_sw, #N_prog, #N_ring, #N_btn_inc}
#N_title:TXT[size:18, weight:700, color:theme.text]{"Conteo: {#S_count}"}
#N_inp:INP[w:240, h:40, r:8, bg:#FFFFFF, bind:#S_name]{"Nombre..."}
#N_sw:SW[w:52, h:30, off:#CBD5E1, on:#2563EB, bind:#S_dark]
#N_prog:PROG[w:240, h:10, r:5, track:#E2E8F0, fill:#2563EB, bind:#C_pct]
#N_ring:RING[size:80, thickness:8, track:#E2E8F0, fill:#22C55E, bind:#C_pct]
#N_btn_inc:BTN[w:140, h:40, r:8, bg:theme.primary]{#N_lbl_inc} @tap->#S_count = #S_count + 1
#N_lbl_inc:TXT[size:14, weight:600, color:#FFFFFF]{"Sumar"}

#N_scr_cards:FLEX[dir:col, gap:8]{#N_cards_hdr, #N_list}
#N_cards_hdr:TXT[size:18, weight:700, color:theme.text]{"Lista Tarjetas"}
#N_list:LIST[dir:col, gap:6, bind:#S_items]{#N_row}
#N_row:TXT[size:14, weight:500, color:theme.text]{"{item.title}"}

#N_dlg:MODAL[open:#S_modal]{#N_dlg_box}
#N_dlg_box:FLEX[dir:col, pad:16, bg:#FFFFFF, r:12, w:260, h:100]{#N_dlg_txt}
#N_dlg_txt:TXT[size:14, weight:600, color:#0F172A]{"Confirmar acción"}
"##;

    #[test]
    fn renders_web_android_and_ios_svg_with_preload_and_nav() {
        let prog = parse_program(SAMPLE_APP).expect("parse sample app");
        let tmp = std::env::temp_dir().join("aion_preview_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        for (platform, viewport, marker) in [
            ("web", "desktop", "AION Web Preview"),
            ("android", "mobile", "Android · 412×915"),
            ("ios", "mobile", "9:41"),
        ] {
            let out_svg = tmp.join(format!("{platform}_{viewport}.svg"));
            let args = json!({
                "platform": platform,
                "mode": "render",
                "viewport": viewport,
                "theme": "dark",
                "seed": { "#S_count": 3, "#S_modal": true },
                "steps": [
                    { "tap": "#N_btn_inc" },
                    { "nav": "#N_scr_cards" }
                ],
                "output_path": out_svg.display().to_string(),
                "assert": {
                    "#S_count": 4,
                    "active_route": "#N_scr_cards"
                }
            });
            let (payload, is_err) = run_preview(Some(&prog), None, &args).expect("run_preview");
            assert!(!is_err, "expected ok for {platform}: {payload}");
            assert_eq!(payload["ok"], true);
            assert_eq!(payload["active_route"], "#N_scr_cards");
            assert_eq!(payload["signals"]["#S_count"], 4);

            let svg = fs::read_to_string(&out_svg).expect("read svg");
            assert!(svg.starts_with("<svg "), "svg should start with <svg");
            assert!(svg.contains(marker), "missing platform frame marker '{marker}'");
            assert!(svg.contains("Lista Tarjetas"), "navigated screen missing");
            assert!(svg.contains("Alpha"), "LIST item Alpha missing");
            assert!(svg.contains("Beta"), "LIST item Beta missing");
            assert!(svg.contains("Confirmar acción"), "preloaded MODAL missing");
            assert!(svg.contains("#1E293B"), "dark theme token missing");
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn devices_mode_reports_all_three_platforms() {
        let args = json!({ "mode": "devices" });
        let (payload, is_err) = run_preview(None, None, &args).expect("devices report");
        assert!(!is_err);
        assert_eq!(payload["ok"], true);
        assert_eq!(payload["web"]["svg_render_available"], true);
        assert!(payload.get("android").is_some());
        assert!(payload.get("ios").is_some());
    }
}
