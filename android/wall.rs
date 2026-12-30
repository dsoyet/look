//! One render bundle per eye. Re-record only when the visible cache or
//! layout changes. No per-tile swapchains, copies, or texture arrays.
use super::{gpu, grid, platform::SIZE, projection, sphere};
use glam::Mat4;
use wgpu::{util::DeviceExt, *};
use xr_runtime::{Frame, Gpu};

pub struct Wall {
    pipeline: RenderPipeline,
    sampler: Sampler,
    eyes: [Buffer; 2],
    instances: Buffer,
    pub tiles: Vec<sphere::Tile>,
    mesh: Option<Mesh>,
    page: Option<Page>,
    bundles: Option<[RenderBundle; 2]>,
}

struct Page {
    key: (u64, usize, usize),
    captions: TextureView,
}

struct Mesh {
    vertices: Buffer,
    indices: Buffer,
    stride: i32,
    count: u32,
}

impl Mesh {
    fn new(device: &Device, rows: usize) -> (Self, Vec<sphere::Tile>) {
        let sphere::Mesh {
            tiles,
            steps,
            mut vertices,
            mut indices,
        } = sphere::mesh(rows);
        let stride = (vertices.len() / tiles.len()) as i32;
        let count = indices.len() as u32;
        log::info!(
            "Sphere mesh rows={rows} steps={}x{} vertices={} triangles={}",
            steps[0],
            steps[1],
            vertices.len(),
            indices.len() / 3 * tiles.len()
        );
        // The transparent tree still uses its original plane and hit test.
        vertices.extend([
            [-1.2, 0.9, -2., 0., 0.],
            [1.2, 0.9, -2., 1., 0.],
            [-1.2, -0.9, -2., 0., 1.],
            [1.2, -0.9, -2., 1., 1.],
        ]);
        indices.extend([0, 2, 1, 1, 2, 3]);
        let upload = |usage, contents| {
            device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("Look sphere grid"),
                usage,
                contents,
            })
        };
        (
            Self {
                vertices: upload(BufferUsages::VERTEX, bytemuck::cast_slice(&vertices)),
                indices: upload(BufferUsages::INDEX, bytemuck::cast_slice(&indices)),
                stride,
                count,
            },
            tiles,
        )
    }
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
                buffers: &[Some(VertexBufferLayout {
                    array_stride: size_of::<[f32; 5]>() as u64,
                    step_mode: VertexStepMode::Vertex,
                    attributes: &vertex_attr_array![0 => Float32x3, 1 => Float32x2],
                })],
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
            instances: uniform(48 * (sphere::MAX + 1) as u64),
            tiles: vec![],
            mesh: None,
            page: None,
            bundles: None,
        }
    }

    pub fn release(&mut self) {
        if self.page.take().is_some() {
            self.bundles = None;
            self.mesh = None;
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
        if self.tiles.len() != count {
            let (mesh, tiles) = Mesh::new(&g.device, rows);
            self.mesh = Some(mesh);
            self.tiles = tiles;
        }
        let mesh = self.mesh.as_ref().unwrap();
        if self.page.as_ref().is_none_or(|p| p.key != key) {
            self.page = Some(Page {
                key,
                captions: grid.captions(g),
            });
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
        let mut data = [[0f32; 12]; sphere::MAX + 1];
        let mut groups = vec![];
        let [w, h] = SIZE.map(|v| v as f32);
        let (dx, dy) = (w / cols as f32, h / rows as f32);
        for item in grid.wall_items() {
            let i = item.slot;
            data[i][..4].copy_from_slice(&[(i % cols) as f32 * dx, (i / cols) as f32 * dy, dx, dy]);
            data[i][4] = u8::from(item.selected) as f32;
            if item.caption {
                data[i][5] = i as f32 / count as f32;
                data[i][6] = 1. / count as f32;
            }
            data[i][7] = if grid.tree_open() { -1. } else { 0. };
            data[i][8] = self.tiles[i].aspect();
            groups.push((i as u32, texture(item.view)));
        }
        let shown = groups.len();
        if let Some(view) = overlay {
            data[count][..4].copy_from_slice(&[0., 0., w, h]);
            data[count][7] = if grid.tree_open() { 1. } else { 2. };
            data[count][8] = 1.;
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
            bundle.set_vertex_buffer(0, mesh.vertices.slice(..));
            bundle.set_index_buffer(mesh.indices.slice(..), IndexFormat::Uint16);
            bundle.set_bind_group(0, group, &[]);
            for (slot, texture) in &groups {
                bundle.set_bind_group(1, texture, &[]);
                let indices = if *slot as usize == count {
                    mesh.count..mesh.count + 6
                } else {
                    0..mesh.count
                };
                bundle.draw_indexed(indices, *slot as i32 * mesh.stride, *slot..*slot + 1);
            }
            bundle.finish(&Default::default())
        }));
        log::info!(
            "Sphere rows={rows} cols={cols} page={} tiles={shown} first={first} radius_m={} eyes=2 overlay={}",
            first / count,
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
        loading: Option<usize>,
    ) -> anyhow::Result<()> {
        frame.projection()?;
        // Operator on Quest cannot override head tracking. Shift both eyes
        // together for the spatial test, below the Grid's stick threshold.
        #[cfg(feature = "sphere-test")]
        let anchor = frame.controller.map_or(anchor, |c| {
            let [x, y] = c.stick;
            if (0.32..0.48).contains(&x.abs().max(y.abs())) {
                anchor * Mat4::from_translation(glam::Vec3::new(-x, -y, 0.))
            } else {
                anchor
            }
        });
        let (x, y) = pointer.unwrap_or((-100., -100.));
        for (eye, clip) in projection::views(&frame.views, anchor).iter().enumerate() {
            let mut camera = [0f32; 20];
            camera[..16].copy_from_slice(clip);
            camera[16..18].copy_from_slice(&[x, y]);
            camera[18] = loading.map_or(0., |slot| (slot + 1) as f32);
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
