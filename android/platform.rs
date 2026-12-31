use super::*;
#[path = "captions.rs"]
mod captions;
#[cfg(feature = "mobile")]
#[path = "../mobile/backend.rs"]
mod mobile;
#[cfg(not(feature = "mobile"))]
use app::controls::Controls;
#[cfg(not(feature = "mobile"))]
pub(crate) use app::controls::SIZE;
use app::{Host, Input, Ui, Viewer};
use gallery::android::thumbnail::Sampler;
use sessions::{MediaGate, Playback};
use std::{
    cell::Cell,
    sync::{atomic::AtomicU64, mpsc},
};
#[cfg(not(feature = "mobile"))]
use wgpu::TextureViewDescriptor;
use wgpu::{PredefinedColorSpace, TextureFormat, TextureView};

#[derive(Clone)]
pub struct Notifier {
    tx: mpsc::Sender<Event>,
    #[cfg(feature = "mobile")]
    wake: winit::event_loop::EventLoopProxy<()>,
    pub sampler: std::sync::Weak<Sampler>,
    pub gate: Arc<MediaGate>,
    pub covers: Arc<grid::Covers>,
    pub local: bool,
    pub slot: usize,
    #[cfg(feature = "mobile")]
    pub folder: Option<&'static str>,
}
impl Notifier {
    pub fn send(&self, event: Event) {
        let _ = self.tx.send(event);
        #[cfg(feature = "mobile")]
        let _ = self.wake.send_event(());
    }
}

pub fn icon(_: &Path, _: bool) -> Option<Pic> {
    // Use the shared file/folder fallback on Android.
    None
}

struct Display {
    captions: Cell<Option<gallery::captions::Overlay>>,
    video: Cell<Option<(gallery::android::Video, Playback)>>,
    opening: Cell<Option<(Instant, Arc<AtomicU64>)>>,
    extent: [u32; 2],
    target: Option<TextureView>,
    dirty: Cell<bool>,
    #[cfg(feature = "mobile")]
    scale: f32,
    #[cfg(feature = "mobile")]
    camera: Cell<mobile::video_view::Camera>,
    #[cfg(feature = "scroll-test")]
    changed: Cell<Option<Instant>>,
}

impl Ui for Display {
    fn request_redraw(&self) {
        self.dirty.set(true);
    }
    fn scale_factor(&self) -> f32 {
        #[cfg(feature = "mobile")]
        return self.scale;
        #[cfg(not(feature = "mobile"))]
        1.5
    }
}

pub(crate) fn decoder_message(error: &anyhow::Error) -> &'static str {
    if let Some(detail) = error.downcast_ref::<gallery::android::DecoderError>() {
        detail.kind.label()
    } else if error.is::<std::io::Error>() {
        "Video read failed"
    } else {
        "Video initialization failed"
    }
}

impl Host for Display {
    fn size(&self) -> [u32; 2] {
        #[cfg(feature = "mobile")]
        return self.extent;
        #[cfg(not(feature = "mobile"))]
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
        gpu.draw(self.target.as_ref().unwrap(), scene, model, view);
    }
    fn draw_grid(&mut self, gpu: &mut gpu::Gpu, grid: &mut grid::Grid) {
        grid.upload(gpu);
        grid.draw(gpu, self.target.as_ref().unwrap(), self);
        grid.presented(self);
    }
    fn play(
        &self,
        gpu: &gpu::Gpu,
        path: &Path,
        start: gallery::Start,
        proxy: Notifier,
    ) -> Result<gallery::Player, &'static str> {
        #[cfg(feature = "startup-test")]
        log::info!("M27 request");
        let lease = proxy.gate.claim().ok_or("Video busy")?;
        #[cfg(feature = "startup-test")]
        log::info!("M27 claimed");
        #[cfg(not(feature = "mobile"))]
        log::info!("Video open remote={}", source::relative(path).is_some());
        #[cfg(feature = "mobile")]
        {
            let stem = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            let vr = stem.contains("vr180") || stem.contains("180_lr") || stem.contains("180_sbs");
            self.camera
                .set(mobile::video_view::Camera::default().projection(vr));
            #[cfg(feature = "scroll-test")]
            self.changed.set(None);
            log::info!("Video open vr180={vr}");
        }
        self.opening.set(None);
        let result = if !cfg!(feature = "mobile") || source::relative(path).is_some() {
            let path = path.to_owned();
            gallery::android::Video::open_stream(start, &gpu.device, self.extent).map(
                |(player, video, opener)| {
                    #[cfg(not(feature = "mobile"))]
                    let video = video.with_xr_queue(&gpu.queue);
                    let count = Arc::new(AtomicU64::new(0));
                    self.opening.set(Some((Instant::now(), count.clone())));
                    std::thread::spawn(move || {
                        let result = jni::JavaVM::singleton()
                            .map_err(anyhow::Error::from)
                            .and_then(|vm| {
                                vm.attach_current_thread(|_| -> anyhow::Result<()> {
                                    let Some(relative) = source::relative(&path) else {
                                        return opener.run_local(&path);
                                    };
                                    let media = source::media(relative, opener.cancelled(), count)?;
                                    opener.run(media)
                                })
                            });
                        if let Err(e) = result {
                            log::warn!("Video stream unavailable: {e:#}");
                        }
                    });
                    (player, video)
                },
            )
        } else {
            gallery::android::Video::open(path, start, &gpu.device, self.extent)
        };
        let (player, video) = result.map_err(|e| {
            log::error!("Video open failed: {e:#}");
            decoder_message(&e)
        })?;
        #[cfg(feature = "startup-test")]
        log::info!("M27 scheduled");
        self.captions.set(Some(captions::open(path)));
        self.video.set(Some((video, lease)));
        Ok(player)
    }
}

