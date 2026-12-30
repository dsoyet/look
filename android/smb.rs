//! Worker-only synchronous bindings. One signed connection owns all of its handles.
//! No SMB URLs or native diagnostics cross the credential boundary.
use std::{
    ffi::{CStr, CString, c_char, c_void},
    hash::{DefaultHasher, Hash, Hasher},
    io::{Error, ErrorKind, Result},
    path::{Component, Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};
use xr_runtime::AndroidApp;

struct Config {
    server: CString,
    share: CString,
    root: String,
    domain: CString,
    user: CString,
    password: CString,
}

static CONFIG: OnceLock<Config> = OnceLock::new();

fn load(app: &AndroidApp) -> jni::errors::Result<Option<Vec<u8>>> {
    use jni::{
        JValue, JavaVM, jni_sig, jni_str,
        objects::{JByteArray, JClass, JObject},
    };
    // The activity owns both handles until android_main returns.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let activity = app.activity_as_ptr().cast();
    vm.attach_current_thread(|env| -> jni::errors::Result<_> {
        let activity = unsafe { env.as_cast_raw::<JObject>(&activity)? };
        let loader = env
            .call_method(
                &activity,
                jni_str!("getClassLoader"),
                jni_sig!("()Ljava/lang/ClassLoader;"),
                &[],
            )?
            .l()?;
        let name = env.new_string("com.dsoyet.look.SourceConfig")?;
        let class = env
            .call_method(
                &loader,
                jni_str!("loadClass"),
                jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
                &[JValue::Object(&name)],
            )?
            .l()?;
        let class = env.cast_local::<JClass>(class)?;
        let value = env
            .call_static_method(
                &class,
                jni_str!("load"),
                jni_sig!("(Landroid/app/Activity;)[B"),
                &[JValue::Object(&activity)],
            )?
            .l()?;
        if value.is_null() {
            return Ok(None);
        }
        let bytes = env.cast_local::<JByteArray>(value)?;
        Ok(Some(env.convert_byte_array(&bytes)?))
    })
}

fn valid(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\\', ':', '\0'])
}

pub fn init(app: &AndroidApp) -> Option<String> {
    let data = load(app)
        .map_err(|_| log::warn!("SMB configuration unavailable"))
        .ok()??;
    let parts = std::str::from_utf8(&data)
        .ok()?
        .split('\0')
        .collect::<Vec<_>>();
    let &[server, share, root, domain, user, password] = parts.as_slice() else {
        return None;
    };
    if !valid(server)
        || !valid(share)
        || user.is_empty()
        || password.is_empty()
        || (!root.is_empty() && !root.split('/').all(valid))
    {
        return None;
    }
    let mut h = DefaultHasher::new();
    parts[..5].hash(&mut h);
    CONFIG
        .set(Config {
            server: CString::new(server).ok()?,
            share: CString::new(share).ok()?,
            root: root.to_owned(),
            domain: CString::new(domain).ok()?,
            user: CString::new(user).ok()?,
            password: CString::new(password).ok()?,
        })
        .ok()?;
    Some(format!("{:016x}", h.finish()))
}

// Layout from the pinned libsmb2/include/smb2/libsmb2.h.
#[repr(C)]
#[derive(Default)]
struct Stat {
    kind: u32,
    nlink: u32,
    ino: u64,
    size: u64,
    atime: u64,
    atime_ns: u64,
    mtime: u64,
    mtime_ns: u64,
    ctime: u64,
    ctime_ns: u64,
    btime: u64,
    btime_ns: u64,
    attrs: u32,
    tag: u32,
}
#[repr(C)]
struct Dirent {
    name: *const c_char,
    stat: Stat,
}
type Handle = *mut c_void;
#[link(name = "smb2")]
unsafe extern "C" {
    fn smb2_init_context() -> Handle;
    fn smb2_destroy_context(ctx: Handle);
    fn smb2_set_timeout(ctx: Handle, seconds: i32);
    fn smb2_set_sign(ctx: Handle, require: i32);
    fn smb2_set_authentication(ctx: Handle, mode: i32);
    fn smb2_set_password(ctx: Handle, password: *const c_char);
    fn smb2_set_domain(ctx: Handle, domain: *const c_char);
    fn smb2_connect_share(
        ctx: Handle,
        server: *const c_char,
        share: *const c_char,
        user: *const c_char,
    ) -> i32;
    fn smb2_get_dialect(ctx: Handle) -> u16;
    fn smb2_opendir(ctx: Handle, path: *const c_char) -> Handle;
    fn smb2_readdir(ctx: Handle, dir: Handle) -> *const Dirent;
    fn smb2_open(ctx: Handle, path: *const c_char, flags: i32) -> Handle;
    fn smb2_fstat(ctx: Handle, file: Handle, stat: *mut Stat) -> i32;
    fn smb2_get_max_read_size(ctx: Handle) -> u32;
    fn smb2_pread(ctx: Handle, file: Handle, buf: *mut u8, count: u32, offset: u64) -> i32;
}

struct Session(Handle);
impl Drop for Session {
    fn drop(&mut self) {
        // Also closes open files, directories and the socket without a blocking logoff.
        unsafe { smb2_destroy_context(self.0) }
    }
}

fn check(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(ErrorKind::Interrupted.into())
    } else {
        Ok(())
    }
}

