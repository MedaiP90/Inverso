//! Copy of GPU results back to the CPU.

/// Waits for the GPU and reads `buffer`, a mappable buffer, as `f32` values.
pub(crate) fn read_back(device: &wgpu::Device, buffer: &wgpu::Buffer) -> Result<Vec<f32>, String> {
    let slice = buffer.slice(..);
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
    let values = bytemuck::pod_collect_to_vec(&slice.get_mapped_range());
    buffer.unmap();
    Ok(values)
}
