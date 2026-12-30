use super::layout::{cell_rect, subcell};
use super::*;
#[cfg(feature = "mobile")]
#[path = "../mobile/grid.rs"]
mod mobile;
#[cfg(feature = "mobile")]
pub(super) use mobile::video_error;
mod selection;
mod tree;
#[cfg(all(target_os = "android", not(feature = "mobile")))]
pub(crate) mod wall;
use app::{Modifiers, Ui};
#[cfg(target_os = "android")]
use gallery::android::thumbnail::Picture;
#[cfg(windows)]
use gallery::thumbnails::{self, Picture};
use gallery::{
    schedule::{BATCH, PREVIEWS, Priority, batch_start, plan, pressure},
    thumbnails::{Renderer, Tile},
};
use std::{
    collections::{HashMap, VecDeque},
    sync::mpsc,
};

#[derive(Clone, Copy)]
pub struct Options {
    n: usize,
    #[cfg(target_os = "android")]
    sphere: bool,
    frames: usize,
    interval: Duration,
}
impl Options {
    fn count(self) -> usize {
        #[cfg(all(target_os = "android", not(feature = "mobile")))]
        if self.sphere {
            return self.n * sphere::cols(self.n);
        }
        self.n.pow(2)
    }
    fn size(self, screen: [u32; 2], i: usize) -> [u32; 2] {
        #[cfg(all(target_os = "android", not(feature = "mobile")))]
        if self.sphere {
            return [960 / self.n as u32; 2];
        }
        cell_rect(screen, self.n, i).1
    }
    #[cfg(target_os = "android")]
    pub fn spatial(fixed: bool, seconds: f32) -> Self {
        let interval = Duration::try_from_secs_f32(seconds)
            .ok()
            .filter(|d| !d.is_zero() && Instant::now().checked_add(*d).is_some())
            .unwrap_or(Duration::from_secs(3));
        log::info!("Grid static={fixed} interval_ms={}", interval.as_millis());
        Self {
            n: 3,
            sphere: true,
            frames: if fixed { 1 } else { PREVIEWS },
            interval,
        }
    }
    #[cfg(windows)]
    pub fn parse() -> Result<Self> {
        let mut o = Self {
            n: 2,
            frames: PREVIEWS,
            interval: Duration::from_secs(3),
        };
        let mut args = std::env::args_os().skip(2);
        while let Some(a) = args.next() {
            match a.to_str() {
                Some("--grid") => {
                    o.n = match args.next().as_deref().and_then(|s| s.to_str()) {
                        Some("2x2") => 2,
                        Some("3x3") => 3,
                        Some("4x4") => 4,
                        _ => anyhow::bail!("Expected 2x2, 3x3 or 4x4"),
                    }
                }
                Some("--static") => o.frames = 1,
                Some("--fullscreen") => {}
                Some("--interval") => {
                    o.interval = Duration::try_from_secs_f64(
                        args.next()
                            .context("Expected seconds")?
                            .to_string_lossy()
                            .parse()?,
                    )?;
                    ensure!(
                        !o.interval.is_zero() && Instant::now().checked_add(o.interval).is_some(),
                        "Invalid interval"
                    )
                }
                _ => anyhow::bail!("Unknown grid option"),
            }
        }
        Ok(o)
    }
}

// The paged planner only animates whole pages. A touch scroll can settle
// between them, with the first and last rows only partly visible.
#[cfg(any(feature = "mobile", test))]
fn mobile_plan(pos: f32, n: usize, count: usize, frames: usize, dragging: bool) -> Vec<Key> {
    let mut keys = plan(pos, n * n, count, frames);
    if !dragging && pos.fract() != 0. {
        let top = pos * n as f32;
        let first = top.floor() as usize * n;
        let end = ((top.ceil() as usize + n) * n).min(count);
        for f in (1..frames).step_by(BATCH) {
            keys.extend((first..end).map(|i| (i, f)));
        }
    }
    keys
}

fn fallback(path: &Path, dir: bool, v: View) -> Output {
    let mut s = Scene::default();
    let k = (v.h * 0.25).min(v.w * 0.45).min(96.);
    let x = (v.w - k) / 2.;
    let y = (v.h - k) / 2. - k * 0.4;
    if let Some(pic) = platform::icon(path, dir) {
        s.pic([x, y, k, k], pic)
    } else if dir {
        s.fill([x, y + k * 0.2, k, k * 0.66], 0xffc64a);
        s.fill([x, y + k * 0.1, k * 0.4, k * 0.1], 0xffc64a)
    } else {
        s.fill([x + k * 0.13, y, k * 0.74, k], INK);
        for i in 0..3 {
            s.fill(
                [
                    x + k * 0.24,
                    y + k * (0.35 + 0.15 * i as f32),
                    k * 0.52,
                    k * 0.04,
                ],
                0x52667c,
            )
        }
    }
    let size = (v.w / 28.).clamp(12., 23.).min(v.h / 6.);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let w = (name.chars().count() as f32 * size * 0.8 + size).min(v.w * 0.9);
    s.labels.push(Label {
        rect: [(v.w - w) / 2., y + k + size * 0.5, w, size * 3.9],
        size,
        spans: vec![Span::new(name, INK)],
        wrap: true,
    });
    Output::Scene(Kind::Document, s)
}

pub fn unavailable(path: &Path, v: View) -> Scene {
    let Output::Scene(_, s) = fallback(path, false, v) else {
        unreachable!()
    };
    s
}
impl Job {
    pub(super) fn rows(&self) -> usize {
        self.view.lock().unwrap().h as usize / 18 + 4
    }
    fn thumbnail(proxy: Notifier, [w, h]: [u32; 2]) -> Self {
        Self {
            thumbnail: true,
            #[cfg(windows)]
            audio: Default::default(),
            id: 0,
            proxy,
            stop: Default::default(),
            view: Mutex::new(View::new(w, h)),
            out: Mutex::default(),
            open: Mutex::default(),
            wake: mpsc::sync_channel(1).0,
        }
    }
    fn content(&self, path: &Path) -> Result<Output> {
        self.load(path, None, mpsc::channel().1)?;
        let mut out = self.out.lock().unwrap().take().context("No output")?;
        if let Output::Scene(kind, s) = &mut out {
            ensure!(!s.labels.is_empty() || !s.quads.is_empty(), "No content");
            let v = *self.view.lock().unwrap();
            for (r, p, _) in &mut s.quads {
                let Some(pic) = p else { continue };
                if *kind == Kind::Picture {
                    let k = (v.w / r[2]).max(v.h / r[3]);
                    *r = [
                        (v.w - r[2] * k) / 2.,
                        (v.h - r[3] * k) / 2.,
                        r[2] * k,
                        r[3] * k,
                    ];
                }
                // Bound staging for large source images and embedded Office artwork.
                if pic.len() > 8 << 20 {
                    let k = (r[2] / pic.width() as f32)
                        .max(r[3] / pic.height() as f32)
                        .clamp(0., 1.);
                    if k < 0.9 {
                        *pic = Arc::new(image::imageops::resize(
                            &**pic,
                            (pic.width() as f32 * k).ceil().max(1.) as _,
                            (pic.height() as f32 * k).ceil().max(1.) as _,
                            image::imageops::FilterType::Triangle,
                        ));
                    }
                }
            }
        }
        Ok(out)
    }
}

type Key = (usize, usize);
fn cell_at(
    screen: [u32; 2],
    n: usize,
    range: std::ops::Range<usize>,
    p: (f32, f32),
) -> Option<usize> {
    range.into_iter().find(|&i| {
        let ([x, y], [w, h]) = cell_rect(screen, n, i);
        p.0 >= x as f32 && p.0 < (x + w) as f32 && p.1 >= y as f32 && p.1 < (y + h) as f32
    })
}

