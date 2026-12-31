use super::*;

// A flag belongs to one entry of the immutable, sorted directory snapshot.
// Only paths cross snapshot boundaries, never page or cell numbers.
#[derive(Default)]
pub(super) struct Selection {
    pub(super) marked: Vec<bool>,
    pub(super) count: usize,
    anchor: Option<PathBuf>,
}

impl Selection {
    pub(super) fn is_empty(&self) -> bool {
        self.count == 0
    }

    fn range(&mut self, len: usize, a: usize, b: usize) {
        self.marked.resize(len, false);
        self.marked.fill(false);
        self.marked[a.min(b)..=a.max(b)].fill(true);
        self.count = a.abs_diff(b) + 1;
    }

    pub(super) fn click(&mut self, files: &[Entry], i: usize, shift: bool) {
        if shift {
            let anchor = self
                .anchor
                .as_ref()
                .and_then(|p| files.iter().position(|e| e.path == *p))
                .unwrap_or(i);
            self.range(files.len(), anchor, i);
            self.anchor = Some(files[anchor].path.clone());
            return;
        }
        self.marked.resize(files.len(), false);
        self.marked[i] = !self.marked[i];
        if self.marked[i] {
            self.count += 1;
        } else {
            self.count -= 1;
        }
        self.anchor = (!self.is_empty()).then(|| files[i].path.clone());
    }

    fn paths<'a>(&'a self, files: &'a [Entry]) -> impl Iterator<Item = &'a Path> {
        files
            .iter()
            .zip(&self.marked)
            .filter_map(|(e, &yes)| yes.then_some(e.path.as_path()))
    }

    pub(super) fn refreshed<'a>(
        &self,
        paths: impl Iterator<Item = &'a Path>,
        files: &[Entry],
    ) -> Self {
        if self.is_empty() {
            return Self::default();
        }
        let paths: std::collections::HashSet<_> = paths.collect();
        let marks: Vec<_> = files
            .iter()
            .map(|e| paths.contains(e.path.as_path()))
            .collect();
        let count = marks.iter().filter(|&&v| v).count();
        let anchor = self
            .anchor
            .as_ref()
            .filter(|p| count != 0 && files.iter().any(|e| e.path == **p))
            .cloned();
        Self {
            marked: marks,
            count,
            anchor,
        }
    }
}

impl Grid {
    pub fn selected_paths(&self) -> impl Iterator<Item = &Path> {
        self.selection.paths(&self.folder.files)
    }

    pub fn select_all(&mut self, w: &impl Ui) {
        let len = self.folder.files.len();
        if len > 0 {
            self.selection.range(len, 0, len - 1);
            w.request_redraw();
        }
    }

    pub fn clear_selection(&mut self, w: &impl Ui) -> bool {
        if self.selection.is_empty() {
            return false;
        }
        self.selection = Selection::default();
        w.request_redraw();
        true
    }

    pub(super) fn draw_selection(
        &self,
        g: &mut gpu::Gpu,
        enc: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        scale: f32,
    ) {
        if self.selection.is_empty() {
            return;
        }
        let mut scene = Scene::default();
        for i in self.range().filter(|&i| self.selection.marked[i]) {
            let ([x, y], [w, h]) = cell_rect(self.screen, self.options.n, i);
            let page = (i / self.count()) as f32 - self.folder.pos;
            let top = y as f32 + (page * self.screen[1] as f32).round();
            brackets(&mut scene, [x as f32, top, w as f32, h as f32], scale);
        }
        if !scene.quads.is_empty() {
            let mut target = gpu::attachment(view);
            target.ops.load = wgpu::LoadOp::Load;
            g.draw_canvas(
                enc,
                target,
                &scene,
                View::new(self.screen[0], self.screen[1]),
            );
        }
    }
}

fn brackets(scene: &mut Scene, [x, y, w, h]: Rect, scale: f32) {
    let side = w.min(h);
    if side < 12. {
        return;
    }
    let length = (side * 0.08)
        .clamp(14. * scale, 34. * scale)
        .min(side * 0.25)
        .round();
    let stroke = (2.5 * scale).round().clamp(1., (length / 3.).floor());
    let inset = (length * 0.25).round().max(1.);
    for right in [false, true] {
        for bottom in [false, true] {
            let left = x + if right { w - inset - length } else { inset };
            let top = y + if bottom { h - inset - length } else { inset };
            let vx = if right { left + length - stroke } else { left };
            let hy = if bottom { top + length - stroke } else { top };
            for (edge, color) in [(1., 0x102c43), (0., 0x87d7ff)] {
                scene.fill(
                    [
                        left - edge,
                        hy - edge,
                        length + 2. * edge,
                        stroke + 2. * edge,
                    ],
                    color,
                );
                scene.fill(
                    [
                        vx - edge,
                        top - edge,
                        stroke + 2. * edge,
                        length + 2. * edge,
                    ],
                    color,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(names: &str) -> Vec<Entry> {
        names
            .split_whitespace()
            .map(|s| Entry {
                path: s.into(),
                dir: false,
                stamp: None,
            })
            .collect()
    }

    #[test]
    fn range_and_refresh_follow_paths() {
        let files = entries("a b c d e f g");
        let mut s = Selection::default();
        s.click(&files, 5, true);
        assert_eq!(s.count, 1);
        s.click(&files, 1, true);
        assert_eq!(s.count, 5);
        let next = entries("b c cc e f g");
        s = s.refreshed(s.paths(&files), &next);
        assert_eq!(s.marked, [true, true, false, true, true, false]);
        s.click(&next, 5, true);
        assert_eq!(s.marked, [false, false, false, false, true, true]);
        s = s.refreshed(s.paths(&next), &files[..4]);
        assert!(s.is_empty() && s.anchor.is_none());
    }

    #[test]
    fn mixed_types_follow_display_order_through_refresh() {
        let files = entries("v2.mp4 v10.mp4 a.jpg a.pdf");
        let mut s = Selection::default();
        s.click(&files, 1, false);
        s.click(&files, 3, true);
        assert_eq!(s.marked, [false, true, true, true]);
        let next = entries("v1.mp4 v2.mp4 v10.mp4 a.pdf b.pdf");
        s = s.refreshed(s.paths(&files), &next);
        assert_eq!(s.marked, [false, false, true, true, false]);
        s.click(&next, 0, true);
        assert_eq!(s.marked, [true, true, true, false, false]);
    }

    #[test]
    fn brackets_fit_odd_cells_at_multiple_scales() {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            for side in [12., 63., 401., 533., 801.] {
                let mut s = Scene::default();
                brackets(&mut s, [17., 31., side + 21., side], scale);
                assert_eq!(s.quads.len(), 16);
                for ([x, y, w, h], _, _) in s.quads {
                    assert!(x >= 17. && y >= 31. && x + w <= 38. + side && y + h <= 31. + side);
                    assert!(w < side / 2. && h < side / 2.);
                }
            }
        }
    }
}
