//! Time of the parts of one GPU frame, for the debug log.

use std::fmt;
use std::time::Instant;

use wgpu::{
    Buffer, BufferUsages, CommandEncoder, ComputePassTimestampWrites, Device, Features, QuerySet,
    QuerySetDescriptor, QueryType, Queue,
};

use crate::readback::read_back_bytes;

/// The most compute passes in one frame.
const MAX_PASSES: usize = 3;

/// Two timestamps (begin and end) for each pass.
const QUERIES: u32 = 2 * MAX_PASSES as u32;

/// Bytes of one timestamp.
const TIMESTAMP_BYTES: u64 = size_of::<u64>() as u64;

/// Wall-clock time of the named parts of one frame, in the order they ran.
pub(crate) struct Laps {
    last: Instant,
    laps: Vec<(&'static str, f64)>,
}

impl Laps {
    pub(crate) fn start() -> Self {
        Self {
            last: Instant::now(),
            laps: Vec::new(),
        }
    }

    /// Ends the part `name`, which started at the end of the previous part.
    pub(crate) fn lap(&mut self, name: &'static str) {
        let now = Instant::now();
        self.add(name, (now - self.last).as_secs_f64() * 1000.0);
        self.last = now;
    }

    /// Adds a part that was measured elsewhere, such as a GPU pass.
    pub(crate) fn add(&mut self, name: &'static str, milliseconds: f64) {
        self.laps.push((name, milliseconds));
    }
}

impl fmt::Display for Laps {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, (name, milliseconds)) in self.laps.iter().enumerate() {
            let separator = if index == 0 { "" } else { ", " };
            write!(formatter, "{separator}{name} {milliseconds:.1} ms")?;
        }
        Ok(())
    }
}

/// GPU time of each compute pass, from timestamp queries. It exists only on
/// a device with `TIMESTAMP_QUERY`.
#[derive(Debug)]
pub(crate) struct PassTimer {
    queries: QuerySet,
    resolved: Buffer,
    readback: Buffer,
    /// Nanoseconds of one timestamp tick.
    period: f64,
}

impl PassTimer {
    pub(crate) fn new(device: &Device, queue: &Queue) -> Option<Self> {
        if !device.features().contains(Features::TIMESTAMP_QUERY) {
            return None;
        }
        let size = u64::from(QUERIES) * TIMESTAMP_BYTES;
        let buffer = |label, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        Some(Self {
            queries: device.create_query_set(&QuerySetDescriptor {
                label: Some("pass timestamps"),
                ty: QueryType::Timestamp,
                count: QUERIES,
            }),
            resolved: buffer(
                "resolved timestamps",
                BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC,
            ),
            readback: buffer(
                "timestamp readback",
                BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            ),
            period: f64::from(queue.get_timestamp_period()),
        })
    }

    /// The timestamp writes of the pass with index `pass` among the passes
    /// that run in this frame.
    pub(crate) fn writes(&self, pass: usize) -> ComputePassTimestampWrites<'_> {
        // At most three passes, so the index fits in a `u32`.
        let begin = 2 * pass as u32;
        ComputePassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: Some(begin),
            end_of_pass_write_index: Some(begin + 1),
        }
    }

    /// Records the copy of the timestamps of the first `passes` passes to
    /// the read-back buffer. Only written queries can be resolved: Vulkan
    /// waits for ever on a query that no pass wrote.
    pub(crate) fn resolve(&self, encoder: &mut CommandEncoder, passes: usize) {
        if passes == 0 {
            return;
        }
        let queries = 2 * passes.min(MAX_PASSES) as u32;
        encoder.resolve_query_set(&self.queries, 0..queries, &self.resolved, 0);
        let size = u64::from(queries) * TIMESTAMP_BYTES;
        encoder.copy_buffer_to_buffer(&self.resolved, 0, &self.readback, 0, size);
    }

    /// Reads the time in milliseconds of the first `passes` passes, after
    /// the GPU work.
    pub(crate) fn read(&self, device: &Device, passes: usize) -> Result<Vec<f64>, String> {
        if passes == 0 {
            return Ok(Vec::new());
        }
        let size = 2 * passes.min(MAX_PASSES) as u64 * TIMESTAMP_BYTES;
        let mut ticks = Vec::new();
        read_back_bytes(device, &self.readback, size, |bytes| {
            ticks = bytemuck::pod_collect_to_vec::<u8, u64>(bytes);
        })?;
        Ok(ticks
            .as_chunks::<2>()
            .0
            .iter()
            .map(|[begin, end]| end.saturating_sub(*begin) as f64 * self.period / 1_000_000.0)
            .collect())
    }
}