type Stamp = Option<(std::time::SystemTime, u64)>;
fn stamp(p: &Path) -> Stamp {
    let m = p.metadata().ok()?;
    Some((m.modified().ok()?, m.len()))
}
struct Entry {
    path: PathBuf,
    dir: bool,
    stamp: Stamp,
}
fn entries(
    path: &Path,
    #[cfg(target_os = "android")] cancel: &AtomicBool,
) -> std::io::Result<Vec<Entry>> {
    #[cfg(target_os = "android")]
    if let Some(relative) = source::relative(path) {
        return Ok(smb::list(relative, cancel)?
            .into_iter()
            .map(|e| {
                let time = std::time::UNIX_EPOCH.checked_add(Duration::from_millis(e.modified));
                Entry {
                    path: path.join(e.name),
                    dir: e.dir,
                    stamp: time.map(|t| (t, e.bytes)),
                }
            })
            .collect());
    }
    let mut files = vec![];
    for entry in fs::read_dir(path)? {
        #[cfg(target_os = "android")]
        if cancel.load(Ordering::Relaxed) {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        let e = entry?;
        #[cfg(target_os = "android")]
        if !e.file_type().is_ok_and(|t| t.is_file() || t.is_dir()) {
            continue;
        }
        let m = if e.file_type().is_ok_and(|t| t.is_symlink()) {
            e.path().metadata().ok()
        } else {
            e.metadata().ok()
        };
        files.push(Entry {
            path: e.path(),
            dir: m.as_ref().is_some_and(|m| m.is_dir()),
            stamp: m.and_then(|m| Some((m.modified().ok()?, m.len()))),
        });
    }
    Ok(files)
}
struct Folder {
    path: PathBuf,
    id: u64,
    files: Vec<Entry>,
    pos: f32,
    anchor: usize,
    cache: HashMap<Key, Cached>,
}
impl Folder {
    fn empty(id: u64, path: PathBuf) -> Self {
        Self {
            path,
            id,
            files: vec![],
            pos: 0.,
            anchor: 0,
            cache: HashMap::new(),
        }
    }
}
#[cfg(target_os = "android")]
type FileKey = (PathBuf, std::time::SystemTime, u64, usize, usize);
#[cfg(target_os = "android")]
struct SharedTile {
    tile: std::sync::Weak<Tile>,
    video: bool,
    size: [u32; 2],
}
#[cfg(target_os = "android")]
#[derive(Default)]
pub struct Covers {
    tiles: Mutex<HashMap<FileKey, SharedTile>>,
    pending: Mutex<HashMap<FileKey, std::sync::Weak<Job>>>,
}

#[cfg(target_os = "android")]
impl Entry {
    fn cover(&self, sample: usize, frames: usize) -> Option<FileKey> {
        let (modified, len) = self.stamp?;
        (!self.dir).then(|| (self.path.clone(), modified, len, sample, frames))
    }
}

struct Cached {
    #[cfg(windows)]
    tile: Tile,
    #[cfg(target_os = "android")]
    tile: Arc<Tile>,
    video: bool,
    failed: bool,
    retry: Option<Instant>,
    // A bit per completed batch start, including missing timestamps.
    done: u16,
    size: [u32; 2],
}
impl Cached {
    fn covers(&self, size: [u32; 2]) -> bool {
        self.size[0] >= size[0] && self.size[1] >= size[1]
    }
}
enum Data {
    #[cfg(target_os = "android")]
    Shared(Arc<Tile>, bool, [u32; 2]),
    Video(Picture),
    Content(Output, bool),
    Mosaic(PathBuf, Vec<Data>),
    Miss,
}

#[cfg(target_os = "android")]
fn video_tile(r: &Renderer, picture: &Picture) -> Tile {
    let t = picture.view.texture();
    let mut tile = r.tile(&picture.view, [t.width(), t.height()]);
    tile.pts = picture.pts_us;
    tile
}

struct Batch {
    #[cfg(target_os = "android")]
    failure: gallery::schedule::Failure,
    job: Arc<Job>,
    key: Key,
    end: usize,
    size: [u32; 2],
    items: VecDeque<Data>,
}

fn mosaic(
    g: &mut gpu::Gpu,
    #[cfg(windows)] r: &mut Renderer,
    #[cfg(target_os = "android")] r: &Renderer,
    path: &Path,
    size: [u32; 2],
    parts: Vec<Data>,
) -> Tile {
    let target = g.thumbnail_target(size);
    let count = parts.len();
    for (i, part) in parts.into_iter().enumerate() {
        let ([x, y], extent) = subcell(size, count, i);
        let tile = match part {
            #[cfg(windows)]
            Data::Video(p) => r.upload(&p),
            #[cfg(target_os = "android")]
            Data::Video(p) => video_tile(r, &p),
            Data::Content(o, false) => r.tile(&g.thumbnail(o, extent), extent),
            _ => unreachable!(),
        };
        // Gallery reuses one vertex buffer. Submit each viewport before rewriting it.
        let mut enc = g.device.create_command_encoder(&Default::default());
        let mut color = gpu::attachment(&target);
        if i != 0 {
            color.ops.load = wgpu::LoadOp::Load
        }
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(color)],
                ..Default::default()
            });
            pass.set_viewport(x as _, y as _, extent[0] as _, extent[1] as _, 0., 1.);
            r.draw(&mut pass, extent, 1, 0., std::iter::once((0, &tile)));
        }
        g.queue.submit([enc.finish()]);
    }
    let v = View::new(size[0], size[1]);
    let font = (v.w / 24.).clamp(12., 32.).min(v.h / 6.);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let labels = [
        (-1., 0., 0),
        (1., 0., 0),
        (0., -1., 0),
        (0., 1., 0),
        (0., 0., 0xffffff),
    ]
    .map(|(x, y, color)| Label {
        rect: [
            font * 0.6 + x,
            v.h - font * 1.9 + y,
            (v.w - font * 1.2).max(1.),
            font * 1.5,
        ],
        size: font,
        spans: vec![Span {
            bold: true,
            ..Span::new(name.as_ref(), color)
        }],
        wrap: false,
    });
    g.overlay(&target, v, &labels);
    r.tile(&target, size)
}

