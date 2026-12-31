//! Defer taps until release so pinching cannot open a file or start a seek.
use super::*;
use crate::shared::scroll::{Drag, Fling};
use app::{Button, Key, Modifiers};
use winit::event::{Touch, TouchPhase};

type Point = (f32, f32);
type Viewport = Viewer<Display>;

fn key(v: &mut Viewport, key: Key, down: bool) {
    v.input(Input::Key {
        key,
        down,
        repeat: false,
    });
    v.host.request_redraw();
}

fn modifier(v: &mut Viewport, ctrl: bool) {
    v.input(Input::Modifiers(Modifiers {
        ctrl,
        ..Default::default()
    }));
}

pub(super) fn tap(v: &mut Viewport, p: Point, select: bool) {
    modifier(v, select);
    v.input(Input::Motion(p));
    v.input(Input::Button(Button::Left, true));
    v.input(Input::Button(Button::Left, false));
    modifier(v, false);
}

#[derive(Default)]
pub(super) struct InputState {
    points: Vec<(u64, Point)>,
    start: Point,
    deadline: Option<Instant>,
    drag: bool,
    held: bool,
    pinch: Option<f32>,
    video_pinch: Option<video_view::Pinch>,
    seek: Option<Key>,
    tracker: Option<Drag>,
    fling: Option<Fling>,
}

impl InputState {
    pub fn animating(&self) -> bool {
        self.fling.is_some()
    }

    fn stop(v: &mut Viewport) {
        let grid = v.grid.as_mut().unwrap();
        grid.set_speed(0.);
        grid.set_scrolling(false);
        v.host.request_redraw();
    }

    pub fn cancel(&mut self, v: &mut Viewport) {
        if self.animating() || (self.drag && self.tracker.is_some()) {
            Self::stop(v);
        }
        if let Some((video, _)) = v.host.video.get_mut() {
            video.set_scrubbing(false);
        }
        v.input(Input::Blur);
        *self = Self::default();
    }

    fn zone(&self, v: &Viewport) -> Key {
        let x = self.start.0 / v.host.extent[0] as f32;
        if x < 0.3 {
            Key::ArrowLeft
        } else if x > 0.7 {
            Key::ArrowRight
        } else {
            Key::Space
        }
    }

    pub fn tick(&mut self, now: Instant, v: &mut Viewport) -> Option<Instant> {
        if (self.animating() || self.tracker.is_some())
            && (!v.browsing() || v.grid.as_ref().unwrap().tree_open())
        {
            self.cancel(v);
            return None;
        }
        if let Some(fling) = &self.fling {
            let grid = v.grid.as_mut().unwrap();
            let (target, speed) = fling.at(now);
            let delta = target - grid.scroll_bounds().0;
            grid.set_speed(speed);
            if (delta != 0. && !grid.scroll_by(delta, &v.host)) || speed == 0. {
                self.fling = None;
                Self::stop(v);
            }
            return None;
        }
        if now < self.deadline? {
            return self.deadline;
        }
        self.deadline = None;
        if v.playing() {
            self.held = true;
            let action = self.zone(v);
            if action == Key::Space {
                let camera = v.host.camera.get();
                let vr = camera.vr.is_none();
                v.host.camera.set(camera.projection(vr));
                v.host.request_redraw();
                log::info!("Mobile touch=projection vr180={vr}");
            } else {
                if let Some((video, _)) = v.host.video.get_mut() {
                    video.set_scrubbing(true);
                }
                key(v, action, true);
                self.seek = Some(action);
                log::info!("Mobile touch=hold key={action:?}");
            }
        } else if v.browsing() && !v.grid.as_ref().unwrap().tree_open() {
            self.held = true;
            tap(v, self.start, true);
            log::info!("Mobile touch=select");
        }
        None
    }

    fn distance(&self) -> f32 {
        let (_, a) = self.points[0];
        let (_, b) = self.points[1];
        (a.0 - b.0).hypot(a.1 - b.1).max(1.)
    }

    fn moved(&mut self, now: Instant, p: Point, last: Point, v: &mut Viewport) {
        let slop = 7. * v.host.scale;
        let tree = v.browsing() && v.grid.as_ref().unwrap().tree_open();
        let (dx, dy) = (p.0 - last.0, p.1 - last.1);
        if let Some(pinch) = &self.video_pinch {
            let camera = pinch.update(v.host.extent, self.points[0].1, self.points[1].1);
            Self::change(v, camera, now);
            return;
        }
        if let Some(old) = self.pinch {
            if self.points.len() != 2 || tree || v.playing() {
                return;
            }
            let dist = self.distance();
            let steps = (dist / old).ln() / 1.14f32.ln();
            if steps.abs() >= if v.browsing() { 1.5 } else { 0.05 } {
                let (_, a) = self.points[0];
                let (_, b) = self.points[1];
                self.drag = true;
                self.pinch = Some(dist);
                modifier(v, true);
                v.input(Input::Motion(((a.0 + b.0) / 2., (a.1 + b.1) / 2.)));
                v.input(Input::Wheel(0., steps));
                modifier(v, false);
            }
            return;
        }
        if self.held {
            return;
        }
        if let Some(tracker) = &mut self.tracker {
            tracker.sample(now, p.1);
        }
        let first = !self.drag;
        if first {
            if (p.0 - self.start.0).hypot(p.1 - self.start.1) <= slop {
                return;
            }
            self.drag = true;
            self.deadline = None;
            if !v.playing() && !v.browsing() {
                v.input(Input::Motion(self.start));
                v.input(Input::Button(Button::Left, true));
            }
        }
        if let Some(tracker) = &self.tracker {
            let grid = v.grid.as_mut().unwrap();
            if first {
                grid.set_scrolling(true);
            }
            grid.set_speed(tracker.speed(now, v.host.scale));
            // Apply the full displacement once the gesture crosses touch slop.
            grid.scroll_by(if first { self.start.1 - p.1 } else { -dy }, &v.host);
        } else if tree {
            v.input(Input::Wheel(0., dy / (102. * v.host.scale)));
        } else if v.playing() {
            Self::change(v, v.host.camera.get().drag(v.host.extent, (dx, dy)), now);
        } else {
            v.input(Input::Motion(p));
        }
    }

