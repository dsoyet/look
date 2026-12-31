//! Adapt the shared paged Grid to continuous touch scrolling.
use super::*;

pub(crate) fn video_error(path: &Path, view: View, message: &str) -> Scene {
    let mut scene = unavailable(path, view);
    let size = (view.w / (message.len() as f32 * 0.61).max(16.))
        .min(view.h / 14.)
        .min(42.);
    let width = (size * message.chars().count() as f32 * 0.53).min(view.w * 0.92);
    scene.label(
        [
            (view.w - width) * 0.5,
            view.h * 0.14,
            view.w * 0.96,
            size * 1.6,
        ],
        size,
        vec![Span::new(message, INK)],
    );
    scene
}

pub(super) fn initial(proxy: &Notifier) -> Option<PathBuf> {
    let downloads = source::public()?.join("Download");
    let path = proxy.folder.map(|name| downloads.join(name));
    path.filter(|p| p.is_dir())
        .or_else(|| downloads.is_dir().then_some(downloads))
        .or_else(|| source::public().map(Path::to_owned))
}

pub(super) fn limit(files: usize, n: usize) -> f32 {
    files.div_ceil(n).saturating_sub(n) as f32 / n as f32
}

impl Options {
    pub fn touch(n: usize) -> Self {
        Self {
            n,
            sphere: false,
            ..Self::spatial(false, 3.)
        }
    }
}

impl Grid {
    pub fn shutdown(&self) {
        self.proxy.covers.shutdown();
    }
    pub fn generation(&self) -> u64 {
        self.folder.id
    }
    pub fn scroll_bounds(&self) -> (f32, f32) {
        let h = self.screen[1] as f32;
        (
            self.folder.pos * h,
            limit(self.folder.files.len(), self.options.n) * h,
        )
    }
    pub fn scroll_by(&mut self, pixels: f32, w: &impl Ui) -> bool {
        let h = self.screen[1].max(1) as f32;
        self.navigate(self.folder.pos + pixels / h, w);
        let (offset, last) = self.scroll_bounds();
        offset > 0. && offset < last
    }
    pub fn set_speed(&mut self, speed: f32) {
        let pages = speed.abs() / self.screen[1].max(1) as f32;
        self.ahead = if pages > 3. {
            self.options.n
        } else if pages > 1. {
            2
        } else {
            1
        };
    }
    pub fn set_scrolling(&mut self, active: bool) {
        if self.scrolling != active {
            self.scrolling = active;
            self.rotate = None;
            self.replan();
        }
    }
    #[cfg(feature = "scroll-test")]
    pub fn page(&self) -> f32 {
        self.folder.pos
    }

    #[cfg(feature = "scroll-test")]
    pub(super) fn measure_covers(&mut self) {
        let n = self.options.n;
        let row = self.folder.pos * n as f32;
        let visible =
            row.floor() as usize * n..((row.ceil() as usize + n) * n).min(self.folder.files.len());
        let mut total = 0;
        let mut hits = 0;
        let mut dynamic = 0;
        let mut videos = 0;
        for i in visible.clone() {
            if self.measured.0 == self.folder.id && self.measured.1.contains(&i) {
                continue;
            }
            total += 1;
            let good = |slot| {
                self.folder
                    .cache
                    .get(&(i, slot))
                    .is_some_and(|c| !c.failed && c.covers(self.size(i)))
            };
            hits += usize::from(good(0));
            if video(&self.folder.files[i].path) {
                videos += 1;
                dynamic += usize::from((1..self.options.frames).any(good));
            }
        }
        if total > 0 {
            log::info!("M30 covers hits={hits} total={total} dynamic={dynamic} videos={videos}");
        }
        self.measured = (self.folder.id, visible);
    }

    pub fn columns(&mut self, n: usize, w: &impl Ui) {
        if n == self.options.n {
            return;
        }
        let old = self.count() as f32;
        for folder in self
            .parents
            .iter_mut()
            .chain(self.history.iter_mut())
            .chain([&mut self.folder])
        {
            let first = folder.pos * old;
            folder.pos = (first / (n * n) as f32).min(limit(folder.files.len(), n));
        }
        self.options.n = n;
        self.relayout(w);
    }

    /// At startup there is no history. Stay within the granted public root.
    pub fn up(&mut self) {
        if let Some(root) = source::public()
            && let Some(parent) = self.folder.path.parent()
            && parent.starts_with(root)
        {
            self.scan(parent.to_owned());
        }
    }

    pub fn storage_changed(&mut self) {
        self.tree = Default::default();
        self.parents.clear();
        self.history.clear();
        // The previous permission scope is not a Back destination.
        self.folder.id = 0;
        self.scan(initial(&self.proxy).unwrap_or_else(|| self.root.clone()));
    }

    pub fn storage_link(&self, w: &impl Ui) -> Option<Rect> {
        if self.tree_open() || self.folder.path != self.root || source::public().is_some() {
            return None;
        }
        let scale = w.scale_factor().min(self.screen[0] as f32 / 280.);
        let width = 240. * scale;
        Some([
            (self.screen[0] as f32 - width) / 2.,
            40. * scale,
            width,
            48. * scale,
        ])
    }

    pub fn sampling(&self) -> bool {
        self.visible && !self.active.is_empty()
    }

    /// The automation launch index uses the same tile and PTS path as a tap.
    pub fn launch_video(&mut self, index: &mut Option<usize>, w: &impl Ui) -> Option<(f32, f32)> {
        let i = (*index)?;
        if self.folder.id == 0 {
            return None;
        }
        if self.folder.path != source::public()?.join("Download").join(self.proxy.folder?) {
            *index = None;
            return None;
        }
        if !self
            .folder
            .files
            .get(i)
            .is_some_and(|e| !e.dir && video(&e.path))
        {
            log::warn!("No video at requested index");
            *index = None;
            return None;
        }
        if !self.shown.contains_key(&i) {
            self.navigate((i / self.count()) as f32, w);
            return None;
        }
        *index = None;
        let ([x, y], [width, height]) = cell_rect(self.screen, self.options.n, i);
        let page = (i / self.count()) as f32 - self.folder.pos;
        Some((
            (x + width / 2) as f32,
            (y + height / 2) as f32 + page * self.screen[1] as f32,
        ))
    }
}
