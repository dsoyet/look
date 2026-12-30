use super::*;
use app::Key;

// The empty path is the virtual parent of the drive roots.
pub(super) type Branches = Vec<(PathBuf, std::io::Result<Vec<PathBuf>>)>;

fn children(
    path: &Path,
    #[cfg(target_os = "android")] cancel: &AtomicBool,
) -> std::io::Result<Vec<PathBuf>> {
    #[cfg(windows)]
    if path.as_os_str().is_empty() {
        return platform::roots();
    }
    #[cfg(target_os = "android")]
    if let Some(relative) = source::relative(path) {
        return Ok(smb::list(relative, cancel)?
            .into_iter()
            .filter(|e| e.dir)
            .map(|e| path.join(e.name))
            .collect());
    }
    let mut dirs = vec![];
    for e in fs::read_dir(path)? {
        #[cfg(target_os = "android")]
        if cancel.load(Ordering::Relaxed) {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        let e = e?;
        if e.file_type()
            .is_ok_and(|t| t.is_dir() || (cfg!(windows) && t.is_symlink() && e.path().is_dir()))
        {
            dirs.push(e.path());
        }
    }
    Ok(dirs)
}

#[derive(Default)]
pub(super) struct Tree {
    open: bool,
    current: PathBuf,
    selected: PathBuf,
    // Only expanded branches are stored. None denotes an outstanding read.
    branches: HashMap<PathBuf, Option<Vec<PathBuf>>>,
    rows: Vec<(PathBuf, usize)>,
    width: f32,
    offset: usize,
    wheel: f32,
}

struct Layout {
    x: f32,
    y: f32,
    width: f32,
    line: f32,
    count: usize,
}

impl Layout {
    fn indent(&self, depth: usize) -> f32 {
        self.x + (depth as f32 * self.line * 0.6).min(self.width * 0.55)
    }
}

impl Tree {
    fn rebuild(&mut self) {
        self.rows.clear();
        self.width = 0.;
        let mut stack = vec![(Path::new(""), 0)];
        while let Some((path, depth)) = stack.pop() {
            if depth > 0 {
                // Estimate the content width in line heights, including both icons.
                let name = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy();
                let units: f32 = name
                    .chars()
                    .map(|c| if c.is_ascii() { 0.32 } else { 0.58 })
                    .sum();
                self.width = self.width.max(1.8 + (depth - 1) as f32 * 0.6 + units);
                self.rows.push((path.to_owned(), depth - 1));
            }
            if let Some(Some(children)) = self.branches.get(path) {
                stack.extend(children.iter().rev().map(|p| (p.as_path(), depth + 1)));
            }
        }
    }

    fn index(&self) -> Option<usize> {
        self.rows.iter().position(|(p, _)| *p == self.selected)
    }

    fn layout(&mut self, [width, height]: [u32; 2], w: &impl Ui) -> Layout {
        let scale = w.scale_factor();
        let line = (34. * scale).round().min(height as f32).max(1.);
        let count = ((height as f32 * 0.84 / line) as usize)
            .max(1)
            .min(self.rows.len());
        self.offset = self.offset.min(self.rows.len() - count);
        let width_px = (line * self.width.min(15.)).min(width as f32);
        Layout {
            x: ((width as f32 - width_px) / 2.).round(),
            y: ((height as f32 - count as f32 * line) / 2.).round(),
            width: width_px,
            line,
            count,
        }
    }

    fn reveal(&mut self, screen: [u32; 2], w: &impl Ui) {
        if let Some(i) = self.index() {
            let n = self.layout(screen, w).count;
            self.offset = self.offset.clamp((i + 1).saturating_sub(n), i);
        }
    }
}

impl Grid {
    pub fn tree_open(&self) -> bool {
        self.tree.open
    }

    #[cfg(target_os = "android")]
    pub(super) fn warn_smb(&mut self, reason: String) {
        self.smb_notice = Some(reason);
        self.notice = Some(Instant::now() + Duration::from_secs(5));
    }

    pub(super) fn warn(&mut self) {
        #[cfg(target_os = "android")]
        {
            self.smb_notice = None;
        }
        self.notice = Some(Instant::now() + Duration::from_secs(2));
    }

    fn expand(&mut self, paths: Vec<PathBuf>) {
        let paths: Vec<_> = paths
            .into_iter()
            .filter(|p| !self.tree.branches.contains_key(p))
            .collect();
        if paths.is_empty() {
            return;
        }
        let proxy = self.proxy.clone();
        let request = paths.clone();
        #[cfg(target_os = "android")]
        let cancel = self.scan_cancel.clone();
        #[cfg(windows)]
        let current = self.folder.path.clone();
        let work = Box::new(move || {
            gpu::prepare_fonts();
            let branches = request
                .into_iter()
                .map(|p| {
                    #[cfg(target_os = "android")]
                    let dirs = children(&p, &cancel);
                    #[cfg(windows)]
                    let dirs = children(&p).map(|mut dirs| {
                        // Preserve the spelling used by the caller on Windows, including
                        // lower-case drive letters and extended-length path prefixes.
                        if let Some(child) = current
                            .ancestors()
                            .find(|a| a.parent().unwrap_or(Path::new("")) == p)
                        {
                            let plain = child.to_string_lossy();
                            let plain = if p.as_os_str().is_empty() {
                                plain.strip_prefix(r"\\?\").unwrap_or(&plain)
                            } else {
                                &plain
                            };
                            if let Some(entry) = dirs
                                .iter_mut()
                                .find(|d| d.to_string_lossy().eq_ignore_ascii_case(plain))
                            {
                                *entry = child.to_owned();
                            }
                        }
                        dirs
                    });
                    (p, dirs)
                })
                .collect();
            send(&proxy, Reply::Branches(branches));
        });
        if self.tx.try_send(work).is_ok() {
            self.tree
                .branches
                .extend(paths.into_iter().map(|p| (p, None)));
        } else {
            self.warn();
        }
    }

    pub(super) fn loaded(&mut self, branches: Branches, w: &impl Ui) {
        let reveal = self.tree.index().is_none();
        for (path, result) in branches {
            if !matches!(self.tree.branches.get(&path), Some(None)) {
                continue;
            }
            match result {
                Ok(dirs) => {
                    self.tree.branches.insert(path, Some(dirs));
                }
                Err(_error) => {
                    self.tree.branches.remove(&path);
                    if self.tree.open {
                        #[cfg(target_os = "android")]
                        if source::relative(&path).is_some() {
                            self.warn_smb(_error.to_string());
                            continue;
                        }
                        self.warn();
                    }
                }
            }
        }
        self.tree.rebuild();
        if reveal {
            self.tree.reveal(self.screen, w);
        }
    }

    pub fn toggle_tree(&mut self, w: &impl Ui) {
        self.press = None;
        self.tree.open = !self.tree.open;
        if self.tree.open {
            self.tree.wheel = 0.;
            if self.tree.current != self.folder.path || self.tree.rows.is_empty() {
                self.sync_tree(w);
            } else if self.tree.rows.iter().any(|(p, _)| *p == self.folder.path) {
                self.tree.selected = self.folder.path.clone();
            }
        }
        w.request_redraw();
    }

    pub(super) fn sync_tree(&mut self, w: &impl Ui) {
        self.tree.selected = self.folder.path.clone();
        self.tree.current = self.folder.path.clone();
        #[cfg(windows)]
        let paths = std::iter::once(PathBuf::new())
            .chain(self.folder.path.ancestors().skip(1).map(Path::to_owned))
            .collect();
        #[cfg(target_os = "android")]
        let paths = {
            let mut roots = vec![self.root.clone()];
            if let Some(public) = source::public() {
                roots.push(public.to_owned());
            }
            if let Some(remote) = source::root() {
                roots.push(remote.to_owned());
            }
            let root = roots
                .iter()
                .find(|p| self.folder.path.starts_with(p))
                .unwrap()
                .clone();
            self.tree.branches.insert(PathBuf::new(), Some(roots));
            self.tree.rebuild();
            self.folder
                .path
                .ancestors()
                .take_while(|p| p.starts_with(&root))
                .map(Path::to_owned)
                .collect()
        };
        self.expand(paths);
        self.tree.reveal(self.screen, w);
    }

    pub fn tree_scroll(&mut self, delta: f32, w: &impl Ui) {
        let t = &mut self.tree;
        t.wheel -= delta * 3.;
        t.offset = t.offset.saturating_add_signed(t.wheel.trunc() as isize);
        t.wheel = t.wheel.fract();
        t.layout(self.screen, w);
        w.request_redraw();
    }

    pub fn tree_key(&mut self, key: Key, w: &impl Ui) {
        use Key::*;
        let t = &mut self.tree;
        match key {
            Escape => t.open = false,
            ArrowUp | ArrowDown if !t.rows.is_empty() => {
                let i = t.index().map_or(t.offset, |i| {
                    if key == ArrowUp {
                        i.saturating_sub(1)
                    } else {
                        (i + 1).min(t.rows.len() - 1)
                    }
                });
                t.selected = t.rows[i].0.clone();
                t.reveal(self.screen, w);
            }
            ArrowLeft => {
                if t.branches.remove(&t.selected).is_some() {
                    t.rebuild();
                } else if let Some(parent) = t.selected.parent() {
                    t.selected = parent.to_owned();
                }
                t.reveal(self.screen, w);
            }
            ArrowRight => {
                let path = t.selected.clone();
                self.expand(vec![path]);
            }
            Enter | NumpadEnter if t.index().is_some() => {
                t.open = false;
                let path = t.selected.clone();
                self.scan(path);
            }
            _ => return,
        }
        w.request_redraw();
    }

    pub fn tree_click(&mut self, (x, y): (f32, f32), w: &impl Ui) {
        let t = &mut self.tree;
        let l = t.layout(self.screen, w);
        let row = ((y - l.y) / l.line) as usize;
        if y < l.y || row >= l.count || x < l.x || x >= l.x + l.width {
            return self.toggle_tree(w);
        }
        let (path, depth) = &t.rows[t.offset + row];
        let start = l.indent(*depth);
        if x < start {
            return;
        }
        t.selected = path.clone();
        let key = if x >= start + l.line * 0.75 {
            Key::Enter
        } else if t.branches.contains_key(path) {
            Key::ArrowLeft
        } else {
            Key::ArrowRight
        };
        self.tree_key(key, w);
    }

    pub(super) fn draw_tree(&mut self, g: &mut gpu::Gpu, view: &wgpu::TextureView, w: &impl Ui) {
        let [width, height] = self.screen;
        let mut labels = vec![];
        #[cfg(feature = "mobile")]
        if let Some([x, y, width, h]) = self.storage_link(w) {
            label(
                &mut labels,
                [x, y + h / 6., width, h * 2. / 3.],
                "Allow access to all files  ›",
                0x63dfff,
            );
        }
        let line = 34. * w.scale_factor();
        if self.notice.is_some() {
            label(
                &mut labels,
                [line * 0.4, line * 0.2, width as f32, line],
                #[cfg(windows)]
                "Cannot open folder",
                #[cfg(target_os = "android")]
                self.smb_notice.as_deref().unwrap_or("Cannot open folder"),
                0xff927d,
            );
        }
        let t = &mut self.tree;
        if t.open {
            let l = t.layout(self.screen, w);
            for (i, (p, depth)) in t.rows.iter().skip(t.offset).take(l.count).enumerate() {
                let x = l.indent(*depth);
                let y = l.y + i as f32 * l.line;
                let current = *p == self.folder.path;
                let selected = *p == t.selected;
                let color = match (current, selected) {
                    (true, true) => 0x65ffce,
                    (true, false) => 0x63dfff,
                    (false, true) => 0xffda62,
                    _ => 0xffffff,
                };
                let arrow = if t.branches.contains_key(p) {
                    "▾"
                } else {
                    "▸"
                };
                let icon = if cfg!(windows) && *depth == 0 {
                    "🖴"
                } else {
                    "📁"
                };
                let name = p.file_name().unwrap_or(p.as_os_str()).to_string_lossy();
                let unit = l.line * 0.75;
                label(&mut labels, [x, y, unit, l.line], arrow, color);
                label(&mut labels, [x + unit, y, unit, l.line], icon, 0xffcf65);
                label(
                    &mut labels,
                    [x + 2. * unit, y, l.x + l.width - x - 2. * unit, l.line],
                    &name,
                    color,
                );
            }
        }
        if !labels.is_empty() {
            g.overlay(view, View::new(width, height), &labels);
        }
    }
}

pub(super) fn label(labels: &mut Vec<Label>, [x, y, width, h]: Rect, text: &str, color: u32) {
    let size = (h * 0.56).round();
    let top = y + ((h - size * 1.3) / 2.).round();
    for (dx, dy, c) in [
        (-1., 0., 0),
        (1., 0., 0),
        (0., -1., 0),
        (0., 1., 0),
        (0., 0., color),
    ] {
        labels.push(Label {
            rect: [x + dx, top + dy, width, h],
            size,
            spans: vec![Span::new(text, c)],
            wrap: false,
        });
    }
}
