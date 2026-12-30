use super::*;
use gallery::{Player, State};
use winit::{
    application::ApplicationHandler,
    event::{MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{KeyCode::*, ModifiersState, PhysicalKey},
    window::{Fullscreen, Window, WindowId},
};
pub fn run(path: PathBuf, full: bool, options: Option<grid::Options>) -> Result<()> {
    let device = std::thread::spawn(gpu::Context::new);
    let el = EventLoop::<Event>::with_user_event().build()?;
    let proxy = el.create_proxy();
    let mut app = App {
        device: Some(device),
        proxy,
        path,
        full,
        options,
        state: None,
    };
    el.run_app(&mut app)?;
    #[cfg(feature = "bench")]
    if let Some(s) = &app.state {
        s.gpu.timing.report(&s.gpu.device, &s.gpu.queue);
    }
    Ok(())
}
struct App {
    device: Option<std::thread::JoinHandle<gpu::Context>>,
    proxy: EventLoopProxy<Event>,
    path: PathBuf,
    full: bool,
    options: Option<grid::Options>,
    state: Option<StateView>,
}
#[derive(Clone, Copy)]
pub(super) enum Zoom {
    Step(f32),
    Default,
}

struct StateView {
    grid: Option<grid::Grid>,
    start: Option<gallery::Start>,
    restore_window: bool,
    is_video: bool,
    window: Arc<Window>,
    gpu: gpu::Gpu,
    view: View,
    scene: Scene,
    model: Option<model::Renderer>,
    kind: Kind,
    proxy: EventLoopProxy<Event>,
    path: PathBuf,
    files: Vec<PathBuf>,
    job: Option<Arc<Job>>,
    id: u64,
    player: Option<Player>,
    pending: Option<Duration>,
    paused: bool,
    closing: bool,
    mods: ModifiersState,
    mouse: (f32, f32),
    drag: Option<MouseButton>,
    next: Option<Instant>,
    depth: u8,
    direction: i32,
    prefetched: bool,
}
impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        let mut attrs = Window::default_attributes()
            .with_decorations(false)
            .with_title("Look");
        if let Some(m) = el.primary_monitor() {
            let size = m.size();
            let mut pos = m.position();
            pos.x += (size.width / 12) as i32;
            pos.y += (size.height / 12) as i32;
            attrs = attrs
                .with_inner_size(winit::dpi::PhysicalSize::new(
                    size.width * 5 / 6,
                    size.height * 5 / 6,
                ))
                .with_position(pos);
        }
        if self.full {
            attrs = attrs.with_fullscreen(Some(Fullscreen::Borderless(None)))
        }
        trace!("window_begin");
        let window = Arc::new(el.create_window(attrs).unwrap());
        trace!("window scale={}", window.scale_factor());
        let sz = window.inner_size();
        let view = View::new(sz.width.max(1), sz.height.max(1));
        // Start IO and decoding while DX12 enumerates adapters.
        let grid = self.options.map(|o| {
            grid::Grid::new(
                self.path.clone(),
                o,
                self.proxy.clone(),
                [view.w as _, view.h as _],
            )
        });
        let job = (grid.is_none() && !video(&self.path)).then(|| {
            trace!("open id=1 ext={}", ext(&self.path));
            Job::start(1, self.proxy.clone(), self.path.clone(), None, view)
        });
        let gpu = self
            .device
            .take()
            .unwrap()
            .join()
            .unwrap()
            .attach(window.clone());
        trace!("device");
        let mut s = StateView {
            grid,
            start: None,
            restore_window: false,
            is_video: false,
            window,
            gpu,
            view,
            scene: Scene::default(),
            model: None,
            kind: Kind::Document,
            proxy: self.proxy.clone(),
            path: self.path.clone(),
            files: vec![],
            id: u64::from(job.is_some()),
            job,
            player: None,
            pending: None,
            paused: false,
            closing: false,
            mods: Default::default(),
            mouse: if self.options.is_some() {
                (f32::NAN, f32::NAN)
            } else {
                (0., 0.)
            },
            drag: None,
            next: None,
            depth: 0,
            direction: 1,
            prefetched: false,
        };
        if s.grid.is_none() {
            s.list()
        }
        if s.grid.is_none() && s.job.is_none() {
            s.switch(self.path.clone())
        } else {
            s.gpu.resize(view.w as _, view.h as _)
        }
        self.state = Some(s);
    }
    fn user_event(&mut self, el: &ActiveEventLoop, event: Event) {
        let Some(s) = self.state.as_mut() else { return };
        match event {
            Event::DetectedVideo(id) => {
                if id == s.id && s.job.is_some() {
                    s.is_video = true;
                    s.begin(Duration::ZERO, None);
                }
            }
            Event::Grid(m) => {
                if let Some(grid) = &mut s.grid {
                    grid.message(*m, &s.window)
                }
            }
            Event::Video(state) => {
                trace!("video id={} state={state:?}", s.id);
                s.player = None;
                if s.closing {
                    el.exit();
                    return;
                }
                if state != State::Ended {
                    s.gpu.recover_surface(s.window.clone());
                }
                if s.grid.as_ref().is_some_and(|g| g.returning) {
                    s.restore()
                } else if let Some(at) = s.pending.take() {
                    s.begin(at, None)
                } else if matches!(state, State::Failed(_)) {
                    if matches!(ext(&s.path).as_str(), "ts" | "mts") {
                        // TypeScript shares its extensions with MPEG transport streams.
                        s.kind = Kind::Document;
                        s.job = Some(Job::start(
                            s.id,
                            s.proxy.clone(),
                            s.path.clone(),
                            None,
                            s.view,
                        ));
                    } else {
                        s.error()
                    }
                }
            }
            Event::Neighbors(root, files) => {
                if s.path.parent() == Some(&root) {
                    s.files = files;
                    s.prefetch()
                }
            }
            Event::Member(id, path, bytes) => {
                if id == s.id && s.depth < 4 {
                    s.depth += 1;
                    s.begin(Duration::ZERO, Some((path, bytes)));
                }
            }
            Event::Ready => {
                let Some(o) = s.job.as_ref().and_then(|j| j.out.lock().unwrap().take()) else {
                    return;
                };
                match o {
                    Output::Scene(k, scene) => {
                        if scene.blocks.as_ref().is_some_and(|b| b.zoom != s.view.z) {
                            return;
                        }
                        s.kind = k;
                        s.next = scene
                            .delay
                            .map(|d| s.next.unwrap_or_else(|| Instant::now() + d));
                        let y = s.view.y;
                        if let (Some(old), Some(new)) = (&s.scene.layout, &scene.layout) {
                            s.view.y = new.relocate(old, s.view);
                        } else if let (Some(old), Some(new)) = (&s.scene.blocks, &scene.blocks) {
                            s.view.y = new.relocate(old, y);
                        }
                        let mut relocated = (y - s.view.y).abs() > 0.01;
                        s.scene = scene;
                        s.prefetch();
                        if s.scrollable() && s.scene.height > 0. && s.view.y > s.bottom() {
                            s.view.y = s.bottom();
                            relocated = true;
                        }
                        if relocated {
                            s.update();
                        }
                    }
                    Output::Model(m) => {
                        s.kind = Kind::Model;
                        s.model = Some(model::Renderer::new(&s.gpu, m));
                    }
                }
                s.window.request_redraw();
            }
        }
    }
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let Some(s) = self.state.as_mut() else { return };
        let now = Instant::now();
        if s.next.is_some_and(|t| t <= now) {
            s.next = None;
            s.view.tick += 1;
            s.update()
        }
        let next = s
            .player
            .as_ref()
            .and_then(|p| p.repeat(now))
            .or(s.next)
            .or_else(|| s.grid.as_mut()?.tick(now, &s.window));
        el.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil))
    }
    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(s) = self.state.as_mut() else { return };
        if s.closing {
            return;
        }
        match event {
            WindowEvent::CloseRequested => s.close(el),
            WindowEvent::DroppedFile(p) if s.grid.is_none() => {
                s.switch(p);
                s.list()
            }
            WindowEvent::Resized(sz) if sz.width > 0 && sz.height > 0 => {
                trace!(
                    "resize w={} h={} prev={}x{}",
                    sz.width, sz.height, s.view.w, s.view.h
                );
                // Creation and DPI transitions queue multiple obsolete sizes.
                if s.window.inner_size() != sz {
                    return;
                }
                if (sz.width, sz.height) == (s.view.w as u32, s.view.h as u32) {
                    return;
                }
                if let Some(p) = &s.player {
                    if s.pending.is_none() {
                        s.pending = Some(p.position().unwrap_or_default());
                        s.paused = p.state() == State::Paused;
                        p.stop()
                    }
                } else {
                    s.gpu.resize(sz.width, sz.height);
                    let old = s.view;
                    s.view.w = sz.width as _;
                    s.view.h = sz.height as _;
                    s.reflow(old);
                    if let Some(g) = &mut s.grid
                        && g.visible
                    {
                        g.resize([sz.width, sz.height])
                    }
                    s.update();
                    s.window.request_redraw()
                }
            }
            WindowEvent::Occluded(false) => s.window.request_redraw(),
            WindowEvent::RedrawRequested if s.player.is_none() && s.kind != Kind::Video => {
                if let Some(g) = &mut s.grid
                    && g.visible
                {
                    g.draw(&mut s.gpu, &s.window);
                    return;
                }
                if let Some(m) = &s.model
                    && m.animated()
                {
                    let hz = s
                        .window
                        .current_monitor()
                        .and_then(|m| m.refresh_rate_millihertz())
                        .unwrap_or(60000)
                        .max(1000);
                    s.next = Some(Instant::now() + Duration::from_secs_f64(1000. / hz as f64))
                }
                trace!(
                    "draw id={} kind={:?} labels={} quads={} photos={} page={} y={}",
                    s.id,
                    s.kind,
                    s.scene.labels.len(),
                    s.scene.quads.len(),
                    s.scene.quads.iter().filter(|q| q.1.is_some()).count(),
                    s.view.page,
                    s.view.y
                );
                s.gpu.draw(&s.window, &s.scene, s.model.as_mut(), s.view);
            }
            WindowEvent::ModifiersChanged(m) => s.mods = m.state(),
            WindowEvent::Focused(false) => {
                s.drag = None;
                if let Some(g) = &mut s.grid
                    && g.visible
                {
                    g.turn(0, &s.window)
                }
                s.mods = Default::default();
                if let Some(p) = &s.player {
                    p.hold(0, false);
                    p.drag(false)
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(k) = event.physical_key {
                    let down = event.state.is_pressed();
                    // Some input sources deliver the physical key before ModifiersChanged.
                    match k {
                        AltLeft | AltRight => s.mods.set(ModifiersState::ALT, down),
                        ControlLeft | ControlRight => s.mods.set(ModifiersState::CONTROL, down),
                        ShiftLeft | ShiftRight => s.mods.set(ModifiersState::SHIFT, down),
                        _ => {}
                    }
                    trace!(
                        "key={k:?} down={down} alt={} ctrl={}",
                        s.mods.alt_key(),
                        s.mods.control_key()
                    );
                    let dir = if k == ArrowLeft || k == PageUp || k == ArrowUp {
                        -1
                    } else {
                        1
                    };
                    if !down {
                        if matches!(k, ArrowLeft | ArrowRight)
                            && let Some(p) = &s.player
                        {
                            p.hold(dir, false)
                        }
                        return;
                    }
                    if let Some(g) = &mut s.grid
                        && g.visible
                    {
                        if g.tree_open() {
                            g.tree_key(k, &s.window);
                            return;
                        }
                        if k == KeyA && s.mods.control_key() && !event.repeat {
                            g.select_all(&s.window);
                            return;
                        }
                        if k == Escape && !event.repeat && g.clear_selection(&s.window) {
                            return;
                        }
                    }
                    if s.mods.control_key() {
                        let zoom = match k {
                            Equal | NumpadAdd => Some(Zoom::Step(1.)),
                            Minus | NumpadSubtract => Some(Zoom::Step(-1.)),
                            Digit0 | Numpad0 => Some(Zoom::Default),
                            _ => None,
                        };
                        if let Some(action) = zoom {
                            s.zoom(action, None);
                            return;
                        }
                    }
                    match k {
                        Escape | KeyQ => {
                            if !event.repeat {
                                s.back(el)
                            }
                        }
                        ArrowLeft | ArrowRight | ArrowUp | ArrowDown | PageUp | PageDown
                            if s.browsing() =>
                        {
                            s.grid.as_mut().unwrap().turn(dir, &s.window)
                        }
                        #[cfg(feature = "bench")]
                        F8 if s.browsing() && !event.repeat => {
                            let grid = s.grid.as_mut().unwrap();
                            if grid.drive.take().is_none() {
                                grid.drive = Some(Instant::now())
                            } else {
                                grid.turn(0, &s.window)
                            }
                        }
                        _ if s.browsing() && k != KeyF => {}
                        KeyF if !event.repeat => s.window.set_fullscreen(
                            s.window
                                .fullscreen()
                                .is_none()
                                .then_some(Fullscreen::Borderless(None)),
                        ),
                        ArrowLeft | ArrowRight if s.mods.alt_key() => {
                            if let Some(i) = s.files.iter().position(|f| f == &s.path) {
                                s.direction = dir;
                                let n = (i as i32 + dir).rem_euclid(s.files.len() as i32);
                                s.switch(s.files[n as usize].clone())
                            }
                        }
                        KeyR => {
                            if let Some(p) = &s.player {
                                p.set_view(0., 0., 1.465)
                            } else {
                                s.reset();
                                s.update()
                            }
                        }
                        Space if !event.repeat => {
                            if let Some(p) = &s.player {
                                p.set_paused(p.state() != State::Paused)
                            } else if s.kind == Kind::Video {
                                s.begin(Duration::ZERO, None)
                            } else if let Some(j) = &s.job {
                                j.audio.toggle();
                                j.signal()
                            }
                        }
                        ArrowLeft | ArrowRight if s.kind == Kind::Video => {
                            if !event.repeat
                                && let Some(p) = &s.player
                            {
                                p.hold(dir, true)
                            }
                        }
                        ArrowLeft | ArrowRight if s.kind == Kind::Audio => {
                            if let Some(j) = &s.job {
                                j.audio.seek(dir);
                                j.signal()
                            }
                        }
                        KeyW | KeyH if s.scene.layout.is_some() => {
                            let old = s.view;
                            s.view.width_fit = k == KeyW;
                            s.view.z = 1.;
                            s.view.x = 0.;
                            s.reflow(old);
                            s.update()
                        }
                        Digit1 | Numpad1 if s.kind == Kind::Picture => {
                            s.reset();
                            s.view.actual = true;
                            s.update()
                        }
                        Backspace if s.depth > 0 => s.switch(s.path.clone()),
                        Enter if s.kind == Kind::Archive && s.depth < 4 => {
                            if let Some(j) = &s.job {
                                *j.open.lock().unwrap() = Some(s.view.selected);
                                j.signal()
                            }
                        }
                        ArrowUp | ArrowDown if s.kind == Kind::Archive => {
                            s.view.selected = s
                                .view
                                .selected
                                .saturating_add_signed(dir as isize)
                                .min(s.scene.rows.saturating_sub(1));
                            let h = 26. * s.view.z as f64;
                            let y = h * s.view.selected as f64;
                            s.view.y = s.view.y.min(y).max(y + h - s.view.h as f64);
                            s.update()
                        }
                        ArrowLeft | ArrowRight | PageUp | PageDown if s.kind == Kind::Slides => {
                            s.page(dir)
                        }
                        PageUp | PageDown if s.kind == Kind::Table && s.mods.control_key() => {
                            s.page(dir)
                        }
                        Tab if s.kind == Kind::Table => {
                            s.page(if s.mods.shift_key() { -1 } else { 1 })
                        }
                        PageUp | PageDown if s.scrollable() => {
                            let step = if s.scene.layout.is_some()
                                && !s.view.width_fit
                                && s.view.z == 1.
                            {
                                s.view.h + 12.
                            } else {
                                s.view.h * 0.9
                            };
                            s.scroll(0., dir as f32 * step)
                        }
                        ArrowLeft | ArrowRight if s.scrollable() => s.scroll(dir as f32 * 90., 0.),
                        ArrowUp | ArrowDown if s.scrollable() => s.scroll(0., dir as f32 * 32.),
                        Home | End if s.scrollable() => {
                            s.view.y = if k == Home { 0. } else { s.bottom() };
                            s.update()
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::CursorLeft { .. } if s.browsing() => {
                s.grid.as_mut().unwrap().leave();
                s.mouse = (f32::NAN, f32::NAN);
            }
            WindowEvent::MouseInput { button, state, .. } => {
                if let Some(g) = &mut s.grid
                    && g.visible
                {
                    if !s.mouse.0.is_finite()
                        && let Ok(origin) = s.window.inner_position()
                    {
                        unsafe extern "system" {
                            fn GetCursorPos(point: *mut [i32; 2]) -> i32;
                        }
                        let mut pos = [0; 2];
                        if unsafe { GetCursorPos(&mut pos) } != 0 {
                            s.mouse = ((pos[0] - origin.x) as f32, (pos[1] - origin.y) as f32)
                        }
                    }
                    if button == MouseButton::Right || g.tree_open() {
                        if state.is_pressed() {
                            match button {
                                MouseButton::Right => g.toggle_tree(&s.window),
                                MouseButton::Left => g.tree_click(s.mouse, &s.window),
                                _ => {}
                            }
                        }
                        return;
                    }
                    if button == MouseButton::Left
                        && let Some(open) = g.click(s.mouse, state.is_pressed(), s.mods, &s.window)
                    {
                        s.restore_window = s.window.fullscreen().is_none();
                        if s.restore_window {
                            s.window.set_fullscreen(Some(Fullscreen::Borderless(None)))
                        }
                        s.is_video = open.start.is_some();
                        s.start = open.start;
                        if open.failed {
                            s.path = open.path;
                            s.id += 1;
                            s.kind = Kind::Document;
                            s.scene = grid::unavailable(&s.path, s.view);
                            s.window.request_redraw()
                        } else {
                            s.switch(open.path)
                        }
                    }
                    return;
                }
                s.drag = state.is_pressed().then_some(button);
                if let Some(p) = &s.player {
                    p.drag(s.drag.is_some())
                }
                if s.kind == Kind::Archive && state.is_pressed() {
                    s.view.selected = (((s.view.y + s.mouse.1 as f64) / (26. * s.view.z as f64))
                        as usize)
                        .min(s.scene.rows.saturating_sub(1));
                    s.update()
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let pos = (position.x as f32, position.y as f32);
                let dx = pos.0 - s.mouse.0;
                let dy = pos.1 - s.mouse.1;
                s.mouse = pos;
                if let Some(g) = &mut s.grid
                    && g.visible
                {
                    g.motion(pos, &s.window);
                    return;
                }
                if let Some(button) = s.drag {
                    if let Some(p) = &s.player {
                        let k = s.window.scale_factor() as f32;
                        p.motion(dx / k, dy / k, 0.)
                    } else if s.kind == Kind::Model && button == MouseButton::Left {
                        s.view.angles[0] += dx * 0.008;
                        s.view.angles[1] = (s.view.angles[1] + dy * 0.008).clamp(-1.55, 1.55);
                        s.update()
                    } else {
                        s.scroll(-dx, -dy)
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (x, y) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (x, y),
                    MouseScrollDelta::PixelDelta(p) => (p.x as f32 / 60., p.y as f32 / 60.),
                };
                if let Some(g) = &mut s.grid
                    && g.visible
                    && g.tree_open()
                {
                    g.tree_scroll(y, &s.window)
                } else if s.mods.control_key() {
                    s.zoom(Zoom::Step(y), Some(s.mouse))
                } else if let Some(g) = &mut s.grid
                    && g.visible
                {
                    if y != 0. {
                        g.turn(-y.signum() as i32, &s.window)
                    }
                } else if s.player.is_some()
                    || matches!(s.kind, Kind::Picture | Kind::Model | Kind::Audio)
                {
                    s.zoom(Zoom::Step(y), Some(s.mouse))
                } else if s.kind == Kind::Slides {
                    s.page(-y.signum() as i32)
                } else if s.mods.shift_key() {
                    s.scroll(-y * 70., 0.)
                } else {
                    s.scroll(-x * 70., -y * 70.)
                }
            }
            _ => {}
        }
    }
}
impl StateView {
    fn prefetch(&mut self) {
        if self.prefetched
            || self.kind != Kind::Picture
            || self.depth != 0
            || self.files.len() < 2
            || self.scene.delay.is_some()
        {
            return;
        }
        if let Some(i) = self.files.iter().position(|f| f == &self.path)
            && let Some(j) = &self.job
        {
            let n = (i as i32 + self.direction).rem_euclid(self.files.len() as i32);
            picture::prefetch(&self.files[n as usize], j);
            self.prefetched = true;
        }
    }
    fn list(&mut self) {
        self.files.clear();
        let Some(root) = self.path.parent().map(Path::to_owned) else {
            return;
        };
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            if let Ok(entries) = fs::read_dir(&root) {
                let mut files: Vec<_> = entries
                    .flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                    .map(|e| e.path())
                    .collect();
                files.sort_by_cached_key(|p| p.to_string_lossy().to_lowercase());
                let _ = proxy.send_event(Event::Neighbors(root, files));
            }
        });
    }
    fn page(&mut self, d: i32) {
        let i = self
            .view
            .page
            .saturating_add_signed(d as isize)
            .min(self.scene.pages.saturating_sub(1));
        self.reset();
        self.view.page = i;
        self.update()
    }
    fn zoom(&mut self, action: Zoom, pointer: Option<(f32, f32)>) {
        if let Some(grid) = &mut self.grid
            && grid.visible
        {
            grid.zoom(action, &self.window);
            return;
        }
        if let Some(player) = &self.player {
            match action {
                Zoom::Step(y) => player.motion(0., 0., y),
                Zoom::Default => player.reset_fov(),
            }
            return;
        }
        if self.kind == Kind::Video {
            return;
        }
        let old = self.view;
        let reading = self.scrollable();
        let v = &mut self.view;
        match action {
            Zoom::Step(y) => {
                v.z = (old.z * 1.14f32.powf(y))
                    .clamp(0.25, if self.kind == Kind::Picture { 128. } else { 6. });
                if v.z == old.z {
                    return;
                }
            }
            Zoom::Default => {
                v.z = 1.;
                v.actual = false;
                v.width_fit = false;
                if !reading {
                    v.x = 0.;
                    v.y = 0.;
                    self.update();
                    return;
                }
            }
        }
        let k = v.z / old.z;
        let (dx, dy) = pointer
            .filter(|(x, y)| x.is_finite() && y.is_finite())
            .map_or((0., 0.), |(x, y)| {
                let left = matches!(self.kind, Kind::Table | Kind::Archive);
                (
                    x - if left { 0. } else { v.w / 2. },
                    y - if reading { 0. } else { v.h / 2. },
                )
            });
        v.x = old.x * k + dx * (k - 1.);
        if self.scene.layout.is_some() {
            if old.width_fit == v.width_fit && old.z == v.z {
                return;
            }
            if old.width_fit != v.width_fit {
                v.x = 0.;
            }
            self.reflow(old);
            self.view.y = (self.view.y + (dy * (k - 1.)) as f64).clamp(0., self.bottom());
        } else {
            v.y = old.y * (v.z as f64 / old.z as f64) + (dy * (k - 1.)) as f64;
            if reading {
                v.y = v.y.max(0.);
            }
        }
        self.update()
    }
    fn reset(&mut self) {
        let v = self.view;
        self.view = View::new(v.w as _, v.h as _);
        self.view.page = v.page;
    }
    fn reflow(&mut self, old: View) {
        if let Some(layout) = &self.scene.layout {
            layout.reflow(old, &mut self.view);
            self.scene.height = layout.height(self.view);
        }
    }
    fn scrollable(&self) -> bool {
        matches!(self.kind, Kind::Document | Kind::Table | Kind::Archive)
    }
    fn bottom(&self) -> f64 {
        (self.scene.height - self.view.h as f64).max(0.)
    }
    fn scroll(&mut self, x: f32, y: f32) {
        self.view.x += x;
        if self.scrollable() && self.kind != Kind::Document {
            self.view.x = self.view.x.max(0.);
        }
        self.view.y += y as f64;
        if self.scrollable() {
            self.view.y = self.view.y.clamp(0., self.bottom())
        }
        self.update()
    }
    fn update(&mut self) {
        #[cfg(feature = "bench")]
        {
            self.view.input = Some(Instant::now());
        }
        trace!("update id={} tick={}", self.id, self.view.tick);
        if let Some(j) = &self.job {
            *j.view.lock().unwrap() = self.view;
            j.signal()
        }
        if self.model.is_some() {
            self.window.request_redraw()
        }
    }
    fn browsing(&self) -> bool {
        self.grid.as_ref().is_some_and(|g| g.visible)
    }
    fn back(&mut self, el: &ActiveEventLoop) {
        let Some(g) = &mut self.grid else {
            return self.close(el);
        };
        if g.visible {
            if !g.back(&self.window) {
                self.close(el)
            }
        } else if let Some(p) = &self.player {
            g.returning = true;
            self.pending = None;
            p.stop()
        } else {
            self.restore()
        }
    }
    fn restore(&mut self) {
        trace!("restore");
        if let Some(j) = self.job.take() {
            j.cancel()
        }
        self.id += 1;
        self.depth = 0;
        self.next = None;
        self.pending = None;
        self.drag = None;
        self.model = None;
        self.scene = Scene::default();
        self.kind = Kind::Document;
        self.gpu.clear();
        if self.restore_window {
            self.window.set_fullscreen(None);
            self.restore_window = false
        }
        let sz = self.window.inner_size();
        let size = [sz.width.max(1), sz.height.max(1)];
        self.view = View::new(size[0], size[1]);
        self.gpu.resize(size[0], size[1]);
        let g = self.grid.as_mut().unwrap();
        g.resize(size);
        g.resume(&self.window);
    }
    fn close(&mut self, el: &ActiveEventLoop) {
        self.closing = true;
        if let Some(j) = &self.job {
            j.cancel()
        }
        if let Some(p) = &self.player {
            p.stop()
        } else {
            el.exit()
        }
    }
    fn switch(&mut self, path: PathBuf) {
        trace!("switch");
        if self.grid.is_none() {
            self.is_video = false;
        }
        self.path = path;
        self.depth = 0;
        self.paused = false;
        if let Some(p) = &self.player {
            self.pending = Some(Duration::ZERO);
            p.stop()
        } else {
            self.begin(Duration::ZERO, None)
        }
    }
    fn error(&mut self) {
        trace!("error id={}", self.id);
        self.kind = Kind::Document;
        self.scene = Scene::error();
        self.window.request_redraw()
    }
    fn begin(&mut self, at: Duration, member: Option<(PathBuf, Vec<u8>)>) {
        if let Some(j) = self.job.take() {
            j.cancel()
        }
        self.id += 1;
        trace!("open id={} ext={}", self.id, ext(&self.path));
        self.prefetched = false;
        if member.is_some() || !picture::supported(&ext(&self.path)) {
            picture::clear()
        }
        self.model = None;
        self.scene = Scene::default();
        self.next = None;
        self.drag = None;
        self.gpu.clear();
        let sz = self.window.inner_size();
        self.view = View::new(sz.width.max(1), sz.height.max(1));
        self.gpu.resize(self.view.w as _, self.view.h as _);
        if member.is_none()
            && self
                .grid
                .as_ref()
                .map_or_else(|| self.is_video || video(&self.path), |_| self.is_video)
        {
            self.kind = Kind::Video;
            if self.grid.is_none() && self.id > 1 {
                // Erase the previous viewer before handing ownership to Gallery.
                self.gpu.draw(&self.window, &self.scene, None, self.view);
            }
            let proxy = self.proxy.clone();
            let g = &self.gpu;
            trace!("gallery");
            match Player::open(
                &self.path,
                self.start.take().unwrap_or(gallery::Start::At(at)),
                gallery::Projection::Auto,
                &g.device,
                &g.queue,
                g.surface.clone(),
                move |state| {
                    let _ = proxy.send_event(Event::Video(state));
                },
            ) {
                Ok(p) => {
                    if self.paused {
                        p.set_paused(true)
                    }
                    self.player = Some(p)
                }
                Err(_) => self.error(),
            }
        } else {
            self.kind = Kind::Document;
            let (path, data) =
                member.map_or_else(|| (self.path.clone(), None), |(p, b)| (p, Some(b)));
            self.job = Some(Job::start(
                self.id,
                self.proxy.clone(),
                path,
                data,
                self.view,
            ));
            self.window.request_redraw()
        }
    }
}
