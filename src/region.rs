use super::*;
use image::ImageDecoder;
use std::os::windows::ffi::OsStrExt;

unsafe extern "C" {
    fn read_jpeg(path: *const u16, w: u32, h: u32, rect: Region, dst: *mut u8) -> bool;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Region {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

pub struct Large {
    path: PathBuf,
    png: bool,
    w: u32,
    h: u32,
    overview: u32,
    detail: Option<(u32, Region, Pic)>,
}

impl Large {
    pub fn open(path: &Path, e: &str, v: View, j: &Job) -> Result<Option<(Self, Pic)>> {
        if !matches!(e, "jpg" | "jpeg" | "png") {
            return Ok(None);
        }
        let mut d = image::ImageReader::open(path)?
            .with_guessed_format()?
            .into_decoder()?;
        let (w, h) = d.dimensions();
        if (!j.thumbnail && u64::from(w) * u64::from(h) < 6_000_000)
            || d.orientation()
                .is_ok_and(|o| o != image::metadata::Orientation::NoTransforms)
        {
            return Ok(None);
        }
        ensure!(
            w <= 262144 && h <= 262144 && u64::from(w) * u64::from(h) <= 1_000_000_000,
            "Image too large"
        );
        let overview = Self::step(w as f32 / v.w, h as f32 / v.h);
        if j.thumbnail {
            let scale = (v.w / w as f32).max(v.h / h as f32).min(1.);
            let (width, height) = (
                (w as f32 * scale).ceil() as u32,
                (h as f32 * scale).ceil() as u32,
            );
            let (tw, th) = (width.min(v.w as u32), height.min(v.h as u32));
            let mut large = Self {
                path: path.into(),
                png: e == "png",
                w,
                h,
                overview: 1,
                detail: None,
            };
            let pic = if large.png {
                let step = Self::step(1. / scale, 1.);
                let (sw, sh) = (w.div_ceil(step), h.div_ceil(step));
                let (cw, ch) = (
                    (tw as f32 / (scale * step as f32)).ceil() as u32,
                    (th as f32 / (scale * step as f32)).ceil() as u32,
                );
                large.decode(
                    step,
                    Region {
                        x: sw.saturating_sub(cw) / 2,
                        y: sh.saturating_sub(ch) / 2,
                        w: cw.min(sw),
                        h: ch.min(sh),
                    },
                    j,
                )?
            } else {
                let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
                let rect = Region {
                    x: (width - tw) / 2,
                    y: (height - th) / 2,
                    w: tw,
                    h: th,
                };
                let mut out = RgbaImage::new(tw, th);
                ensure!(
                    unsafe { read_jpeg(name.as_ptr(), width, height, rect, out.as_mut_ptr()) },
                    "JPEG crop failed"
                );
                Arc::new(out)
            };
            large.w = pic.width();
            large.h = pic.height();
            return Ok(Some((large, pic)));
        }
        if overview == 1 && w as u64 * h as u64 <= 16_000_000 {
            return Ok(None);
        }
        let large = Self {
            path: path.into(),
            png: e == "png",
            w,
            h,
            overview,
            detail: None,
        };
        let region = Region {
            x: 0,
            y: 0,
            w: w.div_ceil(overview),
            h: h.div_ceil(overview),
        };
        let p = large.decode(overview, region, j)?;
        Ok(Some((large, p)))
    }
    fn step(x: f32, y: f32) -> u32 {
        let factor = x.max(y).max(1.);
        1 << factor.log2().floor().min(16.) as u32
    }
    fn decode(&self, step: u32, r: Region, j: &Job) -> Result<Pic> {
        ensure!(
            r.w as u64 * r.h as u64 <= 32_000_000,
            "Image region too large"
        );
        let mut out = RgbaImage::new(r.w, r.h);
        if self.png {
            let mut decoder = png::Decoder::new(BufReader::new(File::open(&self.path)?));
            decoder.set_transformations(png::Transformations::normalize_to_color8());
            let mut reader = decoder.read_info()?;
            ensure!(
                !reader.info().interlaced && reader.info().size() == (self.w, self.h),
                "Unsupported PNG layout"
            );
            let channels = reader.output_color_type().0.samples();
            let mut next = 0;
            for y in 0..r.h {
                let sy = ((y + r.y) * step + step / 2).min(self.h - 1);
                while next < sy {
                    if j.stopped() {
                        anyhow::bail!("Cancelled")
                    }
                    reader.next_row()?.context("Truncated PNG")?;
                    next += 1;
                }
                let row = reader.next_row()?.context("Truncated PNG")?;
                next += 1;
                let data = row.data();
                for x in 0..r.w {
                    let sx = ((x + r.x) * step + step / 2).min(self.w - 1) as usize;
                    let p = &data[sx * channels..];
                    out.get_pixel_mut(x, y).0 = match channels {
                        1 => [p[0], p[0], p[0], 255],
                        2 => [p[0], p[0], p[0], p[1]],
                        3 => [p[0], p[1], p[2], 255],
                        _ => [p[0], p[1], p[2], p[3]],
                    };
                }
            }
        } else {
            let path: Vec<_> = self.path.as_os_str().encode_wide().chain([0]).collect();
            // The checked output allocation matches WICRect and the 4-byte stride.
            ensure!(
                unsafe {
                    read_jpeg(
                        path.as_ptr(),
                        self.w.div_ceil(step),
                        self.h.div_ceil(step),
                        r,
                        out.as_mut_ptr(),
                    )
                },
                "JPEG region failed"
            );
        }
        Ok(Arc::new(out))
    }
    pub fn scene(&mut self, v: View, overview: Pic, j: &Job) -> Result<Scene> {
        let rect = v.fit(self.w as f32, self.h as f32);
        let mut scene = Scene::default();
        scene.pic(rect, overview);
        let step = Self::step(self.w as f32 / rect[2], self.h as f32 / rect[3]);
        if step >= self.overview || !v.visible(rect) {
            return Ok(scene);
        }
        let (w, h) = (self.w.div_ceil(step), self.h.div_ceil(step));
        let (sx, sy) = (rect[2] / w as f32, rect[3] / h as f32);
        let (x0, y0) = ((-rect[0] / sx) as u32, (-rect[1] / sy) as u32);
        let (x1, y1) = (
            (((v.w - rect[0]) / sx).ceil() as u32).min(w),
            (((v.h - rect[1]) / sy).ceil() as u32).min(h),
        );
        if x1 <= x0 || y1 <= y0 {
            return Ok(scene);
        }
        let cached = self.detail.as_ref().is_some_and(|(s, r, _)| {
            *s == step && r.x <= x0 && r.y <= y0 && r.x + r.w >= x1 && r.y + r.h >= y1
        });
        if !cached {
            if !v.refine {
                scene.refine = true;
                return Ok(scene);
            }
            let x = x0.saturating_sub(256);
            let y = y0.saturating_sub(256);
            let region = Region {
                x,
                y,
                w: (x1 + 256).min(w) - x,
                h: (y1 + 256).min(h) - y,
            };
            if let Ok(pic) = self.decode(step, region, j) {
                self.detail = Some((step, region, pic));
            } else {
                return Ok(scene);
            }
        }
        let (_, r, p) = self.detail.as_ref().unwrap();
        scene.quads.clear();
        scene.pic(
            [
                rect[0] + r.x as f32 * sx,
                rect[1] + r.y as f32 * sy,
                r.w as f32 * sx,
                r.h as f32 * sy,
            ],
            p.clone(),
        );
        Ok(scene)
    }
}
