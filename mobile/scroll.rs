//! One-dimensional motion in physical pixels. Positive velocity advances the Grid.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const PAUSE: Duration = Duration::from_millis(55);
const HISTORY: Duration = Duration::from_millis(100);

pub struct Drag {
    samples: VecDeque<(Instant, f32)>,
    interrupted: Option<(Instant, f32)>,
}

impl Drag {
    /// Taking the previous fling stops it immediately, even for a stationary touch.
    pub fn new(now: Instant, y: f32, previous: Option<Fling>) -> Self {
        Self {
            samples: VecDeque::from([(now, y)]),
            interrupted: previous.map(|f| (now, f.at(now).1)),
        }
    }

    pub fn braking(&self) -> bool {
        self.interrupted.is_some()
    }

    pub fn sample(&mut self, now: Instant, y: f32) {
        let gap = now.duration_since(self.samples.back().unwrap().0);
        // winit timestamps delivery, so multiple moving samples may arrive
        // together after one delayed frame. A stationary pause still brakes.
        let moved = (self.samples.back().unwrap().1 - y).abs();
        if gap > HISTORY || (gap > PAUSE && moved < 1.) {
            self.samples.clear();
            if let Some((_, speed)) = &mut self.interrupted {
                *speed = 0.;
            }
        } else if gap < Duration::from_millis(1) && self.samples.len() > 1 {
            // winit may dispatch several moves together after a frame.
            self.samples.pop_back();
        }
        if self.samples.len() == 24 {
            self.samples.pop_front();
        }
        self.samples.push_back((now, y));
    }

    pub fn speed(&self, now: Instant, scale: f32) -> f32 {
        let &(last, y) = self.samples.back().unwrap();
        if now.duration_since(last) > PAUSE {
            return 0.;
        }
        // Fit recent finger positions against age, so upward motion is positive.
        let (mut t, mut d, mut tt, mut td, mut n) = (0., 0., 0., 0., 0.);
        for &(at, pos) in self.samples.iter().rev() {
            let age = last.duration_since(at);
            if age > HISTORY {
                break;
            }
            let dt = age.as_secs_f32();
            t += dt;
            d += pos - y;
            tt += dt * dt;
            td += dt * (pos - y);
            n += 1.;
        }
        let variance = tt - t * t / n;
        if variance < 0.000_008 {
            return 0.;
        }
        let max = 8000. * scale;
        ((td - t * d / n) / variance).clamp(-max, max)
    }

    pub fn release(self, now: Instant, scale: f32, bounds: (f32, f32)) -> Option<Fling> {
        let mut speed = self.speed(now, scale);
        if speed.abs() < 50. * scale {
            return None;
        }
        // Only a second quick swipe in the same direction can recover momentum.
        if let Some((down, old)) = self.interrupted
            && old * speed > 0.
            && speed.abs() > 500. * scale
        {
            let weight = (1. - now.duration_since(down).as_secs_f32() / 0.25).max(0.);
            speed += old * weight;
        }
        let max = 8000. * scale;
        Fling::new(now, speed.clamp(-max, max), scale, bounds)
    }
}

pub struct Fling {
    start: Instant,
    origin: f32,
    distance: f32,
    speed: f32,
    duration: f32,
}

impl Fling {
    fn new(start: Instant, speed: f32, scale: f32, (origin, limit): (f32, f32)) -> Option<Self> {
        // OverScroller's distance law with density in pixels per dp.
        let friction = 0.015 * 9.80665 * 39.37 * 160. * scale * 0.84;
        let distance = 0.35 * speed * (0.35 * speed.abs() / friction).powf(0.736_268);
        let distance = distance.clamp(-origin, limit - origin);
        // Shorten the curve near an edge, retaining the release speed and
        // reaching zero velocity exactly at the boundary.
        (distance != 0.).then_some(Self {
            start,
            origin,
            distance,
            speed,
            duration: 3. * distance / speed,
        })
    }

