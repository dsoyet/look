//! Android worker recovery. GPU and disk hits take precedence over a prior
//! negative result. Do not retain source paths in the retry metadata.
use super::*;
use gallery::{
    android::{DecoderError, DecoderErrorKind as Kind, thumbnail::Sampler},
    disk::retry::Retry,
};

struct Fault {
    slot: usize,
    reason: Kind,
    after: Option<Instant>,
}

#[derive(Default)]
pub(super) struct Faults {
    pub skip: u16,
    pub blocked: Option<Kind>,
    slots: Vec<Fault>,
}

fn delay(kind: Kind) -> Duration {
    Duration::from_secs(match kind {
        Kind::Cancelled => 0,
        Kind::Busy | Kind::Resources | Kind::Read => 2,
        Kind::ThumbnailTimeout | Kind::Ahb | Kind::Vulkan | Kind::Decode => 10,
        Kind::Seek | Kind::EndOfStream => 120,
        Kind::Init | Kind::Unsupported => 600,
    })
}

fn saved_kind(cause: u8) -> Option<Kind> {
    [
        Kind::Busy,
        Kind::Resources,
        Kind::Read,
        Kind::ThumbnailTimeout,
        Kind::Ahb,
        Kind::Vulkan,
        Kind::Decode,
        Kind::Seek,
        Kind::EndOfStream,
        Kind::Init,
        Kind::Unsupported,
    ]
    .into_iter()
    .find(|&kind| kind as u8 == cause)
}

fn blocks_open(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Unsupported | Kind::Init | Kind::Busy | Kind::Resources | Kind::Read
    )
}

impl Faults {
    fn find(&self, slot: usize) -> Option<&Fault> {
        self.slots.iter().find(|f| f.slot == slot)
    }

    fn record(&mut self, _index: usize, slot: usize, reason: Kind, retry: Retry, deferred: bool) {
        #[cfg(any(feature = "scroll-test", feature = "startup-test"))]
        log::info!(
            "M31 slot index={_index} sample={slot} reason={reason:?} attempts={} delay_ms={} deferred={deferred}",
            retry.attempts,
            retry.delay.as_millis()
        );
        // One later attempt per live slot. The decoder already bounded its
        // own candidates. An expired disk record permits another session.
        let later = (deferred || retry.attempts == 1) && reason != Kind::Unsupported;
        self.slots.push(Fault {
            slot,
            reason,
            after: later.then(|| Instant::now() + retry.delay),
        });
    }
}

impl Cached {
    pub(super) fn note(&mut self, slot: usize, batch: &Faults) {
        if batch.skip & (1 << slot) != 0 {
            return;
        }
        let old = self.retry.as_deref_mut();
        let mut repeated = false;
        if let Some(old) = old {
            repeated = old.find(slot).is_some();
            old.slots.retain(|f| f.slot != slot);
            if slot == 0 && self.video {
                old.slots.retain(|f| !blocks_open(f.reason));
            }
        }
        if let Some(f) = batch.find(slot) {
            self.retry
                .get_or_insert_with(Default::default)
                .slots
                .push(Fault {
                    slot,
                    reason: f.reason,
                    after: if repeated { None } else { f.after },
                });
        }
    }

    pub(super) fn reason(&self, slot: usize) -> Option<Kind> {
        Some(self.retry.as_deref()?.find(slot)?.reason)
    }
}

impl Grid {
    #[cfg(any(feature = "scroll-test", feature = "startup-test"))]
    pub(super) fn report_slots(&self, range: std::ops::Range<usize>) {
        let (mut ready, mut videos, mut valid, mut failed) = (0, 0, 0, 0);
        let visible = range.len();
        for i in range {
            if self
                .shown
                .get(&i)
                .and_then(|&slot| self.folder.cache.get(&(i, slot)))
                .is_some_and(|c| !c.failed)
            {
                ready += 1;
            }
            let entry = &self.folder.files[i];
            if entry.dir || !video(&entry.path) {
                continue;
            }
            videos += 1;
            let base = self.folder.cache.get(&(i, 0));
            for slot in 0..self.options.frames {
                if self
                    .folder
                    .cache
                    .get(&(i, slot))
                    .is_some_and(|c| c.video && !c.failed)
                {
                    valid += 1;
                } else if base.and_then(|c| c.reason(slot)).is_some() {
                    failed += 1;
                }
            }
        }
        log::info!(
            "M31 grid visible={visible} ready={ready} videos={videos} valid={valid} failed={failed} target={} slot={}",
            videos * self.options.frames,
            self.proxy.slot
        );
    }

    pub(super) fn work(
        &self,
        i: usize,
        range: std::ops::Range<usize>,
        repair: bool,
    ) -> Option<Faults> {
        if self.proxy.sampler.strong_count() == 0 && video(&self.folder.files[i].path) {
            return None;
        }
        let size = self.size(i);
        let base = self.folder.cache.get(&(i, 0)).filter(|c| c.covers(size));
        if range.start != 0 && !base.is_some_and(|c| c.video || c.reason(0).is_some()) {
            return None;
        }
        let faults = base.and_then(|c| c.retry.as_deref());
        if repair && faults.is_none() {
            return None;
        }
        let blocked = base
            .and_then(|c| c.reason(0))
            .filter(|&reason| blocks_open(reason));
        let now = Instant::now();
        let mut skip = 0;
        let mut any = false;
        for slot in range {
            let failed = faults.and_then(|state| state.find(slot));
            let ready =
                self.folder.cache.get(&(i, slot)).is_some_and(|c| {
                    c.covers(size) && (!c.failed || (slot == 0 && failed.is_none()))
                });
            let eligible = match failed {
                None => !repair,
                Some(f) => repair && f.after.is_some_and(|t| t <= now),
            };
            if ready || !eligible {
                skip |= 1 << slot;
            } else {
                any = true;
            }
        }
        any.then_some(Faults {
            skip,
            blocked,
            ..Default::default()
        })
    }
}

