//! DIR couplers of the film.

use inverso_film_engine::film_chain::DirCouplersGpuParams;
use wgpu::Buffer;

use crate::film::blur::{MixtureBuffers, core_and_tail};
use crate::film::compute_pass::ComputePass;
use crate::film::tables::DensityCurves;
use crate::film::{ChainImages, ChainRunner, Result};
use crate::pixels::vec4;
use crate::shaders::film as shaders;

impl ChainRunner<'_> {
    /// Corrects `b` (log exposure) with the couplers and develops it again to `a`
    /// (density): matrix, blur and subtraction of the correction, and curves.
    ///
    /// CPU equivalent: `apply_density_correction`.
    pub(super) fn run_couplers(
        &self,
        couplers: &DirCouplersGpuParams<'_>,
        images: &ChainImages,
    ) -> Result {
        let correction = &images.extra;
        self.run_coupler_matrix(couplers, images, correction)?;

        // `a` is free, because the matrix pass has read the density.
        let buffers = MixtureBuffers {
            source: correction,
            scratch: &images.a,
            blurred: &images.b,
        };
        let mut components = core_and_tail(
            [couplers.diffusion_size_px; 3],
            [couplers.diffusion_tail_px; 3],
            [couplers.diffusion_tail_weight; 3],
        );
        // The blur subtracts directly from `b`. This saves the memory of one image.
        for component in &mut components {
            component.weight = component.weight.map(|weight| -weight);
        }
        self.add_gaussian_mixture(images, buffers, &components)?;

        let curves = DensityCurves {
            log_exposure: couplers.log_exposure,
            densities: couplers.density_curves_0,
        };
        self.run_density_curves(images, &curves)
    }

    /// Multiplies the density in `a` by the coupler matrix.
    fn run_coupler_matrix(
        &self,
        couplers: &DirCouplersGpuParams<'_>,
        images: &ChainImages,
        correction: &Buffer,
    ) -> Result {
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
        self.run_pass(&pass)
    }
}
