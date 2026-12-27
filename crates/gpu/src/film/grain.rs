//! Grain of the film.

use inverso_film_engine::film_chain::GrainGpuParams;

use crate::film::blur::MixtureBuffers;
use crate::film::compute_pass::ComputePass;
use crate::film::{ChainImages, ChainRunner, Result};
use crate::pixels::vec4;
use crate::shaders::film as shaders;

impl ChainRunner<'_> {
    /// Grain in place in `a` (density). `b` is the scratch image of the blur.
    ///
    /// CPU equivalent: `apply_grain_to_density`.
    pub(super) fn run_grain(&self, grain: &GrainGpuParams, images: &ChainImages) -> Result {
        #[repr(C)]
        #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
        struct Params {
            pixels: u32,
            base_seed: u32,
            sub_layers: u32,
            monochrome: u32,
            density_min: [f32; 4],
            density_max: [f32; 4],
            particles_per_pixel: [f32; 4],
            uniformity: [f32; 4],
        }
        let pass = ComputePass {
            label: "grain",
            shader: shaders::GRAIN,
            params: Params {
                pixels: images.pixels(),
                base_seed: grain.base_seed,
                sub_layers: grain.n_sub_layers.max(1),
                monochrome: u32::from(grain.monochrome),
                density_min: vec4(grain.density_min),
                density_max: vec4(grain.density_max),
                particles_per_pixel: vec4(grain.n_particles_per_pixel),
                uniformity: vec4(grain.grain_uniformity),
            },
            buffers: &[&images.a],
            workgroups: self.item_workgroups(images.pixels()),
        };
        self.run_pass(&pass)?;
        if grain.blur_px > 0.0 {
            let buffers = MixtureBuffers::in_place(&images.a, &images.b);
            self.run_blur(images, buffers, grain.blur_px)?;
        }
        Ok(())
    }
}
