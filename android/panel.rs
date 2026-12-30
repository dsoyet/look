use super::{gpu, platform::Browser, projection, spatial::Spatial};
use glam::Vec3;
use wgpu::*;
use xr_runtime::{Frame, Gpu, Quad, openxr as xr};

/// Pipelines are shared across browsers. Bindings and retained images
/// belong to a stable slot, independently of focus and layer order.
pub struct Panel {
    native: RenderPipeline,
    mesh: Option<RenderPipeline>,
    slots: Vec<Option<Slot>>,
}

struct Slot {
    cursor: Buffer,
    native: BindGroup,
    pointer: Option<(f32, f32)>,
    mesh: Option<Mesh>,
}

struct Mesh {
    canvas: TextureView,
    surface: Buffer,
    group: BindGroup,
}

fn uniform(device: &Device, size: u64) -> Buffer {
    device.create_buffer(&BufferDescriptor {
        label: None,
        size,
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

impl Panel {
    pub fn new(gpu: &Gpu) -> Self {
        let shader = gpu
            .device
            .create_shader_module(include_wgsl!("screen.wgsl"));
        let pipeline = |vs, fs, format, blend| {
            gpu.device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: None,
                    layout: None,
                    vertex: VertexState {
                        module: &shader,
                        entry_point: Some(vs),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(FragmentState {
                        module: &shader,
                        entry_point: Some(fs),
                        compilation_options: Default::default(),
                        targets: &[Some(ColorTargetState {
                            format,
                            blend,
                            write_mask: ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
        };
        let format = gpu.quad.unwrap().format;
        Self {
            native: if format.has_srgb_suffix() {
                pipeline("screen_vs", "screen_fs", format, None)
            } else {
                pipeline(
                    "cursor_vs",
                    "cursor_fs",
                    format,
                    Some(BlendState::ALPHA_BLENDING),
                )
            },
            mesh: (!gpu.cylinder).then(|| pipeline("mesh_vs", "mesh_fs", gpu.format, None)),
            slots: (0..gpu.panel_limit).map(|_| None).collect(),
        }
    }

    pub fn release(&mut self, frame: &mut Frame, slot: usize) {
        self.slots[slot] = None;
        frame.release_panel(slot);
    }

    pub fn draw(
        &mut self,
        frame: &mut Frame,
        slot: usize,
        spatial: &Spatial,
        browser: &mut Browser,
    ) -> anyhow::Result<()> {
        if !spatial.visible {
            return Ok(());
        }
        let gpu = frame.gpu;
        let dev = gpu.device;
        let state = self.slots[slot].get_or_insert_with(|| {
            let cursor = uniform(dev, 8);
            let fallback = browser.fallback_texture();
            let mut entries = vec![BindGroupEntry {
                binding: 0,
                resource: cursor.as_entire_binding(),
            }];
            if let Some(texture) = &fallback {
                entries.push(BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(texture),
                });
            }
            let native = dev.create_bind_group(&BindGroupDescriptor {
                label: None,
                layout: &self.native.get_bind_group_layout(0),
                entries: &entries,
            });
            Slot {
                cursor,
                native,
                pointer: None,
                mesh: None,
            }
        });
        // Keep input at full precision. Repaint only on pixel changes.
        let pointer = browser.pointer().map(|(x, y)| (x.round(), y.round()));
        let (x, y) = pointer.unwrap_or((-100., -100.));
        let angle = spatial.curvature;
        if angle > 0.
            && let Some(pipeline) = &self.mesh
        {
            let first = state.mesh.is_none();
            if first {
                frame.release_panel(slot);
            }
            let mesh = state.mesh.get_or_insert_with(|| {
                Mesh::new(dev, pipeline, &state.cursor, browser, spatial.logical)
            });
            if first || browser.dirty() {
                browser.redraw(&mesh.canvas);
            }
            if first || state.pointer != pointer {
                state.pointer = pointer;
                gpu.queue
                    .write_buffer(&state.cursor, 0, bytemuck::bytes_of(&[x, y]));
            }
            let matrices = projection::matrices(&frame.views, spatial.video_anchor(), false);
            let mut surface = [0f32; 36];
            surface[..32].copy_from_slice(matrices.as_flattened());
            surface[32] = angle;
            gpu.queue
                .write_buffer(&mesh.surface, 0, bytemuck::bytes_of(&surface));
            return frame.mesh(|eye, pass| {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &mesh.group, &[]);
                pass.draw(0..6 * 64, eye as u32..eye as u32 + 1);
            });
        }
        state.mesh = None;
        let [width, height] = spatial.size;
        let q = spatial.rotation;
        let mut center = spatial.center;
        if angle > 0. {
            // XrCompositionLayerCylinderKHR takes the axis, not the surface.
            center += q * (Vec3::Z * (width / angle));
        }
        let quad = Quad {
            pose: xr::Posef {
                orientation: xr::Quaternionf {
                    x: q.x,
                    y: q.y,
                    z: q.z,
                    w: q.w,
                },
                position: xr::Vector3f {
                    x: center.x,
                    y: center.y,
                    z: center.z,
                },
            },
            size: xr::Extent2Df { width, height },
            over_projection: frame.has_projection(),
        };
        let dirty = !browser.playing() && (browser.dirty() || state.pointer != pointer);
        frame.panel(slot, quad, angle, dirty, |encoder, target| {
            browser.redraw(target);
            state.pointer = pointer;
            let direct = !gpu.quad.unwrap().format.has_srgb_suffix();
            if direct && pointer.is_none() {
                return;
            }
            gpu.queue
                .write_buffer(&state.cursor, 0, bytemuck::bytes_of(&[x, y]));
            let mut color = gpu::attachment(target);
            if direct {
                color.ops.load = LoadOp::Load;
            }
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                color_attachments: &[Some(color)],
                ..Default::default()
            });
            pass.set_pipeline(&self.native);
            pass.set_bind_group(0, &state.native, &[]);
            pass.draw(0..6, 0..1);
        })
    }
}

impl Mesh {
    fn new(
        dev: &Device,
        pipeline: &RenderPipeline,
        cursor: &Buffer,
        browser: &Browser,
        [width, height]: [u32; 2],
    ) -> Self {
        // Reuse a staged Canvas when available. On mutable swapchains
        // create a sampleable target only while a projected mesh is needed.
        let sampled = browser.fallback_texture().unwrap_or_else(|| {
            dev.create_texture(&TextureDescriptor {
                label: Some("Curved Canvas"),
                size: Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::Rgba8Unorm,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[TextureFormat::Rgba8UnormSrgb],
                texture_binding_view_dimension: None,
            })
            .create_view(&TextureViewDescriptor {
                format: Some(TextureFormat::Rgba8UnormSrgb),
                ..Default::default()
            })
        });
        let canvas = sampled.texture().create_view(&Default::default());
        let sampler = dev.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let surface = uniform(dev, 144);
        let group = dev.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: cursor.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(&sampled),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: surface.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: BindingResource::Sampler(&sampler),
                },
            ],
        });
        Self {
            canvas,
            surface,
            group,
        }
    }
}
