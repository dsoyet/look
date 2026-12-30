//! Routing and decoder ownership independent of OpenXR handles.
#[cfg(not(feature = "mobile"))]
use super::spatial::Spatial;
#[cfg(not(feature = "mobile"))]
use glam::{Mat4, Quat, Vec3};
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, Ordering},
};

pub const MAX_WINDOWS: usize = 2;

#[cfg(not(feature = "mobile"))]
pub struct Window<T> {
    pub space: Spatial,
    pub content: T,
}

#[cfg(not(feature = "mobile"))]
pub struct Windows<T> {
    pub slots: [Option<Window<T>>; MAX_WINDOWS],
    pub focus: usize,
    limit: usize,
    captured: bool,
}

#[cfg(not(feature = "mobile"))]
impl<T> Windows<T> {
    pub fn new(limit: usize, anchor: Mat4, first: T) -> Self {
        Self {
            slots: [
                Some(Window {
                    space: Spatial::new(anchor, 0),
                    content: first,
                }),
                None,
            ],
            focus: 0,
            limit: limit.min(MAX_WINDOWS),
            captured: false,
        }
    }

    pub fn create(&mut self, anchor: Mat4, make: impl FnOnce(usize) -> T) -> bool {
        let Some(slot) = self.slots[..self.limit].iter().position(Option::is_none) else {
            return false;
        };
        self.slots[slot] = Some(Window {
            space: Spatial::new(anchor, slot),
            content: make(slot),
        });
        self.focus = slot;
        self.captured = false;
        true
    }

    pub fn close(&mut self) -> Option<usize> {
        let old = self.focus;
        self.focus = (0..self.limit).find(|&i| i != old && self.slots[i].is_some())?;
        self.slots[old] = None;
        self.captured = false;
        Some(old)
    }

    pub fn active(&mut self) -> &mut Window<T> {
        self.slots[self.focus].as_mut().unwrap()
    }

    /// Test the captured window alone up to and including button release.
    /// Losing the ray cancels a press, it never retargets it.
    pub fn point(&mut self, origin: Vec3, aim: Quat, down: bool) -> Option<(f32, f32)> {
        let capture = self.captured;
        self.captured = down;
        let (slot, _, hit) = self
            .slots
            .iter()
            .enumerate()
            .filter_map(|(i, w)| {
                let space = &w.as_ref()?.space;
                if !space.visible || (capture && i != self.focus) {
                    return None;
                }
                let (distance, hit) = space.hit(origin, aim)?;
                Some((i, distance, hit))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        self.focus = slot;
        Some(hit)
    }

    pub fn cancel(&mut self) {
        self.captured = false;
    }
}

/// None reserves the single decoder and audio focus for playback. Register
/// before entering Gallery, including folder covers and SMB extractor jobs.
/// Cancellation wakes a sampler waiting for submission on the XR thread.
pub struct MediaGate(Mutex<Option<Vec<Weak<AtomicBool>>>>);

impl Default for MediaGate {
    fn default() -> Self {
        Self(Mutex::new(Some(Vec::new())))
    }
}

impl MediaGate {
    pub fn register(&self, stop: &Arc<AtomicBool>) -> bool {
        let mut jobs = self.0.lock().unwrap();
        let Some(jobs) = jobs.as_mut() else {
            return false;
        };
        jobs.retain(|job| job.strong_count() != 0 && !job.ptr_eq(&Arc::downgrade(stop)));
        jobs.push(Arc::downgrade(stop));
        true
    }
    pub fn playing(&self) -> bool {
        self.0.lock().unwrap().is_none()
    }
    pub fn claim(self: &Arc<Self>) -> Option<Playback> {
        let jobs = self.0.lock().unwrap().take()?;
        #[cfg(target_os = "android")]
        if let Some(cache) = super::memory::disk() {
            cache.set_playing(true);
        }
        for stop in jobs.into_iter().filter_map(|job| job.upgrade()) {
            stop.store(true, Ordering::Release);
        }
        Some(Playback(self.clone()))
    }
}

pub struct Playback(Arc<MediaGate>);
impl Drop for Playback {
    fn drop(&mut self) {
        #[cfg(target_os = "android")]
        if let Some(cache) = super::memory::disk() {
            cache.set_playing(false);
        }
        *self.0.0.lock().unwrap() = Some(Vec::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_capture_isolation_limits_and_release() {
        let anchor = Mat4::IDENTITY;
        let mut windows = Windows::new(2, anchor, ("SMB", 2));
        assert!(windows.create(anchor, |_| ("local", 0)));
        assert!(!windows.create(anchor, |_| unreachable!()));
        let second = windows.active().space.center;
        let aim = Quat::from_rotation_arc(Vec3::NEG_Z, second.normalize());
        assert!(windows.point(Vec3::ZERO, aim, true).is_some());
        windows.active().content.1 = 3;
        assert!(windows.point(Vec3::ZERO, Quat::IDENTITY, false).is_none());
        assert_eq!(windows.focus, 1);
        assert!(windows.point(Vec3::ZERO, Quat::IDENTITY, false).is_some());
        assert_eq!(windows.active().content, ("SMB", 2));
        windows.active().space.center = second * 0.8;
        windows.active().space.rotation = windows.slots[1].as_ref().unwrap().space.rotation;
        assert!(windows.point(Vec3::ZERO, aim, true).is_some());
        assert_eq!(windows.focus, 0);
        windows.cancel();
        assert_eq!(windows.close(), Some(0));
        assert_eq!(windows.active().content, ("local", 3));
        assert_eq!(windows.active().space.center, second);
        assert_eq!(windows.close(), None);
        assert!(!Windows::new(1, anchor, ()).create(anchor, |_| unreachable!()));
    }

    #[test]
    fn playback_preempts_both_samplers_and_releases_on_drop() {
        let gate = Arc::new(MediaGate::default());
        let jobs = [
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        ];
        for stop in &jobs {
            assert!(gate.register(stop));
        }
        let lease = gate.claim().unwrap();
        assert!(gate.playing());
        assert!(jobs.iter().all(|stop| stop.load(Ordering::Acquire)));
        assert!(gate.claim().is_none());
        assert!(!gate.register(&Arc::default()));
        drop(lease);
        assert!(gate.register(&Arc::default()));
        assert!(gate.claim().is_some());
    }
}
