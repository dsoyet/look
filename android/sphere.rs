//! Geometry shared by the eye pass and controller/hand picking.
//! Matrices are relative to the fixed LOCAL anchor, facing +Z at the middle.
use glam::{Mat4, Quat, Vec2, Vec3};

pub const RADIUS: f32 = 2.;
pub const MAX: usize = 4 * 7;

pub const fn cols(rows: usize) -> usize {
    2 * rows - 1
}

#[derive(Clone, Copy)]
pub struct Tile {
    pub center: Vec3,
    pub rotation: Quat,
    pub side: f32,
}

pub fn tile(rows: usize, index: usize) -> Tile {
    let cols = cols(rows);
    let dx = 120_f32.to_radians() / cols as f32;
    let dy = 70_f32.to_radians() / rows as f32;
    let max_pitch = dy * (rows - 1) as f32 * 0.5;
    let pitch = max_pitch - (index / cols) as f32 * dy;
    let yaw = ((cols - 1) as f32 * 0.5 - (index % cols) as f32) * dx;
    let rotation = Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch);
    // At the top outer corner, the available width narrows both with
    // latitude and the tangent's incline. Keep it inside the half-meridian.
    let t = (dx * 0.5).tan();
    let horizontal = t * max_pitch.cos() / (1. + t * max_pitch.sin());
    let half = RADIUS * horizontal.min((dy * 0.5).tan()) * 0.98;
    Tile {
        center: rotation * (Vec3::NEG_Z * RADIUS),
        rotation,
        side: half * 2.,
    }
}

impl Tile {
    pub fn model(self) -> Mat4 {
        Mat4::from_scale_rotation_translation(Vec3::splat(self.side), self.rotation, self.center)
    }

    // Also used without clipping for a captured drag across gaps.
    pub fn intersect(self, origin: Vec3, ray: Vec3) -> Option<(f32, Vec2)> {
        let inverse = self.rotation.conjugate();
        let p = inverse * (origin - self.center);
        let d = inverse * ray;
        if d.z >= -1e-6 || p.z <= 0. {
            return None;
        }
        let distance = -p.z / d.z;
        let uv = (p + d * distance).truncate() / self.side * Vec2::new(1., -1.) + 0.5;
        Some((distance, uv))
    }
}

pub fn hit(tiles: &[Tile], origin: Vec3, ray: Vec3) -> Option<(usize, Vec2)> {
    tiles
        .iter()
        .enumerate()
        .filter_map(|(i, tile)| {
            let (distance, uv) = tile.intersect(origin, ray)?;
            ((0.0..1.).contains(&uv.x) && (0.0..1.).contains(&uv.y)).then_some((distance, i, uv))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, i, uv)| (i, uv))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squares_are_tangent_uniform_disjoint_and_pickable() {
        for rows in 2..=4 {
            let n = rows * cols(rows);
            assert!(n <= MAX);
            let tiles: Vec<_> = (0..n).map(|i| tile(rows, i)).collect();
            for (i, t) in tiles.iter().enumerate() {
                assert!((t.center.length() - RADIUS).abs() < 1e-5);
                assert!((t.rotation * Vec3::Z + t.center / RADIUS).length() < 1e-5);
                assert_eq!(t.side, tiles[0].side);
                let model = t.model();
                for x in [-0.499, 0., 0.499] {
                    for y in [-0.499, 0., 0.499] {
                        let point = model.transform_point3(Vec3::new(x, y, 0.));
                        for origin in [Vec3::ZERO, Vec3::new(0.25, -0.14, -0.28)] {
                            let (id, uv) =
                                hit(&tiles, origin, (point - origin).normalize()).unwrap();
                            assert_eq!(id, i);
                            assert!((uv - Vec2::new(x + 0.5, 0.5 - y)).length() < 1e-4);
                        }
                    }
                }
            }
            let between = (tiles[0].center + tiles[1].center).normalize();
            assert!(hit(&tiles, Vec3::ZERO, between).is_none());
            assert!(hit(&tiles, Vec3::ZERO, Vec3::Z).is_none());
        }
    }

    #[test]
    fn nearest_forward_hit_and_stereo_parallax() {
        let t = tile(3, 7);
        let near = Tile {
            center: t.center * 0.6,
            ..t
        };
        assert_eq!(hit(&[t, near], Vec3::ZERO, Vec3::NEG_Z).unwrap().0, 1);
        assert!(hit(&[t], Vec3::NEG_Z * 3., Vec3::Z).is_none());
        let clip = Mat4::perspective_rh(1.5, 1., 0.05, 50.);
        let project = |eye: f32| {
            (clip * Mat4::from_translation(Vec3::X * -eye) * t.model()).project_point3(Vec3::ZERO)
        };
        assert!(project(-0.032).x > 0. && project(0.032).x < 0.);
    }
}
