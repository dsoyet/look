use super::*;
use app::{
    Host, Input, Ui, Viewer,
    controls::{Controls, SIZE},
};
use std::{cell::Cell, sync::mpsc};
use wgpu::{PredefinedColorSpace, TextureFormat, TextureView, TextureViewDescriptor};

#[derive(Clone)]
pub struct Notifier(mpsc::Sender<Event>);
impl Notifier {
    pub fn send(&self, event: Event) {
        let _ = self.0.send(event);
    }
}

pub fn icon(_: &Path, _: bool) -> Option<Pic> {
    // Use the shared file/folder fallback on Android.
    None
}

pub fn cache_budget() -> u64 {
    128 << 20
}

struct Display {
    target: TextureView,
    dirty: Cell<bool>,
}

impl Ui for Display {
    fn request_redraw(&self) {
        self.dirty.set(true);
    }
    fn scale_factor(&self) -> f32 {
        1.5
    }
}

impl Host for Display {
    fn size(&self) -> [u32; 2] {
        SIZE
    }
    fn fullscreen(&self) -> bool {
        true
    }
    fn set_fullscreen(&self, _: bool) {}
    fn frame_interval(&self) -> Duration {
        Duration::from_secs_f64(1. / 72.)
    }
    fn cursor(&self) -> Option<(f32, f32)> {
        None
    }
    fn configure(&mut self, _: &gpu::Gpu) {}
    fn recover(&mut self, _: &gpu::Gpu) {}
    fn draw(
        &mut self,
        gpu: &mut gpu::Gpu,
        scene: &Scene,
        model: Option<&mut model::Renderer>,
        view: View,
    ) {
        gpu.draw(&self.target, scene, model, view);
    }
    fn draw_grid(&mut self, gpu: &mut gpu::Gpu, grid: &mut grid::Grid) {
        grid.upload(gpu);
        grid.draw(gpu, &self.target, self);
        grid.presented(self);
    }
    fn play(
        &self,
        _: &gpu::Gpu,
        _: &Path,
        _: gallery::Start,
        _: Notifier,
    ) -> Result<gallery::Player, &'static str> {
        Err("Video unavailable")
    }
}

pub struct Browser {
    viewer: Viewer<Display>,
    events: mpsc::Receiver<Event>,
    controls: Controls,
}

impl Browser {
    pub fn new(runtime: &xr_runtime::Gpu, root: PathBuf) -> Self {
        let (tx, events) = mpsc::channel();
        if let Err(e) = fs::create_dir_all(&root) {
            log::error!("Cannot create {}: {e}", root.display());
        }
        let viewer = Viewer::new(
            root,
            Some(grid::Options::spatial()),
            Notifier(tx),
            SIZE,
            || {
                let canvas = gpu::Gpu::new(
                    runtime.device.clone(),
                    runtime.queue.clone(),
                    gpu::Target {
                        size: SIZE,
                        format: TextureFormat::Rgba8Unorm,
                        color_space: PredefinedColorSpace::Srgb,
                    },
                )
                .expect("Create Look Canvas");
                let display = Display {
                    target: canvas.thumbnail_target(SIZE),
                    dirty: Cell::new(true),
                };
                (display, canvas)
            },
        );
        Self {
            viewer,
            events,
            controls: Controls::default(),
        }
    }
    pub fn texture(&self) -> TextureView {
        self.viewer
            .host
            .target
            .texture()
            .create_view(&TextureViewDescriptor {
                format: Some(TextureFormat::Rgba8UnormSrgb),
                ..Default::default()
            })
    }
    pub fn pointer(&self) -> Option<(f32, f32)> {
        self.controls.pointer
    }
    pub fn stereo(&self) -> bool {
        self.video() && self.controls.stereo
    }
    pub fn video(&self) -> bool {
        self.viewer.playing()
    }
    pub fn update(&mut self, controller: Option<xr_runtime::Controller>, anchor: glam::Mat4) {
        for event in self.events.try_iter() {
            self.viewer.event(event);
        }
        let now = Instant::now();
        self.controls
            .update(&mut self.viewer, controller, anchor, now);
        self.viewer.tick(now);
        if self.viewer.host.dirty.replace(false) {
            self.viewer.input(Input::Redraw);
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.viewer.input(Input::Close);
    }
}
