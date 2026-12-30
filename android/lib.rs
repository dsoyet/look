#![cfg(target_os = "android")]

use super::*;
pub(super) mod projection;
use glam::{Mat4, Quat, Vec3};
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindingResource, Buffer, BufferDescriptor,
    BufferUsages, Color, FilterMode, FragmentState, RenderPipeline, RenderPipelineDescriptor,
    SamplerDescriptor, VertexState, include_wgsl,
};
use xr_runtime::{AndroidApp, Application, Frame, Gpu, openxr as xr};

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
    const ANDROID_VIDEO: bool = true;
    const RIGHT_CONTROLLER: bool = true;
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
        let (root, options) = ROOT.get().unwrap();
        let browser = platform::Browser::new(gpu, root.clone(), *options);
        let texture = browser.texture();
        let sampler = dev.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let eyes = std::array::from_fn(|_| {
            let buffer = dev.create_buffer(&BufferDescriptor {
                label: None,
                size: 80,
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
            self.test.draw(&mut frame, model);
            return;
        }
        self.browser.update(frame.controller, model);
        if self.browser.draw_video(&mut frame, model) {
            return;
        }
        let (x, y) = self.browser.pointer().unwrap_or((-100., -100.));
        for (i, matrix) in projection::matrices(&views, model, false)
            .iter()
            .enumerate()
        {
            let (buffer, group) = &self.eyes[i];
            frame
                .gpu
                .queue
                .write_buffer(buffer, 0, bytemuck::bytes_of(matrix));
            frame
                .gpu
                .queue
                .write_buffer(buffer, 64, bytemuck::bytes_of(&[x, y]));
            let mut pass = frame.begin_eye(i, Color::BLACK);
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..6, 0..1);
        }
    }
}