impl Batch {
    pub(super) fn failed_slot(&mut self, slot: usize, reason: Kind) {
        if self.job.stopped() {
            return;
        }
        if reason == Kind::Cancelled {
            self.failure.record(
                self.key.0,
                slot,
                reason,
                Retry {
                    cause: reason as u8,
                    attempts: 1,
                    delay: Duration::from_secs(2),
                },
                false,
            );
            return;
        }
        let first = Retry {
            cause: reason as u8,
            attempts: 1,
            delay: delay(reason),
        };
        let retry = self
            .disk_keys
            .get(slot - self.key.1)
            .zip(memory::disk())
            .and_then(|(key, cache)| cache.record_failure(key, first.cause, first.delay).ok())
            .unwrap_or(first);
        self.failure.record(self.key.0, slot, reason, retry, false);
    }

    pub(super) fn video(&mut self, path: &Path, frames: usize, sampler: &Sampler) {
        let (i, first) = self.key;
        self.items.resize_with(self.end - first, || Data::Miss);
        let mut mask = self.failure.skip;
        let mut expired = 0u16;
        for slot in first..self.end {
            if self.job.stopped() {
                return;
            }
            let offset = slot - first;
            let bit = 1 << slot;
            if mask & bit != 0 || matches!(self.items[offset], Data::Shared(..)) {
                mask |= bit;
                continue;
            }
            if let Some((key, cache)) = self.disk_keys.get(offset).zip(memory::disk()) {
                if let Some(sample) = cache.load(key).filter(|s| s.video) {
                    if self.job.stopped() {
                        return;
                    }
                    match restore(sampler, &sample, i, slot) {
                        Ok(p) => self.items[offset] = Data::Restored(p, true),
                        Err(_) => self.failed_slot(slot, Kind::Vulkan),
                    }
                    mask |= bit;
                    continue;
                }
                if let Some(retry) = cache.retry(key)
                    && let Some(kind) = saved_kind(retry.cause)
                {
                    if !retry.delay.is_zero() {
                        self.failure.record(i, slot, kind, retry, true);
                        mask |= bit;
                        continue;
                    }
                    expired |= bit;
                }
            }
            if slot != 0
                && let Some(reason) = self.failure.blocked
            {
                // A failed decoder open affects the file. Still restore any
                // older valid samples, without opening it nine more times.
                self.failure.slots.push(Fault {
                    slot,
                    reason,
                    after: None,
                });
                mask |= bit;
            }
        }
        if first != 0
            && self
                .items
                .iter()
                .any(|d| matches!(d, Data::Shared(..) | Data::Restored(..)))
        {
            // Publish hits now. The next pump can issue only the gaps
            // after all ordinary visible covers have had their turn.
            return;
        }
        for range in progress::missing(first..self.end, mask) {
            if self.job.stopped() {
                return;
            }
            let j = &self.job;
            #[cfg(any(feature = "scroll-test", feature = "startup-test"))]
            log::info!(
                "M27 sample index={i} first={} width={} end={}",
                range.start,
                self.size[0],
                range.end
            );
            let decoded = jni::JavaVM::singleton()
                .map_err(anyhow::Error::from)
                .and_then(|vm| {
                    vm.attach_current_thread(|_| {
                        if let Some(relative) = source::relative(path) {
                            let media = source::media(relative, &j.stop, Arc::default())?;
                            sampler.sample_stream_range_partial(
                                media,
                                range.clone(),
                                frames,
                                self.size,
                                &j.stop,
                            )
                        } else {
                            sampler.sample_range_partial(
                                path,
                                range.clone(),
                                frames,
                                self.size,
                                &j.stop,
                            )
                        }
                    })
                });
            let mut slots = match decoded {
                Ok(slots) => slots.into_iter(),
                Err(e) => {
                    let reason = e.downcast_ref::<DecoderError>().map(|d| d.kind).unwrap_or(
                        if e.is::<std::io::Error>() {
                            Kind::Read
                        } else {
                            Kind::Init
                        },
                    );
                    for slot in range {
                        self.failed_slot(slot, reason);
                    }
                    continue;
                }
            };
            for slot in range {
                match slots.next().unwrap_or(Err(Kind::Decode)) {
                    Ok(pic) => {
                        if expired & (1 << slot) != 0
                            && let Some((key, cache)) =
                                self.disk_keys.get(slot - first).zip(memory::disk())
                        {
                            cache.recovered(key);
                        }
                        self.items[slot - first] = Data::Video(pic);
                    }
                    Err(reason) => self.failed_slot(slot, reason),
                }
            }
        }
        if first == 0 && matches!(self.items.front(), Some(Data::Miss)) {
            self.items.clear();
            #[cfg(feature = "mobile")]
            if let Some(fault) = self.failure.find(0) {
                let [w, h] = self.size;
                let scene = mobile::video_error(path, View::new(w, h), fault.reason.label());
                self.items.push_back(Data::Content(
                    Output::Scene(super::Kind::Document, scene),
                    true,
                ));
            }
        }
    }
}
