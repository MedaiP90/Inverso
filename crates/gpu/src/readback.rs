//! Copy of GPU results back to the CPU.

use std::panic::{AssertUnwindSafe, catch_unwind};

/// Waits until the GPU completes the submitted work.
pub(crate) fn wait_for_gpu(device: &wgpu::Device) -> Result<(), String> {
    // wgpu panics here if the device is lost, and gives no other sign. It holds
    // no lock at that point, so it is safe to continue after the panic.
    catch_unwind(AssertUnwindSafe(|| {
        device.poll(wgpu::PollType::wait_indefinitely())
    }))
    .map_err(|_| "the GPU device is lost".to_owned())?
    .map_err(|error| error.to_string())?;
    Ok(())
}

/// Waits for the GPU and reads the first `size` bytes of `buffer`, a
/// mappable buffer, as `f32` values.
pub(crate) fn read_back(
    device: &wgpu::Device,
    buffer: &wgpu::Buffer,
    size: u64,
) -> Result<Vec<f32>, String> {
    let mut values = Vec::new();
    read_back_bytes(device, buffer, size, |bytes| {
        values = bytemuck::pod_collect_to_vec(bytes);
    })?;
    Ok(values)
}

/// Waits for the GPU, maps the first `size` bytes of `buffer` (a mappable
/// buffer), and gives them to `read`. A reused buffer can be larger than
/// the data of the current frame.
pub(crate) fn read_back_bytes(
    device: &wgpu::Device,
    buffer: &wgpu::Buffer,
    size: u64,
    read: impl FnOnce(&[u8]),
) -> Result<(), String> {
    let slice = buffer.slice(..size);
    let (sender, receiver) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        // The receiver waits below, so a send error cannot occur.
        let _ = sender.send(result);
    });
    wait_for_gpu(device)?;
    receiver
        .recv()
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    read(&slice.get_mapped_range());
    buffer.unmap();
    Ok(())
}
