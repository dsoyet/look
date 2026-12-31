//! A NativeActivity owns the winit event loop. Only its Surface is transient.
use super::*;
use winit::{
    application::ApplicationHandler,
    event::{ElementState, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    keyboard::{Key, NamedKey},
    platform::android::EventLoopBuilderExtAndroid,
    window::{Window, WindowId},
};

#[path = "immersive.rs"]
mod immersive;
#[path = "storage.rs"]
mod storage;
#[path = "touch.rs"]
mod touch;
#[path = "video_view.rs"]
pub(super) mod video_view;

#[derive(Default)]
struct Launch {
    folder: Option<&'static str>,
    index: Option<usize>,
}

fn launch(app: &AndroidApp) -> jni::errors::Result<Launch> {
    use jni::{
        JValue, JavaVM, jni_sig, jni_str,
        objects::{JObject, JString},
    };
    // Android owns both references until android_main returns.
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
        let key = env.new_string("folder")?;
        let name = env
            .call_method(
                &intent,
                jni_str!("getStringExtra"),
                jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                &[JValue::Object(&key)],
            )?
            .l()?;
        if name.is_null() {
            return Ok(Launch::default());
        }
        let name = env.cast_local::<JString>(name)?;
        let folder = match name.to_string().as_str() {
            "Copy" => "Copy",
            "Favorites" => "Favorites",
            _ => return Ok(Launch::default()),
        };
        let key = env.new_string("index")?;
        let index = env
            .call_method(
                &intent,
                jni_str!("getIntExtra"),
                jni_sig!("(Ljava/lang/String;I)I"),
                &[JValue::Object(&key), JValue::Int(-1)],
            )?
            .i()?;
        Ok(Launch {
            folder: Some(folder),
            index: index.try_into().ok(),
        })
    })
}

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_tag("LookMobile")
            .with_max_level(log::LevelFilter::Info),
    );
    std::panic::set_hook(Box::new(|panic| log::error!("{panic}")));
    if let Some(dir) = app.internal_data_path() {
        let _ = preview::TEMP.set(dir);
    }
    source::init(&app);
    let events = EventLoop::builder()
        .with_android_app(app.clone())
        .build()
        .expect("Android event loop");
    let mut look = Look {
        app,
        wake: events.create_proxy(),
        screen: None,
    };
    if let Err(error) = events.run_app(&mut look) {
        log::error!("Event loop: {error}");
    }
}

struct Look {
    app: AndroidApp,
    wake: EventLoopProxy<()>,
    screen: Option<Screen>,
}

struct Screen {
    viewer: Viewer<Display>,
    sampler: Arc<Sampler>,
    events: mpsc::Receiver<Event>,
    surface: Option<wgpu::Surface<'static>>,
    config: wgpu::SurfaceConfiguration,
    instance: wgpu::Instance,
    window: Arc<Window>,
    touch: touch::InputState,
    active: bool,
    index: Option<usize>,
    default_columns: usize,
}

fn columns([w, h]: [u32; 2], scale: f32) -> usize {
    let tablet = w.min(h) as f32 / scale >= 600.;
    2 + usize::from(w > h) + usize::from(tablet)
}

impl Screen {
    fn refresh_storage(&mut self, app: &AndroidApp) {
        let before = source::public();
        source::check_public(app);
        if source::public() != before {
            self.viewer.grid.as_mut().unwrap().storage_changed();
            self.viewer.host.request_redraw();
        }
    }

