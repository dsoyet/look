use glam::{Mat4, Quat, Vec3};
use std::time::Instant;

/// Arc midpoint and tangent frame in LOCAL coordinates. Width measures
/// arc length in metres, so changing shape preserves the content aspect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spatial {
    pub center: Vec3,
    pub rotation: Quat,
    pub size: [f32; 2],
    pub logical: [u32; 2],
    pub curvature: f32,
    pub visible: bool,
    origin: Vec3,
}

impl Spatial {
    pub fn new(anchor: Mat4, slot: usize) -> Self {
        let (_, rotation, origin) = anchor.to_scale_rotation_translation();
        let (offset, width) = if slot == 0 {
            (Vec3::new(0., 0., -2.), 2.4)
        } else {
            (Vec3::new(1.5, 0., -1.5), 0.96)
        };
        Self {
            center: anchor.transform_point3(offset),
            rotation: rotation * Quat::from_rotation_y(-offset.x.atan2(-offset.z)),
            size: [width, width * 0.75],
            logical: [1280, 960],
            curvature: 0.,
            visible: true,
            origin,
        }
    }

    pub fn toggle_curve(&mut self) {
        self.curvature = if self.curvature == 0. { 1.2 } else { 0. };
    }

    /// Invert the flat or cylindrical surface for one LOCAL -Z ray.
    /// The positive quadratic root hits the front (inside) of the cylinder.
    pub fn hit(&self, origin: Vec3, aim: Quat) -> Option<(f32, (f32, f32))> {
        if !self.visible || !aim.is_normalized() {
            return None;
        }
        let local = self.rotation.conjugate();
        let p = local * (origin - self.center);
        let d = local * (aim * Vec3::NEG_Z);
        let [w, h] = self.size;
        let (distance, x) = if self.curvature == 0. {
            if d.z >= -1e-6 {
                return None;
            }
            let t = -p.z / d.z;
            (t, (p.x + t * d.x) / w)
        } else {
            let r = w / self.curvature;
            let z = p.z - r;
            let a = d.x * d.x + d.z * d.z;
            let b = p.x * d.x + z * d.z;
            let c = p.x * p.x + z * z - r * r;
            let disc = b * b - a * c;
            if a < 1e-8 || disc <= 0. {
                return None;
            }
            let t = (disc.sqrt() - b) / a;
            (t, (p.x + t * d.x).atan2(-z - t * d.z) / self.curvature)
        };
        let u = x + 0.5;
        let v = 0.5 - (p.y + distance * d.y) / h;
        (distance > 0. && (0.0..1.).contains(&u) && (0.0..1.).contains(&v)).then_some((
            distance,
            (u * self.logical[0] as f32, v * self.logical[1] as f32),
        ))
    }

    /// projection::matrices already applies the original 2.4 x 1.8 m
    /// screen at z=-2. Map that basis to this panel, with Z in X units.
    pub fn video_anchor(&self) -> Mat4 {
        let [w, h] = self.size;
        Mat4::from_scale_rotation_translation(
            Vec3::new(w / 2.4, h / 1.8, w * 0.5),
            self.rotation,
            self.center + self.rotation * (Vec3::Z * w),
        )
    }

    fn resize(&mut self, width: f32) {
        let w = width.clamp(0.48, 4.8);
        self.size = [w, w * self.logical[1] as f32 / self.logical[0] as f32];
    }