impl Batch {
    fn folder(&self, path: &Path) -> Option<Data> {
        let local = || -> Option<Vec<PathBuf>> {
            Some(
                fs::read_dir(path)
                    .ok()?
                    .take(64)
                    .take_while(|_| !self.job.stopped())
                    .flatten()
                    .filter(|e| {
                        e.file_type().is_ok_and(|t| {
                            t.is_file() || (cfg!(windows) && t.is_symlink() && e.path().is_file())
                        })
                    })
                    .take(16)
                    .map(|e| e.path())
                    .collect(),
            )
        };
        #[cfg(windows)]
        let paths = local()?;
        #[cfg(target_os = "android")]
        let paths = if let Some(relative) = source::relative(path) {
            smb::list(relative, &self.job.stop)
                .ok()?
                .into_iter()
                .take(64)
                .filter(|e| !e.dir)
                .take(16)
                .map(|e| path.join(e.name))
                .collect()
        } else {
            local()?
        };
        let sample = |p: &Path, size| {
            let mut job = Job::thumbnail(self.job.proxy.clone(), size);
            job.stop = self.job.stop.clone();
            let mut child = Batch {
                #[cfg(target_os = "android")]
                failure: Default::default(),
                job: Arc::new(job),
                key: (0, 0),
                end: 1,
                size,
                items: VecDeque::new(),
            };
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| child.file(p, 1))).ok()?;
            let item = child.items.pop_front();
            #[cfg(feature = "mobile")]
            if matches!(item, Some(Data::Content(_, true))) {
                return None;
            }
            item
        };
        let mut valid = Vec::new();
        for p in &paths {
            if self.job.stopped() {
                return None;
            }
            let size = subcell(self.size, paths.len(), valid.len()).1;
            if let Some(data) = sample(p, size) {
                valid.push((p, size, data));
                if valid.len() == 4 {
                    break;
                }
            }
        }
        let count = valid.len();
        if count == 0 {
            return None;
        }
        let mut parts = Vec::new();
        for (i, (p, old, data)) in valid.into_iter().enumerate() {
            if self.job.stopped() {
                return None;
            }
            let size = subcell(self.size, count, i).1;
            parts.push(if old == size {
                data
            } else {
                sample(p, size).unwrap_or(data)
            });
        }
        Some(Data::Mosaic(path.to_owned(), parts))
    }
    fn provide(&mut self, path: &Path, dir: bool, frames: usize) {
        if self.job.stopped() {
            return;
        }
        if dir {
            if let Some(data) = self.folder(path) {
                self.items.push_back(data)
            }
        } else {
            self.file(path, frames)
        }
        if self.items.is_empty() && !self.job.stopped() && self.key.1 == 0 {
            let [w, h] = self.size;
            self.items
                .push_back(Data::Content(fallback(path, dir, View::new(w, h)), true))
        }
    }
    fn file(&mut self, path: &Path, frames: usize) {
        let j = &self.job;
        #[cfg(windows)]
        let e = ext(path);
        let known = video(path);
        if self.key.1 == 0
            && !known
            && let Ok(o) = j.content(path)
        {
            self.items.push_back(Data::Content(o, false));
            #[cfg(windows)]
            return;
        }
        #[cfg(target_os = "android")]
        if known
            && !j.stopped()
            && let Some(sampler) = j.proxy.sampler.upgrade()
            && j.proxy.gate.register(&j.stop)
        {
            let first = self.key.1;
            #[cfg(feature = "startup-test")]
            log::info!(
                "M27 sample index={} first={first} width={}",
                self.key.0,
                self.size[0]
            );
            // Media NDK needs a JNIEnv on the decoding thread. Reuse the
            // NativeActivity VM and detach automatically when the worker exits.
            let samples = jni::JavaVM::singleton()
                .map_err(anyhow::Error::from)
                .and_then(|vm| {
                    vm.attach_current_thread(|_| {
                        if let Some(relative) = source::relative(path) {
                            let media = source::media(relative, &j.stop, Arc::default())?;
                            sampler.sample_stream(media, first, frames, self.size, &j.stop)
                        } else {
                            sampler.sample_range(path, first..self.end, frames, self.size, &j.stop)
                        }
                    })
                });
            match samples {
                Ok(samples) => {
                    for p in samples {
                        self.items.push_back(p.map_or(Data::Miss, Data::Video));
                    }
                }
                Err(e) if !j.stopped() => {
                    use gallery::android::{DecoderError, DecoderErrorKind};
                    if e.downcast_ref::<DecoderError>().is_some_and(|d| {
                        matches!(d.kind, DecoderErrorKind::Busy | DecoderErrorKind::Resources)
                    }) || e.downcast_ref::<std::io::Error>().is_some_and(|io| {
                        matches!(
                            io.kind(),
                            std::io::ErrorKind::WouldBlock
                                | std::io::ErrorKind::TimedOut
                                | std::io::ErrorKind::Interrupted
                        )
                    }) {
                        self.failure = gallery::schedule::Failure::Transient;
                    }
                    #[cfg(feature = "mobile")]
                    {
                        log::warn!(
                            "Thumbnail failed index={} sample={first}: {e:#}",
                            self.key.0
                        );
                        if first == 0 {
                            let [w, h] = self.size;
                            let message = platform::decoder_message(&e);
                            let scene = mobile::video_error(path, View::new(w, h), message);
                            self.items.push_back(Data::Content(
                                Output::Scene(Kind::Document, scene),
                                true,
                            ));
                        }
                    }
                    #[cfg(not(feature = "mobile"))]
                    log::warn!("Thumbnail {}: {e:#}", path.display());
                }
                Err(_) => return,
            }
            if first == 0 && matches!(self.items.front(), Some(Data::Miss)) {
                self.items.clear();
            } else if first != 0 {
                // A failed batch must also become complete to avoid a retry loop.
                self.items.resize_with(self.end - first, || Data::Miss);
            }
        }
        #[cfg(windows)]
        if !j.stopped() && (known || thumbnails::video_header(path)) {
            for p in thumbnails::sample(path, self.key.1, frames, self.size, Some(&j.stop)) {
                self.items.push_back(p.map_or(Data::Miss, Data::Video))
            }
            if self.key.1 != 0 || matches!(self.items.front(), Some(Data::Video(_))) {
                return;
            }
            self.items.clear();
            if !j.stopped()
                && matches!(e.as_str(), "ts" | "mts")
                && let Ok(o) = j.content(path)
            {
                self.items.push_back(Data::Content(o, false));
            }
        }
    }
}
type Active = HashMap<Key, Arc<Job>>;
fn request(
    e: &Entry,
    key: Key,
    size: [u32; 2],
    frames: usize,
    end: usize,
    proxy: &Notifier,
) -> Option<(Arc<Job>, Work)> {
    let f = key.1;
    let (path, dir) = (e.path.clone(), e.dir);
    let job = Arc::new(Job::thumbnail(proxy.clone(), size));
    #[cfg(target_os = "android")]
    let mut end = end;
    #[cfg(target_os = "android")]
    let shared = if let Some(key) = e.cover(f, frames) {
        // Never merge over a completed or in-flight batch in another window.
        if end > f + BATCH {
            let cached = proxy.covers.tiles.lock().unwrap();
            let pending = proxy.covers.pending.lock().unwrap();
            if (f..end).any(|n| {
                e.cover(n, frames).is_some_and(|k| {
                    cached.get(&k).is_some_and(|v| v.tile.strong_count() > 0)
                        || pending.get(&k).is_some_and(|v| v.strong_count() > 0)
                })
            }) {
                end = f + BATCH;
            }
        }
        let hit = {
            let cache = proxy.covers.tiles.lock().unwrap();
            (f..end)
                .map(|index| {
                    let entry = cache.get(&e.cover(index, frames)?)?;
                    (entry.size[0] >= size[0] && entry.size[1] >= size[1]).then_some(())?;
                    Some(Data::Shared(entry.tile.upgrade()?, entry.video, entry.size))
                })
                .collect::<Option<VecDeque<_>>>()
        };
        if hit.is_none() {
            let mut pending = proxy.covers.pending.lock().unwrap();
            pending.retain(|_, job| job.strong_count() != 0);
            if let Some(other) = pending.get(&key).and_then(std::sync::Weak::upgrade)
                && !other.stopped()
            {
                let view = other.view.lock().unwrap();
                if view.w as u32 >= size[0] && view.h as u32 >= size[1] {
                    return None;
                }
            }
            for first in (f..end).step_by(BATCH) {
                if let Some(key) = e.cover(first, frames) {
                    pending.insert(key, Arc::downgrade(&job));
                }
            }
        }
        hit
    } else {
        None
    };
    let mut b = Batch {
        #[cfg(target_os = "android")]
        failure: Default::default(),
        job: job.clone(),
        key,
        end,
        size,
        items: VecDeque::new(),
    };
    let work: Work = Box::new(move || {
        #[cfg(feature = "bench")]
        let start = Instant::now();
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            #[cfg(target_os = "android")]
            if let Some(tiles) = shared {
                b.items = tiles;
                return;
            }
            b.provide(&path, dir, frames)
        }))
        .is_err()
        {
            b.items.clear();
            if f == 0 {
                b.items.push_back(Data::Content(
                    fallback(&path, dir, View::new(size[0], size[1])),
                    true,
                ))
            } else {
                b.items.resize_with(end - f, || Data::Miss)
            }
        }
        trace!(
            "decoded index={} sample={f} ext={} us_decode={}",
            key.0,
            ext(&path),
            start.elapsed().as_micros()
        );
        let proxy = b.job.proxy.clone();
        send(&proxy, Reply::Ready(b))
    });
    Some((job, work))
}
pub struct Message(Reply);
enum Reply {
    Files(u64, PathBuf, Vec<Entry>, Active),
    Failed(u64),
    #[cfg(target_os = "android")]
    SmbFailed(u64, String),
    Branches(tree::Branches),
    Ready(Batch),
    Check(u64, Vec<(usize, Stamp)>),
}
fn send(proxy: &Notifier, r: Reply) {
    proxy.send(Event::Grid(Box::new(Message(r))));
}
struct Press {
    origin: (f32, f32),
    page: f32,
    moved: bool,
}
pub struct Open {
    pub path: PathBuf,
    pub start: Option<gallery::Start>,
    pub failed: bool,
}
pub struct Grid {
    options: Options,
    proxy: Notifier,
    tx: mpsc::SyncSender<Work>,
    workers: usize,
    #[cfg(target_os = "android")]
    root: PathBuf,
    #[cfg(target_os = "android")]
    scan_cancel: Arc<AtomicBool>,
    folder: Folder,
    parents: Vec<Folder>,
    serial: u64,
    tree: tree::Tree,
    selection: selection::Selection,
    notice: Option<Instant>,
    #[cfg(target_os = "android")]
    smb_notice: Option<String>,
    screen: [u32; 2],
    #[cfg(windows)]
    renderer: Option<Renderer>,
    #[cfg(target_os = "android")]
    renderer: Option<std::rc::Rc<Renderer>>,
    budget: u64,
    #[cfg(all(target_os = "android", not(feature = "mobile")))]
    changed: bool,
    active: Active,
    pending: VecDeque<Batch>,
    wanted: Vec<Key>,
    press: Option<Press>,
    frame: usize,
    backward: bool,
    rotate: Option<Instant>,
    check: Instant,
    checking: bool,
    shown: HashMap<usize, usize>,
    #[cfg(feature = "bench")]
    pub drive: Option<Instant>,
    pub visible: bool,
    pub returning: bool,
}
impl Grid {
    pub fn new(path: PathBuf, o: Options, proxy: Notifier, screen: [u32; 2]) -> Self {
        #[cfg(target_os = "android")]
        let workers = 2;
        #[cfg(windows)]
        let workers = std::thread::available_parallelism()
            .map_or(2, usize::from)
            .div_ceil(2)
            .clamp(2, if o.n == 3 { 12 } else { 8 })
            .min((platform::free_memory() / (512 << 20)).max(1) as usize);
        #[cfg(feature = "bench")]
        let workers = std::env::var("GRID_WORKERS")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(workers)
            .clamp(1, 16);
        let (tx, rx) = mpsc::sync_channel::<Work>(workers + 2);
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..workers {
            let rx = rx.clone();
            std::thread::spawn(move || {
                loop {
                    let Ok(work) = rx.lock().unwrap().recv() else {
                        break;
                    };
                    work()
                }
            });
        }
        #[cfg(target_os = "android")]
        let root = path.clone();
        #[cfg(feature = "mobile")]
        let path = mobile::initial(&proxy).unwrap_or(path);
        #[cfg(all(target_os = "android", not(feature = "mobile")))]
        let path = source::root()
            .filter(|_| !proxy.local)
            .or_else(source::public)
            .map_or(path, Path::to_owned);
        let mut grid = Self {
            options: o,
            proxy,
            tx,
            workers,
            #[cfg(target_os = "android")]
            root,
            #[cfg(target_os = "android")]
            scan_cancel: Default::default(),
            folder: Folder::empty(0, path.clone()),
            tree: Default::default(),
            selection: Default::default(),
            notice: None,
            #[cfg(target_os = "android")]
            smb_notice: None,
            parents: vec![],
            serial: 0,
            screen,
            renderer: None,
            budget: 0,
            #[cfg(all(target_os = "android", not(feature = "mobile")))]
            changed: false,
            active: HashMap::new(),
            pending: VecDeque::new(),
            wanted: vec![],
            press: None,
            frame: 0,
            backward: false,
            rotate: None,
            check: Instant::now(),
            checking: false,
            shown: HashMap::new(),
            #[cfg(feature = "bench")]
            drive: None,
            visible: true,
            returning: false,
        };
        grid.scan(path);
        grid
    }
    fn scan(&mut self, path: PathBuf) {
        self.serial += 1;
        let id = self.serial;
        #[cfg(target_os = "android")]
        let cancel = {
            self.scan_cancel.store(true, Ordering::Relaxed);
            self.scan_cancel = Arc::default();
            self.scan_cancel.clone()
        };

        let proxy = self.proxy.clone();
        let tx = self.tx.clone();
        let (workers, o, screen) = (self.workers, self.options, self.screen);
        schedule(
            &self.proxy,
            Box::new(move || {
                #[cfg(target_os = "android")]
                let result = entries(&path, &cancel);
                #[cfg(target_os = "android")]
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                #[cfg(windows)]
                let result = entries(&path);
                let Ok(mut files) = result else {
                    #[cfg(target_os = "android")]
                    if source::relative(&path).is_some()
                        && let Err(error) = result
                    {
                        return send(&proxy, Reply::SmbFailed(id, error.to_string()));
                    }
                    return send(&proxy, Reply::Failed(id));
                };
                files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
                // Start the first decode wave while the host is still creating its DX12 device.
                let mut active = Active::new();
                let mut work = vec![];
                // On Android start work only after the owning Grid accepts
                // Files. Closing a window during a scan cannot orphan jobs.
                if cfg!(windows) && id == 1 {
                    for (i, e) in files.iter().take(workers.min(o.n * o.n)).enumerate() {
                        let Some((j, w)) =
                            request(e, (i, 0), cell_rect(screen, o.n, i).1, o.frames, 1, &proxy)
                        else {
                            continue;
                        };
                        active.insert((i, 0), j);
                        work.push(w)
                    }
                }
                send(&proxy, Reply::Files(id, path, files, active));
                for w in work {
                    if tx.send(w).is_err() {
                        break;
                    }
                }
            }),
        );
    }
    fn count(&self) -> usize {
        self.options.count()
    }
    fn size(&self, i: usize) -> [u32; 2] {
        self.options.size(self.screen, i)
    }
    fn range(&self) -> std::ops::Range<usize> {
        let p = self.folder.pos;
        p.floor() as usize * self.count()
            ..((p.ceil() as usize + 1) * self.count()).min(self.folder.files.len())
    }
    fn priority(&self) -> Priority {
        Priority::new(self.frame, self.options.frames, self.backward)
    }

