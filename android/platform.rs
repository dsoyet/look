use super::*;
use app::{
    Host, Input, Ui, Viewer,
    controls::{Controls, SIZE},
};
use gallery::android::thumbnail::Sampler;
use std::{cell::Cell, sync::mpsc};
use wgpu::{PredefinedColorSpace, TextureFormat, TextureView, TextureViewDescriptor};

#[derive(Clone)]
pub struct Notifier {
    tx: mpsc::Sender<Event>,
    pub sampler: std::sync::Weak<Sampler>,
}
impl Notifier {
    pub fn send(&self, event: Event) {
        let _ = self.tx.send(event);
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
    video: Cell<Option<gallery::android::Video>>,
    extent: [u32; 2],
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
        gpu: &gpu::Gpu,
        path: &Path,
        start: gallery::Start,
        _: Notifier,
    ) -> Result<gallery::Player, &'static str> {
        log::info!("Video open {}", path.display());
        let (player, video) = gallery::android::Video::open(path, start, &gpu.device, self.extent)
            .map_err(|e| {
                log::error!("Video open failed: {e:#}");
                "Video unavailable"
            })?;
        self.video.set(Some(video));
        Ok(player)
    }
}

pub struct Browser {
    viewer: Viewer<Display>,
    events: mpsc::Receiver<Event>,
    controls: Controls,
    sampler: Arc<Sampler>,
}

impl Browser {
    pub fn new(runtime: &xr_runtime::Gpu, root: PathBuf, options: grid::Options) -> Self {
        let (tx, events) = mpsc::channel();
        let sampler = Arc::new(Sampler::new(runtime.device, runtime.queue));
        if let Err(e) = fs::create_dir_all(&root) {
            log::error!("Cannot create {}: {e}", root.display());
        }
        let viewer = Viewer::new(
            root,
            Some(options),
            Notifier {
                tx,
                sampler: Arc::downgrade(&sampler),
            },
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
                    video: Cell::new(None),
                    extent: runtime.extent,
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
            sampler,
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
    pub fn draw_video(&mut self, frame: &mut xr_runtime::Frame, anchor: glam::Mat4) -> bool {
        let slot = self.viewer.host.video.get_mut();
        let Some(video) = slot else { return false };
        let stereo = self.controls.stereo.then_some(self.controls.swap);
        let matrices =
            super::xr_backend::projection::matrices(&frame.views, anchor, stereo.is_some());
        let time = frame.predicted_display_time.as_nanos();
        // The encoder is untouched. Gallery records both layers or neither.
        // The runtime submits immediately after render and keeps the views alive.
        let drawn = unsafe {
            frame.with_eye_targets(|encoder, targets| {
                video.draw(encoder, targets, matrices, stereo, time)
            })
        };
        let state = video.state();
        if matches!(
            state,
            gallery::State::Ended | gallery::State::Stopped | gallery::State::Failed(_)
        ) {
            log::info!("Video terminal {state:?}");
            *slot = None;
            self.viewer.event(Event::Video(state));
        }
        drawn.unwrap_or_else(|e| {
            log::error!("Video draw: {e:#}");
            false
        })
    }
    pub fn update(&mut self, controller: Option<xr_runtime::Controller>, anchor: glam::Mat4) {
        self.sampler.submit();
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
        self.viewer.host.video.take();
        self.sampler.close();
    }
}
