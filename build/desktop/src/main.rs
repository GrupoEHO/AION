#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

use std::borrow::Cow;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::WindowBuilder;
use wry::http::{header::CONTENT_TYPE, Response};
use wry::WebViewBuilder;

const INDEX_HTML: &[u8] = include_bytes!("../assets/index.html");
const BUNDLE_JSON: &[u8] = include_bytes!("../assets/aion_bundle.json");
const VERSION_JSON: &[u8] = include_bytes!("../assets/version.json");
const SCHEMA_PROTO: &[u8] = include_bytes!("../assets/schema.proto");
const WASM_JS: &[u8] = include_bytes!("../assets/pkg/aion_web_wasm.js");
const WASM_BG: &[u8] = include_bytes!("../assets/pkg/aion_web_wasm_bg.wasm");

#[cfg(target_os = "windows")]
const APP_URL: &str = "http://aion.localhost/index.html";
#[cfg(not(target_os = "windows"))]
const APP_URL: &str = "aion://localhost/index.html";

fn main() -> wry::Result<()> {
    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("AION App")
        .with_inner_size(LogicalSize::new(1280.0, 820.0))
        .with_min_inner_size(LogicalSize::new(420.0, 520.0))
        .with_resizable(true)
        .build(&event_loop)
        .expect("failed to create native desktop window");

    let builder = WebViewBuilder::new()
        .with_custom_protocol("aion".into(), |_id, request| {
            let path = request.uri().path();
            let (mime, body): (&str, &'static [u8]) = match path {
                "/" | "/index.html" => ("text/html; charset=utf-8", INDEX_HTML),
                "/aion_bundle.json" => ("application/json; charset=utf-8", BUNDLE_JSON),
                "/version.json" => ("application/json; charset=utf-8", VERSION_JSON),
                "/schema.proto" => ("text/plain; charset=utf-8", SCHEMA_PROTO),
                "/pkg/aion_web_wasm.js" => ("application/javascript; charset=utf-8", WASM_JS),
                "/pkg/aion_web_wasm_bg.wasm" => ("application/wasm", WASM_BG),
                _ => ("text/html; charset=utf-8", INDEX_HTML),
            };
            Response::builder()
                .status(200)
                .header(CONTENT_TYPE, mime)
                .body(Cow::Borrowed(body))
                .unwrap()
        })
        .with_url(APP_URL);

    #[cfg(target_os = "linux")]
    let _webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window
            .default_vbox()
            .expect("failed to get GTK vbox for Linux WebView");
        builder.build_gtk(vbox)?
    };
    #[cfg(not(target_os = "linux"))]
    let _webview = builder.build(&window)?;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control_flow = ControlFlow::Exit;
        }
    });
}
