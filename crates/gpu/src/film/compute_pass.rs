//! One compute pass: a shader, its buffers, and its dispatch size. A long pass is
//! divided into parts.

use wgpu::{BindGroup, Buffer, BufferUsages, ComputePipeline};

use crate::film::{ChainRunner, Result};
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

/// The workgroups of one submission.
#[derive(Debug, Eq, PartialEq)]
struct Part {
    first: [u32; 2],
    count: (u32, u32),
}

/// Divides `(x, y)` workgroups into about `parts` parts with at most `longest`
/// workgroups on the divided axis.
fn divide((x, y): (u32, u32), parts: u32, longest: u32) -> impl Iterator<Item = Part> {
    let along_y = y > 1;
    let total = if along_y { y } else { x };
    let length = total.div_ceil(parts).min(longest);
    (0..total).step_by(length as usize).map(move |first| {
        let count = length.min(total - first);
        if along_y {
            Part {
                first: [0, first],
                count: (x, count),
            }
        } else {
            Part {
                first: [first, 0],
                count: (count, y),
            }
        }
    })
}

impl ChainRunner<'_> {
    /// Runs `pass` in parts. Each part reads the full images, so the result does not
    /// depend on the number of parts.
    pub(super) fn run_pass<P: bytemuck::Pod>(&self, pass: &ComputePass<'_, P>) -> Result {
        let params = bytemuck::bytes_of(&pass.params);
        let uniform = self.filled_buffer(pass.label, params, BufferUsages::UNIFORM)?;
        let (pipeline, buffers) = self.checked(|| {
            let pipeline = self.pipeline(pass.label, pass.shader);
            let buffers = [&uniform].into_iter().chain(pass.buffers.iter().copied());
            let group = self.bind_group(pass.label, &pipeline, 0, buffers);
            (pipeline, group)
        })?;
        let longest = self.device.limits().max_compute_workgroups_per_dimension;
        for part in divide(pass.workgroups, self.parts, longest) {
            self.run_part(|encoder| {
                // Two more values, because some devices need 16 bytes.
                let first = [part.first[0], part.first[1], 0, 0];
                let first = bytemuck::cast_slice(&first);
                let first = self.new_filled_buffer("film part", first, BufferUsages::UNIFORM);
                let first = self.bind_group("film part", &pipeline, 1, [&first]);
                let mut compute = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some(pass.label),
                    timestamp_writes: None,
                });
                compute.set_pipeline(&pipeline);
                compute.set_bind_group(0, &buffers, &[]);
                compute.set_bind_group(1, &first, &[]);
                let (x, y) = part.count;
                compute.dispatch_workgroups(x, y, 1);
            })?;
        }
        Ok(())
    }

    fn pipeline(&self, label: &str, shader: &'static str) -> ComputePipeline {
        let mut pipelines = self.pipelines.borrow_mut();
        let pipeline = pipelines.entry(shader).or_insert_with(|| {
            // The blur and reduce shaders have a fixed workgroup size.
            let size = [("WORKGROUP_SIZE", f64::from(self.workgroup_size))];
            let has_override = shader.contains("override WORKGROUP_SIZE");
            let constants = if has_override { &size[..] } else { &[] };
            compute_pipeline_with_constants(self.device, label, shader, constants)
        });
        pipeline.clone()
    }

    /// Binds `buffers` at the bindings 0, 1, 2… of `group`.
    fn bind_group<'b>(
        &self,
        label: &str,
        pipeline: &ComputePipeline,
        group: u32,
        buffers: impl IntoIterator<Item = &'b Buffer>,
    ) -> BindGroup {
        let entries: Vec<_> = (0..)
            .zip(buffers)
            .map(|(binding, buffer)| wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            })
            .collect();
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &pipeline.get_bind_group_layout(group),
            entries: &entries,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(first: [u32; 2], count: (u32, u32)) -> Part {
        Part { first, count }
    }

    #[test]
    fn a_pass_is_divided_without_gaps_along_its_rows() {
        let rows: Vec<_> = divide((7, 5), 2, 100).collect();
        assert_eq!(rows, [part([0, 0], (7, 3)), part([0, 3], (7, 2))]);

        let items: Vec<_> = divide((5, 1), 2, 100).collect();
        assert_eq!(items, [part([0, 0], (3, 1)), part([3, 0], (2, 1))]);
    }

    #[test]
    fn a_part_is_not_longer_than_the_limit_of_the_device() {
        let parts: Vec<_> = divide((5, 1), 1, 4).collect();
        assert_eq!(parts, [part([0, 0], (4, 1)), part([4, 0], (1, 1))]);
    }

    #[test]
    fn a_pass_with_fewer_workgroups_than_parts_is_complete() {
        assert_eq!(divide((2, 1), 9, 100).count(), 2);
    }
}
