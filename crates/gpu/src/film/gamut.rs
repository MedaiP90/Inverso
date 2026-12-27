//! Gamut compression of the final colors.

use inverso_film_engine::film_chain::GamutGpuParams;
use wgpu::CommandEncoder;

use crate::film::compute_pass::{ComputePass, matrix_columns};
use crate::film::tables::narrow_to_f32;
use crate::film::{ChainImages, Recorder};
use crate::pixels::vec4;
use crate::shaders::film as shaders;

impl Recorder<'_> {
    /// Gamut compression in place in `b` (the scan output).
    ///
    /// CPU equivalent: `OutputGamutCompress::compress`.
    pub(super) fn encode_gamut_compression(
        &self,
        encoder: &mut CommandEncoder,
        gamut: &GamutGpuParams<'_>,
        images: &ChainImages,
    ) {
        #[repr(C)]
        #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
        struct Params {
            pixels: u32,
            lightness_steps: u32,
            hue_steps: u32,
            padding: u32,
            knee: [f32; 4],
            lightness: [f32; 4],
            lightness_range: [f32; 4],
            rgb_to_xyz: [[f32; 4]; 3],
            xyz_to_rgb: [[f32; 4]; 3],
        }
        let largest_chroma = self.storage_buffer("largest chroma", &narrow_to_f32(gamut.cmax));
        let pass = ComputePass {
            label: "gamut compression",
            shader: shaders::GAMUT,
            params: Params {
                pixels: images.pixels(),
                lightness_steps: gamut.n_l,
                hue_steps: gamut.n_h,
                padding: 0,
                knee: vec4(gamut.knee),
                // The last value turns the lightness compression on.
                lightness: match gamut.lightness {
                    Some([threshold, limit, power]) => [threshold, limit, power, 1.0],
                    None => [0.0, 1.0, 1.0, 0.0],
                },
                lightness_range: vec4([gamut.l_white, gamut.l_min, gamut.l_max]),
                rgb_to_xyz: matrix_columns(gamut.rgb_to_xyz),
                xyz_to_rgb: matrix_columns(gamut.xyz_to_rgb),
            },
            buffers: &[&largest_chroma, &images.b],
            workgroups: self.item_workgroups(images.pixels()),
        };
        self.encode_pass(encoder, &pass);
    }
}
