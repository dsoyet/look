use super::*;
use wgpu::*;
use winit::window::Fullscreen;

// DX12 adapter enumeration ignores the HWND. Only attach the surface on
// the window thread once both the device and the physical size are ready.
pub(super) struct Context(Instance, Adapter, Device, Queue);
impl Context {
    pub fn new() -> Self {
        trace!("instance_begin");
        let instance = Instance::new(InstanceDescriptor {
            backends: Backends::DX12,
            ..InstanceDescriptor::new_without_display_handle()
        });
        trace!("instance_end");
        trace!("adapter_begin");
        let a = pollster::block_on(instance.request_adapter(&RequestAdapterOptions {
            power_preference: PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .unwrap();
        trace!("adapter={:?}", a.get_info().name);
        let (device, queue) = pollster::block_on(a.request_device(&DeviceDescriptor {
            #[cfg(feature = "bench")]
            required_features: a.features()
                & (Features::TIMESTAMP_QUERY | Features::TIMESTAMP_QUERY_INSIDE_ENCODERS),
            required_limits: Limits::default().using_resolution(a.limits()),
            ..Default::default()
        }))
        .unwrap();
        trace!("queue");
        Self(instance, a, device, queue)
    }
    pub fn attach(self, window: Arc<Window>) -> (Display, gpu::Gpu) {
        let Self(instance, a, device, queue) = self;
        let size = window.inner_size();
        trace!("surface_begin");
        let surface = Arc::new(instance.create_surface(window.clone()).unwrap());
        trace!("surface");
        let mut config = surface
            .get_default_config(&a, size.width.max(1), size.height.max(1))
            .unwrap();
        config.format = TextureFormat::Bgra8Unorm;
        config.desired_maximum_frame_latency = 1;
        let target = gpu::Target {
            size: [config.width, config.height],
            format: config.format,
            color_space: PredefinedColorSpace::Srgb,
        };
        (
            Display {
                window,
                instance,
                surface,
                config,
                configured: false,
            },
            gpu::Gpu::new(device, queue, target).unwrap(),
        )
    }
}

pub(super) struct Display {
    pub window: Arc<Window>,
    instance: Instance,
    surface: Arc<Surface<'static>>,
    config: SurfaceConfiguration,
    configured: bool,
}

impl Display {
    fn acquire(&mut self, gpu: &gpu::Gpu) -> Option<SurfaceTexture> {
        use CurrentSurfaceTexture::*;
        match self.surface.get_current_texture() {
            Success(frame) | Suboptimal(frame) => return Some(frame),
            Timeout => {}
            Occluded | Validation => return None,
            Outdated => self.surface.configure(&gpu.device, &self.config),
            Lost => self.recover(gpu),
        }
        self.window.request_redraw();
        None
    }
}
impl Ui for Display {
    fn request_redraw(&self) {
        self.window.request_redraw()
    }
    fn scale_factor(&self) -> f32 {
        self.window.scale_factor() as f32
    }
}
impl Host for Display {
    fn size(&self) -> [u32; 2] {
        let sz = self.window.inner_size();
        [sz.width.max(1), sz.height.max(1)]
    }
    fn fullscreen(&self) -> bool {
        self.window.fullscreen().is_some()
    }
    fn set_fullscreen(&self, full: bool) {
        self.window
            .set_fullscreen(full.then_some(Fullscreen::Borderless(None)))
    }
    fn frame_interval(&self) -> Duration {
        let hz = self
            .window
            .current_monitor()
            .and_then(|m| m.refresh_rate_millihertz())
            .unwrap_or(60000)
            .max(1000);
        Duration::from_secs_f64(1000. / hz as f64)
    }
    fn cursor(&self) -> Option<(f32, f32)> {
        let origin = self.window.inner_position().ok()?;
        unsafe extern "system" {
            fn GetCursorPos(point: *mut [i32; 2]) -> i32;
        }
        let mut pos = [0; 2];
        (unsafe { GetCursorPos(&mut pos) } != 0)
            .then(|| ((pos[0] - origin.x) as f32, (pos[1] - origin.y) as f32))
    }
    fn recover(&mut self, gpu: &gpu::Gpu) {
        // An interrupted session can drop an acquired frame without Present.
        // DXGI ResizeBuffers retains the exhausted latency semaphore. Replace
        // the swap chain only after Gallery has dropped its surface reference.
        debug_assert_eq!(Arc::strong_count(&self.surface), 1);
        self.surface = Arc::new(self.instance.create_surface(self.window.clone()).unwrap());
        self.configured = false;
        self.configure(gpu);
    }
    fn configure(&mut self, gpu: &gpu::Gpu) {
        let [w, h] = gpu.target().size;
        if self.configured && (self.config.width, self.config.height) == (w, h) {
            return;
        }
        self.configured = true;
        self.config.width = w;
        self.config.height = h;
        trace!("configure");
        self.surface.configure(&gpu.device, &self.config);
        trace!("configured");
    }

    fn draw(
        &mut self,
        gpu: &mut gpu::Gpu,
        scene: &Scene,
        model: Option<&mut model::Renderer>,
        view: View,
    ) {
        let Some(frame) = self.acquire(gpu) else {
            return;
        };
        trace!("acquire");
        let target = frame.texture.create_view(&Default::default());
        #[cfg(feature = "bench")]
        let input = if model.is_some() {
            view.input
        } else {
            scene.input
        };
        gpu.draw(&target, scene, model, view);
        gpu.queue.present(frame);
        trace!(
            "present input_us={}",
            input.map_or(0, |t| t.elapsed().as_micros())
        );
    }
    fn draw_grid(&mut self, gpu: &mut gpu::Gpu, grid: &mut grid::Grid) {
        grid.upload(gpu);
        let Some(frame) = self.acquire(gpu) else {
            return;
        };
        let view = frame.texture.create_view(&Default::default());
        grid.draw(gpu, &view, self);
        self.window.pre_present_notify();
        gpu.queue.present(frame);
        grid.presented(self);
    }
    fn play(
        &self,
        gpu: &gpu::Gpu,
        path: &Path,
        start: gallery::Start,
        proxy: Notifier,
    ) -> Result<gallery::Player, &'static str> {
        gallery::Player::open(
            path,
            start,
            gallery::Projection::Auto,
            &gpu.device,
            &gpu.queue,
            self.surface.clone(),
            move |state| proxy.send(Event::Video(state)),
        )
    }
}

#[test]
fn draws_into_external_texture_without_a_window() {
    let Context(_instance, _adapter, device, queue) = Context::new();
    let target = gpu::Target {
        size: [2, 1],
        format: TextureFormat::Rgba8Unorm,
        color_space: PredefinedColorSpace::Srgb,
    };
    let image = device.create_texture(&TextureDescriptor {
        label: None,
        size: Extent3d {
            width: 2,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: target.format,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let mut gpu = gpu::Gpu::new(device.clone(), queue.clone(), target).unwrap();
    let mut scene = Scene::default();
    scene.fill([1., 0., 1., 1.], 0x3781c5);
    gpu.draw(
        &image.create_view(&Default::default()),
        &scene,
        None,
        View::new(2, 1),
    );

    let pixels = device.create_buffer(&BufferDescriptor {
        label: None,
        size: 8,
        usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        image.as_image_copy(),
        TexelCopyBufferInfo {
            buffer: &pixels,
            layout: Default::default(),
        },
        image.size(),
    );
    queue.submit([enc.finish()]);
    let slice = pixels.slice(..);
    slice.map_async(MapMode::Read, |result| result.unwrap());
    device.poll(PollType::wait_indefinitely()).unwrap();
    let data = slice.get_mapped_range().unwrap();
    assert_eq!(&data[..4], &[17, 18, 23, 255]);
    assert_eq!(&data[4..], &[0x37, 0x81, 0xc5, 255]);
}
