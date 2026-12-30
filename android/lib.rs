#![cfg(target_os = "android")]

use super::*;
pub(super) mod projection;
use glam::{Mat4, Quat, Vec3};
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindingResource, BlendState, Buffer,
    BufferDescriptor, BufferUsages, ColorTargetState, ColorWrites, FragmentState, RenderPipeline,
    RenderPipelineDescriptor, VertexState, include_wgsl,
};
use xr_runtime::{AndroidApp, Application, Frame, Gpu, Quad, openxr as xr};

static ROOT: std::sync::OnceLock<(PathBuf, grid::Options)> = std::sync::OnceLock::new();

fn options(app: &AndroidApp) -> jni::errors::Result<grid::Options> {
    use jni::{JValue, JavaVM, jni_sig, jni_str, objects::JObject};
    // NativeActivity owns both references throughout android_main.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let activity = app.activity_as_ptr().cast();
    vm.attach_current_thread(|env| -> jni::errors::Result<_> {
        let activity = unsafe { env.as_cast_raw::<JObject>(&activity)? };
        let intent = env
            .call_method(
                activity,
                jni_str!("getIntent"),
                jni_sig!("()Landroid/content/Intent;"),
                &[],
            )?
            .l()?;
        let key = env.new_string("static")?;
        let fixed = env
            .call_method(
                &intent,
                jni_str!("getBooleanExtra"),
                jni_sig!("(Ljava/lang/String;Z)Z"),
                &[JValue::Object(&key), JValue::Bool(jni::sys::JNI_FALSE)],
            )?
            .z()?;
        let key = env.new_string("interval")?;
        let interval = env
            .call_method(
                &intent,
                jni_str!("getFloatExtra"),
                jni_sig!("(Ljava/lang/String;F)F"),
                &[JValue::Object(&key), JValue::Float(3.)],
            )?
            .f()?;
        Ok(grid::Options::spatial(fixed, interval))
    })
}

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_tag("LookXR")
            .with_max_level(log::LevelFilter::Info),
    );
    std::panic::set_hook(Box::new(|panic| log::error!("{panic}")));
    if let Some(dir) = app.internal_data_path() {
        let _ = preview::TEMP.set(dir);
    }
    let Some(dir) = app.external_data_path() else {
        log::error!("External storage unavailable");
        return;
    };
    let options = options(&app).unwrap_or_else(|e| {
        log::warn!("Grid options unavailable: {e}");
        grid::Options::spatial(false, 3.)
    });
    source::init(&app);
    let _ = ROOT.set((dir, options));
    if let Err(err) = xr_runtime::run::<Screen>(app, "Look") {
        log::error!("{err:#}");
    }
}

struct Screen {
    browser: platform::Browser,
    #[cfg(feature = "stereo-test")]
    test: projection::Test,
    pipeline: RenderPipeline,
    cursor: Buffer,
    group: BindGroup,
    pointer: Option<(f32, f32)>,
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
    const QUAD_EXTENT: Option<[u32; 2]> = Some(platform::SIZE);
    const ANDROID_VIDEO: bool = true;
    const RIGHT_CONTROLLER: bool = true;
    const PASSTHROUGH: bool = true;
    fn new(gpu: &Gpu) -> Self {
        let dev = gpu.device;
        let (root, options) = ROOT.get().unwrap();
        let browser = platform::Browser::new(gpu, root.clone(), *options);
        let fallback = browser.fallback_texture();
        let direct = fallback.is_none();
        let shader = dev.create_shader_module(include_wgsl!("screen.wgsl"));
        let pipeline = dev.create_render_pipeline(&RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: VertexState {
                module: &shader,
                entry_point: Some(if direct { "cursor_vs" } else { "screen_vs" }),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some(if direct { "cursor_fs" } else { "screen_fs" }),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: gpu.quad.unwrap().format,
                    blend: direct.then_some(BlendState::ALPHA_BLENDING),
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let cursor = dev.create_buffer(&BufferDescriptor {
            label: None,
            size: 8,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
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
        let group = dev.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        Self {
            pipeline,
            cursor,
            group,
            pointer: None,
            browser,
            #[cfg(feature = "stereo-test")]
            test: projection::Test::new(gpu),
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
        #[cfg(feature = "stereo-test")]
        if cfg!(feature = "stereo-test") {
            if let Err(e) = frame.projection() {
                log::error!("Stereo acquisition: {e:#}");
                return;
            }
            self.test.draw(&mut frame, model);
            return;
        }
        self.browser.update(frame.controller, model);
        frame.set_passthrough(self.browser.passthrough());
        if self.browser.draw_video(&mut frame, model) {
            return;
        }
        // Keep ray input at full precision. Subpixel tracking noise alone
        // should not repaint a stationary cursor on the 1280x960 canvas.
        let pointer = self.browser.pointer().map(|(x, y)| (x.round(), y.round()));
        let dirty = !self.browser.playing() && (self.browser.dirty() || self.pointer != pointer);
        let (_, rotation, _) = model.to_scale_rotation_translation();
        let centre = model.transform_point3(Vec3::NEG_Z * 2.);
        let panel = Quad {
            pose: xr::Posef {
                orientation: xr::Quaternionf {
                    x: rotation.x,
                    y: rotation.y,
                    z: rotation.z,
                    w: rotation.w,
                },
                position: xr::Vector3f {
                    x: centre.x,
                    y: centre.y,
                    z: centre.z,
                },
            },
            size: xr::Extent2Df {
                width: 2.4,
                height: 1.8,
            },
            over_projection: false,
        };
        let gpu = frame.gpu;
        if let Err(e) = frame.quad(panel, dirty, |encoder, target| {
            self.browser.redraw(target);
            self.pointer = pointer;
            let direct = !gpu.quad.unwrap().format.has_srgb_suffix();
            if direct && pointer.is_none() {
                return;
            }
            let (x, y) = pointer.unwrap_or((-100., -100.));
            gpu.queue
                .write_buffer(&self.cursor, 0, bytemuck::bytes_of(&[x, y]));
            let mut color = gpu::attachment(target);
            if direct {
                color.ops.load = wgpu::LoadOp::Load;
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(color)],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.group, &[]);
            pass.draw(0..6, 0..1);
        }) {
            log::error!("Quad draw: {e:#}");
        }
    }
}