fn connect(relative: &Path, cancel: &AtomicBool) -> Result<(Session, CString)> {
    check(cancel)?;
    let c = CONFIG.get().ok_or(ErrorKind::NotConnected)?;
    let mut path = c.root.clone();
    for part in relative.components() {
        let Component::Normal(name) = part else {
            return Err(ErrorKind::InvalidInput.into());
        };
        let name = name
            .to_str()
            .filter(|s| valid(s))
            .ok_or(ErrorKind::InvalidInput)?;
        if !path.is_empty() {
            path.push('/');
        }
        path.push_str(name);
    }
    let path = CString::new(path)?;
    unsafe {
        let p = smb2_init_context();
        if p.is_null() {
            return Err(Error::other("SMB initialization failed"));
        }
        let session = Session(p);
        smb2_set_timeout(p, 4);
        smb2_set_sign(p, 1);
        smb2_set_authentication(p, 1); // SMB2_SEC_NTLMSSP (NTLMv2)
        smb2_set_password(p, c.password.as_ptr());
        if !c.domain.is_empty() {
            smb2_set_domain(p, c.domain.as_ptr());
        }
        let r = smb2_connect_share(p, c.server.as_ptr(), c.share.as_ptr(), c.user.as_ptr());
        if r < 0 {
            return Err(Error::from_raw_os_error(-r));
        }
        check(cancel)?;
        Ok((session, path))
    }
}

pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub bytes: u64,
    pub modified: u64,
}

pub fn list(relative: &Path, cancel: &AtomicBool) -> Result<Vec<Entry>> {
    list_inner(relative, cancel).inspect_err(|error| {
        if !cancel.load(Ordering::Relaxed) {
            log::warn!("SMB directory failed: {error}");
        }
    })
}

fn list_inner(relative: &Path, cancel: &AtomicBool) -> Result<Vec<Entry>> {
    let (s, path) = connect(relative, cancel)?;
    let mut entries = Vec::new();
    unsafe {
        let dir = smb2_opendir(s.0, path.as_ptr());
        if dir.is_null() {
            return Err(Error::other("SMB directory unavailable"));
        }
        while let Some(row) = smb2_readdir(s.0, dir).as_ref() {
            check(cancel)?;
            let st = &row.stat;
            if st.kind > 1 || st.attrs & 0x400 != 0 || row.name.is_null() {
                continue;
            }
            let Ok(name) = CStr::from_ptr(row.name).to_str() else {
                continue;
            };
            if valid(name) {
                entries.push(Entry {
                    name: name.to_owned(),
                    dir: st.kind == 1,
                    bytes: st.size,
                    modified: st
                        .mtime
                        .saturating_mul(1000)
                        .saturating_add(st.mtime_ns / 1_000_000),
                });
            }
        }
        log::info!(
            "SMB signed dialect={:#x} entries={}",
            smb2_get_dialect(s.0),
            entries.len()
        );
    }
    Ok(entries)
}

struct Reader {
    session: Session,
    file: Handle,
}
// Contexts are independent and only accessed under the owning File's lock.
unsafe impl Send for Reader {}
pub struct File {
    reader: Mutex<Reader>,
    relative: PathBuf,
    stat: Stat,
}

pub fn open(relative: &Path, cancel: &AtomicBool) -> Result<File> {
    let (reader, stat) = open_reader(relative, cancel)?;
    Ok(File {
        reader: Mutex::new(reader),
        relative: relative.to_owned(),
        stat,
    })
}

fn open_reader(relative: &Path, cancel: &AtomicBool) -> Result<(Reader, Stat)> {
    let (session, path) = connect(relative, cancel)?;
    let mut stat = Stat::default();
    unsafe {
        let file = smb2_open(session.0, path.as_ptr(), 0); // O_RDONLY
        if file.is_null()
            || smb2_fstat(session.0, file, &mut stat) != 0
            || stat.kind != 0
            || stat.attrs & 0x400 != 0
        {
            return Err(Error::other("SMB file unavailable"));
        }
        check(cancel)?;
        Ok((Reader { session, file }, stat))
    }
}

impl File {
    pub fn len(&self) -> u64 {
        self.stat.size
    }
    pub fn read_at(&self, offset: u64, target: &mut [u8], cancel: &AtomicBool) -> Result<usize> {
        check(cancel)?;
        if offset >= self.stat.size || target.is_empty() {
            return Ok(0);
        }
        let mut reader = self.reader.lock().map_err(|_| ErrorKind::BrokenPipe)?;
        check(cancel)?;
        let mut read = |reader: &Reader| unsafe {
            let p = reader.session.0;
            let n = target
                .len()
                .min(smb2_get_max_read_size(p) as usize)
                .min(256 << 10);
            let r = smb2_pread(p, reader.file, target.as_mut_ptr(), n as u32, offset);
            check(cancel)?;
            if r < 0 {
                return Err(Error::from_raw_os_error(-r));
            }
            Ok(r as usize)
        };
        match read(&reader) {
            Err(e)
                if !cancel.load(Ordering::Relaxed)
                    && !matches!(
                        e.kind(),
                        ErrorKind::PermissionDenied | ErrorKind::InvalidInput
                    ) =>
            {
                // A dropped TCP session invalidates its file handles. Retry this
                // range once, only if the same file and version still exist.
                log::warn!("SMB read interrupted at {offset}, reconnecting");
                let (replacement, stat) = open_reader(&self.relative, cancel)?;
                let version = |s: &Stat| (s.ino, s.size, s.mtime, s.mtime_ns);
                if version(&stat) != version(&self.stat) {
                    return Err(Error::other("Remote file changed"));
                }
                *reader = replacement;
                check(cancel)?;
                read(&reader)
            }
            result => result,
        }
    }
}
