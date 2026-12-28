#![cfg_attr(not(feature = "bench"), windows_subsystem = "windows")]
#[cfg(feature = "bench")]
static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
macro_rules! trace {
    ($($arg:tt)*) => {
        #[cfg(feature="bench")]
        {
            // Gallery logs to the same pipe from C++. Send one complete line per write.
            let line=format!("us={} {}\n",crate::START.elapsed().as_micros(),format_args!($($arg)*));
            let _=std::io::Write::write_all(&mut std::io::stderr().lock(),line.as_bytes());
        }
    }
}
mod app;
mod archive;
mod audio;
mod document;
mod gpu;
mod grid;
mod model;
mod pdf;
mod picture;
mod region;
mod table;
mod text;
#[cfg(feature = "bench")]
mod timing;
use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Cursor, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use winit::event_loop::EventLoopProxy;

fn main() -> Result<()> {
    trace!(
        "entry unix_us={}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_micros()
    );
    let path = std::env::args_os()
        .nth(1)
        .context("Usage: preview <file> [--fullscreen]")?;
    let path = std::path::absolute(path)?;
    let options = path.is_dir().then(grid::Options::parse).transpose()?;
    app::run(
        path,
        options.is_some() || std::env::args_os().skip(2).any(|s| s == "--fullscreen"),
        options,
    )
}
fn ext(p: &Path) -> String {
    p.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

fn video(path: &Path) -> bool {
    let e = ext(path);
    gallery::thumbnails::video_extension(&e) && !matches!(e.as_str(), "ogg" | "ts" | "mts")
}

fn identify(path: &Path, data: Option<&[u8]>) -> Result<Option<String>> {
    let e = ext(path);
    if picture::supported(&e)
        || archive::supported(&e)
        || matches!(
            e.as_str(),
            "cbz"
                | "cbr"
                | "pdf"
                | "docx"
                | "odt"
                | "xlsx"
                | "ods"
                | "pptx"
                | "odp"
                | "mp3"
                | "flac"
                | "wav"
                | "aac"
                | "m4a"
                | "ogg"
                | "opus"
                | "wma"
                | "glb"
        )
    {
        return Ok(Some(e));
    }
    let mut buf = Vec::new();
    let b = if let Some(bytes) = data {
        &bytes[..bytes.len().min(8192)]
    } else {
        File::open(path)?.take(8192).read_to_end(&mut buf)?;
        &buf[..]
    };
    let kind = if b.starts_with(b"%PDF-") {
        "pdf"
    } else if b.starts_with(b"PK\x03\x04") || b.starts_with(b"PK\x05\x06") {
        "zip"
    } else if b.starts_with(b"Rar!\x1a\x07") {
        "rar"
    } else if b.starts_with(b"7z\xbc\xaf\x27\x1c") {
        "7z"
    } else if b.starts_with(b"\x1f\x8b") {
        "gz"
    } else if b.get(257..262) == Some(b"ustar") {
        "tar"
    } else if b.starts_with(b"fLaC") {
        "flac"
    } else if b.starts_with(b"OggS") {
        "ogg"
    } else if b.starts_with(b"ID3") {
        "mp3"
    } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WAVE") {
        "wav"
    } else if let Ok(fmt) = image::guess_format(b)
        && let Some(&suffix) = fmt.extensions_str().first()
        && picture::supported(suffix)
    {
        suffix
    } else if data.is_none() && gallery::thumbnails::video_header(path) {
        "video"
    } else if matches!(
        e.as_str(),
        "md" | "markdown" | "mdown" | "obj" | "gltf" | "csv"
    ) || text::supported(&e)
    {
        return Ok(Some(e));
    } else if text::plausible(b) {
        "txt"
    } else {
        return Ok(None);
    };
    Ok(Some(kind.to_owned()))
}
fn local(root: &Path, uri: &str) -> Result<PathBuf> {
    let s = percent_encoding::percent_decode_str(uri).decode_utf8()?;
    ensure!(
        !s.contains(':')
            && Path::new(&*s).components().all(|c| matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )),
        "External reference"
    );
    let p = root.join(&*s).canonicalize()?;
    ensure!(
        p.starts_with(root.canonicalize()?) && p.is_file(),
        "External reference"
    );
    Ok(p)
}
fn limited(r: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut b = Vec::new();
    r.take(limit + 1).read_to_end(&mut b)?;
    ensure!(b.len() as u64 <= limit, "File exceeds preview limit");
    Ok(b)
}
type Pic = Arc<RgbaImage>;
type Rect = [f32; 4];
#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Kind {
    #[default]
    Document,
    Picture,
    Video,
    Audio,
    Slides,
    Table,
    Archive,
    Model,
}
#[derive(Clone, Copy)]
struct View {
    w: f32,
    h: f32,
    x: f32,
    y: f64,
    z: f32,
    width_fit: bool,
    actual: bool,
    page: usize,
    selected: usize,
    angles: [f32; 2],
    #[cfg(feature = "bench")]
    input: Option<Instant>,
    tick: u64,
    refine: bool,
}
impl View {
    fn same_view(self, other: Self) -> bool {
        (
            self.w,
            self.h,
            self.x,
            self.y,
            self.z,
            self.page,
            self.width_fit,
            self.actual,
        ) == (
            other.w,
            other.h,
            other.x,
            other.y,
            other.z,
            other.page,
            other.width_fit,
            other.actual,
        )
    }
    fn new(w: u32, h: u32) -> Self {
        Self {
            w: w as _,
            h: h as _,
            x: 0.,
            y: 0.,
            z: 1.,
            width_fit: false,
            actual: false,
            page: 0,
            selected: 0,
            angles: [0.; 2],
            #[cfg(feature = "bench")]
            input: None,
            tick: 0,
            refine: false,
        }
    }
    fn fit(&self, w: f32, h: f32) -> Rect {
        let k = if self.actual {
            1.
        } else {
            (self.w / w).min(self.h / h)
        } * self.z;
        let align = |t: f32| {
            if self.actual && self.z == 1. {
                t.round()
            } else {
                t
            }
        };
        [
            align((self.w - w * k) * 0.5 - self.x),
            align((self.h - h * k) * 0.5 - self.y as f32),
            w * k,
            h * k,
        ]
    }
    fn visible(&self, r: Rect) -> bool {
        r[0] < self.w && r[1] < self.h && r[0] + r[2] > 0. && r[1] + r[3] > 0.
    }
}
#[derive(Clone, Default, PartialEq, Eq, Hash)]
struct Span {
    value: String,
    color: u32,
    bold: bool,
    italic: bool,
    mono: bool,
}
impl Span {
    fn new(value: impl Into<String>, color: u32) -> Self {
        Self {
            value: value.into(),
            color,
            ..Default::default()
        }
    }
}
const INK: u32 = 0xe3e6ee;
const BLUE: u32 = 0x83caff;
struct Label {
    rect: Rect,
    size: f32,
    spans: Vec<Span>,
    wrap: bool,
}
#[derive(Default)]
struct Scene {
    layout: Option<pdf::Layout>,
    blocks: Option<Arc<document::Layout>>,
    quads: Vec<(Rect, Option<Pic>, u32)>,
    labels: Vec<Label>,
    #[cfg(feature = "bench")]
    input: Option<Instant>,
    height: f64,
    pages: usize,
    rows: usize,
    delay: Option<Duration>,
    refine: bool,
}
impl Scene {
    fn pic(&mut self, r: Rect, p: Pic) {
        self.quads.push((r, Some(p), 0xffffff))
    }
    fn fill(&mut self, r: Rect, color: u32) {
        self.quads.push((r, None, color))
    }
    fn label(&mut self, r: Rect, size: f32, spans: Vec<Span>) {
        self.labels.push(Label {
            rect: r,
            size,
            spans,
            wrap: false,
        })
    }
    fn error() -> Self {
        let mut s = Self::default();
        s.label(
            [24., 24., 500., 50.],
            19.,
            vec![Span::new("Preview unavailable", INK)],
        );
        s
    }
}
enum Event {
    DetectedVideo(u64),
    Grid(Box<grid::Message>),
    Video(gallery::State),
    Ready,
    Neighbors(PathBuf, Vec<PathBuf>),
    Member(u64, PathBuf, Vec<u8>),
}
enum Output {
    Scene(Kind, Scene),
    Model(model::Model),
}
// One active viewer plus one retiring decoder. A newer open replaces any
// pending request while an uninterruptible library call finishes.
type Work = Box<dyn FnOnce() + Send>;
fn schedule(mut work: Work) {
    static JOBS: Mutex<(usize, Option<Work>)> = Mutex::new((0, None));
    let mut state = JOBS.lock().unwrap();
    if state.0 == 2 {
        state.1 = Some(work);
        return;
    }
    state.0 += 1;
    drop(state);
    std::thread::spawn(move || {
        loop {
            work();
            let mut state = JOBS.lock().unwrap();
            if let Some(next) = state.1.take() {
                work = next
            } else {
                state.0 -= 1;
                break;
            }
        }
    });
}
struct Job {
    thumbnail: bool,
    audio: audio::Control,
    id: u64,
    proxy: EventLoopProxy<Event>,
    stop: Arc<AtomicBool>,
    view: Mutex<View>,
    out: Mutex<Option<Output>>,
    open: Mutex<Option<usize>>,
    wake: std::sync::mpsc::SyncSender<()>,
}
impl Job {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
    fn cancel(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.signal()
    }
    fn signal(&self) {
        let _ = self.wake.try_send(());
    }
    fn publish(&self, o: Output) {
        if self.stopped() {
            return;
        }
        if self.thumbnail {
            *self.out.lock().unwrap() = Some(o);
            return;
        }
        trace!("ready id={}", self.id);
        let notify = self.out.lock().unwrap().replace(o).is_none();
        if notify {
            let _ = self.proxy.send_event(Event::Ready);
        }
    }
    fn show(&self, k: Kind, s: Scene) {
        if !s.labels.is_empty() && !self.stopped() {
            gpu::prepare_fonts();
        }
        self.publish(Output::Scene(k, s))
    }
    fn start(
        id: u64,
        proxy: EventLoopProxy<Event>,
        path: PathBuf,
        data: Option<Vec<u8>>,
        view: View,
    ) -> Arc<Self> {
        let (wake, rx) = std::sync::mpsc::sync_channel(1);
        let job = Arc::new(Self {
            thumbnail: false,
            audio: Default::default(),
            id,
            proxy,
            stop: Default::default(),
            view: Mutex::new(view),
            out: Mutex::default(),
            open: Mutex::default(),
            wake,
        });
        let j = job.clone();
        schedule(Box::new(move || {
            if j.stopped() {
                return;
            }
            trace!("load id={}", j.id);
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| j.load(&path, data, rx)))
                .map_or(true, |r| r.is_err())
            {
                trace!("error id={}", j.id);
                j.show(Kind::Document, Scene::error());
            }
        }));
        job
    }
    fn load(
        &self,
        path: &Path,
        data: Option<Vec<u8>>,
        rx: std::sync::mpsc::Receiver<()>,
    ) -> Result<()> {
        let Some(e) = identify(path, data.as_deref())? else {
            ensure!(!self.thumbnail, "Unknown type");
            let v = *self.view.lock().unwrap();
            self.show(Kind::Document, grid::unavailable(path, v));
            return Ok(());
        };
        if e == "video" {
            ensure!(!self.thumbnail, "Video");
            let _ = self.proxy.send_event(Event::DetectedVideo(self.id));
            return Ok(());
        }
        let mut render: Box<dyn FnMut(View) -> Result<(Kind, Scene)> + '_> =
            if matches!(e.as_str(), "pdf" | "cbz" | "cbr") {
                let mut pdf = pdf::Pages::new(path, data, self, e != "pdf")?;
                Box::new(move |v| Ok((Kind::Document, pdf.scene(v, self)?)))
            } else if let Some(bytes) = data {
                if picture::supported(&e) {
                    let pic = picture::decode(&bytes, &e)?;
                    Box::new(move |v| Ok((Kind::Picture, picture::single(v, pic.clone()))))
                } else if matches!(e.as_str(), "md" | "markdown" | "mdown") {
                    let mut d = document::Document::default();
                    d.markdown(&text::decode(&bytes)?, None, self);
                    Box::new(move |v| d.scene(v))
                } else if archive::supported(&e) {
                    let mut a = archive::Archive::new(None, Some(bytes), self)?;
                    Box::new(move |v| Ok((Kind::Archive, a.scene(v, self)?)))
                } else {
                    let mut t = text::Source::new(Cursor::new(bytes), &e)?;
                    Box::new(move |v| Ok((Kind::Document, t.scene(v, self)?)))
                }
            } else if picture::supported(&e) {
                let mut p = picture::Picture::new(path, &e, self)?;
                Box::new(move |v| Ok((Kind::Picture, p.scene(v, self)?)))
            } else if archive::supported(&e) {
                let mut a = archive::Archive::new(Some(path), None, self)?;
                Box::new(move |v| Ok((Kind::Archive, a.scene(v, self)?)))
            } else {
                match e.as_str() {
                    "mp3" | "flac" | "wav" | "aac" | "m4a" | "ogg" | "opus" | "wma" => {
                        return audio::play(path, self, rx);
                    }
                    "obj" | "gltf" | "glb" => {
                        self.publish(Output::Model(model::load(path)?));
                        return Ok(());
                    }
                    "csv" | "xlsx" | "ods" => {
                        let mut t = table::Table::new(path, self)?;
                        Box::new(move |v| Ok((Kind::Table, t.scene(v, self)?)))
                    }
                    "md" | "markdown" | "mdown" | "docx" | "odt" | "pptx" | "odp" => {
                        let mut d = document::Document::new(path, self)?;
                        Box::new(move |v| d.scene(v))
                    }
                    _ => {
                        if self.thumbnail {
                            let mut bytes = vec![];
                            File::open(path)?.take(256 << 10).read_to_end(&mut bytes)?;
                            let mut t = text::Source::new(Cursor::new(bytes), &e)?;
                            let v = *self.view.lock().unwrap();
                            self.show(Kind::Document, t.scene(v, self)?);
                            return Ok(());
                        }
                        let mut t = text::Source::new(File::open(path)?, &e)?;
                        Box::new(move |v| Ok((Kind::Document, t.scene(v, self)?)))
                    }
                }
            };
        let mut refine = false;
        while !self.stopped() {
            let mut v = *self.view.lock().unwrap();
            v.refine = refine;
            let (k, s) = render(v)?;
            #[cfg(feature = "bench")]
            let s = Scene {
                input: if refine { None } else { v.input },
                ..s
            };
            let again = s.refine;
            if !self.stopped()
                && ((!refine && s.layout.is_none()) || self.view.lock().unwrap().same_view(v))
            {
                self.show(k, s);
            }
            if self.thumbnail {
                break;
            }
            refine = false;
            if again {
                // Debounce expensive upgrades, never block the UI or cancellation.
                refine = rx.recv_timeout(Duration::from_millis(55)).is_err();
            } else if rx.recv().is_err() {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_and_header_priority() -> Result<()> {
        for (path, bytes, expected) in [
            ("book.cbz", &b"PK\x03\x04"[..], Some("cbz")),
            ("book.cbr", b"Rar!\x1a\x07", Some("cbr")),
            ("book.txt", b"%PDF-1.6", Some("pdf")),
            ("book.dat", b"PK\x03\x04", Some("zip")),
            ("notes.dat", b"hello", Some("txt")),
            ("notes", b"hello", Some("txt")),
            ("binary.dat", b"\x00\x01", None),
        ] {
            assert_eq!(identify(Path::new(path), Some(bytes))?.as_deref(), expected);
        }
        Ok(())
    }

    #[test]
    fn local_assets_stay_inside_document_directory() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("assets");
        fs::create_dir(&root)?;
        fs::write(root.join("a b"), b"ok")?;
        fs::write(dir.path().join("private"), b"secret")?;
        assert!(local(&root, "a%20b").is_ok());
        for path in [
            "../private",
            "%2e%2e%5cprivate",
            "https://example.com",
            "C:/x",
            r"\\server\share",
        ] {
            assert!(local(&root, path).is_err())
        }
        assert!(limited(b"abcd".as_slice(), 3).is_err());
        Ok(())
    }
    #[test]
    fn original_pixels_are_aligned_on_odd_sized_windows() {
        let mut v = View::new(2133, 1333);
        v.actual = true;
        let [x, y, w, h] = v.fit(16000., 16000.);
        assert_eq!((x.fract(), y.fract(), w, h), (0., 0., 16000., 16000.));
    }
}