    /// Absolute position and velocity at display time, independent of frame count.
    pub fn at(&self, now: Instant) -> (f32, f32) {
        let remaining = (1. - now.duration_since(self.start).as_secs_f32() / self.duration).max(0.);
        (
            self.origin + self.distance * (1. - remaining.powi(3)),
            self.speed * remaining.powi(2),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn swipe(start: Instant, speed: f32, previous: Option<Fling>) -> Fling {
        let mut drag = Drag::new(start, 0., previous);
        for ms in (10..=100).step_by(10) {
            let dt = Duration::from_millis(ms);
            drag.sample(start + dt, -speed * dt.as_secs_f32());
        }
        drag.release(start + HISTORY, 1., (10000., 20000.)).unwrap()
    }

    #[test]
    fn recent_velocity_is_bounded_and_expires() {
        let now = Instant::now();
        let mut drag = Drag::new(now, 300., None);
        let at = |ms| now + Duration::from_millis(ms);
        drag.sample(at(0), 200.);
        assert_eq!(drag.speed(now, 2.), 0.);
        drag.sample(at(12), -500.);
        assert_eq!(drag.speed(at(12), 2.), 16000.);
        for ms in (20..=140).step_by(10) {
            drag.sample(at(ms), ms as f32);
        }
        assert!((drag.speed(at(140), 2.) + 1000.).abs() < 0.1);
        assert!(drag.release(at(200), 2., (1000., 2000.)).is_none());
        let mut slow = Drag::new(now, 0., None);
        slow.sample(at(40), 3.);
        assert!(slow.release(at(40), 2., (1000., 2000.)).is_none());
    }

    #[test]
    fn touch_stops_motion_and_only_a_quick_same_direction_swipe_adds_speed() {
        let now = Instant::now();
        let next = now + Duration::from_millis(200);
        let previous = || Some(swipe(now, 3000., None));
        let brake = Drag::new(next, 0., previous());
        assert!(brake.braking());
        assert!(brake.release(next + HISTORY, 1., (2000., 5000.)).is_none());
        let first = swipe(next, 3000., None);
        let faster = swipe(next, 3000., previous());
        assert!(faster.speed > first.speed && faster.distance > first.distance);
        assert_eq!(swipe(next, 7500., previous()).speed, 8000.);
        assert_eq!(swipe(next, -3000., previous()).speed, -first.speed);
        assert_eq!(
            swipe(next, 200., previous()).speed,
            swipe(next, 200., None).speed
        );
    }

    #[test]
    fn batched_motion_survives_a_slow_frame() {
        let start = Instant::now();
        let mut drag = Drag::new(start, 1800., None);
        for ms in [24, 52, 84, 153, 153] {
            drag.sample(start + Duration::from_millis(ms), 1800. - ms as f32 * 11.);
        }
        let up = start + Duration::from_millis(153);
        assert!(drag.speed(up, 3.) > 10000.);
        assert!(drag.release(up, 3., (2000., 30000.)).is_some());
    }

    #[test]
    fn both_edges_decelerate_to_rest_without_overshoot() {
        let now = Instant::now();
        for (speed, end) in [(3000., 500.), (-3000., 0.)] {
            assert!(Fling::new(now, speed, 1., (end, 500.)).is_none());
            let f = Fling::new(now, speed, 1., (250., 500.)).unwrap();
            let mut last = (250., speed);
            for ms in (0..=300).step_by(10) {
                let (p, v) = f.at(now + Duration::from_millis(ms));
                assert!((0. ..=500.).contains(&p) && (p - last.0) * speed >= 0.);
                assert!(v * speed >= 0. && v.abs() <= last.1.abs());
                last = (p, v);
            }
            assert_eq!(last, (end, 0.));
        }
    }

    #[test]
    fn drag_and_fling_match_across_refresh_rates_and_densities() {
        let now = Instant::now();
        let up = now + Duration::from_millis(130);
        let mut reference = None;
        for hz in [60, 90, 120, 144] {
            for scale in [1., 2.75] {
                let height = 800. * scale;
                let mut drag = Drag::new(now, height, None);
                for frame in 1.. {
                    let t = (frame as f32 / hz as f32).min(0.13);
                    drag.sample(
                        now + Duration::from_secs_f32(t),
                        height * (1. - 0.6 * t / 0.13),
                    );
                    if t == 0.13 {
                        break;
                    }
                }
                let f = drag.release(up, scale, (0., height * 10.)).unwrap();
                let mut pages = [0.; 4];
                for frame in 1..=2 * hz {
                    let (p, v) = f.at(up + Duration::from_secs_f32(frame as f32 / hz as f32));
                    if frame % (hz / 2) == 0 {
                        pages[frame / (hz / 2) - 1] = p / height;
                    }
                    if frame == 2 * hz {
                        assert_eq!(v, 0.);
                    }
                }
                assert!(pages[3] > 2.);
                for (p, expected) in pages.into_iter().zip(*reference.get_or_insert(pages)) {
                    assert!((p - expected).abs() < 0.0001);
                }
            }
        }
    }
}
