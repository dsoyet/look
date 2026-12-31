//! Directory workers use only the name and the enumerated entry type.
use super::*;
use std::ffi::OsString;

fn group(path: &Path, dir: bool) -> u8 {
    if dir {
        return 2;
    }
    if video(path) {
        return 0;
    }
    match ext(path).as_str() {
        e if picture::supported(e) => 1,
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp"
        | "csv" | "rtf" => 3,
        "mp3" | "flac" | "wav" | "aac" | "m4a" | "ogg" | "opus" | "wma" => 5,
        "cbz" | "cbr" => 6,
        e if archive::supported(e) => 6,
        "obj" | "gltf" | "glb" => 7,
        "srt" | "ass" | "ssa" | "vtt" | "lrc" | "sub" | "subtrans" => 8,
        "md" | "mdown" | "markdown" => 4,
        e if !e.is_empty() && text::supported(e) => 4,
        _ => 8,
    }
}

// Shorter spellings break equal numeric runs. Retain the exact source name as
// the last tie-breaker, even where Unicode conversion is lossy.
pub(super) fn key(path: &Path, dir: bool) -> (u8, Vec<u32>, usize, OsString) {
    let name = path.file_name().unwrap_or(path.as_os_str());
    (
        group(path, dir),
        archive::natural_key(Path::new(name)),
        name.len(),
        name.to_owned(),
    )
}

#[cfg(any(
    feature = "bench",
    feature = "scroll-test",
    all(target_os = "android", not(feature = "mobile"))
))]
pub(super) fn report(files: &[Entry]) {
    let mut groups = [0usize; 9];
    for f in files {
        groups[group(&f.path, f.dir) as usize] += 1;
    }
    let violations = files
        .windows(2)
        .filter(|w| key(&w[0].path, w[0].dir) > key(&w[1].path, w[1].dir))
        .count();
    let groups = groups.map(|n| n.to_string()).join(",");
    let msg = format!(
        "M32 order count={} groups={groups} violations={violations}",
        files.len()
    );
    #[cfg(feature = "bench")]
    trace!("{msg}");
    #[cfg(target_os = "android")]
    log::info!("{msg}");
}

pub(super) fn sort(files: &mut [Entry]) {
    files.sort_by_cached_key(|e| key(&e.path, e.dir));
}

// Directory covers retain their last image during asynchronous validation.
// Regular files require a reliable, unchanged version for every cached slot.
fn remap<T>(
    cache: HashMap<Key, T>,
    old: &[Entry],
    current: &[Entry],
    indices: &HashMap<&Path, usize>,
) -> HashMap<Key, T> {
    cache
        .into_iter()
        .filter_map(|((i, slot), value)| {
            let before = old.get(i)?;
            let &j = indices.get(before.path.as_path())?;
            let after = &current[j];
            (before.dir == after.dir
                && (before.dir || (before.stamp.is_some() && before.stamp == after.stamp)))
                .then_some(((j, slot), value))
        })
        .collect()
}

impl Folder {
    pub(super) fn restore(
        &mut self,
        old: Folder,
        files: &[Entry],
        options: Options,
        screen: [u32; 2],
    ) {
        if files.is_empty() {
            return;
        }
        let indices: HashMap<_, _> = files
            .iter()
            .enumerate()
            .map(|(i, f)| (f.path.as_path(), i))
            .collect();
        let anchor = old.anchor.min(old.files.len().saturating_sub(1));
        self.anchor = old
            .files
            .get(anchor)
            .and_then(|f| indices.get(f.path.as_path()).copied())
            .unwrap_or_else(|| anchor.min(files.len() - 1));
        #[cfg(not(feature = "mobile"))]
        {
            self.pos = (self.anchor / options.count()) as f32;
        }
        #[cfg(feature = "mobile")]
        {
            let n = options.n;
            let rows = (self.anchor / n) as f32 - (anchor / n) as f32;
            self.pos = (old.pos + rows / n as f32).clamp(0., mobile::limit(files.len(), n));
        }
        self.frame = old.frame;
        self.cache = remap(old.cache, &old.files, files, &indices);
        // A moved cell can be a pixel larger at a rounded column or row edge.
        let stale: Vec<_> = self
            .cache
            .iter()
            .filter_map(|(&(i, slot), tile)| {
                (slot > 0 && !tile.covers(options.size(screen, i)))
                    .then_some((i, batch_start(slot)))
            })
            .collect();
        for (i, batch) in stale {
            if let Some(base) = self.cache.get_mut(&(i, 0)) {
                base.done &= !(1 << batch);
            }
        }
    }
}