    fn replan(&mut self) {
        #[cfg(feature = "startup-test")]
        if self.visible {
            let range = self.range();
            let hits = range
                .clone()
                .filter(|&i| {
                    self.folder
                        .cache
                        .get(&(i, 0))
                        .is_some_and(|c| c.covers(self.size(i)))
                })
                .count();
            log::info!(
                "M27 plan rows={} page={} visible={} hits={hits}",
                self.options.n,
                self.folder.pos,
                range.len()
            );
        }
        self.wanted = if self.visible {
            #[cfg(feature = "mobile")]
            let keys = mobile_plan(
                self.folder.pos,
                self.options.n,
                self.folder.files.len(),
                self.options.frames,
                self.press.as_ref().is_some_and(|d| d.moved),
            );
            #[cfg(not(feature = "mobile"))]
            let keys = plan(
                self.folder.pos,
                self.count(),
                self.folder.files.len(),
                self.options.frames,
            );
            let mut keys = keys;
            let visible = self.range();
            let covers = self
                .folder
                .cache
                .iter()
                .filter(|((_, f), _)| *f == 0)
                .map(|((i, _), c)| (c.tile.bytes, c.video && visible.contains(i)));
            let constrained = self.budget > 0 && pressure(covers, self.options.frames, self.budget);
            self.priority().order(&mut keys, visible, constrained);
            keys
        } else {
            vec![]
        };
        for (k, j) in &self.active {
            if !self.wanted.contains(k) {
                #[cfg(target_os = "android")]
                if !j.stopped() {
                    log::info!("Thumbnail cancel index={} sample={}", k.0, k.1);
                }
                j.cancel()
            }
        }
        self.pending.retain(|b| !b.job.stopped());
        self.active
            .retain(|_, j| !j.stopped() || Arc::strong_count(j) > 1);
        self.pump()
    }
    fn pump(&mut self) {
        if !self.visible {
            return;
        }
        for &key @ (i, f) in &self.wanted {
            if self.active.len() >= self.workers {
                break;
            }
            #[cfg(target_os = "android")]
            if f != 0
                && self
                    .active
                    .keys()
                    .any(|k| k.1 == 0 && self.range().contains(&k.0))
            {
                break;
            }
            let size = self.size(i);
            if self.active.contains_key(&key)
                || self.folder.cache.get(&(i, 0)).is_some_and(|c| {
                    c.covers(size)
                        && (if f == 0 {
                            c.retry.is_none_or(|t| t > Instant::now())
                        } else {
                            c.done & (1 << f) != 0
                        })
                })
            {
                continue;
            }
            if f != 0
                && !self
                    .folder
                    .cache
                    .get(&(i, 0))
                    .is_some_and(|c| c.video && c.covers(size))
            {
                continue;
            }
            let e = &self.folder.files[i];
            #[cfg(target_os = "android")]
            if self.proxy.gate.playing() && (f != 0 || video(&e.path)) {
                continue;
            }
            // Hold the sole video slot for only one scheduled batch. Keep
            // the other worker free for static content and cancellations.
            #[cfg(all(target_os = "android", not(feature = "mobile")))]
            if video(&e.path)
                && self.active.keys().any(|&(n, _)| {
                    self.folder
                        .files
                        .get(n)
                        .is_some_and(|entry| video(&entry.path))
                })
            {
                continue;
            }
            // Retry a failed cover once using Gallery's alternate static seek point.
            #[cfg(windows)]
            let frames = if f == 0
                && self
                    .folder
                    .cache
                    .get(&key)
                    .is_some_and(|c| c.retry.is_some() && c.covers(size))
            {
                1
            } else {
                self.options.frames
            };
            #[cfg(target_os = "android")]
            let frames = self.options.frames;
            let end = f + gallery::schedule::batch_len(f, frames);
            // Only join distant batches. Visible covers and the next
            // rotation always yield the decoder after their own batch.
            #[cfg(all(target_os = "android", not(feature = "mobile")))]
            let end = if f > 0
                && end < frames
                && source::relative(&e.path).is_none()
                && !self.priority().protected(f)
                && !self.priority().protected(end)
                && self.wanted.contains(&(i, end))
                && self
                    .folder
                    .cache
                    .get(&(i, 0))
                    .is_some_and(|c| c.done & (1 << end) == 0)
            {
                end + gallery::schedule::batch_len(end, frames)
            } else {
                end
            };
            let Some((job, work)) = request(e, key, size, frames, end, &self.proxy) else {
                continue;
            };
            if self.tx.try_send(work).is_err() {
                break;
            }
            self.active.insert(key, job);
        }
    }
    pub fn message(&mut self, m: Message, w: &impl Ui) {
        match m.0 {
            Reply::Files(id, path, files, active) if id == self.serial => {
                self.suspend();
                let refresh = self.folder.path == path;
                self.selection = if refresh {
                    self.selection.refreshed(self.selected_paths(), &files)
                } else {
                    Default::default()
                };
                let old = std::mem::replace(&mut self.folder, Folder::empty(id, path));
                let push = old.id != 0 && !refresh;
                // Leaving a launch folder with Back must not create a loop.
                #[cfg(feature = "mobile")]
                let push = push
                    && (!self.parents.is_empty() || old.path.parent() != Some(&self.folder.path));
                if push {
                    self.parents.push(old);
                }
                self.notice = None;
                #[cfg(target_os = "android")]
                if id == 1 && !self.proxy.local && smb::config_error() {
                    self.warn_smb("SMB configuration unreadable. Run task diagnose:smb".into());
                } else if id == 2 && self.smb_notice.is_some() {
                    // Keep the startup error visible after the local fallback loads.
                    self.notice = Some(Instant::now() + Duration::from_secs(5));
                } else {
                    self.smb_notice = None;
                }
                self.frame = 0;
                self.backward = false;
                #[cfg(target_os = "android")]
                log::info!(
                    "Scan path={} entries={}",
                    self.folder.path.display(),
                    files.len()
                );
                trace!("entries={}", files.len());
                self.folder.files = files;
                for (key, j) in active {
                    let v = *j.view.lock().unwrap();
                    if [v.w as u32, v.h as u32] != self.size(key.0) {
                        j.cancel()
                    }
                    self.active.insert(key, j);
                }
                if self.tree_open() {
                    self.sync_tree(w);
                }
                self.resume(w);
            }
            Reply::Failed(id) if id == self.serial => self.warn(),
            #[cfg(target_os = "android")]
            Reply::SmbFailed(id, reason) if id == self.serial => {
                self.warn_smb(reason);
                if id == 1 {
                    self.scan(source::public().unwrap_or(&self.root).to_owned());
                }
                w.request_redraw();
            }
            Reply::Branches(branches) => self.loaded(branches, w),
            Reply::Ready(b) => {
                if !self
                    .active
                    .get(&b.key)
                    .is_some_and(|j| Arc::ptr_eq(j, &b.job))
                {
                    return;
                }
                if b.job.stopped() || b.items.is_empty() {
                    self.active.remove(&b.key);
                    self.pump();
                    return;
                }
                if b.key.1 == 0 && self.range().contains(&b.key.0) {
                    self.pending.push_front(b)
                } else {
                    self.pending.push_back(b)
                }
            }
            Reply::Check(id, changes) => {
                self.checking = false;
                if id != self.folder.id || changes.is_empty() {
                    return;
                }
                for (i, t) in changes {
                    self.folder.files[i].stamp = t;
                    self.folder.cache.retain(|&(n, _), _| n != i);
                    for (&(n, _), j) in &self.active {
                        if n == i {
                            j.cancel()
                        }
                    }
                }
                self.replan()
            }
            _ => return,
        }
        if self.visible {
            w.request_redraw()
        }
    }
    fn cache_bytes(&self) -> u64 {
        self.parents
            .iter()
            .chain([&self.folder])
            .flat_map(|f| f.cache.values())
            .map(|c| c.tile.bytes)
            .sum()
    }
    // Compare victims across windows instead of reserving unused space for
    // a second one. A video texture shared by two Grids is charged once.
    fn trim(grids: &mut [&mut Self], budget: u64) {
        let mut used: u64 = grids.iter().map(|g| g.cache_bytes()).sum();
        if used <= budget {
            return;
        }
        let mut victims = Vec::new();
        #[cfg(target_os = "android")]
        let mut owners = HashMap::new();
        for (slot, g) in grids.iter().enumerate() {
            let priority = g.priority();
            let visible = g.range();
            let count = g.count();
            let page = g.folder.pos.round() as usize;
            for (depth, folder) in std::iter::once(&g.folder)
                .chain(g.parents.iter().rev())
                .enumerate()
            {
                for &key @ (i, f) in folder.cache.keys() {
                    #[cfg(target_os = "android")]
                    {
                        let tile = &folder.cache[&key].tile;
                        let references = owners.entry(Arc::as_ptr(tile)).or_insert(0_u32);
                        if *references > 0 {
                            used -= tile.bytes;
                        }
                        *references += 1;
                    }
                    let distance = (i / count).abs_diff(page);
                    if depth == 0
                        && g.visible
                        && g.shown
                            .get(&i)
                            .is_some_and(|&shown| batch_start(shown) == batch_start(f))
                    {
                        continue;
                    }
                    let rank = if depth > 0 || !g.visible || (distance > 1 && !visible.contains(&i))
                    {
                        if f == 0 { 5 } else { 6 }
                    } else {
                        priority.rank(&visible, key)
                    };
                    if rank > 0 {
                        victims.push((rank, depth, distance, slot, (i, batch_start(f))));
                    }
                }
            }
        }
        victims.sort_unstable();
        victims.dedup();
        for (_, depth, _, slot, (i, batch)) in victims.into_iter().rev() {
            if used <= budget {
                break;
            }
            let grid = &mut grids[slot];
            let folder = if depth == 0 {
                // Don't immediately refill a discarded batch under pressure.
                grid.wanted.retain(|&key| key != (i, batch));
                &mut grid.folder
            } else {
                let index = grid.parents.len() - depth;
                &mut grid.parents[index]
            };
            let end = if batch == 0 { 1 } else { batch + BATCH };
            for f in batch..end {
                let Some(entry) = folder.cache.remove(&(i, f)) else {
                    continue;
                };
                #[cfg(feature = "startup-test")]
                log::info!("M27 evict index={i} sample={f}");
                #[cfg(target_os = "android")]
                {
                    let references = owners.get_mut(&Arc::as_ptr(&entry.tile)).unwrap();
                    *references -= 1;
                    if *references > 0 {
                        continue;
                    }
                }
                used -= entry.tile.bytes;
            }
            if let Some(base) = folder.cache.get_mut(&(i, 0)) {
                base.done &= !(1 << batch);
            }
        }
    }

