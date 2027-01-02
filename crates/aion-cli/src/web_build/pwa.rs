use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{json, Value};

use super::ProjectMeta;

const DEFAULT_THEME_COLOR: &str = "#1B365D";
const DEFAULT_BACKGROUND_COLOR: &str = "#F8FAFC";

const RESERVED_ROOT_FILES: &[&str] = &[
    "index.html",
    "aion_runtime.js",
    "aion_runtime.css",
    "aion_bundle.json",
    "core.bundle.json",
    "version.json",
    "schema.proto",
];

pub(crate) fn is_valid_css_hex_color(s: &str) -> bool {
    let Some(hex) = s.strip_prefix('#') else {
        return false;
    };
    matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

fn sanitize_color(candidate: Option<&str>, default: &str) -> String {
    candidate
        .map(str::trim)
        .filter(|s| is_valid_css_hex_color(s))
        .unwrap_or(default)
        .to_string()
}

fn escape_html_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Reads `(width, height)` from a PNG file's IHDR chunk without external image crates.
fn read_png_dimensions(path: &Path) -> Option<(u32, u32)> {
    let bytes = fs::read(path).ok()?;
    if bytes.len() < 24 || &bytes[0..8] != b"\x89PNG\r\n\x1a\n" || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if w > 0 && h > 0 {
        Some((w, h))
    } else {
        None
    }
}

fn png_sizes_attr(path: &Path, fallback: &str) -> String {
    match read_png_dimensions(path) {
        Some((w, h)) => format!("{w}x{h}"),
        None => fallback.to_string(),
    }
}

pub(crate) fn resolve_project_icon_path(project_dir: &Path, icon_cfg: Option<&str>) -> Option<std::path::PathBuf> {
    let raw_str = icon_cfg?.trim();
    if raw_str.is_empty() {
        return None;
    }
    let raw = Path::new(raw_str);
    let candidate = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        project_dir.join(raw)
    };
    candidate.is_file().then_some(candidate)
}

pub(crate) fn resize_png_with_sips(src: &Path, dst: &Path, size: u32, overwrite: bool) -> bool {
    if !overwrite && dst.is_file() {
        return true;
    }
    if let Some(parent) = dst.parent() {
        if fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    #[cfg(target_os = "macos")]
    {
        let status = Command::new("sips")
            .args(["-z", &size.to_string(), &size.to_string(), "-s", "format", "png"])
            .arg(src)
            .arg("--out")
            .arg(dst)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        matches!(status, Ok(s) if s.success() && dst.is_file())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (src, size);
        false
    }
}

fn try_resize_png_with_sips(src: &Path, dst: &Path, size: u32) -> bool {
    resize_png_with_sips(src, dst, size, false)
}

/// Recursively copies `src` into `dst`, skipping reserved root filenames and guarding
/// against self-referential copies when `dst` resides inside `src`.
fn copy_dir_recursive_skipping(src: &Path, dst: &Path, skip_root_files: &[&str], is_root: bool) {
    if !src.is_dir() {
        return;
    }
    if let (Ok(src_c), Ok(dst_c)) = (fs::canonicalize(src), fs::canonicalize(dst)) {
        if dst_c == src_c || dst_c.starts_with(&src_c) {
            return;
        }
    }
    let Ok(entries) = fs::read_dir(src) else {
        return;
    };
    if fs::create_dir_all(dst).is_err() {
        return;
    }
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name_os) = path.file_name() else {
            continue;
        };
        let name = name_os.to_string_lossy();
        if path.is_dir() {
            copy_dir_recursive_skipping(&path, &dst.join(name_os), &[], false);
        } else if path.is_file() {
            if is_root && skip_root_files.iter().any(|r| *r == name.as_ref()) {
                continue;
            }
            let _ = fs::copy(&path, dst.join(name_os));
        }
    }
}

