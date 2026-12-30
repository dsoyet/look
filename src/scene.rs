use super::*;
use image::{DynamicImage, ImageDecoder, ImageReader};
use std::io::{BufRead, Seek};
pub(crate) type Pic = Arc<RgbaImage>;
pub(crate) type Rect = [f32; 4];
#[derive(Clone, Copy)]
pub(crate) struct View {
    pub(crate) w: f32,
    pub(crate) h: f32,
    pub(crate) x: f32,
    pub(crate) y: f64,
    pub(crate) z: f32,
    #[cfg(windows)]
    pub(crate) width_fit: bool,
    pub(crate) actual: bool,
    #[cfg(windows)]
    pub(crate) page: usize,
    #[cfg(windows)]
    pub(crate) selected: usize,
    #[cfg(windows)]
    pub(crate) angles: [f32; 2],
    #[cfg(windows)]
    #[cfg(feature = "bench")]
    pub(crate) input: Option<Instant>,
    #[cfg(windows)]
    pub(crate) tick: u64,
    #[cfg(windows)]
    pub(crate) refine: bool,
}
impl View {
    #[cfg(windows)]
    pub(crate) fn same_view(self, other: Self) -> bool {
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
    pub(crate) fn new(w: u32, h: u32) -> Self {
        Self {
            w: w as _,
            h: h as _,
            x: 0.,
            y: 0.,
            z: 1.,
            #[cfg(windows)]
            width_fit: false,
            actual: false,
            #[cfg(windows)]
            page: 0,
            #[cfg(windows)]
            selected: 0,
            #[cfg(windows)]
            angles: [0.; 2],
            #[cfg(windows)]
            #[cfg(feature = "bench")]
            input: None,
            #[cfg(windows)]
            tick: 0,
            #[cfg(windows)]
            refine: false,
        }
    }
    pub(crate) fn fit(&self, w: f32, h: f32) -> Rect {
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
    pub(crate) fn visible(&self, r: Rect) -> bool {
        r[0] < self.w && r[1] < self.h && r[0] + r[2] > 0. && r[1] + r[3] > 0.
    }
}
#[derive(Default)]
pub(crate) struct Scene {
    #[cfg(windows)]
    pub(crate) layout: Option<pdf::Layout>,
    #[cfg(windows)]
    pub(crate) blocks: Option<Arc<document::Layout>>,
    pub(crate) quads: Vec<(Rect, Option<Pic>, u32)>,
    #[cfg(windows)]
    pub(crate) labels: Vec<Label>,
    #[cfg(windows)]
    #[cfg(feature = "bench")]
    pub(crate) input: Option<Instant>,
    #[cfg(windows)]
    pub(crate) height: f64,
    #[cfg(windows)]
    pub(crate) pages: usize,
    #[cfg(windows)]
    pub(crate) rows: usize,
    #[cfg(windows)]
    pub(crate) delay: Option<Duration>,
    #[cfg(windows)]
    pub(crate) refine: bool,
}
impl Scene {
    pub(crate) fn pic(&mut self, r: Rect, p: Pic) {
        self.quads.push((r, Some(p), 0xffffff))
    }
}

pub(crate) fn raster(r: impl BufRead + Seek) -> Result<Pic> {
    let mut d = ImageReader::new(r).with_guessed_format()?.into_decoder()?;
    ensure!(d.total_bytes() <= 768 << 20, "Image too large");
    let orientation = d
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut im = DynamicImage::from_decoder(d)?;
    im.apply_orientation(orientation);
    Ok(Arc::new(im.into_rgba8()))
}
