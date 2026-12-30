use super::*;
#[cfg(any(test, all(target_os = "android", not(feature = "mobile"))))]
#[path = "../android/controls.rs"]
pub(crate) mod controls;
use Key::*;
use gallery::{Player, State};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    target_os = "android",
    allow(dead_code, reason = "Desktop input variants")
)]
pub enum Key {
    Alt,
    Control,
    Shift,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    PageUp,
    PageDown,
    Home,
    End,
    KeyA,
    Escape,
    Plus,
    Minus,
    Digit0,
    KeyQ,
    F8,
    KeyF,
    KeyR,
    Space,
    KeyW,
    KeyH,
    Digit1,
    Backspace,
    Enter,
    NumpadEnter,
    Tab,
}
#[derive(Clone, Copy, Default)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    target_os = "android",
    allow(dead_code, reason = "Desktop input variants")
)]
pub enum Button {
    Left,
    Right,
    Other,
}
#[cfg_attr(
    target_os = "android",
    allow(dead_code, reason = "Desktop input variants")
)]
pub enum Input {
    Close,
    Drop(PathBuf),
    Resize([u32; 2]),
    Exposed,
    Redraw,
    Blur,
    Leave,
    Modifiers(Modifiers),
    Key { key: Key, down: bool, repeat: bool },
    Button(Button, bool),
    Motion((f32, f32)),
    Wheel(f32, f32),
}

pub trait Ui {
    fn request_redraw(&self);
    fn scale_factor(&self) -> f32;
}
pub trait Host: Ui {
    fn size(&self) -> [u32; 2];
    fn fullscreen(&self) -> bool;
    fn set_fullscreen(&self, full: bool);
    fn frame_interval(&self) -> Duration;
    fn cursor(&self) -> Option<(f32, f32)>;
    fn configure(&mut self, gpu: &gpu::Gpu);
    fn recover(&mut self, gpu: &gpu::Gpu);
    fn draw(
        &mut self,
        gpu: &mut gpu::Gpu,
        scene: &Scene,
        model: Option<&mut model::Renderer>,
        view: View,
    );
    fn draw_grid(&mut self, gpu: &mut gpu::Gpu, grid: &mut grid::Grid);
    fn play(
        &self,
        gpu: &gpu::Gpu,
        path: &Path,
        start: gallery::Start,
        proxy: Notifier,
    ) -> Result<Player, &'static str>;
}
#[derive(Clone, Copy)]
pub(super) enum Zoom {
    Step(f32),
    Default,
}

