//! Single-surface transforms, independent of the decoder and media clock.
use std::f32::consts::FRAC_PI_2;

type Point = (f32, f32);
const DEFAULT_FOV: f32 = 1.465;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Camera {
    /// Yaw, pitch and actual vertical field of view, in radians.
    pub vr: Option<[f32; 3]>,
    /// Zoom and translation in half-screen units, positive to the right and down.
    pub flat: [f32; 3],
    aspect: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            vr: None,
            flat: [1., 0., 0.],
            aspect: 1.,
        }
    }
}

impl Camera {
    pub fn projection(mut self, vr: bool) -> Self {
        self.vr = vr.then_some([0., 0., DEFAULT_FOV]);
        self
    }

    pub fn fitted(mut self, extent: [u32; 2], aspect: f32) -> Self {
        self.aspect = aspect;
        self.clamp_pan(extent);
        self
    }

    fn clamp_pan(&mut self, [w, h]: [u32; 2]) {
        let ratio = self.aspect * h as f32 / w as f32;
        let [scale, x, y] = self.flat;
        let limit = |span: f32| (scale * span.min(1.) - 1.).max(0.);
        let (dx, dy) = (limit(ratio), limit(1. / ratio));
        self.flat = [scale, x.clamp(-dx, dx), y.clamp(-dy, dy)];
    }

    pub fn drag(mut self, size: [u32; 2], (dx, dy): Point) -> Self {
        if let Some([yaw, pitch, fov]) = &mut self.vr {
            let k = 2. * (*fov * 0.5).tan() / size[1] as f32;
            *yaw = (*yaw - k * dx).clamp(-FRAC_PI_2, FRAC_PI_2);
            *pitch = (*pitch + k * dy).clamp(-FRAC_PI_2, FRAC_PI_2);
        } else {
            self.flat[1] += 2. * dx / size[0] as f32;
            self.flat[2] += 2. * dy / size[1] as f32;
            self.clamp_pan(size);
        }
        self
    }
}

// winit reports each pointer separately. Keep the two original contacts
// throughout the pinch so packet order and intermediate clamping cannot drift.
pub struct Pinch {
    view: Camera,
    center: Point,
    span: f32,
}

fn measure([w, h]: [u32; 2], a: Point, b: Point) -> (Point, f32) {
    let center = ((a.0 + b.0) / w as f32 - 1., (a.1 + b.1) / h as f32 - 1.);
    (center, (a.0 - b.0).hypot(a.1 - b.1).max(1.))
}

impl Pinch {
    pub fn new(view: Camera, size: [u32; 2], a: Point, b: Point) -> Self {
        let (center, span) = measure(size, a, b);
        Self { view, center, span }
    }

    pub fn update(&self, size: [u32; 2], a: Point, b: Point) -> Camera {
        let ((x, y), span) = measure(size, a, b);
        let ratio = span / self.span;
        let mut next = self.view;
        if let Some([_, _, fov]) = &mut next.vr {
            // Screen magnification is proportional to cot(vertical FOV / 2).
            *fov = (2. * ((*fov * 0.5).tan() / ratio).atan())
                .clamp(30f32.to_radians(), 120f32.to_radians());
        } else {
            let [old, tx, ty] = next.flat;
            let scale = (old * ratio).clamp(1., 8.);
            next.flat = [
                scale,
                x - (self.center.0 - tx) * scale / old,
                y - (self.center.1 - ty) * scale / old,
            ];
            next.clamp_pan(size);
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn midpoint_tracks_content_and_remaining_finger_continues() {
        let size = [1000, 1000];
        let start = Camera::default().fitted(size, 1.);
        let pinch = Pinch::new(start, size, (350., 600.), (450., 600.));
        let moved = pinch.update(size, (400., 600.), (600., 600.));
        let [zoom, x, y] = moved.flat;
        assert_eq!(zoom, 2.);
        assert!((x - 0.4).abs() < 0.00001 && (y + 0.2).abs() < 0.00001);
        assert_eq!(moved, moved.drag(size, (0., 0.)));
        assert!((moved.drag(size, (30., 0.)).flat[1] - x - 0.06).abs() < 0.00001);
        assert_eq!(pinch.update(size, (600., 600.), (400., 600.)), moved);
        assert_eq!(pinch.update(size, (400., 500.), (400., 500.)), start);
    }

    #[test]
    fn letterbox_and_zoom_bound_the_pan() {
        let size = [1000, 2000];
        let camera = Camera::default().fitted(size, 2.);
        assert_eq!(camera.drag(size, (100., 200.)), camera);
        let gesture = Pinch::new(camera, size, (400., 500.), (500., 500.));
        let zoomed = gesture.update(size, (200., 500.), (500., 500.));
        assert_eq!(zoomed.drag(size, (5000., 5000.)).flat, [3., 2., 0.]);
        assert_eq!(gesture.update(size, (0., 0.), (1000., 2000.)).flat[0], 8.);
    }

    #[test]
    fn rays_zoom_without_changing_orientation() {
        let size = [1000, 1000];
        let start = Camera::default().projection(true).drag(size, (100., 50.));
        let [yaw, pitch, fov] = start.vr.unwrap();
        let gesture = Pinch::new(start, size, (400., 500.), (600., 500.));
        let spread = gesture.update(size, (300., 500.), (700., 500.)).vr.unwrap();
        assert_eq!(spread[..2], [yaw, pitch]);
        assert!(((spread[2] / 2.).tan() * 2. - (fov / 2.).tan()).abs() < 0.00001);
        assert_eq!(
            gesture.update(size, (0., 500.), (1000., 500.)).vr.unwrap()[2],
            30f32.to_radians()
        );
        assert_eq!(
            gesture.update(size, (499., 500.), (501., 500.)).vr.unwrap()[2],
            120f32.to_radians()
        );
    }
}