    #[cfg(all(target_os = "android", not(feature = "mobile")))]
    pub fn balance(&mut self, other: &mut Self) {
        if self.changed || other.changed {
            self.changed = false;
            other.changed = false;
            Self::trim(&mut [self, other], platform::cache_budget());
            #[cfg(feature = "startup-test")]
            {
                let mut unique = std::collections::HashSet::new();
                let bytes: u64 = [&*self, &*other]
                    .into_iter()
                    .flat_map(|g| g.parents.iter().chain([&g.folder]))
                    .flat_map(|folder| folder.cache.values())
                    .filter(|entry| unique.insert(Arc::as_ptr(&entry.tile)))
                    .map(|entry| entry.tile.bytes)
                    .sum();
                log::info!("M27 combined bytes={bytes} unique={}", unique.len());
            }
            self.pump();
            other.pump();
        }
    }
    pub fn upload(&mut self, g: &mut gpu::Gpu) {
        if self.renderer.is_none() {
            trace!("grid_pipeline_begin");
            #[cfg(windows)]
            {
                self.renderer = Some(Renderer::new(&g.device, &g.queue, g.target().format));
            }
            #[cfg(target_os = "android")]
            {
                self.renderer = Some(g.grid.clone());
            }
            trace!("grid_pipeline");
            self.budget = platform::cache_budget().clamp(128 << 20, 768 << 20);
            #[cfg(feature = "bench")]
            if let Some(mib) = std::env::var("GRID_CACHE_MIB")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
            {
                self.budget = self.budget.min(mib.clamp(1, 768) << 20)
            }
            trace!("budget={} workers={}", self.budget, self.workers);
        }
        if self.pending.is_empty() {
            return;
        }
        let limit = if self.press.is_some() { 1 } else { 4 };
        let mut bytes = 0u64;
        for _ in 0..limit {
            if bytes >= 16 << 20 {
                break;
            }
            let Some(mut b) = self.pending.pop_front() else {
                break;
            };
            let (i, f) = b.key;
            let index = b.end - b.items.len();
            if b.job.stopped()
                || b.size != self.size(i)
                || !self.wanted.contains(&(i, batch_start(index)))
            {
                self.active.remove(&b.key);
                continue;
            }
            let renderer = self.renderer.as_mut().unwrap();
            let size = b.size;
            let item = b.items.pop_front().unwrap();
            #[cfg(feature = "startup-test")]
            if matches!(item, Data::Shared(..) | Data::Video(_)) {
                log::info!(
                    "M27 insert index={i} sample={index} width={} shared={} slot={}",
                    size[0],
                    matches!(item, Data::Shared(..)),
                    self.proxy.slot
                );
            }
            #[cfg(target_os = "android")]
            if let Data::Mosaic(_, parts) = &item {
                log::info!(
                    "Thumbnail mosaic index={i} videos={}",
                    parts.iter().filter(|p| matches!(p, Data::Video(_))).count()
                );
            }
            bytes += match &item {
                #[cfg(windows)]
                Data::Video(p) => p.upload_bytes(),
                #[cfg(target_os = "android")]
                Data::Video(_) | Data::Shared(..) => 0,
                Data::Content(Output::Scene(_, s), _) => s
                    .quads
                    .iter()
                    .filter_map(|(_, p, _)| p.as_ref())
                    .map(|p| p.len() as u64)
                    .sum(),
                Data::Content(Output::Model(_), _) => 16 << 20,
                Data::Mosaic(..) => 16 << 20,
                Data::Miss => 0,
            };
            let c = match item {
                #[cfg(target_os = "android")]
                Data::Shared(tile, video, size) => Some(Cached {
                    tile,
                    video,
                    size,
                    failed: false,
                    retry: None,
                    done: 0,
                }),
                Data::Video(p) => Some(Cached {
                    #[cfg(windows)]
                    tile: renderer.upload(&p),
                    #[cfg(target_os = "android")]
                    tile: Arc::new(video_tile(renderer, &p)),
                    video: true,
                    failed: false,
                    retry: None,
                    done: 0,
                    size,
                }),
                Data::Content(o, failed) => Some(Cached {
                    #[cfg(windows)]
                    tile: renderer.tile(&g.thumbnail(o, size), size),
                    #[cfg(target_os = "android")]
                    tile: Arc::new(renderer.tile(&g.thumbnail(o, size), size)),
                    failed,
                    #[cfg(target_os = "android")]
                    retry: {
                        let transient = failed
                            && video(&self.folder.files[i].path)
                            && self.proxy.gate.playing();
                        let failure = if transient {
                            gallery::schedule::Failure::Transient
                        } else {
                            b.failure
                        };
                        let repeated = self
                            .folder
                            .cache
                            .get(&(i, 0))
                            .is_some_and(|c| c.failed && c.covers(size));
                        failure.retry_delay(repeated).map(|d| Instant::now() + d)
                    },
                    #[cfg(windows)]
                    retry: if failed
                        && !self.folder.files[i].dir
                        && thumbnails::video_extension(&ext(&self.folder.files[i].path))
                    {
                        let repeated = self
                            .folder
                            .cache
                            .get(&(i, 0))
                            .is_some_and(|c| c.failed && c.covers(size));
                        gallery::schedule::Failure::Transient
                            .retry_delay(repeated)
                            .map(|d| Instant::now() + d)
                    } else {
                        None
                    },
                    video: false,
                    done: 0,
                    size,
                }),
                Data::Mosaic(path, parts) => Some(Cached {
                    #[cfg(windows)]
                    tile: mosaic(g, renderer, &path, size, parts),
                    #[cfg(target_os = "android")]
                    tile: Arc::new(mosaic(g, renderer, &path, size, parts)),
                    video: false,
                    failed: false,
                    retry: None,
                    done: 0,
                    size,
                }),
                Data::Miss => None,
            };
            if let Some(c) = c {
                #[cfg(target_os = "android")]
                if c.video {
                    log::info!(
                        "Thumbnail index={i} sample={index} pts_us={} size={}x{}",
                        c.tile.pts,
                        size[0],
                        size[1]
                    );
                }
                trace!(
                    "tile index={i} sample={index} fallback={} video={} pts={} bytes={}",
                    c.failed, c.video, c.tile.pts, c.tile.bytes
                );

                #[cfg(target_os = "android")]
                if !c.failed
                    && let Some(key) = self.folder.files[i].cover(index, self.options.frames)
                {
                    // A weak index shares versioned samples without extending
                    // the lifetime or the bounded budgets of the two Grids.
                    let mut cache = self.proxy.covers.tiles.lock().unwrap();
                    cache.retain(|_, entry| entry.tile.strong_count() != 0);
                    cache.insert(
                        key,
                        SharedTile {
                            tile: Arc::downgrade(&c.tile),
                            video: c.video,
                            size: c.size,
                        },
                    );
                }
                self.folder.cache.insert((i, index), c);
            }
            if f > 0
                && index.is_multiple_of(BATCH)
                && let Some(base) = self.folder.cache.get_mut(&(i, 0))
            {
                base.done |= 1 << batch_start(index);
            }
            if b.items.is_empty() {
                self.active.remove(&b.key);
            } else {
                self.pending.push_front(b);
                if index.is_multiple_of(BATCH) {
                    break;
                }
            }
        }
        #[cfg(all(target_os = "android", not(feature = "mobile")))]
        {
            self.changed = true;
        }
        let budget = self.budget;
        Self::trim(&mut [self], budget);
        self.pump()
    }
    fn choose_frames(&mut self) {
        #[cfg(target_os = "android")]
        let previous = self.shown.clone();
        self.shown.clear();
        let mut animated = false;
        for i in self.range() {
            if let Some(c) = self.folder.cache.get(&(i, 0)) {
                let mut f = 0;
                if c.video
                    && (1..self.options.frames).any(|f| self.folder.cache.contains_key(&(i, f)))
                {
                    animated = true;
                    if self.folder.cache.contains_key(&(i, self.frame)) {
                        f = self.frame
                    }
                }
                #[cfg(target_os = "android")]
                if c.video && previous.get(&i) != Some(&f) {
                    log::info!(
                        "Thumbnail show index={i} sample={f} pts_us={}",
                        self.folder.cache[&(i, f)].tile.pts
                    );
                }
                self.shown.insert(i, f);
            }
        }
        if animated {
            self.rotate
                .get_or_insert_with(|| Instant::now() + self.options.interval);
        } else {
            self.rotate = None
        }
    }
    pub fn draw(&mut self, g: &mut gpu::Gpu, view: &wgpu::TextureView, w: &impl Ui) {
        let mut enc = g.device.create_command_encoder(&Default::default());
        self.choose_frames();
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(gpu::attachment(view))],
                ..Default::default()
            });
            self.renderer.as_ref().unwrap().draw(
                &mut pass,
                self.screen,
                self.options.n,
                self.folder.pos,
                self.shown
                    .iter()
                    .map(|(&i, &f)| -> (usize, &Tile) { (i, &self.folder.cache[&(i, f)].tile) }),
            );
        }
        self.draw_selection(g, &mut enc, view, w.scale_factor());
        g.queue.submit([enc.finish()]);
        self.draw_tree(g, view, w);
    }
    pub fn presented(&self, w: &impl Ui) {
        #[cfg(feature = "startup-test")]
        log::info!(
            "M27 cache bytes={} budget={} active={} pending={} visible={} rows={} page={} slot={}",
            self.cache_bytes(),
            self.budget,
            self.active.len(),
            self.pending.len(),
            self.shown.len(),
            self.options.n,
            self.folder.pos,
            self.proxy.slot
        );
        #[cfg(target_os = "android")]
        log::info!(
            "Grid path={} n={} page={} visible={} selected={} tree={} cached={} bytes={} budget={} frame={} slot={}",
            self.folder.path.display(),
            self.options.n,
            self.folder.pos,
            self.shown.len(),
            self.selection.count,
            self.tree_open(),
            self.folder.cache.len(),
            self.cache_bytes(),
            self.budget,
            self.frame,
            self.proxy.slot
        );
        trace!(
            "grid page={} visible={} total={} frame={} cached={} idle={}",
            self.folder.pos,
            self.shown.len(),
            self.range().len(),
            self.frame,
            self.folder.cache.len(),
            self.active.is_empty()
        );
        if !self.pending.is_empty() {
            w.request_redraw()
        }
    }
    pub fn tick(&mut self, now: Instant, w: &impl Ui) -> Option<Instant> {
        if !self.visible {
            return None;
        }
        if self.notice.is_some_and(|t| t <= now) {
            self.notice = None;
            w.request_redraw();
        }
        self.notice.into_iter().chain(self.tick_grid(now, w)).min()
    }
    fn tick_grid(&mut self, now: Instant, w: &impl Ui) -> Option<Instant> {
        #[cfg(feature = "bench")]
        if let Some(start) = self.drive {
            self.navigate(0.5 + 0.499 * (start.elapsed().as_secs_f32() * 5.).cos(), w);
            w.request_redraw();
        }
        if self.rotate.is_some_and(|t| t <= now) {
            #[cfg(feature = "startup-test")]
            log::info!("M27 rotate");
            self.frame = (self.frame + 1) % self.options.frames;
            self.rotate = None;
            self.replan();
            w.request_redraw()
        }
        if self.folder.files.is_empty() {
            return None;
        }
        if now >= self.check && !self.checking {
            self.pump();
            self.check = now + Duration::from_secs(2);
            let files: Vec<_> = self
                .range()
                .map(|i| {
                    let e = &self.folder.files[i];
                    (i, e.path.clone(), e.stamp)
                })
                .collect();
            let id = self.folder.id;
            #[cfg(target_os = "android")]
            let folder = self.folder.path.clone();
            #[cfg(target_os = "android")]
            let cancel = self.scan_cancel.clone();
            let proxy = self.proxy.clone();
            self.checking = self
                .tx
                .try_send(Box::new(move || {
                    #[cfg(target_os = "android")]
                    if source::relative(&folder).is_some() {
                        let mut changes = vec![];
                        if let Ok(remote) = entries(&folder, &cancel) {
                            let metadata: HashMap<_, _> =
                                remote.into_iter().map(|e| (e.path, e.stamp)).collect();
                            for (i, p, t) in files {
                                let new = metadata.get(&p).copied().flatten();
                                if t != new {
                                    changes.push((i, new));
                                }
                            }
                        }
                        return send(&proxy, Reply::Check(id, changes));
                    }
                    let changes = files
                        .into_iter()
                        .filter_map(|(i, p, t)| {
                            let new = stamp(&p);
                            (t != new).then_some((i, new))
                        })
                        .collect::<Vec<_>>();
                    send(&proxy, Reply::Check(id, changes))
                }))
                .is_ok();
        }
        if self.checking {
            return self.rotate;
        }
        Some(self.rotate.map_or(self.check, |r| r.min(self.check)))
    }
    pub fn resize(&mut self, screen: [u32; 2]) {
        if self.screen != screen {
            self.screen = screen;
            for j in self.active.values() {
                j.cancel()
            }
            self.replan()
        }
    }
    pub fn zoom(&mut self, action: app::Zoom, w: &impl Ui) {
        let n = match action {
            app::Zoom::Step(y) if y > 0. => (self.options.n - 1).max(2),
            app::Zoom::Step(y) if y < 0. => (self.options.n + 1).min(4),
            app::Zoom::Step(_) => return,
            app::Zoom::Default => 2,
        };
        if n == self.options.n {
            return;
        }
        #[cfg(feature = "mobile")]
        self.columns(n, w);
        #[cfg(not(feature = "mobile"))]
        {
            self.options.n = n;
            self.relayout(w);
        }
    }
    fn relayout(&mut self, w: &impl Ui) {
        self.press = None;
        for folder in self.parents.iter_mut().chain([&mut self.folder]) {
            #[cfg(not(feature = "mobile"))]
            {
                folder.pos = (folder.anchor / self.options.count()) as f32;
            }
            // A large cover can outlive batches sampled in a smaller layout.
            let stale: Vec<_> = folder
                .cache
                .iter()
                .filter_map(|(&(i, f), c)| {
                    (f != 0 && !c.covers(self.options.size(self.screen, i)))
                        .then_some((i, batch_start(f)))
                })
                .collect();
            for (i, batch) in stale {
                if let Some(base) = folder.cache.get_mut(&(i, 0)) {
                    base.done &= !(1 << batch);
                }
            }
        }
        for j in self.active.values() {
            j.cancel();
        }
        self.replan();
        w.request_redraw()
    }
    fn navigate(&mut self, p: f32, w: &impl Ui) {
        #[cfg(not(feature = "mobile"))]
        let last = (self.folder.files.len().saturating_sub(1) / self.count()) as f32;
        #[cfg(feature = "mobile")]
        let last = mobile::limit(self.folder.files.len(), self.options.n);
        let next = p.clamp(0., last);
        if next == self.folder.pos {
            return;
        }
        let old = self.range();
        self.backward = next < self.folder.pos;
        self.folder.pos = next;
        self.folder.anchor = next.round() as usize * self.count();
        if self.range() != old {
            self.replan();
            self.check = Instant::now()
        }
        w.request_redraw()
    }
    pub fn turn(&mut self, dir: i32, w: &impl Ui) {
        #[cfg(feature = "startup-test")]
        log::info!("M27 turn dir={dir}");
        self.press = None;
        #[cfg(feature = "mobile")]
        if dir == 0 {
            if self.folder.pos.fract() != 0. {
                self.replan();
            }
            return;
        }
        self.navigate(self.folder.pos.round() + dir as f32, w)
    }
    pub fn leave(&mut self) {
        if let Some(d) = &mut self.press {
            d.moved = true
        }
    }
    pub fn motion(&mut self, p: (f32, f32), w: &impl Ui) {
        if let Some(d) = &mut self.press {
            d.moved |= (p.0 - d.origin.0).hypot(p.1 - d.origin.1) > 5. * w.scale_factor();
            if d.moved {
                let page = d.page + (d.origin.1 - p.1) / self.screen[1] as f32;
                self.navigate(page, w)
            }
        }
    }
    fn hit(&self, p: (f32, f32)) -> Option<usize> {
        #[cfg(all(target_os = "android", not(feature = "mobile")))]
        if self.options.sphere {
            return self.wall_cell(p);
        }
        #[cfg(feature = "mobile")]
        {
            // Android permits a resting position between pages.
            let height = self.screen[1] as f32;
            let y = p.1 + height * self.folder.pos;
            let start = (y / height).floor() as usize * self.count();
            cell_at(
                self.screen,
                self.options.n,
                start..(start + self.count()).min(self.folder.files.len()),
                (p.0, y % height),
            )
        }
        #[cfg(not(feature = "mobile"))]
        cell_at(self.screen, self.options.n, self.range(), p)
    }
    pub fn click(
        &mut self,
        p: (f32, f32),
        down: bool,
        mods: Modifiers,
        w: &impl Ui,
    ) -> Option<Open> {
        if down {
            self.press = Some(Press {
                origin: p,
                page: self.folder.pos,
                moved: false,
            });
            return None;
        }
        let d = self.press.take()?;
        if d.moved || (d.origin.0 - p.0).hypot(d.origin.1 - p.1) > 5. * w.scale_factor() {
            self.turn(0, w);
            return None;
        }
        let i = self.hit(p)?;
        if self.hit(d.origin) != Some(i) {
            return None;
        }
        #[cfg(target_os = "android")]
        log::info!(
            "Hit x={:.1} y={:.1} index={i} path={} grip={}",
            p.0,
            p.1,
            self.folder.files[i].path.display(),
            mods.ctrl
        );
        self.folder.anchor = i;
        let selecting = !self.selection.is_empty();
        #[cfg(target_os = "android")]
        let selecting = selecting && !self.options.sphere;
        if mods.ctrl || mods.shift || selecting {
            self.selection.click(&self.folder.files, i, mods.shift);
            w.request_redraw();
            return None;
        }
        let e = &self.folder.files[i];
        let path = e.path.clone();
        if e.dir {
            self.scan(path);
            return None;
        }
        let f = *self.shown.get(&i)?;
        let c = self.folder.cache.get(&(i, f))?;
        #[cfg(target_os = "android")]
        if video(&path) && self.proxy.gate.playing() {
            log::info!("Video busy, keeping Grid");
            return None;
        }
        #[cfg(target_os = "android")]
        let start = video(&path).then(|| {
            let pts = c.tile.pts.max(0);
            log::info!("Thumbnail click index={i} sample={f} pts_us={pts}");
            gallery::Start::At(Duration::from_micros(pts as u64))
        });
        #[cfg(windows)]
        let start = c.video.then_some(gallery::Start::Frame {
            pts: c.tile.pts,
            audio_origin_us: (c.tile.audio_origin != i64::MIN).then_some(c.tile.audio_origin),
        });
        trace!("click index={i} sample={f} pts={}", c.tile.pts);
        #[cfg(windows)]
        let failed = c.failed;
        #[cfg(target_os = "android")]
        let failed = c.failed && start.is_none() && source::relative(&path).is_none();
        self.serial += 1;
        self.suspend();
        Some(Open {
            path,
            start,
            failed,
        })
    }
    fn suspend(&mut self) {
        #[cfg(target_os = "android")]
        {
            self.scan_cancel.store(true, Ordering::Relaxed);
            self.scan_cancel = Arc::default();
        }
        self.visible = false;
        self.press = None;
        self.rotate = None;
        self.replan();
        self.shown.clear()
    }
    pub fn back(&mut self, w: &impl Ui) -> bool {
        if let Some(parent) = self.parents.pop() {
            self.serial += 1;
            self.suspend();
            self.selection = Default::default();
            self.folder = parent;
            self.resume(w);
            true
        } else {
            false
        }
    }
    pub fn resume(&mut self, w: &impl Ui) {
        self.visible = true;
        self.returning = false;
        self.check = Instant::now();
        self.replan();
        w.request_redraw()
    }
}
impl Drop for Grid {
    fn drop(&mut self) {
        #[cfg(target_os = "android")]
        {
            self.scan_cancel.store(true, Ordering::Relaxed);
            log::info!(
                "Grid release jobs={} cache_bytes={}",
                self.active.len(),
                self.cache_bytes()
            );
        }
        for j in self.active.values() {
            j.cancel()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn touch_scroll_animates_visible_rows_after_release() {
        let covers = mobile_plan(7.15, 2, 40, PREVIEWS, true);
        assert!(covers.iter().all(|&(_, f)| f == 0));
        let settled = mobile_plan(7.15, 2, 40, PREVIEWS, false);
        assert!(settled.starts_with(&covers));
        for f in [1, 4, 7] {
            let rows = settled.iter().filter_map(|&(i, k)| (k == f).then_some(i));
            assert!(rows.eq(28..34));
        }
        assert_eq!(
            mobile_plan(1., 2, 8, PREVIEWS, false),
            plan(1., 4, 8, PREVIEWS)
        );
        let last = mobile_plan(0.5, 2, 5, PREVIEWS, false);
        assert!(last.contains(&(4, 1)));
        assert!(last.iter().all(|&(i, f)| i < 5 && (f == 0 || i >= 2)));
    }
    #[test]
    fn hit_testing_uses_drawn_edges_and_skips_empty_slots() {
        let hit = |x, y| cell_at([2560, 1600], 3, 9..14, (x, y));
        assert_eq!(hit(852., 532.), Some(9));
        assert_eq!(hit(853., 533.), Some(13));
        assert_eq!(hit(1707., 533.), None);
        assert_eq!(hit(853., 1067.), None);
        assert_eq!(hit(-1., 0.), None);
        assert_eq!(cell_at([2560, 1600], 4, 16..32, (2559., 1599.)), Some(31));
    }
    #[test]
    fn every_dynamic_sample_belongs_to_a_scheduled_batch() {
        let planned = plan(0., 4, 1, PREVIEWS);
        for f in 0..PREVIEWS {
            let start = batch_start(f);
            assert!(planned.contains(&(0, start)));
            assert_eq!(f == 0, start == 0);
            assert!(f - start < BATCH);
        }
    }
}
