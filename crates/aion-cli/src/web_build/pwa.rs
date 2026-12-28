use std::fs;
use std::path::Path;

pub(super) fn copy_dir_files(src: &Path, dst: &Path) {
    let Ok(entries) = fs::read_dir(src) else { return };
    if fs::create_dir_all(dst).is_err() { return; }
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            if let Some(name) = path.file_name() {
                let _ = fs::copy(&path, dst.join(name));
            }
        }
    }
}

pub(super) fn apply_pwa_assets(out_dir: &Path, app_name: &str, cache_tag: &str, mut html: String) -> String {
    let icons_src = Path::new("assets/icons");
    let pwa_src = Path::new("assets/pwa");

    if icons_src.is_dir() {
        let icons_dst = out_dir.join("icons");
        copy_dir_files(icons_src, &icons_dst);
        let fav = icons_src.join("favicon.ico");
        if fav.is_file() {
            let _ = fs::copy(&fav, out_dir.join("favicon.ico"));
        }
    }
    if pwa_src.is_dir() {
        copy_dir_files(pwa_src, out_dir);
    }

    let mut has_manifest = out_dir.join("manifest.webmanifest").is_file();
    let mut has_sw = out_dir.join("sw.js").is_file();
    let has_fav = out_dir.join("favicon.ico").is_file();
    let has_icons = out_dir.join("icons").is_dir();

    if !has_manifest {
        let manifest_json = format!(
            "{{\n  \"name\": \"{}\",\n  \"short_name\": \"{}\",\n  \"start_url\": \"/\",\n  \"display\": \"standalone\",\n  \"theme_color\": \"#1B365D\",\n  \"background_color\": \"#F8FAFC\"\n}}\n",
            app_name.replace('"', "\\\""),
            app_name.chars().take(12).collect::<String>().replace('"', "\\\"")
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
  e.waitUntil(self.clients.claim());
}});
self.addEventListener('fetch', (e) => {{
  if (e.request.method !== 'GET') return;
  const url = new URL(e.request.url);
  if (url.pathname.startsWith('/v1/') || url.pathname.startsWith('/__aion/')) return;
  if (/\.(wasm|js|css|png|jpg|jpeg|svg|ico|woff2?)$/i.test(url.pathname)) {{
    e.respondWith(
      caches.match(e.request).then((hit) => hit || fetch(e.request).then((res) => {{
        const clone = res.clone();
        caches.open(AION_CACHE).then((c) => c.put(e.request, clone)).catch(() => {{}});
        return res;
      }}))
    );
    return;
  }}
  e.respondWith(fetch(e.request).catch(() => caches.match(e.request)));
}});
"#
        );
        if fs::write(out_dir.join("sw.js"), sw_js).is_ok() {
            has_sw = true;
        }
    }

    if has_manifest || has_fav || has_icons {
        let mut head_tags = String::new();
        if !html.contains("name=\"theme-color\"") {
            head_tags.push_str("\n  <meta name=\"theme-color\" content=\"#1B365D\" />");
        }
        if has_manifest && !html.contains("apple-mobile-web-app-capable") {
            let safe_name = app_name.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
            head_tags.push_str(&format!(
                "\n  <meta name=\"apple-mobile-web-app-capable\" content=\"yes\" />\n  <meta name=\"mobile-web-app-capable\" content=\"yes\" />\n  <meta name=\"apple-mobile-web-app-status-bar-style\" content=\"black-translucent\" />\n  <meta name=\"apple-mobile-web-app-title\" content=\"{safe_name}\" />"
            ));
        }
        if has_fav && !html.contains("rel=\"icon\"") {
            head_tags.push_str("\n  <link rel=\"icon\" href=\"/favicon.ico\" sizes=\"any\" />");
        }
        if out_dir.join("icons/favicon-32.png").is_file() && !html.contains("favicon-32.png") {
            head_tags.push_str("\n  <link rel=\"icon\" type=\"image/png\" sizes=\"32x32\" href=\"/icons/favicon-32.png\" />");
        }
        if out_dir.join("icons/icon-192.png").is_file() && !html.contains("icon-192.png") {
            head_tags.push_str("\n  <link rel=\"icon\" type=\"image/png\" sizes=\"192x192\" href=\"/icons/icon-192.png\" />");
        }
        if out_dir.join("icons/apple-touch-icon.png").is_file() && !html.contains("apple-touch-icon") {
            head_tags.push_str("\n  <link rel=\"apple-touch-icon\" sizes=\"180x180\" href=\"/icons/apple-touch-icon.png\" />");
        }
        if has_manifest && !html.contains("rel=\"manifest\"") {
            head_tags.push_str("\n  <link rel=\"manifest\" href=\"/manifest.webmanifest\" />");
        }
        if !head_tags.is_empty() {
            if let Some(pos) = html.find("</title>") {
                html.insert_str(pos + "</title>".len(), &head_tags);
            }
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
