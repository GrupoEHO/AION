#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::env;
use std::net::SocketAddr;
use std::process;
use std::sync::mpsc;
use std::sync::Arc;

use aion_ext::ExtRegistry;
use aion_ext_crypto::CryptoPlugin;
use aion_ext_fs::FsPlugin;
use aion_ext_http::HttpPlugin;
use aion_ext_sqlite::SqlitePlugin;
use aion_runtime_net::{
    build_router, read_self_bundle, register_bundled_wasm_exts, DesktopBundleConfig,
    LoadedServerBundle, RuntimeConfig,
};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Fullscreen, WindowBuilder};
use wry::WebViewBuilder;

#[derive(Debug)]
enum UserEvent {
    Ipc(String),
}

fn build_sdk_registry() -> Result<ExtRegistry, String> {
    let mut reg = ExtRegistry::new();
    reg.register_plugin(Arc::new(CryptoPlugin::new()))
        .map_err(|e| format!("failed to register crypto plugin: {e}"))?;
    reg.register_plugin(Arc::new(HttpPlugin::new()))
        .map_err(|e| format!("failed to register http plugin: {e}"))?;
    reg.register_plugin(Arc::new(FsPlugin::new()))
        .map_err(|e| format!("failed to register fs plugin: {e}"))?;
    reg.register_plugin(Arc::new(SqlitePlugin::new()))
        .map_err(|e| format!("failed to register sqlite plugin: {e}"))?;
    Ok(reg)
}

fn spawn_local_server(bundle: LoadedServerBundle) -> Result<u16, String> {
    let mut reg = build_sdk_registry()?;
    register_bundled_wasm_exts(&bundle, &mut reg)?;
    let reg = Arc::new(reg);
    let prog = bundle.manifest.program;
    let config = RuntimeConfig::new()
        .with_env("AION_MODE", "prod")
        .with_embedded_web(bundle.web_assets);

    let (tx, rx) = mpsc::channel::<Result<u16, String>>();
    std::thread::spawn(move || {
        let rt = match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                let _ = tx.send(Err(format!("tokio runtime error: {e}")));
                return;
            }
        };
        rt.block_on(async move {
            let router = match build_router(prog, reg, config) {
                Ok(r) => r,
                Err(e) => {
                    let _ = tx.send(Err(format!("router error: {e}")));
                    return;
                }
            };
            let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
                Ok(l) => l,
                Err(e) => {
                    let _ = tx.send(Err(format!("bind error: {e}")));
                    return;
                }
            };
            let port = match listener.local_addr() {
                Ok(addr) => addr.port(),
                Err(e) => {
                    let _ = tx.send(Err(format!("local_addr error: {e}")));
                    return;
                }
            };
            let _ = tx.send(Ok(port));
            let _ = axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });
    });

    rx.recv()
        .map_err(|_| "embedded desktop server channel closed".to_string())?
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let bundle = match read_self_bundle() {
        Ok(Some(b)) => b,
        Ok(None) => {
            eprintln!(
                "{{\"ok\":false,\"error\":\"aion-desktop-stub has no appended AIONBIN1 bundle; build one with `aion build desktop <app.aion>`\"}}"
            );
            process::exit(2);
        }
        Err(e) => {
            eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
            process::exit(1);
        }
    };

    if args.iter().any(|a| a == "--bundle-info") {
        let info = serde_json::json!({
            "ok": true,
            "kind": "desktop",
            "format_version": bundle.manifest.format_version,
            "app_name": bundle.manifest.app_name,
            "version": bundle.manifest.version,
            "desktop": bundle.manifest.desktop,
            "wasm_exts": bundle.manifest.wasm_exts.iter().map(|e| format!("{}@{}", e.id, e.ver)).collect::<Vec<_>>(),
            "web_assets": bundle.web_assets.len(),
        });
        println!("{}", serde_json::to_string_pretty(&info).unwrap());
        return;
    }

    let cfg = bundle
        .manifest
        .desktop
        .clone()
        .unwrap_or(DesktopBundleConfig {
            title: bundle.manifest.app_name.clone(),
            width: 1280,
            height: 820,
            min_width: Some(420),
            min_height: Some(520),
            resizable: true,
            embed_backend: true,
            api_base_url: None,
        });

    let port = match spawn_local_server(bundle) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
            process::exit(1);
        }
    };

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let mut wb = WindowBuilder::new()
        .with_title(&cfg.title)
        .with_inner_size(LogicalSize::new(cfg.width as f64, cfg.height as f64))
        .with_resizable(cfg.resizable);
    if let (Some(mw), Some(mh)) = (cfg.min_width, cfg.min_height) {
        wb = wb.with_min_inner_size(LogicalSize::new(mw as f64, mh as f64));
    }
    let window = wb.build(&event_loop).expect("failed to create desktop window");

    let url = format!("http://127.0.0.1:{port}/");
    let webview = WebViewBuilder::new()
        .with_url(&url)
        .with_ipc_handler(move |req| {
            let _ = proxy.send_event(UserEvent::Ipc(req.body().to_string()));
        })
        .build(&window)
        .expect("failed to create desktop webview");

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *control_flow = ControlFlow::Exit,
            Event::UserEvent(UserEvent::Ipc(body)) => {
                if let Ok(msg) = serde_json::from_str::<serde_json::Value>(&body) {
                    let cmd = msg.get("cmd").and_then(|v| v.as_str()).unwrap_or("");
                    match cmd {
                        "set_title" => {
                            if let Some(t) = msg.get("title").and_then(|v| v.as_str()) {
                                window.set_title(t);
                            }
                        }
                        "set_size" => {
                            if let (Some(w), Some(h)) = (
                                msg.get("w").and_then(|v| v.as_f64()),
                                msg.get("h").and_then(|v| v.as_f64()),
                            ) {
                                window.set_inner_size(LogicalSize::new(w, h));
                            }
                        }
                        "minimize" => window.set_minimized(true),
                        "maximize" => {
                            let en = msg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                            window.set_maximized(en);
                        }
                        "set_fullscreen" => {
                            let en = msg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                            window.set_fullscreen(if en {
                                Some(Fullscreen::Borderless(None))
                            } else {
                                None
                            });
                        }
                        "set_always_on_top" => {
                            let en = msg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                            window.set_always_on_top(en);
                        }
                        "alert" => {
                            let title = msg.get("title").and_then(|v| v.as_str()).unwrap_or("Alert");
                            let text = msg.get("msg").and_then(|v| v.as_str()).unwrap_or("");
                            rfd::MessageDialog::new()
                                .set_title(title)
                                .set_description(text)
                                .show();
                        }
                        "quit" => *control_flow = ControlFlow::Exit,
                        _ => {}
                    }
                }
                let _ = &webview;
            }
            _ => {}
        }
    });
}
