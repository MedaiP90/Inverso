//! One compute pass: a shader, its buffers, and its dispatch size.

use wgpu::{Buffer, BufferUsages, CommandEncoder};

use crate::film::Recorder;
use crate::pixels::{compute_pipeline_with_constants, vec4};

/// Parameters of the shaders that need only the number of items. WGSL aligns the
/// padding of these shaders to 32 bytes.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct CountParams {
    count: u32,
    padding: [u32; 7],
}

impl CountParams {
    pub(super) fn new(count: u32) -> Self {
        Self {
            count,
            padding: [0; 7],
        }
    }
}

/// Converts a row-major matrix to the layout of a WGSL `mat3x3` in a uniform
/// buffer: three columns, each with four values.
pub(super) fn matrix_columns(matrix: &[[f64; 3]; 3]) -> [[f32; 4]; 3] {
    [0, 1, 2].map(|column| vec4([0, 1, 2].map(|row| matrix[row][column] as f32)))
}

pub(super) struct ComputePass<'a, P> {
    /// Name of the pass in GPU debug tools.
    pub(super) label: &'a str,
    pub(super) shader: &'static str,
    /// The uniform buffer at binding 0.
    pub(super) params: P,
    /// The storage buffers at the bindings 1, 2, 3…
    pub(super) buffers: &'a [&'a Buffer],
    pub(super) workgroups: (u32, u32),
}

impl Recorder<'_> {
    pub(super) fn encode_pass<P: bytemuck::Pod>(
        &self,
        encoder: &mut CommandEncoder,
        pass: &ComputePass<'_, P>,
    ) {
        let params = bytemuck::bytes_of(&pass.params);
        let uniform = self.filled_buffer(pass.label, params, BufferUsages::UNIFORM);
        let mut pipelines = self.pipelines.borrow_mut();
        let pipeline = pipelines.entry(pass.shader).or_insert_with(|| {
            // The blur and reduce shaders have a fixed workgroup size.
            let size = [("WORKGROUP_SIZE", f64::from(self.workgroup_size))];
            let has_override = pass.shader.contains("override WORKGROUP_SIZE");
            let constants = if has_override { &size[..] } else { &[] };
            compute_pipeline_with_constants(self.device, pass.label, pass.shader, constants)
        });
        let entries: Vec<_> = (0..)
            .zip([&uniform].into_iter().chain(pass.buffers.iter().copied()))
            .map(|(binding, buffer)| wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            })
            .collect();
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(pass.label),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        let mut compute = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(pass.label),
            timestamp_writes: None,
        });
        compute.set_pipeline(pipeline);
        compute.set_bind_group(0, &bind_group, &[]);
        let (x, y) = pass.workgroups;
        compute.dispatch_workgroups(x, y, 1);
    }
}
