//! Defer taps until release so pinching cannot open a file or start a seek.
use super::*;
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
    seek: Option<Key>,
}

impl InputState {
    pub fn cancel(&mut self, v: &mut Viewport) {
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
        if now < self.deadline? {
            return self.deadline;
        }
        self.deadline = None;
        if v.playing() {
            self.held = true;
            let action = self.zone(v);
            if action == Key::Space {
                let camera = v.host.camera.get().is_none().then_some([0.; 2]);
                v.host.camera.set(camera);
                log::info!("Mobile touch=projection vr180={}", camera.is_some());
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

    pub fn handle(&mut self, t: Touch, v: &mut Viewport, app: &AndroidApp) {
        let p = (t.location.x as f32, t.location.y as f32);
        let slop = 7. * v.host.scale;
        let tree = v.browsing() && v.grid.as_ref().unwrap().tree_open();
        match t.phase {
            TouchPhase::Started => {
                self.points.push((t.id, p));
                if self.points.len() == 1 {
                    self.start = p;
                    self.deadline = Some(Instant::now() + Duration::from_millis(450));
                } else if self.points.len() == 2 && !self.held {
                    self.deadline = None;
                    self.pinch = Some(self.distance());
                    v.input(Input::Blur);
                } else {
                    self.cancel(v);
                }
            }
            TouchPhase::Moved => {
                let Some((_, last)) = self.points.iter_mut().find(|(id, _)| *id == t.id) else {
                    return;
                };
                let (dx, dy) = (p.0 - last.0, p.1 - last.1);
                *last = p;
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
                if !self.drag {
                    if (p.0 - self.start.0).hypot(p.1 - self.start.1) <= slop {
                        return;
                    }
                    self.drag = true;
                    self.deadline = None;
                    if !v.playing() && !tree {
                        v.input(Input::Motion(self.start));
                        v.input(Input::Button(Button::Left, true));
                    }
                }
                if tree {
                    v.input(Input::Wheel(0., dy / (102. * v.host.scale)));
                } else if v.playing() {
                    if let Some([yaw, pitch]) = v.host.camera.get() {
                        let k = 2. / v.host.extent[1] as f32;
                        v.host.camera.set(Some([
                            (yaw - dx * k).clamp(-1.57, 1.57),
                            (pitch + dy * k).clamp(-1.57, 1.57),
                        ]));
                    }
                } else {
                    v.input(Input::Motion(p));
                }
            }
            TouchPhase::Ended => {
                let Some(i) = self.points.iter().position(|(id, _)| *id == t.id) else {
                    return;
                };
                self.points.swap_remove(i);
                if !self.points.is_empty() {
                    return;
                }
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
                    if !v.playing() && !tree {
                        v.input(Input::Button(Button::Left, false));
                    }
                } else if !self.held {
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
                *self = Self::default();
            }
            TouchPhase::Cancelled => self.cancel(v),
        }
    }
}
