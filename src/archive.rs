use super::*;
use libloading::Library;
use std::ffi::c_void;
#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
type Ptr = *mut c_void;
const LIMIT: u64 = 64 << 20;
pub fn supported(e: &str) -> bool {
    matches!(
        e,
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "xz" | "txz" | "zst" | "tzst" | "bz2"
    )
}
struct Reader {
    lib: Library,
    p: Ptr,
}
macro_rules! call {
    ($lib:expr,$name:ident($($arg:expr),*) as ($($ty:ty),*) -> $ret:ty)=>{unsafe{
        let f=$lib.get::<unsafe extern "C" fn($($ty),*) -> $ret>(concat!(stringify!($name),"\0").as_bytes())?;
        f($($arg),*)
    }};
}
impl Drop for Reader {
    fn drop(&mut self) {
        unsafe {
            if let Ok(f) = self
                .lib
                .get::<unsafe extern "C" fn(Ptr) -> i32>(b"archive_read_free\0")
            {
                f(self.p);
            }
        }
    }
}
struct Item {
    path: PathBuf,
    size: u64,
    regular: bool,
}
pub struct Archive {
    path: Option<PathBuf>,
    data: Option<Vec<u8>>,
    items: Vec<Item>,
}
impl Archive {
    pub fn new(path: Option<&Path>, data: Option<Vec<u8>>, j: &Job) -> Result<Self> {
        let mut a = Self {
            path: path.map(Path::to_owned),
            data,
            items: vec![],
        };
        a.read(None, j, false)?;
        Ok(a)
    }
    fn read(&mut self, want: Option<usize>, j: &Job, comic: bool) -> Result<Option<Vec<u8>>> {
        #[cfg(target_os = "android")]
        let lib = unsafe { Library::new("libarchive-jni.so")? };
        #[cfg(windows)]
        let lib = unsafe { Library::new(std::env::current_exe()?.with_file_name("archive.dll"))? };
        let p = call!(lib,archive_read_new() as ()->Ptr);
        ensure!(!p.is_null(), "Cannot open archive");
        let reader = Reader { lib, p };
        let lib = &reader.lib;
        call!(lib,archive_read_support_filter_gzip(p) as (Ptr)->i32);
        call!(lib,archive_read_support_filter_xz(p) as (Ptr)->i32);
        call!(lib,archive_read_support_filter_zstd(p) as (Ptr)->i32);
        call!(lib,archive_read_support_filter_bzip2(p) as (Ptr)->i32);
        call!(lib,archive_read_support_format_zip_streamable(p) as (Ptr)->i32);
        call!(lib,archive_read_support_format_7zip(p) as (Ptr)->i32);
        call!(lib,archive_read_support_format_rar(p) as (Ptr)->i32);
        call!(lib,archive_read_support_format_rar5(p) as (Ptr)->i32);
        call!(lib,archive_read_support_format_tar(p) as (Ptr)->i32);
        let rc = if let Some(path) = &self.path {
            #[cfg(windows)]
            {
                let w: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
                call!(lib,archive_read_open_filename_w(p,w.as_ptr(),65536) as (Ptr,*const u16,usize)->i32)
            }
            #[cfg(target_os = "android")]
            {
                let name = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())?;
                call!(lib,archive_read_open_filename(p,name.as_ptr(),65536) as (Ptr,*const std::ffi::c_char,usize)->i32)
            }
        } else {
            let b = self.data.as_ref().unwrap();
            call!(lib,archive_read_open_memory(p,b.as_ptr(),b.len()) as (Ptr,*const u8,usize)->i32)
        };
        ensure!(rc == 0, "Archive open failed");
        let mut total = 0u64;
        let mut names = 0usize;
        for i in 0..if j.thumbnail && !comic {
            j.rows()
        } else {
            500000
        } {
            if j.stopped() {
                break;
            }
            let mut entry = std::ptr::null_mut();
            let rc = call!(lib,archive_read_next_header(p,&mut entry) as (Ptr,*mut Ptr)->i32);
            if rc == 1 {
                break;
            }
            ensure!(matches!(rc, 0 | -20) && !entry.is_null(), "Bad archive");
            let size = call!(lib,archive_entry_size(entry) as (Ptr)->i64).max(0) as u64;
            #[cfg(target_os = "android")]
            let name = call!(lib,archive_entry_pathname_utf8(entry) as (Ptr)->*const u8);
            #[cfg(windows)]
            let name = call!(lib,archive_entry_pathname_w(entry) as (Ptr)->*const u16);
            ensure!(!name.is_null(), "Invalid name");
            let len = (0..32768)
                .find(|n| unsafe { *name.add(*n) == 0 })
                .context("Long name")?;
            #[cfg(target_os = "android")]
            let path = PathBuf::from(std::str::from_utf8(unsafe {
                std::slice::from_raw_parts(name, len)
            })?);
            #[cfg(windows)]
            let path = PathBuf::from(String::from_utf16_lossy(unsafe {
                std::slice::from_raw_parts(name, len)
            }));
            let regular = call!(lib,archive_entry_filetype(entry) as (Ptr)->u32) == 0o100000;
            if Some(i) == want {
                ensure!(
                    call!(lib,archive_entry_is_encrypted(entry) as (Ptr)->i32) == 0,
                    "Encrypted entry"
                );
                ensure!(
                    regular
                        && size <= LIMIT
                        && path == self.items[i].path
                        && path
                            .components()
                            .all(|c| matches!(c, std::path::Component::Normal(_)))
                        && !path.to_string_lossy().contains(':'),
                    "Unsafe entry"
                );
                let mut bytes = Vec::new();
                let mut buf = [0; 65536];
                loop {
                    let n = call!(lib,archive_read_data(p,buf.as_mut_ptr(),buf.len()) as (Ptr,*mut u8,usize)->isize);
                    if n == 0 {
                        break;
                    }
                    ensure!(
                        n > 0 && bytes.len() + n as usize <= LIMIT as usize && !j.stopped(),
                        "Entry limit"
                    );
                    bytes.extend_from_slice(&buf[..n as usize]);
                }
                return Ok(Some(bytes));
            }
            names += len;
            total = total.saturating_add(size);
            if want.is_none() {
                if !comic && i == 128 {
                    let v = *j.view.lock().unwrap();
                    j.show(Kind::Archive, self.list(v));
                }
                self.items.push(Item {
                    path,
                    size,
                    regular,
                })
            }
            if names > 32 << 20 || total > 8 << 30 {
                break;
            }
        }
        Ok(None)
    }
    pub fn comic(path: &Path, data: Option<Vec<u8>>, j: &Job) -> Result<(Self, Vec<usize>)> {
        let mut a = Self {
            path: data.is_none().then(|| path.to_owned()),
            data,
            items: vec![],
        };
        a.read(None, j, true)?;
        let mut pages: Vec<_> = a
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                item.regular && item.size <= LIMIT && picture::supported(&ext(&item.path))
            })
            .map(|(i, _)| i)
            .collect();
        pages.sort_by_cached_key(|&i| natural_key(&a.items[i].path));
        Ok((a, pages))
    }
    pub fn image(&mut self, i: usize, j: &Job) -> Result<Pic> {
        let bytes = self.read(Some(i), j, true)?.context("Missing page")?;
        picture::decode(&bytes, &ext(&self.items[i].path))
    }
    pub fn scene(&mut self, v: View, j: &Job) -> Result<Scene> {
        let open = j.open.lock().unwrap().take();
        if let Some(i) = open
            && self
                .items
                .get(i)
                .is_some_and(|e| e.regular && e.size <= LIMIT)
            && let Ok(Some(bytes)) = self.read(Some(i), j, false)
            && !j.stopped()
        {
            j.proxy
                .send(Event::Member(j.id, self.items[i].path.clone(), bytes));
        }
        Ok(self.list(v))
    }
    fn list(&self, v: View) -> Scene {
        let h = 26. * v.z as f64;
        let first = (v.y / h) as usize;
        let mut s = Scene {
            rows: self.items.len(),
            height: self.items.len() as f64 * h,
            ..Default::default()
        };
        for (i, item) in self
            .items
            .iter()
            .enumerate()
            .skip(first)
            .take((v.h as f64 / h) as usize + 2)
        {
            let y = (i as f64 * h - v.y) as f32;
            if i == v.selected {
                s.fill([0., y, v.w, h as _], 0x293f56)
            }
            let x =
                (16. + item.path.components().count().saturating_sub(1) as f32 * 18.) * v.z - v.x;
            let size = if item.regular {
                format!("    {} B", item.size)
            } else {
                String::new()
            };
            s.label(
                [x, y, (v.w - x).max(1.), h as _],
                17. * v.z,
                vec![
                    Span::new(
                        item.path.to_string_lossy(),
                        if item.regular { INK } else { BLUE },
                    ),
                    Span::new(size, 0x8996a9),
                ],
            )
        }
        s
    }
}

// Prefix each digit run with its significant length, without parsing bounded integers.
pub(super) fn natural_key(path: &Path) -> Vec<u32> {
    let name = path.to_string_lossy().to_lowercase();
    let mut key = Vec::new();
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            let start = key.len();
            key.extend(['0' as u32, 0]);
            let mut d = c;
            loop {
                if d != '0' || key.len() > start + 2 {
                    key.push(d as u32);
                }
                let Some(next) = chars.next_if(char::is_ascii_digit) else {
                    break;
                };
                d = next;
            }
            key[start + 1] = (key.len() - start - 2) as u32;
        } else {
            key.push(c as u32);
        }
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numeric_paths() {
        let mut files = ["章10/1.jpg", "章2/10.jpg", "章2/2.jpg", "章2/1.jpg"];
        files.sort_by_cached_key(|s| natural_key(Path::new(s)));
        assert_eq!(
            files,
            ["章2/1.jpg", "章2/2.jpg", "章2/10.jpg", "章10/1.jpg"]
        );
    }
}
