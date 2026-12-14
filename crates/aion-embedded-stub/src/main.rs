use std::env;
use std::process;
use std::sync::Arc;

use aion_ast::Program;
use aion_runtime_net::{read_self_bundle, DesktopBundleConfig};
use aion_runtime_ui::{
    build_display_list, compute_layout, extract_rect_instances, SignalStore, Viewport,
    WgpuRectPipeline,
};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Fullscreen, Window, WindowId};

struct EmbeddedGpuApp {
    program: Program,
    signals: SignalStore,
    cfg: DesktopBundleConfig,
    fullscreen: bool,
    window: Option<Arc<Window>>,
    surface: Option<wgpu::Surface<'static>>,
    device: Option<wgpu::Device>,
    queue: Option<wgpu::Queue>,
    surface_cfg: Option<wgpu::SurfaceConfiguration>,
    pipeline: Option<WgpuRectPipeline>,
}

impl EmbeddedGpuApp {
    fn render_frame(&mut self) {
        let (Some(surface), Some(device), Some(queue), Some(scfg), Some(pipeline)) = (
            self.surface.as_ref(),
            self.device.as_ref(),
            self.queue.as_ref(),
            self.surface_cfg.as_ref(),
            self.pipeline.as_ref(),
        ) else {
            return;
        };

        let viewport = Viewport {
            name: "embedded",
            width: scfg.width as f32,
            height: scfg.height as f32,
        };
        let Ok(layout) = compute_layout(&self.program, viewport, Some(&self.signals)) else {
            return;
        };
        let display_list = build_display_list(&self.program, &layout, &self.signals);
        let rects = extract_rect_instances(&display_list);

        let Ok(frame) = surface.get_current_texture() else {
            return;
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("aion") });
        pipeline.render(
            device,
            queue,
            &mut encoder,
            &view,
            viewport,
            &rects,
            wgpu::Color {
                r: 0.97,
                g: 0.98,
                b: 0.99,
                a: 1.0,
            },
        );
        queue.submit(std::iter::once(encoder.finish()));
        frame.present();
    }
}

impl ApplicationHandler for EmbeddedGpuApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let mut attrs = Window::default_attributes()
            .with_title(self.cfg.title.clone())
            .with_inner_size(LogicalSize::new(self.cfg.width, self.cfg.height))
            .with_resizable(self.cfg.resizable);
        if self.fullscreen {
            attrs = attrs.with_fullscreen(Some(Fullscreen::Borderless(None)));
        }
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("failed to create embedded GPU window"),
        );
        let size = window.inner_size();
        let instance = wgpu::Instance::default();
        let surface = instance
            .create_surface(Arc::clone(&window))
            .expect("failed to create wgpu surface");
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .expect("no compatible GPU adapter found");
        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor::default(),
            None,
        ))
        .expect("failed to request wgpu device");

        let caps = surface.get_capabilities(&adapter);
        let format = caps.formats[0];
        let scfg = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &scfg);
        let pipeline = WgpuRectPipeline::new(&device, format);

        self.window = Some(window);
        self.surface = Some(surface);
        self.device = Some(device);
        self.queue = Some(queue);
        self.surface_cfg = Some(scfg);
        self.pipeline = Some(pipeline);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(new_size) => {
                if let (Some(surface), Some(device), Some(scfg)) = (
                    self.surface.as_ref(),
                    self.device.as_ref(),
                    self.surface_cfg.as_mut(),
                ) {
                    scfg.width = new_size.width.max(1);
                    scfg.height = new_size.height.max(1);
                    surface.configure(device, scfg);
                }
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
            }
            _ => {}
        }
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let bundle = match read_self_bundle() {
        Ok(Some(b)) => b,
        Ok(None) => {
            eprintln!(
                "{{\"ok\":false,\"error\":\"aion-embedded-stub has no appended AIONBIN1 bundle; build one with `aion build embedded <app.aion>`\"}}"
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
            "kind": "embedded-gpu",
            "format_version": bundle.manifest.format_version,
            "app_name": bundle.manifest.app_name,
            "version": bundle.manifest.version,
            "desktop": bundle.manifest.desktop,
            "wasm_exts": bundle.manifest.wasm_exts.iter().map(|e| format!("{}@{}", e.id, e.ver)).collect::<Vec<_>>(),
        });
        println!("{}", serde_json::to_string_pretty(&info).unwrap());
        return;
    }

    let fullscreen = args.iter().any(|a| a == "--fullscreen");
    let cfg = bundle
        .manifest
        .desktop
        .clone()
        .unwrap_or(DesktopBundleConfig {
            title: bundle.manifest.app_name.clone(),
            width: 800,
            height: 480,
            min_width: Some(320),
            min_height: Some(240),
            resizable: true,
            embed_backend: false,
            api_base_url: None,
        });

    let signals = SignalStore::from_program(&bundle.manifest.program);
    let mut app = EmbeddedGpuApp {
        program: bundle.manifest.program,
        signals,
        cfg,
        fullscreen,
        window: None,
        surface: None,
        device: None,
        queue: None,
        surface_cfg: None,
        pipeline: None,
    };

    let event_loop = EventLoop::new().expect("failed to create embedded event loop");
    event_loop.run_app(&mut app).expect("embedded GPU loop failed");
}