    fn new(events: &ActiveEventLoop, app: &AndroidApp, wake: EventLoopProxy<()>) -> Result<Self> {
        let window = Arc::new(events.create_window(Window::default_attributes())?);
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let surface = instance.create_surface(window.clone())?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))?;
        let size: [u32; 2] = window.inner_size().into();
        let size = size.map(|d| d.max(1));
        let scale = window.scale_factor() as f32;
        let default_columns = columns(size, scale);
        let mut config = surface
            .get_default_config(&adapter, size[0], size[1])
            .context("No Vulkan Surface")?;
        let caps = surface.get_capabilities(&adapter);
        config.format = [TextureFormat::Rgba8Unorm, TextureFormat::Bgra8Unorm]
            .into_iter()
            .find(|f| caps.formats.contains(f))
            .context("No encoded-sRGB Surface")?;
        config.present_mode = wgpu::PresentMode::Fifo;
        log::info!(
            "Mobile size={size:?} scale={scale} gpu={} format={:?}",
            adapter.get_info().name,
            config.format
        );
        let descriptor = wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        };
        let (device, queue) = match gallery::android::request_device(&adapter, &descriptor) {
            Ok(pair) => pair,
            Err(error) => {
                log::error!("Hardware video unavailable: {error:#}");
                pollster::block_on(adapter.request_device(&descriptor))?
            }
        };
        surface.configure(&device, &config);
        let sampler = Arc::new(Sampler::new(&device, &queue).with_segment_sync());
        let canvas = gpu::Gpu::new(
            device,
            queue,
            gpu::Target {
                size,
                format: config.format,
                color_space: PredefinedColorSpace::Srgb,
            },
        )?;
        let root = app
            .external_data_path()
            .context("No app-specific storage")?;
        fs::create_dir_all(&root)?;
        let launch = launch(app).unwrap_or_default();
        let (tx, events) = mpsc::channel();
        let proxy = Notifier {
            tx,
            wake,
            sampler: Arc::downgrade(&sampler),
            gate: Arc::default(),
            covers: Arc::default(),
            local: true,
            slot: 0,
            folder: launch.folder,
        };
        let display = Display {
            video: Cell::default(),
            captions: Cell::default(),
            opening: Cell::default(),
            extent: size,
            target: None,
            dirty: Cell::new(true),
            scale,
            camera: Cell::default(),
            #[cfg(feature = "scroll-test")]
            changed: Cell::default(),
        };
        let viewer = Viewer::new(
            root,
            Some(grid::Options::touch(default_columns)),
            proxy,
            size,
            || (display, canvas),
        );
        Ok(Self {
            viewer,
            sampler,
            events,
            surface: Some(surface),
            config,
            instance,
            window,
            touch: Default::default(),
            active: true,
            index: launch.index,
            default_columns,
        })
    }

    fn pause(&mut self) -> Result<()> {
        self.active = false;
        self.touch.cancel(&mut self.viewer);
        if let Some((video, _)) = self.viewer.host.video.get_mut() {
            video.suspend()?;
        }
        Ok(())
    }

    fn resize(&mut self, replace: bool) -> Result<()> {
        let size: [u32; 2] = self.window.inner_size().into();
        if size.contains(&0) {
            return Ok(());
        }
        let v = &mut self.viewer;
        self.touch.cancel(v);
        if let Some((video, _)) = v.host.video.get_mut() {
            video.detach_surface()?;
        }
        if replace {
            self.surface = None;
            self.surface = Some(self.instance.create_surface(self.window.clone())?);
        }
        [self.config.width, self.config.height] = size;
        if let Some(s) = &self.surface {
            s.configure(&v.gpu.device, &self.config);
        }
        v.host.extent = size;
        v.host.scale = self.window.scale_factor() as f32;
        v.input(Input::Resize(size));
        let n = columns(size, v.host.scale);
        if n != self.default_columns {
            v.grid.as_mut().unwrap().columns(n, &v.host);
            self.default_columns = n;
        }
        v.host.request_redraw();
        log::info!("Mobile size={size:?} scale={}", v.host.scale);
        Ok(())
    }

    fn render(&mut self) -> Result<()> {
        use wgpu::CurrentSurfaceTexture::*;
        let Some(surface) = &self.surface else {
            return Ok(());
        };
        #[cfg(feature = "scroll-test")]
        let start = Instant::now();
        let frame = match surface.get_current_texture() {
            Success(frame) | Suboptimal(frame) => frame,
            Lost => return self.resize(true),
            Outdated => return self.resize(false),
            Occluded | Timeout => {
                self.viewer.host.request_redraw();
                return Ok(());
            }
            Validation => anyhow::bail!("Surface validation failure"),
        };
        #[cfg(feature = "scroll-test")]
        let acquire = start.elapsed().as_micros();
        let v = &mut self.viewer;
        v.host.dirty.set(false);
        if let Some((video, _)) = v.host.video.get_mut() {
            // The single host queue owns this frame from acquisition through presentation.
            let mut failure = None;
            let camera = v.host.camera.get();
            let drawn = unsafe {
                video.draw_surface_view(&frame.texture, &v.gpu.queue, camera.vr, camera.flat)
            }
            .unwrap_or_else(|error| {
                log::error!("Video draw: {error:#}");
                failure = Some(decoder_message(&error));
                None
            });
            if let Some(aspect) = drawn {
                v.host.camera.set(camera.fitted(v.host.extent, aspect));
                if let Some(pts) = video.presented_us()
                    && let Some(captions) = v.host.captions.get_mut()
                    && captions.composite(
                        &v.gpu.device,
                        &v.gpu.queue,
                        &frame.texture,
                        pts,
                        video.generation(),
                    ) == Some(true)
                {
                    log::info!("Caption pts_us={pts}");
                }
                if let Some((start, count)) = v.host.opening.take() {
                    log::info!(
                        "SMB media first_draw bytes={} elapsed_us={}",
                        count.load(Ordering::Relaxed),
                        start.elapsed().as_micros()
                    );
                }
            } else {
                let target = frame.texture.create_view(&Default::default());
                let mut encoder = v.gpu.device.create_command_encoder(&Default::default());
                drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(gpu::attachment(&target))],
                    ..Default::default()
                }));
                v.gpu.queue.submit([encoder.finish()]);
            }
            let state = video.state();
            v.gpu.queue.present(frame);
            #[cfg(feature = "scroll-test")]
            if let Some(pts) = video.presented_us() {
                let [zoom, x, y] = camera.flat;
                let [yaw, pitch, fov] = camera.vr.unwrap_or_default();
                let latency = v
                    .host
                    .changed
                    .take()
                    .map_or(-1, |at| at.elapsed().as_micros() as i64);
                log::info!(
                    "M33 present pts={pts} state={state:?} zoom={zoom} x={x} y={y} yaw={yaw} pitch={pitch} fov={fov} gen={} input_us={latency}",
                    video.generation()
                );
            }
            if matches!(
                state,
                gallery::State::Ended | gallery::State::Stopped | gallery::State::Failed(_)
            ) {
                log::info!("Video terminal {state:?}");
                self.touch.cancel(v);
                v.host.video.take();
                v.host.captions.take();
                v.event(Event::Video(state));
                if let Some(message) = failure
                    && !v.browsing()
                    && !v.playing()
                {
                    v.video_error(message);
                }
            }
        } else {
            v.gpu.prune();
            v.host.target = Some(frame.texture.create_view(&Default::default()));
            v.input(Input::Redraw);
            v.host.target = None;
            v.gpu.queue.present(frame);
            #[cfg(feature = "scroll-test")]
            if v.browsing() {
                log::info!(
                    "M30 frame page={} render_us={} acquire_us={acquire}",
                    v.grid.as_ref().unwrap().page(),
                    start.elapsed().as_micros()
                );
            }
            if let Some(point) = v
                .grid
                .as_mut()
                .unwrap()
                .launch_video(&mut self.index, &v.host)
            {
                touch::tap(v, point, false);
            }
        }
        Ok(())
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.viewer.input(Input::Close);
        self.viewer.host.video.take();
        self.viewer.grid.as_ref().unwrap().shutdown();
        self.sampler.close();
    }
}

