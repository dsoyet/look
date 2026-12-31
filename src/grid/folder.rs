//! Folder previews use the Grid workers, existing thumbnail ledger and Gallery store.
use super::*;
use gallery::disk::{Cache, Key as DiskKey, Sample};
use std::sync::Weak;
type Size = [u32; 2];
const LIMIT: usize = 64;
const CANDIDATES: usize = 16;
const POLICY: u64 = u64::from_le_bytes(*b"ord1vid1");

fn store() -> Option<&'static Cache> {
    #[cfg(windows)]
    return thumbnails::cache();
    #[cfg(target_os = "android")]
    return memory::disk();
}

fn remote(_p: &Path) -> bool {
    #[cfg(windows)]
    return false;
    #[cfg(target_os = "android")]
    return source::relative(_p).is_some();
}

fn folder_key(path: &Path, frames: usize, size: Size) -> DiskKey {
    // The address is stable across content changes. Versions are in the
    // checksummed manifest, so a cache hit never needs to open the directory.
    let mut name = if remote(path) {
        b"smb-folder-v1".to_vec()
    } else {
        b"local-folder-v1".to_vec()
    };
    name.extend_from_slice(path.as_os_str().as_encoded_bytes());
    DiskKey::new(&name, 1, 1, 0, frames, size, POLICY)
}

