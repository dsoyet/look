#![cfg(target_os = "android")]

use super::*;
pub(super) mod projection;
use glam::{Mat4, Quat, Vec3};
mod panel;
pub(super) mod wall;
use sessions::{MAX_WINDOWS, Windows};
use spatial::{Manipulator, Motion, Spatial};
use xr_runtime::{AndroidApp, Application, Controller, Frame, Gpu, openxr as xr};

static ROOT: std::sync::OnceLock<(PathBuf, grid::Options)> = std::sync::OnceLock::new();

pub(super) static SHARED_THUMBNAILS: std::sync::atomic::AtomicI32 =
    std::sync::atomic::AtomicI32::new(0);
fn options(app: &AndroidApp) -> jni::errors::Result<grid::Options> {
    use jni::{JValue, JavaVM, jni_sig, jni_str, objects::JObject};
    // NativeActivity owns both references throughout android_main.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let activity = app.activity_as_ptr().cast();
    vm.attach_current_thread(|env| -> jni::errors::Result<_> {
        let activity = unsafe { env.as_cast_raw::<JObject>(&activity)? };
        let intent = env
            .call_method(
                &activity,
                jni_str!("getIntent"),
                jni_sig!("()Landroid/content/Intent;"),
                &[],
            )?
            .l()?;
        let loader = env
            .call_method(
                activity,
                jni_str!("getClassLoader"),
                jni_sig!("()Ljava/lang/ClassLoader;"),
                &[],
            )?
            .l()?;
        let loader = env.cast_local::<jni::objects::JClassLoader>(loader)?;
        let name = env.new_string("com.dsoyet.look.SharedThumbnails")?;
        let class = loader.load_class(env, &name)?;
        let shared = env
            .call_static_method(&class, jni_str!("consume"), jni_sig!("()I"), &[])?
            .i()?;
        SHARED_THUMBNAILS.store(shared, Ordering::Relaxed);
        let key = env.new_string("static")?;
        let fixed = env
            .call_method(
                &intent,
                jni_str!("getBooleanExtra"),
                jni_sig!("(Ljava/lang/String;Z)Z"),
                &[JValue::Object(&key), JValue::Bool(jni::sys::JNI_FALSE)],
            )?
            .z()?;
        let key = env.new_string("interval")?;
        let interval = env
            .call_method(
                &intent,
                jni_str!("getFloatExtra"),
                jni_sig!("(Ljava/lang/String;F)F"),
                &[JValue::Object(&key), JValue::Float(3.)],
            )?
            .f()?;
        Ok(grid::Options::spatial(fixed, interval))
    })
}

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_tag("LookXR")
            .with_max_level(log::LevelFilter::Info),
    );
    std::panic::set_hook(Box::new(|panic| log::error!("{panic}")));
    if let Some(dir) = app.internal_data_path() {
        let _ = preview::TEMP.set(dir);
    }
    let Some(dir) = app.external_data_path() else {
        log::error!("External storage unavailable");
        return;
    };
    let options = options(&app).unwrap_or_else(|e| {
        log::warn!("Grid options unavailable: {e}");
        grid::Options::spatial(false, 3.)
    });
    source::init(&app);
    let _ = ROOT.set((dir, options));
    if let Err(err) = xr_runtime::run::<Screen>(app, "Look") {
        log::error!("{err:#}");
    }
}

struct Screen {
    // Drop all browsers (including any player) before closing the sampler.
    windows: Windows<platform::Browser>,
    shared: platform::Shared,
    panel: panel::Panel,
    wall: wall::Wall,
    restore_wall: Option<usize>,
    hands: hands::Hands,
    previous: Option<Controller>,
    grab: Option<Grab>,
    motion: Manipulator,
    moving: bool,
    last_prune: Instant,
    mr: bool,
    anchor: Option<Mat4>,
    #[cfg(feature = "stereo-test")]
    test: projection::Test,
}

struct Grab {
    origin: Vec3,
    aim: Quat,
    began: Instant,
    moved: bool,
}

fn position(view: &xr::View) -> Vec3 {
    let p = view.pose.position;
    Vec3::new(p.x, p.y, p.z)
}

fn rotation(view: &xr::View) -> Quat {
    let q = view.pose.orientation;
    Quat::from_xyzw(q.x, q.y, q.z, q.w)
}

impl Application for Screen {
    const QUAD_EXTENT: Option<[u32; 2]> = Some(platform::SIZE);
    const MAX_PANELS: usize = MAX_WINDOWS + 1;
    const ANDROID_VIDEO: bool = true;
    const RIGHT_CONTROLLER: bool = true;
    const HAND_TRACKING: bool = true;
    const PASSTHROUGH: bool = true;

