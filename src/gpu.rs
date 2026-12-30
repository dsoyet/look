use super::*;
use glyphon::{
    Attrs, Buffer as TextBuffer, Cache, Color as TextColor, Family, FontSystem, Metrics,
    Resolution, Shaping, Style, SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer,
    Viewport, Weight, Wrap,
};
use std::collections::HashMap;
use wgpu::{util::DeviceExt, *};
use winit::window::Window;
pub const FORMAT: TextureFormat = TextureFormat::Bgra8Unorm;
pub struct Gpu {
    pub device: Device,
    pub queue: Queue,
    instance: Instance,
    pub surface: Arc<Surface<'static>>,
    config: SurfaceConfiguration,
    configured: bool,
    #[cfg(feature = "bench")]
    pub timing: crate::timing::Timing,
    canvas: Option<Canvas>,
    pub model_pipeline: std::sync::OnceLock<RenderPipeline>,
}
struct Canvas {
    pipeline: Option<RenderPipeline>,
    sampler: Sampler,
    white: Pic,
    tiles: HashMap<(usize, u32, u32), (std::sync::Weak<RgbaImage>, BindGroup)>,
    text: Option<Text>,
}
#[derive(Eq, PartialEq, Hash)]
struct LayoutKey {
    metrics: [u32; 3],
    spans: Vec<Span>,
    wrap: bool,
}
struct Text {
    layouts: HashMap<LayoutKey, Arc<TextBuffer>>,
    font: FontSystem,
    mono: String,
    swash: SwashCache,
    atlas: TextAtlas,
    viewport: Viewport,
    renderer: TextRenderer,
}
// One text renderer per process. The first decoded scene with labels can
// scan system fonts while the window thread is still waiting for DX12.
static FONTS: std::sync::LazyLock<Mutex<Option<FontSystem>>> = std::sync::LazyLock::new(|| {
    trace!("font_begin");
    let font = FontSystem::new();
    trace!("font_end");
    Mutex::new(Some(font))
});
pub fn prepare_fonts() {
    std::sync::LazyLock::force(&FONTS);
}
impl Text {
    fn new(g: &Gpu) -> Self {
        let mut font = FONTS.lock().unwrap().take().unwrap_or_else(FontSystem::new);
        let mono = font
            .db()
            .faces()
            .flat_map(|f| &f.families)
            .find(|(s, _)| s.starts_with("Maple Mono"))
            .map(|x| x.0.clone())
            .unwrap_or("Consolas".into());
        font.db_mut().set_sans_serif_family("Segoe UI");
        trace!("atlas_begin");
        let cache = Cache::new(&g.device);
        let mut atlas = TextAtlas::with_color_mode(
            &g.device,
            &g.queue,
            &cache,
            FORMAT,
            glyphon::ColorMode::Web,
        );
        trace!("atlas");
        let renderer = TextRenderer::new(&mut atlas, &g.device, Default::default(), None);
        trace!("text_pipeline");
        Self {
            font,
            layouts: HashMap::new(),
            mono,
            swash: SwashCache::new(),
            viewport: Viewport::new(&g.device, &cache),
            atlas,
            renderer,
        }
    }
    fn prepare(&mut self, g: &Gpu, v: View, labels: &[crate::Label]) -> bool {
        self.viewport.update(
            &g.queue,
            Resolution {
                width: v.w as _,
                height: v.h as _,
            },
        );
        let mut previous = std::mem::take(&mut self.layouts);
        let buffers: Vec<_> = labels
            .iter()
            .map(|l| {
                let size = l.size.clamp(2., 256.);
                let key = LayoutKey {
                    metrics: [size.to_bits(), l.rect[2].to_bits(), l.rect[3].to_bits()],
                    spans: l.spans.clone(),
                    wrap: l.wrap,
                };
                if let Some(b) = self.layouts.get(&key) {
                    return b.clone();
                }
                if let Some(b) = previous.remove(&key) {
                    self.layouts.insert(key, b.clone());
                    return b;
                }
                let mut b = TextBuffer::new(&mut self.font, Metrics::new(size, size * 1.3));
                b.set_size(Some(l.rect[2].max(1.)), Some(l.rect[3].max(1.)));
                b.set_wrap(if l.wrap {
                    Wrap::WordOrGlyph
                } else {
                    Wrap::None
                });
                b.set_rich_text(
                    l.spans.iter().map(|s| {
                        let mut a = Attrs::new().color(TextColor::rgb(
                            (s.color >> 16) as _,
                            (s.color >> 8) as _,
                            s.color as _,
                        ));
                        if s.mono {
                            a = a.family(Family::Name(&self.mono))
                        }
                        if s.bold {
                            a = a.weight(Weight::BOLD)
                        }
                        if s.italic {
                            a = a.style(Style::Italic)
                        }
                        (s.value.as_str(), a)
                    }),
                    &Attrs::new(),
                    Shaping::Advanced,
                    None,
                );
                b.shape_until_scroll(&mut self.font, false);
                let b = Arc::new(b);
                self.layouts.insert(key, b.clone());
                b
            })
            .collect();
        self.renderer
            .prepare(
                &g.device,
                &g.queue,
                &mut self.font,
                &mut self.atlas,
                &self.viewport,
                labels.iter().zip(&buffers).map(|(l, b)| {
                    let [x, y, w, h] = l.rect;
                    TextArea {
                        buffer: b,
                        left: x,
                        top: y,
                        scale: 1.,
                        bounds: TextBounds {
                            left: x.max(0.) as _,
                            top: y.max(0.) as _,
                            right: (x + w) as _,
                            bottom: (y + h) as _,
                        },
                        default_color: TextColor::rgb(255, 255, 255),
                        custom_glyphs: &[],
                    }
                }),
                &mut self.swash,
            )
            .is_ok()
    }
}
pub fn pipeline(d: &Device, src: &str, layout: VertexBufferLayout, depth: bool) -> RenderPipeline {
    trace!("shader_begin");
    let shader = d.create_shader_module(ShaderModuleDescriptor {
        label: None,
        source: ShaderSource::Wgsl(src.into()),
    });
    trace!("shader_end");
    let result = d.create_render_pipeline(&RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[Some(layout)],
        },
        primitive: Default::default(),
        multisample: Default::default(),
        depth_stencil: depth.then_some(DepthStencilState {
            format: TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        fragment: Some(FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(ColorTargetState {
                format: FORMAT,
                blend: Some(BlendState::ALPHA_BLENDING),
                write_mask: ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    trace!("pipeline");
    result
}
pub fn texture(g: &Gpu, p: &RgbaImage, x: u32, y: u32, w: u32, h: u32) -> TextureView {
    trace!("upload bytes={}", w as u64 * h as u64 * 4);
    let size = Extent3d {
        width: w,
        height: h,
        depth_or_array_layers: 1,
    };
    let t = g.device.create_texture(&TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba8Unorm,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    g.queue.write_texture(
        t.as_image_copy(),
        p,
        TexelCopyBufferLayout {
            offset: 4 * (y as u64 * p.width() as u64 + x as u64),
            bytes_per_row: Some(4 * p.width()),
            rows_per_image: None,
        },
        size,
    );
    trace!("uploaded");
    t.create_view(&Default::default())
}
impl Canvas {
    fn pipeline(g: &Gpu) -> RenderPipeline {
        pipeline(
            &g.device,
            include_str!("canvas.wgsl"),
            VertexBufferLayout {
                array_stride: 28,
                step_mode: VertexStepMode::Vertex,
                attributes: &vertex_attr_array![0=>Float32x2,1=>Float32x2,2=>Float32x3],
            },
            false,
        )
    }
    fn new(g: &Gpu) -> Self {
        let sampler = g.device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        Self {
            pipeline: None,
            sampler,
            text: None,
            white: Arc::new(RgbaImage::from_pixel(1, 1, image::Rgba([255; 4]))),
            tiles: HashMap::new(),
        }
    }
    fn draw(
        &mut self,
        g: &Gpu,
        enc: &mut CommandEncoder,
        target: RenderPassColorAttachment<'_>,
        s: &Scene,
        v: View,
    ) {
        self.tiles.retain(|_, (p, _)| p.strong_count() > 0);
        let mut vertices = Vec::new();
        let mut keys = vec![];
        let tile = 4096;
        for (r, p, color) in &s.quads {
            let p = p.as_ref().unwrap_or(&self.white);
            let (w, h) = p.dimensions();
            for y in (0..h).step_by(tile as usize) {
                for x in (0..w).step_by(tile as usize) {
                    let tw = tile.min(w - x);
                    let th = tile.min(h - y);
                    let sx = r[2] / w as f32;
                    let sy = r[3] / h as f32;
                    let [a, b, c, d] = [
                        r[0] + x as f32 * sx,
                        r[1] + y as f32 * sy,
                        tw as f32 * sx,
                        th as f32 * sy,
                    ];
                    if !v.visible([a, b, c, d]) {
                        continue;
                    }
                    let key = (Arc::as_ptr(p) as usize, x, y);
                    let pipeline = self.pipeline.get_or_insert_with(|| Self::pipeline(g));
                    self.tiles.entry(key).or_insert_with(|| {
                        let t = texture(g, p, x, y, tw, th);
                        (
                            Arc::downgrade(p),
                            g.device.create_bind_group(&BindGroupDescriptor {
                                label: None,
                                layout: &pipeline.get_bind_group_layout(0),
                                entries: &[
                                    BindGroupEntry {
                                        binding: 0,
                                        resource: BindingResource::TextureView(&t),
                                    },
                                    BindGroupEntry {
                                        binding: 1,
                                        resource: BindingResource::Sampler(&self.sampler),
                                    },
                                ],
                            }),
                        )
                    });
                    keys.push(key);
                    for (u, t) in [(0., 0.), (1., 0.), (0., 1.), (1., 0.), (1., 1.), (0., 1.)] {
                        vertices.push([
                            (a + u * c) * 2. / v.w - 1.,
                            1. - (b + t * d) * 2. / v.h,
                            u,
                            t,
                            ((color >> 16) & 255) as f32 / 255.,
                            ((color >> 8) & 255) as f32 / 255.,
                            (color & 255) as f32 / 255.,
                        ])
                    }
                }
            }
        }
        let text = !s.labels.is_empty()
            && self
                .text
                .get_or_insert_with(|| Text::new(g))
                .prepare(g, v, &s.labels);
        let mut pass = enc.begin_render_pass(&RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(target)],
            ..Default::default()
        });
        if !keys.is_empty() {
            let vb = g.device.create_buffer_init(&util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(&vertices),
                usage: BufferUsages::VERTEX,
            });
            pass.set_pipeline(self.pipeline.as_ref().unwrap());
            pass.set_vertex_buffer(0, vb.slice(..));
            let mut start = 0;
            for run in keys.chunk_by(|a, b| a == b) {
                let end = start + run.len() as u32 * 6;
                pass.set_bind_group(0, &self.tiles[&run[0]].1, &[]);
                pass.draw(start..end, 0..1);
                start = end;
            }
        }
        if text && let Some(t) = &mut self.text {
            let _ = t.renderer.render(&t.atlas, &t.viewport, &mut pass);
            t.atlas.trim()
        }
    }
}
pub fn attachment(target: &TextureView) -> RenderPassColorAttachment<'_> {
    RenderPassColorAttachment {
        view: target,
        resolve_target: None,
        depth_slice: None,
        ops: Operations {
            load: LoadOp::Clear(Color {
                r: 0.065,
                g: 0.072,
                b: 0.09,
                a: 1.,
            }),
            store: StoreOp::Store,
        },
    }
}
// DX12 adapter enumeration ignores the HWND. Only attach the surface on
// the window thread once both the device and the physical size are ready.
pub struct Context(Instance, Adapter, Device, Queue);
impl Context {
    pub fn new() -> Self {
        trace!("instance_begin");
        let instance = Instance::new(InstanceDescriptor {
            backends: Backends::DX12,
            ..InstanceDescriptor::new_without_display_handle()
        });
        trace!("instance_end");
        trace!("adapter_begin");
        let a = pollster::block_on(instance.request_adapter(&RequestAdapterOptions {
            power_preference: PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .unwrap();
        trace!("adapter={:?}", a.get_info().name);
        let (device, queue) = pollster::block_on(a.request_device(&DeviceDescriptor {
            #[cfg(feature = "bench")]
            required_features: a.features()
                & (Features::TIMESTAMP_QUERY | Features::TIMESTAMP_QUERY_INSIDE_ENCODERS),
            required_limits: Limits::default().using_resolution(a.limits()),
            ..Default::default()
        }))
        .unwrap();
        trace!("queue");
        Self(instance, a, device, queue)
    }
    pub fn attach(self, window: Arc<Window>) -> Gpu {
        let Self(instance, a, device, queue) = self;
        let size = window.inner_size();
        trace!("surface_begin");
        let surface = Arc::new(instance.create_surface(window).unwrap());
        trace!("surface");
        let mut config = surface
            .get_default_config(&a, size.width.max(1), size.height.max(1))
            .unwrap();
        config.format = FORMAT;
        config.desired_maximum_frame_latency = 1;
        Gpu {
            instance,
            surface,
            #[cfg(feature = "bench")]
            timing: crate::timing::Timing::new(&device),
            device,
            queue,
            config,
            configured: false,
            canvas: None,
            model_pipeline: Default::default(),
        }
    }
}
impl Gpu {
    pub fn acquire(&mut self, window: &Arc<Window>) -> Option<SurfaceTexture> {
        use CurrentSurfaceTexture::*;
        match self.surface.get_current_texture() {
            Success(frame) | Suboptimal(frame) => return Some(frame),
            Timeout => {}
            Occluded | Validation => return None,
            Outdated => self.surface.configure(&self.device, &self.config),
            Lost => self.recover_surface(window.clone()),
        }
        window.request_redraw();
        None
    }
    pub fn recover_surface(&mut self, window: Arc<Window>) {
        // An interrupted session can drop an acquired frame without Present.
        // DXGI ResizeBuffers retains the exhausted latency semaphore. Replace
        // the swap chain only after Gallery has dropped its surface reference.
        debug_assert_eq!(Arc::strong_count(&self.surface), 1);
        self.surface = Arc::new(self.instance.create_surface(window).unwrap());
        self.configured = false;
        self.resize(self.config.width, self.config.height);
    }
    pub fn resize(&mut self, w: u32, h: u32) {
        if self.configured && (self.config.width, self.config.height) == (w, h) {
            return;
        }
        self.configured = true;
        self.config.width = w;
        self.config.height = h;
        trace!("configure");
        self.surface.configure(&self.device, &self.config);
        trace!("configured");
    }
    pub fn clear(&mut self) {
        if let Some(c) = &mut self.canvas {
            if let Some(t) = &mut c.text {
                t.layouts.clear();
            }
            c.tiles.clear()
        }
    }
    pub fn thumbnail_target(&self, [width, height]: [u32; 2]) -> TextureView {
        self.device
            .create_texture(&TextureDescriptor {
                label: None,
                size: Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: FORMAT,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&Default::default())
    }
    pub fn overlay(&mut self, target: &TextureView, v: View, labels: &[crate::Label]) {
        let mut canvas = self.canvas.take().unwrap_or_else(|| Canvas::new(self));
        let text = canvas.text.get_or_insert_with(|| Text::new(self));
        if text.prepare(self, v, labels) {
            let mut enc = self.device.create_command_encoder(&Default::default());
            let mut color = attachment(target);
            color.ops.load = LoadOp::Load;
            {
                let mut pass = enc.begin_render_pass(&RenderPassDescriptor {
                    color_attachments: &[Some(color)],
                    ..Default::default()
                });
                let _ = text.renderer.render(&text.atlas, &text.viewport, &mut pass);
            }
            text.atlas.trim();
            self.queue.submit([enc.finish()]);
        }
        self.canvas = Some(canvas);
    }
    pub fn draw_canvas(
        &mut self,
        enc: &mut CommandEncoder,
        target: RenderPassColorAttachment<'_>,
        scene: &Scene,
        v: View,
    ) {
        let mut canvas = self.canvas.take().unwrap_or_else(|| Canvas::new(self));
        canvas.draw(self, enc, target, scene, v);
        self.canvas = Some(canvas);
    }

    pub fn thumbnail(&mut self, o: Output, [width, height]: [u32; 2]) -> TextureView {
        // An opaque raster already at cell size needs no intermediate render pass.
        if let Output::Scene(Kind::Picture, s) = &o
            && let [(_, Some(p), _)] = s.quads.as_slice()
            && p.dimensions() == (width, height)
            && p.pixels().all(|c| c[3] == 255)
        {
            return texture(self, p, 0, 0, width, height);
        }
        let v = View::new(width, height);
        let target = self.thumbnail_target([width, height]);
        let mut enc = self.device.create_command_encoder(&Default::default());
        match o {
            Output::Scene(_, s) => {
                self.draw_canvas(&mut enc, attachment(&target), &s, v);
            }
            Output::Model(m) => model::Renderer::new(self, m).draw(self, &mut enc, &target, v),
        }
        self.queue.submit([enc.finish()]);
        target
    }
    pub fn draw(
        &mut self,
        window: &Arc<Window>,
        s: &Scene,
        m: Option<&mut model::Renderer>,
        v: View,
    ) {
        let Some(frame) = self.acquire(window) else {
            return;
        };
        trace!("acquire");
        let target = frame.texture.create_view(&Default::default());
        let mut enc = self.device.create_command_encoder(&Default::default());
        #[cfg(feature = "bench")]
        self.timing.mark(&mut enc);
        #[cfg(feature = "bench")]
        let input = if m.is_some() { v.input } else { s.input };
        if let Some(m) = m {
            m.draw(self, &mut enc, &target, v)
        } else {
            self.draw_canvas(&mut enc, attachment(&target), s, v);
        }
        #[cfg(feature = "bench")]
        self.timing.mark(&mut enc);
        self.queue.submit([enc.finish()]);
        trace!(
            "submit input_us={}",
            input.map_or(0, |t| t.elapsed().as_micros())
        );
        self.queue.present(frame);
        trace!(
            "present input_us={}",
            input.map_or(0, |t| t.elapsed().as_micros())
        );
    }
}