fn version(stamp: Stamp) -> [u8; 48] {
    let mut bytes = [0; 48];
    if let Some(t) = stamp {
        let ns =
            t.0.duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
        bytes[..16].copy_from_slice(&ns.to_le_bytes());
        bytes[16..24].copy_from_slice(&t.1.to_le_bytes());
        #[cfg(windows)]
        bytes[24..32].copy_from_slice(&t.2.to_le_bytes());
        #[cfg(target_os = "android")]
        for (i, n) in [t.2.0, t.2.1, t.2.2].into_iter().enumerate() {
            bytes[24 + i * 8..32 + i * 8].copy_from_slice(&n.to_le_bytes());
        }
    }
    bytes
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Dependency {
    id: [u8; 16],
    version: [u8; 48],
    local: String,
    video: bool,
    pts: i64,
}

fn dependency(e: &Entry, frames: usize, size: Size) -> Option<Dependency> {
    e.stamp?;
    let video = video(&e.path);
    #[cfg(windows)]
    let key = DiskKey::windows(
        &e.path,
        0,
        if video { frames } else { 1 },
        size,
        u64::from_le_bytes(if video { *b"ffvr1801" } else { *b"canvas01" }),
    )?;
    #[cfg(target_os = "android")]
    let key = *cache_keys(&e.path, e.stamp, 0..1, frames, size).first()?;
    let local = if remote(&e.path) {
        String::new()
    } else {
        e.path.file_name()?.to_str()?.to_owned()
    };
    Some(Dependency {
        id: key.identity(),
        version: version(e.stamp),
        local,
        video,
        pts: 0,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Manifest {
    retry_at: u64,
    directory: [u8; 48],
    selected: Vec<Dependency>,
}
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
impl Manifest {
    fn encode(&self) -> Vec<u8> {
        let mut bytes = b"LC01".to_vec();
        bytes.extend(self.directory);
        bytes.extend(self.retry_at.to_le_bytes());
        bytes.push(self.selected.len() as u8);
        for d in &self.selected {
            bytes.extend(d.id);
            bytes.extend(d.version);
            bytes.push(u8::from(d.video));
            bytes.extend(d.pts.to_le_bytes());
            bytes.extend((d.local.len() as u16).to_le_bytes());
            bytes.extend(d.local.as_bytes());
        }
        bytes
    }
    fn decode(mut bytes: &[u8]) -> Option<Self> {
        fn field<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
            Some(*bytes.split_off(..N)?.first_chunk()?)
        }
        if &field::<4>(&mut bytes)? != b"LC01" {
            return None;
        }
        let directory = field(&mut bytes)?;
        let retry_at = u64::from_le_bytes(field(&mut bytes)?);
        let count = *bytes.split_off_first()?;
        if !(1..=4).contains(&count) {
            return None;
        }
        let mut selected = Vec::new();
        for _ in 0..count {
            let id = field(&mut bytes)?;
            let version = field(&mut bytes)?;
            let video = match bytes.split_off_first()? {
                0 => false,
                1 => true,
                _ => return None,
            };
            let pts = i64::from_le_bytes(field(&mut bytes)?);
            let len = u16::from_le_bytes(field(&mut bytes)?) as usize;
            let name = std::str::from_utf8(bytes.split_off(..len)?).ok()?;
            if !name.is_empty()
                && (name.contains(['/', '\\', ':', '\0']) || Path::new(name).file_name()? != name)
            {
                return None;
            }
            selected.push(Dependency {
                id,
                version,
                video,
                pts,
                local: name.to_owned(),
            });
        }
        bytes.is_empty().then_some(Self {
            retry_at,
            directory,
            selected,
        })
    }
    fn matches(&self, candidates: &[(Entry, Dependency)]) -> bool {
        self.selected.len() == candidates.len().min(4)
            && self.selected.iter().zip(candidates).all(|(a, (_, b))| {
                a.id != [0; 16] && a.version == b.version && a.id == b.id && a.video == b.video
            })
    }
}

type Identity = (PathBuf, Stamp, usize);
struct WeakTile {
    tile: Weak<Resident>,
    size: Size,
    video: bool,
}
// Entries are weak pointers into the existing L1. Only a live folder or
// ordinary Grid slot retains a texture. No additional cache budget.
#[derive(Default)]
pub(super) struct Catalog {
    covers: Mutex<HashMap<Identity, WeakTile>>,
    pending: Mutex<HashMap<Identity, Weak<Job>>>,
    indices: Mutex<HashMap<PathBuf, Weak<Index>>>,
}
pub(super) struct Index {
    observed: Instant,
    stamp: Stamp,
    entries: Vec<Entry>,
}

impl Catalog {
    pub fn remember(&self, path: &Path, files: &[Entry]) -> Arc<Index> {
        let entries = files
            .iter()
            .filter(|e| !e.dir)
            .take(CANDIDATES)
            .cloned()
            .collect();
        let stamp = if remote(path) { None } else { stamp(path) };
        let index = Arc::new(Index {
            observed: Instant::now(),
            stamp,
            entries,
        });
        let mut indices = self.indices.lock().unwrap();
        indices.retain(|_, v| v.strong_count() > 0);
        indices.insert(path.to_owned(), Arc::downgrade(&index));
        index
    }

    fn key(e: &Entry, frames: usize) -> Identity {
        (e.path.clone(), if e.dir { None } else { e.stamp }, frames)
    }
    pub fn publish(&self, e: &Entry, frames: usize, c: &Cached) {
        if c.failed || (!e.dir && e.stamp.is_none()) {
            return;
        }
        let mut slots = self.covers.lock().unwrap();
        if slots.len() >= slots.capacity() {
            slots.retain(|_, v| v.tile.strong_count() > 0);
        }
        let id = Self::key(e, frames);
        if slots.get(&id).is_some_and(|s| {
            s.size != c.size && adequate(s.size, c.size) && s.tile.strong_count() > 0
        }) {
            return;
        }
        slots.insert(
            id,
            WeakTile {
                tile: Arc::downgrade(&c.tile),
                size: c.size,
                video: c.video,
            },
        );
    }
    pub fn find(&self, e: &Entry, frames: usize, size: Size) -> Option<Data> {
        let tiles = self.covers.lock().unwrap();
        let c = tiles.get(&Self::key(e, frames))?;
        adequate(c.size, size).then_some(())?;
        Some(Data::Shared(c.tile.upgrade()?, c.video, c.size))
    }
    pub fn claim(&self, e: &Entry, frames: usize, job: &Arc<Job>) -> bool {
        let mut pending = self.pending.lock().unwrap();
        let k = Self::key(e, frames);
        if let Some(other) = pending.get(&k).and_then(Weak::upgrade)
            && !other.stopped()
            && !Arc::ptr_eq(&other, job)
        {
            return false;
        }
        if pending.len() >= pending.capacity() {
            pending.retain(|_, v| v.strong_count() > 0);
        }
        pending.insert(k, Arc::downgrade(job));
        true
    }
}

fn candidates(e: &Entry, cat: &Catalog, stop: &AtomicBool) -> Option<(Vec<Entry>, usize)> {
    let path = &e.path;
    let known = cat
        .indices
        .lock()
        .unwrap()
        .get(path)
        .and_then(Weak::upgrade);
    if let Some(index) = &known
        && remote(path)
        && index.observed.elapsed() < Duration::from_secs(10)
    {
        return Some((index.entries.clone(), 0));
    }
    if let Some(index) = known
        && !remote(path)
        && index.stamp.is_some()
        && index.stamp == stamp(path)
    {
        let mut entries = index.entries.clone();
        for file in &mut entries {
            file.stamp = stamp(&file.path);
        }
        return Some((entries, 0));
    }
    #[cfg(target_os = "android")]
    if let Some(relative) = source::relative(path) {
        let mut files = smb::preview(relative, stop)
            .ok()?
            .into_iter()
            .filter(|f| !f.dir)
            .map(|f| Entry {
                path: path.join(f.name),
                dir: false,
                stamp: std::time::UNIX_EPOCH
                    .checked_add(Duration::from_nanos(f.modified))
                    .filter(|_| f.modified != 0)
                    .map(|t| (t, f.bytes, f.version)),
            })
            .collect::<Vec<_>>();
        order::sort(&mut files);
        files.truncate(CANDIDATES);
        return Some((files, 1));
    }
    let mut files = fs::read_dir(path)
        .ok()?
        .take(LIMIT)
        .take_while(|_| !stop.load(Ordering::Relaxed))
        .flatten()
        .filter_map(|file| {
            let ty = file.file_type().ok()?;
            if !ty.is_file() && !(cfg!(windows) && ty.is_symlink() && file.path().is_file()) {
                return None;
            }
            Some(Entry {
                path: file.path(),
                dir: false,
                stamp: None,
            })
        })
        .collect::<Vec<_>>();
    order::sort(&mut files);
    files.truncate(CANDIDATES);
    for f in &mut files {
        f.stamp = stamp(&f.path);
    }
    Some((files, 1))
}

#[derive(Clone)]
struct Part {
    info: Dependency,
    tile: Arc<Resident>,
}
#[derive(Clone)]
pub(super) struct Workset {
    started: Instant,
    scan: usize,
    hits: usize,
    decoded: usize,
    folder_version: [u8; 48],
    todo: VecDeque<(Entry, Dependency)>,
    parts: Vec<Part>,
    complete: bool,
}
pub(super) struct State {
    info: Mutex<Manifest>,
    // Retain prefetches through the normal L1 ledger. Pressure may detach
    // these references independently of the visible composite.
    children: Mutex<Vec<Part>>,
    next: Mutex<Instant>,
    continuation: Option<Workset>,
}
impl State {
    pub fn fallback() -> Self {
        Self {
            info: Mutex::new(Manifest {
                directory: [0; 48],
                selected: Vec::new(),
                retry_at: 0,
            }),
            children: Mutex::new(Vec::new()),
            next: Mutex::new(Instant::now() + Duration::from_secs(30)),
            continuation: None,
        }
    }
    pub fn trim(&self) {
        self.children.lock().unwrap().clear();
    }
    pub fn invalidate(&self) {
        *self.next.lock().unwrap() = Instant::now();
    }
}
pub(super) enum Update {
    Disk(Instant, Picture, Manifest),
    Draw(Box<Workset>, Option<(Entry, Dependency, Box<Data>)>),
}
#[allow(clippy::too_many_arguments)]
fn event(
    _i: usize,
    _source: &str,
    _scans: usize,
    _info: &Manifest,
    _decoded: usize,
    _composed: usize,
    _verified: bool,
    _since: Instant,
    _hits: usize,
) {
    #[cfg(all(
        target_os = "android",
        not(feature = "mobile"),
        not(feature = "startup-test")
    ))]
    if xr_backend::SHARED_THUMBNAILS.load(Ordering::Relaxed) != 2 {
        return;
    }
    #[cfg(any(
        feature = "bench",
        feature = "scroll-test",
        all(target_os = "android", not(feature = "mobile"))
    ))]
    {
        let msg = format!(
            "mosaic index={} source={} scanned={} children={} videos={} decoded={} composed={} verified={} us={} hits={}",
            _i,
            _source,
            _scans,
            _info.selected.len(),
            _info.selected.iter().filter(|d| d.video).count(),
            _decoded,
            _composed,
            u8::from(_verified),
            _since.elapsed().as_micros(),
            _hits
        );
        #[cfg(feature = "bench")]
        trace!("{msg}");
        #[cfg(target_os = "android")]
        log::info!("M32 {msg}");
    }
}
pub fn returned(i: usize, c: &Cached) {
    if let Some(state) = c.tile.folder.get() {
        state.invalidate();
        event(
            i,
            "memory",
            0,
            &state.info.lock().unwrap(),
            0,
            0,
            false,
            Instant::now(),
            1,
        );
    }
}

