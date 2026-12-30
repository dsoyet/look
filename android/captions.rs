//! Read-only sidecars use the same authenticated share and cancellation as video.
use super::*;
use gallery::{
    captions::Overlay,
    subtitles::{Source, Subtitles},
};
use std::io;

struct Share;

impl Source for Share {
    fn list(&self, dir: &Path, cancel: &AtomicBool) -> io::Result<Vec<String>> {
        let entries = smb::list(dir, cancel).map_err(io::Error::other)?;
        Ok(entries
            .into_iter()
            .filter(|e| !e.dir)
            .map(|e| e.name)
            .collect())
    }

    fn read(&self, path: &Path, limit: usize, cancel: &AtomicBool) -> io::Result<Vec<u8>> {
        let file = smb::open(path, cancel).map_err(io::Error::other)?;
        if file.len() > limit as u64 {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let mut bytes = vec![0; file.len() as usize];
        let mut offset = 0;
        while offset < bytes.len() {
            let n = file
                .read_at(offset as u64, &mut bytes[offset..], cancel)
                .map_err(io::Error::other)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            offset += n;
        }
        Ok(bytes)
    }
}

// Operator-only layer check on headsets with no usable sidecars.
// The input never touches shared storage and is absent from release APKs.
#[cfg(feature = "caption-test")]
struct Probe;

#[cfg(feature = "caption-test")]
impl Source for Probe {
    fn list(&self, _: &Path, _: &AtomicBool) -> io::Result<Vec<String>> {
        Ok(vec!["probe.chinese.srt".into()])
    }
    fn read(&self, _: &Path, _: usize, _: &AtomicBool) -> io::Result<Vec<u8>> {
        let mut cues = String::new();
        for minute in 0..240 {
            let (h, m) = (minute / 60, minute % 60);
            let next = minute + 1;
            cues.push_str(&format!("{next}\n{h:02}:{m:02}:00,000 --> {:02}:{:02}:00,000\n简体中文 繁體中文\nTest {minute}\n\n",next/60,next%60));
        }
        Ok(cues.into_bytes())
    }
}

pub fn open(path: &Path) -> Overlay {
    #[cfg(feature = "caption-test")]
    if source::relative(path).is_none() {
        log::info!("Caption source=probe");
        return Overlay::new(Subtitles::open(Path::new("probe.mp4"), Probe));
    }
    Overlay::new(match source::relative(path) {
        Some(relative) => Subtitles::open(relative, Share),
        None => Subtitles::local(path),
    })
}

#[cfg(not(feature = "mobile"))]
impl Browser {
    pub fn subtitles(&mut self, frame: &mut xr_runtime::Frame, space: &spatial::Spatial) {
        use glam::{Quat, Vec3};
        use xr_runtime::{Quad, openxr as xr};
        let Some((video, _)) = self.viewer.host.video.get_mut() else {
            return;
        };
        let Some(pts) = video.presented_us() else {
            return;
        };
        let Some(captions) = self.viewer.host.captions.get_mut() else {
            return;
        };
        let gpu = frame.gpu;
        let target = gpu.quad.unwrap();
        let Some(dirty) = captions.prepare(
            gpu.device,
            gpu.queue,
            target.extent,
            target.format,
            pts,
            video.generation(),
        ) else {
            return;
        };
        // Use the cyclopean view at a fixed distance for immersive playback.
        // For a cylinder, use its centre tangent and keep glyphs undistorted.
        let (q, p, [width, height]) = if self.controls.stereo {
            let rotations = frame.views.map(|v| {
                let q = v.pose.orientation;
                Quat::from_xyzw(q.x, q.y, q.z, q.w)
            });
            let q = rotations[0].slerp(rotations[1], 0.5);
            let [a, b] = frame.views.map(|v| {
                let p = v.pose.position;
                Vec3::new(p.x, p.y, p.z)
            });
            (
                q,
                (a + b) * 0.5 + q * Vec3::new(0., -0.08, -1.8),
                [2.0, 1.5],
            )
        } else {
            (space.rotation, space.center, space.size)
        };
        let quad = Quad {
            pose: xr::Posef {
                orientation: xr::Quaternionf {
                    x: q.x,
                    y: q.y,
                    z: q.z,
                    w: q.w,
                },
                position: xr::Vector3f {
                    x: p.x,
                    y: p.y,
                    z: p.z,
                },
            },
            size: xr::Extent2Df { width, height },
            over_projection: true,
        };
        let result = frame.foreground(sessions::MAX_WINDOWS, quad, dirty, |encoder, view| {
            captions.draw(encoder, view, true);
        });
        if dirty {
            match result {
                Ok(()) => log::info!("Caption pts_us={pts} stereo={}", self.controls.stereo),
                Err(e) => log::warn!("Caption layer unavailable: {e:#}"),
            }
        }
    }
}
