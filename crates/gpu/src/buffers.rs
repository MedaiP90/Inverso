//! GPU buffers that stay from frame to frame.

use wgpu::{Buffer, BufferUsages, Device, Queue};

/// A GPU buffer that stays from frame to frame. It is replaced with a larger
/// buffer only when a frame needs more space, so most frames allocate and
/// clear no GPU memory.
#[derive(Debug)]
pub(crate) struct ReusedBuffer {
    label: &'static str,
    usage: BufferUsages,
    buffer: Option<Buffer>,
}

impl ReusedBuffer {
    pub(crate) const fn new(label: &'static str, usage: BufferUsages) -> Self {
        Self {
            label,
            usage,
            buffer: None,
        }
    }

    /// Gives a buffer of at least `size` bytes.
    pub(crate) fn reserve(&mut self, device: &Device, size: u64) -> &Buffer {
        if must_grow(self.buffer.as_ref().map(Buffer::size), size) {
            // Free the old buffer before the larger one takes memory.
            self.buffer = None;
        }
        self.buffer.get_or_insert_with(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(self.label),
                size,
                usage: self.usage,
                mapped_at_creation: false,
            })
        })
    }

    /// Writes `data` to the start of the buffer, which grows if necessary.
    /// The copy runs on the GPU before the next submitted commands.
    pub(crate) fn write(&mut self, device: &Device, queue: &Queue, data: &[u8]) -> &Buffer {
        let buffer = self.reserve(device, data.len() as u64);
        queue.write_buffer(buffer, 0, data);
        buffer
    }
}

/// Returns `true` if a buffer of `capacity` bytes (`None`: no buffer yet)
/// cannot hold `size` bytes.
fn must_grow(capacity: Option<u64>, size: u64) -> bool {
    capacity.is_none_or(|capacity| capacity < size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_buffer_grows_only_when_a_frame_needs_more_space() {
        assert!(must_grow(None, 16), "the first frame makes the buffer");
        assert!(
            must_grow(Some(16), 32),
            "a larger frame needs a larger buffer"
        );
        assert!(!must_grow(Some(32), 32), "the same size fits");
        assert!(
            !must_grow(Some(32), 16),
            "a smaller frame uses the larger buffer"
        );
    }
}
