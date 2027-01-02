use super::*;
use std::{
    collections::HashMap,
    ffi::{CString, c_char, c_void},
};
type Handle = *mut c_void;
#[cfg_attr(windows, link(name = "pdfium", kind = "raw-dylib"))]
#[cfg_attr(target_os = "android", link(name = "pdfium"))]
unsafe extern "system" {
    fn FPDF_InitLibrary();
    fn FPDF_LoadDocument(path: *const c_char, password: *const c_char) -> Handle;
    fn FPDF_LoadMemDocument64(bytes: *const u8, len: usize, password: *const c_char) -> Handle;
    fn FPDF_CloseDocument(doc: Handle);
    fn FPDF_GetPageCount(doc: Handle) -> i32;
    fn FPDF_GetPageSizeByIndex(doc: Handle, i: i32, w: *mut f64, h: *mut f64) -> i32;
    fn FPDF_LoadPage(doc: Handle, i: i32) -> Handle;
    fn FPDF_ClosePage(page: Handle);
    fn FPDFBitmap_CreateEx(w: i32, h: i32, format: i32, pixels: *mut u8, stride: i32) -> Handle;
    fn FPDFBitmap_Destroy(b: Handle);
    fn FPDF_RenderPageBitmap(
        b: Handle,
        page: Handle,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        rotation: i32,
        flags: i32,
    );
}
// PDFium calls from overlapping file jobs must be serialized.
static LOCK: Mutex<()> = Mutex::new(());
static INIT: std::sync::Once = std::sync::Once::new();
pub struct Pdf {
    doc: Handle,
    // PDFium borrows the memory through FPDF_CloseDocument.
    _bytes: Option<Vec<u8>>,
}
impl Drop for Pdf {
    fn drop(&mut self) {
        let _lock = LOCK.lock().unwrap();
        unsafe { FPDF_CloseDocument(self.doc) }
    }
}
impl Pdf {
    fn render(&self, i: usize, w: u32, h: u32, canvas: [u32; 2]) -> Result<Pic> {
        let mut pic = RgbaImage::from_pixel(canvas[0], canvas[1], image::Rgba([255; 4]));
        let _lock = LOCK.lock().unwrap();
        unsafe {
            let page = FPDF_LoadPage(self.doc, i as _);
            ensure!(!page.is_null(), "Bad page");
            let b = FPDFBitmap_CreateEx(
                canvas[0] as _,
                canvas[1] as _,
                4,
                pic.as_mut_ptr(),
                (4 * canvas[0]) as _,
            );
            if !b.is_null() {
                FPDF_RenderPageBitmap(
                    b,
                    page,
                    (canvas[0] as i32 - w as i32) / 2,
                    0,
                    w as _,
                    h as _,
                    0,
                    0x10,
                );
                FPDFBitmap_Destroy(b);
            }
            FPDF_ClosePage(page);
            ensure!(!b.is_null(), "Bitmap failed")
        }
        Ok(Arc::new(pic))
    }
}

enum PageSource {
    Pdf(Pdf),
    Comic(archive::Archive, Vec<usize>),
}

