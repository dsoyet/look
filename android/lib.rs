#![cfg(target_os = "android")]

use anyhow::{Result, ensure};
use glam::{Mat4, Quat, Vec3};
use image::RgbaImage;
use scene::*;
use std::{io::Cursor, sync::Arc};
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindingResource, Buffer, BufferDescriptor,
    BufferUsages, Color, FilterMode, FragmentState, PredefinedColorSpace, RenderPipeline,
    RenderPipelineDescriptor, SamplerDescriptor, TextureFormat, TextureView, TextureViewDescriptor,
    VertexState, include_wgsl,
};
use xr_runtime::{AndroidApp, Application, Frame, Gpu, openxr as xr};

macro_rules! trace {
    ($($arg:tt)*) => { log::debug!($($arg)*) };
}
#[path = "../src/gpu.rs"]
mod gpu;
#[path = "../src/layout.rs"]
mod layout;
#[path = "../src/scene.rs"]
mod scene;

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_tag("LookXR")
            .with_max_level(log::LevelFilter::Info),
    );
    std::panic::set_hook(Box::new(|panic| log::error!("{panic}")));
    if let Err(err) = xr_runtime::run::<Screen>(app, "Look") {
        log::error!("{err:#}");
    }
}

fn grid(runtime: &Gpu) -> Result<TextureView> {
    const IMAGES: [&[u8]; 4] = [
        include_bytes!("sun.png"),
        include_bytes!("peaks.png"),
        include_bytes!("sail.png"),
        include_bytes!("moon.png"),
    ];
    let size = [1280, 960];
    let mut canvas = gpu::Gpu::new(
        runtime.device.clone(),
        runtime.queue.clone(),
        gpu::Target {
            size,
            format: TextureFormat::Rgba8Unorm,
            color_space: PredefinedColorSpace::Srgb,
        },
    )?;
    let mut scene = Scene::default();
    for (i, bytes) in IMAGES.iter().enumerate() {
        let pic = raster(Cursor::new(bytes))?;
        let ([x, y], [w, h]) = layout::subcell(size, IMAGES.len(), i);
        let mut rect = View::new(w, h).fit(pic.width() as _, pic.height() as _);
        rect[0] += x as f32;
        rect[1] += y as f32;
        scene.pic(rect, pic);
    }
    let target = canvas.thumbnail_target(size);
    // One initialization submit before the runtime starts its frame loop.
    let mut enc = canvas.device.create_command_encoder(&Default::default());
    canvas.draw_canvas(
        &mut enc,
        gpu::attachment(&target),
        &scene,
        View::new(size[0], size[1]),
    );
    ensure!(
        canvas.queue.submit([enc.finish()]).is_some(),
        "Canvas submission failed"
    );
    log::info!(
        "Look Canvas grid=2x2 images={} size={size:?}",
        scene.quads.len()
    );
    Ok(target.texture().create_view(&TextureViewDescriptor {
        format: Some(TextureFormat::Rgba8UnormSrgb),
        ..Default::default()
    }))
}

struct Screen {
    pipeline: RenderPipeline,
    eyes: [(Buffer, BindGroup); 2],
    anchor: Option<Mat4>,
}

fn position(view: &xr::View) -> Vec3 {
    let p = view.pose.position;
    Vec3::new(p.x, p.y, p.z)
}

fn rotation(view: &xr::View) -> Quat {
    let q = view.pose.orientation;
    Quat::from_xyzw(q.x, q.y, q.z, q.w)
}

impl Application for Screen {
    fn new(gpu: &Gpu) -> Self {
        let dev = gpu.device;
        let shader = dev.create_shader_module(include_wgsl!("screen.wgsl"));
        let pipeline = dev.create_render_pipeline(&RenderPipelineDescriptor {
            label: None,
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
                targets: &[Some(gpu.format.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let texture = grid(gpu).expect("Static grid");
        let sampler = dev.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let eyes = std::array::from_fn(|_| {
            let buffer = dev.create_buffer(&BufferDescriptor {
                label: None,
                size: 64,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let group = dev.create_bind_group(&BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    },
                    BindGroupEntry {
                        binding: 1,
                        resource: BindingResource::TextureView(&texture),
                    },
                    BindGroupEntry {
                        binding: 2,
                        resource: BindingResource::Sampler(&sampler),
                    },
                ],
            });
            (buffer, group)
        });
        Self {
            pipeline,
            eyes,
            anchor: None,
        }
    }

    fn render(&mut self, mut frame: Frame) {
        let views = frame.views;
        // Freeze the initial binocular midpoint and direction in LOCAL space.
        let model = *self.anchor.get_or_insert_with(|| {
            Mat4::from_rotation_translation(
                rotation(&views[0]).slerp(rotation(&views[1]), 0.5),
                (position(&views[0]) + position(&views[1])) * 0.5,
            )
        });
        for (i, view) in views.iter().enumerate() {
            let f = view.fov;
            let n = 0.05;
            let projection = Mat4::frustum_rh(
                n * f.angle_left.tan(),
                n * f.angle_right.tan(),
                n * f.angle_down.tan(),
                n * f.angle_up.tan(),
                n,
                50.0,
            );
            let eye = Mat4::from_rotation_translation(rotation(view), position(view));
            let matrix = projection * eye.inverse() * model;
            let (buffer, group) = &self.eyes[i];
            frame
                .gpu
                .queue
                .write_buffer(buffer, 0, bytemuck::bytes_of(&matrix.to_cols_array()));
            let mut pass = frame.begin_eye(i, Color::BLACK);
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..6, 0..1);
        }
    }
}