    fn change(v: &Viewport, camera: video_view::Camera, _now: Instant) {
        if v.host.camera.get() != camera {
            v.host.camera.set(camera);
            #[cfg(feature = "scroll-test")]
            v.host.changed.set(Some(_now));
            v.host.request_redraw();
        }
    }

    pub fn handle(&mut self, t: Touch, v: &mut Viewport, app: &AndroidApp) {
        let now = Instant::now();
        let p = (t.location.x as f32, t.location.y as f32);
        let grid = v.browsing() && !v.grid.as_ref().unwrap().tree_open();
        if !grid && (self.animating() || self.tracker.is_some()) {
            self.cancel(v);
        }
        match t.phase {
            TouchPhase::Started => {
                if self.points.iter().any(|(id, _)| *id == t.id) {
                    return;
                }
                self.points.push((t.id, p));
                if self.points.len() == 1 {
                    self.start = p;
                    if grid {
                        self.tracker = Some(Drag::new(now, p.1, self.fling.take()));
                    }
                    if self.tracker.as_ref().is_some_and(Drag::braking) {
                        Self::stop(v);
                    } else {
                        self.deadline = Some(now + Duration::from_millis(450));
                    }
                } else if self.points.len() == 2 && v.playing() {
                    self.deadline = None;
                    self.held = false;
                    self.drag = true;
                    if let Some(action) = self.seek.take() {
                        key(v, action, false);
                        if let Some((video, _)) = v.host.video.get_mut() {
                            video.set_scrubbing(false);
                        }
                    }
                    self.video_pinch = Some(video_view::Pinch::new(
                        v.host.camera.get(),
                        v.host.extent,
                        self.points[0].1,
                        p,
                    ));
                    #[cfg(feature = "scroll-test")]
                    log::info!("M33 pinch first={} second={}", self.points[0].0, t.id);
                } else if self.points.len() == 2 && !self.held {
                    if let Some(tracker) = self.tracker.take() {
                        if self.drag {
                            Self::stop(v);
                        }
                        self.drag |= tracker.braking();
                    }
                    self.deadline = None;
                    self.pinch = Some(self.distance());
                    v.input(Input::Blur);
                } else {
                    self.cancel(v);
                }
            }
            TouchPhase::Moved | TouchPhase::Ended => {
                let Some(i) = self.points.iter().position(|(id, _)| *id == t.id) else {
                    return;
                };
                let last = std::mem::replace(&mut self.points[i].1, p);
                // ACTION_UP may contain displacement absent from the last move.
                if last != p {
                    self.moved(now, p, last, v);
                }
                if t.phase == TouchPhase::Moved {
                    return;
                }
                self.points.swap_remove(i);
                if !self.points.is_empty() {
                    if self.video_pinch.take().is_some() {
                        self.start = self.points[0].1;
                        #[cfg(feature = "scroll-test")]
                        log::info!("M33 remaining={}", self.points[0].0);
                    }
                    return;
                }
                let mut fling = None;
                if let Some(action) = self.seek.take() {
                    key(v, action, false);
                    if let Some((video, _)) = v.host.video.get_mut() {
                        video.set_scrubbing(false);
                    }
                    log::info!("Mobile touch=release");
                } else if self.pinch.is_some() {
                    if !self.drag && v.browsing() {
                        v.input(Input::Button(Button::Right, true));
                    }
                } else if self.drag {
                    if let Some(tracker) = self.tracker.take() {
                        let grid = v.grid.as_mut().unwrap();
                        fling = tracker.release(now, v.host.scale, grid.scroll_bounds());
                        if let Some(f) = &fling {
                            grid.set_speed(f.at(now).1);
                        } else {
                            Self::stop(v);
                        }
                    } else if !v.playing() && !v.browsing() {
                        v.input(Input::Button(Button::Left, false));
                    }
                } else if !self.held && !self.tracker.as_ref().is_some_and(Drag::braking) {
                    if v.playing() {
                        let action = self.zone(v);
                        key(v, action, true);
                        key(v, action, false);
                        log::info!("Mobile touch=tap key={action:?}");
                    } else if v.browsing()
                        && let Some([x, y, width, height]) =
                            v.grid.as_ref().unwrap().storage_link(&v.host)
                        && [self.start, p].iter().all(|&(a, b)| {
                            (x..x + width).contains(&a) && (y..y + height).contains(&b)
                        })
                    {
                        if let Err(e) = storage::request(app) {
                            log::warn!("Cannot open storage settings: {e}");
                        }
                    } else {
                        tap(v, p, false);
                    }
                }
                *self = Self {
                    fling,
                    ..Self::default()
                };
            }
            TouchPhase::Cancelled => self.cancel(v),
        }
    }
}