fn lookup(job: &Job, key: &DiskKey, since: Instant) -> Option<Update> {
    let sample = store()?.load(key)?;
    let info = Manifest::decode(&sample.manifest)?;
    if job.stopped() || sample.video {
        return None;
    }
    #[cfg(windows)]
    let pic = Picture::restored(sample);
    #[cfg(target_os = "android")]
    let pic = job
        .proxy
        .sampler
        .upgrade()?
        .restore_rgba(&sample.pixels, sample.extent, 0)
        .ok()?;
    Some(Update::Disk(since, pic, info))
}

fn unchanged(entry: &Entry, m: &Manifest, frames: usize, size: Size, cat: &Catalog) -> bool {
    if m.retry_at == 0
        && let Some(index) = cat
            .indices
            .lock()
            .unwrap()
            .get(&entry.path)
            .and_then(Weak::upgrade)
        && !remote(&entry.path)
        && (index.entries.len().min(4) != m.selected.len()
            || index.entries.iter().zip(&m.selected).any(|(file, member)| {
                file.path.file_name() != Some(std::ffi::OsStr::new(&member.local))
            }))
    {
        return false;
    }
    if (m.retry_at != 0 && !(1..=600).contains(&m.retry_at.saturating_sub(now_secs())))
        || remote(&entry.path)
        || m.directory == [0; 48]
        || version(stamp(&entry.path)) != m.directory
    {
        return false;
    }
    m.selected.iter().all(|d| {
        if d.local.is_empty() {
            return false;
        }
        let path = entry.path.join(&d.local);
        let item = Entry {
            stamp: stamp(&path),
            path,
            dir: false,
        };
        version(item.stamp) == d.version
            && dependency(&item, frames, size).is_some_and(|new| new.id == d.id)
    })
}