pub struct Viewer<H> {
    pub(super) grid: Option<grid::Grid>,
    start: Option<gallery::Start>,
    restore_window: bool,
    is_video: bool,
    pub host: H,
    pub gpu: gpu::Gpu,
    view: View,
    scene: Scene,
    model: Option<model::Renderer>,
    kind: Kind,
    proxy: Notifier,
    path: PathBuf,
    files: Vec<PathBuf>,
    job: Option<Arc<Job>>,
    id: u64,
    player: Option<Player>,
    pending: Option<Duration>,
    paused: bool,
    closing: bool,
    mods: Modifiers,
    mouse: (f32, f32),
    drag: Option<Button>,
    next: Option<Instant>,
    depth: u8,
    direction: i32,
    prefetched: bool,
}
impl<H: Host> Viewer<H> {
    pub fn new(
        path: PathBuf,
        options: Option<grid::Options>,
        proxy: Notifier,
        [width, height]: [u32; 2],
        attach: impl FnOnce() -> (H, gpu::Gpu),
    ) -> Self {
        let view = View::new(width, height);
        // Start IO and decoding while DX12 enumerates adapters.
        let grid =
            options.map(|o| grid::Grid::new(path.clone(), o, proxy.clone(), [width, height]));
        let job = (grid.is_none() && !video(&path)).then(|| {
            trace!("open id=1 ext={}", ext(&path));
            Job::start(1, proxy.clone(), path.clone(), None, view)
        });
        let (host, gpu) = attach();
        trace!("device");
        let mut s = Self {
            grid,
            start: None,
            restore_window: false,
            is_video: false,
            host,
            gpu,
            view,
            scene: Scene::default(),
            model: None,
            kind: Kind::Document,
            proxy,
            path: path.clone(),
            files: vec![],
            id: u64::from(job.is_some()),
            job,
            player: None,
            pending: None,
            paused: false,
            closing: false,
            mods: Default::default(),
            mouse: if options.is_some() {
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
            s.switch(path)
        } else {
            s.resize([width, height])
        }
        s
    }
    fn resize(&mut self, size: [u32; 2]) {
        self.gpu.resize(size);
        self.host.configure(&self.gpu);
    }
    #[cfg(windows)]
    pub fn finished(&self) -> bool {
        self.closing && self.player.is_none()
    }
    pub fn event(&mut self, event: Event) {
        match event {
            Event::DetectedVideo(id) => {
                if id == self.id && self.job.is_some() {
                    self.is_video = true;
                    self.begin(Duration::ZERO, None);
                }
            }
            Event::Grid(m) => {
                if let Some(grid) = &mut self.grid {
                    grid.message(*m, &self.host)
                }
            }
            Event::Video(state) => {
                trace!("video id={} state={state:?}", self.id);
                self.player = None;
                if self.closing {
                    return;
                }
                #[cfg(target_os = "android")]
                if state == State::Ended {
                    self.restore();
                    return;
                }
                if state != State::Ended {
                    self.host.recover(&self.gpu);
                }
                if self.grid.as_ref().is_some_and(|g| g.returning) {
                    self.restore()
                } else if let Some(at) = self.pending.take() {
                    self.begin(at, None)
                } else if matches!(state, State::Failed(_)) {
                    if matches!(ext(&self.path).as_str(), "ts" | "mts") {
                        // TypeScript shares its extensions with MPEG transport streams.
                        self.kind = Kind::Document;
                        self.job = Some(Job::start(
                            self.id,
                            self.proxy.clone(),
                            self.path.clone(),
                            None,
                            self.view,
                        ));
                    } else {
                        self.error()
                    }
                }
            }
            Event::Neighbors(root, files) => {
                if self.path.parent() == Some(&root) {
                    self.files = files;
                    self.prefetch()
                }
            }
            Event::Member(id, path, bytes) => {
                if id == self.id && self.depth < 4 {
                    self.depth += 1;
                    self.begin(Duration::ZERO, Some((path, bytes)));
                }
            }
            Event::Ready => {
                let Some(o) = self.job.as_ref().and_then(|j| j.out.lock().unwrap().take()) else {
                    return;
                };
                match o {
                    Output::Scene(k, scene) => {
                        if scene.blocks.as_ref().is_some_and(|b| b.zoom != self.view.z) {
                            return;
                        }
                        self.kind = k;
                        self.next = scene
                            .delay
                            .map(|d| self.next.unwrap_or_else(|| Instant::now() + d));
                        let y = self.view.y;
                        if let (Some(old), Some(new)) = (&self.scene.layout, &scene.layout) {
                            self.view.y = new.relocate(old, self.view);
                        } else if let (Some(old), Some(new)) = (&self.scene.blocks, &scene.blocks) {
                            self.view.y = new.relocate(old, y);
                        }
                        let mut relocated = (y - self.view.y).abs() > 0.01;
                        self.scene = scene;
                        self.prefetch();
                        if self.scrollable()
                            && self.scene.height > 0.
                            && self.view.y > self.bottom()
                        {
                            self.view.y = self.bottom();
                            relocated = true;
                        }
                        if relocated {
                            self.update();
                        }
                    }
                    Output::Model(m) => {
                        self.kind = Kind::Model;
                        self.model = Some(model::Renderer::new(&self.gpu, m));
                    }
                }
                self.host.request_redraw();
            }
        }
    }
    pub fn tick(&mut self, now: Instant) -> Option<Instant> {
        if let Some(grid) = &mut self.grid {
            grid.maintain(&self.gpu);
        }
        if self.next.is_some_and(|t| t <= now) {
            self.next = None;
            self.view.tick += 1;
            self.update()
        }
        self.player
            .as_ref()
            .and_then(|p| p.repeat(now))
            .or(self.next)
            .or_else(|| self.grid.as_mut()?.tick(now, &self.host))
    }
    pub fn input(&mut self, input: Input) {
        if self.closing {
            return;
        }
        match input {
            Input::Close => self.close(),
            Input::Drop(p) if self.grid.is_none() => {
                self.switch(p);
                self.list()
            }
            Input::Resize([width, height]) => {
                trace!(
                    "resize w={} h={} prev={}x{}",
                    width, height, self.view.w, self.view.h
                );
                if (width, height) == (self.view.w as u32, self.view.h as u32) {
                    return;
                }
                #[cfg(feature = "mobile")]
                if self.player.is_some() {
                    // Reconfigure only the mobile presentation target. Retain
                    // the decoder, clock, current frame and all control state.
                    self.gpu.resize([width, height]);
                    self.view.w = width as f32;
                    self.view.h = height as f32;
                    return;
                }
                if let Some(p) = &self.player {
                    if self.pending.is_none() {
                        self.pending = Some(p.position().unwrap_or_default());
                        self.paused = p.state() == State::Paused;
                        p.stop()
                    }
                } else {
                    self.resize([width, height]);
                    let old = self.view;
                    self.view.w = width as _;
                    self.view.h = height as _;
                    self.reflow(old);
                    if let Some(g) = &mut self.grid
                        && g.visible
                    {
                        g.resize([width, height])
                    }
                    self.update();
                    self.host.request_redraw()
                }
            }
            Input::Exposed => self.host.request_redraw(),
            Input::Redraw if self.player.is_none() && self.kind != Kind::Video => {
                if let Some(g) = &mut self.grid
                    && g.visible
                {
                    self.host.draw_grid(&mut self.gpu, g);
                    return;
                }
                if let Some(m) = &self.model
                    && m.animated()
                {
                    self.next = Some(Instant::now() + self.host.frame_interval())
                }
                trace!(
                    "draw id={} kind={:?} labels={} quads={} photos={} page={} y={}",
                    self.id,
                    self.kind,
                    self.scene.labels.len(),
                    self.scene.quads.len(),
                    self.scene.quads.iter().filter(|q| q.1.is_some()).count(),
                    self.view.page,
                    self.view.y
                );
                #[cfg(target_os = "android")]
                log::info!(
                    "Preview path={} kind={:?} zoom={} offset=({:.1},{:.1}) page={} labels={} quads={}",
                    self.path.display(),
                    self.kind,
                    self.view.z,
                    self.view.x,
                    self.view.y,
                    self.view.page,
                    self.scene.labels.len(),
                    self.scene.quads.len()
                );
                self.host
                    .draw(&mut self.gpu, &self.scene, self.model.as_mut(), self.view);
            }
            Input::Modifiers(m) => self.mods = m,
            Input::Blur => {
                self.drag = None;
                if let Some(g) = &mut self.grid
                    && g.visible
                {
                    g.turn(0, &self.host)
                }
                self.mods = Default::default();
                if let Some(p) = &self.player {
                    p.hold(0, false);
                    p.drag(false)
                }
            }
            Input::Key {
                key: k,
                down,
                repeat,
            } => {
                // Some input sources deliver the physical key before ModifiersChanged.
                match k {
                    Alt => self.mods.alt = down,
                    Control => self.mods.ctrl = down,
                    Shift => self.mods.shift = down,
                    _ => {}
                }
                trace!(
                    "key={k:?} down={down} alt={} ctrl={}",
                    self.mods.alt, self.mods.ctrl
                );
                let dir = if k == ArrowLeft || k == PageUp || k == ArrowUp {
                    -1
                } else {
                    1
                };
                if !down {
                    if matches!(k, ArrowLeft | ArrowRight)
                        && let Some(p) = &self.player
                    {
                        p.hold(dir, false)
                    }
                    return;
                }
                if let Some(g) = &mut self.grid
                    && g.visible
                {
                    if g.tree_open() {
                        g.tree_key(k, &self.host);
                        return;
                    }
                    if k == KeyA && self.mods.ctrl && !repeat {
                        g.select_all(&self.host);
                        return;
                    }
                    if k == Escape && !repeat && g.clear_selection(&self.host) {
                        return;
                    }
                }
                if self.mods.ctrl {
                    let zoom = match k {
                        Plus => Some(Zoom::Step(1.)),
                        Minus => Some(Zoom::Step(-1.)),
                        Digit0 => Some(Zoom::Default),
                        _ => None,
                    };
                    if let Some(action) = zoom {
                        self.zoom(action, None);
                        return;
                    }
                }
                match k {
                    Escape | KeyQ => {
                        if !repeat {
                            self.back()
                        }
                    }
                    ArrowLeft | ArrowRight | ArrowUp | ArrowDown | PageUp | PageDown
                        if self.browsing() =>
                    {
                        self.grid.as_mut().unwrap().turn(dir, &self.host)
                    }
                    #[cfg(feature = "bench")]
                    F8 if self.browsing() && !repeat => {
                        let grid = self.grid.as_mut().unwrap();
                        if grid.drive.take().is_none() {
                            grid.drive = Some(Instant::now())
                        } else {
                            grid.turn(0, &self.host)
                        }
                    }
                    _ if self.browsing() && k != KeyF => {}
                    KeyF if !repeat => self.host.set_fullscreen(!self.host.fullscreen()),
                    ArrowLeft | ArrowRight if self.mods.alt => {
                        if let Some(i) = self.files.iter().position(|f| f == &self.path) {
                            self.direction = dir;
                            let n = (i as i32 + dir).rem_euclid(self.files.len() as i32);
                            self.switch(self.files[n as usize].clone())
                        }
                    }
                    KeyR => {
                        if let Some(p) = &self.player {
                            p.set_view(0., 0., 1.465)
                        } else {
                            self.reset();
                            self.update()
                        }
                    }
                    Space if !repeat => {
                        if let Some(p) = &self.player {
                            p.set_paused(p.state() != State::Paused)
                        } else if self.kind == Kind::Video {
                            self.begin(Duration::ZERO, None)
                        } else {
                            #[cfg(windows)]
                            if let Some(j) = &self.job {
                                j.audio.toggle();
                                j.signal()
                            }
                        }
                    }
                    ArrowLeft | ArrowRight if self.kind == Kind::Video => {
                        if !repeat && let Some(p) = &self.player {
                            p.hold(dir, true)
                        }
                    }
                    #[cfg(windows)]
                    ArrowLeft | ArrowRight if self.kind == Kind::Audio => {
                        if let Some(j) = &self.job {
                            j.audio.seek(dir);
                            j.signal()
                        }
                    }
                    KeyW | KeyH if self.scene.layout.is_some() => {
                        let old = self.view;
                        self.view.width_fit = k == KeyW;
                        self.view.z = 1.;
                        self.view.x = 0.;
                        self.reflow(old);
                        self.update()
                    }
                    Digit1 if self.kind == Kind::Picture => {
                        self.reset();
                        self.view.actual = true;
                        self.update()
                    }
                    Backspace if self.depth > 0 => self.switch(self.path.clone()),
                    Enter if self.kind == Kind::Archive && self.depth < 4 => {
                        if let Some(j) = &self.job {
                            *j.open.lock().unwrap() = Some(self.view.selected);
                            j.signal()
                        }
                    }
                    ArrowUp | ArrowDown if self.kind == Kind::Archive => {
                        self.view.selected = self
                            .view
                            .selected
                            .saturating_add_signed(dir as isize)
                            .min(self.scene.rows.saturating_sub(1));
                        let h = 26. * self.view.z as f64;
                        let y = h * self.view.selected as f64;
                        self.view.y = self.view.y.min(y).max(y + h - self.view.h as f64);
                        self.update()
                    }
                    ArrowLeft | ArrowRight | PageUp | PageDown if self.kind == Kind::Slides => {
                        self.page(dir)
                    }
                    PageUp | PageDown if self.kind == Kind::Table && self.mods.ctrl => {
                        self.page(dir)
                    }
                    Tab if self.kind == Kind::Table => {
                        self.page(if self.mods.shift { -1 } else { 1 })
                    }
                    PageUp | PageDown if self.scrollable() => {
                        let step = if self.scene.layout.is_some()
                            && !self.view.width_fit
                            && self.view.z == 1.
                        {
                            self.view.h + 12.
                        } else {
                            self.view.h * 0.9
                        };
                        self.scroll(0., dir as f32 * step)
                    }
                    ArrowLeft | ArrowRight if self.scrollable() => {
                        self.scroll(dir as f32 * 90., 0.)
                    }
                    ArrowUp | ArrowDown if self.scrollable() => self.scroll(0., dir as f32 * 32.),
                    Home | End if self.scrollable() => {
                        self.view.y = if k == Home { 0. } else { self.bottom() };
                        self.update()
                    }
                    _ => {}
                }
            }
            Input::Leave if self.browsing() => {
                self.grid.as_mut().unwrap().leave();
                self.mouse = (f32::NAN, f32::NAN);
            }
            Input::Button(button, down) => {
                if let Some(g) = &mut self.grid
                    && g.visible
                {
                    if !self.mouse.0.is_finite()
                        && let Some(pos) = self.host.cursor()
                    {
                        self.mouse = pos
                    }
                    if button == Button::Right || g.tree_open() {
                        if down {
                            match button {
                                Button::Right => g.toggle_tree(&self.host),
                                Button::Left => g.tree_click(self.mouse, &self.host),
                                _ => {}
                            }
                        }
                        return;
                    }
                    if button == Button::Left
                        && let Some(open) = g.click(self.mouse, down, self.mods, &self.host)
                    {
                        self.restore_window = !self.host.fullscreen();
                        if self.restore_window {
                            self.host.set_fullscreen(true)
                        }
                        self.is_video = open.start.is_some();
                        self.start = open.start;
                        if open.failed {
                            self.path = open.path;
                            self.id += 1;
                            self.kind = Kind::Document;
                            self.scene = grid::unavailable(&self.path, self.view);
                            self.host.request_redraw()
                        } else {
                            self.switch(open.path)
                        }
                    }
                    return;
                }
                self.drag = down.then_some(button);
                if let Some(p) = &self.player {
                    p.drag(self.drag.is_some())
                }
                if self.kind == Kind::Archive && down {
                    self.view.selected = (((self.view.y + self.mouse.1 as f64)
                        / (26. * self.view.z as f64))
                        as usize)
                        .min(self.scene.rows.saturating_sub(1));
                    self.update()
                }
            }
            Input::Motion(pos) => {
                let dx = pos.0 - self.mouse.0;
                let dy = pos.1 - self.mouse.1;
                self.mouse = pos;
                if let Some(g) = &mut self.grid
                    && g.visible
                {
                    g.motion(pos, &self.host);
                    return;
                }
                if let Some(button) = self.drag {
                    if let Some(p) = &self.player {
                        let k = self.host.scale_factor();
                        p.motion(dx / k, dy / k, 0.)
                    } else if self.kind == Kind::Model && button == Button::Left {
                        self.view.angles[0] += dx * 0.008;
                        self.view.angles[1] = (self.view.angles[1] + dy * 0.008).clamp(-1.55, 1.55);
                        self.update()
                    } else {
                        self.scroll(-dx, -dy)
                    }
                }
            }
            Input::Wheel(x, y) => {
                if let Some(g) = &mut self.grid
                    && g.visible
                    && g.tree_open()
                {
                    g.tree_scroll(y, &self.host)
                } else if self.mods.ctrl {
                    self.zoom(Zoom::Step(y), Some(self.mouse))
                } else if let Some(g) = &mut self.grid
                    && g.visible
                {
                    if y != 0. {
                        g.turn(-y.signum() as i32, &self.host)
                    }
                } else if self.player.is_some()
                    || matches!(self.kind, Kind::Picture | Kind::Model | Kind::Audio)
                {
                    self.zoom(Zoom::Step(y), Some(self.mouse))
                } else if self.kind == Kind::Slides {
                    self.page(-y.signum() as i32)
                } else if self.mods.shift {
                    self.scroll(-y * 70., 0.)
                } else {
                    self.scroll(-x * 70., -y * 70.)
                }
            }
            _ => {}
        }
    }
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
                proxy.send(Event::Neighbors(root, files));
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
            grid.zoom(action, &self.host);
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
            self.host.request_redraw()
        }
    }
    #[cfg(target_os = "android")]
    pub(crate) fn playing(&self) -> bool {
        self.kind == Kind::Video && !self.browsing()
    }
    pub(super) fn browsing(&self) -> bool {
        self.grid.as_ref().is_some_and(|g| g.visible)
    }
    #[cfg(feature = "mobile")]
    pub(super) fn touch_back(&mut self) {
        let key = if self.depth > 0 { Backspace } else { Escape };
        self.input(Input::Key {
            key,
            down: true,
            repeat: false,
        });
    }
    fn back(&mut self) {
        let Some(g) = &mut self.grid else {
            return self.close();
        };
        if g.visible {
            if !g.back(&self.host) {
                #[cfg(feature = "mobile")]
                g.up();
                // Android owns the activity lifecycle. Back at the root is a no-op.
                #[cfg(windows)]
                self.close()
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
            self.host.set_fullscreen(false);
            self.restore_window = false
        }
        let size = self.host.size();
        self.view = View::new(size[0], size[1]);
        self.resize(size);
        let g = self.grid.as_mut().unwrap();
        g.resize(size);
        g.resume(&self.host);
    }
    fn close(&mut self) {
        self.closing = true;
        if let Some(j) = &self.job {
            j.cancel()
        }
        if let Some(p) = &self.player {
            p.stop()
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
    #[cfg(feature = "mobile")]
    pub(crate) fn video_error(&mut self, message: &str) {
        self.kind = Kind::Document;
        self.scene = grid::video_error(&self.path, self.view, message);
        self.host.request_redraw();
    }
    fn error(&mut self) {
        trace!("error id={}", self.id);
        self.kind = Kind::Document;
        self.scene = Scene::error();
        self.host.request_redraw()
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
        let size = self.host.size();
        self.view = View::new(size[0], size[1]);
        self.resize(size);
        if member.is_none()
            && self
                .grid
                .as_ref()
                .map_or_else(|| self.is_video || video(&self.path), |_| self.is_video)
        {
            self.kind = Kind::Video;
            if self.grid.is_none() && self.id > 1 {
                // Erase the previous viewer before handing ownership to Gallery.
                self.host.draw(&mut self.gpu, &self.scene, None, self.view);
            }
            trace!("gallery");
            match self.host.play(
                &self.gpu,
                &self.path,
                self.start.take().unwrap_or(gallery::Start::At(at)),
                self.proxy.clone(),
            ) {
                Ok(p) => {
                    if self.paused {
                        p.set_paused(true)
                    }
                    self.player = Some(p)
                }
                #[cfg(feature = "mobile")]
                Err(message) => self.video_error(message),
                #[cfg(not(feature = "mobile"))]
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
            self.host.request_redraw()
        }
    }
}
