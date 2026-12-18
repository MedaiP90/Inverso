//! Copy of GPU results back to the CPU.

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
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|error| error.to_string())?;
    receiver
        .recv()
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    read(&slice.get_mapped_range());
    buffer.unmap();
    Ok(())
}
