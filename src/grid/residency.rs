//! Track each physical tile once, including tiles shared between windows.
use super::*;
use gallery::schedule::budget::Budget;
#[cfg(windows)]
use gallery::schedule::budget::Monitor;
#[cfg(target_os = "android")]
use memory::Monitor;
use std::sync::{OnceLock, atomic::AtomicU64};

pub(super) const INITIAL: u64 = if cfg!(all(target_os = "android", not(feature = "mobile"))) {
    512 << 20
} else {
    2048 << 20
};

pub(super) struct Resident {
    pub(super) folder: OnceLock<folder::State>,
    tile: Option<Tile>,
    ledger: Arc<Ledger>,
}
impl std::ops::Deref for Resident {
    type Target = Tile;
    fn deref(&self) -> &Tile {
        self.tile.as_ref().unwrap()
    }
}
impl Drop for Resident {
    fn drop(&mut self) {
        let t = self.tile.take().unwrap();
        let l = &self.ledger;
        l.resident.fetch_sub(t.bytes, Ordering::Relaxed);
        l.count.fetch_sub(1, Ordering::Relaxed);
        l.retiring.fetch_add(t.bytes, Ordering::Relaxed);
        // No driver teardown on the input/render path. wgpu retains submitted
        // resources and the worker only drops our views after queue completion.
        l.release.lock().unwrap().push(t);
    }
}
pub(super) struct Ledger {
    pub(super) catalog: folder::Catalog,
    resident: AtomicU64,
    count: AtomicU64,
    retiring: Arc<AtomicU64>,
    release: Mutex<Vec<Tile>>,
    monitor: OnceLock<Monitor>,
    state: Mutex<State>,
}
struct State {
    policy: Budget,
    sample: Option<Instant>,
    limit: u64,
    growth: u64,
    evictions: u64,
}
impl Default for Ledger {
    fn default() -> Self {
        Self {
            catalog: Default::default(),
            resident: AtomicU64::default(),
            count: AtomicU64::default(),
            retiring: Arc::default(),
            release: Mutex::default(),
            monitor: OnceLock::new(),
            state: Mutex::new(State {
                policy: Budget::new(INITIAL),
                sample: None,
                limit: INITIAL,
                growth: 0,
                evictions: 0,
            }),
        }
    }
}
impl Ledger {
    #[cfg(target_os = "android")]
    pub fn shutdown(&self) {
        if let Some(worker) = self.monitor.get() {
            worker.shutdown();
        }
        // No new transfers after the last screen stops submitting. Mapping
        // and unpadding can finish after the GPU itself has become idle.
        let start = Instant::now();
        while gallery::thumbnails::staging_bytes() > 0 {
            if start.elapsed() >= Duration::from_secs(4) {
                log::warn!("Thumbnail staging still draining at shutdown");
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn hold(self: &Arc<Self>, tile: Tile) -> Arc<Resident> {
        self.resident.fetch_add(tile.bytes, Ordering::Relaxed);
        self.count.fetch_add(1, Ordering::Relaxed);
        Arc::new(Resident {
            folder: OnceLock::new(),
            tile: Some(tile),
            ledger: self.clone(),
        })
    }
    pub fn bytes(&self) -> u64 {
        self.resident.load(Ordering::Relaxed)
    }
    pub fn evict(&self) {
        self.state.lock().unwrap().evictions += 1;
    }
    pub fn flush(&self, queue: &wgpu::Queue) {
        let tiles = std::mem::take(&mut *self.release.lock().unwrap());
        if !tiles.is_empty() {
            gallery::thumbnails::retire(queue, tiles, self.retiring.clone());
        }
    }
    pub fn target(&self, gpu: &gpu::Gpu, proxy: &Notifier) -> u64 {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap();
        let resident = self.bytes();
        if state
            .sample
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(500))
            && resident < state.limit
        {
            return state.limit;
        }
        let monitor = self.monitor.get_or_init(|| Monitor::new(&gpu.device));
        let retiring = self.retiring.load(Ordering::Relaxed);
        let staging = gallery::thumbnails::staging_bytes();
        #[cfg(windows)]
        let pressure = {
            let _ = proxy;
            let info = monitor.latest();
            trace!(
                "dxgi local={:?} nonlocal={:?} available={}",
                info.local, info.nonlocal, info.available
            );
            info.pressure(resident, staging, retiring, 768 << 20)
        };
        #[cfg(target_os = "android")]
        let (pressure, decoder) = {
            let Some(sampler) = proxy.sampler.upgrade() else {
                return state.limit;
            };
            let mut p = monitor.latest();
            if p.available == 0 {
                return state.limit;
            }
            let decoder = sampler.decoder_bytes();
            p.resident = resident;
            p.inflight = sampler.inflight_bytes() + staging;
            p.retiring = retiring;
            // System and Vulkan free space already exclude committed allocations.
            // Leave headroom for decoder reference images and composition changes.
            let composition = if cfg!(feature = "mobile") {
                256 << 20
            } else {
                512 << 20
            };
            p.reserve = composition + (768_u64 << 20).saturating_sub(decoder.min(256 << 20));
            (p, decoder)
        };
        let report = state
            .sample
            .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(500));
        if report {
            state.sample = Some(now);
        }
        let total = state.policy.update(now, pressure);
        let limit = total.saturating_sub(pressure.inflight + retiring);
        if limit > state.limit && state.policy.reason() == "grow" {
            state.growth += 1;
        }
        state.limit = limit;
        #[cfg(feature = "bench")]
        trace!(
            "cache resident={resident} retiring={retiring} staging={staging} target={total} reason={} evictions={}",
            state.policy.reason(),
            state.evictions
        );
        #[cfg(any(feature = "scroll-test", feature = "startup-test"))]
        if report {
            let (gb, gu) = pressure.gpu.unwrap_or_default();
            log::info!(
                "M30 memory count={} resident={resident} inflight={} retiring={retiring} budget={total} decoder={decoder} available={} gpu_budget={gb} gpu_usage={gu} evictions={} growth={} reason={}",
                self.count.load(Ordering::Relaxed),
                pressure.inflight,
                pressure.available,
                state.evictions,
                state.growth,
                state.policy.reason()
            );
            memory::report();
        }
        #[cfg(all(
            target_os = "android",
            not(any(feature = "scroll-test", feature = "startup-test"))
        ))]
        let _ = decoder;
        limit
    }
}