impl ApplicationHandler for Look {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        immersive::apply(&self.app);
        let result = if let Some(s) = &mut self.screen {
            s.active = true;
            s.refresh_storage(&self.app);
            s.resize(true)
        } else {
            Screen::new(events, &self.app, self.wake.clone()).map(|s| self.screen = Some(s))
        };
        if let Err(e) = result {
            log::error!("Vulkan initialization: {e:#}");
            events.exit();
        }
    }

    fn suspended(&mut self, _: &ActiveEventLoop) {
        if let Some(s) = &mut self.screen {
            if let Err(e) = s.pause() {
                log::error!("Suspend: {e:#}");
                s.viewer.host.video.take();
            }
            s.surface = None;
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(s) = &mut self.screen else {
            return;
        };
        let result = match event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => {
                events.exit();
                return;
            }
            WindowEvent::Focused(false) => s.pause(),
            WindowEvent::Focused(true) => {
                immersive::apply(&self.app);
                s.active = true;
                s.refresh_storage(&self.app);
                s.viewer.host.request_redraw();
                return;
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
                if s.surface.is_some() =>
            {
                let size: [u32; 2] = s.window.inner_size().into();
                if size == s.viewer.host.extent
                    && s.viewer.host.scale == s.window.scale_factor() as f32
                {
                    return;
                }
                immersive::apply(&self.app);
                s.resize(false)
            }
            WindowEvent::RedrawRequested if s.active => s.render(),
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed
                    && !event.repeat
                    && matches!(
                        event.logical_key,
                        Key::Named(NamedKey::BrowserBack | NamedKey::Escape)
                    ) =>
            {
                s.touch.cancel(&mut s.viewer);
                #[cfg(feature = "scroll-test")]
                log::info!("M30 back");
                s.viewer.touch_back();
                return;
            }
            WindowEvent::Touch(t) if s.active => {
                s.touch.handle(t, &mut s.viewer, &self.app);
                #[cfg(feature = "scroll-test")]
                if t.phase != winit::event::TouchPhase::Moved {
                    log::info!(
                        "M30 touch={:?} page={} y={}",
                        t.phase,
                        s.viewer.grid.as_ref().unwrap().page(),
                        t.location.y
                    );
                }
                return;
            }
            _ => return,
        };
        if let Err(e) = result {
            log::error!("Mobile Surface: {e:#}");
            events.exit();
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        events.set_control_flow(ControlFlow::Wait);
        let Some(s) = &mut self.screen else {
            return;
        };
        if !s.active || s.surface.is_none() {
            return;
        }
        s.sampler.submit();
        let v = &mut s.viewer;
        let generation = v.grid.as_ref().unwrap().generation();
        for event in s.events.try_iter() {
            v.event(event);
        }
        if v.grid.as_ref().unwrap().generation() != generation {
            s.touch.cancel(v);
        }
        let now = Instant::now();
        let hold = s.touch.tick(now, v);
        let tick = v.tick(now);
        let sample = v
            .grid
            .as_ref()
            .unwrap()
            .sampling()
            .then_some(now + Duration::from_millis(12));
        if let Some(at) = [tick, hold, sample].into_iter().flatten().min() {
            events.set_control_flow(ControlFlow::WaitUntil(at));
        }
        let advancing = v
            .host
            .video
            .get_mut()
            .as_ref()
            .is_some_and(|(video, _)| video.needs_surface_frame());
        if v.host.dirty.get() || advancing || s.touch.animating() {
            s.window.request_redraw();
        }
    }
}