    fn place(&mut self, center: Vec3) {
        let delta = center - self.origin;
        if delta.is_finite() && delta.length_squared() > 1e-6 {
            self.center = self.origin + delta.clamp_length(0.5, 8.);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Motion {
    Drag { origin: Vec3, aim: Quat },
    Stick([f32; 2]),
    Scale { left: Vec3, right: Vec3 },
    Grab { left: Vec3, right: Vec3 },
}

/// Manipulations refer to the starting pose, never to a re-hit of the
/// moving surface. A cancelled gesture cannot carry over to the next one.
#[derive(Default)]
pub struct Manipulator {
    start: Option<(Motion, Spatial)>,
    last: Option<Instant>,
}

impl Manipulator {
    pub fn update(&mut self, panel: &mut Spatial, action: Option<Motion>) {
        use Motion::*;
        if let Some(Stick([x, y])) = action {
            self.start = None;
            let now = Instant::now();
            let dt = self
                .last
                .replace(now)
                .map_or(1. / 72., |t| (now - t).as_secs_f32().min(0.05));
            if x.abs() >= 0.3 {
                panel.resize(panel.size[0] * (dt * x).exp());
            }
            if y.abs() >= 0.3 {
                panel.place(
                    panel.center + (panel.center - panel.origin).normalize() * (dt * y * 1.5),
                );
            }
            return;
        }
        self.last = None;
        let Some(action) = action else {
            self.start = None;
            return;
        };
        match action {
            Drag { origin, aim } if !origin.is_finite() || !aim.is_normalized() => {
                self.start = None;
                return;
            }
            Grab { left, right } | Scale { left, right }
                if !left.is_finite() || !right.is_finite() || left.distance(right) < 0.06 =>
            {
                self.start = None;
                return;
            }
            _ => {}
        }
        let Some((initial, base)) = self.start else {
            self.start = Some((action, *panel));
            return;
        };
        match (initial, action) {
            (
                Drag {
                    origin: pivot,
                    aim: orientation,
                },
                Drag { origin, aim },
            ) => {
                let turn = aim * orientation.conjugate();
                panel.place(origin + turn * (base.center - pivot));
                panel.rotation = (turn * base.rotation).normalize();
            }
            (Scale { left: l, right: r }, Scale { left, right }) => {
                panel.resize(base.size[0] * left.distance(right) / l.distance(r));
            }
            (Grab { left: l, right: r }, Grab { left, right }) => {
                let turn = Quat::from_rotation_arc((r - l).normalize(), (right - left).normalize());
                panel.place(base.center + ((left + right) - (l + r)) * 0.5);
                panel.rotation = (turn * base.rotation).normalize();
            }
            _ => self.start = Some((action, *panel)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transformed_cells_match_video_and_canvas_on_both_surfaces() {
        let anchor =
            Mat4::from_rotation_translation(Quat::from_rotation_y(0.8), Vec3::new(1., 2., 3.));
        for slot in 0..=1 {
            let mut panel = Spatial::new(anchor, slot);
            panel.resize(1.6);
            panel.center += Vec3::new(0.05, -0.17, 0.15);
            panel.rotation *= Quat::from_rotation_x(-0.16);
            let origin = anchor.transform_point3(Vec3::new(0.23, -0.13, -0.3));
            for _ in 0..2 {
                let basis = panel.video_anchor()
                    * Mat4::from_scale_rotation_translation(
                        Vec3::new(1.2, 0.9, 1.),
                        Quat::IDENTITY,
                        Vec3::NEG_Z * 2.,
                    );
                for n in 2..=4 {
                    for i in 0..n * n {
                        let u = ((i % n) as f32 + 0.5) / n as f32;
                        let v = ((i / n) as f32 + 0.5) / n as f32;
                        let mut point = Vec3::new(u * 2. - 1., 1. - 2. * v, 0.);
                        if panel.curvature > 0. {
                            let r = 2. / panel.curvature;
                            point.z = r * (1. - (point.x / r).cos());
                            point.x = r * (point.x / r).sin();
                        }
                        let ray = basis.transform_point3(point) - origin;
                        let aim = Quat::from_rotation_arc(Vec3::NEG_Z, ray.normalize());
                        let (distance, (x, y)) = panel.hit(origin, aim).unwrap();
                        assert!((distance - ray.length()).abs() < 1e-4);
                        assert!((x - u * 1280.).abs() < 0.01 && (y - v * 960.).abs() < 0.01);
                    }
                }
                assert!(
                    panel
                        .hit(
                            origin,
                            panel.rotation * Quat::from_rotation_y(std::f32::consts::PI)
                        )
                        .is_none()
                );
                panel.toggle_curve();
            }
            panel.visible = false;
            assert!(panel.hit(panel.origin, panel.rotation).is_none());
        }
    }

    #[test]
    fn gestures_separate_pose_and_scale_and_cancel_on_loss() {
        let mut panel = Spatial::new(Mat4::IDENTITY, 0);
        let mut gesture = Manipulator::default();
        let drag = |origin| {
            Some(Motion::Drag {
                origin,
                aim: Quat::IDENTITY,
            })
        };
        gesture.update(&mut panel, drag(Vec3::ZERO));
        gesture.update(&mut panel, drag(Vec3::X));
        let moved = panel;
        assert_eq!(moved.center, Vec3::new(1., 0., -2.));
        gesture.update(&mut panel, None);
        gesture.update(&mut panel, drag(Vec3::Y));
        assert_eq!(panel, moved);
        for right in [Vec3::X, Vec3::X * 0.5] {
            gesture.update(
                &mut panel,
                Some(Motion::Scale {
                    left: Vec3::ZERO,
                    right,
                }),
            );
        }
        assert_eq!(panel.size[0], 1.2);
        for right in [Vec3::X, Vec3::Y] {
            gesture.update(
                &mut panel,
                Some(Motion::Grab {
                    left: -right,
                    right,
                }),
            );
        }
        assert_eq!(panel.center, moved.center);
        assert!((panel.rotation * Vec3::X).distance(Vec3::Y) < 1e-5);
        gesture.update(&mut panel, Some(Motion::Stick([1., 1.])));
        assert!(panel.size[0] > 1.2 && panel.center.length() > moved.center.length());
        assert_eq!(panel.logical, moved.logical);
    }
}