/// Materializes project-configured `icon` from `aion.toml` into `out_dir` without
/// overwriting explicit icon files copied from `assets/icons/` or `web/icons/`.
fn materialize_project_icon(project_dir: &Path, out_dir: &Path, icon_cfg: &str) {
    let raw = Path::new(icon_cfg.trim());
    let src = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        project_dir.join(raw)
    };
    if !src.is_file() {
        return;
    }
    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let icons_dir = out_dir.join("icons");

    match ext.as_str() {
        "ico" => {
            let dst = out_dir.join("favicon.ico");
            if !dst.is_file() {
                let _ = fs::copy(&src, dst);
            }
        }
        "svg" => {
            let dst = icons_dir.join("icon.svg");
            if !dst.is_file() && fs::create_dir_all(&icons_dir).is_ok() {
                let _ = fs::copy(&src, dst);
            }
        }
        "png" => {
            if fs::create_dir_all(&icons_dir).is_err() {
                return;
            }
            let mut resized_any = false;
            for (filename, size) in [
                ("favicon-32.png", 32u32),
                ("apple-touch-icon.png", 180u32),
                ("icon-192.png", 192u32),
                ("icon-512.png", 512u32),
            ] {
                let dst = icons_dir.join(filename);
                if try_resize_png_with_sips(&src, &dst, size) {
                    resized_any = true;
                }
            }
            if !resized_any {
                let app_icon_dst = icons_dir.join("app-icon.png");
                if !app_icon_dst.is_file() {
                    let _ = fs::copy(&src, &app_icon_dst);
                }
                let apple_dst = icons_dir.join("apple-touch-icon.png");
                if !apple_dst.is_file() {
                    let _ = fs::copy(&src, &apple_dst);
                }
            }
        }
        "jpg" | "jpeg" | "webp" => {
            let dst = icons_dir.join(format!("app-icon.{ext}"));
            if !dst.is_file() && fs::create_dir_all(&icons_dir).is_ok() {
                let _ = fs::copy(&src, dst);
            }
        }
        _ => {}
    }
}

