//! GPU side of the player: window surface, the engine renderer's offscreen target, and a
//! fullscreen blit of that target onto the surface. The target is rendered at the quality
//! level's Render Scale and stretched to the window; a splash image can be shown instead.

use std::path::Path;
use std::sync::Arc;

use misty_engine::render::texture::TextureCache;
use misty_engine::render::ui::UiRenderer;
use misty_engine::render::{Frame, RenderTarget, Renderer};
use misty_engine::render_scene::GameView;
use misty_engine::scene::Scene;
use misty_engine::ui::UiInteraction;
use misty_engine::wgpu;
use misty_engine::wgpu::util::DeviceExt;
use winit::window::Window;

/// Copies the target's final image (gamma-encoded bytes) unchanged to a non-sRGB colour target.
const BLIT_SHADER: &str = r#"
struct Out { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs(@builtin(vertex_index) i: u32) -> Out {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: Out;
    o.pos = vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    o.uv = uv;
    return o;
}
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var image_sampler: sampler;
@fragment fn fs(i: Out) -> @location(0) vec4<f32> {
    return vec4<f32>(textureSample(image, image_sampler, i.uv).rgb, 1.0);
}
"#;

/// Format of the screenshot copy (same bytes as the surface gets).
const CAPTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// The window's side of the GPU: the surface and what draws an image onto it. It exists
/// before the renderer does, so the window shows the splash screen while the game loads.
pub struct Output {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    /// Non-sRGB view format of the surface (the blit writes encoded bytes).
    view_format: wgpu::TextureFormat,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// One pipeline per colour format (surface, screenshot).
    pipelines: Vec<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
    adapter: wgpu::AdapterInfo,
    /// Splash image (bind group, pixel size) and its background colour.
    splash: Option<(wgpu::BindGroup, [u32; 2])>,
    splash_background: wgpu::Color,
}

/// What [`Output::start_renderer`]'s worker makes.
type Parts = Result<(Renderer, UiRenderer), String>;

/// The first view of the game and its textures, on their way.
type FirstView = (GameView, TextureCache);

/// The renderer being made on a worker thread.
pub struct RendererStart {
    view: std::sync::mpsc::Sender<Option<FirstView>>,
    parts: std::sync::mpsc::Receiver<Parts>,
}

impl RendererStart {
    /// What the game shows first (`None`: no camera): the worker draws it once, unseen, which
    /// compiles the shaders it needs. The renderer is ready after that.
    pub fn first_view(&self, view: Option<FirstView>) {
        // (A worker that failed says so in `poll`.)
        let _ = self.view.send(view);
    }

    /// The renderer once it is ready (`Err`: it failed).
    pub fn poll(&self) -> Option<Parts> {
        use std::sync::mpsc::TryRecvError;
        match self.parts.try_recv() {
            Ok(parts) => Some(parts),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("the renderer thread stopped".into())),
        }
    }
}

pub struct Gfx {
    out: Output,
    renderer: Renderer,
    /// Canvas UI drawn over the camera image.
    ui: UiRenderer,
    /// Colour-blind filter over the final image (Player Settings ▸ Accessibility).
    color_filter: misty_engine::render::color_filter::ColorFilter,
    target: RenderTarget,
    /// Cameras with a partial Viewport Rect (split screen, picture in picture).
    split: misty_engine::split_screen::SplitScreen,
    group: wgpu::BindGroup,
    /// Realtime reflection probes re-captured while the game runs.
    probes: misty_engine::render::probes::realtime::RealtimeProbes,
    /// Fraction of the window size the game is rendered at.
    render_scale: f32,
    /// The blit samples the nearest texel (Quality ▸ Upscale Filter: Nearest).
    nearest: bool,
}

