//! One LOCAL sphere, with longitude increasing right and latitude up.
//! The mesh and inverse picking share the same angular bounds.
use glam::{Vec2, Vec3};

pub const RADIUS: f32 = 2.;
pub const MAX: usize = 4 * 7;
const FOV: Vec2 = Vec2::new(120_f32.to_radians(), 70_f32.to_radians());
const GAP: f32 = 0.4_f32.to_radians();
// Bound every triangle edge, including the cell diagonal, by three degrees.
const STEP: f32 = 3_f32.to_radians() * std::f32::consts::FRAC_1_SQRT_2;

pub const fn cols(rows: usize) -> usize {
    2 * rows - 1
}

#[derive(Clone, Copy)]
pub struct Tile {
    center: Vec2,
    span: Vec2,
}

impl Tile {
    fn position(self, uv: Vec2) -> Vec3 {
        let angle = self.center + (uv - 0.5) * self.span;
        let (x, z) = angle.x.sin_cos();
        let (y, horizontal) = angle.y.sin_cos();
        RADIUS * Vec3::new(x * horizontal, y, -z * horizontal)
    }

    pub fn uv(self, angles: Vec2) -> Vec2 {
        (angles - self.center) / self.span + 0.5
    }

    // Arc lengths at the middle of the patch determine the cover crop.
    pub fn aspect(self) -> f32 {
        self.span.x * self.center.y.cos() / -self.span.y
    }
}

pub struct Mesh {
    pub tiles: Vec<Tile>,
    pub steps: [usize; 2],
    pub vertices: Vec<[f32; 5]>,
    // All tiles share one index range with a different base vertex.
    pub indices: Vec<u16>,
}