#[cfg(not(feature = "mobile"))]
pub struct Browser {
    viewer: Viewer<Display>,
    events: mpsc::Receiver<Event>,
    controls: Controls,
}

#[cfg(not(feature = "mobile"))]
pub struct Shared {
    pub canvas: gpu::Gpu,
    pub sampler: Arc<Sampler>,
    gate: Arc<MediaGate>,
    covers: Arc<grid::Covers>,
}

#[cfg(not(feature = "mobile"))]
impl Shared {
    pub fn new(runtime: &xr_runtime::Gpu) -> Self {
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
        Self {
            canvas,
            sampler: Arc::new(Sampler::new(runtime.device, runtime.queue).with_segment_sync()),
            gate: Arc::default(),
            covers: Arc::default(),
        }
    }
}

#[cfg(not(feature = "mobile"))]
impl Drop for Shared {
    fn drop(&mut self) {
        self.covers.shutdown();
        self.sampler.close();
    }
}

#[cfg(not(feature = "mobile"))]
impl Browser {
    pub fn new(
        runtime: &xr_runtime::Gpu,
        shared: &Shared,
        root: PathBuf,
        options: grid::Options,
        slot: usize,
        local: bool,
    ) -> Self {
        let (tx, events) = mpsc::channel();
        if let Err(e) = fs::create_dir_all(&root) {
            log::error!("Cannot create {}: {e}", root.display());
        }
        let viewer = Viewer::new(
            root,
            Some(options),
            Notifier {
                tx,
                sampler: Arc::downgrade(&shared.sampler),
                gate: shared.gate.clone(),
                covers: shared.covers.clone(),
                local,
                slot,
            },
            SIZE,
            || {
                let canvas = shared.canvas.clone();
                let display = Display {
                    captions: Cell::default(),
                    video: Cell::new(None),
                    opening: Cell::new(None),
                    extent: runtime.extent,
                    // Only runtimes without mutable sRGB images need a staging canvas.
                    target: runtime
                        .quad
                        .unwrap()
                        .format
                        .has_srgb_suffix()
                        .then(|| canvas.thumbnail_target(SIZE)),
                    dirty: Cell::new(true),
                };
                (display, canvas)
            },
        );
        log::info!(
            "Browser slot={slot} shared_device={} shared_queue={}",
            viewer.gpu.device == *runtime.device,
            viewer.gpu.queue == *runtime.queue
        );
        Self {
            viewer,
            events,
            controls: Controls::default(),
        }
    }
    pub fn fallback_texture(&self) -> Option<TextureView> {
        Some(
            self.viewer
                .host
                .target
                .as_ref()?
                .texture()
                .create_view(&TextureViewDescriptor {
                    format: Some(TextureFormat::Rgba8UnormSrgb),
                    ..Default::default()
                }),
        )
    }
    pub fn dirty(&self) -> bool {
        self.viewer.host.dirty.get()
    }
    pub fn redraw(&mut self, target: &TextureView) {
        let direct = self.viewer.host.target.is_none();
        if direct {
            self.viewer.host.target = Some(target.clone());
        }
        if self.viewer.host.dirty.replace(false) || direct {
            self.viewer.input(Input::Redraw);
        }
        if direct {
            self.viewer.host.target = None;
        }
    }
    pub fn browsing(&self) -> bool {
        self.viewer.grid.as_ref().is_some_and(|g| g.visible)
    }

    pub fn prefers_sphere(&self) -> bool {
        self.viewer.grid.as_ref().is_some_and(grid::Grid::sphere)
    }

    pub fn sphere(&self) -> bool {
        self.browsing() && self.prefers_sphere()
    }

    pub fn set_sphere(&mut self, enabled: bool) {
        self.viewer
            .grid
            .as_mut()
            .unwrap()
            .set_sphere(enabled, &self.viewer.host);
    }

