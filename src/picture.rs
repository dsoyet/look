use super::*;
use image::{
    AnimationDecoder, DynamicImage, Frames, ImageDecoder, ImageReader,
    codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder},
};
use std::ffi::{CString, c_char, c_void};
fn raw(e: &str) -> bool {
    matches!(
        e,
        "cr2"
            | "cr3"
            | "nef"
            | "arw"
            | "raf"
            | "orf"
            | "rw2"
            | "dng"
            | "pef"
            | "srw"
            | "raw"
            | "nrw"
    )
}
pub fn supported(e: &str) -> bool {
    raw(e)
        || matches!(
            e,
            "jpg"
                | "jpeg"
                | "jpe"
                | "jfif"
                | "png"
                | "apng"
                | "bmp"
                | "gif"
                | "webp"
                | "tif"
                | "tiff"
                | "ico"
                | "avif"
                | "heic"
                | "heif"
                | "svg"
        )
}
pub fn single(v: View, p: Pic) -> Scene {
    let mut s = Scene::default();
    s.pic(v.fit(p.width() as _, p.height() as _), p);
    s
}
fn raster(r: impl BufRead + Seek) -> Result<Pic> {
    let mut d = ImageReader::new(r).with_guessed_format()?.into_decoder()?;
    ensure!(d.total_bytes() <= 768 << 20, "Image too large");
    let orientation = d
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut im = DynamicImage::from_decoder(d)?;
    im.apply_orientation(orientation);
    Ok(Arc::new(im.into_rgba8()))
}
pub fn decode(bytes: &[u8], e: &str) -> Result<Pic> {
    if e != "svg" {
        return raster(Cursor::new(bytes));
    }
    svg(bytes, None)
}
fn svg(bytes: &[u8], target: Option<View>) -> Result<Pic> {
    use resvg::{tiny_skia, usvg};
    let mut opt = usvg::Options::default();
    opt.image_href_resolver.resolve_string = Box::new(|_, _| None);
    opt.fontdb_mut().load_system_fonts();
    let tree = usvg::Tree::from_data(bytes, &opt)?;
    let size = tree.size();
    let max = 4096. / size.width().max(size.height());
    let k = target.map_or(max, |v| {
        (v.w / size.width()).max(v.h / size.height()).min(max)
    });
    let mut pix = tiny_skia::Pixmap::new(
        (size.width() * k).ceil() as _,
        (size.height() * k).ceil() as _,
    )
    .context("Empty SVG")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(k, k),
        &mut pix.as_mut(),
    );
    let mut out = RgbaImage::new(pix.width(), pix.height());
    for (p, c) in out.pixels_mut().zip(pix.pixels()) {
        let c = c.demultiply();
        p.0 = [c.red(), c.green(), c.blue(), c.alpha()]
    }
    Ok(Arc::new(out))
}
fn embedded(path: &Path, j: &Job) -> Result<Pic> {
    let b = limited(File::open(path)?, 384 << 20)?;
    let mut best = None;
    let mut size = 0;
    for (i, _) in b
        .windows(3)
        .enumerate()
        .filter(|(_, s)| *s == [255, 216, 255])
        .take(128)
    {
        if j.stopped() {
            anyhow::bail!("Cancelled")
        }
        if let Ok((w, h)) = ImageReader::with_format(Cursor::new(&b[i..]), image::ImageFormat::Jpeg)
            .into_dimensions()
        {
            let area = w as u64 * h as u64;
            if area > size
                && area <= 160000000
                && let Ok(p) = decode(&b[i..], "jpg")
            {
                best = Some(p);
                size = area
            }
        }
    }
    best.context("Missing JPEG preview")
}
unsafe extern "C" {
    fn still(
        p: *const c_char,
        ctx: *mut c_void,
        alloc: extern "C" fn(*mut c_void, i32, i32, i32) -> *mut u8,
    ) -> bool;
}
fn native(path: &Path) -> Result<Pic> {
    extern "C" fn alloc(ctx: *mut c_void, w: i32, h: i32, a: i32) -> *mut u8 {
        let out = unsafe { &mut *ctx.cast::<(RgbaImage, i32)>() };
        *out = (RgbaImage::new(w as _, h as _), a);
        out.0.as_mut_ptr()
    }
    let mut out = (RgbaImage::new(0, 0), 0i32);
    let p = CString::new(format!("file:{}", path.display()))?;
    ensure!(
        unsafe { still(p.as_ptr(), (&raw mut out).cast(), alloc) },
        "Decode failed"
    );
    use image::imageops::*;
    Ok(Arc::new(match out.1.rem_euclid(360) {
        90 => rotate90(&out.0),
        180 => rotate180(&out.0),
        270 => rotate270(&out.0),
        _ => out.0,
    }))
}
fn animation(path: &Path) -> Result<Option<Frames<'static>>> {
    let f = BufReader::new(File::open(path)?);
    let frames = match ext(path).as_str() {
        "gif" => GifDecoder::new(f)?.into_frames(),
        "webp" => {
            let d = WebPDecoder::new(f)?;
            if !d.has_animation() {
                return Ok(None);
            }
            d.into_frames()
        }
        "png" | "apng" => {
            let d = PngDecoder::new(f)?;
            if !d.is_apng()? {
                return Ok(None);
            }
            d.apng()?.into_frames()
        }
        _ => return Ok(None),
    };
    Ok(Some(frames))
}
// Single speculative still, keyed by file identity metadata. Never hold a
// file open between viewers or queue work behind an in-flight prefetch.
struct Cached {
    path: PathBuf,
    stamp: (std::time::SystemTime, u64),
    large: Option<region::Large>,
    pic: Pic,
}
static NEXT: Mutex<Option<Cached>> = Mutex::new(None);
static BUSY: AtomicBool = AtomicBool::new(false);
fn stamp(path: &Path) -> Option<(std::time::SystemTime, u64)> {
    let m = fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}
