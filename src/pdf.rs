use super::*;
use std::{
    collections::HashMap,
    ffi::{CString, c_char, c_void},
};
type Handle = *mut c_void;
#[link(name = "pdfium", kind = "raw-dylib")]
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
    offsets: Vec<f64>,
    previous: Option<(Instant, f64)>,
    cache: HashMap<usize, Pic>,
}
impl Drop for Pdf {
    fn drop(&mut self) {
        let _lock = LOCK.lock().unwrap();
        unsafe { FPDF_CloseDocument(self.doc) }
    }
}
impl Pdf {
    pub fn new(path: &Path, bytes: Option<Vec<u8>>, j: &Job) -> Result<Self> {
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
            doc,
            _bytes: bytes,
            offsets: vec![0.],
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
                (h / w).clamp(0.05, 20.)
            } else {
                1.414
            };
            pdf.offsets.push(y);
            drop(_lock);
            if !j.thumbnail && i == 0 && n > 32 {
                // Publish page one before walking the rest of the page tree.
                let v = *j.view.lock().unwrap();
                pdf.scene(v, j)?;
            }
        }
        Ok(pdf)
    }
    fn render(&self, i: usize, w: u32, h: u32) -> Result<Pic> {
        let mut pic = RgbaImage::from_pixel(w, h, image::Rgba([255; 4]));
        let _lock = LOCK.lock().unwrap();
        unsafe {
            let page = FPDF_LoadPage(self.doc, i as _);
            ensure!(!page.is_null(), "Bad page");
            let b = FPDFBitmap_CreateEx(w as _, h as _, 4, pic.as_mut_ptr(), (4 * w) as _);
            if !b.is_null() {
                FPDF_RenderPageBitmap(b, page, 0, 0, w as _, h as _, 0, 0x10);
                FPDFBitmap_Destroy(b);
            }
            FPDF_ClosePage(page);
            ensure!(!b.is_null(), "Bitmap failed")
        }
        Ok(Arc::new(pic))
    }
    pub fn scene(&mut self, v: View, j: &Job) -> Result<Scene> {
        if j.thumbnail {
            let r = v.fit(1., self.offsets[1] as f32);
            return Ok(picture::single(
                v,
                self.render(0, r[2].round().max(1.) as _, r[3].round().max(1.) as _)?,
            ));
        }
        let n = self.offsets.len() - 1;
        let fast = !v.refine
            && self
                .previous
                .replace((Instant::now(), v.y))
                .is_some_and(|(at, y)| {
                    let elapsed = at.elapsed().as_secs_f64();
                    elapsed < 0.08 && (v.y - y).abs() > v.h as f64 * elapsed * 3.
                });
        let width = (v.w * v.z) as f64;
        let y = |i: usize| self.offsets[i] * width + i as f64 * 12.;
        let first = self
            .offsets
            .partition_point(|a| *a * width <= v.y)
            .saturating_sub(1)
            .min(n - 1);
        let mut first = first;
        while first > 0 && y(first) > v.y {
            first -= 1
        }
        let mut last = first;
        while last < n && y(last) < v.y + v.h as f64 {
            last += 1
        }
        let visible = first..last;
        let active = first.saturating_sub(1)..(last + 1).min(n);
        self.cache.retain(|i, _| active.contains(i));
        let target_width = |i: usize| {
            let ratio = self.offsets[i + 1] - self.offsets[i];
            width.min(8192.).min((16000000. / ratio).sqrt()).max(1.) as u32
        };
        let compose = |cache: &HashMap<usize, Pic>| {
            let mut s = Scene {
                height: y(n),
                ..Default::default()
            };
            for i in visible.clone() {
                let r = [
                    (v.w - width as f32) / 2. - v.x,
                    (y(i) - v.y) as _,
                    width as _,
                    (y(i + 1) - y(i) - 12.) as _,
                ];
                if let Some(pic) = cache.get(&i) {
                    s.pic(r, pic.clone())
                } else {
                    s.fill(r, 0xffffff)
                }
            }
            s
        };
        let mut upgrade = false;
        for i in visible
            .clone()
            .chain(active.filter(|i| !visible.contains(i)))
        {
            let cur = *j.view.lock().unwrap();
            if j.stopped() || !cur.same_view(v) {
                break;
            }
            let ratio = self.offsets[i + 1] - self.offsets[i];
            let target = target_width(i);
            if let Some(pic) = self.cache.get(&i) {
                if pic.width() == target {
                    continue;
                }
                // Keep the sharper old raster through a zoom gesture.
                if !v.refine {
                    upgrade = true;
                    continue;
                }
            }
            // Avoid repeatedly uploading full-resolution pages that leave
            // the viewport in a fraction of a second. Always refine at rest.
            let w = if fast { target.min(960) } else { target };
            upgrade |= w != target;
            let h = (w as f64 * ratio).ceil() as u32;
            self.cache.insert(i, self.render(i, w, h)?);
            trace!("page index={i} cached={}", self.cache.len());
            if visible.contains(&i) && j.view.lock().unwrap().same_view(v) {
                j.show(Kind::Document, compose(&self.cache))
            }
        }
        let mut scene = compose(&self.cache);
        scene.refine = upgrade;
        Ok(scene)
    }
}
