//! A small compute job that proves that a new device gives correct results.

use wgpu::util::DeviceExt;

use crate::context::{GpuContext, GpuError};

/// Values in the test buffer: one workgroup of the test shader.
const VALUES: u32 = 64;

impl GpuContext {
    /// Runs `2 * x + 1` on a small buffer and compares the result.
    pub(crate) async fn self_test(&self) -> Result<(), GpuError> {
        let input: Vec<f32> = (0..VALUES).map(|value| value as f32).collect();
        let bytes: Vec<u8> = input.iter().flat_map(|value| value.to_le_bytes()).collect();
        let size = bytes.len() as u64;
        let device = self.device();

        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let storage = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("self-test values"),
            contents: &bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("self-test readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("self-test"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/self_test.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("self-test"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("self-test"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: storage.as_entire_binding(),
            }],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&storage, 0, &readback, 0, size);
        self.queue().submit([encoder.finish()]);
        if let Some(error) = device.pop_error_scope().await {
            return Err(GpuError::SelfTest(error.to_string()));
        }

        let output = read_back(device, &readback)?;
        let correct = output
            .iter()
            .zip(&input)
            .all(|(result, value)| *result == value * 2.0 + 1.0);
        if correct && output.len() == input.len() {
            Ok(())
        } else {
            Err(GpuError::SelfTest("wrong results".to_owned()))
        }
    }
}

/// Waits for the GPU and reads `buffer` as `f32` values.
fn read_back(device: &wgpu::Device, buffer: &wgpu::Buffer) -> Result<Vec<f32>, GpuError> {
    let slice = buffer.slice(..);
    let (sender, receiver) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        // The receiver waits below, so a send error cannot occur.
        let _ = sender.send(result);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|error| GpuError::SelfTest(error.to_string()))?;
    receiver
        .recv()
        .map_err(|error| GpuError::SelfTest(error.to_string()))?
        .map_err(|error| GpuError::SelfTest(error.to_string()))?;
    let values = slice
        .get_mapped_range()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| f32::from_le_bytes(*bytes))
        .collect();
    buffer.unmap();
    Ok(values)
}