pub fn clear() {
    NEXT.lock().unwrap().take();
}
pub fn prefetch(path: &Path, j: &Arc<Job>) {
    let e = ext(path);
    if !matches!(e.as_str(), "jpg" | "jpeg" | "png") || BUSY.swap(true, Ordering::Relaxed) {
        return;
    }
    let path = path.to_owned();
    let j = j.clone();
    std::thread::spawn(move || {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                BUSY.store(false, Ordering::Relaxed)
            }
        }
        let _reset = Reset;
        let Some(stamp) = stamp(&path) else { return };
        if j.stopped() || stamp.1 > 128 << 20 {
            return;
        }
        let v = *j.view.lock().unwrap();
        let Ok(None) = animation(&path) else { return };
        let (large, pic) = match region::Large::open(&path, &e, v, &j) {
            Ok(Some((state, pic))) => (Some(state), pic),
            Ok(None) => {
                let Ok((w, h)) = image::image_dimensions(&path) else {
                    return;
                };
                if w as u64 * h as u64 > 10_000_000 {
                    return;
                }
                let Ok(file) = File::open(&path) else { return };
                let Ok(pic) = raster(BufReader::new(file)) else {
                    return;
                };
                (None, pic)
            }
            Err(_) => return,
        };
        let mut next = NEXT.lock().unwrap();
        if !j.stopped() && pic.len() <= 40 << 20 {
            *next = Some(Cached {
                path,
                stamp,
                large,
                pic,
            });
        }
    });
}
pub struct Picture {
    path: PathBuf,
    frames: Option<Frames<'static>>,
    large: Option<region::Large>,
    pic: Pic,
    tick: u64,
    delay: Option<Duration>,
}
impl Picture {
    pub fn new(path: &Path, e: &str, j: &Job) -> Result<Self> {
        let next = if j.thumbnail {
            None
        } else {
            NEXT.lock().unwrap().take()
        };
        if let Some(c) = next
            && path == c.path
            && stamp(path) == Some(c.stamp)
        {
            trace!("prefetch_hit");
            return Ok(Self {
                path: c.path,
                frames: None,
                large: c.large,
                pic: c.pic,
                tick: u64::MAX,
                delay: None,
            });
        }
        let frames = animation(path)?;
        let mut large = None;
        let v = *j.view.lock().unwrap();
        let pic = if frames.is_some() {
            Arc::new(RgbaImage::new(1, 1))
        } else if let Ok(Some((state, pic))) = region::Large::open(path, e, v, j) {
            large = Some(state);
            pic
        } else if raw(e) {
            embedded(path, j).or_else(|_| raster(BufReader::new(File::open(path)?)))?
        } else if e == "ico" {
            // Some encoders embed RGB PNGs that the strict ICO decoder rejects.
            raster(BufReader::new(File::open(path)?)).or_else(|_| native(path))?
        } else if e == "svg" {
            svg(
                &limited(File::open(path)?, 32 << 20)?,
                j.thumbnail.then_some(v),
            )?
        } else if matches!(e, "heic" | "heif" | "avif") {
            native(path)?
        } else {
            raster(BufReader::new(File::open(path)?))?
        };
        Ok(Self {
            path: path.to_owned(),
            frames,
            large,
            pic,
            tick: u64::MAX,
            delay: None,
        })
    }
    pub fn scene(&mut self, v: View, j: &Job) -> Result<Scene> {
        if let Some(large) = &mut self.large {
            return large.scene(v, self.pic.clone(), j);
        }
        if self.tick != v.tick
            && let Some(f) = &mut self.frames
        {
            let frame = if let Some(item) = f.next() {
                item?
            } else if self.tick == 0 && v.tick == 1 {
                self.frames = None;
                self.delay = None;
                return Ok(single(v, self.pic.clone()));
            } else {
                *f = animation(&self.path)?.context("Animation changed")?;
                f.next().context("No frames")??
            };
            let (n, d) = frame.delay().numer_denom_ms();
            self.delay = Some(Duration::from_millis((n / d.max(1)).max(10) as _));
            self.pic = Arc::new(frame.into_buffer());
            self.tick = v.tick;
        }
        let mut s = single(v, self.pic.clone());
        s.delay = self.delay;
        Ok(s)
    }
}