    fn new(gpu: &Gpu) -> Self {
        let shared = platform::Shared::new(gpu);
        let (root, options) = ROOT.get().unwrap();
        let browser = platform::Browser::new(gpu, &shared, root.clone(), *options, 0, false);
        log::info!(
            "Windows limit={} cylinder={}",
            gpu.panel_limit,
            gpu.cylinder
        );
        Self {
            windows: Windows::new(gpu.panel_limit, Mat4::IDENTITY, browser),
            shared,
            panel: panel::Panel::new(gpu),
            wall: wall::Wall::new(gpu),
            restore_wall: None,
            hands: Default::default(),
            previous: None,
            grab: None,
            motion: Default::default(),
            moving: false,
            last_prune: Instant::now(),
            mr: false,
            anchor: None,
            #[cfg(feature = "stereo-test")]
            test: projection::Test::new(gpu),
        }
    }

    fn render(&mut self, mut frame: Frame) {
        #[cfg(feature = "startup-test")]
        log::info!(
            "M27 frame predicted_ns={}",
            frame.predicted_display_time.as_nanos()
        );
        let views = frame.views;
        let anchor = if let Some(anchor) = self.anchor {
            anchor
        } else {
            let model = Mat4::from_rotation_translation(
                rotation(&views[0]).slerp(rotation(&views[1]), 0.5),
                (position(&views[0]) + position(&views[1])) * 0.5,
            );
            self.windows.active().space = Spatial::new(model, 0);
            self.anchor = Some(model);
            self.trace_window("anchor");
            model
        };
        #[cfg(feature = "stereo-test")]
        if cfg!(feature = "stereo-test") {
            if let Err(e) = frame.projection() {
                log::error!("Stereo acquisition: {e:#}");
                return;
            }
            self.test.draw(&mut frame, anchor);
            return;
        }
        self.shared.sampler.submit();
        // A cancelled worker can outlive its window and drop the last
        // reference after close, even with no further Canvas redraw.
        if self.last_prune.elapsed() >= Duration::from_secs(1) {
            self.shared.canvas.prune();
            self.last_prune = Instant::now();
        }
        self.input(&mut frame, anchor);
        let immersive = self.windows.active().content.immersive();
        frame.set_passthrough(self.mr && !immersive);

        if self.windows.active().content.sphere() {
            let browser = &mut self.windows.active().content;
            if let Err(e) = browser.draw_wall(&mut self.wall, &mut frame, anchor) {
                log::error!("Sphere draw: {e:#}");
            }
            return;
        }
        // The single native video pass owns the fresh eye encoder. Retained
        // panel draws use the session's separate panel encoder.
        let mut video = None;
        for (slot, window) in self.windows.slots.iter_mut().enumerate() {
            let Some(w) = window else { continue };
            if w.content.playing() && w.content.draw_video(&mut frame, anchor, &w.space) {
                video = Some(slot);
                break;
            }
        }
        // Stop, failure and EOS can restore browsing in draw_video. Never
        // submit the spherical Grid through a flat panel for one frame.
        if video.is_none() && self.windows.active().content.sphere() {
            let browser = &mut self.windows.active().content;
            if let Err(e) = browser.draw_wall(&mut self.wall, &mut frame, anchor) {
                log::error!("Restore sphere: {e:#}");
            }
            return;
        }
        // The retained bundle already owns the chosen cover. Isolate that
        // tile until Gallery has recorded a real image, without any copy.
        if video.is_none()
            && !self.wall.tiles.is_empty()
            && let Some(slot) = self.windows.active().content.loading_slot()
        {
            if let Err(e) = self.wall.draw(&mut frame, anchor, None, Some(slot)) {
                log::error!("Waiting for video: {e:#}");
            }
            #[cfg(feature = "startup-test")]
            log::info!("M27 feedback");
            return;
        }
        self.wall.release();
        if immersive && let Some(slot) = video {
            let w = self.windows.slots[slot].as_mut().unwrap();
            w.content.subtitles(&mut frame, &w.space);
            return;
        }
        let focus = self.windows.focus;
        frame.set_projection_front(video == Some(focus));
        for slot in [1 - focus, focus] {
            let Some(w) = &mut self.windows.slots[slot] else {
                continue;
            };
            // A sphere has no retained Quad image to load while the first video frame is pending.
            if !w.space.visible
                || (w.content.prefers_sphere() && w.content.playing())
                || video == Some(slot)
                || (immersive && slot != focus)
            {
                continue;
            }
            if let Err(e) = self.panel.draw(&mut frame, slot, &w.space, &mut w.content) {
                log::error!("Panel {slot} draw: {e:#}");
            }
        }
        if let Some(slot) = video {
            let w = self.windows.slots[slot].as_mut().unwrap();
            w.content.subtitles(&mut frame, &w.space);
        }
        if let [Some(a), Some(b)] = &mut self.windows.slots {
            a.content.balance(&mut b.content);
        }
    }
}