impl Output {
    pub fn new(window: Arc<Window>, vsync: bool) -> Result<Self, String> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let size = window.inner_size();
        let surface = instance
            .create_surface(window)
            .map_err(|e| format!("window surface: {e}"))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .map_err(|e| format!("no graphics adapter: {e}"))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("misty player"),
            required_features: misty_engine::render::timestamp_features(&adapter)
                | misty_engine::render::pipeline_cache_features(&adapter),
            required_limits: misty_engine::render::device_limits(
                &adapter,
                wgpu::Limits::default().using_resolution(adapter.limits()),
            ),
            ..Default::default()
        }))
        .map_err(|e| format!("graphics device: {e}"))?;
        // A GPU validation error is logged instead of aborting the game (render/gpu_errors.rs).
        misty_engine::render::gpu_errors::install(&device);

        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("the window surface isn't supported by the graphics adapter")?;
        let view_format = config.format.remove_srgb_suffix();
        config.view_formats = vec![view_format];
        config.present_mode = present_mode(vsync);
        surface.configure(&device, &config);

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("misty blit layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sampler = blit_sampler(&device, false);
        let mut out = Self {
            adapter: adapter.get_info(),
            surface,
            device,
            queue,
            config,
            view_format,
            layout,
            sampler,
            pipelines: Vec::new(),
            splash: None,
            splash_background: wgpu::Color::BLACK,
        };
        out.pipeline(view_format);
        Ok(out)
    }

    /// Start reading the textures of `meshes` while the renderer is being made.
    pub fn preload(&self, meshes: &[misty_engine::render::MeshDraw]) -> TextureCache {
        let mut textures = TextureCache::new(&self.device);
        textures.preload(&self.device, &self.queue, meshes);
        textures
    }

    pub fn adapter_name(&self) -> String {
        format!("{} ({:?})", self.adapter.name, self.adapter.backend)
    }

    /// Make the renderer on a worker thread and draw the game's first view there
    /// ([`RendererStart::first_view`]): compiling shaders takes seconds on a first launch, and
    /// the window must keep answering Windows meanwhile. `shader_cache`: the folder compiled pipelines are kept in
    /// between launches (Vulkan).
    pub fn start_renderer(&self, shader_cache: Option<&Path>) -> RendererStart {
        misty_engine::render::cache_shader_modules(&self.device);
        if let Some(dir) = shader_cache {
            misty_engine::render::open_pipeline_cache(&self.device, &self.adapter, dir);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let (device, queue) = (self.device.clone(), self.queue.clone());
        let (view_tx, view_rx) = std::sync::mpsc::channel::<Option<FirstView>>();
        let work = move || {
            let mut renderer = Renderer::with_queue(&device, &queue);
            renderer.set_view_label("Game");
            renderer.set_quality(&device, &misty_engine::quality::active());
            let ui = UiRenderer::new(&device, &queue);
            if let Ok(Some((view, textures))) = view_rx.recv() {
                renderer.use_textures(textures);
                renderer.set_background_loads(true);
                let target = renderer.create_view_target(&device, 256, 144);
                let frame = view.frame();
                renderer.render_with_effects(&device, &queue, &target, &frame, &view.effects);
                renderer.set_background_loads(false);
            }
            (renderer, ui)
        };
        let failed = tx.clone();
        let spawned = std::thread::Builder::new()
            .name("misty renderer start".into())
            .spawn(move || {
                let parts = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
                let _ = tx.send(parts.map_err(|p| {
                    p.downcast_ref::<&str>()
                        .map(|s| s.to_string())
                        .or_else(|| p.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "the renderer could not start".to_owned())
                }));
            });
        if let Err(e) = spawned {
            let _ = failed.send(Err(e.to_string()));
        }
        RendererStart {
            view: view_tx,
            parts: rx,
        }
    }

    fn pipeline(&mut self, format: wgpu::TextureFormat) -> &wgpu::RenderPipeline {
        if let Some(i) = self.pipelines.iter().position(|(f, _)| *f == format) {
            return &self.pipelines[i].1;
        }
        let device = &self.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("misty blit"),
            source: wgpu::ShaderSource::Wgsl(BLIT_SHADER.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("misty blit"),
            bind_group_layouts: &[Some(&self.layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("misty blit"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        self.pipelines.push((format, pipeline));
        &self.pipelines.last().expect("just pushed").1
    }

    /// New window size: reconfigure the surface.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return; // minimised
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    /// Show `image` (sRGB bytes; transparency blended over `background`) until cleared.
    pub fn set_splash(
        &mut self,
        image: Option<misty_engine::image::RgbaImage>,
        background: [f32; 3],
    ) {
        let bg = background.map(|c| (c.clamp(0.0, 1.0) * 255.0).round());
        self.splash_background = wgpu::Color {
            r: f64::from(bg[0]) / 255.0,
            g: f64::from(bg[1]) / 255.0,
            b: f64::from(bg[2]) / 255.0,
            a: 1.0,
        };
        self.splash = image.map(|mut img| {
            for p in img.pixels_mut() {
                let a = f32::from(p[3]) / 255.0;
                for c in 0..3 {
                    p[c] = (f32::from(p[c]) * a + bg[c] * (1.0 - a)).round() as u8;
                }
                p[3] = 255;
            }
            let size = [img.width(), img.height()];
            let texture = self.device.create_texture_with_data(
                &self.queue,
                &wgpu::TextureDescriptor {
                    label: Some("misty splash"),
                    size: wgpu::Extent3d {
                        width: size[0],
                        height: size[1],
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                img.as_raw(),
            );
            let view = texture.create_view(&Default::default());
            (
                view_group(&self.device, &self.layout, &self.sampler, &view),
                size,
            )
        });
    }

    /// Draw the splash screen: the image fitted inside the window over its background.
    pub fn draw_splash(&mut self) {
        let Some(texture) = self.acquire() else {
            return;
        };
        let view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.view_format),
            ..Default::default()
        });
        let format = self.view_format;
        self.pipeline(format);
        let pipeline = &self
            .pipelines
            .iter()
            .find(|(f, _)| *f == format)
            .expect("created")
            .1;
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("misty splash"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(self.splash_background),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some((group, [iw, ih])) = &self.splash {
                let (w, h) = (self.config.width as f32, self.config.height as f32);
                // Fit inside 80% of the window, never upscaled past 1:1 by more than 2x.
                let s = (0.8 * w / *iw as f32).min(0.8 * h / *ih as f32).min(2.0);
                let (vw, vh) = (*iw as f32 * s, *ih as f32 * s);
                pass.set_viewport((w - vw) / 2.0, (h - vh) / 2.0, vw, vh, 0.0, 1.0);
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(texture);
    }

    /// The next surface image (`None` when the surface needs another try next frame).
    fn acquire(&mut self) -> Option<wgpu::SurfaceTexture> {
        match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => Some(t),
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                None
            }
            _ => None, // occluded / timeout: try next frame
        }
    }
}

impl Gfx {
    pub fn new(out: Output, renderer: Renderer, ui: UiRenderer) -> Self {
        let (w, h) = (out.config.width, out.config.height);
        let target = renderer.create_view_target(&out.device, w, h);
        let group = blit_group(&out.device, &out.layout, &out.sampler, &target);
        Self {
            out,
            renderer,
            ui,
            color_filter: Default::default(),
            target,
            split: {
                // Like the game's own draw list: static objects in merged batches.
                let mut s = misty_engine::split_screen::SplitScreen::new();
                s.set_static_batching(true);
                s
            },
            group,
            probes: Default::default(),
            render_scale: 1.0,
            nearest: false,
        }
    }

    /// Draw the splash screen instead of the game.
    pub fn draw_splash(&mut self) {
        self.out.draw_splash();
    }

    /// Render a frame nobody sees while the game loads: what it needs (textures, shaders) is
    /// read and compiled on the background queues. Returns how much is still on its way;
    /// 0 = a frame drawn now is complete. Nothing is rendered while the queues are still at
    /// it: a frame only picks up what they finished.
    pub fn load(
        &mut self,
        frame: Option<&Frame>,
        effects: &[misty_engine::vfx::EffectDraw],
        scene: &Scene,
        materials: &dyn misty_engine::render_scene::MaterialSource,
        ui: Option<&UiInteraction>,
    ) -> usize {
        let (shaders, textures, custom) = self.renderer.background_working();
        if shaders + textures + custom > 0 {
            return shaders + textures + custom;
        }
        self.renderer.set_background_loads(true);
        self.render(frame, effects, scene, materials, ui);
        self.renderer.set_background_loads(false);
        self.renderer.background_pending()
    }

    /// New window size: reconfigure the surface and recreate the offscreen target.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return; // minimised
        }
        self.out.resize(width, height);
        self.recreate_target();
    }

    fn recreate_target(&mut self) {
        let [w, h] = self.target_size();
        // Quality ▸ Upscaling: the scene renders at a share of this and is rebuilt temporally.
        self.target = self.renderer.create_view_target(&self.out.device, w, h);
        self.group = blit_group(
            &self.out.device,
            &self.out.layout,
            &self.out.sampler,
            &self.target,
        );
    }

    /// Pixel size the game renders at (window size × Render Scale).
    pub fn target_size(&self) -> [u32; 2] {
        let s = self.render_scale;
        [self.out.config.width, self.out.config.height]
            .map(|v| ((v as f32 * s).round() as u32).max(1))
    }

    pub fn render_scale(&self) -> f32 {
        self.render_scale
    }

    /// Use a quality level: shadow map size, effects, render scale.
    pub fn set_quality(&mut self, quality: &misty_engine::quality::QualityLevel) {
        self.renderer.set_quality(&self.out.device, quality);
        // Upscale Filter: Nearest keeps hard pixels when the image is stretched.
        let nearest = quality.upscale_filter.nearest();
        if nearest != self.nearest {
            self.nearest = nearest;
            self.out.sampler = blit_sampler(&self.out.device, nearest);
            self.group = blit_group(
                &self.out.device,
                &self.out.layout,
                &self.out.sampler,
                &self.target,
            );
        }
        // (Another Render Scale, or Anti-Aliasing rebuilt the renderer.)
        if (quality.render_scale - self.render_scale).abs() > 1e-4
            || !self.renderer.target_fits(&self.target)
        {
            self.render_scale = quality.render_scale;
            self.recreate_target();
        } else {
            let [w, h] = self.target_size();
            if !self.renderer.view_target_fits(&self.target, w, h) {
                self.recreate_target();
            }
        }
    }

    /// GPU resources the renderer holds (profiler capture).
    pub fn memory(&self) -> misty_engine::render::RenderMemory {
        self.renderer.memory()
    }

    /// Texture and decal problems found while drawing the scene and the UI.
    pub fn take_warnings(&mut self) -> Vec<String> {
        let mut warnings = self.renderer.take_warnings();
        warnings.extend(self.ui.take_warnings());
        warnings
    }

    /// Custom shaders and Shader Graphs that failed to load or compile (they draw magenta).
    pub fn take_shader_errors(&mut self) -> Vec<String> {
        let mut errors = self.renderer.take_shader_errors();
        errors.extend(
            misty_engine::load_queue::shaders()
                .take_errors()
                .into_iter()
                .map(|e| format!("Shader compile failed: {e}")),
        );
        errors
    }

    /// One frame of Realtime reflection probe captures (before the view gathers its probes).
    pub fn update_probes(
        &mut self,
        scene: &Scene,
        materials: &dyn misty_engine::render_scene::MaterialSource,
    ) {
        let (device, queue) = (&self.out.device, &self.out.queue);
        self.probes
            .update(&mut self.renderer, device, queue, scene, materials);
    }

    /// Render `frame` (or black when no camera renders) and the cameras with a partial
    /// Viewport Rect into their rects, with `scene`'s UI on top, and present it.
    pub fn draw(
        &mut self,
        frame: Option<&Frame>,
        effects: &[misty_engine::vfx::EffectDraw],
        scene: &Scene,
        materials: &dyn misty_engine::render_scene::MaterialSource,
        ui: Option<&UiInteraction>,
    ) {
        let image = self.render(frame, effects, scene, materials, ui);
        let Some(texture) = self.out.acquire() else {
            return;
        };
        let view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.out.view_format),
            ..Default::default()
        });
        self.blit(&view, self.out.view_format, image);
        self.out.queue.present(texture);
    }

    /// Render into the target; false = no camera renders (the window stays black).
    fn render(
        &mut self,
        frame: Option<&Frame>,
        effects: &[misty_engine::vfx::EffectDraw],
        scene: &Scene,
        materials: &dyn misty_engine::render_scene::MaterialSource,
        ui: Option<&UiInteraction>,
    ) -> bool {
        let split = misty_engine::split_screen::SplitScreen::active(scene);
        if frame.is_some() || split {
            let (device, queue) = (&self.out.device, &self.out.queue);
            // World Space / Screen Space - Camera canvases need the scene depth after the pass.
            misty_engine::render::ui::set_keeps_depth(misty_engine::render::ui::needs_depth(
                scene, false,
            ));
            if let Some(frame) = frame {
                self.renderer
                    .render_with_effects(device, queue, &self.target, frame, effects);
            }
            if split {
                self.split.render(
                    &mut self.renderer,
                    device,
                    queue,
                    &self.target,
                    scene,
                    materials,
                    frame.is_some(),
                    Some(&mut self.ui),
                );
            }
            misty_engine::profiler::set_render_stats(self.renderer.stats());
            self.ui
                .render(&self.out.device, &self.out.queue, &self.target, scene, ui);
            self.color_filter
                .apply(&self.out.device, &self.out.queue, &self.target);
        }
        frame.is_some() || split
    }

    fn blit(&mut self, view: &wgpu::TextureView, format: wgpu::TextureFormat, image: bool) {
        self.out.pipeline(format);
        let pipeline = &self
            .out
            .pipelines
            .iter()
            .find(|(f, _)| *f == format)
            .expect("created")
            .1;
        let mut encoder = self
            .out
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("misty blit"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("misty blit"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if image {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &self.group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        self.out.queue.submit([encoder.finish()]);
    }

    /// Read the last rendered image back as tightly packed RGBA rows, at the window's size
    /// (what the player sees: a Render Scale other than 1 renders at another size and is
    /// stretched to the window, and the shot was saved at the render size).
    pub fn capture(&mut self) -> (u32, u32, Vec<u8>) {
        let (width, height) = capture_size(&self.out.config);
        let texture = self.out.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("misty capture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: CAPTURE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        self.blit(&view, CAPTURE_FORMAT, true);

        let row = (width * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = self.out.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("misty capture"),
            size: (row * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.out.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(height),
                },
            },
            texture.size(),
        );
        self.out.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = self.out.device.poll(wgpu::PollType::wait_indefinitely());
        let Ok(data) = slice.get_mapped_range() else {
            return (width, height, Vec::new());
        };
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height as usize {
            let start = y * row as usize;
            pixels.extend_from_slice(&data[start..start + width as usize * 4]);
        }
        (width, height, pixels)
    }
}

/// Size of a capture: the window's (the surface's) size.
fn capture_size(config: &wgpu::SurfaceConfiguration) -> (u32, u32) {
    (config.width.max(1), config.height.max(1))
}

fn present_mode(vsync: bool) -> wgpu::PresentMode {
    if vsync {
        wgpu::PresentMode::AutoVsync
    } else {
        wgpu::PresentMode::AutoNoVsync
    }
}

/// Sampler that stretches the game image to the window.
fn blit_sampler(device: &wgpu::Device, nearest: bool) -> wgpu::Sampler {
    let filter = if nearest {
        wgpu::FilterMode::Nearest
    } else {
        wgpu::FilterMode::Linear
    };
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("misty blit sampler"),
        mag_filter: filter,
        min_filter: filter,
        ..Default::default()
    })
}

fn blit_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    target: &RenderTarget,
) -> wgpu::BindGroup {
    view_group(device, layout, sampler, target.view())
}

fn view_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("misty blit group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}
