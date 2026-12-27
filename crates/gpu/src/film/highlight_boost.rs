//! Boost of the highlights that the camera clipped.

use inverso_film_engine::film_chain::HighlightBoostGpuParams;
use wgpu::{Buffer, CommandEncoder};

use crate::film::compute_pass::{ComputePass, CountParams};
use crate::film::{ChainImages, Recorder};
use crate::shaders::film as shaders;

/// Values that one workgroup of `max_reduce.wgsl` reduces to one maximum.
const VALUES_PER_MAXIMUM: u32 = 2048;

impl Recorder<'_> {
    /// Highlight boost in place in `b` (exposure). The curve depends on the maximum
    /// of the image.
    ///
    /// CPU equivalent: `boost_highlights`.
    pub(super) fn encode_highlight_boost(
        &self,
        encoder: &mut CommandEncoder,
        boost: &HighlightBoostGpuParams,
        images: &ChainImages,
    ) {
        #[repr(C)]
        #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
        struct Params {
            values: u32,
            boost_ev: f32,
            boost_range: f32,
            protect_ev: f32,
        }
        let values = images.pixels() * 3;
        let maximum = self.encode_maximum(encoder, &images.b, values);
        let pass = ComputePass {
            label: "highlight boost",
            shader: shaders::HIGHLIGHT_BOOST,
            params: Params {
                values,
                boost_ev: boost.boost_ev,
                boost_range: boost.boost_range,
                protect_ev: boost.protect_ev,
            },
            buffers: &[&maximum, &images.b],
            workgroups: self.item_workgroups(values),
        };
        self.encode_pass(encoder, &pass);
    }

    /// Reduces `values` in steps until the returned buffer holds one maximum.
    fn encode_maximum(
        &self,
        encoder: &mut CommandEncoder,
        values: &Buffer,
        mut count: u32,
    ) -> Buffer {
        let mut values = values.clone();
        loop {
            let maxima_count = count.div_ceil(VALUES_PER_MAXIMUM).max(1);
            let size = u64::from(maxima_count) * size_of::<f32>() as u64;
            let maxima = self.image_buffer("highlight maxima", size);
            let pass = ComputePass {
                label: "highlight maximum",
                shader: shaders::MAX_REDUCE,
                params: CountParams::new(count),
                buffers: &[&values, &maxima],
                workgroups: (maxima_count, 1),
            };
            self.encode_pass(encoder, &pass);
            if maxima_count == 1 {
                return maxima;
            }
            values = maxima;
            count = maxima_count;
        }
    }
}
