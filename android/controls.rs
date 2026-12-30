use glam::{Mat4, Quat, Vec3};

pub(crate) const SIZE: [u32; 2] = [1280, 960];

/// Inverse of screen.wgsl. OpenXR aim points along local -Z.
fn intersect(anchor: Mat4, origin: Vec3, aim: Quat) -> Option<(f32, f32)> {
    let inverse = anchor.inverse();
    let p = inverse.transform_point3(origin);
    let d = inverse.transform_vector3(aim * Vec3::NEG_Z);
    if !aim.is_normalized() || d.z >= -1e-6 || p.z <= -2. {
        return None;
    }
    let point = p + d * ((-2. - p.z) / d.z);
    let u = point.x / 2.4 + 0.5;
    let v = 0.5 - point.y / 1.8;
    ((0.0..1.0).contains(&u) && (0.0..1.0).contains(&v))
        .then_some((u * SIZE[0] as f32, v * SIZE[1] as f32))
}

#[cfg(target_os = "android")]
use super::{Button, Duration, Host, Input, Instant, Key, Kind, Modifiers, Viewer};

#[cfg(target_os = "android")]
#[derive(Default)]
pub(crate) struct Controls {
    pub pointer: Option<(f32, f32)>,
    pub stereo: bool,
    pub swap: bool,
    pub mixed_reality: bool,
    stick_click: bool,
    tracked: bool,
    trigger: bool,
    pressed: bool,
    a: bool,
    b: bool,
    repeat: Option<Instant>,
}

#[cfg(target_os = "android")]
impl Controls {
    pub(crate) fn update(
        &mut self,
        viewer: &mut Viewer<impl Host>,
        controller: Option<xr_runtime::Controller>,
        anchor: Mat4,
        now: Instant,
    ) {
        let key = |v: &mut Viewer<_>, key| {
            for down in [true, false] {
                v.input(Input::Key {
                    key,
                    down,
                    repeat: false,
                });
            }
        };
        let video = viewer.playing();
        self.stereo &= video;
        let Some(c) = controller else {
            if self.tracked {
                viewer.input(Input::Blur);
                viewer.input(Input::Leave);
                self.pointer = None;
                self.pressed = false;
                self.repeat = None;
                self.tracked = false;
            }
            return;
        };
        let p = c.aim.position;
        let q = c.aim.orientation;
        let hit = intersect(
            anchor,
            Vec3::new(p.x, p.y, p.z),
            Quat::from_xyzw(q.x, q.y, q.z, q.w),
        );
        if let Some(point) = hit {
            if Some(point) != self.pointer {
                viewer.input(Input::Motion(point));
            }
        } else if self.pointer.is_some() {
            if self.pressed {
                viewer.input(Input::Blur);
                self.pressed = false;
            }
            viewer.input(Input::Leave);
        }
        self.pointer = hit;
        // Wait for neutral on focus recovery. Mid-press tracking loss must never
        // synthesize a click on whichever file happens to be under the next ray.
        if !self.tracked {
            self.stick_click = c.stick_click;
            self.a = c.a;
            self.b = c.b;
            self.trigger = c.trigger > 0.35;
            self.tracked = true;
        }
        if c.stick_click && !self.stick_click && !self.stereo {
            self.mixed_reality = !self.mixed_reality;
            log::info!("MR requested={}", self.mixed_reality);
        }
        self.stick_click = c.stick_click;
        let back = c.b && !self.b;
        let action = c.a && !self.a;
        self.b = c.b;
        self.a = c.a;
        let down = c.trigger >= if self.trigger { 0.35 } else { 0.65 };
        if back || action {
            viewer.input(Input::Blur);
            self.pressed = false;
            self.trigger = down;
            if back {
                log::info!("Back");
                key(
                    viewer,
                    if viewer.depth > 0 {
                        Key::Backspace
                    } else {
                        Key::Escape
                    },
                );
            } else if video {
                self.stereo = !self.stereo;
                self.swap = c.grip >= 0.5;
                log::info!("VR180 enabled={}", self.stereo);
            } else if viewer.browsing() {
                viewer.input(Input::Button(Button::Right, true));
                viewer.input(Input::Button(Button::Right, false));
            } else if viewer.kind == Kind::Archive {
                key(viewer, Key::Enter);
            }
            return;
        }
        if self.trigger != down {
            self.trigger = down;
            if video && down {
                key(viewer, Key::Space);
            } else if down && hit.is_some() {
                // Latch Grip at press so releasing both controls together is safe.
                viewer.input(Input::Modifiers(Modifiers {
                    ctrl: c.grip >= 0.5,
                    ..Default::default()
                }));
                viewer.input(Input::Button(Button::Left, true));
                self.pressed = true;
            } else if self.pressed {
                viewer.input(Input::Button(Button::Left, false));
                viewer.input(Input::Modifiers(Modifiers::default()));
                self.pressed = false;
            }
        }
        let [x, y] = c.stick;
        if x.abs().max(y.abs()) < 0.55 {
            self.repeat = None;
        } else if !down && self.repeat.is_none_or(|t| now >= t) {
            self.repeat = Some(now + Duration::from_millis(360));
            if video {
                if x.abs() >= 0.55 {
                    key(
                        viewer,
                        if x > 0. {
                            Key::ArrowRight
                        } else {
                            Key::ArrowLeft
                        },
                    );
                }
            } else if x.abs() > y.abs() {
                viewer.input(Input::Modifiers(Modifiers {
                    ctrl: true,
                    ..Default::default()
                }));
                viewer.input(Input::Wheel(0., x.signum()));
                viewer.input(Input::Modifiers(Modifiers::default()));
            } else {
                viewer.input(Input::Wheel(0., y.signum()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchored_aim_hits_each_cell_and_rejects_misses() {
        let q = Quat::from_rotation_y(0.8);
        let anchor = Mat4::from_rotation_translation(q, Vec3::new(1., 2., 3.));
        for n in 2..=4 {
            for i in 0..n * n {
                let ([x, y], [w, h]) = super::super::super::layout::cell_rect(SIZE, n, i);
                let x = (x + w / 2) as f32;
                let y = (y + h / 2) as f32;
                let point = Vec3::new(2.4 * (x / 1280. - 0.5), 1.8 * (0.5 - y / 960.), -2.);
                let origin = Vec3::new(0.22, -0.15, -0.3);
                let aim = q * Quat::from_rotation_arc(Vec3::NEG_Z, (point - origin).normalize());
                let (u, v) = intersect(anchor, anchor.transform_point3(origin), aim).unwrap();
                assert!((x - u).abs() < 0.001 && (y - v).abs() < 0.001);
            }
        }
        for (origin, angle) in [
            (Vec3::ZERO, std::f32::consts::PI),
            (Vec3::X * 2., 0.),
            (Vec3::NEG_Z * 3., 0.),
        ] {
            assert!(intersect(Mat4::IDENTITY, origin, Quat::from_rotation_y(angle)).is_none());
        }
    }
}