    pub fn wall_hit(
        &self,
        tiles: &[sphere::Tile],
        anchor: glam::Mat4,
        origin: glam::Vec3,
        aim: glam::Quat,
    ) -> Option<(f32, f32)> {
        let grid = self.viewer.grid.as_ref()?;
        if grid.tree_open() {
            return spatial::Spatial::new(anchor, 0)
                .hit(origin, aim)
                .map(|(_, p)| p);
        }
        if !aim.is_normalized() {
            return None;
        }
        let local = anchor.inverse();
        grid.wall_hit(
            tiles,
            local.transform_point3(origin),
            local.transform_vector3(aim * glam::Vec3::NEG_Z),
        )
    }

    pub fn draw_wall(
        &mut self,
        wall: &mut xr_backend::wall::Wall,
        frame: &mut xr_runtime::Frame,
        anchor: glam::Mat4,
    ) -> anyhow::Result<()> {
        wall.update(
            frame.gpu.format,
            self.viewer.grid.as_mut().unwrap(),
            &mut self.viewer.gpu,
            &self.viewer.host,
            self.viewer.host.dirty.replace(false),
        );
        wall.draw(frame, anchor, self.pointer(), None)
    }

    pub fn loading_slot(&self) -> Option<usize> {
        let grid = self.viewer.grid.as_ref()?;
        (self.playing() && grid.sphere()).then(|| grid.wall_slot())
    }

    pub fn playing(&self) -> bool {
        self.viewer.playing()
    }
    pub fn balance(&mut self, other: &mut Self) {
        if let (Some(a), Some(b)) = (&mut self.viewer.grid, &mut other.viewer.grid) {
            a.balance(b);
        }
    }
    pub fn pointer(&self) -> Option<(f32, f32)> {
        self.controls.pointer
    }
    pub fn immersive(&self) -> bool {
        self.playing() && self.controls.stereo
    }

    pub fn draw_video(
        &mut self,
        frame: &mut xr_runtime::Frame,
        anchor: glam::Mat4,
        space: &spatial::Spatial,
    ) -> bool {
        let slot = self.viewer.host.video.get_mut();
        let Some((video, _lease)) = slot else {
            return false;
        };
        if let Err(e) = frame.projection() {
            log::error!("Eye acquisition: {e:#}");
            return false;
        }
        let stereo = self.controls.stereo.then_some(self.controls.swap);
        let matrices = super::xr_backend::projection::matrices(
            &frame.views,
            if stereo.is_some() {
                anchor
            } else {
                space.video_anchor()
            },
            stereo.is_some(),
        );
        let time = frame.predicted_display_time.as_nanos();
        // The encoder is untouched. Gallery records both layers or neither.
        // The runtime submits immediately after render and keeps the views alive.
        let drawn = unsafe {
            frame.with_eye_targets(|encoder, targets| {
                video.draw_curved(encoder, targets, matrices, stereo, time, space.curvature)
            })
        };
        let mut state = video.state();
        if !matches!(state, gallery::State::Stopped | gallery::State::Ended)
            && matches!(drawn, Ok(false))
            && self
                .viewer
                .host
                .opening
                .get_mut()
                .as_ref()
                .is_some_and(|(start, _)| start.elapsed() > Duration::from_secs(12))
        {
            log::error!("Video first frame timed out");
            state = gallery::State::Failed(-1);
        }
        if matches!(
            state,
            gallery::State::Ended | gallery::State::Stopped | gallery::State::Failed(_)
        ) {
            log::info!("Video terminal {state:?}");
            *slot = None;
            self.viewer.host.opening.take();
            self.viewer.host.captions.take();
            self.controls.stereo = false;
            self.viewer.event(Event::Video(state));
        }
        let drawn = drawn.unwrap_or_else(|e| {
            log::error!("Video draw: {e:#}");
            false
        });
        if drawn
            && let Some((start, count)) = self.viewer.host.opening.take()
            && count.load(Ordering::Relaxed) != 0
        {
            log::info!(
                "SMB media first_draw bytes={} elapsed_us={}",
                count.load(Ordering::Relaxed),
                start.elapsed().as_micros()
            );
        }
        if !drawn {
            // Gallery left the encoder untouched. Release both acquired
            // images in COLOR_ATTACHMENT_OPTIMAL while the quad is shown.
            for i in 0..2 {
                drop(frame.begin_eye(i, wgpu::Color::TRANSPARENT));
            }
        }
        drawn
    }
    pub fn update(
        &mut self,
        controller: Option<xr_runtime::Controller>,
        hit: Option<(f32, f32)>,
        previous: Option<xr_runtime::Controller>,
    ) {
        for event in self.events.try_iter() {
            self.viewer.event(event);
        }
        let now = Instant::now();
        self.controls
            .update(&mut self.viewer, controller, hit, previous, now);
        if let Some((video, _)) = self.viewer.host.video.get_mut() {
            video.set_scrubbing(
                controller.is_some_and(|c| c.stick[0].abs() >= 0.55 && c.trigger < 0.35),
            );
        }
        self.viewer.tick(now);
    }
}

#[cfg(not(feature = "mobile"))]
impl Drop for Browser {
    fn drop(&mut self) {
        self.viewer.input(Input::Close);
        self.viewer.host.video.take();
    }
}