impl Screen {
    fn input(&mut self, frame: &mut Frame, anchor: Mat4) {
        let (controller, dual) = self.hands.sample(frame);
        let before = std::mem::replace(&mut self.previous, controller);
        let old = self.windows.focus;
        let immersive = self.windows.active().content.immersive();
        let mut routed = controller;
        let sphere = self.windows.active().content.sphere();
        let mut motion = if immersive || sphere { None } else { dual };
        let mut hit = None;

        if let Some(c) = controller {
            let last = before.unwrap_or(c);
            let p = c.aim.position;
            let q = c.aim.orientation;
            let origin = Vec3::new(p.x, p.y, p.z);
            let aim = Quat::from_xyzw(q.x, q.y, q.z, q.w);
            let grip = c.grip >= 0.5;
            let stick = grip && c.stick.iter().any(|v| v.abs() >= 0.3);
            if !immersive && self.grab.is_none() && !self.moving {
                hit = if sphere {
                    self.windows
                        .active()
                        .content
                        .wall_hit(&self.wall.tiles, anchor, origin, aim)
                } else {
                    self.windows.point(origin, aim, c.trigger >= 0.35)
                };
            }
            if !immersive && self.grab.is_none() && c.stick_click && !last.stick_click {
                if grip {
                    self.grab = Some(Grab {
                        origin,
                        aim,
                        began: Instant::now(),
                        moved: false,
                    });
                    if !sphere {
                        self.motion.update(
                            &mut self.windows.active().space,
                            Some(Motion::Drag { origin, aim }),
                        );
                    }
                } else {
                    self.mr = !self.mr;
                    log::info!("MR requested={}", self.mr);
                }
            }
            if let Some(grab) = &mut self.grab {
                routed = None;
                grab.moved |= origin.distance(grab.origin) > 0.025
                    || aim.angle_between(grab.aim).abs() > 0.035;
                if c.stick_click && grip {
                    if !sphere {
                        motion = Some(if grab.moved {
                            Motion::Drag { origin, aim }
                        } else {
                            Motion::Drag {
                                origin: grab.origin,
                                aim: grab.aim,
                            }
                        });
                    }
                } else {
                    if !grab.moved && grab.began.elapsed() < Duration::from_millis(500) {
                        let single = self.windows.slots.iter().flatten().count() == 1;
                        let w = self.windows.active();
                        if sphere {
                            w.content.set_sphere(false);
                            w.space.curvature = 0.;
                            log::info!("Layout Quad");
                        } else if w.space.curvature > 0. && single && w.content.browsing() {
                            w.space.curvature = 0.;
                            w.content.set_sphere(true);
                            log::info!("Layout Sphere");
                        } else {
                            w.space.toggle_curve();
                            log::info!(
                                "Layout {}",
                                if w.space.curvature > 0. {
                                    "Cylinder"
                                } else {
                                    "Quad"
                                }
                            );
                        }
                    }
                    self.grab = None;
                }
            } else if !immersive
                && (c.b || c.a)
                && (self.moving || (grip && (c.trigger >= 0.35 || last.trigger >= 0.35)))
            {
                // Suppress a chord during capture. A skipped intersection
                // does not mean the user pointed outside both windows.
                routed = None;
            } else if !immersive && grip && (c.b || (c.a && hit.is_none())) {
                routed = None;
                if c.b && !last.b {
                    if hit.is_some() {
                        self.windows.active().space = Spatial::new(anchor, self.windows.focus);
                        self.trace_window("reset");
                    } else if let Some(slot) = self.windows.close() {
                        self.panel.release(frame, slot);
                        if self.restore_wall.take() == Some(self.windows.focus) {
                            self.windows.active().content.set_sphere(true);
                        }
                        self.shared.canvas.prune();
                        log::info!("Window close slot={slot}");
                    }
                } else if c.a && !last.a && hit.is_none() {
                    let (root, options) = ROOT.get().unwrap();
                    if self.windows.create(anchor, |slot| {
                        platform::Browser::new(
                            frame.gpu,
                            &self.shared,
                            root.clone(),
                            *options,
                            slot,
                            true,
                        )
                    }) {
                        let previous = &mut self.windows.slots[old].as_mut().unwrap().content;
                        if previous.prefers_sphere() {
                            self.restore_wall = Some(old);
                            previous.set_sphere(false);
                        }
                        self.windows.active().content.set_sphere(false);
                        self.trace_window("create");
                    }
                }
            } else if stick && !immersive && !sphere {
                routed = None;
                motion = Some(Motion::Stick(c.stick));
            }
        } else {
            self.grab = None;
            self.windows.cancel();
        }
        if old != self.windows.focus {
            self.trace_window("focus");
        }
        self.motion.update(&mut self.windows.active().space, motion);
        if self.moving && motion.is_none() {
            self.trace_window("transform");
        }
        self.moving = motion.is_some();
        let focus = self.windows.focus;
        for (i, slot) in self.windows.slots.iter_mut().enumerate() {
            let Some(w) = slot else { continue };
            if i == focus {
                w.content.update(routed, hit, before);
            } else if !immersive {
                w.content.update(None, None, None);
            }
        }
        if immersive != self.windows.active().content.immersive() {
            self.trace_window("immersive");
        }
    }

    fn trace_window(&self, action: &str) {
        for (i, slot) in self.windows.slots.iter().enumerate() {
            if let Some(w) = slot {
                log::info!(
                    "Window {action} slot={i} focus={} center={:?} rotation={:?} width={} curve={} immersive={}",
                    self.windows.focus,
                    w.space.center.to_array(),
                    w.space.rotation.to_array(),
                    w.space.size[0],
                    w.space.curvature,
                    w.content.immersive()
                );
            }
        }
    }
}