// Prefix sums of height/width ratios. H mode has a constant stride.
#[derive(Clone)]
pub struct Layout(Arc<Vec<f64>>);
impl Layout {
    fn count(&self) -> usize {
        self.0.len() - 1
    }
    fn ratio(&self, i: usize) -> f64 {
        self.0[i + 1] - self.0[i]
    }
    fn top(&self, v: View, i: usize) -> f64 {
        let units = if v.width_fit {
            self.0[i] * v.w as f64
        } else {
            i as f64 * v.h as f64
        };
        units * v.z as f64 + i as f64 * 12.
    }
    pub fn height(&self, v: View) -> f64 {
        self.top(v, self.count()) - 12.
    }
    fn page(&self, v: View) -> usize {
        let (mut lo, mut hi) = (0, self.count());
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            if self.top(v, mid) <= v.y {
                lo = mid
            } else {
                hi = mid
            }
        }
        lo
    }
    fn size(&self, v: View, i: usize) -> (f64, f64) {
        let h = self.top(v, i + 1) - self.top(v, i) - 12.;
        (h / self.ratio(i), h)
    }
    // A previous comic page can acquire its true height during prefetch.
    pub fn relocate(&self, old: &Self, v: View) -> f64 {
        if !v.width_fit || Arc::ptr_eq(&self.0, &old.0) {
            return v.y;
        }
        let i = old.page(v);
        let page = i.min(self.count() - 1);
        let fraction = (v.y - old.top(v, i)) / old.size(v, i).1;
        self.top(v, page) + fraction * self.size(v, page).1
    }
    pub fn reflow(&self, old: View, v: &mut View) {
        let mut i = self.page(old);
        let mut dy = old.y - self.top(old, i);
        let h = self.size(old, i).1;
        if old.z == v.z && h - dy < (old.h as f64 / 2.).min(h / 2.) && i + 1 < self.count() {
            i += 1;
            dy = 0.;
        }
        v.y = (self.top(*v, i) + dy / h * self.size(*v, i).1)
            .clamp(0., (self.height(*v) - v.h as f64).max(0.));
    }
}
struct Raster {
    pic: Pic,
    // Source resolution is the upper bound for comics.
    native_width: u32,
}
pub struct Pages {
    source: PageSource,
    layout: Layout,
    previous: Option<(Instant, f64)>,
    cache: HashMap<usize, Raster>,
}
impl Pages {
    pub fn new(path: &Path, bytes: Option<Vec<u8>>, j: &Job, comic: bool) -> Result<Self> {
        if comic {
            let (archive, ids) = archive::Archive::comic(path, bytes, j)?;
            let layout = Layout(Arc::new(
                (0..=ids.len()).map(|i| i as f64 * 1.414).collect(),
            ));
            return Ok(Self {
                source: PageSource::Comic(archive, ids),
                layout,
                previous: None,
                cache: HashMap::new(),
            });
        }
        let p = CString::new(path.to_string_lossy().as_bytes())?;
        let (doc, n) = unsafe {
            let _lock = LOCK.lock().unwrap();
            INIT.call_once(|| FPDF_InitLibrary());
            let doc = if let Some(b) = &bytes {
                FPDF_LoadMemDocument64(b.as_ptr(), b.len(), std::ptr::null())
            } else {
                FPDF_LoadDocument(p.as_ptr(), std::ptr::null())
            };
            ensure!(!doc.is_null(), "Cannot open PDF");
            (doc, FPDF_GetPageCount(doc))
        };
        let mut pdf = Self {
            source: PageSource::Pdf(Pdf { doc, _bytes: bytes }),
            layout: Layout(Arc::new(vec![0.])),
            previous: None,
            cache: HashMap::new(),
        };
        ensure!(n > 0, "Empty document");
        let mut y = 0.;
        for i in 0..if j.thumbnail { 1 } else { n } {
            if j.stopped() {
                anyhow::bail!("Cancelled")
            }
            let (mut w, mut h) = (0., 0.);
            let _lock = LOCK.lock().unwrap();
            unsafe { FPDF_GetPageSizeByIndex(doc, i, &mut w, &mut h) };
            y += if w > 0. && h > 0. {
                (h / w).clamp(0.0001, 10000.)
            } else {
                1.414
            };
            Arc::make_mut(&mut pdf.layout.0).push(y);
            drop(_lock);
            if !j.thumbnail && i == 0 && n > 32 {
                // Publish page one before walking the rest of the page tree.
                let v = *j.view.lock().unwrap();
                pdf.scene(v, j)?;
            }
        }
        Ok(pdf)
    }

