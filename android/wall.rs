//! One render bundle per eye. Re-record only when the visible cache or
//! layout changes. No per-tile swapchains, copies, or texture arrays.
use super::{gpu, grid, platform::SIZE, projection, sphere};
use glam::{Mat4, Vec3};
use wgpu::*;
use xr_runtime::{Frame, Gpu};

pub struct Wall {
    pipeline: RenderPipeline,
    sampler: Sampler,
    eyes: [Buffer; 2],
    instances: Buffer,
    pub tiles: Vec<sphere::Tile>,
    page: Option<Page>,
    bundles: Option<[RenderBundle; 2]>,
}

struct Page {
    key: (u64, usize, usize),
    captions: TextureView,
}

impl Wall {
    pub fn new(runtime: &Gpu) -> Self {
        let device = runtime.device;
        let shader = device.create_shader_module(include_wgsl!("wall.wgsl"));
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("Look spherical Grid"),
            layout: None,
            vertex: VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: runtime.format,
                    blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let uniform = |size| {
            device.create_buffer(&BufferDescriptor {
                label: None,
                size,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            pipeline,
            sampler,
            eyes: std::array::from_fn(|_| uniform(80)),
            instances: uniform(96 * (sphere::MAX + 1) as u64),
            tiles: vec![],
            page: None,
            bundles: None,
        }
    }

    pub fn release(&mut self) {
        if self.page.take().is_some() {
            self.bundles = None;
            self.tiles.clear();
            log::info!("Sphere released");
        }
    }

    fn record(
        &mut self,
        format: TextureFormat,
        grid: &grid::Grid,
        g: &mut gpu::Gpu,
        overlay: Option<TextureView>,
    ) {
        let key = grid.wall_key();
        let (_, first, rows) = key;
        let cols = sphere::cols(rows);
        let count = rows * cols;
        if self.page.as_ref().is_none_or(|p| p.key != key) {
            self.page = Some(Page {
                key,
                captions: grid.captions(g),
            });
            self.tiles = (0..count).map(|i| sphere::tile(rows, i)).collect();
        }
        let page = self.page.as_ref().unwrap();
        let layout = self.pipeline.get_bind_group_layout(1);
        let texture = |view: &TextureView| {
            g.device.create_bind_group(&BindGroupDescriptor {
                label: None,
                layout: &layout,
                entries: &[BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(view),
                }],
            })
        };
        let mut data = [[0f32; 24]; sphere::MAX + 1];
        let mut groups = vec![];
        let [w, h] = SIZE.map(|v| v as f32);
        let (dx, dy) = (w / cols as f32, h / rows as f32);
        for item in grid.wall_items() {
            let i = item.slot;
            data[i][..16].copy_from_slice(&self.tiles[i].model().to_cols_array());
            data[i][23] = if grid.tree_open() { -1. } else { 0. };
            data[i][16..20].copy_from_slice(&[
                (i % cols) as f32 * dx,
                (i / cols) as f32 * dy,
                dx,
                dy,
            ]);
            data[i][20] = u8::from(item.selected) as f32;
            if item.caption {
                data[i][21] = i as f32 / count as f32;
                data[i][22] = 1. / count as f32;
            }
            groups.push((i as u32, texture(item.view)));
        }
        let shown = groups.len();
        if let Some(view) = overlay {
            let plane = Mat4::from_translation(Vec3::NEG_Z * 2.)
                * Mat4::from_scale(Vec3::new(2.4, 1.8, 1.));
            data[count][..16].copy_from_slice(&plane.to_cols_array());
            data[count][16..20].copy_from_slice(&[0., 0., w, h]);
            data[count][23] = if grid.tree_open() { 1. } else { 2. };
            groups.push((count as u32, texture(&view)));
        }
        g.queue
            .write_buffer(&self.instances, 0, bytemuck::cast_slice(&data));
        let shared = self.eyes.each_ref().map(|eye| {
            g.device.create_bind_group(&BindGroupDescriptor {
                label: None,
                layout: &self.pipeline.get_bind_group_layout(0),
                entries: &[
                    BindGroupEntry {
                        binding: 0,
                        resource: eye.as_entire_binding(),
                    },
                    BindGroupEntry {
                        binding: 1,
                        resource: self.instances.as_entire_binding(),
                    },
                    BindGroupEntry {
                        binding: 2,
                        resource: BindingResource::Sampler(&self.sampler),
                    },
                    BindGroupEntry {
                        binding: 3,
                        resource: BindingResource::TextureView(&page.captions),
                    },
                ],
            })
        });
        self.bundles = Some(shared.each_ref().map(|group| {
            let mut bundle =
                g.device
                    .create_render_bundle_encoder(&RenderBundleEncoderDescriptor {
                        label: Some("Look visible tiles"),
                        color_formats: &[Some(format)],
                        depth_stencil: None,
                        sample_count: 1,
                        multiview: None,
                    });
            bundle.set_pipeline(&self.pipeline);
            bundle.set_bind_group(0, group, &[]);
            for (slot, texture) in &groups {
                bundle.set_bind_group(1, texture, &[]);
                bundle.draw(0..6, *slot..*slot + 1);
            }
            bundle.finish(&Default::default())
        }));
        log::info!(
            "Sphere rows={rows} cols={cols} page={} tiles={shown} first={first} side_m={:.3} radius_m={} eyes=2 overlay={}",
            first / count,
            self.tiles[0].side,
            sphere::RADIUS,
            shown < groups.len()
        );
    }

    pub fn update(
        &mut self,
        format: TextureFormat,
        grid: &mut grid::Grid,
        g: &mut gpu::Gpu,
        host: &impl super::app::Ui,
        dirty: bool,
    ) {
        if dirty || self.bundles.is_none() {
            let overlay = grid.prepare_wall(g, host);
            self.record(format, grid, g, overlay);
        }
    }

    pub fn draw(
        &self,
        frame: &mut Frame,
        anchor: Mat4,
        pointer: Option<(f32, f32)>,
    ) -> anyhow::Result<()> {
        frame.projection()?;
        let (x, y) = pointer.unwrap_or((-100., -100.));
        for (eye, clip) in projection::views(&frame.views, anchor).iter().enumerate() {
            let mut camera = [0f32; 20];
            camera[..16].copy_from_slice(clip);
            camera[16..18].copy_from_slice(&[x, y]);
            frame
                .gpu
                .queue
                .write_buffer(&self.eyes[eye], 0, bytemuck::bytes_of(&camera));
            let mut pass = frame.begin_eye(eye, Color::TRANSPARENT);
            pass.execute_bundles([&self.bundles.as_ref().unwrap()[eye]]);
        }
        Ok(())
    }
}