pub fn mesh(rows: usize) -> Mesh {
    let cols = cols(rows);
    let extent = Vec2::new(cols as f32, rows as f32);
    let pitch = (FOV + GAP) / extent;
    let span = (pitch - GAP) * Vec2::new(1., -1.);
    let nx = (span.x / STEP).ceil() as usize;
    let ny = (-span.y / STEP).ceil() as usize;
    let mut indices = Vec::with_capacity(nx * ny * 6);
    for y in 0..ny {
        for x in 0..nx {
            let a = (y * (nx + 1) + x) as u16;
            let b = a + nx as u16 + 1;
            indices.extend([a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    let mut tiles = Vec::with_capacity(rows * cols);
    let mut vertices = Vec::with_capacity(rows * cols * (nx + 1) * (ny + 1));
    for i in 0..rows * cols {
        let slot = Vec2::new((i % cols) as f32, (i / cols) as f32);
        let center = (slot + 0.5 - extent * 0.5) * pitch * Vec2::new(1., -1.);
        let tile = Tile { center, span };
        tiles.push(tile);
        for y in 0..=ny {
            for x in 0..=nx {
                let uv = Vec2::new(x as f32 / nx as f32, y as f32 / ny as f32);
                let p = tile.position(uv);
                vertices.push([p.x, p.y, p.z, uv.x, uv.y]);
            }
        }
    }
    Mesh {
        tiles,
        steps: [nx, ny],
        vertices,
        indices,
    }
}

// From inside the sphere there is exactly one positive crossing. Reject
// outside origins instead of selecting the far wall through its back.
pub fn intersect(origin: Vec3, ray: Vec3) -> Option<Vec2> {
    let c = RADIUS * RADIUS - origin.length_squared();
    if c <= 0. {
        return None;
    }
    let d = ray.try_normalize()?;
    let b = origin.dot(d);
    let distance = (b * b + c).sqrt() - b;
    let p = origin + d * distance;
    (distance > 0.).then(|| Vec2::new(p.x.atan2(-p.z), p.y.atan2(p.x.hypot(p.z))))
}

pub fn hit(tiles: &[Tile], angles: Vec2) -> Option<(usize, Vec2)> {
    tiles.iter().enumerate().find_map(|(i, t)| {
        let uv = t.uv(angles);
        (uv.min_element() >= 0. && uv.max_element() < 1.).then_some((i, uv))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Mat4;

    #[test]
    fn all_mesh_vertices_follow_both_arcs_and_share_edges_across_triangles() {
        for rows in 2..=4 {
            let m = mesh(rows);
            let [nx, ny] = m.steps;
            let stride = (nx + 1) * (ny + 1);
            let count = rows * cols(rows);
            assert!(count <= MAX && nx > 1 && ny > 1);
            assert_eq!(m.vertices.len(), stride * count);
            assert_eq!(m.indices.len(), 6 * nx * ny);
            let mut radius_error = 0_f32;
            let mut max_edge = 0_f32;
            let mut bounds = Vec2::ZERO;
            for (tile, vertices) in m.tiles.iter().zip(m.vertices.chunks_exact(stride)) {
                let step = tile.span.abs() / Vec2::new(nx as f32, ny as f32);
                assert!(step.max_element() <= STEP);
                assert!(tile.aspect() > 0.8 && tile.aspect() < 1.2);
                for &[x, y, z, u, v] in vertices {
                    let p = Vec3::new(x, y, z);
                    radius_error = radius_error.max((p.length() - RADIUS).abs());
                    let angles = intersect(Vec3::ZERO, p).unwrap();
                    bounds = bounds.max(angles.abs());
                    assert!(angles.abs().cmple(FOV * 0.5 + 1e-6).all());
                    assert!(tile.uv(angles).distance(Vec2::new(u, v)) < 1e-5);
                }
                let point = |i: usize| Vec3::from_slice(&vertices[i]);
                for tri in m.indices.as_chunks::<3>().0 {
                    let a = point(tri[0] as usize);
                    let b = point(tri[1] as usize);
                    let c = point(tri[2] as usize);
                    assert!((b - a).cross(c - a).dot(a) < 0.);
                    max_edge = max_edge
                        .max(a.distance(b))
                        .max(b.distance(c))
                        .max(c.distance(a));
                }
                // Independent chord tests reject both tangent quads and cylinders.
                for (n, dx) in [(nx, 1), (ny, nx + 1)] {
                    let chord = point(0).lerp(point(n * dx), 1. / n as f32);
                    assert!(point(dx).distance(chord) > 0.001);
                }
            }
            assert!(bounds.distance(FOV * 0.5) < 1e-6);
            assert!(radius_error < 1e-6);
            let angle = 2. * (max_edge / (2. * RADIUS)).asin().to_degrees();
            assert!(angle <= 3.);
            println!(
                "rows={rows} patches={count} steps={nx}x{ny} vertices={} triangles={} max_radius_error_m={radius_error} max_edge_degrees={angle}",
                m.vertices.len(),
                count * nx * ny * 2
            );
        }
    }

    #[test]
    fn touch_and_hand_rays_match_uv_and_skip_every_gap() {
        for rows in 2..=4 {
            let tiles = mesh(rows).tiles;
            let cols = cols(rows);
            for (i, t) in tiles.iter().enumerate() {
                for origin in [Vec3::ZERO, Vec3::new(0.25, -0.14, -0.28)] {
                    for u in [0.001, 0.5, 0.999] {
                        for v in [0.001, 0.5, 0.999] {
                            let uv = Vec2::new(u, v);
                            let angles = intersect(origin, t.position(uv) - origin).unwrap();
                            let (id, actual) = hit(&tiles, angles).unwrap();
                            assert_eq!(id, i);
                            assert!(actual.distance(uv) < 1e-5);
                        }
                    }
                }
                for (axis, next) in [(0, i + 1), (1, i + cols)] {
                    if next >= tiles.len() || axis == 0 && next.is_multiple_of(cols) {
                        continue;
                    }
                    let b = tiles[next];
                    let gap = (b.center - t.center).abs() - t.span.abs();
                    assert!((gap[axis] - GAP).abs() < 1e-6);
                    assert!(hit(&tiles, (b.center + t.center) * 0.5).is_none());
                }
            }
            assert!(hit(&tiles, intersect(Vec3::ZERO, Vec3::Z).unwrap()).is_none());
        }
        assert!(intersect(Vec3::NEG_Z * 3., Vec3::Z).is_none());
        assert!(intersect(Vec3::ZERO, Vec3::ZERO).is_none());
    }

    #[test]
    fn eccentric_stereo_reprojects_to_the_same_tiles() {
        let m = mesh(3);
        for offset in [Vec3::ZERO, Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y] {
            for (slot, tile) in m.tiles.iter().enumerate() {
                let point = tile.position(Vec2::splat(0.5));
                let mut stereo = [0.; 2];
                for (eye, side) in [-1., 1.].into_iter().enumerate() {
                    let origin = 0.4 * offset + Vec3::X * (side * 0.032);
                    let asym = side * 0.004;
                    let proj = Mat4::frustum_rh(-0.06 + asym, 0.06 + asym, -0.055, 0.06, 0.05, 50.);
                    let clip = proj * Mat4::from_translation(-origin);
                    let ndc = clip.project_point3(point);
                    stereo[eye] = ndc.x;
                    let ray = clip.inverse().project_point3(ndc.with_z(0.)) - origin;
                    let angles = intersect(origin, ray).unwrap();
                    assert_eq!(hit(&m.tiles, angles).unwrap().0, slot);
                }
                assert!(stereo[0] > stereo[1]);
            }
        }
    }
}