fn load(
    b: &mut Batch,
    entry: &Entry,
    frames: usize,
    cat: &Catalog,
    previous: Option<Arc<Resident>>,
) {
    let now = Instant::now();
    let size = b.size;
    let path = &entry.path;
    let state = previous.as_ref().and_then(|t| t.folder.get());
    let mut work = if let Some(work) = state.and_then(|s| s.continuation.clone()) {
        work
    } else {
        if state.is_none()
            && let Some(data) = lookup(&b.job, &folder_key(path, frames, size), now)
        {
            b.items.push_back(Data::Mosaic(Box::new(data)));
            return;
        }
        let prior = state.map(|s| {
            *s.next.lock().unwrap() = now + Duration::from_secs(if remote(path) { 30 } else { 5 });
            s.info.lock().unwrap().clone()
        });
        if let Some(m) = &prior
            && unchanged(entry, m, frames, size, cat)
        {
            event(b.key.0, "verified", 0, m, 0, 0, true, now, 1);
            return;
        }
        let Some((paths, scan)) = candidates(entry, cat, &b.job.stop) else {
            if previous.is_none() {
                fallback_tile(b, path);
            }
            return;
        };
        let dir = if remote(path) {
            version(entry.stamp)
        } else {
            version(stamp(path))
        };
        let files = paths
            .into_iter()
            .map(|e| {
                let d = dependency(&e, frames, size).unwrap_or_else(|| Dependency {
                    id: [0; 16],
                    local: String::new(),
                    version: version(e.stamp),
                    video: video(&e.path),
                    pts: 0,
                });
                (e, d)
            })
            .collect::<Vec<_>>();
        if let (Some(m), Some(state)) = (&prior, state)
            && m.matches(&files)
        {
            let mut verified = state.info.lock().unwrap();
            verified.directory = dir;
            verified.retry_at = 0;
            drop(verified);
            event(b.key.0, "verified", scan, m, 0, 0, true, now, 1);
            return;
        }
        Workset {
            started: now,
            scan,
            hits: 0,
            decoded: 0,
            folder_version: dir,
            todo: files.into(),
            parts: Vec::new(),
            complete: true,
        }
    };
    // Yield to the planner between children. Do not retain an extractor
    // or an imported decoder image while waiting for other slots.
    while let Some((e, dep)) = work.todo.pop_front() {
        if b.job.stopped() {
            return;
        }
        #[cfg(target_os = "android")]
        if b.job.proxy.gate.playing() {
            return;
        }
        let item = if let Some(hit) = cat.find(&e, frames, size) {
            Some(hit)
        } else {
            if !cat.claim(&e, frames, &b.job) {
                return;
            }
            let mut job = Job::thumbnail(b.job.proxy.clone(), size);
            job.stop = b.job.stop.clone();
            let mut child = Batch {
                #[cfg(target_os = "android")]
                disk_keys: cache_keys(&e.path, e.stamp, 0..1, frames, size),
                #[cfg(target_os = "android")]
                failure: Default::default(),
                job: Arc::new(job),
                key: (usize::MAX, 0),
                end: 1,
                size,
                items: VecDeque::new(),
            };
            child.file(&e.path, frames);
            child.items.pop_front()
        };
        let Some(item) = item.filter(|d| !matches!(d, Data::Miss | Data::Content(_, true))) else {
            // A transient failure cannot become a permanently valid choice.
            work.complete = false;
            continue;
        };
        let hit = match &item {
            Data::Shared(..) => true,
            #[cfg(target_os = "android")]
            Data::Restored(..) => true,
            #[cfg(windows)]
            Data::Image(Raster::Restored(_)) => true,
            #[cfg(windows)]
            Data::Video(pic) => pic.is_restored(),
            _ => false,
        };
        work.hits += usize::from(hit);
        work.decoded += usize::from(!hit && dep.video);
        if work.parts.len() == 3 {
            work.todo.clear();
        }
        b.items.push_back(Data::Mosaic(Box::new(Update::Draw(
            Box::new(work),
            Some((e, dep, Box::new(item))),
        ))));
        return;
    }
    if work.parts.is_empty() {
        if previous.is_none() || !remote(path) || work.complete {
            fallback_tile(b, path);
        }
    } else {
        b.items
            .push_back(Data::Mosaic(Box::new(Update::Draw(Box::new(work), None))));
    }
}

