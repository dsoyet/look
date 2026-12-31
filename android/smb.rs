//! Worker-only synchronous bindings. One signed connection owns all of its handles.
//! No SMB URLs or native diagnostics cross the credential boundary.
use super::AndroidApp;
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

struct Config {
    server: CString,
    share: CString,
    root: String,
    domain: CString,
    user: CString,
    password: CString,
}

static CONFIG: OnceLock<Config> = OnceLock::new();
// Freeze path interpretation once the root resolves. Never reinterpret a
// cached explicit-share path as a different share after a disconnect.
static SERVER_ROOT: OnceLock<bool> = OnceLock::new();

fn load(app: &AndroidApp, probe: &mut bool) -> jni::errors::Result<Option<Vec<u8>>> {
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
        *probe = env
            .call_static_method(
                &class,
                jni_str!("diagnosing"),
                jni_sig!("(Landroid/app/Activity;)Z"),
                &[JValue::Object(&activity)],
            )?
            .z()?;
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

static CONFIG_ERROR: AtomicBool = AtomicBool::new(false);

pub fn config_error() -> bool {
    CONFIG_ERROR.load(Ordering::Relaxed)
}

pub fn init(app: &AndroidApp) -> Option<String> {
    let mut probe = false;
    let data = load(app, &mut probe);
    if probe {
        match data {
            Err(_) => log::error!("SMB_CHECK FAIL Keystore read or decryption failed"),
            Ok(None) => log::error!("SMB_CHECK FAIL no imported profile in this package"),
            Ok(Some(data)) if configure(&data).is_some() => {
                log::info!("SMB_CHECK Keystore OK");
                std::thread::spawn(|| match diagnose() {
                    Ok(()) => log::info!("SMB_CHECK PASS"),
                    Err(e) => log::error!("SMB_CHECK FAIL {e}"),
                });
            }
            Ok(Some(_)) => log::error!("SMB_CHECK FAIL invalid profile fields"),
        }
        // Do not race the diagnostic with normal browsing or cover jobs.
        return None;
    }
    if let Ok(None) = data {
        return None;
    }
    let profile = data.ok().flatten().and_then(|data| configure(&data));
    if profile.is_none() {
        log::warn!("SMB configuration unavailable");
        CONFIG_ERROR.store(true, Ordering::Relaxed);
    }
    profile
}

fn configure(data: &[u8]) -> Option<String> {
    let parts = std::str::from_utf8(data)
        .ok()?
        .split('\0')
        .collect::<Vec<_>>();
    let &[server, share, root, domain, user, password] = parts.as_slice() else {
        return None;
    };
    if !valid(server)
        || (!share.is_empty() && !valid(share))
        || (share.is_empty() && !root.is_empty())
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
    fn smb2_get_error(ctx: Handle) -> *const c_char;
    fn smb2_get_nterror(ctx: Handle) -> i32;
    fn smb2_get_fd(ctx: Handle) -> i32;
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

const TIMEOUT: i32 = 4;

impl Session {
    fn failure(&self, fallback: &'static str) -> Error {
        // Never emit library strings, which may contain server or account data.
        let (msg, status) = unsafe {
            (
                CStr::from_ptr(smb2_get_error(self.0)).to_bytes(),
                smb2_get_nterror(self.0) as u32,
            )
        };
        let has = |s: &[u8]| msg.windows(s.len()).any(|x| x.eq_ignore_ascii_case(s));
        let reason = if has(b"resolve") || has(b"invalid address") {
            "SMB name resolution failed"
        } else if has(b"timeout") || status == 0xc00000b5 {
            "SMB command timed out"
        } else if has(b"signature") || has(b"signing") || has(b"not signed") {
            "SMB signed session required or signature invalid"
        } else if has(b"tree connect") {
            match status {
                0xc00000cc => "SMB share not found",
                0xc0000022 => "SMB share access denied",
                _ => "SMB share connection failed",
            }
        } else if has(b"session setup") {
            match status {
                0xc0000234 => "SMB account locked",
                0xc0000072 => "SMB account disabled",
                0xc0000071 => "SMB password expired",
                _ => "SMB NTLMv2 login failed. Check domain and account",
            }
        } else if has(b"negotiate") {
            "SMB2/3 negotiation failed"
        } else if has(b"socket") || has(b"connect failed") {
            "SMB connection failed. Check LAN and TCP 445"
        } else {
            match status {
                0xc0000022 => "SMB access denied",
                0xc0000034 | 0xc000003a => "SMB path not found",
                _ => fallback,
            }
        };
        Error::other(format!("{reason} (status={status:#x})"))
    }
}

fn connect(relative: &Path, cancel: &AtomicBool) -> Result<(Session, CString)> {
    check(cancel)?;
    let c = CONFIG.get().ok_or(ErrorKind::NotConnected)?;
    let mut parts = relative.components();
    let share;
    let target = if SERVER_ROOT.get() == Some(&true) {
        let Some(Component::Normal(name)) = parts.next() else {
            return Err(ErrorKind::InvalidInput.into());
        };
        let name = name
            .to_str()
            .filter(|name| valid(name))
            .ok_or(ErrorKind::InvalidInput)?;
        share = CString::new(name)?;
        share.as_c_str()
    } else {
        &c.share
    };
    let mut path = c.root.clone();
    for part in parts {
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
    let session = login(c, target, false)?;
    check(cancel)?;
    Ok((session, path))
}

fn login(c: &Config, share: &CStr, probe: bool) -> Result<Session> {
    unsafe {
        let p = smb2_init_context();
        if p.is_null() {
            return Err(Error::other("SMB initialization failed"));
        }
        let session = Session(p);
        smb2_set_timeout(p, TIMEOUT);
        smb2_set_sign(p, 1);
        smb2_set_authentication(p, 1); // SMB2_SEC_NTLMSSP (NTLMv2)
        smb2_set_password(p, c.password.as_ptr());
        if !c.domain.is_empty() {
            smb2_set_domain(p, c.domain.as_ptr());
        }
        let r = smb2_connect_share(p, c.server.as_ptr(), share.as_ptr(), c.user.as_ptr());
        if probe {
            let dialect = smb2_get_dialect(p);
            let tree = CStr::from_ptr(smb2_get_error(p))
                .to_bytes()
                .starts_with(b"Tree Connect");
            if dialect != 0 {
                log::info!("SMB_CHECK negotiation OK dialect={dialect:#x}");
            }
            if r == 0 || tree {
                log::info!("SMB_CHECK NTLMv2 and required signing OK");
            }
        }
        if r < 0 {
            if smb2_get_nterror(p) as u32 == 0xc00000cc {
                return Err(Error::new(
                    ErrorKind::NotFound,
                    "SMB share not found (0xc00000cc)",
                ));
            }
            return Err(session.failure("SMB session failed"));
        }
        Ok(session)
    }
}

pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub bytes: u64,
    pub modified: u64,
    pub version: (u64, u64, u64),
}

pub fn list(relative: &Path, cancel: &AtomicBool) -> Result<Vec<Entry>> {
    list_inner(relative, cancel, false).inspect_err(|error| {
        if !cancel.load(Ordering::Relaxed) {
            log::warn!("SMB directory failed: {error}");
        }
    })
}

fn list_inner(relative: &Path, cancel: &AtomicBool, probe: bool) -> Result<Vec<Entry>> {
    if !relative.as_os_str().is_empty() {
        let (s, path) = connect(relative, cancel)?;
        return enumerate(s, path, cancel, probe);
    }
    check(cancel)?;
    let c = CONFIG.get().ok_or(ErrorKind::NotConnected)?;
    if !c.share.is_empty() && SERVER_ROOT.get() != Some(&true) {
        match login(c, &c.share, probe) {
            Ok(session) => {
                if !SERVER_ROOT.get_or_init(|| false) {
                    check(cancel)?;
                    if probe {
                        log::info!("SMB_CHECK explicit share OK");
                    }
                    return enumerate(session, CString::new(c.root.as_bytes())?, cancel, probe);
                }
            }
            Err(e)
                if e.kind() == ErrorKind::NotFound
                    && c.root.is_empty()
                    && SERVER_ROOT.get() != Some(&false) =>
            {
                if probe {
                    log::info!("SMB_CHECK BAD_NETWORK_NAME 0xc00000cc. Using server root");
                }
                log::warn!("SMB configured share missing. Showing available disk shares");
            }
            Err(e) => return Err(e),
        }
    }
    check(cancel)?;
    let ipc = login(c, c"IPC$", probe)?;
    let shares = disk_shares(&ipc)?;
    if !SERVER_ROOT.get_or_init(|| true) {
        return Err(Error::other("SMB share mapping changed. Reopen the folder"));
    }
    check(cancel)?;
    log::info!("SMB disk shares={}", shares.len());
    Ok(shares)
}

// srvsvc NetrShareEnum level 1 provides names and types without requesting
// permissions or server paths. All pointers belong to the reply.
fn disk_shares(ipc: &Session) -> Result<Vec<Entry>> {
    #[repr(C)]
    struct Share {
        name: *const c_char,
        kind: u32,
        remark: *const c_char,
    }
    #[repr(C)]
    struct Reply {
        level: u32,
        count: u32,
        total: u32,
        shares: *const Share,
    }
    unsafe extern "C" {
        fn smb2_share_enum_sync(ctx: Handle, level: i32) -> *mut Reply;
        fn smb2_free_data(ctx: Handle, data: Handle);
    }
    let mut shares = Vec::new();
    unsafe {
        let reply = smb2_share_enum_sync(ipc.0, 1);
        let Some(list) = reply.as_ref() else {
            return Err(ipc.failure("SMB share enumeration unavailable. Configure a share name"));
        };
        if list.level == 1 && !list.shares.is_null() {
            for i in 0..list.count {
                let entry = &*list.shares.add(i as usize);
                // STYPE_DISKTREE only, excluding STYPE_SPECIAL (administrative) shares.
                if entry.kind & 0x80000003 != 0 || entry.name.is_null() {
                    continue;
                }
                let Ok(name) = CStr::from_ptr(entry.name).to_str() else {
                    continue;
                };
                if valid(name) && !name.ends_with('$') {
                    shares.push(Entry {
                        name: name.to_owned(),
                        dir: true,
                        bytes: 0,
                        modified: 0,
                        version: (0, 0, 0),
                    });
                }
            }
        }
        smb2_free_data(ipc.0, reply.cast());
    }
    if shares.is_empty() {
        return Err(Error::other(
            "No visible SMB disk shares. Check account visibility",
        ));
    }
    Ok(shares)
}

pub fn preview(relative: &Path, cancel: &AtomicBool) -> Result<Vec<Entry>> {
    let (session, path) = connect(relative, cancel)?;
    limited(session, path, cancel, false, 64)
}

fn enumerate(s: Session, path: CString, cancel: &AtomicBool, probe: bool) -> Result<Vec<Entry>> {
    limited(s, path, cancel, probe, usize::MAX)
}

fn limited(
    s: Session,
    path: CString,
    cancel: &AtomicBool,
    probe: bool,
    limit: usize,
) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    unsafe {
        let dir = smb2_opendir(s.0, path.as_ptr());
        if dir.is_null() {
            return Err(s.failure("SMB directory unavailable"));
        }
        while entries.len() < limit
            && let Some(row) = smb2_readdir(s.0, dir).as_ref()
        {
            check(cancel)?;
            let st = &row.stat;
            // Diagnostics never descend into hidden or system entries.
            if st.kind > 1
                || st.attrs & 0x400 != 0
                || row.name.is_null()
                || (probe && st.attrs & 0x06 != 0)
            {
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
                    version: (st.ino, st.ctime, st.ctime_ns),
                    modified: st
                        .mtime
                        .saturating_mul(1_000_000_000)
                        .saturating_add(st.mtime_ns),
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
            return Err(session.failure("SMB file unavailable"));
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
            // libsmb2 sync.c can return plain -1 when wait_for_reply aborts
            // the socket. A live session or a server NTSTATUS may instead
            // mean -EPERM. Never retry such denials as a network failure.
            if r == -1 && smb2_get_fd(p) < 0 && matches!(smb2_get_nterror(p), 0 | -1) {
                return Err(ErrorKind::BrokenPipe.into());
            }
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

pub(crate) fn visible(name: &str) -> bool {
    let name = name.to_lowercase();
    !name.starts_with(['.', '$', '@', '#'])
        && ![
            "password",
            "passwd",
            "credential",
            "secret",
            "private",
            "wallet",
            "token",
            "key",
            "vault",
            "system volume information",
            "密码",
            "密钥",
        ]
        .iter()
        .any(|s| name.contains(s))
}

#[cfg(not(feature = "mobile"))]
pub(crate) fn diagnostic_parent(cancel: &AtomicBool) -> Result<PathBuf> {
    let entries = list(Path::new(""), cancel)?;
    if SERVER_ROOT.get() == Some(&true) {
        return entries
            .iter()
            .find(|e| e.dir && visible(&e.name))
            .map(|e| PathBuf::from(&e.name))
            .ok_or_else(|| Error::other("No eligible share"));
    }
    Ok(PathBuf::new())
}

// Visit at most twelve folders, never deeper than one directory within
// a disk share. Skip system, hidden and potentially sensitive names.
pub(crate) fn diagnostic_file(
    entries: &[Entry],
    cancel: &AtomicBool,
    video_only: bool,
) -> Result<PathBuf> {
    fn candidate(entries: &[Entry], video_only: bool) -> Option<&Entry> {
        entries
            .iter()
            .filter(|e| visible(&e.name))
            .filter(|e| !e.dir && e.bytes > 1)
            .filter_map(|entry| {
                let path = Path::new(&entry.name);
                if video_only && !super::video(path) {
                    return None;
                }
                let ext = super::ext(path);
                if super::video(path) || super::picture::supported(&ext) {
                    Some((0, entry))
                } else if matches!(
                    ext.as_str(),
                    "pdf"
                        | "docx"
                        | "pptx"
                        | "epub"
                        | "srt"
                        | "mp3"
                        | "m4a"
                        | "flac"
                        | "wav"
                        | "ass"
                        | "zip"
                        | "cbz"
                        | "cbr"
                        | "m3u"
                        | "obj"
                        | "glb"
                        | "txt"
                        | "md"
                ) {
                    Some((1, entry))
                } else {
                    None
                }
            })
            .min_by_key(|&(rank, _)| rank)
            .map(|(_, entry)| entry)
    }

    if let Some(entry) = candidate(entries, video_only) {
        return Ok(PathBuf::from(&entry.name));
    }
    const LIMIT: usize = 12;
    let mut pending: std::collections::VecDeque<_> = entries
        .iter()
        .filter(|e| visible(&e.name))
        .filter(|e| e.dir)
        .take(LIMIT)
        .map(|e| PathBuf::from(&e.name))
        .collect();
    let mut last_error = None;
    for _ in 0..LIMIT {
        let Some(folder) = pending.pop_front() else {
            break;
        };
        let files = match list_inner(&folder, cancel, true) {
            Ok(files) => files,
            Err(e) => {
                log::info!("SMB_CHECK folder skipped {e}");
                last_error = Some(e);
                continue;
            }
        };
        log::info!(
            "SMB_CHECK directory open and enumeration OK entries={} files={}",
            files.len(),
            files.iter().filter(|e| !e.dir).count()
        );
        if let Some(entry) = candidate(&files, video_only) {
            return Ok(folder.join(&entry.name));
        }
        if SERVER_ROOT.get() == Some(&true) && folder.components().count() == 1 {
            pending.extend(
                files
                    .iter()
                    .filter(|e| visible(&e.name))
                    .filter(|e| e.dir)
                    .take(LIMIT)
                    .map(|dir| folder.join(&dir.name)),
            );
        }
    }
    Err(last_error.unwrap_or_else(|| Error::other("no eligible file in bounded search")))
}

// A diagnostic only touches its own read-only session and never traverses
// arbitrary subtrees. Read the first and last bytes of one existing file.
fn diagnose() -> Result<()> {
    use std::net::{TcpStream, ToSocketAddrs};
    use std::time::{Duration, Instant};
    let config = CONFIG.get().ok_or(ErrorKind::NotConnected)?;
    let server = config.server.to_str().map_err(|_| ErrorKind::InvalidData)?;
    let started = Instant::now();
    let addresses = (server, 445)
        .to_socket_addrs()
        .map_err(|_| Error::other("name resolution failed. Check LAN DNS or server address"))?;
    if addresses.len() == 0 {
        return Err(Error::other("no server addresses resolved"));
    }
    log::info!("SMB_CHECK name resolution OK addresses={}", addresses.len());
    let timeout = Duration::from_secs(TIMEOUT as u64);
    let mut result = Err(ErrorKind::TimedOut);
    for addr in addresses {
        result = TcpStream::connect_timeout(&addr, timeout)
            .map(|_| ())
            .map_err(|e| e.kind());
        if result.is_ok() {
            break;
        }
    }
    result.map_err(|kind| {
        Error::other(format!("TCP 445 {kind:?}. Check LAN routing and firewall"))
    })?;
    log::info!("SMB_CHECK TCP 445 OK command_timeout_s={TIMEOUT}");
    let cancel = AtomicBool::new(false);
    log::info!(
        "SMB_CHECK profile explicit_share={} start_folder={}",
        !config.share.is_empty(),
        !config.root.is_empty()
    );
    let entries = list_inner(Path::new(""), &cancel, true)?;
    if SERVER_ROOT.get() == Some(&true) {
        log::info!("SMB_CHECK disk shares OK count={}", entries.len());
    } else {
        log::info!(
            "SMB_CHECK start directory and enumeration OK entries={}",
            entries.len()
        );
    }
    let path = diagnostic_file(&entries, &cancel, false)?;
    let file = open(&path, &cancel)?;
    log::info!("SMB_CHECK file open OK");
    let read = |at| {
        let mut byte = [0];
        if file.read_at(at, &mut byte, &cancel)? != 1 {
            return Err(Error::other("short SMB read"));
        }
        Ok(byte[0])
    };
    let first = read(0)?;
    log::info!("SMB_CHECK file read OK");
    read(file.len() - 1)?;
    log::info!("SMB_CHECK random access OK");
    // Shutdown only our diagnostic connection, leaving ownership of its fd
    // with libsmb2. Exercise the production one-retry path and version guard.
    unsafe extern "C" {
        fn shutdown(fd: i32, how: i32) -> i32;
    }
    {
        let reader = file.reader.lock().map_err(|_| ErrorKind::BrokenPipe)?;
        if unsafe { shutdown(smb2_get_fd(reader.session.0), 2) } != 0 {
            return Err(Error::other("could not interrupt diagnostic connection"));
        }
    }
    if read(0)? != first {
        return Err(Error::other("file changed during reconnect"));
    }
    log::info!(
        "SMB_CHECK reconnect OK total_ms={}",
        started.elapsed().as_millis()
    );
    Ok(())
}
