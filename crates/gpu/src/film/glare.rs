//! Glare of the light on the print.

use inverso_film_engine::film_chain::GlareGpuParams;
use wgpu::CommandEncoder;

use crate::film::blur::{Blend, MixtureBuffers};
use crate::film::compute_pass::ComputePass;
use crate::film::{ChainImages, Recorder};
use crate::shaders::film as shaders;

impl Recorder<'_> {
    /// Adds blurred lognormal noise to `b` (the scan output). `a` is the scratch
    /// image of the blur.
    ///
    /// CPU equivalent: `compute_random_glare_amount` and `add_glare_with_amount`.
    pub(super) fn encode_glare(
        &self,
        encoder: &mut CommandEncoder,
        glare: &GlareGpuParams,
        images: &ChainImages,
    ) {
        #[repr(C)]
        #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
        struct Params {
            pixels: u32,
            base_seed: u32,
            mu: f32,
            sigma: f32,
        }
        let amount = self.image_buffer("glare amount", images.b.size());
        let pass = ComputePass {
            label: "glare noise",
            shader: shaders::GLARE_NOISE,
            params: Params {
                pixels: images.pixels(),
                base_seed: glare.base_seed,
                mu: glare.mu,
                sigma: glare.sigma,
            },
            buffers: &[&amount],
            workgroups: self.item_workgroups(images.pixels()),
        };
        self.encode_pass(encoder, &pass);
        if glare.blur_px > 0.0 {
            let buffers = MixtureBuffers::in_place(&amount, &images.a);
            self.encode_blur(encoder, images, buffers, glare.blur_px);
        }
        let add = Blend {
            keep: [1.0; 3],
            gain: glare.rgb_offset,
        };
        self.encode_blend(encoder, images.pixels(), &amount, &images.b, &add);
    }
}
