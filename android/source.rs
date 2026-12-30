//! Local storage and app-private network source. Virtual paths participate in the existing Grid
//! key (source, path, mtime, length). No SMB connection is made on the XR thread.
use super::*;
use gallery::android::ReadAt;
use std::{
    collections::VecDeque,
    io::{self, Write},
    sync::{LazyLock, OnceLock, atomic::AtomicU64},
};

static ROOT: OnceLock<PathBuf> = OnceLock::new();
static PUBLIC: AtomicBool = AtomicBool::new(false);
const BLOCK: usize = 256 << 10;
const BLOCKS: usize = 32;
const PREVIEW_LIMIT: u64 = 64 << 20;
const TOTAL_LIMIT: u64 = 128 << 20;
static RESERVED: AtomicU64 = AtomicU64::new(0);

// Discard leftovers of a killed process before reserving any disk space.
// This dedicated directory contains only our own short-lived parser inputs.
static STAGING: LazyLock<io::Result<PathBuf>> = LazyLock::new(|| {
    let dir = preview::TEMP
        .get()
        .ok_or(io::ErrorKind::NotFound)?
        .join("smb-previews");
    match fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    fs::create_dir(&dir)?;
    Ok(dir)
});

pub fn check_public(app: &AndroidApp) {
    use jni::{JavaVM, jni_sig, jni_str};
    // NativeActivity owns the VM throughout android_main. API 30 is our minimum.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let granted = vm.attach_current_thread(|env| -> jni::errors::Result<_> {
        env.call_static_method(
            jni_str!("android/os/Environment"),
            jni_str!("isExternalStorageManager"),
            jni_sig!("()Z"),
            &[],
        )?
        .z()
    });
    let path = Path::new("/sdcard");
    PUBLIC.store(
        granted.unwrap_or(false) && fs::read_dir(path).is_ok(),
        Ordering::Relaxed,
    );
    log::info!("Public storage available={}", public().is_some());
}

pub fn init(app: &AndroidApp) {
    if let Err(e) = memory::init(app) {
        log::warn!("Cache monitor unavailable: {e}");
    }
    check_public(app);
    if let Some(id) = smb::init(app) {
        let _ = ROOT.set(Path::new("/SMB").join(id).join("SMB"));
    }
}

pub fn public() -> Option<&'static Path> {
    PUBLIC.load(Ordering::Relaxed).then(|| Path::new("/sdcard"))
}

pub fn root() -> Option<&'static Path> {
    ROOT.get().map(PathBuf::as_path)
}

pub fn relative(path: &Path) -> Option<&Path> {
    path.strip_prefix(root()?).ok()
}

// Keep generated paths separate, even for concurrent requests with the same
// basename. Preserve extensions and lifetime for file-based parsers and zoom.
pub struct Preview {
    pub path: PathBuf,
    _dir: tempfile::TempDir,
    bytes: u64,
}

impl Drop for Preview {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        RESERVED.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

pub fn stage(path: &Path, cancel: &AtomicBool) -> Result<Option<Preview>> {
    let Some(name) = relative(path) else {
        return Ok(None);
    };
    ensure!(!video(path), "Video requires streaming");
    let file = smb::open(name, cancel)?;
    let bytes = file.len();
    ensure!(bytes <= PREVIEW_LIMIT, "Network preview exceeds 64 MiB");
    let private = STAGING.as_ref().map_err(|e| io::Error::from(e.kind()))?;
    let dir = tempfile::Builder::new()
        .prefix("look-preview-")
        .tempdir_in(private)?;
    let path = dir
        .path()
        .join(name.file_name().context("Missing file name")?);
    RESERVED
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            (n + bytes <= TOTAL_LIMIT).then_some(n + bytes)
        })
        .map_err(|_| anyhow::anyhow!("Network preview budget exhausted"))?;
    let cached = Preview {
        path,
        _dir: dir,
        bytes,
    };
    let mut out = File::create_new(&cached.path)?;
    let mut buf = vec![0; BLOCK.min(bytes as usize)];
    let mut offset = 0;
    while offset < bytes {
        ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
        let count = buf.len().min((bytes - offset) as usize);
        let n = file.read_at(offset, &mut buf[..count], cancel)?;
        ensure!((1..=count).contains(&n), "Truncated remote preview");
        out.write_all(&buf[..n])?;
        offset += n as u64;
    }
    log::info!(
        "SMB preview bytes={bytes} reserved={} limit={TOTAL_LIMIT}",
        RESERVED.load(Ordering::Relaxed)
    );
    Ok(Some(cached))
}

struct Media {
    file: smb::File,
    bytes: Arc<AtomicU64>,
    cache: Mutex<Cache>,
}

#[derive(Default)]
struct Cache {
    blocks: VecDeque<(u64, Vec<u8>)>,
    elapsed: Duration,
}

pub fn media(
    relative: &Path,
    cancel: &AtomicBool,
    bytes: Arc<AtomicU64>,
) -> io::Result<Arc<dyn ReadAt>> {
    let file = smb::open(relative, cancel)?;
    log::info!(
        "SMB media size={} cache_limit={}",
        file.len(),
        BLOCKS * BLOCK
    );
    Ok(Arc::new(Media {
        file,
        bytes,
        cache: Mutex::default(),
    }))
}

impl Drop for Media {
    fn drop(&mut self) {
        if let Ok(cache) = self.cache.get_mut() {
            log::info!(
                "SMB media close bytes={} read_us={} cached_blocks={}",
                self.bytes.load(Ordering::Relaxed),
                cache.elapsed.as_micros(),
                cache.blocks.len()
            );
        }
    }
}

// AAudio and video extractors frequently access overlapping MP4 byte ranges.
// Serialize only those two readers. No thread on the frame path takes this lock.
impl ReadAt for Media {
    fn size(&self) -> u64 {
        self.file.len()
    }

    fn read_at(&self, offset: u64, mut dst: &mut [u8], cancel: &AtomicBool) -> io::Result<usize> {
        let mut cache = self.cache.lock().unwrap();
        let mut pos = offset;
        while !dst.is_empty() && pos < self.size() {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let start = pos / BLOCK as u64 * BLOCK as u64;
            if let Some(i) = cache.blocks.iter().position(|(p, _)| *p == start) {
                if i != 0 {
                    let hit = cache.blocks.remove(i).unwrap();
                    cache.blocks.push_front(hit);
                }
            } else {
                let mut block = if cache.blocks.len() == BLOCKS {
                    cache.blocks.pop_back().unwrap().1
                } else {
                    Vec::new()
                };
                block.resize(BLOCK.min((self.size() - start) as usize), 0);
                let mut got = 0;
                while got < block.len() {
                    let begin = Instant::now();
                    let n = self
                        .file
                        .read_at(start + got as u64, &mut block[got..], cancel)?;
                    cache.elapsed += begin.elapsed();
                    if n == 0 || n > block.len() - got {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    if self.bytes.fetch_add(n as u64, Ordering::Relaxed) == 0 {
                        log::info!(
                            "SMB media first_read bytes={n} read_us={}",
                            cache.elapsed.as_micros()
                        );
                    }
                    got += n;
                }
                cache.blocks.push_front((start, block));
            }
            let src = &cache.blocks[0].1[(pos - start) as usize..];
            let n = src.len().min(dst.len());
            dst[..n].copy_from_slice(&src[..n]);
            dst = &mut dst[n..];
            pos += n as u64;
        }
        Ok((pos - offset) as usize)
    }
}