fn fallback_tile(b: &mut Batch, path: &Path) {
    b.items.push_back(Data::Content(
        fallback(path, true, View::new(b.size[0], b.size[1])),
        true,
    ));
}

pub(super) fn schedule(g: &Grid, i: usize) -> Option<(Arc<Job>, Work)> {
    let key = (i, 0);
    let size = g.size(i);
    let frames = g.options.frames;
    let current = g.folder.cache.get(&key).filter(|c| c.covers(size));
    if let Some(c) = current {
        let state = c.tile.folder.get()?;
        if *state.next.lock().unwrap() > Instant::now() {
            return None;
        }
    }
    let entry = g.folder.files[i].clone();
    let old = current.filter(|c| !c.failed).map(|c| c.tile.clone());
    let ledger = g.ledger.clone();
    let cat = &ledger.catalog;
    let job = Arc::new(Job::thumbnail(g.proxy.clone(), size));
    if !cat.claim(&entry, frames, &job) {
        return None;
    }
    let hit = old
        .is_none()
        .then(|| cat.find(&entry, frames, size))
        .flatten();
    let mut batch = Batch {
        key,
        end: 1,
        size,
        job: job.clone(),
        items: VecDeque::new(),
        #[cfg(target_os = "android")]
        failure: Default::default(),
        #[cfg(target_os = "android")]
        disk_keys: vec![],
    };
    Some((
        job,
        Box::new(move || {
            if let Some(data) = hit {
                batch.items.push_back(data)
            } else if !batch.job.stopped()
                && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    load(&mut batch, &entry, frames, &ledger.catalog, old)
                }))
                .is_err()
            {
                fallback_tile(&mut batch, &entry.path)
            }
            send(&batch.job.proxy.clone(), Reply::Ready(batch));
        }),
    ))
}

