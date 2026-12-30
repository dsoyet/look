use super::*;
use ndk_sys::*;
use std::{os::fd::AsRawFd, sync::OnceLock};

// Spreadsheet backing files belong in the private app directory. Android does
// not guarantee a writable process-wide temporary directory.
pub(super) static TEMP: OnceLock<PathBuf> = OnceLock::new();

// The decoder borrows its descriptor. Drop it before the backing file closes.
struct Decoder {
    ptr: *mut AImageDecoder,
    _file: File,
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { AImageDecoder_delete(self.ptr) };
    }
}

impl Decoder {
    fn new(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let mut ptr = std::ptr::null_mut();
        let result = unsafe { AImageDecoder_createFromFd(file.as_raw_fd(), &mut ptr) };
        ensure!(
            result == 0 && !ptr.is_null(),
            "Image open failed ({result})"
        );
        let decoder = Self { ptr, _file: file };
        let rgba = AndroidBitmapFormat::ANDROID_BITMAP_FORMAT_RGBA_8888.0 as i32;
        ensure!(
            unsafe { AImageDecoder_setAndroidBitmapFormat(ptr, rgba) } == 0,
            "Unsupported pixel format"
        );
        Ok(decoder)
    }

    fn decode(&self, out: &mut RgbaImage) -> Result<()> {
        let stride = out.width() as usize * 4;
        let result = unsafe {
            AImageDecoder_decodeImage(self.ptr, out.as_mut_ptr().cast(), stride, out.len())
        };
        ensure!(result == 0, "Image decode failed ({result})");
        Ok(())
    }
}

pub(super) fn native(path: &Path) -> Result<Pic> {
    let d = Decoder::new(path)?;
    let (w, h) = unsafe {
        let info = AImageDecoder_getHeaderInfo(d.ptr);
        (
            AImageDecoderHeaderInfo_getWidth(info),
            AImageDecoderHeaderInfo_getHeight(info),
        )
    };
    ensure!(
        w > 0 && h > 0 && i64::from(w) * i64::from(h) <= 192 << 20,
        "Image too large"
    );
    ensure!(
        unsafe { AImageDecoder_setUnpremultipliedRequired(d.ptr, true) } == 0,
        "Image alpha unsupported"
    );
    let mut image = RgbaImage::new(w as _, h as _);
    d.decode(&mut image)?;
    Ok(Arc::new(image))
}

pub(super) fn crop(
    path: &Path,
    [w, h]: [u32; 2],
    [x, y]: [u32; 2],
    out: &mut RgbaImage,
) -> Result<()> {
    let d = Decoder::new(path)?;
    let rect = ARect {
        left: x as i32,
        top: y as i32,
        right: (x + out.width()) as i32,
        bottom: (y + out.height()) as i32,
    };
    // JPEG is opaque. Crop coordinates refer to the scaled dimensions.
    ensure!(
        unsafe {
            AImageDecoder_setTargetSize(d.ptr, w as _, h as _) == 0
                && AImageDecoder_setCrop(d.ptr, rect) == 0
        },
        "JPEG crop failed"
    );
    d.decode(out)
}