/// Input records are a d/f tag, UTF-8 name and NUL. Only indices leave the process.
#[cfg(all(windows, feature = "bench"))]
pub(crate) fn report_order() -> Result<()> {
    use std::io::{self, Write};
    let mut keys = Vec::new();
    for (i, record) in io::stdin().lock().split(0).enumerate() {
        let record = record?;
        ensure!(
            matches!(record.first(), Some(b'd' | b'f')) && record.len() > 1,
            "Invalid directory entry"
        );
        let name = std::str::from_utf8(&record[1..])?;
        keys.push((key(Path::new(name), record[0] == b'd'), i));
    }
    keys.sort_unstable();
    let mut out = io::BufWriter::new(io::stdout().lock());
    for ((group, ..), i) in keys {
        writeln!(out, "{i} {group}")?;
    }
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, version: u64) -> Entry {
        Entry {
            path: name.into(),
            dir: false,
            stamp: Some((std::time::UNIX_EPOCH, version, 0)),
        }
    }

    #[test]
    fn groups_use_names_and_metadata_only() {
        let mut files = [
            "a.srt",
            "mesh.glb",
            "book.cbz",
            "a.ogg",
            "x.ts",
            "book.pdf",
            "folder.mp4",
            "RAW.HEIC",
            "VR180.MP4",
        ]
        .map(|name| file(name, 1));
        files[6].dir = true;
        sort(&mut files);
        assert_eq!(
            files.each_ref().map(|e| group(&e.path, e.dir)),
            [0, 1, 2, 3, 4, 5, 6, 7, 8]
        );
    }

    #[test]
    fn numbers_case_and_spelling_break_ties() {
        let mut files = [
            "章10.jpg",
            "章002.jpg",
            "章2.jpg",
            "章2.JPG",
            "a01x2.jpg",
            "A1x10.jpg",
            "章100000000000000000000.jpg",
            "章99999999999999999999.jpg",
        ]
        .map(|s| file(s, 1));
        sort(&mut files);
        assert_eq!(
            files.map(|e| e.path),
            [
                "a01x2.jpg",
                "A1x10.jpg",
                "章2.JPG",
                "章2.jpg",
                "章002.jpg",
                "章10.jpg",
                "章99999999999999999999.jpg",
                "章100000000000000000000.jpg"
            ]
            .map(PathBuf::from)
        );
    }

    #[test]
    fn changed_and_deleted_versions_cannot_steal_another_slot() {
        let old = [
            file("first", 1),
            file("removed", 1),
            file("changed", 1),
            file("unversioned", 1),
        ];
        let mut files = [
            file("inserted", 1),
            file("changed", 2),
            file("first", 1),
            file("unversioned", 1),
        ];
        files[1].stamp = Some((std::time::UNIX_EPOCH, 1, 1));
        files[3].stamp = None;
        let indices = files
            .iter()
            .enumerate()
            .map(|(i, f)| (f.path.as_path(), i))
            .collect();
        let cache = HashMap::from([
            ((0, 0), 25),
            ((0, 7), 74),
            ((1, 0), 0),
            ((2, 0), 0),
            ((3, 0), 0),
        ]);
        assert_eq!(
            remap(cache, &old, &files, &indices),
            HashMap::from([((2, 0), 25), ((2, 7), 74)])
        );
    }
}