    // Resolve comic dimensions only on demand. Invalid entries disappear from the index.
    fn comic_page(&mut self, i: usize, j: &Job) -> Result<Option<Pic>> {
        let PageSource::Comic(a, ids) = &mut self.source else {
            unreachable!()
        };
        let mut end = i;
        let mut decoded = None;
        while end < ids.len() {
            ensure!(!j.stopped(), "Cancelled");
            if let Ok(pic) = a.image(ids[end], j) {
                decoded = Some(pic);
                break;
            }
            end += 1;
        }
        let offsets = Arc::make_mut(&mut self.layout.0);
        if end > i {
            ids.drain(i..end);
            self.cache.retain(|&k, _| k < i);
            let delta = offsets[end] - offsets[i];
            offsets.drain(i + 1..=end);
            for y in &mut offsets[i + 1..] {
                *y -= delta;
            }
        }
        let Some(pic) = decoded else { return Ok(None) };
        let ratio = pic.height() as f64 / pic.width() as f64;
        let delta = ratio - (offsets[i + 1] - offsets[i]);
        for y in &mut offsets[i + 1..] {
            *y += delta;
        }
        Ok(Some(pic))
    }
    fn cover(&mut self, v: View, j: &Job) -> Result<Scene> {
        let mut scene = Scene::default();
        let canvas = [v.w as u32, v.h as u32];
        match &self.source {
            PageSource::Pdf(pdf) => {
                let ratio = self.layout.ratio(0);
                let width = (v.w as f64).max(v.h as f64 / ratio);
                let pic = pdf.render(0, width.ceil() as _, (width * ratio).ceil() as _, canvas)?;
                scene.pic([0., 0., v.w, v.h], pic);
            }
            PageSource::Comic(..) => {
                let pic = self.comic_page(0, j)?.context("Empty comic")?;
                let (w, h) = (pic.width() as f32, pic.height() as f32);
                let k = (v.w / w).max(v.h / h);
                scene.pic([(v.w - w * k) / 2., 0., w * k, h * k], pic);
            }
        }
        Ok(scene)
    }
    fn compose(&self, v: View) -> Scene {
        let l = &self.layout;
        let mut s = Scene {
            layout: Some(l.clone()),
            height: l.height(v),
            ..Default::default()
        };
        for i in l.page(v)..l.count() {
            let y = l.top(v, i) - v.y;
            if y >= v.h as f64 {
                break;
            }
            let (w, h) = l.size(v, i);
            let r = [(v.w - w as f32) / 2. - v.x, y as _, w as _, h as _];
            if let Some(pic) = self.cache.get(&i) {
                s.pic(r, pic.pic.clone())
            } else {
                s.fill(r, 0xffffff)
            }
        }
        s
    }
    fn target(&self, v: View, i: usize, native: u32) -> u32 {
        let ratio = self.layout.ratio(i);
        (self
            .layout
            .size(v, i)
            .0
            .min(8192.)
            .min(8192. / ratio)
            .min((16_000_000. / ratio).sqrt())
            .round()
            .max(1.) as u32)
            .min(native)
    }
    fn raster(&mut self, v: View, i: usize, fast: bool, j: &Job) -> Result<bool> {
        let source = match self.source {
            PageSource::Pdf(_) => None,
            PageSource::Comic(..) => {
                let Some(pic) = self.comic_page(i, j)? else {
                    ensure!(self.layout.count() > 0, "Empty comic");
                    return Ok(false);
                };
                Some(pic)
            }
        };
        let native_width = source.as_ref().map_or(u32::MAX, |p| p.width());
        let target = self.target(v, i, native_width);
        let w = if fast { target.min(960) } else { target };
        let h = (w as f64 * self.layout.ratio(i)).round().clamp(1., 8192.) as u32;
        let pic = match (&self.source, source) {
            (PageSource::Pdf(pdf), _) => pdf.render(i, w, h, [w, h])?,
            (_, Some(pic)) if pic.dimensions() == (w, h) => pic,
            (_, Some(pic)) => Arc::new(image::imageops::resize(
                &*pic,
                w,
                h,
                image::imageops::FilterType::Triangle,
            )),
            _ => unreachable!(),
        };
        self.cache.insert(i, Raster { pic, native_width });
        Ok(w < target)
    }
    pub fn scene(&mut self, v: View, j: &Job) -> Result<Scene> {
        if j.thumbnail {
            return self.cover(v, j);
        }
        ensure!(self.layout.count() > 0, "Empty document");
        let fast = !v.refine
            && self
                .previous
                .replace((Instant::now(), v.y))
                .is_some_and(|(at, y)| {
                    let elapsed = at.elapsed().as_secs_f64();
                    elapsed < 0.08 && (v.y - y).abs() > v.h as f64 * elapsed * 3.
                });

        let first = self.layout.page(v);
        let mut upgrade = false;
        let mut last = first;
        let mut published = false;
        // Re-evaluate the visible range after each decode as page heights become known.
        while last < self.layout.count() && self.layout.top(v, last) < v.y + v.h as f64 {
            if j.stopped() || !j.view.lock().unwrap().same_view(v) {
                break;
            }
            if let Some(old) = self.cache.get(&last) {
                if old.pic.width() >= self.target(v, last, old.native_width) {
                    last += 1;
                    continue;
                }
                if !v.refine {
                    upgrade = true;
                    last += 1;
                    continue;
                }
            }
            upgrade |= self.raster(v, last, fast, j)?;
            if j.view.lock().unwrap().same_view(v) {
                j.show(Kind::Document, self.compose(v));
                published = true;
            }
            last += 1;
        }
        let active = first.saturating_sub(1)..=last;
        self.cache.retain(|i, _| active.contains(i));
        // Publish cached pages before waiting on an adjacent archive read.
        for i in [Some(last), first.checked_sub(1)].into_iter().flatten() {
            if j.stopped() || !j.view.lock().unwrap().same_view(v) {
                break;
            }
            if i < self.layout.count() && !self.cache.contains_key(&i) {
                if !published {
                    j.show(Kind::Document, self.compose(v));
                    published = true;
                }
                self.raster(v, i, fast, j)?;
            }
        }
        let mut scene = self.compose(v);
        scene.refine = upgrade;
        Ok(scene)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fit_preserves_page_and_position() {
        let layout = Layout(Arc::new(vec![0., 1.5, 2.25, 4.]));
        let mut v = View::new(1200, 800);
        assert_eq!(layout.size(v, 0).1, 800.);
        v.y = 812. + 200.;
        let old = v;
        v.width_fit = true;
        layout.reflow(old, &mut v);
        assert_eq!(layout.size(v, 1), (1200., 900.));
        assert_eq!(v.y, 1812. + 225.);
        let width = v;
        v.width_fit = false;
        layout.reflow(width, &mut v);
        assert_eq!(v.y, old.y);
        let measured = Layout(Arc::new(vec![0., 1., 1.75, 3.5]));
        assert_eq!(measured.relocate(&layout, width), 1212. + 225.);
    }
}
