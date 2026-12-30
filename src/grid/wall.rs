//! A bounded page of borrowed GPU views. The same sorted snapshot, sampler,
//! eviction policy, selection and exact presentation timestamps serve all layouts.
use super::*;
use glam::{Vec2, Vec3};
use wgpu::{LoadOp, TextureView};

pub struct Item<'a> {
    pub slot: usize,
    pub view: &'a TextureView,
    pub selected: bool,
    pub caption: bool,
}

pub const CAPTION: [u32; 2] = [384, 40];

fn transparent(g: &gpu::Gpu, size: [u32; 2]) -> TextureView {
    let target = g.thumbnail_target(size);
    let mut color = gpu::attachment(&target);
    color.ops.load = LoadOp::Clear(wgpu::Color::TRANSPARENT);
    let mut encoder = g.device.create_command_encoder(&Default::default());
    drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(color)],
        ..Default::default()
    }));
    g.queue.submit([encoder.finish()]);
    target
}

impl Grid {
    pub fn sphere(&self) -> bool {
        self.options.sphere
    }

    pub fn set_sphere(&mut self, enabled: bool, w: &impl Ui) {
        if self.options.sphere != enabled {
            self.options.sphere = enabled;
            self.relayout(w);
        }
    }

    // Keep drag and page controls in logical coordinates, stepping by whole rows.
    fn first(&self) -> usize {
        (self.folder.pos * self.options.n as f32).round() as usize * sphere::cols(self.options.n)
    }

    pub fn wall_key(&self) -> (u64, usize, usize) {
        (self.folder.id, self.first(), self.options.n)
    }

    pub fn wall_slot(&self) -> usize {
        self.folder.anchor.saturating_sub(self.first())
    }

    pub fn tile_count(&self) -> usize {
        self.folder
            .files
            .len()
            .saturating_sub(self.first())
            .min(self.count())
    }

    pub(super) fn wall_cell(&self, p: (f32, f32)) -> Option<usize> {
        let [w, h] = self.screen.map(|v| v as f32);
        if !(0.0..w).contains(&p.0) || !(0.0..h).contains(&p.1) {
            return None;
        }
        let rows = self.options.n;
        let cols = sphere::cols(rows);
        let slot = (p.1 / h * rows as f32) as usize * cols + (p.0 / w * cols as f32) as usize;
        (slot < self.tile_count()).then(|| self.first() + slot)
    }

    pub fn wall_hit(&self, tiles: &[sphere::Tile], origin: Vec3, ray: Vec3) -> Option<(f32, f32)> {
        let rows = self.options.n;
        let cols = sphere::cols(rows);
        let [w, h] = self.screen.map(|v| v as f32);
        let logical = |slot: usize, uv: Vec2| {
            (
                (slot % cols) as f32 * w / cols as f32 + uv.x * w / cols as f32,
                (slot / cols) as f32 * h / rows as f32 + uv.y * h / rows as f32,
            )
        };
        let angles = sphere::intersect(origin, ray)?;
        if let Some(d) = &self.press {
            // Extend the captured patch's angular coordinates across gaps.
            let slot = (d.origin.1 / h * rows as f32) as usize * cols
                + (d.origin.0 / w * cols as f32) as usize;
            return Some(logical(slot, tiles.get(slot)?.uv(angles)));
        }
        let (index, uv) = sphere::hit(&tiles[..self.tile_count().min(tiles.len())], angles)?;
        self.shown
            .contains_key(&(self.first() + index))
            .then(|| logical(index, uv))
    }

    pub fn wall_items(&self) -> impl Iterator<Item = Item<'_>> {
        let first = self.first();
        (first..first + self.tile_count()).filter_map(move |i| {
            let f = *self.shown.get(&i)?;
            let cached = self.folder.cache.get(&(i, f))?;
            Some(Item {
                slot: i - first,
                view: &cached.tile.view,
                selected: self.selection.marked.get(i).copied().unwrap_or(false),
                caption: !self.folder.files[i].dir && !cached.failed,
            })
        })
    }

    pub fn captions(&self, g: &mut gpu::Gpu) -> TextureView {
        let [w, h] = CAPTION;
        let size = [w, h * self.count() as u32];
        let target = transparent(g, size);
        let mut labels = vec![];
        for slot in 0..self.tile_count() {
            let entry = &self.folder.files[self.first() + slot];
            if entry.dir {
                continue; // folder mosaics already carry their caption
            }
            let name = entry.path.file_name().unwrap_or_default().to_string_lossy();
            let text = if video(&entry.path) {
                format!("▶ {name}")
            } else {
                name.into_owned()
            };
            tree::label(
                &mut labels,
                [8., (slot as u32 * h) as f32, (w - 16) as f32, h as f32],
                &text,
                0xffffff,
            );
        }
        if !labels.is_empty() {
            g.overlay(&target, View::new(size[0], size[1]), &labels);
        }
        target
    }

    pub fn prepare_wall(&mut self, g: &mut gpu::Gpu, w: &impl Ui) -> Option<TextureView> {
        self.upload(g);
        self.choose_frames();
        self.presented(w);
        (self.tree_open() || self.notice.is_some()).then(|| {
            let target = transparent(g, self.screen);
            self.draw_tree(g, &target, w);
            target
        })
    }
}
