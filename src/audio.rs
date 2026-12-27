use super::*;
use std::ffi::{CString, c_char, c_void};
use std::sync::atomic::AtomicI32;
#[derive(Default)]
pub struct Control {
    pause: AtomicBool,
    steps: AtomicI32,
}
impl Control {
    pub fn toggle(&self) {
        self.pause.fetch_xor(true, Ordering::Relaxed);
    }
    pub fn seek(&self, dir: i32) {
        self.steps.fetch_add(dir * 10, Ordering::Relaxed);
    }
}
unsafe extern "C" {
    fn audio_open(path: *const c_char, cover: *mut *const u8, len: *mut i32) -> *mut c_void;
    fn audio_close(a: *mut c_void);
    fn audio_pause(a: *mut c_void, pause: bool);
    fn audio_seek(a: *mut c_void, seconds: i32);
    fn audio_step(a: *mut c_void, levels: *mut f32) -> i32;
}
struct Stream(*mut c_void);
impl Drop for Stream {
    fn drop(&mut self) {
        unsafe { audio_close(self.0) }
    }
}
pub fn play(path: &Path, j: &Job, rx: std::sync::mpsc::Receiver<()>) -> Result<()> {
    let name = CString::new(format!("file:{}", path.display()))?;
    let mut ptr = std::ptr::null();
    let mut len = 0;
    let a = unsafe { audio_open(name.as_ptr(), &mut ptr, &mut len) };
    ensure!(!a.is_null(), "Cannot open audio");
    trace!("audio_open id={}", j.id);
    let _guard = Stream(a);
    let cover = if ptr.is_null() {
        None
    } else {
        picture::decode(unsafe { std::slice::from_raw_parts(ptr, len as usize) }, "").ok()
    };
    let mut first = true;
    let mut paused = false;
    let mut ended = false;
    let mut old = None;
    let mut last = Instant::now();
    let mut levels = [0.; 96];
    while !j.stopped() {
        let seek = j.audio.steps.swap(0, Ordering::Relaxed);
        if seek != 0 {
            trace!("audio_seek seconds={seek}");
            unsafe { audio_seek(a, seek) };
            first = true;
            ended = false
        }
        if ended && j.audio.pause.swap(false, Ordering::Relaxed) {
            unsafe { audio_seek(a, -i32::MAX) };
            ended = false;
            first = true;
        }
        let pause = j.audio.pause.load(Ordering::Relaxed);
        if paused != pause || seek != 0 {
            unsafe { audio_pause(a, pause) };
            trace!("audio_pause paused={pause}");
            paused = pause
        }
        let v = *j.view.lock().unwrap();
        let key = (v.w, v.h, v.z, v.x, v.y);
        if old != Some(key)
            || (!ended && !paused && cover.is_none() && last.elapsed().as_millis() > 40)
        {
            let mut s = Scene::default();
            if let Some(pic) = &cover {
                s = picture::single(v, pic.clone())
            } else {
                let dx = v.w * 0.8 / 96.;
                for (i, u) in levels.iter().enumerate() {
                    let h = 2. + v.h * 0.6 * u;
                    s.fill(
                        [v.w * 0.1 + dx * i as f32, (v.h - h) / 2., dx * 0.7, h],
                        BLUE,
                    )
                }
                levels.fill(0.);
            }
            j.show(Kind::Audio, s);
            old = Some(key);
            last = Instant::now()
        }
        if paused || ended {
            if rx.recv().is_err() {
                break;
            }
            continue;
        }
        match unsafe { audio_step(a, levels.as_mut_ptr()) } {
            -1 => {
                trace!("audio_end id={}", j.id);
                ended = true
            }
            -2 => anyhow::bail!("Audio output failed"),
            0 => std::thread::sleep(Duration::from_millis(4)),
            _ if first => {
                trace!("audio_write id={}", j.id);
                first = false
            }
            _ => {}
        }
    }
    drop(_guard);
    trace!("audio_stop id={}", j.id);
    Ok(())
}
