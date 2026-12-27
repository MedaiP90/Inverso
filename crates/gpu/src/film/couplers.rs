//! DIR couplers of the film.

use inverso_film_engine::film_chain::DirCouplersGpuParams;
use wgpu::{Buffer, CommandEncoder};

use crate::film::blur::{Blend, MixtureBuffers, core_and_tail};
use crate::film::compute_pass::ComputePass;
use crate::film::tables::DensityCurves;
use crate::film::{ChainImages, Recorder};
use crate::pixels::vec4;
use crate::shaders::film as shaders;

impl Recorder<'_> {
    /// Corrects `b` (log exposure) with the couplers and develops it again to `a`
    /// (density): matrix, blur of the correction, subtraction, and curves.
    ///
    /// CPU equivalent: `apply_density_correction`.
    pub(super) fn encode_couplers(
        &self,
        encoder: &mut CommandEncoder,
        couplers: &DirCouplersGpuParams<'_>,
        images: &ChainImages,
    ) {
        let correction = self.image_buffer("coupler correction", images.b.size());
        self.encode_coupler_matrix(encoder, couplers, images, &correction);

        // `a` is free, because the matrix pass has read the density.
        let blurred = self.image_buffer("blurred correction", images.b.size());
        let buffers = MixtureBuffers {
            source: &correction,
            scratch: &images.a,
            blurred: &blurred,
        };
        let components = core_and_tail(
            [couplers.diffusion_size_px; 3],
            [couplers.diffusion_tail_px; 3],
            [couplers.diffusion_tail_weight; 3],
        );
        self.encode_gaussian_mixture(encoder, images, buffers, &components);
        let subtract = Blend {
            keep: [1.0; 3],
            gain: [-1.0; 3],
        };
        self.encode_blend(encoder, images.pixels(), &blurred, &images.b, &subtract);

        let curves = DensityCurves {
            log_exposure: couplers.log_exposure,
            densities: couplers.density_curves_0,
        };
        self.encode_density_curves(encoder, images, &curves);
    }

    /// Multiplies the density in `a` by the coupler matrix.
    fn encode_coupler_matrix(
        &self,
        encoder: &mut CommandEncoder,
        couplers: &DirCouplersGpuParams<'_>,
        images: &ChainImages,
        correction: &Buffer,
    ) {
        #[repr(C)]
        #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
        struct Params {
            pixels: u32,
            positive: u32,
            padding: [u32; 2],
            density_max: [f32; 4],
            rows: [[f32; 4]; 3],
        }
        let pass = ComputePass {
            label: "coupler matrix",
            shader: shaders::COUPLER_MATRIX,
            params: Params {
                pixels: images.pixels(),
                positive: u32::from(couplers.is_positive),
                padding: [0; 2],
                density_max: vec4(couplers.density_max),
                rows: couplers.couplers_matrix_scaled.map(vec4),
            },
            buffers: &[&images.a, correction],
            workgroups: self.item_workgroups(images.pixels()),
        };
        self.encode_pass(encoder, &pass);
    }
}