fn cached(tile: Arc<Resident>, video: bool, size: Size) -> Cached {
    Cached {
        tile,
        video,
        size,
        failed: false,
        retry: None,
        done: 0,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn upload(
    g: &mut gpu::Gpu,
    #[cfg(windows)] r: &mut Renderer,
    #[cfg(target_os = "android")] r: &Renderer,
    ledger: &Arc<Ledger>,
    index: usize,
    folder: &Entry,
    size: Size,
    frames: usize,
    data: Update,
) -> Cached {
    let (tile, info, continuation, children, delay) = match data {
        Update::Disk(start, pic, info) => {
            #[cfg(windows)]
            let tile = r.upload(&pic);
            #[cfg(target_os = "android")]
            let tile = video_tile(r, &pic);
            event(index, "disk", 0, &info, 0, 0, false, start, 1);
            // Do not schedule revalidation until the restored tile can be drawn.
            (tile, info, None, vec![], Duration::from_secs(1))
        }
        Update::Draw(mut work, new) => {
            if let Some((e, mut info, d)) = new {
                #[cfg(target_os = "android")]
                let persist = matches!(
                    &*d,
                    Data::Video(_) | Data::Content(Output::Scene(Kind::Picture, _), false)
                );
                let child = match *d {
                    Data::Shared(t, video, s) => cached(t, video, s),
                    #[cfg(windows)]
                    Data::Video(pic) => cached(ledger.hold(r.upload(&pic)), true, size),
                    #[cfg(windows)]
                    Data::Image(image) => cached(ledger.hold(image.tile(g, r, size)), false, size),
                    #[cfg(target_os = "android")]
                    Data::Video(pic) => cached(ledger.hold(video_tile(r, &pic)), true, size),
                    #[cfg(target_os = "android")]
                    Data::Restored(pic, video) => {
                        cached(ledger.hold(video_tile(r, &pic)), video, size)
                    }
                    Data::Content(o, false) => cached(
                        ledger.hold(r.tile(&g.thumbnail(o, size), size)),
                        false,
                        size,
                    ),
                    _ => unreachable!(),
                };
                info.pts = child.tile.pts;
                #[cfg(target_os = "android")]
                if persist
                    && info.id != [0; 16]
                    && let Some(cache) = store()
                {
                    // The worker has already verified the file version.
                    let key = DiskKey::from_identity(info.id, size);
                    gallery::thumbnails::persist_texture(
                        &g.device,
                        &g.queue,
                        cache,
                        key,
                        Sample {
                            pts: info.pts,
                            video: child.video,
                            extent: size,
                            viewport: size,
                            ..Default::default()
                        },
                        None,
                        &child.tile.view,
                    );
                }
                ledger.catalog.publish(&e, frames, &child);
                work.parts.push(Part {
                    info,
                    tile: child.tile,
                });
            }
            let info = Manifest {
                // A failed candidate does not invalidate the other covers.
                // Revisit its priority after a cool-down even across restarts.
                retry_at: if work.complete { 0 } else { now_secs() + 120 },
                directory: work.folder_version,
                selected: work.parts.iter().map(|p| p.info.clone()).collect(),
            };
            let parts = work
                .parts
                .iter()
                .map(|p| p.tile.clone())
                .collect::<Vec<_>>();
            let target = mosaic(g, r, &folder.path, size, &parts);
            let tile = r.tile(&target, size);
            if work.todo.is_empty() {
                if info.selected.iter().all(|d| d.id != [0; 16])
                    && let Some(cache) = store()
                {
                    gallery::thumbnails::persist_texture(
                        &g.device,
                        &g.queue,
                        cache,
                        folder_key(&folder.path, frames, size),
                        Sample {
                            manifest: info.encode(),
                            extent: size,
                            viewport: size,
                            aspect: size[0] as f32 / size[1] as f32,
                            ..Default::default()
                        },
                        None,
                        &target,
                    );
                }
                event(
                    index,
                    if work.hits == work.parts.len() {
                        "children"
                    } else {
                        "cold"
                    },
                    work.scan,
                    &info,
                    work.decoded,
                    work.parts.len(),
                    false,
                    work.started,
                    work.hits,
                );
                (
                    tile,
                    info,
                    None,
                    work.parts,
                    Duration::from_secs(if remote(&folder.path) { 30 } else { 5 }),
                )
            } else {
                (tile, info, Some(*work), vec![], Duration::ZERO)
            }
        }
    };
    let tile = ledger.hold(tile);
    let _ = tile.folder.set(State {
        info: Mutex::new(info),
        children: Mutex::new(children),
        next: Mutex::new(Instant::now() + delay),
        continuation,
    });
    cached(tile, false, size)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_folders_wait_but_can_be_invalidated() {
        let state = State::fallback();
        assert!(*state.next.lock().unwrap() > Instant::now());
        state.invalidate();
        assert!(*state.next.lock().unwrap() <= Instant::now());
    }

    #[test]
    fn stable_manifest_checks_versions_and_limits() {
        let mut m = Manifest {
            retry_at: 0,
            directory: [1; 48],
            selected: vec![],
        };
        for n in 1..=4 {
            m.selected.push(Dependency {
                id: [n; 16],
                local: format!("片{n}.mp4"),
                version: [n; 48],
                pts: i64::from(n) * 1000,
                video: true,
            });
            assert_eq!(Manifest::decode(&m.encode()), Some(m.clone()));
        }
        let mut refs: Vec<_> = m
            .selected
            .iter()
            .map(|d| {
                (
                    Entry {
                        path: d.local.clone().into(),
                        stamp: None,
                        dir: false,
                    },
                    d.clone(),
                )
            })
            .collect();
        assert!(m.matches(&refs));
        refs.push((refs[0].0.clone(), refs[0].1.clone()));
        assert!(m.matches(&refs));
        let original = refs[0].1.id;
        refs[0].1.id = [0; 16];
        m.selected[0].id = [0; 16];
        assert!(!m.matches(&refs));
        m.selected[0].id = original;
        refs[0].1.id = original;
        refs[1].1.version = [0; 48];
        assert!(!m.matches(&refs));
        refs.remove(1);
        assert!(!m.matches(&refs));
        m.selected[0].local = "../outside".into();
        assert!(Manifest::decode(&m.encode()).is_none());
        assert!(Manifest::decode(&[0; 64]).is_none());
    }
}