fn collect_manifest_icons(out_dir: &Path) -> Vec<Value> {
    let mut icons = Vec::new();
    let icons_dir = out_dir.join("icons");
    if !icons_dir.is_dir() {
        return icons;
    }
    let has_sized_png = icons_dir.join("icon-192.png").is_file()
        || icons_dir.join("icon-512.png").is_file();

    for (filename, default_size, purpose) in [
        ("icon-192.png", "192x192", Some("any")),
        ("icon-512.png", "512x512", Some("any")),
        ("apple-touch-icon.png", "180x180", None),
        ("favicon-32.png", "32x32", None),
    ] {
        let p = icons_dir.join(filename);
        if p.is_file() {
            let sizes = png_sizes_attr(&p, default_size);
            let mut obj = json!({
                "src": format!("/icons/{filename}"),
                "sizes": sizes,
                "type": "image/png",
            });
            if let Some(purp) = purpose {
                obj["purpose"] = json!(purp);
            }
            icons.push(obj);
        }
    }

    if !has_sized_png {
        let app_png = icons_dir.join("app-icon.png");
        if app_png.is_file() {
            let sizes = png_sizes_attr(&app_png, "any");
            icons.push(json!({
                "src": "/icons/app-icon.png",
                "sizes": sizes,
                "type": "image/png",
                "purpose": "any",
            }));
        }
    }

    for (ext, mime) in [
        ("webp", "image/webp"),
        ("jpg", "image/jpeg"),
        ("jpeg", "image/jpeg"),
    ] {
        let filename = format!("app-icon.{ext}");
        if icons_dir.join(&filename).is_file() {
            icons.push(json!({
                "src": format!("/icons/{filename}"),
                "sizes": "any",
                "type": mime,
            }));
        }
    }

    if icons_dir.join("icon.svg").is_file() {
        icons.push(json!({
            "src": "/icons/icon.svg",
            "sizes": "any",
            "type": "image/svg+xml",
        }));
    }

    icons
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_pwa_assets(
    project_dir: &Path,
    out_dir: &Path,
    app_name: &str,
    cache_tag: &str,
    meta: &ProjectMeta,
    theme_fallback: Option<&str>,
    bg_fallback: Option<&str>,
    mut html: String,
) -> String {
    let icons_src = project_dir.join("assets/icons");
    let pwa_src = project_dir.join("assets/pwa");
    let web_static_src = project_dir.join("web");

    if icons_src.is_dir() {
        let icons_dst = out_dir.join("icons");
        copy_dir_recursive_skipping(&icons_src, &icons_dst, &[], false);
        let fav = icons_src.join("favicon.ico");
        if fav.is_file() {
            let _ = fs::copy(&fav, out_dir.join("favicon.ico"));
        }
    }
    if pwa_src.is_dir() {
        copy_dir_recursive_skipping(&pwa_src, out_dir, RESERVED_ROOT_FILES, true);
    }
    if web_static_src.is_dir() {
        copy_dir_recursive_skipping(&web_static_src, out_dir, RESERVED_ROOT_FILES, true);
    }

    let configured_icon = meta.web_icon.as_deref().or(meta.icon.as_deref());
    if let Some(icon_cfg) = configured_icon {
        materialize_project_icon(project_dir, out_dir, icon_cfg);
    }

    let theme_color = sanitize_color(
        meta.theme_color.as_deref().or(theme_fallback),
        DEFAULT_THEME_COLOR,
    );
    let background_color = sanitize_color(
        meta.background_color.as_deref().or(bg_fallback),
        DEFAULT_BACKGROUND_COLOR,
    );
    let short_name = meta
        .short_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| app_name.chars().take(12).collect::<String>());

    let mut has_manifest = out_dir.join("manifest.webmanifest").is_file();
    let mut has_sw = out_dir.join("sw.js").is_file();
    let has_fav = out_dir.join("favicon.ico").is_file();
    let icons_dir = out_dir.join("icons");
    let has_icon_svg = icons_dir.join("icon.svg").is_file();
    let has_fav_32 = icons_dir.join("favicon-32.png").is_file();
    let has_icon_192 = icons_dir.join("icon-192.png").is_file();
    let has_apple_touch = icons_dir.join("apple-touch-icon.png").is_file();
    let has_app_png = icons_dir.join("app-icon.png").is_file();
    let alt_app_icon = ["webp", "jpg", "jpeg"]
        .into_iter()
        .find(|ext| icons_dir.join(format!("app-icon.{ext}")).is_file())
        .map(|ext| {
            let mime = if ext == "webp" {
                "image/webp"
            } else {
                "image/jpeg"
            };
            (format!("/icons/app-icon.{ext}"), mime)
        });
    let has_project_icon = has_fav
        || has_icon_svg
        || has_fav_32
        || has_icon_192
        || has_apple_touch
        || has_app_png
        || alt_app_icon.is_some();

    let manifest_icons = collect_manifest_icons(out_dir);

    if !has_manifest {
        let mut manifest = json!({
            "name": app_name,
            "short_name": short_name,
            "start_url": "/",
            "display": "standalone",
            "theme_color": theme_color,
            "background_color": background_color,
        });
        if !manifest_icons.is_empty() {
            manifest["icons"] = Value::Array(manifest_icons);
        }
        let manifest_json = format!(
            "{}\n",
            serde_json::to_string_pretty(&manifest).unwrap_or_else(|_| "{}".to_string())
        );
        if fs::write(out_dir.join("manifest.webmanifest"), manifest_json).is_ok() {
            has_manifest = true;
        }
    }

    if !has_sw {
        let sw_js = format!(
            r#"const AION_CACHE = 'aion-static-{cache_tag}';
const AION_PRECACHE = ['/', './aion_runtime.js?v={cache_tag}', './aion_runtime.css?v={cache_tag}'];
self.addEventListener('install', (e) => {{
  e.waitUntil(caches.open(AION_CACHE).then((c) => c.addAll(AION_PRECACHE)).catch(() => {{}}));
  self.skipWaiting();
}});
self.addEventListener('activate', (e) => {{
  e.waitUntil(
    caches.keys()
      .then((keys) => Promise.all(keys.filter((k) => k !== AION_CACHE).map((k) => caches.delete(k))))
      .then(() => self.clients.claim())
  );
}});
self.addEventListener('fetch', (e) => {{
  if (e.request.method !== 'GET') return;
  const url = new URL(e.request.url);
  if (url.origin !== self.location.origin) return;
  if (url.pathname.startsWith('/v1/') || url.pathname.startsWith('/__aion/')) return;
  if (/\.(png|jpg|jpeg|svg|ico|woff2?)$/i.test(url.pathname)) {{
    e.respondWith(
      caches.match(e.request).then((hit) => hit || fetch(e.request).then((res) => {{
        if (res && res.ok) {{
          const clone = res.clone();
          caches.open(AION_CACHE).then((c) => c.put(e.request, clone)).catch(() => {{}});
        }}
        return res;
      }}))
    );
    return;
  }}
  e.respondWith(
    fetch(e.request).then((res) => {{
      if (res && res.ok && /\.(wasm|js|css|json|html)$/i.test(url.pathname)) {{
        const clone = res.clone();
        caches.open(AION_CACHE).then((c) => c.put(e.request, clone)).catch(() => {{}});
      }}
      return res;
    }}).catch(() => caches.match(e.request))
  );
}});
"#
        );
        if fs::write(out_dir.join("sw.js"), sw_js).is_ok() {
            has_sw = true;
        }
    }

    let mut head_tags = String::new();
    if !html.contains("name=\"theme-color\"") {
        head_tags.push_str(&format!(
            "\n  <meta name=\"theme-color\" content=\"{}\" />",
            escape_html_attr(&theme_color)
        ));
    }
    if has_manifest && !html.contains("apple-mobile-web-app-capable") {
        let safe_name = escape_html_attr(app_name);
        head_tags.push_str(&format!(
            "\n  <meta name=\"apple-mobile-web-app-capable\" content=\"yes\" />\n  <meta name=\"mobile-web-app-capable\" content=\"yes\" />\n  <meta name=\"apple-mobile-web-app-status-bar-style\" content=\"black-translucent\" />\n  <meta name=\"apple-mobile-web-app-title\" content=\"{safe_name}\" />"
        ));
    }

    if has_project_icon {
        if has_fav && !html.contains("rel=\"icon\"") {
            head_tags.push_str("\n  <link rel=\"icon\" href=\"/favicon.ico\" sizes=\"any\" />");
        }
        if has_icon_svg && !html.contains("icon.svg") {
            head_tags.push_str(
                "\n  <link rel=\"icon\" type=\"image/svg+xml\" href=\"/icons/icon.svg\" />",
            );
        }
        if has_fav_32 && !html.contains("favicon-32.png") {
            head_tags.push_str(
                "\n  <link rel=\"icon\" type=\"image/png\" sizes=\"32x32\" href=\"/icons/favicon-32.png\" />",
            );
        }
        if has_icon_192 && !html.contains("icon-192.png") {
            head_tags.push_str(
                "\n  <link rel=\"icon\" type=\"image/png\" sizes=\"192x192\" href=\"/icons/icon-192.png\" />",
            );
        }
        if !has_fav_32 && !has_icon_192 && has_app_png && !html.contains("app-icon.png") {
            let sizes = png_sizes_attr(&icons_dir.join("app-icon.png"), "any");
            head_tags.push_str(&format!(
                "\n  <link rel=\"icon\" type=\"image/png\" sizes=\"{sizes}\" href=\"/icons/app-icon.png\" />"
            ));
        }
        if !has_fav && !has_icon_svg && !has_fav_32 && !has_icon_192 && !has_app_png {
            if let Some((href, mime)) = &alt_app_icon {
                head_tags.push_str(&format!(
                    "\n  <link rel=\"icon\" type=\"{mime}\" href=\"{href}\" />"
                ));
            }
        }
        if has_apple_touch && !html.contains("apple-touch-icon") {
            let sizes = png_sizes_attr(&icons_dir.join("apple-touch-icon.png"), "180x180");
            head_tags.push_str(&format!(
                "\n  <link rel=\"apple-touch-icon\" sizes=\"{sizes}\" href=\"/icons/apple-touch-icon.png\" />"
            ));
        }
    } else if !html.contains("rel=\"icon\"") {
        let favicon = super::AION_FAVICON_DATA_URI;
        head_tags.push_str(&format!(
            "\n  <link rel=\"icon\" type=\"image/png\" href=\"{favicon}\" />"
        ));
    }

    if has_manifest && !html.contains("rel=\"manifest\"") {
        head_tags.push_str("\n  <link rel=\"manifest\" href=\"/manifest.webmanifest\" />");
    }

    if !head_tags.is_empty() {
        if let Some(pos) = html.find("</title>") {
            html.insert_str(pos + "</title>".len(), &head_tags);
        }
    }

    if has_sw && !html.contains("navigator.serviceWorker.register") {
        let sw_snippet = "  <script>\n    if ('serviceWorker' in navigator) {\n      window.addEventListener('load', () => {\n        navigator.serviceWorker.register('/sw.js').catch(() => {});\n      });\n    }\n  </script>\n</body>";
        if let Some(pos) = html.rfind("</body>") {
            html.replace_range(pos..pos + "</body>".len(), sw_snippet);
        }
    }

    html
}
