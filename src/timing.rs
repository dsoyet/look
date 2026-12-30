//! Benchmark-only timestamp pairs. Resolve once after playback has released
//! the shared surface. The readback contains timing data only.
use wgpu::*;

const COUNT: u32 = 4096;

pub struct Timing {
    query: Option<QuerySet>,
    used: u32,
}
impl Timing {
    pub fn new(device: &Device) -> Self {
        let query = device
            .features()
            .contains(Features::TIMESTAMP_QUERY_INSIDE_ENCODERS)
            .then(|| {
                device.create_query_set(&QuerySetDescriptor {
                    label: None,
                    ty: QueryType::Timestamp,
                    count: COUNT,
                })
            });
        Self { query, used: 0 }
    }
    pub fn mark(&mut self, enc: &mut CommandEncoder) {
        if let Some(q) = &self.query
            && self.used < COUNT
        {
            enc.write_timestamp(q, self.used);
            self.used += 1;
        }
    }
    pub fn report(&self, device: &Device, queue: &Queue) {
        let Some(q) = &self.query else { return };
        if self.used == 0 {
            return;
        }
        let size = self.used as u64 * 8;
        let buffer = |usage| {
            device.create_buffer(&BufferDescriptor {
                label: None,
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let resolve = buffer(BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC);
        let staging = buffer(BufferUsages::COPY_DST | BufferUsages::MAP_READ);
        let mut enc = device.create_command_encoder(&Default::default());
        enc.resolve_query_set(q, 0..self.used, &resolve, 0);
        enc.copy_buffer_to_buffer(&resolve, 0, &staging, 0, size);
        queue.submit([enc.finish()]);
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        if device.poll(PollType::wait_indefinitely()).is_err()
            || !matches!(rx.try_recv(), Ok(Ok(())))
        {
            return;
        }
        let Ok(data) = slice.get_mapped_range() else {
            return;
        };
        let ticks: &[u64] = bytemuck::cast_slice(&data);
        let mut values: Vec<_> = ticks
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| p[1].saturating_sub(p[0]))
            .collect();
        values.sort_unstable();
        let pct = |n: usize| {
            values[(values.len() - 1) * n / 100] as f64 * queue.get_timestamp_period() as f64
                / 1000.
        };
        trace!(
            "gpu_draw n={} p50_us={:.2} p95_us={:.2} p99_us={:.2}",
            values.len(),
            pct(50),
            pct(95),
            pct(99)
        );
    }
}
